//! Read-only, versioned views consumed by the optional GNOME companion.
use std::time::{Duration, Instant};

use serde::Serialize;

use extstream::delivery::{self, DeliveryStatus};
use extstream::gnome::{self, InstalledStatus, Presence};
use extstream::source::ExtensionUuid;
use extstream::state::{Registry, RegistrySnapshot, Source};

const MAX_VIEW_BYTES: usize = 256 * 1024;
const MAX_OBSERVATION_TIME: Duration = Duration::from_secs(30);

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
    if current.sources() != snapshot.sources()
        || current.deliveries() != snapshot.deliveries()
        || registry.pending_intent()?.is_some()
    {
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
        let observation = observe(&snapshot, source)?;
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
    if current.sources() != snapshot.sources()
        || current.deliveries() != snapshot.deliveries()
        || registry.pending_intent()?.is_some()
    {
        return Err("Registry changed while reading companion view; retry".into());
    }
    emit(&PendingEnvelope {
        format: "extstream-companion-pending",
        version: 1,
        pending: rows,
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
    let paths = gnome::ExtensionPaths::resolve(&source.uuid)?;
    let layout = paths.bookkeeping_layout(&source.uuid)?;
    // A system extension or system pending update makes ownership ambiguous.
    for path in paths.system.iter().chain(paths.pending.iter().skip(1)) {
        if gnome::presence(path)? != Presence::Missing {
            return Err(format!("Competing GNOME tree for {}; view is unsafe", source.uuid).into());
        }
    }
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

fn budget(started: Instant) -> Result<(), Box<dyn std::error::Error>> {
    if started.elapsed() >= MAX_OBSERVATION_TIME {
        Err("Companion view observation budget exhausted; retry".into())
    } else {
        Ok(())
    }
}

fn emit(value: &impl Serialize) -> Result<(), Box<dyn std::error::Error>> {
    let mut bytes = serde_json::to_vec(value)?;
    bytes.push(b'\n');
    if bytes.len() > MAX_VIEW_BYTES {
        return Err("Companion view exceeds output limit".into());
    }
    use std::io::Write;
    std::io::stdout().lock().write_all(&bytes)?;
    Ok(())
}
