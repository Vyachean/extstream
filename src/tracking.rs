//! Source registration, portable configuration and tracking commands.

use std::ffi::OsStr;
use std::io::{self, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use extstream::source::{AssetIdentity, ExtensionUuid, RepositoryIdentity, RepositoryUrl};
use extstream::state::{MAX_PORTABLE_BYTES, PortableConfig, Registry, Source};
use extstream::{github, gnome};

use super::{format_installed_identity, parse, prompt, read_bounded_file};

pub(super) fn registration_major(major: Option<&OsStr>) -> Result<u32, Box<dyn std::error::Error>> {
    let major: u32 = match major {
        Some(value) => parse(value).ok_or("Invalid GNOME major")?,
        None => match gnome::shell_version()
            .ok()
            .and_then(|version| gnome::stable_major(&version))
        {
            Some(major) => {
                println!("Detected GNOME major: {major}");
                major
            }
            None => prompt("GNOME major version (e.g. 51): ")?.parse()?,
        },
    };
    if major < 45 {
        return Err("Unsupported GNOME major".into());
    }
    Ok(major)
}

pub(super) fn export_sources() -> Result<(), Box<dyn std::error::Error>> {
    let registry = Registry::open_default()?;
    let bytes = PortableConfig::from_sources(&registry.list()?).encode()?;
    io::stdout().lock().write_all(&bytes)?;
    Ok(())
}

// Bound a single atomic import independently of the portable registry size.
const MAX_IMPORT_ADDITIONS: usize = 16;
const IMPORT_PHASE_LIMIT: Duration = Duration::from_secs(300);

fn check_import_budget(count: usize, elapsed: Duration) -> Result<(), &'static str> {
    if count > MAX_IMPORT_ADDITIONS {
        return Err(
            "Too many new sources for one import (maximum 16); use --uuid to import individually",
        );
    }
    if elapsed >= IMPORT_PHASE_LIMIT {
        return Err("Import verification time budget exhausted; retry with --uuid");
    }
    Ok(())
}

pub(super) fn import_sources(
    path: &Path,
    major: Option<&OsStr>,
    uuid: Option<&OsStr>,
) -> Result<(), Box<dyn std::error::Error>> {
    let mut config = PortableConfig::decode(&read_bounded_file(path, MAX_PORTABLE_BYTES)?)?;
    if let Some(uuid) = uuid {
        config.select(&parse(uuid).ok_or("Invalid extension UUID")?)?;
    }
    let registry = Registry::open_default_write()?;
    let current = registry.list()?;
    let additions = config.new_sources(&current)?;
    if additions.is_empty() {
        println!("No new sources; registry unchanged.");
        return Ok(());
    }
    check_import_budget(additions.len(), Duration::ZERO)?;
    let major = registration_major(major)?;
    println!(
        "Verifying {} new source(s). No extensions will be installed.",
        additions.len()
    );
    let started = Instant::now();
    for source in &additions {
        check_import_budget(additions.len(), started.elapsed())?;
        println!(
            "Source: {} ({}, repository {}, owner {})",
            source.uuid,
            source.repository.url,
            source.repository.repository_id,
            source.repository.owner_id
        );
        // Validate the exact historical pin, not whatever is latest today.
        let (verified, _) = github::download_registered(source, major)?;
        require_catalog_absence(&source.uuid)?;
        check_import_budget(additions.len(), started.elapsed())?;
        println!(
            "Verified: {:?}, asset {:?} (release {}, asset {}, SHA-256 {})",
            verified.release_tag,
            verified.asset_name,
            source.accepted_asset.release_id,
            source.accepted_asset.asset_id,
            source.accepted_asset.digest
        );
    }
    println!(
        "Integrity checked; publisher authenticity and extension code safety are not established."
    );
    if !prompt("Trust and register all verified new sources for tracking? [y/N] ")?
        .eq_ignore_ascii_case("y")
    {
        println!("Cancelled; no sources registered.");
        return Ok(());
    }
    // The confirmation wait is unbounded. Recheck exact identity and
    // catalog absence before the single registry commit, without retaining
    // or downloading every archive again.
    let started = Instant::now();
    for source in &additions {
        check_import_budget(additions.len(), started.elapsed())?;
        github::recheck_registered_identity(source)?;
        require_catalog_absence(&source.uuid)?;
        check_import_budget(additions.len(), started.elapsed())?;
    }
    // Use the same canonical registry path as the reviewed snapshot. Recheck
    // the configured path before committing; a changed alias must not redirect
    // the approved import to a different registry, even if both are empty.
    registry.recheck_tracking_directory()?;
    registry.import_verified(&current, &additions)?;
    println!(
        "Registered {} source(s). No extensions were installed.",
        additions.len()
    );
    Ok(())
}

