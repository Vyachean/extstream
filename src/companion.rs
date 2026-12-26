//! Read-only, versioned views consumed by the optional GNOME companion.
use std::io::Read;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use std::ffi::OsStr;

use extstream::delivery::{self, DeliveryStatus};
use extstream::gnome::{self, InstalledStatus, Presence};
use extstream::source::{ExtensionUuid, Sha256Digest};
use extstream::state::PendingDelivery;
use extstream::state::{Registry, RegistrySnapshot, Source};
use sha2::{Digest, Sha256};

use super::{mutation, tracking};

const MAX_VIEW_BYTES: usize = 256 * 1024;
const MAX_OBSERVATION_TIME: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct SourceActionPreview {
    format: &'static str,
    version: u32,
    uuid: ExtensionUuid,
    action: String,
    repository_url: extstream::source::RepositoryUrl,
    repository_id: String,
    owner_id: String,
    release_tag: String,
    release_id: String,
    asset_id: String,
    digest: String,
    current_mode: String,
    verified_baseline: bool,
    pending: bool,
    has_previous: bool,
    restrictions: Vec<String>,
    warning: String,
    state_binding: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SourceActionRequest {
    format: String,
    version: u32,
    uuid: ExtensionUuid,
    action: String,
    repository_url: String,
    repository_id: String,
    owner_id: String,
    release_tag: String,
    release_id: String,
    asset_id: String,
    digest: String,
    current_mode: String,
    verified_baseline: bool,
    pending: bool,
    has_previous: bool,
    restrictions: Vec<String>,
    warning: String,
    state_binding: String,
}

impl SourceActionRequest {
    fn validate(self) -> Result<SourceActionPreview, Box<dyn std::error::Error>> {
        if self.format != "extstream-companion-source-action-preview"
            || self.version != 1
            || !matches!(self.action.as_str(), "notify" | "auto" | "remove")
            || !matches!(self.current_mode.as_str(), "notify" | "auto")
            || self.repository_id.parse::<std::num::NonZeroU64>().is_err()
            || self.owner_id.parse::<std::num::NonZeroU64>().is_err()
            || self.release_id.parse::<std::num::NonZeroU64>().is_err()
            || self.asset_id.parse::<std::num::NonZeroU64>().is_err()
            || self.release_tag.is_empty()
        {
            return Err("Invalid source action preview request".into());
        }
        let url: extstream::source::RepositoryUrl = self.repository_url.parse()?;
        let digest: extstream::source::Sha256Digest = self.digest.parse()?;
        let state_binding: Sha256Digest = self.state_binding.parse()?;
        if url.to_string() != self.repository_url
            || digest.to_string() != self.digest
            || state_binding.to_string() != self.state_binding
        {
            return Err("Non-canonical source action preview request".into());
        }
        Ok(SourceActionPreview {
            format: "extstream-companion-source-action-preview",
            version: 1,
            uuid: self.uuid,
            action: self.action,
            repository_url: url,
            repository_id: self.repository_id,
            owner_id: self.owner_id,
            release_tag: self.release_tag,
            release_id: self.release_id,
            asset_id: self.asset_id,
            digest: digest.to_string(),
            current_mode: self.current_mode,
            verified_baseline: self.verified_baseline,
            pending: self.pending,
            has_previous: self.has_previous,
            restrictions: self.restrictions,
            warning: self.warning,
            state_binding: self.state_binding,
        })
    }
}

#[derive(Serialize)]
struct ActionBinding<'a> {
    source: &'a Source,
    automatic: bool,
    pending: Option<&'a PendingDelivery>,
}

