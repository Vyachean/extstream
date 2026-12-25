//! Trusted XDG paths, ownership conflicts and installed-tree observations.

use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;

use crate::package::normalized_absolute;
use crate::prepare::fingerprint_installed;
use crate::source::ExtensionUuid;
use crate::state::{InstalledIdentity, Source};

use super::{
    CatalogError, CatalogStatus, DiagnosticError, RunningExtension, catalog_status,
    running_extension,
};

const MAX_METADATA: u64 = 64 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum Presence {
    Missing,
    Directory,
    Unexpected,
}

impl fmt::Display for Presence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Missing => "not found",
            Self::Directory => "directory present",
            Self::Unexpected => "unexpected file type or symlink",
        })
    }
}

#[derive(Debug)]
pub struct ExtensionPaths {
    pub user: PathBuf,
    pub system: Vec<PathBuf>,
    pub pending: Vec<PathBuf>,
}

impl ExtensionPaths {
    pub fn resolve(uuid: &ExtensionUuid) -> Result<Self, DiagnosticError> {
        let user = std::env::var_os("XDG_DATA_HOME");
        let home = std::env::var_os("HOME");
        let system = std::env::var_os("XDG_DATA_DIRS");
        Self::from_environment(uuid, user.as_deref(), home.as_deref(), system.as_deref())
    }

    pub(crate) fn from_environment(
        uuid: &ExtensionUuid,
        user: Option<&OsStr>,
        home: Option<&OsStr>,
        system: Option<&OsStr>,
    ) -> Result<Self, DiagnosticError> {
        let (base, system_dirs) = data_directories(user, home, system)?;
        let extensions = |base: &Path| base.join("gnome-shell/extensions").join(uuid.as_str());
        let pending = |base: &Path| {
            base.join("gnome-shell/extension-updates")
                .join(uuid.as_str())
        };
        let mut pending_dirs = vec![pending(&base)];
        for dir in &system_dirs {
            let path = pending(dir);
            if !pending_dirs.contains(&path) {
                pending_dirs.push(path);
            }
        }
        Ok(Self {
            user: extensions(&base),
            system: system_dirs.iter().map(|dir| extensions(dir)).collect(),
            pending: pending_dirs,
        })
    }
}

fn data_directories(
    user: Option<&OsStr>,
    home: Option<&OsStr>,
    system: Option<&OsStr>,
) -> Result<(PathBuf, Vec<PathBuf>), DiagnosticError> {
    let base = user
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            home.map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(".local/share"))
        })
        .ok_or(DiagnosticError::new("No absolute XDG_DATA_HOME or HOME"))?;
    let system = system
        .filter(|value| !value.is_empty())
        .unwrap_or(OsStr::new("/usr/local/share:/usr/share"));
    let mut system_dirs = Vec::new();
    for dir in std::env::split_paths(system) {
        if !dir.is_absolute() {
            return Err(DiagnosticError::new(
                "XDG_DATA_DIRS contains a nonabsolute directory",
            ));
        }
        if !system_dirs.contains(&dir) {
            system_dirs.push(dir);
        }
    }
    Ok((base, system_dirs))
}