pub(super) fn require_catalog_absence(
    uuid: &ExtensionUuid,
) -> Result<(), Box<dyn std::error::Error>> {
    if gnome::catalog_status(uuid)? == gnome::CatalogStatus::Listed {
        return Err(
            "UUID is listed in the official GNOME catalog; use the official update mechanism"
                .into(),
        );
    }
    Ok(())
}

/// Recheck the same remote pin, catalog and installed identity used when the
/// existing mode command grants automatic updates.
pub(super) fn verify_automatic_baseline(source: &Source) -> Result<(), Box<dyn std::error::Error>> {
    github::recheck_registered_identity(source)?;
    require_catalog_absence(&source.uuid)?;
    let paths = gnome::ExtensionPaths::resolve(&source.uuid)?;
    let layout = paths.bookkeeping_layout(&source.uuid)?;
    if gnome::installed_status(&layout.destination, &source.uuid, source.installed.as_ref())?
        != gnome::InstalledStatus::Matches
    {
        return Err("Installed files do not match the recorded source; inspect doctor".into());
    }
    Ok(())
}

fn parse_zip_selection(answer: &str) -> Result<Option<usize>, std::num::ParseIntError> {
    if answer.is_empty() {
        Ok(None)
    } else {
        answer.parse().map(Some)
    }
}

type DiscoveredSource = (Source, github::VerifiedRelease, Vec<u8>);

/// Select and verify a candidate once; neither register nor install it.
pub(super) fn discover_source(
    url: &OsStr,
    major: u32,
    checker: &mut github::Checker,
    details: bool,
) -> Result<Option<DiscoveredSource>, Box<dyn std::error::Error>> {
    let url: RepositoryUrl = parse(url).ok_or("Invalid GitHub repository URL")?;
    println!("Finding a stable release at {url}...");
    let (repository, release) = checker.discover(&url)?;
    if release.assets.is_empty() {
        return Err(format!(
            "Release {:?} has no supported extension ZIP. The publisher must provide one at {}/releases.",
            release.tag, repository.url
        )
        .into());
    }
    let selected = if release.assets.len() == 1 {
        &release.assets[0]
    } else {
        for (index, asset) in release.assets.iter().enumerate() {
            println!(
                "{}. {:?} ({} bytes, {})",
                index + 1,
                asset.name,
                asset.size,
                if asset.digest.is_some() {
                    "digest available"
                } else {
                    "no digest"
                }
            );
        }
        let Some(index) = parse_zip_selection(&prompt("Select ZIP number (empty cancels): ")?)?
        else {
            println!("Cancelled; no source registered.");
            return Ok(None);
        };
        release
            .assets
            .get(index.checked_sub(1).ok_or("Invalid selection")?)
            .ok_or("Invalid selection")?
    };
    let asset = selected
        .identity(release.id)
        .ok_or(
            "GitHub release asset metadata lacks a SHA-256 for this ZIP; choose an asset with a GitHub-reported digest",
        )?;
    println!("Downloading and verifying the package...");
    let (source, verified, bytes) =
        discover_selected_source(&repository, asset, major, checker, details)?;
    report_candidate(&repository, &verified, &asset, details);
    Ok(Some((source, verified, bytes)))
}

/// Verify an already selected release asset and build its source registration.
/// This boundary is silent so callers can preserve their own interaction order.
pub(super) fn discover_selected_source(
    repository: &RepositoryIdentity,
    asset: AssetIdentity,
    major: u32,
    checker: &mut github::Checker,
    details: bool,
) -> Result<DiscoveredSource, Box<dyn std::error::Error>> {
    // Non-preview registration/installation will need a final pin check.
    // Do not download when the known quota cannot cover that minimum.
    checker.require_requests(if details { 5 } else { 8 })?;
    let (verified, bytes) = checker.download_release(repository, asset, major)?;
    let info = &verified.package;
    require_catalog_absence(&info.uuid)?;
    let source = Source {
        uuid: info.uuid.clone(),
        repository: repository.clone(),
        asset_name: verified.asset_name.clone(),
        release_tag: verified.release_tag.clone(),
        accepted_asset: asset,
        installed: None,
        previous: None,
    };
    Ok((source, verified, bytes))
}