fn action_preview(
    snapshot: &RegistrySnapshot,
    source: &Source,
    action: &str,
) -> Result<SourceActionPreview, Box<dyn std::error::Error>> {
    let automatic = snapshot.automatic_updates(&source.uuid);
    let pending = snapshot.pending_delivery(&source.uuid);
    let binding = Sha256Digest::from_bytes(
        Sha256::digest(serde_json::to_vec(&ActionBinding {
            source,
            automatic,
            pending,
        })?)
        .into(),
    );
    Ok(SourceActionPreview {
        format: "extstream-companion-source-action-preview",
        version: 1,
        uuid: source.uuid.clone(),
        action: action.to_owned(),
        repository_url: source.repository.url.clone(),
        repository_id: source.repository.repository_id.to_string(),
        owner_id: source.repository.owner_id.to_string(),
        release_tag: source.release_tag.clone(),
        release_id: source.accepted_asset.release_id.to_string(),
        asset_id: source.accepted_asset.asset_id.to_string(),
        digest: source.accepted_asset.digest.to_string(),
        current_mode: if automatic { "auto" } else { "notify" }.into(),
        verified_baseline: source.has_verified_baseline(),
        pending: pending.is_some(),
        has_previous: source.previous.is_some(),
        restrictions: [
            (action == "auto" && pending.is_some())
                .then_some("pending delivery blocks automatic mode"),
            (action == "auto" && !source.has_verified_baseline())
                .then_some("automatic mode requires a verified installed baseline"),
            (action == "remove" && pending.is_some())
                .then_some("pending delivery blocks source removal"),
            (action == "remove" && source.previous.is_some())
                .then_some("recorded previous tree blocks source removal"),
        ]
        .into_iter()
        .flatten()
        .map(str::to_owned)
        .collect(),
        warning: if action == "auto" {
            "Future compatible verified stable updates may be delivered without prompts. Extensions run user code. GNOME delivery is nontransactional and creates no new rollback backup.".into()
        } else if action == "remove" {
            "Removing this source stops tracking and keeps installed extension files. Revoking automatic permission affects future updates only.".into()
        } else {
            String::new()
        },
        state_binding: binding.to_string(),
    })
}

pub(super) fn source_action_preview(
    uuid: &OsStr,
    action: &OsStr,
) -> Result<(), Box<dyn std::error::Error>> {
    let uuid: ExtensionUuid = uuid.to_str().ok_or("Invalid extension UUID")?.parse()?;
    let action = action
        .to_str()
        .filter(|v| matches!(*v, "notify" | "auto" | "remove"))
        .ok_or("Invalid source action")?;
    let registry = Registry::open_default()?;
    if registry.pending_intent()?.is_some() {
        return Err("Unresolved transaction; inspect extstream recover --dry-run".into());
    }
    let snapshot = registry.snapshot()?;
    let source = snapshot
        .sources()
        .iter()
        .find(|s| s.uuid == uuid)
        .ok_or("UUID is not registered")?;
    emit(&action_preview(&snapshot, source, action)?)
}

pub(super) fn apply_source_action(
    uuid: &OsStr,
    action: &OsStr,
) -> Result<(), Box<dyn std::error::Error>> {
    let uuid: ExtensionUuid = uuid.to_str().ok_or("Invalid extension UUID")?.parse()?;
    let action = action
        .to_str()
        .filter(|v| matches!(*v, "notify" | "auto" | "remove"))
        .ok_or("Invalid source action")?;
    let mut input = Vec::new();
    std::io::stdin()
        .take((MAX_VIEW_BYTES + 1) as u64)
        .read_to_end(&mut input)?;
    if input.is_empty() || input.len() > MAX_VIEW_BYTES {
        return Err("Source action preview request must be between 1 and 256 KiB".into());
    }
    let request = serde_json::from_slice::<SourceActionRequest>(&input)?.validate()?;
    if request.uuid != uuid || request.action != action {
        return Err("Preview UUID or action does not match command; review again".into());
    }
    let registry = Registry::open_default()?;
    let snapshot = registry.snapshot()?;
    if registry.pending_intent()?.is_some() {
        return Err("Unresolved transaction; inspect extstream recover --dry-run".into());
    }
    let source = snapshot
        .sources()
        .iter()
        .find(|s| s.uuid == uuid)
        .ok_or("UUID is not registered")?;
    if action_preview(&snapshot, source, action)? != request {
        return Err("Source state changed; review the action again".into());
    }
    if action == "auto" {
        if !source.has_verified_baseline() {
            return Err("Automatic updates require a verified installed baseline".into());
        }
        if snapshot.pending_delivery(&uuid).is_some() {
            return Err("Pending delivery prevents automatic updates".into());
        }
        tracking::verify_automatic_baseline(source)?;
    }
    if action == "remove"
        && (snapshot.pending_delivery(&uuid).is_some() || source.previous.is_some())
    {
        return Err("Pending delivery or recorded previous tree prevents source removal".into());
    }
    registry.recheck_tracking_directory()?;
    let registry = Registry::open_default_write()?;
    let session = registry.background()?;
    if action == "remove" {
        session.remove_source_if(
            source,
            snapshot.automatic_updates(&uuid),
            snapshot.pending_delivery(&uuid),
        )?;
    } else {
        session.set_automatic_updates_if(
            source,
            snapshot.automatic_updates(&uuid),
            snapshot.pending_delivery(&uuid),
            action == "auto",
        )?;
    }
    emit(
        &serde_json::json!({"format":"extstream-companion-source-action-result","version":1,"uuid":uuid,"action":action}),
    )
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct InstallPreview {
    format: &'static str,
    version: u32,
    repository_url: extstream::source::RepositoryUrl,
    repository_id: String,
    owner_id: String,
    uuid: ExtensionUuid,
    display_name: String,
    release_tag: String,
    release_id: String,
    asset_name: String,
    asset_id: String,
    digest: String,
    gnome_major: u32,
    registered_only: bool,
    existing_mode: Option<String>,
    available_modes: [String; 2],
}

fn deserialize_required_nullable_string<'de, D>(deserializer: D) -> Result<Option<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Option::<String>::deserialize(deserializer)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct InstallRequest {
    format: String,
    version: u32,
    repository_url: String,
    repository_id: String,
    owner_id: String,
    uuid: ExtensionUuid,
    display_name: String,
    release_tag: String,
    release_id: String,
    asset_name: String,
    asset_id: String,
    digest: String,
    gnome_major: u32,
    registered_only: bool,
    #[serde(deserialize_with = "deserialize_required_nullable_string")]
    existing_mode: Option<String>,
    available_modes: [String; 2],
}

