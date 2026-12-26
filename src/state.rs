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

use crate::transaction::{Intent, Operation, Recovery, Trees};

const SCHEMA: u32 = 1;
const MAX_BYTES: u64 = 256 * 1024;
pub(crate) const MAX_SOURCES: usize = 256;

#[derive(Debug)]
pub enum StateError {
    Io(io::Error),
    Json(serde_json::Error),
    Invalid(&'static str),
    Busy,
    AlreadyRegistered,
    PortableConflict(ExtensionUuid),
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
            Self::PortableConflict(uuid) => {
                write!(
                    f,
                    "Portable source conflicts with local UUID {uuid}; no sources imported"
                )
            }
            Self::NotRegistered => f.write_str("UUID is not registered"),
            Self::Durability(error) => write!(
                f,
                "Registry or journal change may be durable; directory sync failed; inspect list and recover --dry-run before retrying: {error}"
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
    /// Previous tree identity; path denotes its logical installed destination.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub previous: Option<InstalledIdentity>,
}

impl Source {
    /// Recorded provenance only; delivery must still verify the local tree.
    pub fn has_verified_baseline(&self) -> bool {
        self.installed
            .as_ref()
            .is_some_and(|installed| installed.asset == Some(self.accepted_asset))
    }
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

/// An approved package for native delivery, not an installed-version claim.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingDelivery {
    pub before: Source,
    pub target: Source,
    pub candidate: Sha256Digest,
    pub delivered: Sha256Digest,
}

impl PendingDelivery {
    fn valid_for(&self, source: &Source) -> bool {
        &self.before == source
            && source.installed.is_some()
            && self.target.uuid == source.uuid
            && self.target.repository == source.repository
            && self.target.asset_name == source.asset_name
            && self.target.installed == source.installed
            && self.target.previous == source.previous
            && !self.target.release_tag.is_empty()
            && self.target.release_tag.len() <= 1024
            && !self.target.release_tag.chars().any(char::is_control)
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Data {
    version: u32,
    sources: Vec<Source>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    deliveries: Vec<PendingDelivery>,
    // Local-only permission. Never exported, inherited on re-registration,
    // or inferred from the read-only/manual consent of existing versions.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    automatic: Vec<ExtensionUuid>,
}

impl Data {
    fn empty() -> Self {
        Self {
            version: SCHEMA,
            sources: Vec::new(),
            deliveries: Vec::new(),
            automatic: Vec::new(),
        }
    }

    fn encode(&self) -> Result<Vec<u8>, StateError> {
        self.validate()?;
        let bytes = serde_json::to_vec_pretty(self)?;
        if bytes.len() as u64 >= MAX_BYTES {
            return Err(StateError::Invalid("Registry record exceeds size limit"));
        }
        Ok(bytes)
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
            if source.previous.as_ref().is_some_and(|previous| {
                source
                    .installed
                    .as_ref()
                    .is_none_or(|installed| previous.path != installed.path)
            }) {
                return Err(StateError::Invalid("Invalid previous tree identity"));
            }
        }
        let mut automatic = HashSet::new();
        for uuid in &self.automatic {
            if !automatic.insert(uuid) || !uuids.contains(uuid) {
                return Err(StateError::Invalid("Invalid automatic update permission"));
            }
        }
        let mut pending = HashSet::new();
        for delivery in &self.deliveries {
            if !pending.insert(&delivery.before.uuid)
                || !self.sources.iter().any(|source| delivery.valid_for(source))
            {
                return Err(StateError::Invalid("Invalid or duplicate pending delivery"));
            }
        }
        Ok(())
    }
}

/// One validated read-only view of source identities, permissions and deliveries.
/// Never reuse this observation as write authorization.
pub struct RegistrySnapshot(Data);

impl RegistrySnapshot {
    pub fn sources(&self) -> &[Source] {
        &self.0.sources
    }

    pub fn automatic_updates(&self, uuid: &ExtensionUuid) -> bool {
        self.0.automatic.contains(uuid)
    }

    pub fn pending_delivery(&self, uuid: &ExtensionUuid) -> Option<&PendingDelivery> {
        self.0
            .deliveries
            .iter()
            .find(|record| &record.before.uuid == uuid)
    }

    pub fn deliveries(&self) -> &[PendingDelivery] {
        &self.0.deliveries
    }
}

/// Portable proposals are deliberately distinct from trusted local state.
pub const MAX_PORTABLE_BYTES: u64 = MAX_BYTES;
const PORTABLE_VERSION: u32 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableSource {
    pub uuid: ExtensionUuid,
    pub repository: RepositoryIdentity,
    pub asset_name: String,
    pub release_tag: String,
    pub accepted_asset: AssetIdentity,
}

impl From<&Source> for PortableSource {
    fn from(source: &Source) -> Self {
        Self {
            uuid: source.uuid.clone(),
            repository: source.repository.clone(),
            asset_name: source.asset_name.clone(),
            release_tag: source.release_tag.clone(),
            accepted_asset: source.accepted_asset,
        }
    }
}

impl PortableSource {
    /// A proposal, not an approved registration. Callers must verify upstream
    /// metadata and package bytes and obtain explicit source trust first.
    pub fn proposal(&self) -> Source {
        Source {
            uuid: self.uuid.clone(),
            repository: self.repository.clone(),
            asset_name: self.asset_name.clone(),
            release_tag: self.release_tag.clone(),
            accepted_asset: self.accepted_asset,
            installed: None,
            previous: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PortableConfig {
    format: String,
    version: u32,
    sources: Vec<PortableSource>,
}

impl PortableConfig {
    pub fn from_sources(sources: &[Source]) -> Self {
        let mut sources: Vec<_> = sources.iter().map(PortableSource::from).collect();
        sources.sort_unstable_by(|a, b| a.uuid.as_str().cmp(b.uuid.as_str()));
        Self {
            format: "extstream-sources".into(),
            version: PORTABLE_VERSION,
            sources,
        }
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, StateError> {
        if bytes.len() as u64 > MAX_PORTABLE_BYTES {
            return Err(StateError::Invalid(
                "Portable configuration exceeds size limit",
            ));
        }
        let config: Self = serde_json::from_slice(bytes)?;
        config.validate()?;
        Ok(config)
    }

    pub fn encode(&self) -> Result<Vec<u8>, StateError> {
        self.validate()?;
        let mut bytes = serde_json::to_vec_pretty(self)?;
        if bytes.len() as u64 >= MAX_PORTABLE_BYTES {
            bytes = serde_json::to_vec(self)?;
        }
        bytes.push(b'\n');
        if bytes.len() as u64 > MAX_PORTABLE_BYTES {
            return Err(StateError::Invalid(
                "Portable configuration exceeds size limit",
            ));
        }
        Ok(bytes)
    }

    fn validate(&self) -> Result<(), StateError> {
        if self.format != "extstream-sources" || self.version != PORTABLE_VERSION {
            return Err(StateError::Invalid(
                "Unsupported portable configuration format",
            ));
        }
        if self.sources.len() > MAX_SOURCES {
            return Err(StateError::Invalid("Too many portable sources"));
        }
        // Reuse the registry's identity and duplicate checks without carrying
        // any local provenance, path or transaction fields into the format.
        Data {
            version: SCHEMA,
            sources: self.sources.iter().map(PortableSource::proposal).collect(),
            deliveries: Vec::new(),
            automatic: Vec::new(),
        }
        .validate()
    }

    /// Select one proposal without changing the original file. The complete
    /// input must already have passed structural validation.
    pub fn select(&mut self, uuid: &ExtensionUuid) -> Result<(), StateError> {
        self.validate()?;
        if !self.sources.iter().any(|entry| &entry.uuid == uuid) {
            return Err(StateError::Invalid(
                "Selected UUID is not in portable configuration",
            ));
        }
        self.sources.retain(|entry| &entry.uuid == uuid);
        Ok(())
    }

    /// Exact portable identity match is a no-op, even for a locally adopted
    /// or installed source. A different pin for the same UUID blocks import.
    pub fn new_sources(&self, current: &[Source]) -> Result<Vec<Source>, StateError> {
        self.validate()?;
        let mut additions = Vec::new();
        for entry in &self.sources {
            if let Some(existing) = current.iter().find(|source| source.uuid == entry.uuid) {
                if PortableSource::from(existing) != *entry {
                    return Err(StateError::PortableConflict(entry.uuid.clone()));
                }
            } else {
                additions.push(entry.proposal());
            }
        }
        let mut combined = current.to_vec();
        combined.extend(additions.iter().cloned());
        Data {
            version: SCHEMA,
            sources: combined,
            deliveries: Vec::new(),
            automatic: Vec::new(),
        }
        .encode()?;
        Ok(additions)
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

    /// All production registry writers use the same trusted canonical path.
    /// Read-only diagnostics may inspect a logical path without authorization.
    pub fn open_default_write() -> Result<Self, StateError> {
        let registry = Self::open_default()?;
        let directory = crate::gnome::registry_directory(&registry.directory)
            .map_err(|_| StateError::Invalid("Untrusted registry directory ancestry"))?;
        crate::gnome::check_state_directory(&directory)
            .map_err(|_| StateError::Invalid("Untrusted or overlapping state directory"))?;
        Self::new(directory)
    }

    /// Re-establish the canonical, non-overlapping state path after review.
    pub fn recheck_tracking_directory(&self) -> Result<(), StateError> {
        if Self::open_default_write()?.directory != self.directory {
            return Err(StateError::Invalid(
                "Registry directory changed; review operation again",
            ));
        }
        Ok(())
    }

    /// Authorize a previously resolved registry against the checked layout.
    pub fn check_mutation_layout(
        &self,
        layout: &crate::gnome::InstallationLayout,
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.recheck_tracking_directory()?;
        layout.check_registry(&self.directory)?;
        Ok(())
    }

    pub fn snapshot(&self) -> Result<RegistrySnapshot, StateError> {
        let data = if self.check_directory()? {
            self.load()?
        } else {
            Data::empty()
        };
        Ok(RegistrySnapshot(data))
    }

    pub fn list(&self) -> Result<Vec<Source>, StateError> {
        Ok(self.snapshot()?.0.sources)
    }

    /// Call only after the user explicitly approved the verified source.
    pub fn add(&self, source: Source) -> Result<(), StateError> {
        if source.installed.is_some() || source.previous.is_some() {
            return Err(StateError::Invalid(
                "Registration cannot record installed files",
            ));
        }
        self.insert(source)
    }

    /// Register an explicitly approved, unverified local adoption atomically.
    /// The caller must recheck the source, catalog and local snapshot.
    pub fn register_adopted(
        &self,
        mut source: Source,
        identity: InstalledIdentity,
    ) -> Result<(), StateError> {
        if source.installed.is_some() || source.previous.is_some() || identity.asset.is_some() {
            return Err(StateError::Invalid("Invalid new adoption"));
        }
        source.installed = Some(identity);
        self.insert(source)
    }

    fn insert(&self, source: Source) -> Result<(), StateError> {
        let _lock = self.lock()?;
        self.insert_locked(source)
    }

    fn insert_locked(&self, source: Source) -> Result<(), StateError> {
        self.require_no_intent()?;
        let mut data = self.load()?;
        if data.sources.iter().any(|item| item.uuid == source.uuid) {
            return Err(StateError::AlreadyRegistered);
        }
        data.sources.push(source);
        self.save(&data)
    }

    /// Atomically add explicitly approved and independently verified sources.
    /// The caller must not pass unverified portable proposals.
    pub fn import_verified(
        &self,
        expected: &[Source],
        additions: &[Source],
    ) -> Result<(), StateError> {
        if additions
            .iter()
            .any(|source| source.installed.is_some() || source.previous.is_some())
        {
            return Err(StateError::Invalid("Import cannot record installed files"));
        }
        if additions.is_empty() {
            return Ok(());
        }
        let _lock = self.lock()?;
        self.require_no_intent()?;
        let mut data = self.load()?;
        if data.sources != expected {
            return Err(StateError::Invalid(
                "Source registry changed; review import again",
            ));
        }
        data.sources.extend_from_slice(additions);
        self.save(&data)
    }

    /// Record an explicitly approved local snapshot, not verified upstream
    /// provenance. Compare the complete source pin under the existing lock.
    /// The caller must confirm the snapshot and recheck local/catalog conflicts.
    pub fn adopt(&self, expected: &Source, identity: InstalledIdentity) -> Result<(), StateError> {
        if expected.installed.is_some() || identity.asset.is_some() {
            return Err(StateError::Invalid(
                "Adoption requires unmanaged local files",
            ));
        }
        if !self.check_directory()? {
            return Err(StateError::NotRegistered);
        }
        let _lock = self.lock()?;
        self.require_no_intent()?;
        let mut data = self.load()?;
        if data
            .deliveries
            .iter()
            .any(|d| d.before.uuid == expected.uuid)
        {
            return Err(StateError::Invalid(
                "Native delivery pending; reconcile with update first",
            ));
        }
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

    /// Replace only a reviewed source pin. Keep installed and previous
    /// identities verbatim, and revoke unattended permission atomically.
    /// The caller holds the background lock and verifies the remote evidence
    /// and local installation before invoking this registry operation.
    pub fn retrust(&self, expected: &Source, target: &Source) -> Result<(), StateError> {
        self.retrust_inner(expected, target, || Ok(()))
    }

    fn retrust_inner(
        &self,
        expected: &Source,
        target: &Source,
        before_commit: impl FnOnce() -> Result<(), StateError>,
    ) -> Result<(), StateError> {
        if expected.installed.is_none()
            || target.uuid != expected.uuid
            || target.repository != expected.repository
            || target.asset_name != expected.asset_name
            || target.installed != expected.installed
            || target.previous != expected.previous
            || target.accepted_asset.release_id == expected.accepted_asset.release_id
            || target.accepted_asset.asset_id == expected.accepted_asset.asset_id
            || target.release_tag == expected.release_tag
        {
            return Err(StateError::Invalid("Invalid re-trust source transition"));
        }
        let _lock = self.lock()?;
        self.require_no_intent()?;
        let mut data = self.load()?;
        if data
            .deliveries
            .iter()
            .any(|record| record.before.uuid == expected.uuid)
        {
            return Err(StateError::Invalid(
                "Native delivery pending; reconcile with update first",
            ));
        }
        let source = data
            .sources
            .iter_mut()
            .find(|source| source.uuid == expected.uuid)
            .ok_or(StateError::NotRegistered)?;
        if source != expected {
            return Err(StateError::Invalid("Source changed; review re-trust again"));
        }
        *source = target.clone();
        data.automatic.retain(|uuid| uuid != &expected.uuid);
        self.save_after(&data, before_commit)
    }

    /// Forget tracking only. Never touch an extension's files or settings.
    pub fn remove(&self, uuid: &ExtensionUuid) -> Result<(), StateError> {
        self.remove_inner(uuid, false, None, || Ok(()))
    }

    /// Explicit acknowledgment that the user has moved the backup outside the
    /// managed workspace. Never moves/deletes backup or installed files.
    pub fn remove_after_backup_moved(&self, uuid: &ExtensionUuid) -> Result<(), StateError> {
        self.remove_inner(uuid, true, None, || Ok(()))
    }

    fn remove_inner(
        &self,
        uuid: &ExtensionUuid,
        backup_moved: bool,
        expected: Option<(&Source, bool, Option<&PendingDelivery>)>,
        before_commit: impl FnOnce() -> Result<(), StateError>,
    ) -> Result<(), StateError> {
        if !self.check_directory()? {
            return Err(StateError::NotRegistered);
        }
        let _lock = self.lock()?;
        self.require_no_intent()?;
        let mut data = self.load()?;
        let source = data
            .sources
            .iter()
            .find(|source| &source.uuid == uuid)
            .ok_or(StateError::NotRegistered)?;
        if let Some((expected_source, expected_automatic, expected_pending)) = expected {
            let pending = data
                .deliveries
                .iter()
                .find(|delivery| &delivery.before.uuid == uuid);
            if source != expected_source
                || data.automatic.contains(uuid) != expected_automatic
                || pending != expected_pending
            {
                return Err(StateError::Invalid(
                    "Source, mode or pending delivery changed",
                ));
            }
        }
        if data.deliveries.iter().any(|d| &d.before.uuid == uuid) {
            return Err(StateError::Invalid(
                "Native delivery pending; reconcile with update first",
            ));
        }
        if source.previous.is_some() {
            if !backup_moved {
                return Err(StateError::Invalid(
                    "Previous tree is recorded; move the backup to a safe location, then use remove UUID --backup-moved",
                ));
            }
            let paths = crate::gnome::ExtensionPaths::resolve(uuid)
                .map_err(|_| StateError::Invalid("Cannot establish extension paths"))?;
            let layout = paths
                .bookkeeping_layout(uuid)
                .map_err(|_| StateError::Invalid("Cannot establish backup layout"))?;
            layout
                .check_workspace(uuid)
                .map_err(|_| StateError::Invalid("Cannot establish private backup workspace"))?;
            if source
                .installed
                .as_ref()
                .is_none_or(|installed| installed.path != layout.destination)
            {
                return Err(StateError::Invalid("Recorded backup destination differs"));
            }
            if crate::gnome::presence(&layout.previous(uuid))? != crate::gnome::Presence::Missing {
                return Err(StateError::Invalid("Backup remains at its managed path"));
            }
            match fs::read_dir(layout.staging(uuid)) {
                Ok(mut entries) => {
                    if entries.next().is_some() {
                        return Err(StateError::Invalid("Staging workspace is not empty"));
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.into()),
            }
        } else if backup_moved {
            return Err(StateError::Invalid("No recorded backup to forget"));
        }
        data.sources.retain(|source| &source.uuid != uuid);
        data.automatic.retain(|entry| entry != uuid);
        self.save_after(&data, before_commit)
    }

    fn remove_checked_inner(
        &self,
        expected: &Source,
        expected_automatic: bool,
        expected_pending: Option<&PendingDelivery>,
        before_commit: impl FnOnce() -> Result<(), StateError>,
    ) -> Result<(), StateError> {
        self.remove_inner(
            &expected.uuid,
            false,
            Some((expected, expected_automatic, expected_pending)),
            before_commit,
        )
    }

    /// Local authorization only. A changed or removed source cannot inherit
    /// consent, and old state with no permission list defaults to notification mode.
    pub fn automatic_updates(&self, uuid: &ExtensionUuid) -> Result<bool, StateError> {
        if !self.check_directory()? {
            return Ok(false);
        }
        Ok(self.load()?.automatic.contains(uuid))
    }

    pub fn set_automatic_updates(
        &self,
        expected: &Source,
        enabled: bool,
    ) -> Result<(), StateError> {
        self.set_automatic_updates_inner(expected, enabled, None, false, || Ok(()))
    }

    fn set_automatic_updates_inner(
        &self,
        expected: &Source,
        enabled: bool,
        expected_state: Option<(bool, Option<&PendingDelivery>)>,
        reject_pending_grant: bool,
        before_commit: impl FnOnce() -> Result<(), StateError>,
    ) -> Result<(), StateError> {
        let _lock = self.lock()?;
        self.require_no_intent()?;
        let mut data = self.load()?;
        if !data.sources.iter().any(|source| source == expected) {
            return Err(StateError::Invalid(
                "Source changed; review permission again",
            ));
        }
        if let Some((expected_automatic, expected_pending)) = expected_state {
            let pending = data
                .deliveries
                .iter()
                .find(|delivery| delivery.before.uuid == expected.uuid);
            if data.automatic.contains(&expected.uuid) != expected_automatic
                || pending != expected_pending
            {
                return Err(StateError::Invalid(
                    "Source, mode or pending delivery changed",
                ));
            }
            if enabled && reject_pending_grant && pending.is_some() {
                return Err(StateError::Invalid(
                    "Native delivery pending; reconcile with update first",
                ));
            }
        }
        if enabled && !expected.has_verified_baseline() {
            return Err(StateError::Invalid(
                "Automatic updates require a verified installed baseline; run update first",
            ));
        }
        if data.automatic.contains(&expected.uuid) != enabled {
            data.automatic.retain(|uuid| uuid != &expected.uuid);
            if enabled {
                data.automatic.push(expected.uuid.clone());
            }
            self.save_after(&data, before_commit)
        } else {
            // An explicit mode selection also resets notification history.
            before_commit()
        }
    }

    /// One bounded registry snapshot for periodic reconciliation.
    pub fn pending_deliveries(&self) -> Result<Vec<PendingDelivery>, StateError> {
        if !self.check_directory()? {
            return Ok(Vec::new());
        }
        Ok(self.load()?.deliveries)
    }

    /// Read-only lookup; portable exports intentionally omit delivery state.
    pub fn pending_delivery(
        &self,
        uuid: &ExtensionUuid,
    ) -> Result<Option<PendingDelivery>, StateError> {
        if !self.check_directory()? {
            return Ok(None);
        }
        Ok(self
            .load()?
            .deliveries
            .into_iter()
            .find(|delivery| &delivery.before.uuid == uuid))
    }

    /// Read-only atomic-file snapshot; do not create locks or directories.
    pub fn background_snapshot(&self) -> Result<crate::background::BackgroundState, StateError> {
        if !self.check_directory()? {
            return Ok(crate::background::BackgroundState::default());
        }
        let Some(bytes) = read_private(&self.directory.join("background.json"))? else {
            return Ok(crate::background::BackgroundState::default());
        };
        let state: crate::background::BackgroundState = serde_json::from_slice(&bytes)?;
        state.validate()?;
        Ok(state)
    }

    /// Hold the existing registry lock for a transaction or recovery attempt.
    /// No extension paths or session state are authorized by obtaining this guard.
    pub fn transaction(&self) -> Result<RegistryTransaction<'_>, StateError> {
        Ok(RegistryTransaction {
            registry: self,
            _lock: self.lock()?,
        })
    }

    /// Read-only diagnostic; a malformed intent is an error, never absence.
    pub fn pending_intent(&self) -> Result<Option<Intent>, StateError> {
        if !self.check_directory()? {
            return Ok(None);
        }
        let Some(bytes) = read_private(&self.directory.join("intent.json"))? else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_slice(&bytes)?))
    }

    fn require_no_intent(&self) -> Result<(), StateError> {
        if check_file(&self.directory.join("intent.json"))? {
            return Err(StateError::Invalid(
                "Pending transaction; recover before changing tracking",
            ));
        }
        Ok(())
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
        self.lock_named("state.lock")
    }

    /// Serialize periodic checks separately from source and intent writers.
    /// The production caller opens the same canonical trusted directory.
    pub fn background(&self) -> Result<BackgroundSession<'_>, StateError> {
        Ok(BackgroundSession {
            registry: self,
            _lock: self.lock_named("background.lock")?,
        })
    }

    fn lock_named(&self, name: &str) -> Result<File, StateError> {
        if !self.check_directory()? {
            let mut missing = Vec::new();
            for path in self.directory.ancestors() {
                match fs::metadata(path) {
                    Ok(meta) if meta.is_dir() => break,
                    Ok(_) => {
                        return Err(StateError::Invalid("Registry ancestor is not a directory"));
                    }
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
                let meta = fs::symlink_metadata(path)?;
                if !meta.is_dir() || meta.uid() != nix::unistd::geteuid().as_raw() {
                    return Err(StateError::Invalid("Unexpected created registry ancestor"));
                }
            }
        }
        if !self.check_directory()? {
            return Err(StateError::Invalid("Registry directory is unavailable"));
        }
        // Retry the complete user-owned ancestor chain even when a previous
        // attempt created directories but failed to persist their entries.
        // Stop after flushing the first non-user-owned parent.
        for path in self.directory.ancestors() {
            let directory = File::open(path)?;
            #[cfg(test)]
            crate::faults::hit("registry-ancestor-sync")?;
            directory.sync_all()?;
            if directory.metadata()?.uid() != nix::unistd::geteuid().as_raw() {
                break;
            }
        }
        let path = self.directory.join(name);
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
        let Some(bytes) = read_private(&self.directory.join("state.json"))? else {
            return Ok(Data::empty());
        };
        let data: Data = serde_json::from_slice(&bytes)?;
        data.validate()?;
        Ok(data)
    }

    // Called only under the registry lock. A crash before rename leaves the
    // previous state intact; a later writer may discard our private temp file.
    fn save(&self, data: &Data) -> Result<(), StateError> {
        self.write_private("state.json", &data.encode()?)
    }

    // Validate the entire proposed registry before invalidating capabilities.
    // The caller holds the state lock. A failure after the hook may still
    // conservatively invalidate notifications; never resurrect an old token.
    fn save_after(
        &self,
        data: &Data,
        before_commit: impl FnOnce() -> Result<(), StateError>,
    ) -> Result<(), StateError> {
        let bytes = data.encode()?;
        before_commit()?;
        self.write_private("state.json", &bytes)
    }

    // The appropriate state or background lock serializes each file. Only known private temporary
    // files can be removed; the intent target must be absent before creation.
    fn write_private(&self, name: &str, bytes: &[u8]) -> Result<(), StateError> {
        write_private_file(&self.directory, name, bytes)
    }
}

/// Atomically replace one private record in a directory whose caller already
/// serializes writers. Only the fixed `<name>.tmp` file is removed before
/// creation; the target changes by rename after a file sync, and the directory
/// is synced last. A crash before rename leaves the previous record intact.
pub(crate) fn write_private_file(
    directory: &Path,
    name: &str,
    bytes: &[u8],
) -> Result<(), StateError> {
    if bytes.len() as u64 >= MAX_BYTES {
        return Err(StateError::Invalid("Registry record exceeds size limit"));
    }
    let target = directory.join(name);
    let temp = directory.join(format!("{name}.tmp"));
    if check_file(&temp)? {
        fs::remove_file(&temp)?;
    }
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)?;
    #[cfg(test)]
    crate::faults::hit(&format!("{}-write", record_fault_prefix(name)))?;
    file.write_all(bytes)?;
    file.write_all(b"\n")?;
    #[cfg(test)]
    crate::faults::hit(&format!("{}-file-sync", record_fault_prefix(name)))?;
    file.sync_all()?;
    drop(file);
    #[cfg(test)]
    crate::faults::hit(&format!("{}-rename", record_fault_prefix(name)))?;
    fs::rename(&temp, &target)?;
    #[cfg(test)]
    crate::faults::hit(&format!("{}-dir-sync", record_fault_prefix(name)))?;
    File::open(directory)
        .and_then(|directory| directory.sync_all())
        .map_err(StateError::Durability)?;
    Ok(())
}

// Fault-injection names for the records written by `write_private_file`.
#[cfg(test)]
fn record_fault_prefix(name: &str) -> &'static str {
    match name {
        "intent.json" => "intent",
        "receipt.json" => "receipt",
        "stage.json" => "stage",
        _ => "state",
    }
}

/// Private background state, using the registry's bounded atomic I/O but
/// never its mutation lock or transaction files. Hold across a single batch
/// and notification delivery; dropping the guard releases the lock.
pub struct BackgroundSession<'a> {
    registry: &'a Registry,
    _lock: File,
}

impl BackgroundSession<'_> {
    // The background lock precedes the registry lock. Deterministic registry
    // refusals leave history alone; invalidation precedes the durable commit
    // so a removed and re-added identical source cannot inherit an old token.
    fn invalidate(&self, uuid: &ExtensionUuid) -> Result<(), StateError> {
        let mut state = self.load()?;
        if state.revoke_action(uuid) {
            self.save(&state)?;
        }
        Ok(())
    }

    pub fn remove_source(
        &self,
        uuid: &ExtensionUuid,
        backup_moved: bool,
    ) -> Result<(), StateError> {
        self.registry
            .remove_inner(uuid, backup_moved, None, || self.invalidate(uuid))
    }

    /// Remove tracking only when the complete state reviewed by the caller is
    /// still current. Removal never accepts the backup-moved escape hatch.
    pub fn remove_source_if(
        &self,
        expected: &Source,
        expected_automatic: bool,
        expected_pending: Option<&PendingDelivery>,
    ) -> Result<(), StateError> {
        self.registry
            .remove_checked_inner(expected, expected_automatic, expected_pending, || {
                self.invalidate(&expected.uuid)
            })
    }

    pub fn set_automatic_updates(
        &self,
        expected: &Source,
        enabled: bool,
    ) -> Result<(), StateError> {
        self.registry
            .set_automatic_updates_inner(expected, enabled, None, false, || {
                self.invalidate(&expected.uuid)
            })
    }

    /// Change automatic consent only if source, mode and pending state still
    /// match the reviewed values. Revocation is allowed for unverified and
    /// pending sources; granting requires a verified baseline and no pending
    /// delivery.
    pub fn set_automatic_updates_if(
        &self,
        expected: &Source,
        expected_automatic: bool,
        expected_pending: Option<&PendingDelivery>,
        enabled: bool,
    ) -> Result<(), StateError> {
        self.registry.set_automatic_updates_inner(
            expected,
            enabled,
            Some((expected_automatic, expected_pending)),
            true,
            || self.invalidate(&expected.uuid),
        )
    }

    pub fn retrust(&self, expected: &Source, target: &Source) -> Result<(), StateError> {
        self.registry
            .retrust_inner(expected, target, || self.invalidate(&expected.uuid))
    }

    pub fn load(&self) -> Result<crate::background::BackgroundState, StateError> {
        self.registry.background_snapshot()
    }

    pub fn save(&self, state: &crate::background::BackgroundState) -> Result<(), StateError> {
        state.validate()?;
        check_file(&self.registry.directory.join("background.json"))?;
        self.registry
            .write_private("background.json", &serde_json::to_vec(state)?)
    }
}

/// A single outstanding durable intent, protected by the same lock as
/// add/adopt/remove. Only the transaction coordinator may supply observations;
/// these methods do not prove that the caller synchronized the filesystem.
pub struct RegistryTransaction<'a> {
    registry: &'a Registry,
    _lock: File,
}

impl RegistryTransaction<'_> {
    /// Register a newly approved pin under the existing transaction lock.
    /// The caller must have freshly verified the remote pin and local layout.
    pub fn register(&self, source: Source) -> Result<(), StateError> {
        if source.installed.is_some() || source.previous.is_some() {
            return Err(StateError::Invalid(
                "Registration cannot record installed files",
            ));
        }
        self.registry.insert_locked(source)
    }

    pub fn check_layout(
        &self,
        layout: &crate::gnome::InstallationLayout,
    ) -> Result<(), Box<dyn std::error::Error>> {
        self.registry.check_mutation_layout(layout)
    }

    pub fn pending(&self) -> Result<Option<Intent>, StateError> {
        self.registry.pending_intent()
    }

    pub(crate) fn verify_delivery(&self, delivery: &PendingDelivery) -> Result<(), StateError> {
        self.registry.require_no_intent()?;
        if self
            .registry
            .pending_delivery(&delivery.before.uuid)?
            .as_ref()
            != Some(delivery)
        {
            return Err(StateError::Invalid("Pending delivery changed"));
        }
        Ok(())
    }

    pub(crate) fn record_delivery(&self, delivery: &PendingDelivery) -> Result<(), StateError> {
        self.registry.require_no_intent()?;
        let mut data = self.registry.load()?;
        if !data.sources.iter().any(|source| delivery.valid_for(source))
            || data
                .deliveries
                .iter()
                .any(|d| d.before.uuid == delivery.before.uuid)
        {
            return Err(StateError::Invalid("Source or pending delivery changed"));
        }
        let mut future = delivery.target.clone();
        if let Some(installed) = future.installed.as_mut() {
            installed.fingerprint = delivery.candidate;
            installed.asset = Some(future.accepted_asset);
        }
        let current = data
            .sources
            .iter_mut()
            .find(|source| delivery.valid_for(source))
            .ok_or(StateError::NotRegistered)?;
        *current = future;
        // Check future representation before exposing the package to Shell.
        drop(data.encode()?);
        let current = data
            .sources
            .iter_mut()
            .find(|source| source.uuid == delivery.before.uuid)
            .ok_or(StateError::NotRegistered)?;
        *current = delivery.before.clone();
        data.deliveries.push(delivery.clone());
        self.registry.save(&data)
    }

    // Only the delivery coordinator may abandon an exact unapplied record.
    // Revoke unattended permission so a failed package is not silently retried.
    pub(crate) fn abandon_delivery(
        &self,
        delivery: &PendingDelivery,
        background: &BackgroundSession<'_>,
    ) -> Result<(), StateError> {
        if !std::ptr::eq(self.registry, background.registry) {
            return Err(StateError::Invalid(
                "Background lock belongs to a different registry",
            ));
        }
        self.verify_delivery(delivery)?;
        let mut data = self.registry.load()?;
        data.deliveries.retain(|record| record != delivery);
        data.automatic.retain(|uuid| uuid != &delivery.before.uuid);
        self.registry
            .save_after(&data, || background.invalidate(&delivery.before.uuid))
    }

    pub(crate) fn finish_delivery(
        &self,
        delivery: &PendingDelivery,
        installed: InstalledIdentity,
    ) -> Result<(), StateError> {
        self.verify_delivery(delivery)?;
        let mut data = self.registry.load()?;
        let source = data
            .sources
            .iter_mut()
            .find(|source| delivery.valid_for(source))
            .ok_or(StateError::NotRegistered)?;
        let mut target = delivery.target.clone();
        target.installed = Some(installed);
        *source = target;
        data.deliveries.retain(|d| d != delivery);
        self.registry.save(&data)
    }

    pub(crate) fn current(&self, intent: &Intent) -> Result<Source, StateError> {
        let mut data = self.registry.load()?;
        Ok(Self::source(&mut data, intent)?.clone())
    }

    pub(crate) fn sync(&self) -> Result<(), StateError> {
        File::open(&self.registry.directory)?.sync_all()?;
        Ok(())
    }

    fn source<'a>(data: &'a mut Data, intent: &Intent) -> Result<&'a mut Source, StateError> {
        data.sources
            .iter_mut()
            .find(|source| source.uuid == intent.before.uuid)
            .ok_or(StateError::NotRegistered)
    }

    /// Publish an intent only from an observed initial state. The caller must
    /// have verified, flushed and authorized all input trees before this call.
    pub(crate) fn record(&self, intent: &Intent, trees: Trees) -> Result<(), StateError> {
        self.registry.require_no_intent()?;
        let mut data = self.registry.load()?;
        if data
            .deliveries
            .iter()
            .any(|d| d.before.uuid == intent.before.uuid)
        {
            return Err(StateError::Invalid(
                "Native delivery pending; reconcile with update first",
            ));
        }
        let source = Self::source(&mut data, intent)?;
        if intent.classify(source, trees) != Recovery::NotApplied {
            return Err(StateError::Invalid("Transaction initial identity conflict"));
        }
        *source = intent.after.clone();
        // The future state must fit before any live tree can be replaced.
        // A full registry could otherwise leave an uncommittable transaction.
        drop(data.encode()?);
        self.registry
            .write_private("intent.json", &serde_json::to_vec_pretty(intent)?)
    }

    /// Commit only after the coordinator has synced both rename parents and
    /// verified the resulting fingerprints. The intent is deliberately retained.
    pub(crate) fn commit(&self, trees: Trees) -> Result<(), StateError> {
        let intent = self
            .pending()?
            .ok_or(StateError::Invalid("No pending transaction"))?;
        let mut data = self.registry.load()?;
        let source = Self::source(&mut data, &intent)?;
        let expected = if intent.operation == Operation::Refresh {
            Recovery::NotApplied
        } else {
            Recovery::CommitRegistry
        };
        if intent.classify(source, trees) != expected {
            return Err(StateError::Invalid("Transaction commit identity conflict"));
        }
        *source = intent.after;
        self.registry.save(&data)
    }

    /// Only a fully committed and finalized filesystem state may clear intent.
    pub(crate) fn finish(&self, trees: Trees) -> Result<(), StateError> {
        let intent = self
            .pending()?
            .ok_or(StateError::Invalid("No pending transaction"))?;
        let mut data = self.registry.load()?;
        if intent.classify(Self::source(&mut data, &intent)?, trees) != Recovery::Finish {
            return Err(StateError::Invalid("Transaction final identity conflict"));
        }
        self.clear_intent()
    }

    /// Cancel only a proven initial state. Neither registry pins nor any
    /// extension tree may change; the candidate is retained for inspection.
    pub(crate) fn abandon(&self, expected: &Intent, trees: Trees) -> Result<(), StateError> {
        let intent = self
            .pending()?
            .ok_or(StateError::Invalid("No pending transaction"))?;
        let mut data = self.registry.load()?;
        if &intent != expected
            || intent.classify(Self::source(&mut data, &intent)?, trees) != Recovery::NotApplied
        {
            return Err(StateError::Invalid(
                "Cannot abandon an applied or conflicting transaction",
            ));
        }
        self.clear_intent()
    }

    fn clear_intent(&self) -> Result<(), StateError> {
        // Re-sync the registry directory before removing a recovery record,
        // including after a prior state replacement with uncertain durability.
        File::open(&self.registry.directory)?.sync_all()?;
        #[cfg(test)]
        crate::faults::hit("intent-remove")?;
        fs::remove_file(self.registry.directory.join("intent.json"))?;
        #[cfg(test)]
        crate::faults::hit("intent-final-sync")?;
        File::open(&self.registry.directory)
            .and_then(|directory| directory.sync_all())
            .map_err(StateError::Durability)?;
        Ok(())
    }
}