// Rust's string Debug escapes terminal controls and Unicode format characters.
// Drop only its surrounding quotes; do not render upstream text as markup.
pub(super) fn terminal_text(value: &str) -> String {
    let escaped = format!("{value:?}");
    escaped[1..escaped.len() - 1].to_owned()
}

/// Show exact identifiers and digest in a preview, not routine consent output.
pub(super) fn report_candidate(
    repository: &RepositoryIdentity,
    verified: &github::VerifiedRelease,
    asset: &AssetIdentity,
    details: bool,
) {
    println!("Extension: {}", terminal_text(&verified.package.name));
    println!("Release: {}", terminal_text(&verified.release_tag));
    println!("Source: {}", repository.url);
    if details {
        println!("UUID: {}", verified.package.uuid);
        println!("Package: {:?}", verified.asset_name);
        println!(
            "Repository ID: {}; owner ID: {}",
            repository.repository_id, repository.owner_id
        );
        println!(
            "Release ID: {}; asset ID: {}",
            asset.release_id, asset.asset_id
        );
        println!("SHA-256: {}", asset.digest);
    }
    println!(
        "Checksum and GNOME compatibility checked. This does not prove the publisher's identity or code safety."
    );
}

pub(super) fn add_source(
    url: &OsStr,
    major: Option<&OsStr>,
) -> Result<(), Box<dyn std::error::Error>> {
    let requested: RepositoryUrl = parse(url).ok_or("Invalid GitHub repository URL")?;
    println!("Register source: {requested}");
    let result = register_source(url, major);
    if let Err(error) = &result {
        eprintln!("Registration from {requested} did not complete.");
        eprintln!("This command does not install or replace extension files.");
        match Registry::open_default().and_then(|registry| registry.list()) {
            Ok(sources) => {
                let mut matching = sources
                    .iter()
                    .filter(|source| source.repository.url == requested)
                    .peekable();
                if matching.peek().is_none() {
                    eprintln!("No matching source is recorded.");
                }
                for source in matching {
                    eprintln!(
                        "Recorded source: {} at {:?}.",
                        source.uuid, source.release_tag
                    );
                }
                if error
                    .downcast_ref::<github::DiscoveryError>()
                    .is_some_and(github::DiscoveryError::retryable)
                {
                    eprintln!(
                        "After the reported problem clears, inspect the recorded sources with extstream list before retrying registration."
                    );
                } else {
                    eprintln!("Review the reported problem and extstream list before retrying.");
                }
            }
            Err(_) => eprintln!("Local registration state unknown; inspect extstream doctor."),
        }
    }
    result
}

fn register_source(url: &OsStr, major: Option<&OsStr>) -> Result<(), Box<dyn std::error::Error>> {
    let writer = Registry::open_default_write()?;
    let major = registration_major(major)?;
    let mut checker = github::Checker::new();
    let Some((source, _, _)) = discover_source(url, major, &mut checker, false)? else {
        return Ok(());
    };
    if !prompt("Trust this source and register it for tracking? [y/N] ")?.eq_ignore_ascii_case("y")
    {
        println!("Cancelled; no source registered.");
        return Ok(());
    }
    checker.require_requests(3)?;
    checker.recheck_pin(&source)?;
    require_catalog_absence(&source.uuid)?;
    writer.recheck_tracking_directory()?;
    writer.add(source)?;
    println!("Source registered. No extension was installed.");
    Ok(())
}