impl InstallRequest {
    fn preview(self) -> Result<InstallPreview, Box<dyn std::error::Error>> {
        if self.format != "extstream-companion-install-preview"
            || self.version != 1
            || self.repository_id.parse::<std::num::NonZeroU64>().is_err()
            || self.owner_id.parse::<std::num::NonZeroU64>().is_err()
            || self.release_id.parse::<std::num::NonZeroU64>().is_err()
            || self.asset_id.parse::<std::num::NonZeroU64>().is_err()
            || self.gnome_major == 0
            || self.release_tag.is_empty()
            || self.asset_name.is_empty()
            || self.display_name.is_empty()
            || !matches!(
                self.existing_mode.as_deref(),
                None | Some("notify") | Some("auto")
            )
            || self.available_modes != ["notify", "auto"]
        {
            return Err("Invalid install preview request".into());
        }
        let repository_url: extstream::source::RepositoryUrl = self.repository_url.parse()?;
        let digest: extstream::source::Sha256Digest = self.digest.parse()?;
        if repository_url.to_string() != self.repository_url || digest.to_string() != self.digest {
            return Err("Install preview request contains non-canonical identity fields".into());
        }
        Ok(InstallPreview {
            format: "extstream-companion-install-preview",
            version: self.version,
            repository_url,
            repository_id: self.repository_id,
            owner_id: self.owner_id,
            uuid: self.uuid,
            display_name: self.display_name,
            release_tag: self.release_tag,
            release_id: self.release_id,
            asset_name: self.asset_name,
            asset_id: self.asset_id,
            digest: digest.to_string(),
            gnome_major: self.gnome_major,
            registered_only: self.registered_only,
            existing_mode: self.existing_mode,
            available_modes: self.available_modes,
        })
    }
}

/// Verify and describe the exact candidate for a future companion install.
/// This path intentionally does not acquire a mutation lock or allocate paths.
pub(super) fn install_preview(url: &OsStr) -> Result<(), Box<dyn std::error::Error>> {
    let prepared = prepare_install_preview(url, false)?;
    emit(&prepared.preview)
}

struct PreparedInstall {
    preview: InstallPreview,
    registered: Option<Source>,
    source: Source,
    verified: extstream::github::VerifiedRelease,
    bytes: Vec<u8>,
    checker: extstream::github::Checker,
    layout: extstream::gnome::InstallationLayout,
}

