//! Local source registry: approved source pins and optional installed identity.
//! The private state directory is trusted against same-user writers.

use std::collections::HashSet;
use std::fmt;
use std::fs::{self, DirBuilder, File, Metadata, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::package::normalized_absolute;
use crate::source::{
    AssetIdentity, ExtensionUuid, RepositoryIdentity, Sha256Digest, valid_asset_name,
};

const SCHEMA: u32 = 1;
const MAX_BYTES: u64 = 256 * 1024;
const MAX_SOURCES: usize = 256;

#[derive(Debug)]
pub enum StateError {
    Io(io::Error),
    Json(serde_json::Error),
    Invalid(&'static str),
    Busy,
    AlreadyRegistered,
    NotRegistered,
    Durability(io::Error),
}

impl fmt::Display for StateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(error) => write!(f, "Source registry I/O: {error}"),
            Self::Json(error) => write!(f, "Invalid source registry JSON: {error}"),
            Self::Invalid(reason) => f.write_str(reason),
            Self::Busy => f.write_str("Source registry is busy; try again"),
            Self::AlreadyRegistered => {
                f.write_str("UUID is already registered; remove it explicitly first")
            }
            Self::NotRegistered => f.write_str("UUID is not registered"),
            Self::Durability(error) => write!(
                f,
                "State was replaced but directory sync failed; inspect list before retrying: {error}"
            ),
        }
    }
}

impl std::error::Error for StateError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(error) | Self::Durability(error) => Some(error),
            Self::Json(error) => Some(error),
            _ => None,
        }
    }
}

impl From<io::Error> for StateError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl From<serde_json::Error> for StateError {
    fn from(error: serde_json::Error) -> Self {
        Self::Json(error)
    }
}

/// The accepted asset is a baseline for future comparisons, not a record of
/// installed files. The exact asset name is the initial selection rule.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub uuid: ExtensionUuid,
    pub repository: RepositoryIdentity,
    pub asset_name: String,
    pub release_tag: String,
    pub accepted_asset: AssetIdentity,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed: Option<InstalledIdentity>,
}

/// A recorded local tree, distinct from a checked release baseline. A missing
/// asset means explicitly adopted files with unverified release provenance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstalledIdentity {
    pub path: PathBuf,
    pub fingerprint: Sha256Digest,
    pub asset: Option<AssetIdentity>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Data {
    version: u32,
    sources: Vec<Source>,
}

impl Data {
    fn empty() -> Self {
        Self {
            version: SCHEMA,
            sources: Vec::new(),
        }
    }

    fn validate(&self) -> Result<(), StateError> {
        if self.version != SCHEMA {
            return Err(StateError::Invalid("Unsupported source registry schema"));
        }
        if self.sources.len() > MAX_SOURCES {
            return Err(StateError::Invalid("Too many registered sources"));
        }
        let mut uuids = HashSet::new();
        for source in &self.sources {
            if !uuids.insert(&source.uuid) {
                return Err(StateError::Invalid("Duplicate source UUID in registry"));
            }
            if !valid_asset_name(&source.asset_name)
                || source.release_tag.is_empty()
                || source.release_tag.len() > 1024
                || source.release_tag.chars().any(char::is_control)
            {
                return Err(StateError::Invalid(
                    "Invalid registered release or asset name",
                ));
            }
            if source.installed.as_ref().is_some_and(|installed| {
                !normalized_absolute(&installed.path)
                    .is_ok_and(|path| path.as_os_str() == installed.path.as_os_str())
                    || installed.path.file_name()
                        != Some(std::ffi::OsStr::new(source.uuid.as_str()))
            }) {
                return Err(StateError::Invalid("Invalid recorded installed path"));
            }
        }
        Ok(())
    }
}

/// A single versioned JSON file under XDG_STATE_HOME/extstream. No daemon,
/// database or persistent lock owner. Linux file locks release on process exit.
pub struct Registry {
    directory: PathBuf,
}

impl Registry {
    pub fn open_default() -> Result<Self, StateError> {
        let base = std::env::var_os("XDG_STATE_HOME")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .or_else(|| {
                std::env::var_os("HOME")
                    .map(PathBuf::from)
                    .filter(|path| path.is_absolute())
                    .map(|home| home.join(".local/state"))
            })
            .ok_or(StateError::Invalid("No absolute XDG_STATE_HOME or HOME"))?;
        Self::new(base.join("extstream"))
    }

    pub fn new(directory: PathBuf) -> Result<Self, StateError> {
        if nix::unistd::geteuid().is_root() {
            return Err(StateError::Invalid("Extstream must not run as root"));
        }
        if !directory.is_absolute() {
            return Err(StateError::Invalid("Registry directory must be absolute"));
        }
        Ok(Self { directory })
    }

    pub fn list(&self) -> Result<Vec<Source>, StateError> {
        if !self.check_directory()? {
            return Ok(Vec::new());
        }
        Ok(self.load()?.sources)
    }