pub(super) fn adopt_source(uuid: &OsStr) -> Result<(), Box<dyn std::error::Error>> {
    let uuid: ExtensionUuid = parse(uuid).ok_or("Invalid extension UUID")?;
    let registry = Registry::open_default_write()?;
    let source = registry
        .list()?
        .into_iter()
        .find(|source| source.uuid == uuid)
        .ok_or("UUID is not registered; add its upstream source first")?;
    if source.installed.is_some() {
        return Err("Installed identity already recorded; refusing to replace it".into());
    }
    let identity = gnome::adoption_snapshot(&uuid)?;
    println!("Registered upstream: {}", source.repository.url);
    println!("Accepted release baseline: {:?}", source.release_tag);
    println!("Installed path: {:?}", identity.path);
    println!("Local fingerprint: {}", identity.fingerprint);
    println!("Local files are NOT verified to originate from the accepted release.");
    if !prompt("Adopt this local snapshot for tracking? [y/N] ")?.eq_ignore_ascii_case("y") {
        println!("Cancelled; no installed identity recorded.");
        return Ok(());
    }
    // Adoption records only the explicitly approved local snapshot. It does
    // not install code, validate its provenance, or authorize delivery, so a
    // GitHub release request here adds quota cost without strengthening the
    // local identity being recorded. Actual delivery still verifies the pin.
    if gnome::adoption_snapshot(&uuid)? != identity {
        return Err("Installed files changed; review adoption again".into());
    }
    registry.recheck_tracking_directory()?;
    registry.adopt(&source, identity)?;
    println!(
        "Local snapshot adopted for tracking; its release provenance remains unverified. No extension files or settings changed."
    );
    println!(
        "Next: extstream update {uuid} --dry-run, then extstream update {uuid} to approve a verified release."
    );
    println!("Scheduling unchanged; no timer was enabled.");
    println!("To enable periodic checks and notifications later, run extstream setup.");
    Ok(())
}

pub(super) fn list_sources(details: bool) -> Result<(), Box<dyn std::error::Error>> {
    if !details {
        return list_compact();
    }
    list_details()
}

fn list_compact() -> Result<(), Box<dyn std::error::Error>> {
    let registry = Registry::open_default()?;
    let snapshot = registry.snapshot()?;
    if registry.pending_intent()?.is_some() {
        println!("Pending transaction; inspect recover --dry-run.");
    }
    if snapshot.sources().is_empty() {
        println!("No registered sources.");
        return Ok(());
    }
    for source in snapshot.sources() {
        let uuid = &source.uuid;
        let label = gnome::extension_name(source)
            .map_or_else(|| uuid.to_string(), |name| format!("{name} ({uuid})"));
        println!("{label}");
        println!("  Source: {}", source.repository.url);
        println!("  Accepted release: {:?}", source.release_tag);
        let observed = gnome::ExtensionPaths::resolve(uuid)
            .and_then(|paths| paths.installation_layout(uuid))
            .and_then(|layout| {
                gnome::installed_status(&layout.destination, uuid, source.installed.as_ref())
            });
        match &observed {
            Ok(status) => println!("  Observed local files: {status}."),
            Err(_) => println!("  Observed local files: unknown; inspect extstream doctor {uuid}."),
        }
        match &source.installed {
            None => {
                println!(
                    "  Recorded installation: none; source pin and provenance remain registered only."
                );
                if registry.pending_intent()?.is_none() && snapshot.pending_delivery(uuid).is_none()
                {
                    match &observed {
                        Ok(gnome::InstalledStatus::Unmanaged) => println!(
                            "  Local files are unmanaged; review with: extstream install {uuid}"
                        ),
                        Ok(gnome::InstalledStatus::Absent) => println!(
                            "  No local files observed; install with: extstream install {uuid}"
                        ),
                        _ => println!(
                            "  No install action suggested while local ownership is unresolved; inspect extstream doctor {uuid}."
                        ),
                    }
                } else {
                    println!(
                        "  Pending state exists; inspect extstream doctor {uuid} before any mutation."
                    );
                }
            }
            Some(_) if source.has_verified_baseline() => {
                println!(
                    "  Recorded installation: verified release identity at accepted pin; local provenance is recorded, subject to observed status above."
                );
            }
            Some(installed) if installed.asset.is_none() => {
                println!(
                    "  Recorded installation: adopted fingerprint {}; release provenance unverified.",
                    installed.fingerprint
                );
            }
            Some(_) => {
                println!(
                    "  Recorded installation: verified identity differs from accepted release; inspect doctor."
                );
            }
        }
        println!(
            "  Update mode: {}",
            match (
                snapshot.automatic_updates(uuid),
                source.has_verified_baseline()
            ) {
                (true, true) => "auto",
                (true, false) => "auto (blocked: installed baseline is unverified)",
                (false, _) => "notify",
            }
        );
        if let Some(delivery) = snapshot.pending_delivery(uuid) {
            println!(
                "  Recorded delivery: {:?}; may be queued or already applied, not confirmed installed.",
                delivery.target.release_tag
            );
        }
    }
    println!("Recorded state only; no live activation or remote freshness check.");
    match super::setup::scheduling() {
        Ok(status) => println!("Scheduled updates: {status}."),
        Err(_) => println!("Scheduled updates: unknown; inspect extstream status."),
    }
    println!("For technical details: extstream list --details.");
    Ok(())
}