/// All registry and scheduler writes must remain outside extension scan
/// directories and the package workspace. Resolve trusted XDG aliases without
/// creating any directories; no Shell/session authorization is needed.
pub(crate) fn check_state_directory(directory: &Path) -> Result<(), DiagnosticError> {
    let (base, system) = data_directories(
        std::env::var_os("XDG_DATA_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
        std::env::var_os("XDG_DATA_DIRS").as_deref(),
    )?;
    check_outside_extension_paths(directory, &base, &system)
}

fn check_outside_extension_paths(
    directory: &Path,
    base: &Path,
    system: &[PathBuf],
) -> Result<(), DiagnosticError> {
    let base = checked_directory(base, true)?;
    let workspace = checked_directory(&base.join("extstream"), false)?;
    if overlap(directory, &workspace) {
        return Err(DiagnosticError::new("State overlaps package workspace"));
    }
    for root in std::iter::once(&base).chain(system.iter()) {
        // A system data root may be read-only or managed by the distribution.
        // Resolve existing aliases without requiring ownership of system roots.
        let shell = checked_directory(&root.join("gnome-shell"), true)?;
        // The scan directories themselves can also be trusted aliases
        // outside the resolved Shell directory.
        for scan in [
            shell.clone(),
            checked_directory(&shell.join("extensions"), true)?,
            checked_directory(&shell.join("extension-updates"), true)?,
        ] {
            if overlap(directory, &scan) {
                return Err(DiagnosticError::new("State overlaps GNOME scan paths"));
            }
        }
    }
    Ok(())
}

/// Proposed locations only. The directories need not exist yet. Callers must
/// recheck immediately before mutation and separately establish session safety.
#[derive(Debug, PartialEq, Eq)]
pub struct InstallationLayout {
    pub destination: PathBuf,
    pub workspace_parent: PathBuf,
}

fn trusted_directory(meta: &fs::Metadata) -> bool {
    let uid = nix::unistd::geteuid().as_raw();
    meta.is_dir() && (meta.uid() == 0 || meta.uid() == uid) && meta.mode() & 0o022 == 0
}

// Resolve existing trusted directory prefixes without creating missing paths.
// Permit aliases only for XDG base directories / system scan paths, not for
// user-managed children. A dangling alias is not an absent directory.
fn checked_directory(path: &Path, aliases: bool) -> Result<PathBuf, DiagnosticError> {
    resolve_directory(path, aliases, 0)
}

fn resolve_directory(path: &Path, aliases: bool, depth: usize) -> Result<PathBuf, DiagnosticError> {
    if depth > 16 {
        return Err(DiagnosticError::new("Too many directory aliases"));
    }
    // Caller-supplied paths still reject parent traversal. A trusted
    // symlink may legitimately use a relative target such as ../var/share.
    // Walk that target in order, never lexically cancel an unchecked path.
    let path = if depth == 0 {
        normalized_absolute(path).map_err(|_| DiagnosticError::new("Invalid directory path"))?
    } else {
        path.to_path_buf()
    };
    let mut resolved = PathBuf::from("/");
    for part in path.components().skip(1) {
        if part == Component::ParentDir {
            if !fs::symlink_metadata(&resolved).is_ok_and(|meta| trusted_directory(&meta)) {
                return Err(DiagnosticError::new(
                    "Untrusted directory before parent component",
                ));
            }
            resolved.pop();
            continue;
        }
        resolved.push(part.as_os_str());
        match fs::symlink_metadata(&resolved) {
            Ok(meta) if trusted_directory(&meta) => {}
            Ok(meta)
                if aliases
                    && meta.file_type().is_symlink()
                    && (meta.uid() == 0 || meta.uid() == nix::unistd::geteuid().as_raw()) =>
            {
                let target = fs::read_link(&resolved)
                    .map_err(|_| DiagnosticError::new("Cannot read directory alias"))?;
                let target = if target.is_absolute() {
                    target
                } else {
                    resolved
                        .parent()
                        .ok_or(DiagnosticError::new("Invalid directory alias"))?
                        .join(target)
                };
                resolved = resolve_directory(&target, true, depth + 1)?;
                if !fs::symlink_metadata(&resolved).is_ok_and(|meta| trusted_directory(&meta)) {
                    return Err(DiagnosticError::new(
                        "Missing or untrusted directory alias target",
                    ));
                }
            }
            Ok(_) => {
                return Err(DiagnosticError::new(
                    "Untrusted directory or unexpected link",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err(DiagnosticError::new("Cannot inspect directory ancestors")),
        }
    }
    Ok(resolved)
}

/// Resolve the state base like an XDG data base, but never follow a link at
/// the managed registry directory itself. No directory is created here.
pub(crate) fn registry_directory(path: &Path) -> Result<PathBuf, DiagnosticError> {
    let base = path
        .parent()
        .ok_or(DiagnosticError::new("Missing registry parent"))?;
    if path.file_name() != Some(OsStr::new("extstream")) {
        return Err(DiagnosticError::new("Unexpected registry directory name"));
    }
    let base = checked_directory(base, true)?;
    let directory = checked_directory(&base.join("extstream"), false)?;
    user_directory_if_present(&directory)?;
    Ok(directory)
}

/// Resolve a trusted integration directory without creating it.
pub fn setup_path(base: &Path, relative: &Path) -> Result<PathBuf, Box<dyn std::error::Error>> {
    if relative.is_absolute()
        || relative
            .components()
            .any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err("Invalid setup directory suffix".into());
    }
    let base = checked_directory(base, true)?;
    let target = checked_directory(&base.join(relative), false)?;
    check_state_directory(&target)?;
    let state_base = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(".local/state"))
        })
        .ok_or("No absolute XDG_STATE_HOME or HOME")?;
    if overlap(&target, &registry_directory(&state_base.join("extstream"))?) {
        return Err("Setup directory overlaps source registry".into());
    }
    user_directory_if_present(&target)?;
    Ok(target)
}

/// Create only trusted user integration directories; never follow a child
/// alias or overlap the source registry, workspace or GNOME scan paths.
pub fn setup_directory(
    base: &Path,
    relative: &Path,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    let target = setup_path(base, relative)?;
    let mut missing = Vec::new();
    for path in target.ancestors() {
        match fs::symlink_metadata(path) {
            Ok(meta) if trusted_directory(&meta) => break,
            Ok(_) => return Err("Untrusted setup directory".into()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => missing.push(path),
            Err(error) => return Err(error.into()),
        }
    }
    for path in missing.into_iter().rev() {
        match DirBuilder::new().mode(0o700).create(path) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        user_directory_if_present(path)?;
        File::open(path)?.sync_all()?;
        File::open(path.parent().ok_or("Missing setup directory parent")?)?.sync_all()?;
    }
    if checked_directory(&target, false)? != target {
        return Err("Setup directory changed".into());
    }
    user_directory_if_present(&target)?;
    Ok(target)
}

fn user_directory_if_present(path: &Path) -> Result<(), DiagnosticError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if trusted_directory(&meta) && meta.uid() == nix::unistd::geteuid().as_raw() => {
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => Err(DiagnosticError::new("Expected user-owned directory")),
    }
}

