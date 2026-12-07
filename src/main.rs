#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::io::{self, BufRead, Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use extstream::source::{
    AssetIdentity, ExtensionUuid, RepositoryIdentity, RepositoryUrl, Sha256Digest,
};
use extstream::state::{MAX_PORTABLE_BYTES, PortableConfig, Registry, RegistryTransaction, Source};
use extstream::transaction::{self, Intent, Recovery};
use extstream::{background, github, gnome, package};

const USAGE: &str = "\
Usage:
  extstream inspect-source <GITHUB_URL>
  extstream discover <GITHUB_URL>
  extstream verify-package <ZIP> <sha256:DIGEST> <UUID> <GNOME_MAJOR>
  extstream verify-release <GITHUB_URL> <REPO_ID> <OWNER_ID> <RELEASE_ID> <ASSET_ID> <sha256:DIGEST> <UUID> <GNOME_MAJOR>
  extstream add <GITHUB_URL> [GNOME_MAJOR]
  extstream adopt <UUID>
  extstream install <UUID> [--dry-run]
  extstream update <UUID> [--dry-run]
  extstream rollback <UUID> [--dry-run]
  extstream recover [--dry-run]
  extstream list
  extstream export
  extstream import <JSON> [GNOME_MAJOR] [--uuid UUID]
  extstream check [UUID | --from UUID]
  extstream background-check [--interval-hours HOURS]
  extstream background-reset
  extstream catalog-status <UUID>
  extstream doctor [UUID]
  extstream remove <UUID> [--backup-moved]
  extstream --version