fn list_details() -> Result<(), Box<dyn std::error::Error>> {
    let registry = Registry::open_default()?;
    let snapshot = registry.snapshot()?;
    let sources = snapshot.sources();
    if registry.pending_intent()?.is_some() {
        println!("Pending transaction; inspect recover --dry-run.");
    }
    if sources.is_empty() {
        println!("No registered sources.");
    }
    for source in sources {
        println!(
            "{} — {} — {:?} / {:?}",
            source.uuid, source.repository.url, source.release_tag, source.asset_name
        );
        if let Some(installed) = &source.installed {
            println!(
                "  Recorded installation: {} (not a live activation check)",
                if source.has_verified_baseline() {
                    "verified release"
                } else {
                    "local files; accepted release not verified as installed"
                }
            );
            println!("  Recorded installed path: {:?}", installed.path);
            println!(
                "  Installed: {}",
                format_installed_identity(Some(installed))
            );
        }
        if source.installed.is_none() {
            println!("  Registered only; no recorded installation.");
        }
        println!(
            "  Update mode: {}",
            match (
                snapshot.automatic_updates(&source.uuid),
                source.has_verified_baseline(),
            ) {
                (true, true) => "auto",
                (true, false) => "auto (blocked: installed baseline is unverified)",
                (false, _) => "notify",
            }
        );
        if let Some(delivery) = snapshot.pending_delivery(&source.uuid) {
            println!(
                "  Recorded native delivery: {:?}; may be queued or already applied. Inspect extstream doctor {}.",
                delivery.target.release_tag, source.uuid
            );
        }
        if let Some(previous) = &source.previous {
            println!("  Previous: {}", format_installed_identity(Some(previous)));
        }
    }
    Ok(())
}

fn retrust_target(
    checker: &mut github::Checker,
    source: &Source,
) -> Result<Source, Box<dyn std::error::Error>> {
    let result = checker.check(source)?;
    if result.status != github::CheckStatus::NewerTag {
        return Err(
            "Re-trust requires an unambiguous newer stable release from the unchanged source"
                .into(),
        );
    }
    let mut target = source.clone();
    target.release_tag = result.latest_tag.ok_or("Missing candidate tag")?;
    target.accepted_asset = result.candidate_asset.ok_or("Missing candidate identity")?;
    Ok(target)
}

fn verify_retrust_installation(source: &Source) -> Result<(), Box<dyn std::error::Error>> {
    let paths = gnome::ExtensionPaths::resolve(&source.uuid)?;
    gnome::check_ownership(
        &paths,
        gnome::catalog_status(&source.uuid),
        gnome::running_extension(&source.uuid),
        false,
    )?;
    let layout = paths.installation_layout(&source.uuid)?;
    layout.check_workspace(&source.uuid)?;
    if gnome::installed_status(&layout.destination, &source.uuid, source.installed.as_ref())?
        != gnome::InstalledStatus::Matches
    {
        return Err("Recorded installation differs; inspect doctor before re-trust".into());
    }
    Ok(())
}