fn prepare_install_preview(
    url: &OsStr,
    reserve_apply: bool,
) -> Result<PreparedInstall, Box<dyn std::error::Error>> {
    let requested: extstream::source::RepositoryUrl = url
        .to_str()
        .ok_or("Invalid GitHub repository URL")?
        .parse()?;
    let registry = Registry::open_default()?;
    let snapshot = registry.snapshot()?;
    if registry.pending_intent()?.is_some() {
        return Err("Unresolved transaction; inspect extstream recover --dry-run".into());
    }
    let matching: Vec<_> = snapshot
        .sources()
        .iter()
        .filter(|source| source.repository.url == requested)
        .collect();
    if matching.len() > 1 {
        return Err(
            "Multiple registered sources match this repository; resolve them before previewing"
                .into(),
        );
    }
    let registered = matching.first().map(|source| (*source).clone());
    if registered
        .as_ref()
        .is_some_and(|source| source.installed.is_some())
    {
        return Err("Repository already has a managed installation; preview does not update managed sources".into());
    }
    let major = gnome::graphical_major()?;
    let mut checker = extstream::github::Checker::new();
    let (source, verified, bytes) = if let Some(pin) = registered.as_ref() {
        checker.require_requests(if reserve_apply { 8 } else { 5 })?;
        let (verified, bytes) = checker.download_pin(pin, major)?;
        (pin.clone(), verified, bytes)
    } else {
        let (repository, release) = checker.discover(&requested)?;
        if release.assets.len() != 1 {
            return Err(format!(
                "Expected exactly one supported ZIP candidate, found {}; use extstream install {requested} to choose interactively",
                release.assets.len()
            ).into());
        }
        let asset = release.assets[0]
            .identity(release.id)
            .ok_or("ZIP candidate has no published SHA-256 digest")?;
        let (source, verified, bytes) = tracking::discover_selected_source(
            &repository,
            asset,
            major,
            &mut checker,
            !reserve_apply,
        )?;
        (source, verified, bytes)
    };
    if snapshot
        .sources()
        .iter()
        .any(|current| current.uuid == source.uuid && registered.as_ref() != Some(current))
    {
        return Err("Candidate UUID conflicts with an existing registration".into());
    }
    if snapshot.pending_delivery(&source.uuid).is_some() {
        return Err("UUID has a pending delivery; resolve it before previewing".into());
    }
    let paths = gnome::ExtensionPaths::resolve(&source.uuid)?;
    let layout = paths.installation_layout(&source.uuid)?;
    layout.check_workspace(&source.uuid)?;
    registry.check_mutation_layout(&layout)?;
    mutation::require_empty_staging(&layout.staging(&source.uuid))?;
    mutation::authorize_fresh(&source.uuid, &layout, major)?;
    let current = registry.snapshot()?;
    if !same_snapshot(&current, &snapshot) || registry.pending_intent()?.is_some() {
        return Err("Registry changed while preparing preview; retry".into());
    }
    let mode = registered.as_ref().map(|source| {
        if snapshot.automatic_updates(&source.uuid) {
            "auto"
        } else {
            "notify"
        }
    });
    let output = InstallPreview {
        format: "extstream-companion-install-preview",
        version: 1,
        repository_url: source.repository.url.clone(),
        repository_id: source.repository.repository_id.to_string(),
        owner_id: source.repository.owner_id.to_string(),
        uuid: source.uuid.clone(),
        display_name: verified.package.name.clone(),
        release_tag: verified.release_tag.clone(),
        release_id: source.accepted_asset.release_id.to_string(),
        asset_name: verified.asset_name.clone(),
        asset_id: source.accepted_asset.asset_id.to_string(),
        digest: source.accepted_asset.digest.to_string(),
        gnome_major: major,
        registered_only: registered.is_some(),
        existing_mode: mode.map(str::to_owned),
        available_modes: ["notify".to_owned(), "auto".to_owned()],
    };
    Ok(PreparedInstall {
        preview: output,
        registered,
        source,
        verified,
        bytes,
        checker,
        layout,
    })
}

#[derive(Serialize)]
struct InstallResult<'a> {
    format: &'static str,
    version: u32,
    uuid: &'a ExtensionUuid,
    installed_tag: &'a str,
    mode: &'static str,
}