fn overlap(first: &Path, second: &Path) -> bool {
    first.starts_with(second) || second.starts_with(first)
}

impl ExtensionPaths {
    /// Validate a fixed workspace outside all resolved GNOME scan roots.
    /// This is a filesystem layout check, not permission to mutate.
    pub fn installation_layout(
        &self,
        uuid: &ExtensionUuid,
    ) -> Result<InstallationLayout, DiagnosticError> {
        self.checked_layout(uuid, true)
    }

    /// Resolve the same trusted, disjoint managed paths for read-only
    /// inspection or journal/registry-only bookkeeping. A competing UUID
    /// outside those paths is not permission to write extension files.
    pub fn bookkeeping_layout(
        &self,
        uuid: &ExtensionUuid,
    ) -> Result<InstallationLayout, DiagnosticError> {
        self.checked_layout(uuid, false)
    }

    /// Resolve a private lifecycle directory beside the trusted user XDG data
    /// base. Missing directories are not created. The result must not be an
    /// alias, must be disjoint from every GNOME scan root and must not overlap
    /// the source registry directory passed in.
    pub(crate) fn private_state_directory(
        &self,
        name: &str,
        registry: &Path,
    ) -> Result<PathBuf, DiagnosticError> {
        if nix::unistd::geteuid().is_root() {
            return Err(DiagnosticError::new("Extstream must not run as root"));
        }
        let base = self
            .user
            .ancestors()
            .nth(3)
            .ok_or(DiagnosticError::new("Unexpected user extension path"))?;
        let base = checked_directory(base, true)?;
        if !fs::symlink_metadata(&base).is_ok_and(|meta| {
            trusted_directory(&meta) && meta.uid() == nix::unistd::geteuid().as_raw()
        }) {
            return Err(DiagnosticError::new(
                "Expected existing user-owned XDG data home",
            ));
        }
        let directory = checked_directory(&base.join(name), false)?;
        check_outside_extension_paths(&directory, &base, &self.system)?;
        let registry = registry_directory(registry)?;
        if overlap(&directory, &registry) {
            return Err(DiagnosticError::new(
                "Companion state overlaps the source registry",
            ));
        }
        Ok(directory)
    }

    fn checked_layout(
        &self,
        uuid: &ExtensionUuid,
        require_clear: bool,
    ) -> Result<InstallationLayout, DiagnosticError> {
        if nix::unistd::geteuid().is_root() {
            return Err(DiagnosticError::new("Extstream must not run as root"));
        }
        let suffix = Path::new("gnome-shell/extensions").join(uuid.as_str());
        let base = self
            .user
            .ancestors()
            .nth(3)
            .filter(|base| base.join(&suffix) == self.user)
            .ok_or(DiagnosticError::new("Unexpected user extension path"))?;
        let base = checked_directory(base, true)?;
        if !fs::symlink_metadata(&base).is_ok_and(|meta| {
            trusted_directory(&meta) && meta.uid() == nix::unistd::geteuid().as_raw()
        }) {
            return Err(DiagnosticError::new(
                "Expected existing user-owned XDG data home",
            ));
        }
        let shell = checked_directory(&base.join("gnome-shell"), false)?;
        let extensions = checked_directory(&shell.join("extensions"), false)?;
        let updates = checked_directory(&shell.join("extension-updates"), false)?;
        let workspace = checked_directory(&base.join("extstream"), false)?;
        for directory in [&shell, &extensions, &updates, &workspace] {
            user_directory_if_present(directory)?;
        }
        let destination = extensions.join(uuid.as_str());
        user_directory_if_present(&destination)?;
        let pending = updates.join(uuid.as_str());
        if require_clear
            && presence(&pending)
                .map_err(|_| DiagnosticError::new("Cannot inspect pending update"))?
                != Presence::Missing
        {
            return Err(DiagnosticError::new("Official pending update exists"));
        }
        for path in self.system.iter().chain(&self.pending) {
            let parent = path
                .parent()
                .ok_or(DiagnosticError::new("Invalid GNOME scan path"))?;
            if path.file_name() != Some(OsStr::new(uuid.as_str())) {
                return Err(DiagnosticError::new("Invalid GNOME scan UUID"));
            }
            let root = checked_directory(parent, true)?;
            if overlap(&workspace, &root) {
                return Err(DiagnosticError::new("Workspace overlaps GNOME scan path"));
            }
            if root == updates && self.pending.contains(path) {
                continue; // Already checked the user pending directory.
            }
            if overlap(&extensions, &root) {
                return Err(DiagnosticError::new(
                    "User and system GNOME scan paths overlap",
                ));
            }
            if require_clear
                && presence(&root.join(uuid.as_str()))
                    .map_err(|_| DiagnosticError::new("Cannot inspect GNOME conflict path"))?
                    != Presence::Missing
            {
                return Err(DiagnosticError::new(
                    "System extension or official pending update exists",
                ));
            }
        }
        // Existing directories can be on different filesystems. Preparation
        // must additionally check actual rename support after creation.
        let device = |path: &Path| match fs::symlink_metadata(path) {
            Ok(meta) if trusted_directory(&meta) => Ok(Some(meta.dev())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            _ => Err(DiagnosticError::new("Cannot inspect directory device")),
        };
        let work_device = device(&workspace)?;
        let dest_device = device(&extensions)?;
        if work_device.is_some() && dest_device.is_some() && work_device != dest_device {
            return Err(DiagnosticError::new(
                "Workspace and destination filesystems differ",
            ));
        }
        Ok(InstallationLayout {
            destination,
            workspace_parent: workspace,
        })
    }
}

impl InstallationLayout {
    /// Fixed per-extension private paths; staging is created exclusively by
    /// prepare. Previous is a sibling, never inside the staging tree.
    pub fn workspace(&self, uuid: &ExtensionUuid) -> PathBuf {
        self.workspace_parent.join(uuid.as_str())
    }