pub(crate) fn read_private(path: &Path) -> Result<Option<Vec<u8>>, StateError> {
    if !check_file(path)? {
        return Ok(None);
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)?;
    check_metadata(&file.metadata()?)?;
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(StateError::Invalid("Registry record exceeds size limit"));
    }
    Ok(Some(bytes))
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

#[cfg(test)]
mod tests {
    use super::*;

    fn retry_registry_busy<T>(mut operation: impl FnMut() -> Result<T, StateError>) -> T {
        for attempt in 0..200 {
            match operation() {
                Ok(value) => return value,
                Err(StateError::Busy) if attempt < 199 => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(error) => panic!("registry test operation failed: {error}"),
            }
        }
        unreachable!("the final registry attempt returns or panics")
    }

    #[test]
    fn native_reconciliation_preserves_backup_when_exact_fingerprints_converge() {
        static NEXT_ROOT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let root = loop {
            let nonce = NEXT_ROOT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let candidate = std::env::temp_dir().join(format!(
                "extstream-backup-convergence-{}-{nonce}",
                std::process::id()
            ));
            match DirBuilder::new().mode(0o700).create(&candidate) {
                Ok(()) => break candidate,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create isolated test root: {error}"),
            }
        };
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let registry = Registry::new(root.join("state/extstream")).unwrap();
        let uuid: ExtensionUuid = "test@example.org".parse().unwrap();
        let asset = crate::source::AssetIdentity {
            release_id: 1.try_into().unwrap(),
            asset_id: 2.try_into().unwrap(),
            digest: Sha256Digest::from_bytes([1; 32]),
        };
        let mut before = Source {
            uuid: uuid.clone(),
            repository: crate::source::RepositoryIdentity {
                repository_id: 3.try_into().unwrap(),
                owner_id: 4.try_into().unwrap(),
                url: "https://github.com/test/example".parse().unwrap(),
            },
            asset_name: "extension.zip".into(),
            release_tag: "v1".into(),
            accepted_asset: asset,
            installed: None,
            previous: None,
        };
        retry_registry_busy(|| registry.add(before.clone()));
        let path = root.join(uuid.as_str());
        before.installed = Some(InstalledIdentity {
            path: path.clone(),
            fingerprint: Sha256Digest::from_bytes([2; 32]),
            asset: Some(asset),
        });
        before.previous = Some(InstalledIdentity {
            path: path.clone(),
            fingerprint: Sha256Digest::from_bytes([3; 32]),
            asset: Some(asset),
        });
        let mut data = registry.load().unwrap();
        data.sources = vec![before.clone()];
        registry.save(&data).unwrap();
        let mut target = before.clone();
        target.release_tag = "v2".into();
        target.accepted_asset.release_id = 5.try_into().unwrap();
        target.accepted_asset.asset_id = 6.try_into().unwrap();
        let record = PendingDelivery {
            before: before.clone(),
            target: target.clone(),
            candidate: Sha256Digest::from_bytes([4; 32]),
            delivered: Sha256Digest::from_bytes([5; 32]),
        };
        assert_eq!(record.target.installed, record.before.installed);
        let guard = retry_registry_busy(|| registry.transaction());
        guard.record_delivery(&record).unwrap();
        // Model the exact observed fingerprint after GNOME recreates
        // directories. This used to be rejected by Data::validate.
        let installed = InstalledIdentity {
            path,
            fingerprint: before.previous.as_ref().unwrap().fingerprint,
            asset: Some(target.accepted_asset),
        };
        guard.finish_delivery(&record, installed.clone()).unwrap();
        target.installed = Some(installed);
        assert_ne!(target.installed, record.target.installed);
        // Public Registry reads acquire a fresh nonblocking lock. Release the
        // transaction guard before using those APIs, then reacquire it for the
        // next modeled delivery.
        drop(guard);
        assert_eq!(
            retry_registry_busy(|| registry.list()),
            vec![target.clone()]
        );
        assert_eq!(target.previous, before.previous);
        assert!(registry.pending_delivery(&uuid).unwrap().is_none());
        // A subsequent delivery must remain representable as well.
        let mut next = target.clone();
        next.release_tag = "v3".into();
        next.accepted_asset.release_id = 7.try_into().unwrap();
        next.accepted_asset.asset_id = 8.try_into().unwrap();
        let next_record = PendingDelivery {
            before: target,
            target: next.clone(),
            candidate: Sha256Digest::from_bytes([6; 32]),
            delivered: Sha256Digest::from_bytes([7; 32]),
        };
        let guard = retry_registry_busy(|| registry.transaction());
        guard.record_delivery(&next_record).unwrap();
        let mut identity = next.installed.clone().unwrap();
        identity.fingerprint = Sha256Digest::from_bytes([8; 32]);
        identity.asset = Some(next.accepted_asset);
        guard
            .finish_delivery(&next_record, identity.clone())
            .unwrap();
        next.installed = Some(identity);
        drop(guard);
        assert_eq!(retry_registry_busy(|| registry.list()), vec![next]);
        assert!(registry.pending_delivery(&uuid).unwrap().is_none());
    }

    #[test]
    fn retry_flushes_existing_registry_ancestors() {
        let root =
            std::env::temp_dir().join(format!("extstream-registry-retry-{}", std::process::id()));
        DirBuilder::new().mode(0o700).create(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let registry = Registry::new(root.join("state/extstream")).unwrap();
        crate::faults::arm("registry-ancestor-sync");
        assert!(registry.transaction().is_err());
        assert!(crate::faults::consumed());
        assert!(registry.directory.is_dir());
        crate::faults::arm("registry-ancestor-sync");
        assert!(registry.transaction().is_err());
        assert!(crate::faults::consumed());
        assert!(registry.transaction().is_ok());
        assert!(registry.pending_intent().unwrap().is_none());
    }
}