pub(super) fn apply_install(url: &OsStr, mode: &OsStr) -> Result<(), Box<dyn std::error::Error>> {
    let mode = mode
        .to_str()
        .filter(|value| matches!(*value, "notify" | "auto"))
        .ok_or("Install mode must be notify or auto")?;
    let mut input = Vec::new();
    std::io::stdin()
        .take((MAX_VIEW_BYTES + 1) as u64)
        .read_to_end(&mut input)?;
    if input.is_empty() || input.len() > MAX_VIEW_BYTES {
        return Err("Install preview request must be between 1 and 256 KiB".into());
    }
    let request: InstallPreview = serde_json::from_slice::<InstallRequest>(&input)?.preview()?;
    let url_text = url.to_str().ok_or("Invalid GitHub repository URL")?;
    let requested: extstream::source::RepositoryUrl = url_text.parse()?;
    if request.repository_url != requested {
        return Err("Install preview URL does not match the command URL; review again".into());
    }
    let mut prepared = prepare_install_preview(url, true)?;
    if prepared.preview != request {
        return Err("Verified install identity changed; review the preview again".into());
    }
    if prepared.preview.gnome_major != extstream::gnome::graphical_major()? {
        return Err("GNOME major changed; review the preview again".into());
    }
    let registry = Registry::open_default_write()?;
    let register = prepared.registered.is_none();
    let source = prepared.registered.as_ref().unwrap_or(&prepared.source);
    if source != &prepared.source {
        return Err("Registered source changed; review the preview again".into());
    }
    if let Err(error) = super::mutation::apply_verified(
        &registry,
        (source, source),
        (&prepared.verified, &prepared.bytes),
        &prepared.layout,
        super::mutation::ApplyContext {
            major: prepared.preview.gnome_major,
            graphical: true,
            register,
            machine: true,
            reviewed_registered_only: prepared.preview.registered_only,
            reviewed_mode: prepared
                .preview
                .existing_mode
                .as_deref()
                .map(|value| value == "auto"),
        },
        &mut prepared.checker,
    ) {
        if register {
            eprintln!(
                "Apply did not complete; registration, transaction intent or files may remain. No success result was emitted."
            );
            eprintln!(
                "Inspect `extstream list`, `extstream doctor {}` and `extstream recover --dry-run` before retrying; preserve unknown files.",
                source.uuid
            );
        }
        return Err(error);
    }
    if let Err(error) = super::mutation::finalize_fresh_install_mode(
        &registry,
        source,
        &prepared.layout,
        mode == "auto",
    ) {
        let detail = match error {
            super::mutation::FreshInstallModeError::Verification(error)
            | super::mutation::FreshInstallModeError::Mode(error) => error,
        };
        eprintln!("Installation completed, but mode finalization failed: {detail}");
        eprintln!(
            "Installed UUID {}; inspect extstream list before retrying.",
            source.uuid
        );
        return Err("Installation succeeded with mode finalization incomplete".into());
    }
    emit(&InstallResult {
        format: "extstream-companion-install-result",
        version: 1,
        uuid: &source.uuid,
        installed_tag: &source.release_tag,
        mode: if mode == "auto" { "auto" } else { "notify" },
    })
}

#[derive(Serialize)]
struct SourcesEnvelope<'a> {
    format: &'static str,
    version: u32,
    sources: Vec<SourceRow<'a>>,
}

#[derive(Serialize)]
struct SourceRow<'a> {
    uuid: &'a ExtensionUuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    display_name: Option<String>,
    url: &'a extstream::source::RepositoryUrl,
    mode: &'static str,
    installed_version: Option<&'a str>,
    available_version: Option<&'a str>,
    state: &'static str,
}

#[derive(Serialize)]
struct PendingEnvelope<'a> {
    format: &'static str,
    version: u32,
    pending: Vec<PendingRow<'a>>,
}

#[derive(Serialize)]
struct PendingRow<'a> {
    uuid: &'a ExtensionUuid,
    version: &'a str,
}

pub(super) fn sources_json() -> Result<(), Box<dyn std::error::Error>> {
    let registry = Registry::open_default()?;
    let snapshot = registry.snapshot()?;
    if registry.pending_intent()?.is_some() {
        return Err("Unresolved transaction; inspect extstream recover --dry-run".into());
    }
    let started = Instant::now();
    let mut sources = snapshot.sources().iter().collect::<Vec<_>>();
    sources.sort_by(|a, b| a.uuid.as_str().cmp(b.uuid.as_str()));
    let mut rows = Vec::with_capacity(sources.len());
    for source in sources {
        budget(started)?;
        let observation = observe(&snapshot, source)?;
        budget(started)?;
        let auto = snapshot.automatic_updates(&source.uuid);
        rows.push(SourceRow {
            uuid: &source.uuid,
            // Names are decorative and only exposed alongside a verified matching
            // installed observation. Conflicts and pending rows keep their UUID.
            display_name: if observation.state == "installed"
                && observation.installed_version.is_some()
            {
                gnome::extension_name(source)
            } else {
                None
            },
            url: &source.repository.url,
            mode: if auto { "auto" } else { "notify" },
            installed_version: observation.installed_version,
            available_version: observation.available_version,
            state: observation.state,
        });
    }
    let current = registry.snapshot()?;
    if !same_snapshot(&current, &snapshot) || registry.pending_intent()?.is_some() {
        return Err("Registry changed while reading companion view; retry".into());
    }
    emit(&SourcesEnvelope {
        format: "extstream-companion-sources",
        version: 1,
        sources: rows,
    })
}

