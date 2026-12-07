//! Manual native delivery, shared with future periodic updates.
use std::ffi::OsStr;

use extstream::delivery::{self, DeliveryStatus};
use extstream::source::{ExtensionUuid, Sha256Digest};
use extstream::state::{PendingDelivery, Registry, Source};
use extstream::{github, gnome, prepare};

use super::{parse, prompt};

fn authorize(
    source: &Source,
    layout: &gnome::InstallationLayout,
    major: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    if gnome::graphical_major()? != major || major != 51 {
        return Err("Native delivery currently requires GNOME 51 Wayland".into());
    }
    gnome::native_update_policy()?;
    let paths = gnome::ExtensionPaths::resolve(&source.uuid)?;
    if paths.installation_layout(&source.uuid)? != *layout {
        return Err("Installation layout changed".into());
    }
    layout.check_workspace(&source.uuid)?;
    gnome::check_ownership(
        &paths,
        gnome::catalog_status(&source.uuid),
        gnome::running_extension(&source.uuid),
        false,
    )?;
    if gnome::installed_status(&layout.destination, &source.uuid, source.installed.as_ref())?
        != gnome::InstalledStatus::Matches
    {
        return Err("Installed files changed; inspect doctor".into());
    }
    Ok(())
}

fn report_pending(
    registry: &Registry,
    record: &PendingDelivery,
    dry_run: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let uuid = &record.before.uuid;
    let paths = gnome::ExtensionPaths::resolve(uuid)?;
    let layout = paths.bookkeeping_layout(uuid)?;
    layout.check_workspace(uuid)?;
    let observed = if dry_run {
        delivery::status(&layout, record)?
    } else {
        let guard = registry.transaction()?;
        delivery::reconcile(&guard, &layout, record)?
    };
    match observed {
        DeliveryStatus::Pending => println!(
            "{uuid}: {:?} delivered; GNOME update pending.",
            record.target.release_tag
        ),
        DeliveryStatus::Applied => {
            println!("{uuid}: {:?} observed on disk.", record.target.release_tag)
        }
        DeliveryStatus::Prepared => return Err(
            "Delivery interrupted before publication; prepared files preserved. Inspect doctor."
                .into(),
        ),
        DeliveryStatus::Conflict => {
            return Err("Native delivery conflict; preserve all files and inspect doctor.".into());
        }
    }
    Ok(())
}

fn update_one(
    registry: &Registry,
    source: &Source,
    major: u32,
    dry_run: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(record) = registry.pending_delivery(&source.uuid)? {
        return report_pending(registry, &record, dry_run);
    }
    if source.installed.is_none() {
        println!("{}: no recorded installation; skipped.", source.uuid);
        return Ok(());
    }
    let paths = gnome::ExtensionPaths::resolve(&source.uuid)?;
    let layout = paths.installation_layout(&source.uuid)?;
    authorize(source, &layout, major)?;
    let (repository, release) = github::discover(&source.repository.url)?;
    if github::classify_check(source, &repository, &release) == github::CheckStatus::Unchanged
        && source
            .installed
            .as_ref()
            .is_some_and(|i| i.asset == Some(source.accepted_asset))
    {
        println!("{}: up to date.", source.uuid);
        return Ok(());
    }
    github::recheck_registered_identity(source)?;
    let target = github::update_target(source, &repository, &release)?;
    let (verified, bytes) = github::download_registered(&target, major)?;
    println!(
        "{}: {:?} -> {:?}, SHA-256 {}",
        source.uuid, source.release_tag, target.release_tag, target.accepted_asset.digest
    );
    if dry_run {
        println!("Dry run; no files or tracking state changed.");
        return Ok(());
    }
    println!(
        "GNOME applies delivered files; native ingestion is not transactional and creates no new rollback backup."
    );
    if !prompt("Deliver this verified update? [y/N] ")?.eq_ignore_ascii_case("y") {
        println!("Cancelled; no files or tracking state changed.");
        return Ok(());
    }
    let guard = registry.transaction()?;
    guard.check_layout(&layout)?;
    if guard.pending()?.is_some()
        || registry.pending_delivery(&source.uuid)?.is_some()
        || !registry.list()?.iter().any(|current| current == source)
    {
        return Err("Tracking or pending state changed; review again".into());
    }
    github::recheck_registered_identity(source)?;
    github::recheck_registered(&target, verified.notes.as_deref())?;
    authorize(source, &layout, major)?;
    layout.allocate(&source.uuid)?;
    let pending = layout.allocate_pending(&source.uuid)?;
    let prepared = prepare::prepare(
        &bytes,
        target.accepted_asset.digest,
        &source.uuid,
        major,
        &layout.staging(&source.uuid),
        pending.parent().ok_or("Missing pending parent")?,
    )?;
    let record = PendingDelivery {
        before: source.clone(),
        target,
        candidate: Sha256Digest::from_bytes(prepared.fingerprint),
        delivered: Sha256Digest::from_bytes(prepare::fingerprint_delivery(&prepared.candidate)?),
    };
    authorize(source, &layout, major)?;
    delivery::publish(&guard, &layout, &record)?;
    println!(
        "{}: {:?} delivered; GNOME will apply the pending update when supported.",
        source.uuid, record.target.release_tag
    );
    Ok(())
}

pub(super) fn update_sources(
    uuid: Option<&OsStr>,
    dry_run: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let major = gnome::graphical_major()?;
    let registry = if dry_run {
        Registry::open_default()?
    } else {
        Registry::open_default_write()?
    };
    let mut sources = registry.list()?;
    if let Some(uuid) = uuid {
        let uuid: ExtensionUuid = parse(uuid).ok_or("Invalid extension UUID")?;
        sources.retain(|source| source.uuid == uuid);
        if sources.is_empty() {
            return Err("UUID is not registered".into());
        }
    }
    if sources.is_empty() {
        println!("No registered sources.");
        return Ok(());
    }
    sources.sort_unstable_by(|a, b| a.uuid.as_str().cmp(b.uuid.as_str()));
    let mut failed = 0;
    for source in &sources {
        if let Err(error) = update_one(&registry, source, major, dry_run) {
            eprintln!("{}: {error}", source.uuid);
            failed += 1;
            if error
                .downcast_ref::<github::DiscoveryError>()
                .is_some_and(github::DiscoveryError::stops_batch)
            {
                return Err("Update stopped due to GitHub or network error; retry later".into());
            }
        }
    }
    if failed != 0 {
        return Err("Some updates could not be delivered; inspect the reported errors".into());
    }
    Ok(())
}