Install/update/rollback/recover require an offline host tty and explicit consent. No automatic activation.\nGitHub URLs must be HTTPS repository URLs.
verify-package validates a local archive; verify-release downloads the exact selected asset into memory.\nOptional EXTSTREAM_GITHUB_TOKEN authorizes GitHub API requests only.";

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if nix::unistd::geteuid().is_root()
        && !matches!(args.as_slice(), [arg] if arg == "--help" || arg == "-h" || arg == "--version")
    {
        eprintln!("Extstream must not run as root.");
        return ExitCode::FAILURE;
    }
    match args.as_slice() {
        [arg] if arg == "list" => run(list_sources()),
        [arg] if arg == "export" => run(export_sources()),
        [command, path] if command == "import" => run(import_sources(Path::new(path), None, None)),
        [command, path, major] if command == "import" => {
            run(import_sources(Path::new(path), Some(major), None))
        }
        [command, path, option, uuid] if command == "import" && option == "--uuid" => {
            run(import_sources(Path::new(path), None, Some(uuid)))
        }
        [command, path, major, option, uuid] if command == "import" && option == "--uuid" => {
            run(import_sources(Path::new(path), Some(major), Some(uuid)))
        }
        [arg] if arg == "check" => run(check_sources(None, None)),
        [command, option, uuid] if command == "check" && option == "--from" => {
            run(check_sources(None, Some(uuid)))
        }
        [arg] if arg == "background-check" => {
            run(background_check(background::DEFAULT_INTERVAL_HOURS))
        }
        [command, option, hours]
            if command == "background-check" && option == "--interval-hours" =>
        {
            match parse(hours) {
                Some(hours) => run(background_check(hours)),
                None => run(Err("Invalid background interval".into())),
            }
        }
        [arg] if arg == "background-reset" => run(background_reset()),
        [command, uuid] if command == "check" => run(check_sources(Some(uuid), None)),
        [command, uuid] if command == "catalog-status" => run(catalog_status(uuid)),
        [arg] if arg == "doctor" => run(doctor(None)),
        [command, uuid] if command == "doctor" => run(doctor(Some(uuid))),
        [command, uuid] if command == "remove" => run(remove_source(uuid, false)),
        [command, uuid, option] if command == "remove" && option == "--backup-moved" => {
            run(remove_source(uuid, true))
        }
        [command, uuid] if command == "adopt" => run(adopt_source(uuid)),
        [command, uuid, option]
            if (command == "install" || command == "update") && option == "--dry-run" =>
        {
            run(install_source(uuid, command == "update", true))
        }
        [command, uuid] if command == "install" || command == "update" => {
            run(install_source(uuid, command == "update", false))
        }
        [command, uuid, option] if command == "rollback" && option == "--dry-run" => {
            run(rollback_source(uuid, true))
        }
        [command, uuid] if command == "rollback" => run(rollback_source(uuid, false)),
        [command, option] if command == "recover" && option == "--dry-run" => {
            run(recover_source(true))
        }
        [command] if command == "recover" => run(recover_source(false)),
        [command, url] if command == "add" => run(add_source(url, None)),
        [command, url, major] if command == "add" => run(add_source(url, Some(major))),
        [arg] if arg == "--version" => {
            println!("extstream {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        [arg] if arg == "--help" || arg == "-h" => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        [command, url] if command == "inspect-source" || command == "discover" => {
            let Some(source) = url.to_str().and_then(|s| s.parse::<RepositoryUrl>().ok()) else {
                eprintln!("Invalid GitHub repository URL.\n{USAGE}");
                return ExitCode::from(2);
            };
            if command == "inspect-source" {
                println!("{source}");
                return ExitCode::SUCCESS;
            }
            match github::discover(&source) {
                Ok((repository, release)) => {
                    println!(
                        "Source: {} (repository ID {}, owner ID {})",
                        repository.url, repository.repository_id, repository.owner_id
                    );
                    println!(
                        "Release: {:?} (ID {}, immutable: {})",
                        release.tag, release.id, release.immutable
                    );
                    if release.assets.is_empty() {
                        println!("No ZIP candidates within the supported size limit.");
                    }
                    for asset in &release.assets {
                        let verification = asset.digest.map_or_else(
                            || "no published digest".to_owned(),
                            |digest| digest.to_string(),
                        );
                        println!(
                            "  {:?} (ID {}, {} bytes, {})",
                            asset.name, asset.id, asset.size, verification
                        );
                    }
                    println!(
                        "Candidates only: archive contents and integrity have not been verified."
                    );
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("{error}");
                    ExitCode::FAILURE
                }
            }
        }
        [
            command,
            url,
            repo,
            owner,
            release,
            asset,
            digest,
            uuid,
            major,
        ] if command == "verify-release" => {
            let params = (
                parse(url),
                parse(repo),
                parse(owner),
                parse(release),
                parse(asset),
                parse(digest),
                parse(uuid),
                parse(major),
            );
            let (
                Some(url),
                Some(repository_id),
                Some(owner_id),
                Some(release_id),
                Some(asset_id),
                Some(digest),
                Some(uuid),
                Some(major),
            ) = params
            else {
                eprintln!(
                    "Invalid repository, release, asset, digest, UUID or GNOME major.\n{USAGE}"
                );
                return ExitCode::from(2);
            };
            let repository = RepositoryIdentity {
                repository_id,
                owner_id,
                url,
            };
            let asset = AssetIdentity {
                release_id,
                asset_id,
                digest,
            };
            match github::verify_release(&repository, asset, &uuid, major) {
                Ok(info) => report_package(&info),
                Err(error) => {
                    eprintln!("{error}");
                    ExitCode::FAILURE
                }
            }
        }
        [command, path, digest, uuid, major] if command == "verify-package" => {
            let parameters = (
                digest.to_str().and_then(|s| s.parse::<Sha256Digest>().ok()),
                uuid.to_str().and_then(|s| s.parse::<ExtensionUuid>().ok()),
                major.to_str().and_then(|s| s.parse::<u32>().ok()),
            );
            let (Some(digest), Some(uuid), Some(major)) = parameters else {
                eprintln!("Invalid digest, UUID or GNOME major.");
                return ExitCode::from(2);
            };
            let bytes = match read_package(Path::new(path)) {
                Ok(bytes) => bytes,
                Err(error) => {
                    eprintln!("Cannot read ZIP: {error}");
                    return ExitCode::FAILURE;
                }
            };
            match package::validate(&bytes, digest, &uuid, major) {
                Ok(info) => report_package(&info),
                Err(error) => {
                    eprintln!("{error}");
                    ExitCode::FAILURE
                }
            }
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn parse<T: std::str::FromStr>(value: &OsStr) -> Option<T> {
    value.to_str()?.parse().ok()
}

fn report_package(info: &package::PackageInfo) -> ExitCode {
    println!(
        "Validated package {:?} ({}, {} entries, {} expanded bytes)",
        info.name, info.uuid, info.entries, info.expanded_bytes
    );
    println!(
        "Digest matches; publisher authenticity and extension code safety are not established."
    );
    ExitCode::SUCCESS
}

fn run(result: Result<(), Box<dyn std::error::Error>>) -> ExitCode {
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

fn prompt(message: &str) -> Result<String, io::Error> {
    print!("{message}");
    io::stdout().flush()?;
    let mut answer = String::new();
    // Bound input and treat EOF or an incomplete answer as cancellation.
    if io::stdin().lock().take(1024).read_line(&mut answer)? == 0 || !answer.ends_with('\n') {
        return Err(io::Error::new(io::ErrorKind::UnexpectedEof, "Cancelled"));
    }
    Ok(answer.trim().to_owned())
}

fn registration_major(major: Option<&OsStr>) -> Result<u32, Box<dyn std::error::Error>> {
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

fn export_sources() -> Result<(), Box<dyn std::error::Error>> {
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

fn import_sources(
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

fn require_catalog_absence(uuid: &ExtensionUuid) -> Result<(), Box<dyn std::error::Error>> {
    if gnome::catalog_status(uuid)? == gnome::CatalogStatus::Listed {
        return Err(
            "UUID is listed in the official GNOME catalog; use the official update mechanism"
                .into(),
        );
    }
    Ok(())
}

fn add_source(url: &OsStr, major: Option<&OsStr>) -> Result<(), Box<dyn std::error::Error>> {
    let url: RepositoryUrl = parse(url).ok_or("Invalid GitHub repository URL")?;
    let writer = Registry::open_default_write()?;
    let major = registration_major(major)?;
    let (repository, release) = github::discover(&url)?;
    println!(
        "Source: {} (repository {}, owner {})",
        repository.url, repository.repository_id, repository.owner_id
    );
    println!("Stable release: {:?}", release.tag);
    if release.assets.is_empty() {
        return Err("No supported ZIP assets".into());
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
        let index: usize = prompt("Select ZIP number (empty cancels): ")?.parse()?;
        release
            .assets
            .get(index.checked_sub(1).ok_or("Invalid selection")?)
            .ok_or("Invalid selection")?
    };
    let asset = selected
        .identity(release.id)
        .ok_or("Selected ZIP has no published SHA-256")?;
    let verified = github::inspect_release(&repository, asset, major)?;
    let info = verified.package;
    require_catalog_absence(&info.uuid)?;
    println!("Verified release: {:?}", verified.release_tag);
    println!("Verified archive: {:?} ({})", info.name, info.uuid);
    println!(
        "Asset: {:?}; SHA-256: {}",
        verified.asset_name, asset.digest
    );
    println!(
        "Integrity checked; publisher authenticity and extension code safety are not established."
    );
    if !prompt("Trust this source and register it for tracking? [y/N] ")?.eq_ignore_ascii_case("y")
    {
        println!("Cancelled; no source registered.");
        return Ok(());
    }
    let source = Source {
        uuid: info.uuid,
        repository,
        asset_name: verified.asset_name,
        release_tag: verified.release_tag,
        accepted_asset: asset,
        installed: None,
        previous: None,
    };
    github::recheck_registered_identity(&source)?;
    require_catalog_absence(&source.uuid)?;
    writer.recheck_tracking_directory()?;
    writer.add(source)?;
    println!("Source registered. No extension was installed.");
    Ok(())
}

fn adopt_source(uuid: &OsStr) -> Result<(), Box<dyn std::error::Error>> {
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
    let major = gnome::stable_major(&gnome::shell_version()?)
        .ok_or("Stable GNOME major not established")?;
    let verified = github::inspect_release(&source.repository, source.accepted_asset, major)?;
    if verified.package.uuid != uuid
        || verified.release_tag != source.release_tag
        || verified.asset_name != source.asset_name
    {
        return Err("Accepted upstream release identity changed".into());
    }
    if gnome::adoption_snapshot(&uuid)? != identity {
        return Err("Installed files changed; review adoption again".into());
    }
    registry.recheck_tracking_directory()?;
    registry.adopt(&source, identity)?;
    println!("Local installed identity recorded. No extension files or settings changed.");
    Ok(())
}

// A nonempty staging directory without a journal is not safe to reuse.
fn require_empty_staging(path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    match std::fs::read_dir(path) {
        Ok(mut entries) => {
            if entries.next().transpose()?.is_some() {
                return Err(format!(
                    "Unfinished staging at {path:?}; preserve it and inspect recover --dry-run before retrying"
                )
                .into());
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

fn install_source(
    uuid: &OsStr,
    update: bool,
    dry_run: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let uuid: ExtensionUuid = parse(uuid).ok_or("Invalid extension UUID")?;
    let major = operation_major(dry_run)?;
    let registry = if dry_run {
        Registry::open_default()?
    } else {
        Registry::open_default_write()?
    };
    if registry.pending_intent()?.is_some() {
        return Err("Pending transaction; inspect doctor before proceeding".into());
    }
    let source = registry
        .list()?
        .into_iter()
        .find(|source| source.uuid == uuid)
        .ok_or("UUID is not registered; add its upstream source first")?;
    let paths = gnome::ExtensionPaths::resolve(&uuid)?;
    let layout = paths.installation_layout(&uuid)?;
    layout.check_workspace(&uuid)?;
    require_empty_staging(&layout.staging(&uuid))?;
    let status = gnome::installed_status(&layout.destination, &uuid, source.installed.as_ref())?;
    println!("Installed identity: {status}");
    println!(
        "Recorded installation: {}",
        format_installed_identity(source.installed.as_ref())
    );
    println!("Previous tree location: {:?}", layout.previous(&uuid));
    let expected = if update {
        gnome::InstalledStatus::Matches
    } else {
        gnome::InstalledStatus::Absent
    };
    if status != expected {
        return Err("Installed files conflict with requested operation; inspect doctor".into());
    }
    check_operation_ownership(&paths, &uuid, dry_run, false)?;
    let target = if update {
        let (repository, release) = github::discover(&source.repository.url)?;
        github::update_target(&source, &repository, &release)?
    } else {
        source.clone()
    };
    let (verified, bytes) = github::download_registered(&target, major)?;
    println!("Source: {}", target.repository.url);
    println!("Accepted baseline: {:?}", source.release_tag);
    println!("Verified candidate: {:?}", verified.release_tag);
    println!(
        "Asset: {:?}; release ID {}; asset ID {}; SHA-256: {}",
        verified.asset_name,
        target.accepted_asset.release_id,
        target.accepted_asset.asset_id,
        target.accepted_asset.digest
    );
    println!(
        "GNOME major: {major}; destination: {:?}",
        layout.destination
    );
    let _ = report_package(&verified.package);
    println!("Upstream release notes: {}/releases", target.repository.url);
    print_release_notes(verified.notes.as_deref());
    if dry_run {
        println!("Dry run only; no extension files or tracking state changed.");
        println!("Session safety and transaction authorization are not established.");
        return Ok(());
    }
    println!("Extension code runs with your user privileges. Keep GNOME logged out.");
    if !prompt("Apply this verified release? [y/N] ")?.eq_ignore_ascii_case("y") {
        println!("Cancelled; no extension files changed.");
        return Ok(());
    }
    registry.check_mutation_layout(&layout)?;
    let guard = registry.transaction()?;
    guard.check_layout(&layout)?;
    ensure_current(&registry, &guard, &source)?;
    layout.check_workspace(&uuid)?;
    require_empty_staging(&layout.staging(&uuid))?;
    github::recheck_registered(&target, verified.notes.as_deref())?;
    authorize_layout(&uuid, &layout, major, false)?;
    layout.allocate(&uuid)?;
    authorize_layout(&uuid, &layout, major, false)?;
    let intent = transaction::prepare_replacement(
        &source,
        &target,
        &bytes,
        major,
        &layout.destination,
        &layout.staging(&uuid),
        &layout.previous(&uuid),
    )?;
    check_compatible_tree(&intent.candidate, &uuid, major)?;
    authorize_layout(&uuid, &layout, major, false)?;
    transaction::begin(&guard, &intent)?;
    complete_transaction(&guard, &intent, &layout, major)
}

fn print_release_notes(notes: Option<&str>) {
    let Some(notes) = notes.filter(|notes| !notes.trim().is_empty()) else {
        println!("No release notes supplied.");
        return;
    };
    // Quote upstream text; escape terminal controls, formatting and bidi
    // characters via Debug. Never interpret notes as commands or markup.
    println!("Release notes (upstream, untrusted text):");
    for line in notes.lines().take(100) {
        println!("  {:?}", line.chars().take(300).collect::<String>());
    }
    if notes.lines().count() > 100 || notes.lines().any(|line| line.chars().count() > 300) {
        println!("Notes truncated; review the full upstream release before approving.");
    }
}

fn rollback_source(uuid: &OsStr, dry_run: bool) -> Result<(), Box<dyn std::error::Error>> {
    let uuid: ExtensionUuid = parse(uuid).ok_or("Invalid extension UUID")?;
    let major = operation_major(dry_run)?;
    let registry = if dry_run {
        Registry::open_default()?
    } else {
        Registry::open_default_write()?
    };
    if registry.pending_intent()?.is_some() {
        return Err("Pending transaction; inspect recover --dry-run".into());
    }
    let source = registry
        .list()?
        .into_iter()
        .find(|source| source.uuid == uuid)
        .ok_or("UUID is not registered")?;
    let paths = gnome::ExtensionPaths::resolve(&uuid)?;
    let layout = paths.installation_layout(&uuid)?;
    layout.check_workspace(&uuid)?;
    if !source
        .installed
        .as_ref()
        .is_some_and(|installed| installed.path == layout.destination)
    {
        return Err("Recorded destination differs from authorized layout".into());
    }
    check_operation_ownership(&paths, &uuid, dry_run, true)?;
    let previous = layout.previous(&uuid);
    check_compatible_tree(&previous, &uuid, major)?;
    let intent = extstream::transaction::rollback_intent(
        &source,
        &layout.staging(&uuid).join("candidate"),
        &previous,
    )?;
    println!(
        "Current: {}",
        format_installed_identity(intent.before.installed.as_ref())
    );
    println!(
        "Rollback target: {}",
        format_installed_identity(intent.after.installed.as_ref())
    );
    if dry_run {
        println!("Dry run only; no extension files or tracking state changed.");
        return Ok(());
    }
    println!(
        "Rollback may proceed if remote catalog status is unknown; known listings still block it."
    );
    if !prompt("Exchange the installed and previous trees? [y/N] ")?.eq_ignore_ascii_case("y") {
        println!("Cancelled; no extension files changed.");
        return Ok(());
    }
    registry.check_mutation_layout(&layout)?;
    let guard = registry.transaction()?;
    guard.check_layout(&layout)?;
    ensure_current(&registry, &guard, &source)?;
    authorize_layout(&uuid, &layout, major, true)?;
    transaction::begin(&guard, &intent)?;
    complete_transaction(&guard, &intent, &layout, major)
}

fn recover_source(dry_run: bool) -> Result<(), Box<dyn std::error::Error>> {
    let registry = if dry_run {
        Registry::open_default()?
    } else {
        Registry::open_default_write()?
    };
    let Some(intent) = registry.pending_intent()? else {
        println!("No pending transaction.");
        return Ok(());
    };
    let uuid = &intent.before.uuid;
    let paths = gnome::ExtensionPaths::resolve(uuid)?;
    let layout = paths.installation_layout(uuid)?;
    layout.check_workspace(uuid)?;
    if intent
        .after
        .installed
        .as_ref()
        .is_none_or(|installed| installed.path != layout.destination)
        || intent.candidate != layout.staging(uuid).join("candidate")
        || intent.previous != layout.previous(uuid)
    {
        return Err("Recorded transaction paths conflict with current layout".into());
    }
    let action = extstream::transaction::inspect_recovery(&registry, &intent)?;
    println!("Pending transaction: {uuid} ({:?})", intent.operation);
    println!("Destination: {:?}", layout.destination);
    println!("Candidate: {:?}", intent.candidate);
    println!("Previous: {:?}", intent.previous);
    println!("Observed recovery state: {action:?}");
    println!("Source: {}", intent.after.repository.url);
    println!(
        "Repository ID: {}; owner ID: {}",
        intent.after.repository.repository_id, intent.after.repository.owner_id
    );
    println!(
        "Before: {}",
        format_installed_identity(intent.before.installed.as_ref())
    );
    println!(
        "Target: {}",
        format_installed_identity(intent.after.installed.as_ref())
    );
    if action == Recovery::Conflict {
        return Err("Transaction identity conflict; preserve all trees".into());
    }
    if dry_run {
        println!("Dry run only; no extension files or tracking state changed.");
        return Ok(());
    }
    let major = operation_major(false)?;
    if intent.operation == transaction::Operation::Rollback {
        println!(
            "Rollback may proceed if remote catalog status is unknown; known listings still block it."
        );
    }
    if !prompt("Resume this recorded transaction? [y/N] ")?.eq_ignore_ascii_case("y") {
        println!("Cancelled; journal and all trees preserved.");
        return Ok(());
    }
    registry.check_mutation_layout(&layout)?;
    let guard = registry.transaction()?;
    guard.check_layout(&layout)?;
    if guard.pending()?.as_ref() != Some(&intent) {
        return Err("Pending transaction changed; review recovery again".into());
    }
    authorize_local_layout(uuid, &layout, major)?;
    let action = transaction::inspect_recovery(&registry, &intent)?;
    if action == Recovery::Conflict {
        return Err("Transaction identity conflict; preserve all trees".into());
    }
    if action == Recovery::NotApplied {
        match intent.operation {
            transaction::Operation::Rollback => {}
            transaction::Operation::Replace | transaction::Operation::Refresh => {
                github::recheck_registered_identity(&intent.after)?;
            }
        }
    }
    complete_transaction(&guard, &intent, &layout, major)
}

// Recorded tree provenance is distinct from the accepted source pin.
fn format_installed_identity(identity: Option<&extstream::state::InstalledIdentity>) -> String {
    let Some(identity) = identity else {
        return "No recorded installation".into();
    };
    let provenance = match identity.asset {
        Some(asset) => format!(
            "release ID {}; asset ID {}; archive {}",
            asset.release_id, asset.asset_id, asset.digest
        ),
        None => "adopted local files; release provenance unverified".into(),
    };
    format!("tree {}; {provenance}", identity.fingerprint)
}

fn check_compatible_tree(
    path: &Path,
    uuid: &ExtensionUuid,
    major: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    let metadata = gnome::installed_metadata(path, uuid)?;
    if !metadata.shell_versions.contains(&major.to_string()) {
        return Err("Transaction target does not explicitly support the host GNOME major".into());
    }
    Ok(())
}

fn operation_major(dry_run: bool) -> Result<u32, Box<dyn std::error::Error>> {
    if dry_run {
        match gnome::shell_version() {
            Ok(version) => gnome::stable_major(&version)
                .ok_or_else(|| "Stable GNOME major not established".into()),
            Err(_) => Ok(gnome::offline_major()?),
        }
    } else {
        Ok(gnome::offline_major()?)
    }
}

fn check_operation_ownership(
    paths: &gnome::ExtensionPaths,
    uuid: &ExtensionUuid,
    dry_run: bool,
    allow_unknown_catalog: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let running = if dry_run && gnome::shell_version().is_ok() {
        gnome::running_extension(uuid)
    } else {
        if dry_run {
            gnome::offline_major()?;
        }
        // This is used only after the separate offline authorization.
        Ok(None)
    };
    let catalog = gnome::catalog_status(uuid);
    let unknown = catalog.is_err();
    gnome::check_ownership(paths, catalog, running, allow_unknown_catalog)?;
    if unknown {
        eprintln!(
            "Official catalog status unknown; only the recorded local rollback is authorized."
        );
    }
    Ok(())
}

fn authorize_layout(
    uuid: &ExtensionUuid,
    layout: &gnome::InstallationLayout,
    major: u32,
    allow_unknown_catalog: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let paths = gnome::ExtensionPaths::resolve(uuid)?;
    check_operation_ownership(&paths, uuid, false, allow_unknown_catalog)?;
    authorize_local_layout(uuid, layout, major)
}

fn authorize_local_layout(
    uuid: &ExtensionUuid,
    layout: &gnome::InstallationLayout,
    major: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    let paths = gnome::ExtensionPaths::resolve(uuid)?;
    if &paths.installation_layout(uuid)? != layout {
        return Err("Installation layout changed".into());
    }
    layout.check_workspace(uuid)?;
    if gnome::offline_major()? != major {
        return Err("Host GNOME major changed".into());
    }
    Ok(())
}

fn ensure_current(
    registry: &Registry,
    guard: &RegistryTransaction<'_>,
    source: &Source,
) -> Result<(), Box<dyn std::error::Error>> {
    if guard.pending()?.is_some() {
        return Err("Pending transaction; recover first".into());
    }
    if !registry.list()?.iter().any(|current| current == source) {
        return Err("Registered source changed; review again".into());
    }
    Ok(())
}

fn complete_transaction(
    guard: &RegistryTransaction<'_>,
    intent: &Intent,
    layout: &gnome::InstallationLayout,
    major: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    let uuid = &intent.before.uuid;
    // Complete already-applied states without a network dependency. The
    // non-resuming path can never replace live files. Initial application
    // still requires fresh session and compatibility authorization, plus
    // catalog authorization (unknown remote status only for rollback).
    for _ in 0..6 {
        authorize_local_layout(uuid, layout, major)?;
        guard.check_layout(layout)?;
        if guard.pending()?.as_ref() != Some(intent) {
            return Err("Pending transaction changed; preserve all trees".into());
        }
        let action = transaction::advance(guard, false)?;
        let action = if action == Recovery::NotApplied {
            authorize_layout(
                uuid,
                layout,
                major,
                intent.operation == transaction::Operation::Rollback,
            )?;
            guard.check_layout(layout)?;
            let target = match intent.operation {
                transaction::Operation::Rollback => &intent.previous,
                transaction::Operation::Replace | transaction::Operation::Refresh => {
                    &intent.candidate
                }
            };
            check_compatible_tree(target, uuid, major)?;
            transaction::advance(guard, true)?
        } else {
            action
        };
        if action == Recovery::Finish {
            println!("Transaction complete. Extension settings unchanged.");
            println!("Log in to GNOME to load the installed files.");
            return Ok(());
        }
    }
    Err("Transaction incomplete; inspect recover --dry-run".into())
}

fn list_sources() -> Result<(), Box<dyn std::error::Error>> {
    let registry = Registry::open_default()?;
    let sources = registry.list()?;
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
            println!("  Recorded installed path: {:?}", installed.path);
            println!(
                "  Installed: {}",
                format_installed_identity(Some(installed))
            );
        }
        if let Some(previous) = &source.previous {
            println!("  Previous: {}", format_installed_identity(Some(previous)));
        }
    }
    Ok(())
}

fn order_check_sources(sources: &mut Vec<Source>, from: Option<&ExtensionUuid>) {
    if let Some(from) = from {
        sources.retain(|source| source.uuid.as_str() >= from.as_str());
    }
    sources.sort_unstable_by(|a, b| a.uuid.as_str().cmp(b.uuid.as_str()));
}

fn check_sources(
    uuid: Option<&OsStr>,
    from: Option<&OsStr>,
) -> Result<(), Box<dyn std::error::Error>> {
    let from: Option<ExtensionUuid> = from
        .map(|value| parse(value).ok_or("Invalid check continuation UUID"))
        .transpose()?;
    let mut sources = Registry::open_default()?.list()?;
    if let Some(uuid) = uuid {
        let uuid: ExtensionUuid = parse(uuid).ok_or("Invalid extension UUID")?;
        sources.retain(|source| source.uuid == uuid);
        if sources.is_empty() {
            return Err("UUID is not registered".into());
        }
    }
    order_check_sources(&mut sources, from.as_ref());
    if sources.is_empty() {
        if from.is_some() {
            println!("No registered sources at or after the continuation UUID.");
        } else {
            println!("No registered sources.");
        }
        return Ok(());
    }
    let mut checker = github::Checker::new();
    let mut failures = 0usize;
    let mut checked = 0usize;
    let mut candidates = 0usize;
    let mut review = 0usize;
    for source in &sources {
        match checker.check(source) {
            Ok(result) => {
                checked += 1;
                if result.status == github::CheckStatus::NewerTag {
                    candidates += 1;
                } else if result.status != github::CheckStatus::Unchanged {
                    review += 1;
                }
                match result.latest_tag {
                    Some(tag) => println!(
                        "{}: {:?} -> {:?}: {}",
                        source.uuid, source.release_tag, tag, result.status
                    ),
                    None => println!("{}: {}", source.uuid, result.status),
                }
            }
            Err(error) => {
                eprintln!("{}: {error}", source.uuid);
                failures += 1;
                // A forbidden response may indicate a secondary rate limit.
                // Stop rather than repeatedly requesting more resources.
                if error.stops_batch() {
                    if uuid.is_none() {
                        println!("Retry this source and the remaining sources with:");
                        println!("  extstream check --from {}", source.uuid);
                    }
                    break;
                }
            }
        }
    }
    let skipped = sources.len() - checked - failures;
    println!(
        "Checked: {checked}; newer-tag candidates: {candidates}; review or blocked: {review}; failed: {failures}; skipped: {skipped}."
    );
    println!(
        "Compared with accepted source baselines, not installed extensions. No packages downloaded."
    );
    if failures != 0 || skipped != 0 {
        return Err("Check incomplete; inspect the reported errors".into());
    }
    Ok(())
}

fn unix_now() -> Result<u64, std::time::SystemTimeError> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs())
}

fn background_check(interval_hours: u64) -> Result<(), Box<dyn std::error::Error>> {
    if interval_hours == 0 {
        return Err("Background interval must be positive".into());
    }
    let registry = Registry::open_default_write()?;
    let session = registry.background()?;
    let mut state = session.load()?;
    let sources = registry.list()?;
    let pruned = state.prune(&sources);
    let due = state.due(&sources, unix_now()?, interval_hours)?;
    if due.is_empty() && !sources.is_empty() {
        if pruned {
            session.save(&state)?;
        }
        println!("No background checks due or checks deferred; no network requests.");
        return Ok(());
    }
    let mut checker = github::Checker::background();
    let batch = background::check_batch(&due, state.cursor(), |source| checker.check(source));
    let failures = batch
        .results
        .iter()
        .filter(|(_, result)| result.is_err())
        .count();
    for (uuid, result) in &batch.results {
        match result {
            Ok(result) => println!("{uuid}: {}", result.status),
            Err(error) => eprintln!("{uuid}: {error}"),
        }
    }
    println!(
        "Background check: {} attempted; {failures} failed; {} deferred.",
        batch.results.len(),
        batch.skipped
    );
    // The background lock does not block manual source changes. Do not
    // deliver candidates from a snapshot already known to be obsolete.
    if registry.list()? != sources {
        return Err("Source registry changed during background check; retry later".into());
    }
    let now = unix_now()?;
    let pending = state.observe(&sources, &batch)?;
    state.record_attempts(&sources, &batch, now, checker.retry_at())?;
    // Persist a retryable state BEFORE delivery. A killed process or failed
    // acknowledgement save must not postpone an undelivered candidate for a
    // full normal interval. Success replaces it with the completed state.
    if pending.is_empty() {
        session.save(&state)?;
    } else {
        let mut retry = state.clone();
        retry.defer_notification(&pending, now);
        session.save(&retry)?;
        for candidate in &pending {
            println!("New candidate: {} {:?}", candidate.uuid, candidate.tag);
        }
        gnome::notify_candidates(pending.len())?;
        println!("Desktop notification service acknowledged the candidate summary.");
        state.acknowledge(&pending);
        session.save(&state)?;
    }
    if failures != 0 {
        return Err("Background check incomplete; inspect the reported errors".into());
    }
    Ok(())
}

fn background_reset() -> Result<(), Box<dyn std::error::Error>> {
    let registry = Registry::open_default_write()?;
    let session = registry.background()?;
    // Preserve unknown or unsafe files; this explicit reset applies only
    // to recognized background state and never touches source pins.
    session.load()?;
    session.save(&background::BackgroundState::default())?;
    println!(
        "Background cursor, check timestamps, retry delay and notification history reset; source registry unchanged."
    );
    Ok(())
}

fn remove_source(uuid: &OsStr, backup_moved: bool) -> Result<(), Box<dyn std::error::Error>> {
    let uuid: ExtensionUuid = parse(uuid).ok_or("Invalid extension UUID")?;
    let registry = Registry::open_default_write()?;
    if backup_moved {
        registry.remove_after_backup_moved(&uuid)?;
    } else {
        registry.remove(&uuid)?;
    }
    println!("Source removed; extension files and settings unchanged.");
    Ok(())
}

fn read_package(path: &Path) -> io::Result<Vec<u8>> {
    read_bounded_file(path, package::MAX_ARCHIVE_BYTES)
}

fn read_bounded_file(path: &Path, limit: u64) -> io::Result<Vec<u8>> {
    // Reject special files before opening; nonblocking/no-follow also protect
    // against a final-component replacement between metadata and open.
    if !std::fs::symlink_metadata(path)?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected a regular input file",
        ));
    }
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Expected a regular input file within the size limit",
        ));
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Input file exceeds size limit",
        ));
    }
    Ok(bytes)
}