pub(super) fn pending_json() -> Result<(), Box<dyn std::error::Error>> {
    let registry = Registry::open_default()?;
    let snapshot = registry.snapshot()?;
    if registry.pending_intent()?.is_some() {
        return Err("Unresolved transaction; inspect extstream recover --dry-run".into());
    }
    let started = Instant::now();
    let mut rows = Vec::new();
    let mut sources = snapshot.sources().iter().collect::<Vec<_>>();
    sources.sort_by(|a, b| a.uuid.as_str().cmp(b.uuid.as_str()));
    for source in sources {
        budget(started)?;
        let observation = observe_pending(&snapshot, source)?;
        budget(started)?;
        if observation.state == "pending" {
            rows.push(PendingRow {
                uuid: &source.uuid,
                version: observation
                    .available_version
                    .expect("pending target has a version"),
            });
        }
    }
    let current = registry.snapshot()?;
    if !same_snapshot(&current, &snapshot) || registry.pending_intent()?.is_some() {
        return Err("Registry changed while reading companion view; retry".into());
    }
    emit(&PendingEnvelope {
        format: "extstream-companion-pending",
        version: 1,
        pending: rows,
    })
}

fn same_snapshot(a: &RegistrySnapshot, b: &RegistrySnapshot) -> bool {
    a.sources() == b.sources()
        && a.deliveries() == b.deliveries()
        && a.sources()
            .iter()
            .all(|source| a.automatic_updates(&source.uuid) == b.automatic_updates(&source.uuid))
}

fn observe_pending<'a>(
    snapshot: &'a RegistrySnapshot,
    source: &'a Source,
) -> Result<Observation<'a>, Box<dyn std::error::Error>> {
    let layout = trusted_layout(&source.uuid)?;
    let own_pending = layout.pending_path(&source.uuid)?;
    let Some(record) = snapshot.pending_delivery(&source.uuid) else {
        if gnome::presence(&own_pending)? != Presence::Missing {
            return Err(
                format!("Untracked pending tree for {}; view is unsafe", source.uuid).into(),
            );
        }
        return Ok(Observation {
            state: "not-pending",
            installed_version: None,
            available_version: None,
        });
    };
    let status = delivery::status(&layout, record)?;
    Ok(Observation {
        state: if status == DeliveryStatus::Pending {
            "pending"
        } else {
            "not-pending"
        },
        installed_version: None,
        available_version: (status == DeliveryStatus::Pending)
            .then_some(record.target.release_tag.as_str()),
    })
}

struct Observation<'a> {
    state: &'static str,
    installed_version: Option<&'a str>,
    available_version: Option<&'a str>,
}

fn observe<'a>(
    snapshot: &'a RegistrySnapshot,
    source: &'a Source,
) -> Result<Observation<'a>, Box<dyn std::error::Error>> {
    let layout = trusted_layout(&source.uuid)?;
    let own_pending = layout.pending_path(&source.uuid)?;
    let local =
        gnome::installed_status(&layout.destination, &source.uuid, source.installed.as_ref())?;
    let record = snapshot.pending_delivery(&source.uuid);
    let delivery = match record {
        Some(record) => Some(delivery::status(&layout, record)?),
        None => None,
    };
    let pending = if delivery == Some(DeliveryStatus::Pending)
        && local == InstalledStatus::Matches
        && record.is_some_and(|r| r.before.installed == source.installed)
    {
        record.map(|r| r.target.release_tag.as_str())
    } else {
        None
    };
    if record.is_none() && gnome::presence(&own_pending)? != Presence::Missing {
        return Err(format!("Untracked pending tree for {}; view is unsafe", source.uuid).into());
    }
    let installed_version = if local == InstalledStatus::Matches {
        source.installed.as_ref().and_then(|installed| {
            (installed.asset == Some(source.accepted_asset)).then_some(source.release_tag.as_str())
        })
    } else if delivery == Some(DeliveryStatus::Applied) {
        record.map(|r| r.target.release_tag.as_str())
    } else {
        None
    };
    let state = if pending.is_some() {
        "pending"
    } else if delivery == Some(DeliveryStatus::Applied) {
        "installed"
    } else if delivery == Some(DeliveryStatus::Prepared)
        || delivery == Some(DeliveryStatus::Conflict)
    {
        "conflict"
    } else {
        match local {
            InstalledStatus::Matches => "installed",
            InstalledStatus::Absent | InstalledStatus::Unmanaged if source.installed.is_none() => {
                "registered"
            }
            InstalledStatus::Changed
            | InstalledStatus::MissingRecorded
            | InstalledStatus::PathMismatch => "conflict",
            InstalledStatus::Unmanaged | InstalledStatus::Absent => "conflict",
        }
    };
    Ok(Observation {
        state,
        installed_version,
        available_version: pending,
    })
}