/// Exceptional pin-only reauthorization. Never infer provenance of existing
/// installed files from a newly approved release, and never grant auto mode.
pub(super) fn retrust_source(
    uuid: &OsStr,
    dry_run: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let uuid: ExtensionUuid = parse(uuid).ok_or("Invalid extension UUID")?;
    let major = gnome::graphical_major()?;
    if major != 51 {
        return Err("Re-trust currently requires GNOME 51 Wayland".into());
    }
    let registry = Registry::open_default()?;
    let source = registry
        .list()?
        .into_iter()
        .find(|source| source.uuid == uuid)
        .ok_or("UUID is not registered")?;
    if source.installed.is_none()
        || registry.pending_intent()?.is_some()
        || registry.pending_delivery(&uuid)?.is_some()
    {
        return Err(
            "Re-trust requires a recorded installation with no pending transaction or delivery"
                .into(),
        );
    }
    verify_retrust_installation(&source)?;
    let mut checker = github::Checker::new();
    let evidence = checker.missing_pin(&source)?;
    let target = retrust_target(&mut checker, &source)?;
    let (verified, _) = checker.download_pin(&target, major)?;
    println!(
        "Source: {} (repository {}, owner {})",
        source.repository.url, source.repository.repository_id, source.repository.owner_id
    );
    println!("Historical pin unavailable: {evidence:?}");
    println!(
        "Old: {:?}, SHA-256 {}",
        source.release_tag, source.accepted_asset.digest
    );
    println!(
        "New: {:?}, SHA-256 {}",
        target.release_tag, target.accepted_asset.digest
    );
    super::mutation::print_release_notes(verified.notes.as_deref(), &source.repository.url);
    println!(
        "Only the source pin changes. Existing installed and backup identities are preserved; automatic updates and old notification actions will be revoked."
    );
    println!(
        "A subsequent manual update requires confirmation; no extension is installed by re-trust."
    );
    if dry_run {
        println!("Dry run; source unchanged.");
        return Ok(());
    }
    if !prompt("Approve the new source pin? [y/N] ")?.eq_ignore_ascii_case("y") {
        println!("Cancelled; source unchanged.");
        return Ok(());
    }
    let registry = Registry::open_default_write()?;
    let session = registry.background()?;
    if gnome::graphical_major()? != major
        || registry.pending_intent()?.is_some()
        || registry.pending_delivery(&uuid)?.is_some()
        || !registry.list()?.contains(&source)
        || checker.missing_pin(&source)? != evidence
        || retrust_target(&mut checker, &source)? != target
        || checker.recheck_pin(&target)?.as_deref() != verified.notes.as_deref()
    {
        return Err("Re-trust evidence changed; review again".into());
    }
    verify_retrust_installation(&source)?;
    registry.recheck_tracking_directory()?;
    session.retrust(&source, &target)?;
    println!("Source pin updated; extension files and backup unchanged. Update mode: notify.");
    Ok(())
}

pub(super) fn automatic_updates(
    uuid: &OsStr,
    enabled: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let uuid: ExtensionUuid = parse(uuid).ok_or("Invalid extension UUID")?;
    let registry = Registry::open_default_write()?;
    let source = registry
        .list()?
        .into_iter()
        .find(|source| source.uuid == uuid)
        .ok_or("UUID is not registered")?;
    if enabled {
        if !source.has_verified_baseline() {
            return Err(
                "Automatic updates require a verified installed baseline; run update first".into(),
            );
        }
        println!("{}: {}", source.uuid, source.repository.url);
        println!(
            "Authorize future verified compatible stable updates from this repository without further prompts."
        );
        println!(
            "Extensions run user code. Native GNOME ingestion is not transactional; no new rollback backup is created."
        );
        if !prompt("Allow automatic update delivery? [y/N] ")?.eq_ignore_ascii_case("y") {
            println!("Cancelled; permission unchanged.");
            return Ok(());
        }
        verify_automatic_baseline(&source)?;
    }
    registry.recheck_tracking_directory()?;
    let session = registry.background()?;
    session.set_automatic_updates(&source, enabled)?;
    println!(
        "{uuid}: update mode {}.",
        if enabled { "auto" } else { "notify" }
    );
    Ok(())
}

pub(super) fn remove_source(
    uuid: &OsStr,
    backup_moved: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let uuid: ExtensionUuid = parse(uuid).ok_or("Invalid extension UUID")?;
    let registry = Registry::open_default_write()?;
    let session = registry.background()?;
    session.remove_source(&uuid, backup_moved)?;
    println!("Source removed; extension files and settings unchanged.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::num::NonZeroU64;

    #[test]
    fn zip_selection_distinguishes_cancellation_and_invalid_input() {
        assert_eq!(parse_zip_selection("").unwrap(), None);
        assert_eq!(parse_zip_selection("2").unwrap(), Some(2));
        assert!(parse_zip_selection("invalid").is_err());
    }

    #[test]
    fn selected_asset_without_digest_is_rejected() {
        let candidate = github::ZipCandidate {
            id: NonZeroU64::new(7).unwrap(),
            name: "extension.zip".to_owned(),
            size: 12,
            digest: None,
        };
        assert!(candidate.identity(NonZeroU64::new(3).unwrap()).is_none());
    }

    #[test]
    fn import_budget_rejects_oversized_batches_and_expired_phases() {
        assert!(check_import_budget(16, Duration::from_secs(299)).is_ok());
        assert!(check_import_budget(17, Duration::ZERO).is_err());
        assert!(check_import_budget(1, Duration::from_secs(300)).is_err());
        assert!(check_import_budget(1, Duration::ZERO).is_ok());
    }
}
