//! Filesystem lifecycle primitive for the companion GNOME extension.
//!
//! This module installs, refreshes and removes exactly one extension,
//! `extstream@vyachean.github.io`, from a [`VerifiedBundle`] and a verified
//! [`Installation`]. It takes no registry or settings lock, writes no source
//! registry, never calls GNOME Shell, timers or D-Bus, and does not decide
//! whether a graphical session is supported. Callers must hold the existing
//! registry/background lock and perform their own conflict and session checks.
//!
//! Layout. The destination is `<data>/gnome-shell/extensions/<UUID>` as resolved
//! by `ExtensionPaths::installation_layout`, which refuses official pending and
//! system conflicts. Private state lives in `<data>/extstream-companion-install`
//! (0700), disjoint from GNOME scan roots, the source registry and the tracked
//! workspace, and on the destination's filesystem. It holds `receipt.json` (the
//! committed identity of the installed tree), `intent.json` (the journal of one
//! transition, present only while it is in progress) and a `candidate`
//! directory: the tree being built, or the displaced old tree after an exchange.
//!
//! Recognition. A live tree is the companion only when a valid receipt names
//! the same destination, the tree has exactly the seven fixed names with safe
//! owner, mode and link count, and its fingerprint equals the receipt. Nothing
//! else, including an existing tree without a receipt, is adopted or replaced.
//!
//! Recovery. Every transition is a short sequence of observable states. Each
//! step reads the live tree, the receipt and the candidate, then either
//! performs the next step or refuses with the observed conflict. A retry after
//! any interruption therefore resumes at the same point. Deletion is limited to
//! a shape-validated directory inside the private state directory with only the
//! seven fixed names; unknown content is preserved and reported.
//!
//! Limits. Observations are point-in-time and do not exclude same-user writers.
//! Foreign-UID ownership and cross-device refusal need a second UID or a mount
//! and are not exercised by unit tests. The receipt authenticates previously
//! installed content only; it does not prove release provenance.

use std::ffi::OsStr;
use std::fmt::Display;
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::companion_bundle::{self, CompanionError, FILES, VerifiedBundle, numeric_version};
use crate::companion_location::Installation;
use crate::gnome::ExtensionPaths;
use crate::prepare::sync_installed;
use crate::source::{ExtensionUuid, Sha256Digest};
use crate::state::{read_private, write_private_file};
use crate::transaction::{move_tree, observe_tree};

/// The only extension this lifecycle may touch.
pub const UUID: &str = "extstream@vyachean.github.io";
const STATE_DIRECTORY: &str = "extstream-companion-install";
const RECEIPT: &str = "receipt.json";
const INTENT: &str = "intent.json";
const CANDIDATE: &str = "candidate";
const RECEIPT_FORMAT: &str = "extstream-companion-receipt";
const INTENT_FORMAT: &str = "extstream-companion-intent";
const RECORD_VERSION: u32 = 1;
const MAX_RECORD_BYTES: usize = 16 * 1024;
/// Each step advances an intent; a complete transition needs at most four.
const MAX_STEPS: usize = 8;
const DIRECTORY_MODE: u32 = 0o755;
const FILE_MODE: u32 = 0o644;
const CONFIG: &str = "config.js";

/// Outcome of a preflight or of a mutating call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    /// No companion is recorded and none is present; a fresh install.
    Install,
    /// A recognized installation exists and will be replaced atomically.
    /// From a mutating call, `Refresh` means the tree was replaced.
    Refresh,
    /// The rebuilt tree is byte-identical to the recognized installation.
    Unchanged,
    /// The recognized installation was removed.
    Remove,
    /// Nothing is recorded or present; removal is a no-op.
    Absent,
}

/// A verified, recognized installation as recorded by the receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tree {
    package_version: String,
    executable: PathBuf,
    tree_sha256: Sha256Digest,
}