/// Resolve the bookkeeping paths and reject every competing pending or system
/// tree. The exact computed user pending path is the sole allowed pending path.
fn trusted_layout(
    uuid: &ExtensionUuid,
) -> Result<gnome::InstallationLayout, Box<dyn std::error::Error>> {
    let paths = gnome::ExtensionPaths::resolve(uuid)?;
    let layout = paths.bookkeeping_layout(uuid)?;
    let own_pending = layout.pending_path(uuid)?;
    if !paths.pending.iter().any(|path| path == &own_pending) {
        return Err(
            format!("Could not identify user pending path for {uuid}; view is unsafe").into(),
        );
    }
    for path in &paths.pending {
        if path != &own_pending && gnome::presence(path)? != Presence::Missing {
            return Err(format!("Competing GNOME pending tree for {uuid}; view is unsafe").into());
        }
    }
    for path in &paths.system {
        if gnome::presence(path)? != Presence::Missing {
            return Err(format!("Competing GNOME tree for {uuid}; view is unsafe").into());
        }
    }
    Ok(layout)
}

fn budget(started: Instant) -> Result<(), Box<dyn std::error::Error>> {
    if started.elapsed() >= MAX_OBSERVATION_TIME {
        Err("Companion view observation budget exhausted; retry".into())
    } else {
        Ok(())
    }
}

fn emit(value: &impl Serialize) -> Result<(), Box<dyn std::error::Error>> {
    let bytes = encode(value)?;
    use std::io::Write;
    std::io::stdout().lock().write_all(&bytes)?;
    Ok(())
}

fn encode(value: &impl Serialize) -> Result<Vec<u8>, Box<dyn std::error::Error>> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    if bytes.len() > MAX_VIEW_BYTES {
        return Err("Companion view exceeds output limit".into());
    }
    Ok(bytes)
}

#[cfg(test)]
mod preview_tests {
    use super::{InstallPreview, InstallRequest, SourceActionRequest};

    #[test]
    fn source_action_request_is_strict_and_requires_typed_fields() {
        let preview = serde_json::json!({
            "format":"extstream-companion-source-action-preview", "version":1,
            "uuid":"sample@example.org", "action":"notify",
            "repository_url":"https://github.com/example/project", "repository_id":"41", "owner_id":"42",
            "release_tag":"opaque-tag", "release_id":"43", "asset_id":"44",
            "digest":format!("sha256:{}", "a".repeat(64)), "current_mode":"auto",
            "verified_baseline":false, "pending":false, "has_previous":false,
            "restrictions":[], "warning":"auto warning",
            "state_binding":format!("sha256:{}", "b".repeat(64))
        });
        let request: SourceActionRequest = serde_json::from_value(preview.clone()).unwrap();
        let checked = request.validate().unwrap();
        assert_eq!(checked.action, "notify");
        assert_eq!(checked.current_mode, "auto");
        for invalid in [
            serde_json::json!({"format":"extstream-companion-source-action-preview","version":2}),
            {
                let mut value = preview.clone();
                value["pending"] = serde_json::Value::Null;
                value
            },
            {
                let mut value = preview.clone();
                value.as_object_mut().unwrap().remove("has_previous");
                value
            },
            {
                let mut value = preview.clone();
                value["action"] = serde_json::json!("unknown");
                value
            },
            {
                let mut value = preview.clone();
                value["state_binding"] = serde_json::json!("sha256:zz");
                value
            },
            {
                let mut value = preview.clone();
                value["extra"] = serde_json::json!(true);
                value
            },
        ] {
            if let Ok(request) = serde_json::from_value::<SourceActionRequest>(invalid) {
                assert!(request.validate().is_err());
            }
        }
    }

