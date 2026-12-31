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
//! committed identity of the installed tree, with exact per-member lengths and
//! SHA-256 digests), `stage.json` (the ownership record of the staging slot,
//! written before the candidate exists and bound to the new build before any
//! rename), `intent.json` (the journal of one
//! transition, present only while it is in progress) and a `candidate`
//! directory: the tree being built, or the displaced old tree after an exchange
//! or removal.
//!
//! Recognition. A live tree is the companion only when a valid receipt names
//! the same destination, the tree has exactly the current fixed names or an
//! explicitly recognized historical seven-name layout, all with safe
//! owner, mode (0644 files) and link count, its fingerprint equals the receipt,
//! and every member matches the receipt's exact name, length and SHA-256.
//! Nothing else, including an existing tree without a receipt, is adopted or
//! replaced. Reconcile applies the same exact check to the old and new trees
//! before any rename or deletion.
//!
//! Ownership. Only content that matches a recorded identity is ever deleted. A
//! candidate is owned when a stage record or an intent names it and every
//! present member matches that record's exact name, length and SHA-256. Anything
//! else, including a candidate without an owning record, a modified or extra
//! member, or an unexpected type, is preserved byte for byte and refused.
//!
//! Recovery. Every transition is a short sequence of observable states. Each
//! step reads the live tree, the receipt, the stage and the candidate, then
//! either performs the next step or refuses with the observed conflict. A retry
//! after any interruption resumes at the same point.
//!
//! Caller sequence. (1) `Context::from_environment`. (2) The caller performs its
//! session, registry, system and identity checks. (3) `pending` is read-only and
//! needs no lock. (4) If it is not `Pending::Clear`, the caller takes the
//! registry lock and calls `recover`. (5) `preflight_install` and
//! `preflight_remove` are read-only and refuse while work is pending. (6) Under
//! the lock, `install_or_refresh` or `remove`, which also complete recorded work
//! first.
//!
//! Limits. Observations are point-in-time and do not exclude same-user writers.
//! Foreign-UID ownership and cross-device refusal need a second UID or a mount
//! and are not exercised by unit tests. The receipt authenticates previously
//! installed content only; it does not prove release provenance. A truncated
//! member left by an interrupted construction is refused, not repaired; it
//! needs inspection and removal of the private candidate by hand.

use std::ffi::OsStr;
use std::fmt::Display;
use std::fs::{self, DirBuilder, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::companion_bundle::{
    self, CompanionError, FILES, MAX_FILE_BYTES, VerifiedBundle, numeric_version,
};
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
const STAGE: &str = "stage.json";
const CANDIDATE: &str = "candidate";
const RECEIPT_FORMAT: &str = "extstream-companion-receipt";
const INTENT_FORMAT: &str = "extstream-companion-intent";
const STAGE_FORMAT: &str = "extstream-companion-stage";
const RECORD_VERSION: u32 = 1;
/// Records are stored with one trailing newline; the reader bounds the total.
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

/// Read-only summary of recorded lifecycle work.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pending {
    /// No journal, no stage record and no candidate content.
    Clear,
    /// A stage record without a journal: an interrupted construction. Recovery
    /// discards it only when the candidate matches the record exactly.
    Staging,
    /// A journal records an install or removal in progress.
    Transition,
}

/// One exact member of a tree: its fixed name, length and content digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Member {
    name: String,
    len: u64,
    sha256: Sha256Digest,
}

/// The inputs that define a tree, known before its fingerprint is computed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Build {
    package_version: String,
    executable: PathBuf,
    // Old receipts did not bind the launcher bytes. They remain readable for
    // explicit refresh/removal, but cannot authorize a link launch.
    #[serde(default)]
    executable_sha256: Option<Sha256Digest>,
    members: Vec<Member>,
}

impl Build {
    fn check(&self) -> Result<(), CompanionError> {
        numeric_version(&self.package_version)?;
        companion_bundle::render_config(&self.executable)?;
        let malformed = || CompanionError::new("The companion member list is malformed");
        const LEGACY_FILES: [&str; 7] = [
            "metadata.json",
            "extension.js",
            "prefs.js",
            "client.js",
            "poll.js",
            "config.js",
            "LICENSE",
        ];
        let names: Vec<&str> = self
            .members
            .iter()
            .map(|member| member.name.as_str())
            .collect();
        let current = names == FILES;
        let legacy_version = matches!(
            self.package_version.as_str(),
            "1.4.0" | "1.4.1" | "1.4.2" | "1.4.3"
        );
        let legacy = legacy_version && names == LEGACY_FILES;
        if !current && !legacy {
            return Err(malformed());
        }
        for member in &self.members {
            if member.len > MAX_FILE_BYTES {
                return Err(malformed());
            }
        }
        Ok(())
    }
}

/// A verified, recognized installation as recorded by the receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Tree {
    build: Build,
    tree_sha256: Sha256Digest,
}