    /// Call only after the user explicitly approved the verified source.
    pub fn add(&self, source: Source) -> Result<(), StateError> {
        if source.installed.is_some() {
            return Err(StateError::Invalid(
                "Registration cannot record installed files",
            ));
        }
        let _lock = self.lock()?;
        let mut data = self.load()?;
        if data.sources.iter().any(|item| item.uuid == source.uuid) {
            return Err(StateError::AlreadyRegistered);
        }
        data.sources.push(source);
        self.save(&data)
    }

    /// Record an explicitly approved local snapshot, not verified upstream
    /// provenance. Compare the complete source pin under the existing lock.
    /// The caller must confirm the snapshot and recheck local/catalog conflicts.
    pub fn adopt(
        &self,
        expected: &Source,
        identity: InstalledIdentity,
    ) -> Result<(), StateError> {
        if expected.installed.is_some() || identity.asset.is_some() {
            return Err(StateError::Invalid("Adoption requires unmanaged local files"));
        }
        if !self.check_directory()? {
            return Err(StateError::NotRegistered);
        }
        let _lock = self.lock()?;
        let mut data = self.load()?;
        let source = data
            .sources
            .iter_mut()
            .find(|source| source.uuid == expected.uuid)
            .ok_or(StateError::NotRegistered)?;
        if source != expected {
            return Err(StateError::Invalid("Source changed; review adoption again"));
        }
        source.installed = Some(identity);
        self.save(&data)
    }

    /// Forget tracking only. Never touch an extension's files or settings.
    pub fn remove(&self, uuid: &ExtensionUuid) -> Result<(), StateError> {
        if !self.check_directory()? {
            return Err(StateError::NotRegistered);
        }
        let _lock = self.lock()?;
        let mut data = self.load()?;
        let previous = data.sources.len();
        data.sources.retain(|source| &source.uuid != uuid);
        if previous == data.sources.len() {
            return Err(StateError::NotRegistered);
        }
        self.save(&data)
    }

    fn check_directory(&self) -> Result<bool, StateError> {
        match fs::symlink_metadata(&self.directory) {
            Ok(meta)
                if meta.is_dir()
                    && meta.mode() & 0o077 == 0
                    && meta.uid() == nix::unistd::geteuid().as_raw() =>
            {
                Ok(true)
            }
            Ok(_) => Err(StateError::Invalid(
                "Registry directory must be owned by this user, private and not a symlink",
            )),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    fn lock(&self) -> Result<File, StateError> {
        if !self.check_directory()? {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(&self.directory)?;
        }
        if !self.check_directory()? {
            return Err(StateError::Invalid("Registry directory is unavailable"));
        }
        let path = self.directory.join("state.lock");
        let lock = match OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
                check_file(&path)?;
                OpenOptions::new()
                    .read(true)
                    .write(true)
                    .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
                    .open(&path)?
            }
            Err(error) => return Err(error.into()),
        };
        check_metadata(&lock.metadata()?)?;
        match lock.try_lock() {
            Ok(()) => Ok(lock),
            Err(TryLockError::WouldBlock) => Err(StateError::Busy),
            Err(TryLockError::Error(error)) => Err(error.into()),
        }
    }

    fn load(&self) -> Result<Data, StateError> {
        let path = self.directory.join("state.json");
        if !check_file(&path)? {
            return Ok(Data::empty());
        }
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
            .open(path)?;
        check_metadata(&file.metadata()?)?;
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(StateError::Invalid("Source registry exceeds size limit"));
        }
        let data: Data = serde_json::from_slice(&bytes)?;
        data.validate()?;
        Ok(data)
    }

    // Called only under the registry lock. A crash before rename leaves the
    // previous state intact; a later writer may discard our private temp file.
    fn save(&self, data: &Data) -> Result<(), StateError> {
        data.validate()?;
        let mut bytes = serde_json::to_vec_pretty(data)?;
        bytes.push(b'\n');
        if bytes.len() as u64 > MAX_BYTES {
            return Err(StateError::Invalid("Source registry exceeds size limit"));
        }
        let target = self.directory.join("state.json");
        let temp = self.directory.join("state.json.tmp");
        if check_file(&temp)? {
            fs::remove_file(&temp)?;
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)?;
        file.write_all(&bytes)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, &target)?;
        File::open(&self.directory)
            .and_then(|directory| directory.sync_all())
            .map_err(StateError::Durability)?;
        Ok(())
    }
}

// An open reader may hold the previous, now unlinked inode after rename.
// Multiple hard links are never accepted.
fn check_metadata(meta: &Metadata) -> Result<(), StateError> {
    if !meta.is_file()
        || meta.mode() & 0o077 != 0
        || meta.nlink() > 1
        || meta.uid() != nix::unistd::geteuid().as_raw()
    {
        return Err(StateError::Invalid(
            "Registry file must be owned by this user, private, regular and not multiply linked",
        ));
    }
    Ok(())
}

fn check_file(path: &Path) -> Result<bool, StateError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            check_metadata(&meta)?;
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error.into()),
    }
}