    pub fn staging(&self, uuid: &ExtensionUuid) -> PathBuf {
        self.workspace(uuid).join("staging")
    }

    pub fn previous(&self, uuid: &ExtensionUuid) -> PathBuf {
        self.workspace(uuid).join("previous")
    }

    /// Read-only check of all existing private workspace components. Missing
    /// components remain missing; creation is a separate authorized step.
    pub fn check_workspace(&self, uuid: &ExtensionUuid) -> Result<(), DiagnosticError> {
        for path in [
            self.workspace_parent.clone(),
            self.workspace(uuid),
            self.staging(uuid),
        ] {
            checked_directory(&path, false)?;
            match fs::symlink_metadata(&path) {
                Ok(meta)
                    if trusted_directory(&meta)
                        && meta.uid() == nix::unistd::geteuid().as_raw()
                        && meta.mode() & 0o077 == 0 => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                _ => {
                    return Err(DiagnosticError::new(
                        "Workspace must be private and user-owned",
                    ));
                }
            }
        }
        Ok(())
    }

    pub fn check_registry(&self, directory: &Path) -> Result<(), DiagnosticError> {
        let extensions = self
            .destination
            .parent()
            .ok_or(DiagnosticError::new("Missing extension parent"))?;
        let shell = extensions
            .parent()
            .ok_or(DiagnosticError::new("Missing Shell directory"))?;
        if overlap(directory, shell) || overlap(directory, &self.workspace_parent) {
            return Err(DiagnosticError::new(
                "Registry overlaps Shell or package workspace",
            ));
        }
        Ok(())
    }

    /// Create only the checked user extension parent and private workspace.
    /// Caller holds the registry lock and has established offline eligibility.
    pub fn allocate(&self, uuid: &ExtensionUuid) -> Result<(), Box<dyn std::error::Error>> {
        self.check_workspace(uuid)?;
        let extensions = self
            .destination
            .parent()
            .ok_or("Missing extension parent")?;
        let shell = extensions.parent().ok_or("Missing Shell directory")?;
        for (path, private) in [
            (shell.to_owned(), false),
            (extensions.to_owned(), false),
            (self.workspace_parent.clone(), true),
            (self.workspace(uuid), true),
        ] {
            checked_directory(&path, false)?;
            match DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
            let meta = fs::symlink_metadata(&path)?;
            if !trusted_directory(&meta)
                || meta.uid() != nix::unistd::geteuid().as_raw()
                || (private && meta.mode() & 0o077 != 0)
            {
                return Err("Untrusted allocated directory".into());
            }
            File::open(&path)?.sync_all()?;
            File::open(path.parent().ok_or("Missing directory parent")?)?.sync_all()?;
        }
        self.check_workspace(uuid)?;
        Ok(())
    }

    pub fn pending_path(&self, uuid: &ExtensionUuid) -> Result<PathBuf, DiagnosticError> {
        let shell = self
            .destination
            .parent()
            .and_then(Path::parent)
            .ok_or(DiagnosticError::new("Missing Shell directory"))?;
        let updates = checked_directory(&shell.join("extension-updates"), false)?;
        user_directory_if_present(&updates)?;
        Ok(updates.join(uuid.as_str()))
    }

    /// Create only the native queue root, not a visible partial package.
    pub fn allocate_pending(
        &self,
        uuid: &ExtensionUuid,
    ) -> Result<PathBuf, Box<dyn std::error::Error>> {
        let pending = self.pending_path(uuid)?;
        let root = pending.parent().ok_or("Missing pending parent")?;
        match DirBuilder::new().mode(0o700).create(root) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        if self.pending_path(uuid)? != pending || presence(&pending)? != Presence::Missing {
            return Err("Native pending path conflicts".into());
        }
        File::open(root)?.sync_all()?;
        File::open(root.parent().ok_or("Missing Shell directory")?)?.sync_all()?;
        Ok(pending)
    }

    /// Compare recorded logical paths against the same checked XDG base.
    /// Do not canonicalize arbitrary untrusted installed-tree symlinks.
    pub fn matches_destination(&self, path: &Path) -> bool {
        checked_directory(path, true).is_ok_and(|resolved| resolved == self.destination)
            && fs::symlink_metadata(path).is_ok_and(|meta| {
                trusted_directory(&meta) && meta.uid() == nix::unistd::geteuid().as_raw()
            })
    }
}

/// This is a diagnostic snapshot, not a race-free filesystem authorization.
/// Even a broken symlink at the final component is reported as unexpected.
pub fn presence(path: &Path) -> io::Result<Presence> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => Ok(Presence::Directory),
        Ok(_) => Ok(Presence::Unexpected),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Presence::Missing),
        Err(error) => Err(error),
    }
}