fn catalog_status(uuid: &OsStr) -> Result<(), Box<dyn std::error::Error>> {
    let uuid: ExtensionUuid = parse(uuid).ok_or("Invalid extension UUID")?;
    match gnome::catalog_status(&uuid)? {
        gnome::CatalogStatus::Listed => println!("{uuid}: listed in official GNOME catalog"),
        gnome::CatalogStatus::NotFound => println!("{uuid}: not found in official GNOME catalog"),
    }
    Ok(())
}

fn doctor(uuid: Option<&OsStr>) -> Result<(), Box<dyn std::error::Error>> {
    let uuid = uuid
        .map(|value| parse::<ExtensionUuid>(value).ok_or("Invalid extension UUID"))
        .transpose()?;
    let mut incomplete = false;
    match Registry::open_default().and_then(|registry| registry.pending_intent()) {
        Ok(Some(intent)) => {
            println!(
                "Pending transaction: {} ({:?})",
                intent.before.uuid, intent.operation
            );
            incomplete = true;
        }
        Ok(None) => {}
        Err(error) => {
            println!("Transaction state: unknown ({error})");
            incomplete = true;
        }
    }
    match gnome::session_types() {
        Ok(types) => println!("Logind session types: {types:?} (diagnostic only)"),
        Err(error) => {
            println!("Logind session types: unknown ({error})");
            incomplete = true;
        }
    }
    match gnome::shell_services_present() {
        Ok(present) => println!("Shell/preferences bus services present: {present}"),
        Err(error) => {
            println!("Shell/preferences bus services: unknown ({error})");
            incomplete = true;
        }
    }
    match gnome::shell_processes_present() {
        Ok(present) => println!("Shell/GJS processes present: {present}"),
        Err(error) => {
            println!("Shell/GJS processes: unknown ({error})");
            incomplete = true;
        }
    }
    match gnome::offline_session_candidate() {
        Ok(candidate) => println!("Offline session candidate: {candidate} (diagnostic only)"),
        Err(error) => {
            println!("Offline session candidate: unknown ({error})");
            incomplete = true;
        }
    }
    match gnome::shell_version() {
        Ok(version) => {
            println!("Running GNOME Shell: {version:?}");
            if gnome::stable_major(&version).is_none() {
                println!("Stable supported GNOME major not established.");
                incomplete = true;
            }
        }
        Err(error) => {
            println!("Running GNOME Shell: unknown ({error})");
            incomplete = true;
        }
    }
    if let Some(uuid) = uuid {
        let paths = gnome::ExtensionPaths::resolve(&uuid)?;
        for (label, path) in std::iter::once(("User extension", &paths.user))
            .chain(paths.system.iter().map(|path| ("System extension", path)))
            .chain(paths.pending.iter().map(|path| ("Pending update", path)))
        {
            match gnome::presence(path) {
                Ok(presence) => {
                    println!("{label}: {path:?}: {presence}");
                    if label != "User extension" && presence != gnome::Presence::Missing {
                        println!("  Conflict: {label} path exists");
                    }
                    if presence == gnome::Presence::Unexpected {
                        incomplete = true;
                    }
                    if label != "Pending update" && presence == gnome::Presence::Directory {
                        match gnome::installed_metadata(path, &uuid) {
                            Ok(metadata) => println!(
                                "  On disk: version {:?}; version-name {:?}; shell-version {:?}",
                                metadata.version, metadata.version_name, metadata.shell_versions
                            ),
                            Err(error) => {
                                println!("  Metadata unknown: {error}");
                                incomplete = true;
                            }
                        }
                    }
                }
                Err(error) => {
                    println!("{label}: {path:?}: unknown ({error})");
                    incomplete = true;
                }
            }
        }
        match paths.installation_layout(&uuid) {
            Ok(layout) => {
                println!("Planned destination: {:?}", layout.destination);
                println!("Planned workspace parent: {:?}", layout.workspace_parent);
            }
            Err(error) => {
                println!("Installation layout unavailable: {error}");
                incomplete = true;
            }
        }
        match Registry::open_default().and_then(|registry| registry.list()) {
            Ok(sources) => {
                let recorded = sources
                    .iter()
                    .find(|source| source.uuid == uuid)
                    .and_then(|source| source.installed.as_ref());
                match gnome::installed_status(&paths.user, &uuid, recorded) {
                    Ok(status) => println!("Installed identity: {status}"),
                    Err(error) => {
                        println!("Installed identity: unknown ({error})");
                        incomplete = true;
                    }
                }
            }
            Err(error) => {
                println!("Installed identity: unknown ({error})");
                incomplete = true;
            }
        }
        match gnome::running_extension(&uuid) {
            Ok(Some(info)) => {
                println!(
                    "Shell state: {}; type: {}; path: {:?}; enabled: {:?}; update flag: {:?}",
                    info.state,
                    if info.system { "system" } else { "per-user" },
                    info.path,
                    info.enabled,
                    info.pending_update
                );
                println!(
                    "Shell-reported version: {:?}; version-name {:?}",
                    info.version, info.version_name
                );
                if info.system || info.pending_update == Some(true) {
                    println!("Conflict: Shell reports system ownership or a pending update");
                }
                if info.state == "unknown"
                    || info.enabled.is_none()
                    || info.pending_update.is_none()
                {
                    incomplete = true;
                }
            }
            Ok(None) => println!("Shell state: UUID not reported by running Shell"),
            Err(error) => {
                println!("Shell state: unknown ({error})");
                incomplete = true;
            }
        }
        match gnome::catalog_status(&uuid) {
            Ok(gnome::CatalogStatus::Listed) => println!("Official catalog: listed (conflict)"),
            Ok(gnome::CatalogStatus::NotFound) => {
                println!("Official catalog: not found at time of check")
            }
            Err(error) => {
                println!("Official catalog: unknown ({error})");
                incomplete = true;
            }
        }
    } else {
        match gnome::running_uuids() {
            Ok(uuids) => {
                println!("Extensions reported by Shell: {}", uuids.len());
                for uuid in uuids {
                    println!("  {uuid:?}");
                }
            }
            Err(error) => {
                println!("Extensions reported by Shell: unknown ({error})");
                incomplete = true;
            }
        }
    }
    println!("Read-only diagnostic snapshot; not permission to modify an extension.");
    if incomplete {
        return Err("Diagnostic incomplete; unknown is not absent or inactive".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_installed_identity_distinguishes_adopted_and_verified_trees() {
        let mut identity = extstream::state::InstalledIdentity {
            path: "/home/test/extension".into(),
            fingerprint: Sha256Digest::from_bytes([1; 32]),
            asset: None,
        };
        assert_eq!(format_installed_identity(None), "No recorded installation");
        let adopted = format_installed_identity(Some(&identity));
        assert!(adopted.contains("release provenance unverified"));
        assert!(adopted.contains(&identity.fingerprint.to_string()));
        let asset = AssetIdentity {
            release_id: 7.try_into().unwrap(),
            asset_id: 8.try_into().unwrap(),
            digest: Sha256Digest::from_bytes([2; 32]),
        };
        identity.asset = Some(asset);
        let verified = format_installed_identity(Some(&identity));
        assert!(verified.contains("release ID 7; asset ID 8"));
        assert!(verified.contains(&identity.fingerprint.to_string()));
        assert!(verified.contains(&asset.digest.to_string()));
        assert!(!verified.contains("unverified"));
    }

    #[test]
    fn check_continuation_is_sorted_inclusive_and_accepts_missing_boundaries() {
        let source = |uuid: &str| Source {
            uuid: uuid.parse().unwrap(),
            repository: RepositoryIdentity {
                repository_id: 1.try_into().unwrap(),
                owner_id: 2.try_into().unwrap(),
                url: "https://github.com/example/extension".parse().unwrap(),
            },
            asset_name: "extension.zip".into(),
            release_tag: "v1".into(),
            accepted_asset: AssetIdentity {
                release_id: 3.try_into().unwrap(),
                asset_id: 4.try_into().unwrap(),
                digest: Sha256Digest::from_bytes([0; 32]),
            },
            installed: None,
            previous: None,
        };
        for (boundary, expected) in [
            (
                None,
                vec!["a@example.org", "c@example.org", "e@example.org"],
            ),
            (
                Some("c@example.org"),
                vec!["c@example.org", "e@example.org"],
            ),
            (
                Some("b@example.org"),
                vec!["c@example.org", "e@example.org"],
            ),
            (Some("z@example.org"), vec![]),
        ] {
            let mut sources = vec![
                source("e@example.org"),
                source("a@example.org"),
                source("c@example.org"),
            ];
            let from = boundary.map(|uuid| uuid.parse().unwrap());
            order_check_sources(&mut sources, from.as_ref());
            let observed: Vec<_> = sources.iter().map(|source| source.uuid.as_str()).collect();
            assert_eq!(observed, expected);
        }
    }

    #[test]
    fn import_budget_rejects_oversized_batches_and_expired_phases() {
        assert!(check_import_budget(16, Duration::from_secs(299)).is_ok());
        assert!(check_import_budget(17, Duration::ZERO).is_err());
        assert!(check_import_budget(1, Duration::from_secs(300)).is_err());
        assert!(check_import_budget(1, Duration::ZERO).is_ok());
    }

    #[test]
    fn unfinished_staging_is_preserved() {
        let root = std::env::temp_dir().join(format!("extstream-staging-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let staging = root.join("staging");
        let marker = staging.join("unknown");
        assert!(require_empty_staging(&staging).is_ok());
        std::fs::create_dir(&staging).unwrap();
        assert!(require_empty_staging(&staging).is_ok());
        std::fs::write(&marker, b"preserve").unwrap();
        let error = require_empty_staging(&staging).unwrap_err();
        assert!(error.to_string().contains("recover --dry-run"));
        assert_eq!(std::fs::read(&marker).unwrap(), b"preserve");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn local_package_reader_refuses_special_files() {
        assert!(read_package(Path::new("/dev/zero")).is_err());
        assert!(read_package(Path::new("/dev/null")).is_err());
        assert!(read_package(Path::new("/")).is_err());
    }
}