impl Tree {
    fn check(&self) -> Result<(), CompanionError> {
        numeric_version(&self.package_version)?;
        companion_bundle::render_config(&self.executable)?;
        Ok(())
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    format: String,
    version: u32,
    uuid: ExtensionUuid,
    destination: PathBuf,
    tree: Tree,
}

impl Receipt {
    fn check(&self, destination: &Path) -> Result<(), CompanionError> {
        if self.format != RECEIPT_FORMAT
            || self.version != RECORD_VERSION
            || self.uuid.as_str() != UUID
            || self.destination != destination
        {
            return Err(invalid_record("receipt"));
        }
        self.tree.check()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Operation {
    Install,
    Remove,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Intent {
    format: String,
    version: u32,
    operation: Operation,
    uuid: ExtensionUuid,
    destination: PathBuf,
    old: Option<Tree>,
    new: Option<Tree>,
}

impl Intent {
    fn check(&self, destination: &Path) -> Result<(), CompanionError> {
        if self.format != INTENT_FORMAT
            || self.version != RECORD_VERSION
            || self.uuid.as_str() != UUID
            || self.destination != destination
        {
            return Err(invalid_record("intent"));
        }
        let shaped = match self.operation {
            Operation::Install => self.new.is_some() && self.old != self.new,
            Operation::Remove => self.old.is_some() && self.new.is_none(),
        };
        if !shaped {
            return Err(invalid_record("intent"));
        }
        for tree in self.old.iter().chain(self.new.iter()) {
            tree.check()?;
        }
        Ok(())
    }
}

/// Verified local paths for one lifecycle call. Construction only resolves
/// paths; every operation rechecks the layout, state directory and conflicts.
pub struct Context {
    paths: ExtensionPaths,
    registry: PathBuf,
}

impl Context {
    /// Production paths from the process environment: XDG data and state
    /// homes, `HOME` fallbacks and the system data directories.
    pub fn from_environment() -> Result<Self, CompanionError> {
        let uuid = fixed_uuid()?;
        let paths = ExtensionPaths::resolve(&uuid).map_err(to_error)?;
        Ok(Self {
            paths,
            registry: registry_from_environment()?,
        })
    }

    #[cfg(test)]
    pub(crate) fn with_paths(paths: ExtensionPaths, registry: PathBuf) -> Self {
        Self { paths, registry }
    }

    fn scope(&self) -> Result<Scope, CompanionError> {
        let uuid = fixed_uuid()?;
        let layout = self.paths.installation_layout(&uuid).map_err(to_error)?;
        let state = self
            .paths
            .private_state_directory(STATE_DIRECTORY, &self.registry)
            .map_err(to_error)?;
        match fs::symlink_metadata(&state) {
            Ok(meta) => {
                if !meta.is_dir() || !owned_by_user(&meta) || meta.mode() & 0o077 != 0 {
                    return Err(CompanionError::new(
                        "The companion state directory must be private and owned by you",
                    ));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(to_error(error)),
        }
        Ok(Scope {
            uuid,
            destination: layout.destination,
            state,
        })
    }
}

/// Resolved, checked paths for one call. Not stored across calls.
struct Scope {
    uuid: ExtensionUuid,
    destination: PathBuf,
    state: PathBuf,
}

impl Scope {
    fn candidate(&self) -> PathBuf {
        self.state.join(CANDIDATE)
    }
}

/// Report what an install would do without changing anything. `Refresh` means
/// a recognized companion exists; the mutating call reports `Unchanged` when
/// the rebuilt bytes match.
pub fn preflight_install(
    ctx: &Context,
    installation: &Installation,
) -> Result<Plan, CompanionError> {
    let scope = ctx.scope()?;
    refuse_if_intent(&scope)?;
    companion_bundle::render_config(installation.executable())?;
    Ok(match current(&scope)? {
        Current::Absent => Plan::Install,
        Current::Recognized(_) => Plan::Refresh,
    })
}

/// Report what removal would do without changing anything.
pub fn preflight_remove(ctx: &Context) -> Result<Plan, CompanionError> {
    let scope = ctx.scope()?;
    refuse_if_intent(&scope)?;
    Ok(match current(&scope)? {
        Current::Absent => Plan::Absent,
        Current::Recognized(_) => Plan::Remove,
    })
}

/// Install the companion, or atomically replace a recognized installation.
/// Any recorded interrupted transition is completed or refused first.
pub fn install_or_refresh(
    ctx: &Context,
    bundle: &VerifiedBundle,
    installation: &Installation,
) -> Result<Plan, CompanionError> {
    let scope = ctx.scope()?;
    reconcile(&scope)?;
    let old = match current(&scope)? {
        Current::Absent => None,
        Current::Recognized(receipt) => Some(receipt.tree),
    };
    let config = companion_bundle::render_config(installation.executable())?;
    let files = tree_files(bundle, &config);
    ensure_state_directory(&scope)?;
    let digest = build_candidate(&scope, &files)?;
    if old.as_ref().is_some_and(|old| old.tree_sha256 == digest) {
        remove_known_tree(&scope.candidate())?;
        return Ok(Plan::Unchanged);
    }
    let new = Tree {
        package_version: bundle.version().to_owned(),
        executable: installation.executable().to_path_buf(),
        tree_sha256: digest,
    };
    ensure_extension_parent(&scope)?;
    write_intent(
        &scope,
        &scope.intent(Operation::Install, old.clone(), Some(new)),
    )?;
    reconcile(&scope)?;
    Ok(if old.is_some() {
        Plan::Refresh
    } else {
        Plan::Install
    })
}

/// Remove the recognized companion tree and receipt. Absent state is a no-op.
pub fn remove(ctx: &Context) -> Result<Plan, CompanionError> {
    let scope = ctx.scope()?;
    reconcile(&scope)?;
    match current(&scope)? {
        Current::Absent => {
            remove_known_tree(&scope.candidate())?;
            Ok(Plan::Absent)
        }
        Current::Recognized(receipt) => {
            remove_known_tree(&scope.candidate())?;
            check_devices(&scope)?;
            write_intent(
                &scope,
                &scope.intent(Operation::Remove, Some(receipt.tree), None),
            )?;
            reconcile(&scope)?;
            Ok(Plan::Remove)
        }
    }
}

impl Scope {
    fn intent(&self, operation: Operation, old: Option<Tree>, new: Option<Tree>) -> Intent {
        Intent {
            format: INTENT_FORMAT.to_owned(),
            version: RECORD_VERSION,
            operation,
            uuid: self.uuid.clone(),
            destination: self.destination.clone(),
            old,
            new,
        }
    }
}

enum Current {
    Absent,
    Recognized(Receipt),
}

/// The only state in which the companion is installed: a receipt and an
/// identical tree. Every other combination is refused with its precise reason.
fn current(scope: &Scope) -> Result<Current, CompanionError> {
    let receipt = read_receipt(scope)?;
    let live = observe_live(&scope.destination)?;
    match (live, receipt) {
        (None, None) => Ok(Current::Absent),
        (None, Some(_)) => Err(CompanionError::new(format!(
            "The companion receipt exists but {} is missing; refusing to clear it automatically",
            scope.destination.display()
        ))),
        (Some(_), None) => Err(CompanionError::new(format!(
            "{} exists but no companion receipt recognizes it; refusing to adopt or overwrite it",
            scope.destination.display()
        ))),
        (Some(digest), Some(receipt)) => {
            if digest == receipt.tree.tree_sha256 && shape(&scope.destination)? == Shape::Full {
                Ok(Current::Recognized(receipt))
            } else {
                Err(CompanionError::new(format!(
                    "{} does not match its companion receipt; refusing to overwrite or remove it",
                    scope.destination.display()
                )))
            }
        }
    }
}

/// Complete a recorded transition one observed step at a time.
fn reconcile(scope: &Scope) -> Result<(), CompanionError> {
    for _ in 0..MAX_STEPS {
        let Some(intent) = read_intent(scope)? else {
            return Ok(());
        };
        match intent.operation {
            Operation::Install => install_step(scope, &intent)?,
            Operation::Remove => remove_step(scope, &intent)?,
        }
    }
    Err(CompanionError::new(
        "Companion recovery did not converge; the state is preserved for inspection",
    ))
}

fn install_step(scope: &Scope, intent: &Intent) -> Result<(), CompanionError> {
    let new = intent
        .new
        .as_ref()
        .ok_or_else(|| invalid_record("intent"))?;
    let old = intent.old.as_ref();
    let live = observe_live(&scope.destination)?;
    let receipt = read_receipt(scope)?.map(|receipt| receipt.tree);
    if live == Some(new.tree_sha256) {
        if receipt.as_ref() != Some(new) {
            if receipt.as_ref() != old {
                return Err(conflict(
                    "the receipt does not match the recorded transition",
                ));
            }
            return write_receipt(scope, new);
        }
        match (candidate_state(scope)?, old) {
            (Candidate::Absent, _) => {}
            (Candidate::Tree(digest), Some(old)) if digest == old.tree_sha256 => {
                remove_known_tree(&scope.candidate())?;
            }
            (Candidate::Subset, Some(_)) => remove_known_tree(&scope.candidate())?,
            _ => {
                return Err(conflict(
                    "unexpected staging content remains after the install",
                ));
            }
        }
        return remove_intent(scope);
    }
    if live != old.map(|tree| tree.tree_sha256) || receipt.as_ref() != old {
        return Err(conflict(
            "the installed tree does not match the recorded transition",
        ));
    }
    match candidate_state(scope)? {
        Candidate::Tree(digest) if digest == new.tree_sha256 => {}
        _ => return Err(conflict("the staged tree is missing or changed")),
    }
    move_tree(
        &scope.candidate(),
        &scope.destination,
        new.tree_sha256,
        live,
    )
    .map_err(to_error)
}

fn remove_step(scope: &Scope, intent: &Intent) -> Result<(), CompanionError> {
    let old = intent
        .old
        .as_ref()
        .ok_or_else(|| invalid_record("intent"))?;
    let live = observe_live(&scope.destination)?;
    let receipt = read_receipt(scope)?.map(|receipt| receipt.tree);
    let candidate = candidate_state(scope)?;
    match live {
        Some(digest) if digest == old.tree_sha256 => {
            if receipt.as_ref() != Some(old) || candidate != Candidate::Absent {
                return Err(conflict("the installed tree does not match the removal"));
            }
            move_tree(
                &scope.destination,
                &scope.candidate(),
                old.tree_sha256,
                None,
            )
            .map_err(to_error)
        }
        Some(_) => Err(conflict("the installed tree changed during removal")),
        None => {
            match receipt {
                None => {}
                Some(ref tree) if tree == old => return remove_receipt(scope),
                Some(_) => return Err(conflict("the receipt does not match the removal")),
            }
            match candidate {
                Candidate::Absent => remove_intent(scope),
                Candidate::Tree(digest) if digest == old.tree_sha256 => {
                    remove_known_tree(&scope.candidate())
                }
                Candidate::Subset => remove_known_tree(&scope.candidate()),
                Candidate::Tree(_) => Err(conflict("unexpected staged tree during removal")),
            }
        }
    }
}

fn refuse_if_intent(scope: &Scope) -> Result<(), CompanionError> {
    if read_intent(scope)?.is_some() {
        return Err(CompanionError::new(
            "An interrupted companion operation is recorded; run install or unsetup to complete or recover it",
        ));
    }
    Ok(())
}

fn tree_files(bundle: &VerifiedBundle, config: &str) -> Vec<(&'static str, Vec<u8>)> {
    bundle
        .files()
        .map(|(name, bytes)| {
            let data = if name == CONFIG {
                config.as_bytes().to_vec()
            } else {
                bytes.to_vec()
            };
            (name, data)
        })
        .collect()
}

/// Build the complete new tree in the private candidate slot. A known leftover
/// from an earlier interruption is removed first; unknown content is refused.
fn build_candidate(
    scope: &Scope,
    files: &[(&'static str, Vec<u8>)],
) -> Result<Sha256Digest, CompanionError> {
    let path = scope.candidate();
    remove_known_tree(&path)?;
    DirBuilder::new()
        .mode(0o700)
        .create(&path)
        .map_err(to_error)?;
    for (name, bytes) in files {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(FILE_MODE)
            .open(path.join(name))
            .map_err(to_error)?;
        file.write_all(bytes).map_err(to_error)?;
        file.set_permissions(Permissions::from_mode(FILE_MODE))
            .map_err(to_error)?;
        #[cfg(test)]
        crate::faults::hit("companion-candidate-write").map_err(to_error)?;
        file.sync_all().map_err(to_error)?;
    }
    fs::set_permissions(&path, Permissions::from_mode(DIRECTORY_MODE)).map_err(to_error)?;
    sync_directory(&path)?;
    #[cfg(test)]
    crate::faults::hit("companion-candidate-sync").map_err(to_error)?;
    let digest = sync_installed(&path).map_err(to_error)?;
    sync_directory(&scope.state)?;
    Ok(Sha256Digest::from_bytes(digest))
}

fn ensure_state_directory(scope: &Scope) -> Result<(), CompanionError> {
    match fs::symlink_metadata(&scope.state) {
        Ok(meta) => {
            if !meta.is_dir() || !owned_by_user(&meta) || meta.mode() & 0o077 != 0 {
                return Err(CompanionError::new(
                    "The companion state directory must be private and owned by you",
                ));
            }
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            DirBuilder::new()
                .mode(0o700)
                .create(&scope.state)
                .map_err(to_error)?;
            fs::set_permissions(&scope.state, Permissions::from_mode(0o700)).map_err(to_error)?;
            sync_directory(parent_of(&scope.state)?)
        }
        Err(error) => Err(to_error(error)),
    }
}

/// Create only the missing GNOME Shell and extensions directories, then require
/// the same filesystem as the private state so the transition can be a rename.
fn ensure_extension_parent(scope: &Scope) -> Result<(), CompanionError> {
    let extensions = parent_of(&scope.destination)?;
    let shell = parent_of(extensions)?;
    for directory in [shell, extensions] {
        match fs::symlink_metadata(directory) {
            Ok(meta) => {
                if !meta.is_dir() || !owned_by_user(&meta) || meta.mode() & 0o022 != 0 {
                    return Err(CompanionError::new(format!(
                        "{} is not a trusted user directory",
                        directory.display()
                    )));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                DirBuilder::new()
                    .mode(DIRECTORY_MODE)
                    .create(directory)
                    .map_err(to_error)?;
                fs::set_permissions(directory, Permissions::from_mode(DIRECTORY_MODE))
                    .map_err(to_error)?;
                sync_directory(parent_of(directory)?)?;
            }
            Err(error) => return Err(to_error(error)),
        }
    }
    check_devices(scope)
}

fn check_devices(scope: &Scope) -> Result<(), CompanionError> {
    let state = fs::metadata(&scope.state).map_err(to_error)?;
    let extensions = fs::metadata(parent_of(&scope.destination)?).map_err(to_error)?;
    if state.dev() != extensions.dev() {
        return Err(CompanionError::new(
            "The GNOME extensions directory and the companion state must be on one filesystem",
        ));
    }
    Ok(())
}

/// Observed state of the candidate slot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Candidate {
    Absent,
    /// A proper subset of the fixed names, removable only by name.
    Subset,
    /// The complete seven-name tree with its fingerprint.
    Tree(Sha256Digest),
}

fn candidate_state(scope: &Scope) -> Result<Candidate, CompanionError> {
    let path = scope.candidate();
    match shape(&path)? {
        Shape::Missing => Ok(Candidate::Absent),
        Shape::Subset => Ok(Candidate::Subset),
        Shape::Full => observe_tree(&path)
            .map_err(to_error)?
            .map(Candidate::Tree)
            .ok_or_else(|| conflict("the staged tree vanished during inspection")),
        Shape::Invalid => Err(CompanionError::new(
            "Unexpected companion staging contents; preserved for inspection",
        )),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Missing,
    /// Exactly the seven fixed names, all safe regular files.
    Full,
    /// Some of the fixed names, all safe regular files.
    Subset,
    /// Anything else: unexpected names, links, FIFOs, unsafe modes or owners.
    Invalid,
}

/// Inspect a directory without following links. Only the fixed member names
/// with safe regular-file attributes are accepted; any other entry is invalid.
fn shape(path: &Path) -> Result<Shape, CompanionError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Shape::Missing),
        Err(error) => return Err(to_error(error)),
    };
    if !meta.is_dir() || !owned_by_user(&meta) || meta.mode() & 0o022 != 0 {
        return Ok(Shape::Invalid);
    }
    let mut present = [false; FILES.len()];
    for entry in fs::read_dir(path).map_err(to_error)? {
        let entry = entry.map_err(to_error)?;
        let name = entry.file_name();
        let Some(index) = FILES
            .iter()
            .position(|known| name.as_os_str() == OsStr::new(known))
        else {
            return Ok(Shape::Invalid);
        };
        let member = entry.metadata().map_err(to_error)?;
        if !member.is_file()
            || member.nlink() != 1
            || !owned_by_user(&member)
            || member.mode() & 0o022 != 0
            || member.mode() & 0o400 == 0
        {
            return Ok(Shape::Invalid);
        }
        present[index] = true;
    }
    Ok(if present.iter().all(|found| *found) {
        Shape::Full
    } else {
        Shape::Subset
    })
}

/// Remove a known staged tree after validating its complete shape. Only the
/// fixed member names are unlinked, one at a time, then the directory itself.
fn remove_known_tree(path: &Path) -> Result<(), CompanionError> {
    match shape(path)? {
        Shape::Missing => return Ok(()),
        Shape::Invalid => {
            return Err(CompanionError::new(
                "Unexpected companion staging contents; preserved for inspection",
            ));
        }
        Shape::Full | Shape::Subset => {}
    }
    for name in FILES {
        let member = path.join(name);
        match fs::symlink_metadata(&member) {
            Ok(_) => {
                #[cfg(test)]
                crate::faults::hit("companion-tree-remove").map_err(to_error)?;
                fs::remove_file(&member).map_err(to_error)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(to_error(error)),
        }
    }
    fs::remove_dir(path).map_err(to_error)?;
    sync_directory(parent_of(path)?)
}

fn observe_live(path: &Path) -> Result<Option<Sha256Digest>, CompanionError> {
    match fs::symlink_metadata(parent_of(path)?) {
        Ok(_) => observe_tree(path).map_err(to_error),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(to_error(error)),
    }
}

fn read_receipt(scope: &Scope) -> Result<Option<Receipt>, CompanionError> {
    let Some(bytes) = read_record(&scope.state.join(RECEIPT), "receipt")? else {
        return Ok(None);
    };
    let receipt: Receipt = serde_json::from_slice(&bytes).map_err(|_| invalid_record("receipt"))?;
    receipt.check(&scope.destination)?;
    Ok(Some(receipt))
}

fn read_intent(scope: &Scope) -> Result<Option<Intent>, CompanionError> {
    let Some(bytes) = read_record(&scope.state.join(INTENT), "intent")? else {
        return Ok(None);
    };
    let intent: Intent = serde_json::from_slice(&bytes).map_err(|_| invalid_record("intent"))?;
    intent.check(&scope.destination)?;
    Ok(Some(intent))
}

fn read_record(path: &Path, name: &str) -> Result<Option<Vec<u8>>, CompanionError> {
    let bytes = read_private(path).map_err(|_| {
        CompanionError::new(format!(
            "The companion {name} is not a private regular file owned by you; preserved for inspection"
        ))
    })?;
    match bytes {
        Some(bytes) if bytes.len() > MAX_RECORD_BYTES => Err(invalid_record(name)),
        other => Ok(other),
    }
}

fn write_receipt(scope: &Scope, tree: &Tree) -> Result<(), CompanionError> {
    let receipt = Receipt {
        format: RECEIPT_FORMAT.to_owned(),
        version: RECORD_VERSION,
        uuid: scope.uuid.clone(),
        destination: scope.destination.clone(),
        tree: tree.clone(),
    };
    let bytes = serde_json::to_vec(&receipt).map_err(to_error)?;
    write_private_file(&scope.state, RECEIPT, &bytes).map_err(to_error)
}

fn write_intent(scope: &Scope, intent: &Intent) -> Result<(), CompanionError> {
    let bytes = serde_json::to_vec(intent).map_err(to_error)?;
    write_private_file(&scope.state, INTENT, &bytes).map_err(to_error)
}

fn remove_receipt(scope: &Scope) -> Result<(), CompanionError> {
    #[cfg(test)]
    crate::faults::hit("companion-receipt-remove").map_err(to_error)?;
    remove_file_if_present(&scope.state.join(RECEIPT))?;
    sync_directory(&scope.state)
}

fn remove_intent(scope: &Scope) -> Result<(), CompanionError> {
    #[cfg(test)]
    crate::faults::hit("companion-intent-remove").map_err(to_error)?;
    remove_file_if_present(&scope.state.join(INTENT))?;
    sync_directory(&scope.state)
}

fn remove_file_if_present(path: &Path) -> Result<(), CompanionError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(to_error(error)),
    }
}

fn sync_directory(path: &Path) -> Result<(), CompanionError> {
    File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(to_error)
}

fn parent_of(path: &Path) -> Result<&Path, CompanionError> {
    path.parent()
        .ok_or_else(|| CompanionError::new(format!("{} has no parent", path.display())))
}

fn owned_by_user(meta: &fs::Metadata) -> bool {
    meta.uid() == nix::unistd::geteuid().as_raw()
}

fn fixed_uuid() -> Result<ExtensionUuid, CompanionError> {
    UUID.parse()
        .map_err(|_| CompanionError::new("The fixed companion UUID is invalid"))
}

fn registry_from_environment() -> Result<PathBuf, CompanionError> {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(".local/state"))
        })
        .map(|base| base.join("extstream"))
        .ok_or_else(|| CompanionError::new("No absolute XDG_STATE_HOME or HOME"))
}

fn invalid_record(name: &str) -> CompanionError {
    CompanionError::new(format!(
        "The companion {name} is malformed or does not match this installation; preserved for inspection"
    ))
}

fn conflict(reason: &str) -> CompanionError {
    CompanionError::new(format!(
        "Companion installation conflict: {reason}; preserved for inspection"
    ))
}

fn to_error(error: impl Display) -> CompanionError {
    CompanionError::new(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::companion_location;

    /// A throwaway tree under `$HOME`. `/tmp` is world-writable and fails the
    /// trusted-ancestor checks, so tests use the same convention as the GNOME
    /// layout tests.
    struct Sandbox {
        root: PathBuf,
    }

    impl Sandbox {
        fn new(name: &str) -> Self {
            let home = fs::canonicalize(std::env::var_os("HOME").expect("test HOME")).unwrap();
            let root = home.join(format!(
                "extstream-companion-install-{name}-{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&root);
            DirBuilder::new().mode(0o755).create(&root).unwrap();
            let sandbox = Self { root };
            sandbox.dir("data");
            sandbox
        }

        fn path(&self, relative: &str) -> PathBuf {
            self.root.join(relative)
        }

        fn dir(&self, relative: &str) -> PathBuf {
            let path = self.path(relative);
            DirBuilder::new()
                .mode(0o755)
                .recursive(true)
                .create(&path)
                .unwrap();
            path
        }
    }

    impl Drop for Sandbox {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    fn context(sandbox: &Sandbox) -> Context {
        let uuid: ExtensionUuid = UUID.parse().unwrap();
        let paths = ExtensionPaths::from_environment(
            &uuid,
            Some(sandbox.path("data").as_os_str()),
            None,
            Some(sandbox.path("system").as_os_str()),
        )
        .unwrap();
        Context::with_paths(paths, sandbox.path("registry-base/extstream"))
    }

    /// A trusted executable and its package, laid out like a manual install.
    fn installation(sandbox: &Sandbox, label: &str, version: &str) -> Installation {
        let directory = sandbox.dir(&format!("bin-{label}"));
        let executable = directory.join("extstream");
        fs::write(&executable, b"#!/bin/sh\n").unwrap();
        fs::set_permissions(&executable, Permissions::from_mode(0o755)).unwrap();
        fs::write(directory.join("companion.zip"), b"package").unwrap();
        fs::set_permissions(
            directory.join("companion.zip"),
            Permissions::from_mode(0o644),
        )
        .unwrap();
        companion_location::resolve(&fs::canonicalize(&executable).unwrap(), None, version).unwrap()
    }

    fn bundle() -> VerifiedBundle {
        companion_bundle::verify_fixture_for_tests().unwrap()
    }

    fn names(directory: &Path) -> Vec<String> {
        let mut names: Vec<String> = match fs::read_dir(directory) {
            Ok(entries) => entries
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect(),
            Err(_) => Vec::new(),
        };
        names.sort();
        names
    }

    fn fixed_names() -> Vec<String> {
        let mut names: Vec<String> = FILES.iter().map(|name| name.to_string()).collect();
        names.sort();
        names
    }

    fn scope(ctx: &Context) -> Scope {
        ctx.scope().unwrap()
    }

    fn assert_installed_exactly(ctx: &Context, bundle: &VerifiedBundle, exe: &Installation) {
        let scope = scope(ctx);
        assert_eq!(names(&scope.destination), fixed_names());
        let config = companion_bundle::render_config(exe.executable()).unwrap();
        for (name, bytes) in tree_files(bundle, &config) {
            assert_eq!(
                fs::read(scope.destination.join(name)).unwrap(),
                bytes,
                "{name}"
            );
            let mode = fs::metadata(scope.destination.join(name)).unwrap().mode() & 0o777;
            assert_eq!(mode, FILE_MODE, "{name}");
        }
        let mode = fs::metadata(&scope.destination).unwrap().mode() & 0o777;
        assert_eq!(mode, DIRECTORY_MODE);
        let receipt = read_receipt(&scope).unwrap().expect("receipt");
        assert_eq!(receipt.tree.package_version, bundle.version());
        assert_eq!(receipt.tree.executable, exe.executable());
        assert_eq!(
            Some(receipt.tree.tree_sha256),
            observe_tree(&scope.destination).unwrap()
        );
        assert_eq!(names(&scope.state), ["receipt.json"]);
    }

    fn assert_refused(ctx: &Context, bundle: &VerifiedBundle, exe: &Installation) {
        assert!(preflight_install(ctx, exe).is_err(), "preflight accepted");
        assert!(
            install_or_refresh(ctx, bundle, exe).is_err(),
            "install accepted"
        );
        assert!(remove(ctx).is_err(), "remove accepted");
    }

    fn live_tree(ctx: &Context) -> PathBuf {
        scope(ctx).destination
    }

    fn state_dir(ctx: &Context) -> PathBuf {
        scope(ctx).state
    }

    #[test]
    fn fresh_install_writes_exact_tree_receipt_and_no_other_state() {
        let sandbox = Sandbox::new("exact");
        let ctx = context(&sandbox);
        let bundle = bundle();
        let exe = installation(&sandbox, "a", "1.3.1");
        assert_eq!(preflight_install(&ctx, &exe).unwrap(), Plan::Install);
        assert_eq!(
            install_or_refresh(&ctx, &bundle, &exe).unwrap(),
            Plan::Install
        );
        assert_installed_exactly(&ctx, &bundle, &exe);
        assert_eq!(
            names(&sandbox.path("data")),
            ["extstream-companion-install", "gnome-shell"]
        );
        assert_eq!(names(&sandbox.path("data/gnome-shell")), ["extensions"]);
        assert!(
            !sandbox.path("registry-base").exists(),
            "registry was created"
        );
    }

    #[test]
    fn repeated_install_is_idempotent_and_leaves_no_intent() {
        let sandbox = Sandbox::new("idempotent");
        let ctx = context(&sandbox);
        let bundle = bundle();
        let exe = installation(&sandbox, "a", "1.3.1");
        install_or_refresh(&ctx, &bundle, &exe).unwrap();
        let receipt = fs::read(state_dir(&ctx).join(RECEIPT)).unwrap();
        assert_eq!(
            install_or_refresh(&ctx, &bundle, &exe).unwrap(),
            Plan::Unchanged
        );
        assert_eq!(fs::read(state_dir(&ctx).join(RECEIPT)).unwrap(), receipt);
        assert_installed_exactly(&ctx, &bundle, &exe);
    }

    #[test]
    fn same_version_new_canonical_path_refreshes_the_tree() {
        let sandbox = Sandbox::new("same-version");
        let ctx = context(&sandbox);
        let bundle = bundle();
        let first = installation(&sandbox, "a", "1.3.1");
        install_or_refresh(&ctx, &bundle, &first).unwrap();
        let second = installation(&sandbox, "b", "1.3.1");
        assert_eq!(preflight_install(&ctx, &second).unwrap(), Plan::Refresh);
        assert_eq!(
            install_or_refresh(&ctx, &bundle, &second).unwrap(),
            Plan::Refresh
        );
        assert_installed_exactly(&ctx, &bundle, &second);
    }

    #[test]
    fn predecessor_with_a_gone_executable_refreshes_from_its_receipt() {
        let sandbox = Sandbox::new("predecessor");
        let ctx = context(&sandbox);
        let old_bundle = companion_bundle::synthetic_for_tests("1.3.0").unwrap();
        let old = installation(&sandbox, "old", "1.3.0");
        install_or_refresh(&ctx, &old_bundle, &old).unwrap();
        fs::remove_dir_all(sandbox.path("bin-old")).unwrap();
        let bundle = bundle();
        let exe = installation(&sandbox, "new", "1.3.1");
        assert_eq!(
            install_or_refresh(&ctx, &bundle, &exe).unwrap(),
            Plan::Refresh
        );
        assert_installed_exactly(&ctx, &bundle, &exe);
    }

    #[test]
    fn removal_takes_the_recognized_tree_and_receipt_then_is_idempotent() {
        let sandbox = Sandbox::new("remove");
        let ctx = context(&sandbox);
        assert_eq!(preflight_remove(&ctx).unwrap(), Plan::Absent);
        assert_eq!(remove(&ctx).unwrap(), Plan::Absent);
        assert!(!sandbox.path("data/extstream-companion-install").exists());
        let bundle = bundle();
        let exe = installation(&sandbox, "a", "1.3.1");
        install_or_refresh(&ctx, &bundle, &exe).unwrap();
        assert_eq!(preflight_remove(&ctx).unwrap(), Plan::Remove);
        assert_eq!(remove(&ctx).unwrap(), Plan::Remove);
        assert!(!live_tree(&ctx).exists());
        assert_eq!(names(&state_dir(&ctx)), Vec::<String>::new());
        assert_eq!(remove(&ctx).unwrap(), Plan::Absent);
    }

    #[test]
    fn existing_tree_without_receipt_is_never_adopted_or_overwritten() {
        let sandbox = Sandbox::new("adopt");
        let ctx = context(&sandbox);
        let bundle = bundle();
        let exe = installation(&sandbox, "a", "1.3.1");
        let live = live_tree(&ctx);
        DirBuilder::new()
            .mode(0o755)
            .recursive(true)
            .create(&live)
            .unwrap();
        fs::write(live.join("extension.js"), b"user code").unwrap();
        assert_refused(&ctx, &bundle, &exe);
        assert_eq!(fs::read(live.join("extension.js")).unwrap(), b"user code");
        assert!(!sandbox.path("data/extstream-companion-install").exists());
    }

    #[test]
    fn receipt_with_a_missing_tree_fails_closed() {
        let sandbox = Sandbox::new("missing-tree");
        let ctx = context(&sandbox);
        let bundle = bundle();
        let exe = installation(&sandbox, "a", "1.3.1");
        install_or_refresh(&ctx, &bundle, &exe).unwrap();
        fs::remove_dir_all(live_tree(&ctx)).unwrap();
        assert_refused(&ctx, &bundle, &exe);
        assert!(state_dir(&ctx).join(RECEIPT).exists());
    }

    #[test]
    fn tampered_or_extra_or_missing_tree_content_is_refused_without_changes() {
        let bundle = bundle();
        for (label, mutate) in [
            ("tampered", 0usize),
            ("extra", 1),
            ("missing", 2),
            ("symlink", 3),
            ("hardlink", 4),
            ("mode", 5),
            ("fifo", 6),
        ] {
            let sandbox = Sandbox::new(label);
            let ctx = context(&sandbox);
            let exe = installation(&sandbox, "a", "1.3.1");
            install_or_refresh(&ctx, &bundle, &exe).unwrap();
            let live = live_tree(&ctx);
            match mutate {
                0 => fs::write(live.join("extension.js"), b"tampered").unwrap(),
                1 => fs::write(live.join("extra.js"), b"extra").unwrap(),
                2 => fs::remove_file(live.join("prefs.js")).unwrap(),
                3 => {
                    fs::remove_file(live.join("prefs.js")).unwrap();
                    std::os::unix::fs::symlink(live.join("LICENSE"), live.join("prefs.js"))
                        .unwrap();
                }
                4 => {
                    fs::remove_file(live.join("prefs.js")).unwrap();
                    fs::hard_link(live.join("LICENSE"), live.join("prefs.js")).unwrap();
                }
                5 => fs::set_permissions(live.join("extension.js"), Permissions::from_mode(0o666))
                    .unwrap(),
                _ => {
                    fs::remove_file(live.join("prefs.js")).unwrap();
                    nix::unistd::mkfifo(
                        &live.join("prefs.js"),
                        nix::sys::stat::Mode::S_IRUSR | nix::sys::stat::Mode::S_IWUSR,
                    )
                    .unwrap();
                }
            }
            let before = names(&live);
            assert_refused(&ctx, &bundle, &exe);
            assert_eq!(names(&live), before, "{label} changed the tree");
            assert!(
                state_dir(&ctx).join(RECEIPT).exists(),
                "{label} dropped receipt"
            );
        }
    }

    #[test]
    fn tampered_receipts_are_refused_and_never_overwritten() {
        let bundle = bundle();
        type Mutation = fn(String) -> Vec<u8>;
        let variants: Vec<(&str, Mutation)> = vec![
            ("extra field", |text| {
                text.replacen("\"version\":1", "\"version\":1,\"extra\":true", 1)
                    .into_bytes()
            }),
            ("other uuid", |text| {
                text.replacen(UUID, "other@example.org", 1).into_bytes()
            }),
            ("other version", |text| {
                text.replacen("\"version\":1", "\"version\":2", 1)
                    .into_bytes()
            }),
            ("truncated", |text| {
                text.as_bytes()[..text.len() - 4].to_vec()
            }),
            ("duplicate key", |text| {
                text.replacen("{", "{\"version\":1,", 1).into_bytes()
            }),
        ];
        for (label, mutate) in variants {
            let sandbox = Sandbox::new("receipt-tamper");
            let ctx = context(&sandbox);
            let exe = installation(&sandbox, "a", "1.3.1");
            install_or_refresh(&ctx, &bundle, &exe).unwrap();
            let receipt = state_dir(&ctx).join(RECEIPT);
            let text = String::from_utf8(fs::read(&receipt).unwrap()).unwrap();
            let tampered = mutate(text);
            fs::write(&receipt, &tampered).unwrap();
            assert_refused(&ctx, &bundle, &exe);
            assert_eq!(
                fs::read(&receipt).unwrap(),
                tampered,
                "{label} was overwritten"
            );
        }
    }

    #[test]
    fn receipt_links_modes_and_types_are_refused() {
        let bundle = bundle();
        let sandbox = Sandbox::new("receipt-links");
        let ctx = context(&sandbox);
        let exe = installation(&sandbox, "a", "1.3.1");
        install_or_refresh(&ctx, &bundle, &exe).unwrap();
        let receipt = state_dir(&ctx).join(RECEIPT);
        let original = fs::read(&receipt).unwrap();

        fs::hard_link(&receipt, sandbox.path("alias.json")).unwrap();
        assert_refused(&ctx, &bundle, &exe);
        fs::remove_file(sandbox.path("alias.json")).unwrap();

        fs::set_permissions(&receipt, Permissions::from_mode(0o644)).unwrap();
        assert_refused(&ctx, &bundle, &exe);
        fs::set_permissions(&receipt, Permissions::from_mode(0o600)).unwrap();

        fs::rename(&receipt, sandbox.path("moved.json")).unwrap();
        std::os::unix::fs::symlink(sandbox.path("moved.json"), &receipt).unwrap();
        assert_refused(&ctx, &bundle, &exe);
        fs::remove_file(&receipt).unwrap();
        fs::rename(sandbox.path("moved.json"), &receipt).unwrap();
        assert_eq!(fs::read(&receipt).unwrap(), original);
        assert_installed_exactly(&ctx, &bundle, &exe);
    }

    #[test]
    fn unknown_candidate_content_is_preserved_and_never_blindly_removed() {
        let bundle = bundle();
        let sandbox = Sandbox::new("candidate-unknown");
        let ctx = context(&sandbox);
        let exe = installation(&sandbox, "a", "1.3.1");
        let candidate = state_dir(&ctx).join(CANDIDATE);
        DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&candidate)
            .unwrap();
        fs::write(candidate.join("notes.txt"), b"keep").unwrap();
        assert!(install_or_refresh(&ctx, &bundle, &exe).is_err());
        assert_eq!(fs::read(candidate.join("notes.txt")).unwrap(), b"keep");
        assert!(!live_tree(&ctx).exists());
    }

    #[test]
    fn unrecognized_intent_is_preserved_for_inspection() {
        let bundle = bundle();
        let sandbox = Sandbox::new("intent-unknown");
        let ctx = context(&sandbox);
        let exe = installation(&sandbox, "a", "1.3.1");
        install_or_refresh(&ctx, &bundle, &exe).unwrap();
        let intent = state_dir(&ctx).join(INTENT);
        fs::write(&intent, b"{\"format\":\"other\"}").unwrap();
        assert_refused(&ctx, &bundle, &exe);
        assert_eq!(fs::read(&intent).unwrap(), b"{\"format\":\"other\"}");
    }

    #[test]
    fn system_and_pending_conflicts_are_refused_without_writes() {
        let bundle = bundle();
        for (label, path) in [
            (
                "system",
                "system/gnome-shell/extensions/extstream@vyachean.github.io",
            ),
            (
                "pending",
                "data/gnome-shell/extension-updates/extstream@vyachean.github.io",
            ),
        ] {
            let sandbox = Sandbox::new(label);
            let ctx = context(&sandbox);
            let exe = installation(&sandbox, "a", "1.3.1");
            sandbox.dir(path);
            assert!(install_or_refresh(&ctx, &bundle, &exe).is_err(), "{label}");
            assert!(
                !sandbox.path("data/extstream-companion-install").exists(),
                "{label}"
            );
            assert!(
                !sandbox.path("data/gnome-shell/extensions").exists(),
                "{label}"
            );
        }
    }

    #[test]
    fn unsafe_state_locations_are_refused() {
        let bundle = bundle();

        let sandbox = Sandbox::new("state-symlink");
        let ctx = context(&sandbox);
        let exe = installation(&sandbox, "a", "1.3.1");
        let elsewhere = sandbox.dir("elsewhere");
        std::os::unix::fs::symlink(&elsewhere, sandbox.path("data/extstream-companion-install"))
            .unwrap();
        assert!(install_or_refresh(&ctx, &bundle, &exe).is_err());
        assert_eq!(names(&elsewhere), Vec::<String>::new());

        let sandbox = Sandbox::new("state-mode");
        let ctx = context(&sandbox);
        let exe = installation(&sandbox, "a", "1.3.1");
        let state = sandbox.dir("data/extstream-companion-install");
        fs::set_permissions(&state, Permissions::from_mode(0o755)).unwrap();
        assert_refused(&ctx, &bundle, &exe);
        assert_eq!(names(&state), Vec::<String>::new());

        let sandbox = Sandbox::new("state-registry");
        let exe = installation(&sandbox, "a", "1.3.1");
        let uuid: ExtensionUuid = UUID.parse().unwrap();
        let paths = ExtensionPaths::from_environment(
            &uuid,
            Some(sandbox.path("data").as_os_str()),
            None,
            Some(sandbox.path("system").as_os_str()),
        )
        .unwrap();
        let overlapping = Context::with_paths(
            paths,
            sandbox.path("data/extstream-companion-install/extstream"),
        );
        assert!(install_or_refresh(&overlapping, &bundle, &exe).is_err());
        assert!(!sandbox.path("data/extstream-companion-install").exists());
    }

    #[test]
    fn candidate_faults_leave_no_destination_and_retry_completes() {
        let bundle = bundle();
        for point in [
            "companion-candidate-write",
            "companion-candidate-sync",
            "intent-write",
            "intent-file-sync",
            "intent-rename",
            "intent-dir-sync",
        ] {
            let sandbox = Sandbox::new("fault-candidate");
            let ctx = context(&sandbox);
            let exe = installation(&sandbox, "a", "1.3.1");
            crate::faults::arm(point);
            assert!(install_or_refresh(&ctx, &bundle, &exe).is_err(), "{point}");
            assert!(crate::faults::consumed(), "{point} not reached");
            assert!(!live_tree(&ctx).exists(), "{point} published a tree");
            install_or_refresh(&ctx, &bundle, &exe)
                .unwrap_or_else(|error| panic!("{point}: {error}"));
            assert_installed_exactly(&ctx, &bundle, &exe);
        }
    }

    #[test]
    fn fresh_install_faults_resume_to_the_exact_tree() {
        let bundle = bundle();
        for point in [
            "tree-rename",
            "tree-source-sync",
            "tree-target-sync",
            "receipt-write",
            "receipt-file-sync",
            "receipt-rename",
            "receipt-dir-sync",
            "companion-intent-remove",
        ] {
            let sandbox = Sandbox::new("fault-fresh");
            let ctx = context(&sandbox);
            let exe = installation(&sandbox, "a", "1.3.1");
            crate::faults::arm(point);
            assert!(install_or_refresh(&ctx, &bundle, &exe).is_err(), "{point}");
            assert!(crate::faults::consumed(), "{point} not reached");
            install_or_refresh(&ctx, &bundle, &exe)
                .unwrap_or_else(|error| panic!("{point}: {error}"));
            assert_installed_exactly(&ctx, &bundle, &exe);
        }
    }

    #[test]
    fn refresh_faults_resume_and_never_clobber_the_previous_tree() {
        let bundle = bundle();
        for point in [
            "tree-rename",
            "tree-source-sync",
            "tree-target-sync",
            "receipt-write",
            "receipt-rename",
            "receipt-dir-sync",
            "companion-tree-remove",
            "companion-intent-remove",
        ] {
            let sandbox = Sandbox::new("fault-refresh");
            let ctx = context(&sandbox);
            let first = installation(&sandbox, "a", "1.3.1");
            install_or_refresh(&ctx, &bundle, &first).unwrap();
            let second = installation(&sandbox, "b", "1.3.1");
            crate::faults::arm(point);
            assert!(
                install_or_refresh(&ctx, &bundle, &second).is_err(),
                "{point}"
            );
            assert!(crate::faults::consumed(), "{point} not reached");
            install_or_refresh(&ctx, &bundle, &second)
                .unwrap_or_else(|error| panic!("{point}: {error}"));
            assert_installed_exactly(&ctx, &bundle, &second);
        }
    }

    #[test]
    fn removal_faults_resume_to_absent_state() {
        let bundle = bundle();
        for point in [
            "tree-rename",
            "tree-source-sync",
            "tree-target-sync",
            "companion-receipt-remove",
            "companion-tree-remove",
            "intent-write",
            "intent-rename",
            "companion-intent-remove",
        ] {
            let sandbox = Sandbox::new("fault-remove");
            let ctx = context(&sandbox);
            let exe = installation(&sandbox, "a", "1.3.1");
            install_or_refresh(&ctx, &bundle, &exe).unwrap();
            crate::faults::arm(point);
            assert!(remove(&ctx).is_err(), "{point}");
            assert!(crate::faults::consumed(), "{point} not reached");
            remove(&ctx).unwrap_or_else(|error| panic!("{point}: {error}"));
            assert!(!live_tree(&ctx).exists(), "{point}");
            assert_eq!(names(&state_dir(&ctx)), Vec::<String>::new(), "{point}");
            assert_eq!(remove(&ctx).unwrap(), Plan::Absent);
        }
    }
}