    #[test]
    fn preview_serializes_ids_as_decimal_strings_and_modes_explicitly() {
        let url = "https://github.com/example/project".parse().unwrap();
        let uuid = "sample@example.org".parse().unwrap();
        let preview = InstallPreview {
            format: "extstream-companion-install-preview",
            version: 1,
            repository_url: url,
            repository_id: "18446744073709551614".to_owned(),
            owner_id: "42".to_owned(),
            uuid,
            display_name: "Sample extension".to_owned(),
            release_tag: "v1-beta".to_owned(),
            release_id: "71".to_owned(),
            asset_name: "extension.zip".to_owned(),
            asset_id: "72".to_owned(),
            digest: format!("sha256:{}", "a".repeat(64)),
            gnome_major: 51,
            registered_only: true,
            existing_mode: Some("notify".to_owned()),
            available_modes: ["notify".to_owned(), "auto".to_owned()],
        };
        let value = serde_json::to_value(preview).unwrap();
        assert_eq!(value["format"], "extstream-companion-install-preview");
        assert_eq!(value["repository_id"], "18446744073709551614");
        assert_eq!(value["release_id"], "71");
        assert_eq!(value["asset_id"], "72");
        assert_eq!(value["release_tag"], "v1-beta");
        assert_eq!(
            value["available_modes"],
            serde_json::json!(["notify", "auto"])
        );
        assert_eq!(value["existing_mode"], "notify");
    }

    #[test]
    fn apply_request_is_typed_strict_and_round_trips_the_reviewed_preview() {
        let preview = InstallPreview {
            format: "extstream-companion-install-preview",
            version: 1,
            repository_url: "https://github.com/example/project".parse().unwrap(),
            repository_id: "41".into(),
            owner_id: "42".into(),
            uuid: "sample@example.org".parse().unwrap(),
            display_name: "Sample extension".into(),
            release_tag: "release-one".into(),
            release_id: "43".into(),
            asset_name: "sample.zip".into(),
            asset_id: "44".into(),
            digest: format!("sha256:{}", "a".repeat(64)),
            gnome_major: 51,
            registered_only: false,
            existing_mode: None,
            available_modes: ["notify".into(), "auto".into()],
        };
        let bytes = serde_json::to_vec(&preview).unwrap();
        let request = serde_json::from_slice::<InstallRequest>(&bytes)
            .unwrap()
            .preview()
            .unwrap();
        assert_eq!(request, preview);

        for invalid in [
            String::from_utf8(bytes.clone())
                .unwrap()
                .replace("\"version\":1", "\"version\":2"),
            String::from_utf8(bytes.clone())
                .unwrap()
                .replace("\"owner_id\":\"42\"", "\"owner_id\":\"0\""),
            String::from_utf8(bytes.clone())
                .unwrap()
                .replace("\"auto\"]", "\"yes\"]"),
            format!(
                "{},{}",
                String::from_utf8(bytes.clone())
                    .unwrap()
                    .trim_end_matches('}'),
                "\"extra\":true}"
            ),
            String::from_utf8(bytes.clone()).unwrap().replacen(
                "\"version\":1",
                "\"version\":1,\"version\":1",
                1,
            ),
            format!("{} trailing", String::from_utf8(bytes.clone()).unwrap()),
            String::from_utf8(bytes.clone())
                .unwrap()
                .replace(",\"existing_mode\":null", ""),
        ] {
            assert!(
                serde_json::from_slice::<InstallRequest>(invalid.as_bytes())
                    .ok()
                    .and_then(|request| request.preview().ok())
                    .is_none(),
                "unexpectedly accepted invalid request: {invalid}"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::encode;
    use serde::Serialize;

    #[derive(Serialize)]
    struct LargeView {
        value: String,
    }

    #[test]
    fn output_budget_rejects_oversized_document_before_emission() {
        let view = LargeView {
            value: "x".repeat(256 * 1024),
        };
        assert!(
            encode(&view)
                .unwrap_err()
                .to_string()
                .contains("output limit")
        );
    }
}
