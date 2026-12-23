//! Read-only, versioned views consumed by the optional GNOME companion.
use std::time::{Duration, Instant};

use serde::Serialize;
use std::ffi::OsStr;

use extstream::delivery::{self, DeliveryStatus};
use extstream::gnome::{self, InstalledStatus, Presence};
use extstream::source::ExtensionUuid;
use extstream::state::{Registry, RegistrySnapshot, Source};

use super::{mutation, tracking};

const MAX_VIEW_BYTES: usize = 256 * 1024;
const MAX_OBSERVATION_TIME: Duration = Duration::from_secs(30);

#[derive(Serialize)]
struct InstallPreview<'a> {
    format: &'static str,
    version: u32,
    repository_url: &'a extstream::source::RepositoryUrl,
    repository_id: String,
    owner_id: String,
    uuid: &'a ExtensionUuid,
    display_name: &'a str,
    release_tag: &'a str,
    release_id: String,
    asset_name: &'a str,
    asset_id: String,
    digest: String,
    gnome_major: u32,
    registered_only: bool,
    existing_mode: Option<&'static str>,
    available_modes: [&'static str; 2],
}

/// Verify and describe the exact candidate for a future companion install.
/// This path intentionally does not acquire a mutation lock or allocate paths.
pub(super) fn install_preview(url: &OsStr) -> Result<(), Box<dyn std::error::Error>> {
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
    let registered = matching.first().copied();
    if registered.is_some_and(|source| source.installed.is_some()) {
        return Err("Repository already has a managed installation; preview does not update managed sources".into());
    }
    let major = gnome::graphical_major()?;
    let mut checker = extstream::github::Checker::new();
    let (source, verified, _bytes) = if let Some(pin) = registered {
        checker.require_requests(5)?;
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
        let (source, verified, bytes) =
            tracking::discover_selected_source(&repository, asset, major, &mut checker, true)?;
        (source, verified, bytes)
    };
    if snapshot
        .sources()
        .iter()
        .any(|current| current.uuid == source.uuid && registered != Some(current))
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
    let mode = registered.map(|source| {
        if snapshot.automatic_updates(&source.uuid) {
            "auto"
        } else {
            "notify"
        }
    });
    let output = InstallPreview {
        format: "extstream-companion-install-preview",
        version: 1,
        repository_url: &source.repository.url,
        repository_id: source.repository.repository_id.to_string(),
        owner_id: source.repository.owner_id.to_string(),
        uuid: &source.uuid,
        display_name: &verified.package.name,
        release_tag: &verified.release_tag,
        release_id: source.accepted_asset.release_id.to_string(),
        asset_name: &verified.asset_name,
        asset_id: source.accepted_asset.asset_id.to_string(),
        digest: source.accepted_asset.digest.to_string(),
        gnome_major: major,
        registered_only: registered.is_some(),
        existing_mode: mode,
        available_modes: ["notify", "auto"],
    };
    emit(&output)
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
    use super::InstallPreview;

    #[test]
    fn preview_serializes_ids_as_decimal_strings_and_modes_explicitly() {
        let url = "https://github.com/example/project".parse().unwrap();
        let uuid = "sample@example.org".parse().unwrap();
        let preview = InstallPreview {
            format: "extstream-companion-install-preview",
            version: 1,
            repository_url: &url,
            repository_id: "18446744073709551614".to_owned(),
            owner_id: "42".to_owned(),
            uuid: &uuid,
            display_name: "Sample extension",
            release_tag: "v1-beta",
            release_id: "71".to_owned(),
            asset_name: "extension.zip",
            asset_id: "72".to_owned(),
            digest: format!("sha256:{}", "a".repeat(64)),
            gnome_major: 51,
            registered_only: true,
            existing_mode: Some("notify"),
            available_modes: ["notify", "auto"],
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