/// Refuse observed catalog, system or official-update conflicts. This is a
/// snapshot of the resolved paths, not proof of a safe session or authority
/// to replace files. Unknown local observations always fail. Only explicit
/// rollback of a recorded tree may tolerate unknown remote catalog status.
pub fn check_ownership(
    paths: &ExtensionPaths,
    catalog: Result<CatalogStatus, CatalogError>,
    running: Result<Option<RunningExtension>, DiagnosticError>,
    allow_unknown_catalog: bool,
) -> Result<(), DiagnosticError> {
    match catalog {
        Ok(CatalogStatus::NotFound) => {}
        Ok(CatalogStatus::Listed) => {
            return Err(DiagnosticError::new("UUID listed in official catalog"));
        }
        Err(_) if allow_unknown_catalog => {}
        Err(_) => return Err(DiagnosticError::new("Official catalog status unknown")),
    }
    for path in paths.system.iter().chain(&paths.pending) {
        if presence(path).map_err(|_| DiagnosticError::new("Cannot check conflict path"))?
            != Presence::Missing
        {
            return Err(DiagnosticError::new(
                "System extension or official pending update exists",
            ));
        }
    }
    if running?.is_some_and(|info| {
        info.system || info.path != paths.user || info.pending_update != Some(false)
    }) {
        return Err(DiagnosticError::new(
            "Shell ownership, path or update flag conflicts or is unknown",
        ));
    }
    Ok(())
}

fn check_entrypoint(path: &Path) -> Result<(), DiagnosticError> {
    if !fs::symlink_metadata(path.join("extension.js"))
        .is_ok_and(|meta| meta.is_file() && meta.len() > 0)
    {
        return Err(DiagnosticError::new("Missing or invalid root extension.js"));
    }
    Ok(())
}

/// Create a read-only snapshot for explicit adoption. Not a mutation gate.
pub fn adoption_snapshot(uuid: &ExtensionUuid) -> Result<InstalledIdentity, DiagnosticError> {
    let paths = ExtensionPaths::resolve(uuid)?;
    check_ownership(&paths, catalog_status(uuid), running_extension(uuid), false)?;
    let path = paths.installation_layout(uuid)?.destination;
    installed_metadata(&path, uuid)?;
    check_entrypoint(&path)?;
    let fingerprint = fingerprint_installed(&path)
        .map_err(|_| DiagnosticError::new("Cannot fingerprint installed tree"))?;
    Ok(InstalledIdentity {
        path,
        fingerprint: crate::source::Sha256Digest::from_bytes(fingerprint),
        asset: None,
    })
}

/// Installed ownership diagnostics; never grants mutation permission.
#[derive(Debug, PartialEq, Eq)]
pub enum InstalledStatus {
    Absent,
    Unmanaged,
    Matches,
    Changed,
    MissingRecorded,
    PathMismatch,
}

impl fmt::Display for InstalledStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Absent => "no installed files recorded or found",
            Self::Unmanaged => "installed files not adopted or managed",
            Self::Matches => "matches recorded local fingerprint",
            Self::Changed => "conflict: installed files changed",
            Self::MissingRecorded => "conflict: recorded installation missing",
            Self::PathMismatch => "conflict: installed path differs from record",
        })
    }
}