impl Tree {
    fn check(&self) -> Result<(), CompanionError> {
        self.build.check()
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

/// Ownership of the staging slot, written before the candidate is created.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stage {
    format: String,
    version: u32,
    uuid: ExtensionUuid,
    destination: PathBuf,
    build: Build,
}

impl Stage {
    fn check(&self, destination: &Path) -> Result<(), CompanionError> {
        if self.format != STAGE_FORMAT
            || self.version != RECORD_VERSION
            || self.uuid.as_str() != UUID
            || self.destination != destination
        {
            return Err(invalid_record("stage"));
        }
        self.build.check()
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

/// Report what an install would do without changing anything. `Refresh` means
/// a recognized companion exists; the mutating call reports `Unchanged` when
/// the rebuilt bytes match. Refuses while recorded work is pending.
pub fn preflight_install(
    ctx: &Context,
    installation: &Installation,
) -> Result<Plan, CompanionError> {
    let scope = ctx.scope()?;
    require_clear(&scope)?;
    companion_bundle::render_config(installation.executable())?;
    Ok(match current(&scope)? {
        Current::Absent => Plan::Install,
        Current::Recognized(_) => Plan::Refresh,
    })
}

/// Report what removal would do without changing anything. Refuses while
/// recorded work is pending.
pub fn preflight_remove(ctx: &Context) -> Result<Plan, CompanionError> {
    let scope = ctx.scope()?;
    require_clear(&scope)?;
    Ok(match current(&scope)? {
        Current::Absent => Plan::Absent,
        Current::Recognized(_) => Plan::Remove,
    })
}

/// Refuse a previous tree recorded in the companion UUID's source workspace.
/// That tree belongs to a tracked source; setup and unsetup never adopt or
/// remove it. Read-only.
pub fn check_previous_absent(
    paths: &ExtensionPaths,
    uuid: &ExtensionUuid,
) -> Result<(), CompanionError> {
    let layout = paths.installation_layout(uuid).map_err(to_error)?;
    match crate::gnome::presence(&layout.previous(uuid)).map_err(to_error)? {
        crate::gnome::Presence::Missing => Ok(()),
        _ => Err(CompanionError::new(
            "A previous workspace tree exists for the companion UUID; inspect and move it before changing the companion",
        )),
    }
}

/// Read-only description of recorded work. Run it after the caller's session,
/// registry, system and identity checks, and without taking the lock.
pub fn pending(ctx: &Context) -> Result<Pending, CompanionError> {
    pending_in(&ctx.scope()?)
}

/// Complete or discard recorded work under the caller's registry lock. Every
/// step verifies the observed state first; unknown content is preserved.
pub fn recover(ctx: &Context) -> Result<(), CompanionError> {
    let scope = ctx.scope()?;
    reconcile(&scope)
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
    let build = Build {
        package_version: bundle.version().to_owned(),
        executable: installation.executable().to_path_buf(),
        executable_sha256: Some(executable_digest(installation.executable())?),
        members: members_of(&files),
    };
    build.check()?;
    let digest = build_candidate(&scope, &build, &files)?;
    if old.as_ref().is_some_and(|old| old.tree_sha256 == digest) {
        remove_owned(&scope.candidate(), &build.members)?;
        remove_stage(&scope)?;
        return Ok(Plan::Unchanged);
    }
    ensure_extension_parent(&scope)?;
    let new = Tree {
        build,
        tree_sha256: digest,
    };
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

/// Refresh only an already recognized companion from a verified package that
/// is not older. Equal versions still compare exact candidate bytes so a
/// changed stable-launcher target is repaired; absence never installs a tree.
pub fn refresh_if_newer(
    ctx: &Context,
    bundle: &VerifiedBundle,
    installation: &Installation,
) -> Result<Plan, CompanionError> {
    let scope = ctx.scope()?;
    require_clear(&scope)?;
    let Current::Recognized(receipt) = current(&scope)? else {
        return Ok(Plan::Absent);
    };
    match compare_versions(bundle.version(), &receipt.tree.build.package_version)? {
        std::cmp::Ordering::Less => {
            return Err(CompanionError::new(
                "The verified companion package is older than the installed companion; automatic refresh refused",
            ));
        }
        // Equal semantic package versions are still checked by the installer:
        // a stable launcher may now resolve to a different canonical keg, or
        // the receipt may describe older compiled members with the same label.
        // Its exact candidate comparison makes this either a safe refresh or
        // a byte-identical no-op.
        std::cmp::Ordering::Equal | std::cmp::Ordering::Greater => {}
    }
    install_or_refresh(ctx, bundle, installation)
}

fn compare_versions(
    candidate: &str,
    installed: &str,
) -> Result<std::cmp::Ordering, CompanionError> {
    fn parts(value: &str) -> Option<[u64; 3]> {
        let mut pieces = value.split('.');
        let result = [
            pieces.next()?.parse().ok()?,
            pieces.next()?.parse().ok()?,
            pieces.next()?.parse().ok()?,
        ];
        (pieces.next().is_none()).then_some(result)
    }
    let candidate = parts(candidate).ok_or_else(|| invalid_record("package version"))?;
    let installed = parts(installed).ok_or_else(|| invalid_record("receipt package version"))?;
    Ok(candidate.cmp(&installed))
}

/// Remove the recognized companion tree and receipt. Absent state is a no-op.
pub fn remove(ctx: &Context) -> Result<Plan, CompanionError> {
    let scope = ctx.scope()?;
    reconcile(&scope)?;
    match current(&scope)? {
        Current::Absent => Ok(Plan::Absent),
        Current::Recognized(receipt) => {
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

enum Current {
    Absent,
    Recognized(Box<Receipt>),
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
            if digest == receipt.tree.tree_sha256 && exact_tree(&scope.destination, &receipt.tree)?
            {
                Ok(Current::Recognized(Box::new(receipt)))
            } else {
                Err(CompanionError::new(format!(
                    "{} does not match its companion receipt; refusing to overwrite or remove it",
                    scope.destination.display()
                )))
            }
        }
    }
}

/// Return the installed standalone link module only when the complete live tree
/// still matches its private receipt. The caller may then execute this fixed
/// entrypoint with the verified system GJS binary.
pub fn recognized_install_link(
    ctx: &Context,
    bundle: &VerifiedBundle,
    executable: &Path,
) -> Result<PathBuf, CompanionError> {
    let scope = ctx.scope()?;
    require_clear(&scope)?;
    let config = companion_bundle::render_config(executable)?;
    let executable_sha256 = executable_digest(executable)?;
    let expected_members = members_of(&tree_files(bundle, &config));
    let expected_app = bundle
        .file("install-link-app.js")
        .ok_or_else(|| CompanionError::new("The verified package has no install-link app"))?;
    match current(&scope)? {
        Current::Recognized(receipt)
            if receipt.tree.build.package_version == bundle.version()
                && receipt.tree.build.executable == executable
                && receipt.tree.build.executable_sha256 == Some(executable_sha256)
                && receipt.tree.build.members == expected_members =>
        {
            let entrypoint = scope.destination.join("install-link-app.js");
            let file = OpenOptions::new()
                .read(true)
                .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
                .open(&entrypoint)
                .map_err(|_| CompanionError::new("The installed link app is unavailable"))?;
            let metadata = file
                .metadata()
                .map_err(|_| CompanionError::new("The installed link app is unavailable"))?;
            if !metadata.is_file()
                || metadata.nlink() != 1
                || metadata.mode() & 0o022 != 0
                || metadata.len() > MAX_FILE_BYTES
            {
                return Err(CompanionError::new(
                    "The installed link app has unsafe file metadata",
                ));
            }
            let mut bytes = Vec::with_capacity(metadata.len() as usize);
            file.take(MAX_FILE_BYTES + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| CompanionError::new("The installed link app is unreadable"))?;
            if bytes.len() as u64 > MAX_FILE_BYTES {
                return Err(CompanionError::new(
                    "The installed link app exceeds its size limit",
                ));
            }
            if bytes != expected_app {
                return Err(CompanionError::new(
                    "The installed link app differs from the verified running package",
                ));
            }
            Ok(entrypoint)
        }
        Current::Recognized(_) => Err(CompanionError::new(
            "The installed Extstream companion or its executable-bound configuration is stale; run extstream refresh-companion.",
        )),
        Current::Absent => Err(CompanionError::new(
            "The Extstream companion is not installed; run extstream setup.",
        )),
    }
}

/// Hash a launcher without following its final path component or allowing an
/// unbounded file read. The receipt binds both its canonical path and bytes.
fn executable_digest(path: &Path) -> Result<Sha256Digest, CompanionError> {
    use std::io::Read;
    use std::os::unix::fs::MetadataExt;

    const MAX_EXECUTABLE_BYTES: u64 = 128 * 1024 * 1024;
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| CompanionError::new("The trusted Extstream executable is unavailable"))?;
    let metadata = file
        .metadata()
        .map_err(|_| CompanionError::new("The trusted Extstream executable is unavailable"))?;
    if !metadata.is_file()
        || metadata.nlink() != 1
        || metadata.mode() & 0o022 != 0
        || metadata.mode() & 0o111 == 0
        || metadata.len() > MAX_EXECUTABLE_BYTES
    {
        return Err(CompanionError::new(
            "The trusted Extstream executable has unsafe file metadata",
        ));
    }
    let mut hasher = Sha256::new();
    let mut total = 0u64;
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let count = file
            .read(&mut buffer)
            .map_err(|_| CompanionError::new("The trusted Extstream executable is unreadable"))?;
        if count == 0 {
            break;
        }
        total = total.saturating_add(count as u64);
        if total > MAX_EXECUTABLE_BYTES {
            return Err(CompanionError::new(
                "The trusted Extstream executable exceeds its size limit",
            ));
        }
        hasher.update(&buffer[..count]);
    }
    Ok(Sha256Digest::from_bytes(hasher.finalize().into()))
}

fn pending_in(scope: &Scope) -> Result<Pending, CompanionError> {
    if read_intent(scope)?.is_some() {
        return Ok(Pending::Transition);
    }
    if read_stage(scope)?.is_some() {
        return Ok(Pending::Staging);
    }
    if candidate_absent(scope)? {
        Ok(Pending::Clear)
    } else {
        Err(foreign_staging())
    }
}

fn require_clear(scope: &Scope) -> Result<(), CompanionError> {
    match pending_in(scope)? {
        Pending::Clear => Ok(()),
        Pending::Staging | Pending::Transition => Err(CompanionError::new(
            "A recorded companion install or removal is pending; rerun the explicit companion setup or unsetup to complete or discard it, then retry",
        )),
    }
}

/// Complete a recorded transition one observed step at a time.
fn reconcile(scope: &Scope) -> Result<(), CompanionError> {
    for _ in 0..MAX_STEPS {
        let Some(intent) = read_intent(scope)? else {
            return settle_stage(scope);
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

/// With no journal, the only recorded work is a stage record and the candidate
/// it names. Exactly owned content is discarded; anything else is preserved.
fn settle_stage(scope: &Scope) -> Result<(), CompanionError> {
    match read_stage(scope)? {
        None => {
            if candidate_absent(scope)? {
                Ok(())
            } else {
                Err(foreign_staging())
            }
        }
        Some(stage) => {
            remove_owned(&scope.candidate(), &stage.build.members)?;
            remove_stage(scope)
        }
    }
}

fn install_step(scope: &Scope, intent: &Intent) -> Result<(), CompanionError> {
    let new = intent
        .new
        .as_ref()
        .ok_or_else(|| invalid_record("intent"))?;
    let old = intent.old.as_ref();
    let live = observe_live(&scope.destination)?;
    let receipt = read_receipt(scope)?.map(|receipt| receipt.tree);
    let stage = read_stage(scope)?;
    if live == Some(new.tree_sha256) {
        if !exact_tree(&scope.destination, new)? {
            return Err(conflict(
                "the installed tree does not match the recorded install",
            ));
        }
        let staged = match &stage {
            Some(stage) if stage.build == new.build => true,
            Some(_) => {
                return Err(conflict(
                    "the staging record does not match the recorded install",
                ));
            }
            // Stage is removed only after the new receipt is committed and the
            // displaced candidate has been cleaned up.
            None => false,
        };
        if !staged && (receipt.as_ref() != Some(new) || !candidate_absent(scope)?) {
            return Err(conflict(
                "the staging record is missing before the install completed",
            ));
        }
        if receipt.as_ref() != Some(new) {
            if receipt.as_ref() != old {
                return Err(conflict(
                    "the receipt does not match the recorded transition",
                ));
            }
            return write_receipt(scope, new);
        }
        if staged {
            match old {
                Some(old) => remove_owned(&scope.candidate(), &old.build.members)?,
                None => {
                    if !candidate_absent(scope)? {
                        return Err(conflict(
                            "unexpected staging content remains after the install",
                        ));
                    }
                }
            }
            remove_stage(scope)?;
        }
        return remove_intent(scope);
    }
    if live != old.map(|tree| tree.tree_sha256) || receipt.as_ref() != old {
        return Err(conflict(
            "the installed tree does not match the recorded transition",
        ));
    }
    if let Some(old) = old
        && !exact_tree(&scope.destination, old)?
    {
        return Err(conflict("the installed tree does not match its receipt"));
    }
    if !matches!(&stage, Some(stage) if stage.build == new.build) {
        return Err(conflict(
            "the staging record does not match the recorded install",
        ));
    }
    if !exact_tree(&scope.candidate(), new)? {
        return Err(conflict("the staged tree is missing or changed"));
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
    // A removal never writes a stage record, so any present one is unrelated.
    if read_stage(scope)?.is_some() {
        return Err(conflict(
            "an unrelated staging record is present during removal",
        ));
    }
    let live = observe_live(&scope.destination)?;
    let receipt = read_receipt(scope)?.map(|receipt| receipt.tree);
    match live {
        Some(digest) if digest == old.tree_sha256 => {
            if receipt.as_ref() != Some(old)
                || !candidate_absent(scope)?
                || !exact_tree(&scope.destination, old)?
            {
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
            remove_owned(&scope.candidate(), &old.build.members)?;
            remove_intent(scope)
        }
    }
}

/// Record the stage ownership, then build the complete tree in the candidate
/// slot. Leftovers are discarded only when every present member matches the
/// previous stage exactly; a candidate without a stage is refused.
fn build_candidate(
    scope: &Scope,
    build: &Build,
    files: &[(&'static str, Vec<u8>)],
) -> Result<Sha256Digest, CompanionError> {
    let path = scope.candidate();
    match read_stage(scope)? {
        Some(stage) => remove_owned(&path, &stage.build.members)?,
        None => {
            if !candidate_absent(scope)? {
                return Err(foreign_staging());
            }
        }
    }
    write_stage(scope, build)?;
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

/// Ownership of the candidate slot relative to one expected member list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Owned {
    /// The slot does not exist.
    Absent,
    /// A proper subset of the members, every present one exactly matching.
    Partial,
    /// All expected members, every one exactly matching.
    Full,
    /// Anything else: unknown names, types, modes, owners or bytes.
    Foreign,
}

fn owned_members(path: &Path, expected: &[Member]) -> Result<Owned, CompanionError> {
    let names: Vec<&str> = expected.iter().map(|member| member.name.as_str()).collect();
    let observed = shape_for(path, &names)?;
    match observed {
        Shape::Missing => return Ok(Owned::Absent),
        Shape::Invalid => return Ok(Owned::Foreign),
        Shape::Full | Shape::Subset => {}
    }
    for member in expected {
        let file = path.join(&member.name);
        match fs::symlink_metadata(&file) {
            Ok(_) => {
                if !member_matches(&file, member)? {
                    return Ok(Owned::Foreign);
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(to_error(error)),
        }
    }
    Ok(if observed == Shape::Full {
        Owned::Full
    } else {
        Owned::Partial
    })
}

/// Exact comparison of one present regular file with its recorded identity.
fn member_matches(file: &Path, member: &Member) -> Result<bool, CompanionError> {
    let meta = fs::symlink_metadata(file).map_err(to_error)?;
    if !meta.is_file() || meta.len() != member.len {
        return Ok(false);
    }
    let bytes = fs::read(file).map_err(to_error)?;
    Ok(digest_of(&bytes) == member.sha256)
}

/// Discard a candidate only when every present member is owned by `expected`.
/// Members are removed by fixed name, then the directory. Anything else is
/// preserved and refused before the first deletion.
fn remove_owned(path: &Path, expected: &[Member]) -> Result<(), CompanionError> {
    match owned_members(path, expected)? {
        Owned::Absent => return Ok(()),
        Owned::Foreign => return Err(modified_staging()),
        Owned::Partial | Owned::Full => {}
    }
    for member in expected {
        let file = path.join(&member.name);
        match fs::symlink_metadata(&file) {
            Ok(_) => {
                #[cfg(test)]
                crate::faults::hit("companion-tree-remove").map_err(to_error)?;
                fs::remove_file(&file).map_err(to_error)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(to_error(error)),
        }
    }
    fs::remove_dir(path).map_err(to_error)?;
    sync_directory(parent_of(path)?)
}

fn candidate_absent(scope: &Scope) -> Result<bool, CompanionError> {
    Ok(shape(&scope.candidate())? == Shape::Missing)
}

/// Exact identity of one complete tree: every member matches its recorded name,
/// length and digest, and the aggregate fingerprint equals the recorded digest.
fn exact_tree(path: &Path, tree: &Tree) -> Result<bool, CompanionError> {
    if owned_members(path, &tree.build.members)? != Owned::Full {
        return Ok(false);
    }
    Ok(observe_tree(path).map_err(to_error)? == Some(tree.tree_sha256))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shape {
    Missing,
    /// Exactly the expected fixed names, all safe regular files.
    Full,
    /// Some of the fixed names, all safe regular files.
    Subset,
    /// Anything else: unexpected names, links, FIFOs, unsafe modes or owners.
    Invalid,
}

/// Inspect a directory without following links. Only the expected member names
/// with safe regular-file attributes are accepted; any other entry is invalid.
fn shape(path: &Path) -> Result<Shape, CompanionError> {
    shape_for(path, &FILES)
}

fn shape_for(path: &Path, names: &[&str]) -> Result<Shape, CompanionError> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Shape::Missing),
        Err(error) => return Err(to_error(error)),
    };
    if !meta.is_dir() || !owned_by_user(&meta) || meta.mode() & 0o022 != 0 {
        return Ok(Shape::Invalid);
    }
    let mut present = vec![false; names.len()];
    for entry in fs::read_dir(path).map_err(to_error)? {
        let entry = entry.map_err(to_error)?;
        let name = entry.file_name();
        let Some(index) = names
            .iter()
            .position(|known| name.as_os_str() == OsStr::new(known))
        else {
            return Ok(Shape::Invalid);
        };
        let member = entry.metadata().map_err(to_error)?;
        if !member.is_file()
            || member.nlink() != 1
            || !owned_by_user(&member)
            || member.mode() & 0o777 != FILE_MODE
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

fn read_stage(scope: &Scope) -> Result<Option<Stage>, CompanionError> {
    let Some(bytes) = read_record(&scope.state.join(STAGE), "stage")? else {
        return Ok(None);
    };
    let stage: Stage = serde_json::from_slice(&bytes).map_err(|_| invalid_record("stage"))?;
    stage.check(&scope.destination)?;
    Ok(Some(stage))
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

/// Write one private record. The stored file has a trailing newline, so the
/// serialized bytes must leave room for it within the reader's bound.
fn write_record(scope: &Scope, name: &str, bytes: &[u8]) -> Result<(), CompanionError> {
    if bytes.len() + 1 > MAX_RECORD_BYTES {
        return Err(CompanionError::new(format!(
            "The companion {name} exceeds the record size limit; refusing to write it"
        )));
    }
    write_private_file(&scope.state, name, bytes).map_err(to_error)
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
    write_record(scope, RECEIPT, &bytes)
}

fn write_stage(scope: &Scope, build: &Build) -> Result<(), CompanionError> {
    let stage = Stage {
        format: STAGE_FORMAT.to_owned(),
        version: RECORD_VERSION,
        uuid: scope.uuid.clone(),
        destination: scope.destination.clone(),
        build: build.clone(),
    };
    let bytes = serde_json::to_vec(&stage).map_err(to_error)?;
    write_record(scope, STAGE, &bytes)
}

fn write_intent(scope: &Scope, intent: &Intent) -> Result<(), CompanionError> {
    let bytes = serde_json::to_vec(intent).map_err(to_error)?;
    write_record(scope, INTENT, &bytes)
}

fn remove_receipt(scope: &Scope) -> Result<(), CompanionError> {
    #[cfg(test)]
    crate::faults::hit("companion-receipt-remove").map_err(to_error)?;
    remove_file_if_present(&scope.state.join(RECEIPT))?;
    sync_directory(&scope.state)
}

fn remove_stage(scope: &Scope) -> Result<(), CompanionError> {
    #[cfg(test)]
    crate::faults::hit("companion-stage-remove").map_err(to_error)?;
    remove_file_if_present(&scope.state.join(STAGE))?;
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

fn members_of(files: &[(&'static str, Vec<u8>)]) -> Vec<Member> {
    files
        .iter()
        .map(|(name, bytes)| Member {
            name: (*name).to_owned(),
            len: bytes.len() as u64,
            sha256: digest_of(bytes),
        })
        .collect()
}

fn digest_of(bytes: &[u8]) -> Sha256Digest {
    Sha256Digest::from_bytes(Sha256::digest(bytes).into())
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

fn modified_staging() -> CompanionError {
    CompanionError::new(
        "Companion staging contents do not match their recorded identity; preserved for inspection",
    )
}

fn foreign_staging() -> CompanionError {
    CompanionError::new(
        "Unexpected companion staging contents without a stage record; preserved for inspection",
    )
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

    #[test]
    fn receipt_member_layout_accepts_only_current_or_named_historical_shape() {
        fn build(version: &str, names: &[&str]) -> Build {
            Build {
                package_version: version.to_owned(),
                executable: PathBuf::from("/home/test/bin/extstream"),
                executable_sha256: None,
                members: names
                    .iter()
                    .map(|name| Member {
                        name: (*name).to_owned(),
                        len: 1,
                        sha256: Sha256Digest::from_bytes([0; 32]),
                    })
                    .collect(),
            }
        }
        const LEGACY: [&str; 7] = [
            "metadata.json",
            "extension.js",
            "prefs.js",
            "client.js",
            "poll.js",
            "config.js",
            "LICENSE",
        ];
        assert!(build("1.4.3", &FILES).check().is_ok());
        for version in ["1.4.0", "1.4.1", "1.4.2", "1.4.3"] {
            assert!(build(version, &LEGACY).check().is_ok(), "{version}");
        }
        assert!(build("1.4.4", &LEGACY).check().is_err());
        let mut mixed = LEGACY.to_vec();
        mixed.push("preferences-ui.js");
        assert!(build("1.4.3", &mixed).check().is_err());
        let mut tampered = LEGACY;
        tampered[2] = "unknown.js";
        assert!(build("1.4.1", &tampered).check().is_err());
    }

    #[test]
    fn all_four_historical_builds_are_valid_in_receipt_stage_and_intent_records() {
        let destination = PathBuf::from("/home/test/extensions").join(UUID);
        const LEGACY: [&str; 7] = [
            "metadata.json",
            "extension.js",
            "prefs.js",
            "client.js",
            "poll.js",
            "config.js",
            "LICENSE",
        ];
        for version in ["1.4.0", "1.4.1", "1.4.2", "1.4.3"] {
            let build = Build {
                package_version: version.to_owned(),
                executable: PathBuf::from("/home/test/bin/extstream"),
                executable_sha256: None,
                members: LEGACY
                    .iter()
                    .map(|name| Member {
                        name: (*name).to_owned(),
                        len: 1,
                        sha256: Sha256Digest::from_bytes([0; 32]),
                    })
                    .collect(),
            };
            let tree = Tree {
                build: build.clone(),
                tree_sha256: Sha256Digest::from_bytes([0; 32]),
            };
            Receipt {
                format: RECEIPT_FORMAT.to_owned(),
                version: RECORD_VERSION,
                uuid: fixed_uuid().unwrap(),
                destination: destination.clone(),
                tree: tree.clone(),
            }
            .check(&destination)
            .unwrap();
            Stage {
                format: STAGE_FORMAT.to_owned(),
                version: RECORD_VERSION,
                uuid: fixed_uuid().unwrap(),
                destination: destination.clone(),
                build,
            }
            .check(&destination)
            .unwrap();
            Intent {
                format: INTENT_FORMAT.to_owned(),
                version: RECORD_VERSION,
                operation: Operation::Install,
                uuid: fixed_uuid().unwrap(),
                destination: destination.clone(),
                old: Some(tree.clone()),
                new: Some(Tree {
                    build: tree.build.clone(),
                    tree_sha256: Sha256Digest::from_bytes([1; 32]),
                }),
            }
            .check(&destination)
            .unwrap();
        }
    }

    /// Every path below `root` with its bytes (`None` for directories), sorted.
    fn snapshot(root: &Path) -> Vec<(String, Option<Vec<u8>>)> {
        fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Option<Vec<u8>>)>) {
            let Ok(entries) = fs::read_dir(dir) else {
                return;
            };
            for entry in entries {
                let path = entry.unwrap().path();
                let relative = path.strip_prefix(root).unwrap().display().to_string();
                if fs::symlink_metadata(&path).unwrap().is_dir() {
                    out.push((relative, None));
                    walk(root, &path, out);
                } else {
                    out.push((relative, Some(fs::read(&path).unwrap())));
                }
            }
        }
        let mut out = Vec::new();
        walk(root, root, &mut out);
        out.sort();
        out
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
        assert_eq!(receipt.tree.build.package_version, bundle.version());
        assert_eq!(receipt.tree.build.executable, exe.executable());
        assert_eq!(
            receipt.tree.build.executable_sha256,
            Some(executable_digest(exe.executable()).unwrap())
        );
        assert_eq!(
            receipt.tree.build.members,
            members_of(&tree_files(bundle, &config))
        );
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

    /// Create the private state directory the way a previous call would have.
    fn private_state(ctx: &Context) -> PathBuf {
        let state = state_dir(ctx);
        DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&state)
            .unwrap();
        state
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
            recognized_install_link(&ctx, &bundle, exe.executable()).unwrap(),
            scope(&ctx).destination.join("install-link-app.js")
        );
        assert!(recognized_install_link(&ctx, &bundle, exe.executable()).is_ok());
        let stale_exe = installation(&sandbox, "different", "1.3.1");
        assert!(recognized_install_link(&ctx, &bundle, stale_exe.executable()).is_err());
        let executable = exe.executable();
        let original_executable = fs::read(executable).unwrap();
        fs::write(executable, b"#!/bin/sh\nchanged bytes\n").unwrap();
        assert!(
            recognized_install_link(&ctx, &bundle, executable).is_err(),
            "same-path executable replacement was accepted"
        );
        fs::write(executable, original_executable).unwrap();
        fs::set_permissions(executable, Permissions::from_mode(0o755)).unwrap();
        assert!(recognized_install_link(&ctx, &bundle, executable).is_ok());
        let candidate = private_state(&ctx).join(CANDIDATE);
        fs::create_dir(&candidate).unwrap();
        fs::write(candidate.join("foreign"), b"preserve").unwrap();
        assert!(recognized_install_link(&ctx, &bundle, exe.executable()).is_err());
        assert_eq!(fs::read(candidate.join("foreign")).unwrap(), b"preserve");
        fs::remove_dir_all(candidate).unwrap();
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
    fn rewritten_dependency_and_coherent_receipt_are_not_executable() {
        let sandbox = Sandbox::new("coherent-rewrite");
        let ctx = context(&sandbox);
        let bundle = bundle();
        let exe = installation(&sandbox, "a", "1.3.1");
        install_or_refresh(&ctx, &bundle, &exe).unwrap();
        let scope = scope(&ctx);
        let dependency = scope.destination.join("client.js");
        let original = fs::read(&dependency).unwrap();
        let rewritten = vec![b'X'; original.len()];
        fs::write(&dependency, &rewritten).unwrap();

        // Model a coherent local rewrite: every changed member digest and the
        // aggregate tree fingerprint agree with the modified installed tree.
        // The receipt is still not a trust anchor for package bytes.
        let receipt_path = scope.state.join(RECEIPT);
        let bytes = fs::read(&receipt_path).unwrap();
        let mut receipt: Receipt = serde_json::from_slice(&bytes).unwrap();
        let member = receipt
            .tree
            .build
            .members
            .iter_mut()
            .find(|member| member.name == "client.js")
            .unwrap();
        member.len = rewritten.len() as u64;
        member.sha256 = digest_of(&rewritten);
        receipt.tree.tree_sha256 = observe_tree(&scope.destination).unwrap().unwrap();
        write_receipt(&scope, &receipt.tree).unwrap();

        let error = recognized_install_link(&ctx, &bundle, exe.executable()).unwrap_err();
        assert!(error.to_string().contains("stale"), "{error}");
        assert!(error.to_string().contains("refresh-companion"), "{error}");
        assert_eq!(fs::read(&dependency).unwrap(), rewritten);
    }

    #[test]
    fn link_execution_refuses_pending_intent_and_stage_records() {
        let sandbox = Sandbox::new("link-pending");
        let ctx = context(&sandbox);
        let bundle = bundle();
        let exe = installation(&sandbox, "a", "1.3.1");
        install_or_refresh(&ctx, &bundle, &exe).unwrap();
        let scope = scope(&ctx);
        let receipt_bytes = fs::read(scope.state.join(RECEIPT)).unwrap();
        let receipt: Receipt = serde_json::from_slice(&receipt_bytes).unwrap();

        write_intent(
            &scope,
            &scope.intent(Operation::Remove, Some(receipt.tree.clone()), None),
        )
        .unwrap();
        assert!(
            recognized_install_link(&ctx, &bundle, exe.executable())
                .unwrap_err()
                .to_string()
                .contains("pending")
        );
        remove_intent(&scope).unwrap();

        write_stage(&scope, &receipt.tree.build).unwrap();
        assert!(
            recognized_install_link(&ctx, &bundle, exe.executable())
                .unwrap_err()
                .to_string()
                .contains("pending")
        );
    }

    #[test]
    fn refresh_migrates_a_recognized_historical_seven_member_receipt() {
        let sandbox = Sandbox::new("historical-seven-member-refresh");
        let ctx = context(&sandbox);
        let bundle = bundle();
        let old_exe = installation(&sandbox, "old", "1.4.3");
        let new_exe = installation(&sandbox, "new", bundle.version());
        let scope = scope(&ctx);
        ensure_state_directory(&scope).unwrap();
        ensure_extension_parent(&scope).unwrap();
        DirBuilder::new()
            .mode(DIRECTORY_MODE)
            .create(&scope.destination)
            .unwrap();
        let config = companion_bundle::render_config(old_exe.executable()).unwrap();
        let mut old_files: Vec<_> = tree_files(&bundle, &config)
            .into_iter()
            .filter(|(name, _)| {
                !matches!(
                    *name,
                    "preferences-ui.js" | "install-link.js" | "install-link-app.js"
                )
            })
            .collect();
        assert_eq!(old_files.len(), 7);
        let metadata = old_files
            .iter_mut()
            .find(|(name, _)| *name == "metadata.json")
            .unwrap();
        let mut metadata_value: serde_json::Value = serde_json::from_slice(&metadata.1).unwrap();
        metadata_value["version-name"] = serde_json::Value::String("1.4.3".to_owned());
        metadata_value["version"] = serde_json::json!(1_004_003);
        metadata.1 = serde_json::to_vec(&metadata_value).unwrap();
        for (name, bytes) in &old_files {
            fs::write(scope.destination.join(name), bytes).unwrap();
            fs::set_permissions(
                scope.destination.join(name),
                Permissions::from_mode(FILE_MODE),
            )
            .unwrap();
        }
        let old_build = Build {
            package_version: "1.4.3".to_owned(),
            executable: old_exe.executable().to_path_buf(),
            executable_sha256: None,
            members: members_of(&old_files),
        };
        let old_tree = Tree {
            build: old_build,
            tree_sha256: observe_tree(&scope.destination).unwrap().unwrap(),
        };
        write_receipt(&scope, &old_tree).unwrap();

        assert_eq!(
            refresh_if_newer(&ctx, &bundle, &new_exe).unwrap(),
            Plan::Refresh
        );
        assert_installed_exactly(&ctx, &bundle, &new_exe);
        assert_eq!(pending(&ctx).unwrap(), Pending::Clear);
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
    fn automatic_version_comparison_is_monotone_and_rejects_malformed_receipt_versions() {
        assert_eq!(
            compare_versions("1.4.2", "1.4.1").unwrap(),
            std::cmp::Ordering::Greater
        );
        assert_eq!(
            compare_versions("1.4.1", "1.4.1").unwrap(),
            std::cmp::Ordering::Equal
        );
        assert_eq!(
            compare_versions("1.4.0", "1.4.1").unwrap(),
            std::cmp::Ordering::Less
        );
        assert!(compare_versions("1.4.2-rc1", "1.4.1").is_err());
        assert!(compare_versions("1.4.2", "unknown").is_err());
    }

    #[test]
    fn automatic_refresh_is_absent_noop_and_refuses_downgrade_without_writes() {
        let sandbox = Sandbox::new("automatic-version-guard");
        let ctx = context(&sandbox);
        let current = bundle();
        let exe = installation(&sandbox, "current", current.version());
        assert_eq!(
            refresh_if_newer(&ctx, &current, &exe).unwrap(),
            Plan::Absent
        );
        assert!(
            !state_dir(&ctx).exists(),
            "an absent companion refresh must not create receipt state"
        );

        install_or_refresh(&ctx, &current, &exe).unwrap();
        let before_receipt = fs::read(state_dir(&ctx).join(RECEIPT)).unwrap();
        let before_tree = observe_live(&scope(&ctx).destination).unwrap();
        assert_eq!(
            refresh_if_newer(&ctx, &current, &exe).unwrap(),
            Plan::Unchanged,
            "an exact current package and receipt must be a no-op"
        );
        assert_eq!(
            fs::read(state_dir(&ctx).join(RECEIPT)).unwrap(),
            before_receipt,
            "a no-op must preserve receipt bytes"
        );
        assert_eq!(observe_live(&scope(&ctx).destination).unwrap(), before_tree);
        let older = companion_bundle::synthetic_for_tests("1.3.0").unwrap();
        let error = refresh_if_newer(&ctx, &older, &exe).unwrap_err();
        assert!(error.to_string().contains("older"), "{error}");
        assert_eq!(
            fs::read(state_dir(&ctx).join(RECEIPT)).unwrap(),
            before_receipt
        );
        assert_eq!(observe_live(&scope(&ctx).destination).unwrap(), before_tree);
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
        let candidate = private_state(&ctx).join(CANDIDATE);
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
    fn foreign_candidate_without_a_stage_is_preserved_byte_for_byte() {
        let bundle = bundle();
        for label in ["allowed-name", "seven-names"] {
            let sandbox = Sandbox::new("candidate-foreign");
            let ctx = context(&sandbox);
            let exe = installation(&sandbox, "a", "1.3.1");
            let candidate = private_state(&ctx).join(CANDIDATE);
            DirBuilder::new().mode(0o700).create(&candidate).unwrap();
            if label == "allowed-name" {
                fs::write(candidate.join(CONFIG), b"user config").unwrap();
            } else {
                for name in FILES {
                    fs::write(candidate.join(name), format!("foreign {name}")).unwrap();
                }
            }
            let before = snapshot(&candidate);
            assert!(
                install_or_refresh(&ctx, &bundle, &exe).is_err(),
                "{label} install"
            );
            assert!(remove(&ctx).is_err(), "{label} remove");
            assert!(preflight_install(&ctx, &exe).is_err(), "{label} preflight");
            assert!(preflight_remove(&ctx).is_err(), "{label} preflight remove");
            assert!(pending(&ctx).is_err(), "{label} pending");
            assert_eq!(snapshot(&candidate), before, "{label} changed");
            assert!(!live_tree(&ctx).exists(), "{label} published");
            assert_eq!(names(&state_dir(&ctx)), [CANDIDATE], "{label} state");
        }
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
    fn record_writer_enforces_the_reader_bound_including_newline() {
        let sandbox = Sandbox::new("record-bound");
        let ctx = context(&sandbox);
        let state = private_state(&ctx);
        let scope = scope(&ctx);
        // The stored record is the bytes plus the newline `write_private_file` adds.
        let at_limit = vec![b'x'; MAX_RECORD_BYTES - 1];
        let mut stored = at_limit.clone();
        stored.push(b'\n');
        write_record(&scope, INTENT, &at_limit).unwrap();
        assert_eq!(
            read_record(&state.join(INTENT), "intent").unwrap().unwrap(),
            stored
        );
        let over = vec![b'x'; MAX_RECORD_BYTES];
        assert!(write_record(&scope, INTENT, &over).is_err());
        assert_eq!(
            read_record(&state.join(INTENT), "intent").unwrap().unwrap(),
            stored
        );
    }

    #[test]
    fn modified_partial_construction_is_refused_and_preserved() {
        let bundle = bundle();
        let sandbox = Sandbox::new("construction-tamper");
        let ctx = context(&sandbox);
        let exe = installation(&sandbox, "a", "1.3.1");
        crate::faults::arm("companion-candidate-write");
        assert!(install_or_refresh(&ctx, &bundle, &exe).is_err());
        assert!(crate::faults::consumed());
        let candidate = state_dir(&ctx).join(CANDIDATE);
        fs::write(candidate.join(FILES[0]), b"tampered").unwrap();
        let before = snapshot(&state_dir(&ctx));
        assert_eq!(pending(&ctx).unwrap(), Pending::Staging);
        assert!(preflight_install(&ctx, &exe).is_err());
        assert!(install_or_refresh(&ctx, &bundle, &exe).is_err());
        assert!(recover(&ctx).is_err());
        assert_eq!(snapshot(&state_dir(&ctx)), before);
        assert!(!live_tree(&ctx).exists());
    }

    #[test]
    fn pending_is_read_only_and_recover_completes_staging_and_transitions() {
        let bundle = bundle();

        // Staging: an interrupted construction leaves an owned stage and candidate.
        let sandbox = Sandbox::new("pending-staging");
        let ctx = context(&sandbox);
        let exe = installation(&sandbox, "a", "1.3.1");
        crate::faults::arm("companion-candidate-write");
        assert!(install_or_refresh(&ctx, &bundle, &exe).is_err());
        let before = snapshot(&state_dir(&ctx));
        assert_eq!(pending(&ctx).unwrap(), Pending::Staging);
        let error = preflight_install(&ctx, &exe).unwrap_err();
        assert!(error.to_string().contains("setup"), "{error}");
        assert_eq!(snapshot(&state_dir(&ctx)), before);
        recover(&ctx).unwrap();
        assert_eq!(pending(&ctx).unwrap(), Pending::Clear);
        assert_eq!(names(&state_dir(&ctx)), Vec::<String>::new());
        assert_eq!(preflight_install(&ctx, &exe).unwrap(), Plan::Install);

        // Transition: an interrupted refresh cleanup stays pending until recovered.
        let sandbox = Sandbox::new("pending-transition");
        let ctx = context(&sandbox);
        let first = installation(&sandbox, "a", "1.3.1");
        install_or_refresh(&ctx, &bundle, &first).unwrap();
        let second = installation(&sandbox, "b", "1.3.1");
        crate::faults::arm("companion-tree-remove");
        assert!(install_or_refresh(&ctx, &bundle, &second).is_err());
        assert_eq!(pending(&ctx).unwrap(), Pending::Transition);
        let error = preflight_install(&ctx, &second).unwrap_err();
        assert!(error.to_string().contains("setup"), "{error}");
        recover(&ctx).unwrap();
        assert_eq!(pending(&ctx).unwrap(), Pending::Clear);
        assert_eq!(preflight_install(&ctx, &second).unwrap(), Plan::Refresh);
        assert_installed_exactly(&ctx, &bundle, &second);
    }

    #[test]
    fn interrupted_cleanup_after_commit_deletes_only_members_that_still_match() {
        let bundle = bundle();

        // A genuine interruption: the retry finishes deleting the owned members.
        let sandbox = Sandbox::new("cleanup-retry");
        let ctx = context(&sandbox);
        let first = installation(&sandbox, "a", "1.3.1");
        install_or_refresh(&ctx, &bundle, &first).unwrap();
        let second = installation(&sandbox, "b", "1.3.1");
        let candidate = state_dir(&ctx).join(CANDIDATE);
        crate::faults::arm("companion-tree-remove");
        assert!(install_or_refresh(&ctx, &bundle, &second).is_err());
        assert!(crate::faults::consumed());
        fs::remove_file(candidate.join("metadata.json")).unwrap();
        fs::remove_file(candidate.join("extension.js")).unwrap();
        install_or_refresh(&ctx, &bundle, &second).unwrap();
        assert_installed_exactly(&ctx, &bundle, &second);

        // A modified remaining member is preserved byte for byte.
        let sandbox = Sandbox::new("cleanup-modified");
        let ctx = context(&sandbox);
        let first = installation(&sandbox, "a", "1.3.1");
        install_or_refresh(&ctx, &bundle, &first).unwrap();
        let second = installation(&sandbox, "b", "1.3.1");
        let candidate = state_dir(&ctx).join(CANDIDATE);
        crate::faults::arm("companion-tree-remove");
        assert!(install_or_refresh(&ctx, &bundle, &second).is_err());
        fs::remove_file(candidate.join("metadata.json")).unwrap();
        fs::write(candidate.join("prefs.js"), b"user edit").unwrap();
        let before = snapshot(&candidate);
        assert!(install_or_refresh(&ctx, &bundle, &second).is_err());
        assert!(remove(&ctx).is_err());
        assert_eq!(snapshot(&candidate), before);
        assert!(state_dir(&ctx).join(INTENT).exists());
        assert!(live_tree(&ctx).join("extension.js").exists());

        // The same rule holds for the displaced tree during removal.
        let sandbox = Sandbox::new("remove-modified");
        let ctx = context(&sandbox);
        let exe = installation(&sandbox, "a", "1.3.1");
        install_or_refresh(&ctx, &bundle, &exe).unwrap();
        let candidate = state_dir(&ctx).join(CANDIDATE);
        crate::faults::arm("companion-tree-remove");
        assert!(remove(&ctx).is_err());
        assert!(crate::faults::consumed());
        fs::remove_file(candidate.join("metadata.json")).unwrap();
        fs::write(candidate.join("prefs.js"), b"user edit").unwrap();
        let before = snapshot(&candidate);
        assert!(remove(&ctx).is_err());
        assert_eq!(snapshot(&candidate), before);
    }

    #[test]
    fn candidate_faults_leave_no_destination_and_retry_completes() {
        let bundle = bundle();
        for point in [
            "companion-candidate-write",
            "companion-candidate-sync",
            "stage-write",
            "stage-file-sync",
            "stage-rename",
            "stage-dir-sync",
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
            "stage-write",
            "tree-rename",
            "tree-source-sync",
            "tree-target-sync",
            "receipt-write",
            "receipt-file-sync",
            "receipt-rename",
            "receipt-dir-sync",
            "companion-stage-remove",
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
            "stage-write",
            "tree-rename",
            "tree-source-sync",
            "tree-target-sync",
            "receipt-write",
            "receipt-rename",
            "receipt-dir-sync",
            "companion-tree-remove",
            "companion-stage-remove",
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

    #[test]
    fn member_identity_mismatch_with_unchanged_aggregate_is_refused_before_any_move() {
        let bundle = bundle();
        for label in ["hash", "len"] {
            let sandbox = Sandbox::new("member-identity");
            let ctx = context(&sandbox);
            let exe = installation(&sandbox, "a", "1.3.1");
            install_or_refresh(&ctx, &bundle, &exe).unwrap();
            let scope = scope(&ctx);
            // A syntactically valid receipt whose aggregate still matches the live tree.
            let mut tree = read_receipt(&scope).unwrap().unwrap().tree;
            let member = &mut tree.build.members[0];
            match label {
                "hash" => member.sha256 = digest_of(b"not the member"),
                _ => member.len += 1,
            }
            write_receipt(&scope, &tree).unwrap();
            let second = installation(&sandbox, "b", "1.3.1");
            let live_before = snapshot(&scope.destination);
            let state_before = snapshot(&scope.state);
            assert!(
                preflight_install(&ctx, &second).is_err(),
                "{label} preflight"
            );
            assert!(
                install_or_refresh(&ctx, &bundle, &second).is_err(),
                "{label} install"
            );
            assert!(preflight_remove(&ctx).is_err(), "{label} preflight remove");
            assert!(remove(&ctx).is_err(), "{label} remove");
            assert_eq!(snapshot(&scope.destination), live_before, "{label} live");
            assert_eq!(snapshot(&scope.state), state_before, "{label} state");
            assert!(!scope.candidate().exists(), "{label} candidate");
        }
    }

    #[test]
    fn staging_record_mismatch_is_refused_before_the_first_rename() {
        let bundle = bundle();
        for (label, refresh) in [("fresh", false), ("refresh", true)] {
            for variant in ["mismatched", "malformed"] {
                let sandbox = Sandbox::new("stage-mismatch");
                let ctx = context(&sandbox);
                if refresh {
                    let first = installation(&sandbox, "a", "1.3.1");
                    install_or_refresh(&ctx, &bundle, &first).unwrap();
                }
                let second = installation(&sandbox, "b", "1.3.1");
                // The journal is durable, the stage and the new candidate exist, nothing moved yet.
                crate::faults::arm("intent-dir-sync");
                assert!(
                    install_or_refresh(&ctx, &bundle, &second).is_err(),
                    "{label}"
                );
                assert!(crate::faults::consumed(), "{label} not reached");
                let scope = scope(&ctx);
                match variant {
                    "mismatched" => {
                        let mut build = read_stage(&scope).unwrap().unwrap().build;
                        build.package_version = "1.3.0".to_owned();
                        write_stage(&scope, &build).unwrap();
                    }
                    _ => fs::write(scope.state.join(STAGE), b"{\"format\":\"other\"}").unwrap(),
                }
                let live_before = snapshot(&scope.destination);
                let state_before = snapshot(&scope.state);
                let context_label = format!("{label} {variant}");
                assert!(
                    install_or_refresh(&ctx, &bundle, &second).is_err(),
                    "{context_label} install"
                );
                assert!(remove(&ctx).is_err(), "{context_label} remove");
                assert!(recover(&ctx).is_err(), "{context_label} recover");
                assert_eq!(
                    snapshot(&scope.destination),
                    live_before,
                    "{context_label} live"
                );
                assert_eq!(
                    snapshot(&scope.state),
                    state_before,
                    "{context_label} state"
                );
            }
        }
    }

    #[test]
    fn committed_refresh_with_a_bad_stage_record_keeps_the_displaced_candidate() {
        let bundle = bundle();
        for variant in ["mismatched", "malformed", "missing"] {
            let sandbox = Sandbox::new("stage-committed");
            let ctx = context(&sandbox);
            let first = installation(&sandbox, "a", "1.3.1");
            install_or_refresh(&ctx, &bundle, &first).unwrap();
            let second = installation(&sandbox, "b", "1.3.1");
            // The new tree and receipt are committed; the displaced tree is still the candidate.
            crate::faults::arm("companion-tree-remove");
            assert!(install_or_refresh(&ctx, &bundle, &second).is_err());
            assert!(crate::faults::consumed());
            let scope = scope(&ctx);
            match variant {
                "mismatched" => {
                    let mut build = read_stage(&scope).unwrap().unwrap().build;
                    build.package_version = "1.3.0".to_owned();
                    write_stage(&scope, &build).unwrap();
                }
                "malformed" => fs::write(scope.state.join(STAGE), b"not json").unwrap(),
                _ => fs::remove_file(scope.state.join(STAGE)).unwrap(),
            }
            let live_before = snapshot(&scope.destination);
            let state_before = snapshot(&scope.state);
            assert!(
                install_or_refresh(&ctx, &bundle, &second).is_err(),
                "{variant} install"
            );
            assert!(remove(&ctx).is_err(), "{variant} remove");
            assert_eq!(snapshot(&scope.destination), live_before, "{variant} live");
            assert_eq!(snapshot(&scope.state), state_before, "{variant} state");
        }
    }

    #[test]
    fn removal_refuses_an_unrelated_staging_record_before_any_move() {
        let bundle = bundle();
        for variant in ["mismatched", "malformed"] {
            let sandbox = Sandbox::new("remove-stage");
            let ctx = context(&sandbox);
            let exe = installation(&sandbox, "a", "1.3.1");
            install_or_refresh(&ctx, &bundle, &exe).unwrap();
            crate::faults::arm("intent-dir-sync");
            assert!(remove(&ctx).is_err());
            assert!(crate::faults::consumed());
            let scope = scope(&ctx);
            match variant {
                "mismatched" => {
                    let mut build = read_receipt(&scope).unwrap().unwrap().tree.build;
                    build.package_version = "1.3.0".to_owned();
                    write_stage(&scope, &build).unwrap();
                }
                _ => fs::write(scope.state.join(STAGE), b"not json").unwrap(),
            }
            let live_before = snapshot(&scope.destination);
            let state_before = snapshot(&scope.state);
            assert!(remove(&ctx).is_err(), "{variant} remove");
            assert!(
                install_or_refresh(&ctx, &bundle, &exe).is_err(),
                "{variant} install"
            );
            assert_eq!(snapshot(&scope.destination), live_before, "{variant} live");
            assert_eq!(snapshot(&scope.state), state_before, "{variant} state");
        }
    }

    #[test]
    fn recorded_previous_workspace_tree_is_refused_without_changes() {
        let sandbox = Sandbox::new("previous");
        let uuid: ExtensionUuid = UUID.parse().unwrap();
        let paths = ExtensionPaths::from_environment(
            &uuid,
            Some(sandbox.path("data").as_os_str()),
            None,
            Some(sandbox.path("system").as_os_str()),
        )
        .unwrap();
        check_previous_absent(&paths, &uuid).unwrap();
        let previous = paths.installation_layout(&uuid).unwrap().previous(&uuid);
        fs::create_dir_all(&previous).unwrap();
        fs::write(previous.join("extension.js"), b"user code").unwrap();
        let error = check_previous_absent(&paths, &uuid).unwrap_err();
        assert!(
            error.message().contains("previous workspace tree"),
            "{error}"
        );
        assert_eq!(
            fs::read(previous.join("extension.js")).unwrap(),
            b"user code"
        );
    }
}