pub fn installed_status(
    path: &Path,
    uuid: &ExtensionUuid,
    recorded: Option<&InstalledIdentity>,
) -> Result<InstalledStatus, DiagnosticError> {
    let path =
        normalized_absolute(path).map_err(|_| DiagnosticError::new("Invalid installed path"))?;
    if path.file_name() != Some(OsStr::new(uuid.as_str())) {
        return Err(DiagnosticError::new("Installed path does not match UUID"));
    }
    if recorded.is_some_and(|record| {
        record.path != path
            && !checked_directory(&path, true)
                .and_then(|resolved| {
                    checked_directory(&record.path, true).map(|recorded| resolved == recorded)
                })
                .unwrap_or(false)
    }) {
        return Ok(InstalledStatus::PathMismatch);
    }
    match presence(&path).map_err(|_| DiagnosticError::new("Cannot inspect installed path"))? {
        Presence::Missing => Ok(if recorded.is_some() {
            InstalledStatus::MissingRecorded
        } else {
            InstalledStatus::Absent
        }),
        Presence::Unexpected => Err(DiagnosticError::new("Unexpected installed path type")),
        Presence::Directory => {
            let Some(record) = recorded else {
                return Ok(InstalledStatus::Unmanaged);
            };
            installed_metadata(&path, uuid)?;
            let fingerprint = fingerprint_installed(&path)
                .map_err(|_| DiagnosticError::new("Cannot fingerprint installed tree"))?;
            Ok(if &fingerprint == record.fingerprint.as_bytes() {
                InstalledStatus::Matches
            } else {
                InstalledStatus::Changed
            })
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct InstalledMetadata {
    uuid: ExtensionUuid,
    // Optional display data must not change legacy metadata validation.
    #[serde(default)]
    name: serde_json::Value,
    pub version: Option<serde_json::Number>,
    #[serde(rename = "version-name")]
    pub version_name: Option<String>,
    #[serde(rename = "shell-version")]
    pub shell_versions: Vec<String>,
}

pub fn installed_metadata(
    path: &Path,
    uuid: &ExtensionUuid,
) -> Result<InstalledMetadata, DiagnosticError> {
    if presence(path).ok() != Some(Presence::Directory) {
        return Err(DiagnosticError::new(
            "Extension directory missing or unexpected",
        ));
    }
    let path = path.join("metadata.json");
    if !fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
        return Err(DiagnosticError::new(
            "Expected regular installed metadata file",
        ));
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| DiagnosticError::new("Cannot open installed metadata"))?;
    let meta = file
        .metadata()
        .map_err(|_| DiagnosticError::new("Cannot inspect installed metadata"))?;
    if !meta.is_file() || meta.len() > MAX_METADATA {
        return Err(DiagnosticError::new(
            "Installed metadata is not a bounded regular file",
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_METADATA + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| DiagnosticError::new("Cannot read installed metadata"))?;
    if bytes.len() as u64 > MAX_METADATA {
        return Err(DiagnosticError::new(
            "Installed metadata exceeds size limit",
        ));
    }
    let metadata: InstalledMetadata = serde_json::from_slice(&bytes)
        .map_err(|_| DiagnosticError::new("Invalid installed metadata"))?;
    if &metadata.uuid != uuid
        || metadata.shell_versions.is_empty()
        || metadata.shell_versions.iter().any(String::is_empty)
    {
        return Err(DiagnosticError::new(
            "Installed UUID or shell-version mismatch",
        ));
    }
    Ok(metadata)
}

/// Display only: never use the name to select or authorize a source.
pub fn extension_name(source: &Source) -> Option<String> {
    let paths = ExtensionPaths::resolve(&source.uuid).ok()?;
    extension_name_at(source, &paths)
}

fn extension_name_at(source: &Source, paths: &ExtensionPaths) -> Option<String> {
    let installed = source.installed.as_ref()?;
    // This is display-only. The bookkeeping layout validates the trusted
    // ancestry without applying the write path's no-pending gate.
    let layout = paths.bookkeeping_layout(&source.uuid).ok()?;
    if layout.destination != installed.path {
        return None;
    }
    let base = layout.workspace_parent.parent()?;
    let user_pending = base
        .join("gnome-shell/extension-updates")
        .join(source.uuid.as_str());
    let system_paths = paths
        .system
        .iter()
        .map(|path| resolved_scan_entry(path, &source.uuid))
        .collect::<Option<Vec<_>>>()?;
    let system_pending = paths
        .pending
        .iter()
        .skip(1)
        .map(|path| resolved_scan_entry(path, &source.uuid))
        .collect::<Option<Vec<_>>>()?;
    // An expected user pending package may coexist with the installed tree.
    // Other UUID trees make the local identity ambiguous, so keep the UUID.
    if system_paths
        .iter()
        .chain(&system_pending)
        .any(|path| !matches!(presence(path), Ok(Presence::Missing)))
    {
        return None;
    }
    if !matches!(presence(&user_pending), Ok(Presence::Missing))
        && checked_directory(&user_pending, false)
            .and_then(|resolved| user_directory_if_present(&resolved).map(|()| resolved))
            .is_err()
    {
        return None;
    }
    let metadata = installed_metadata(&layout.destination, &source.uuid).ok()?;
    safe_display_name(metadata.name.as_str()?)
}

fn resolved_scan_entry(path: &Path, uuid: &ExtensionUuid) -> Option<PathBuf> {
    if path.file_name() != Some(OsStr::new(uuid.as_str())) {
        return None;
    }
    let parent = checked_directory(path.parent()?, true).ok()?;
    Some(parent.join(uuid.as_str()))
}

fn safe_display_name(name: &str) -> Option<String> {
    // A strict alphabet is also safe inside a GVariant single-quoted
    // string and notification markup. Reject hostile or overlong names
    // rather than silently creating potentially misleading lookalikes.
    let name = name.trim();
    if name.is_empty()
        || name.chars().count() > 80
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_' | '.' | '+' | '(' | ')'))
    {
        return None;
    }
    Some(name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn display_names_are_bounded_and_safe_for_notification_text() {
        for name in [
            "",
            " ",
            "bad\nname",
            "bad\u{202e}name",
            "<b>name</b>",
            "bad'name",
            "bad\\name",
        ] {
            assert!(safe_display_name(name).is_none(), "{name:?}");
        }
        assert!(safe_display_name(&"a".repeat(81)).is_none());
        assert_eq!(
            safe_display_name("  Поиск приложений  ").as_deref(),
            Some("Поиск приложений")
        );
        assert_eq!(
            safe_display_name("App Search (2)").as_deref(),
            Some("App Search (2)")
        );
    }

    #[test]
    fn display_name_uses_trusted_pending_tree_and_falls_back_for_conflicts() {
        let home = PathBuf::from(std::env::var_os("HOME").expect("test HOME"));
        let root = fs::canonicalize(home)
            .unwrap()
            .join(format!("extstream-display-name-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let data = root.join("data");
        let system = root.join("actual-system");
        fs::create_dir(&data).unwrap();
        fs::create_dir(&system).unwrap();
        let data_alias = root.join("data-alias");
        let system_alias = root.join("system-alias");
        std::os::unix::fs::symlink(&data, &data_alias).unwrap();
        std::os::unix::fs::symlink(&system, &system_alias).unwrap();

        let uuid: ExtensionUuid = "named@example.org".parse().unwrap();
        let paths = ExtensionPaths::from_environment(
            &uuid,
            Some(data_alias.as_os_str()),
            None,
            Some(system_alias.as_os_str()),
        )
        .unwrap();
        let installed_path = data.join("gnome-shell/extensions").join(uuid.as_str());
        fs::create_dir_all(&installed_path).unwrap();
        fs::write(
            installed_path.join("metadata.json"),
            format!(r#"{{"uuid":"{uuid}","name":"Safe Name","shell-version":["51"]}}"#),
        )
        .unwrap();
        let source: Source = serde_json::from_value(serde_json::json!({
            "uuid": uuid,
            "repository": {
                "repository_id": 1,
                "owner_id": 2,
                "url": "https://github.com/example/extension"
            },
            "asset_name": "extension.zip",
            "release_tag": "v1",
            "accepted_asset": {
                "release_id": 3,
                "asset_id": 4,
                "digest": format!("sha256:{}", "00".repeat(32))
            },
            "installed": {
                "path": installed_path,
                "fingerprint": format!("sha256:{}", "11".repeat(32)),
                "asset": null
            }
        }))
        .unwrap();
        let pending = data
            .join("gnome-shell/extension-updates")
            .join(source.uuid.as_str());
        fs::create_dir_all(&pending).unwrap();
        assert_eq!(
            extension_name_at(&source, &paths).as_deref(),
            Some("Safe Name")
        );

        fs::remove_dir(&pending).unwrap();
        let metadata = installed_path.join("metadata.json");
        fs::write(
            &metadata,
            format!(
                r#"{{"uuid":"{}","name":"<b>Unsafe</b>","shell-version":["51"]}}"#,
                source.uuid
            ),
        )
        .unwrap();
        assert_eq!(extension_name_at(&source, &paths), None);
        fs::write(
            &metadata,
            format!(
                r#"{{"uuid":"{}","name":"Safe Name","shell-version":["51"]}}"#,
                source.uuid
            ),
        )
        .unwrap();

        std::os::unix::fs::symlink(&installed_path, &pending).unwrap();
        assert_eq!(extension_name_at(&source, &paths), None);
        fs::remove_file(&pending).unwrap();

        fs::remove_file(&metadata).unwrap();
        std::os::unix::fs::symlink(root.join("missing-metadata"), &metadata).unwrap();
        assert_eq!(extension_name_at(&source, &paths), None);
        fs::remove_file(&metadata).unwrap();
        fs::write(
            &metadata,
            format!(
                r#"{{"uuid":"{}","name":"Safe Name","shell-version":["51"]}}"#,
                source.uuid
            ),
        )
        .unwrap();

        let conflict = system
            .join("gnome-shell/extensions")
            .join(source.uuid.as_str());
        fs::create_dir_all(&conflict).unwrap();
        assert_eq!(extension_name_at(&source, &paths), None);
    }

    #[test]
    fn adoption_entrypoint_must_be_nonempty_regular_file() {
        let path =
            std::env::temp_dir().join(format!("extstream-entrypoint-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(path.clone());
        let entry = path.join("extension.js");
        assert!(check_entrypoint(&path).is_err());
        fs::write(&entry, b"").unwrap();
        assert!(check_entrypoint(&path).is_err());
        fs::write(&entry, b"code").unwrap();
        assert!(check_entrypoint(&path).is_ok());
        fs::remove_file(&entry).unwrap();
        std::os::unix::fs::symlink("/dev/null", &entry).unwrap();
        assert!(check_entrypoint(&path).is_err());
    }

    #[test]
    fn resolves_xdg_paths_and_checks_pending_in_all_data_dirs() {
        let uuid = "test@example.org".parse().unwrap();
        let paths = ExtensionPaths::from_environment(
            &uuid,
            Some(OsStr::new("relative")),
            Some(OsStr::new("/home/test")),
            Some(OsStr::new("/usr/share:/opt/share:/usr/share")),
        )
        .unwrap();
        assert_eq!(
            paths.user,
            PathBuf::from("/home/test/.local/share/gnome-shell/extensions/test@example.org")
        );
        assert_eq!(paths.system.len(), 2);
        assert_eq!(paths.pending.len(), 3);
        assert_eq!(
            paths.pending[2],
            PathBuf::from("/opt/share/gnome-shell/extension-updates/test@example.org")
        );
        assert!(
            ExtensionPaths::from_environment(
                &uuid,
                Some(OsStr::new("/data")),
                None,
                Some(OsStr::new("relative:/usr/share"))
            )
            .is_err()
        );
    }

    #[test]
    fn installation_layout_checks_aliases_and_does_not_create_directories() {
        use std::os::unix::fs::PermissionsExt;
        let home = PathBuf::from(std::env::var_os("HOME").expect("test HOME"));
        let base = fs::canonicalize(home)
            .unwrap()
            .join(format!("extstream-layout-test-{}", std::process::id()));
        fs::create_dir(&base).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(base.clone());
        let data = base.join("data");
        fs::create_dir(&data).unwrap();
        let alias = base.join("alias");
        std::os::unix::fs::symlink(&data, &alias).unwrap();
        let uuid = "test@example.org".parse().unwrap();
        let mut paths = ExtensionPaths::from_environment(
            &uuid,
            Some(alias.as_os_str()),
            None,
            Some(base.join("system").as_os_str()),
        )
        .unwrap();
        let layout = paths.installation_layout(&uuid).unwrap();
        assert_eq!(
            layout.destination,
            data.join("gnome-shell/extensions/test@example.org")
        );
        assert_eq!(layout.workspace_parent, data.join("extstream"));
        assert!(!layout.workspace_parent.exists());
        assert!(!data.join("gnome-shell").exists());
        for target in [
            data.join("gnome-shell/extensions/test@example.org/systemd/user"),
            data.join("extstream/applications"),
            base.join("system/gnome-shell/extension-updates/dbus-1/services"),
        ] {
            assert!(check_outside_extension_paths(&target, &data, &[base.join("system")]).is_err());
            assert!(!target.exists());
        }
        assert!(
            check_outside_extension_paths(
                &data.join("applications"),
                &data,
                &[base.join("system")]
            )
            .is_ok()
        );
        let unsafe_dir = base.join("unsafe");
        fs::create_dir(&unsafe_dir).unwrap();
        fs::set_permissions(&unsafe_dir, fs::Permissions::from_mode(0o777)).unwrap();
        std::os::unix::fs::symlink(&data, unsafe_dir.join("link")).unwrap();
        let indirect = base.join("indirect");
        std::os::unix::fs::symlink(unsafe_dir.join("link"), &indirect).unwrap();
        assert!(checked_directory(&indirect, true).is_err());
        let system = base.join("system");
        fs::create_dir(&system).unwrap();
        let relative = system.join("share");
        std::os::unix::fs::symlink("../data", &relative).unwrap();
        assert_eq!(checked_directory(&relative, true).unwrap(), data);
        assert!(checked_directory(&relative, false).is_err());
        assert!(checked_directory(&system.join("../data"), true).is_err());
        let unsafe_parent = system.join("unsafe-parent");
        std::os::unix::fs::symlink("../unsafe/../data", &unsafe_parent).unwrap();
        assert!(checked_directory(&unsafe_parent, true).is_err());
        let missing_parent = system.join("missing-parent");
        std::os::unix::fs::symlink("../missing/../data", &missing_parent).unwrap();
        assert!(checked_directory(&missing_parent, true).is_err());
        let cycle = base.join("cycle");
        std::os::unix::fs::symlink(&cycle, &cycle).unwrap();
        assert!(checked_directory(&cycle, true).is_err());
        fs::create_dir(data.join("gnome-shell")).unwrap();
        std::os::unix::fs::symlink(&base, data.join("gnome-shell/extensions")).unwrap();
        assert!(paths.installation_layout(&uuid).is_err());
        assert!(paths.bookkeeping_layout(&uuid).is_err());
        fs::remove_file(data.join("gnome-shell/extensions")).unwrap();
        fs::create_dir(data.join("gnome-shell/extensions")).unwrap();
        fs::create_dir(data.join("gnome-shell/extension-updates")).unwrap();
        let pending = data.join("gnome-shell/extension-updates/test@example.org");
        fs::create_dir(&pending).unwrap();
        assert!(paths.installation_layout(&uuid).is_err());
        assert_eq!(paths.bookkeeping_layout(&uuid).unwrap(), layout);
        assert!(pending.is_dir());
        fs::remove_dir(&pending).unwrap();
        let competing = system.join("gnome-shell/extensions/test@example.org");
        fs::create_dir_all(&competing).unwrap();
        assert!(paths.installation_layout(&uuid).is_err());
        assert_eq!(paths.bookkeeping_layout(&uuid).unwrap(), layout);
        assert!(competing.is_dir());
        fs::remove_dir(&competing).unwrap();
        paths
            .system
            .push(data.join("gnome-shell/extensions/test@example.org"));
        assert!(paths.installation_layout(&uuid).is_err());
        assert!(paths.bookkeeping_layout(&uuid).is_err());
        paths.system.pop();
        paths.system.push(data.join("extstream/test@example.org"));
        assert!(paths.installation_layout(&uuid).is_err());
        assert!(paths.bookkeeping_layout(&uuid).is_err());
        paths.system.pop();
        fs::create_dir(data.join("extstream")).unwrap();
        fs::set_permissions(data.join("extstream"), fs::Permissions::from_mode(0o777)).unwrap();
        assert!(paths.installation_layout(&uuid).is_err());
        assert!(paths.bookkeeping_layout(&uuid).is_err());
    }
}
