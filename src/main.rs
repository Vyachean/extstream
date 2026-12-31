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
use extstream::{background, github, package};

mod checks;
mod companion;
mod companion_lifecycle;
mod diagnostics;
mod mutation;
mod notification;
mod setup;
mod tracking;
mod update;

use checks::{background_check, background_reset, check_sources};
use diagnostics::{catalog_status, doctor};
use mutation::{RecoveryMode, install_source, install_url, recover_source, rollback_source};
use tracking::{
    add_source, adopt_source, export_sources, import_sources, list_sources, remove_source,
};

const USAGE: &str = "\
Usage:

Install and manage extensions:
  extstream install <GITHUB_URL> [--dry-run | --preview-json | --apply-json <notify|auto>]
  extstream install <UUID> [--dry-run]       (register its source first; outside GNOME uses offline flow)
  extstream add <GITHUB_URL> [GNOME_MAJOR]   (register source only)
  extstream adopt <UUID>
  extstream remove <UUID> [--backup-moved]   (stop tracking; keep files)
  extstream list [--details]
  extstream mode <UUID> <notify | auto>
  extstream source-action <UUID> <notify | auto | remove> <--preview-json | --apply-json>
  extstream retrust <UUID> [--dry-run]

Check and update:
  extstream update [UUID] [--dry-run] [--wait-for-quota] (foreground manual update)
  extstream update --from UUID              (continue a stopped batch)
  extstream rollback <UUID> [--dry-run]      (offline local tty only)
  extstream check [UUID | --from UUID] [--wait-for-quota]
  extstream setup                            (install/refresh bundled companion, then configure scheduling)
  extstream resume                           (configure scheduling only; never touches the companion)
  extstream pause
  extstream unsetup                          (remove companion and scheduling; keep extension data)
  extstream status
  extstream background-check [--interval-hours HOURS]
  extstream refresh-companion                 (refresh only; preserve scheduling state)
  extstream open-install-link <URI>           (open a reviewed GitHub install link)
  extstream background-reset

Diagnostics and recovery:
  extstream doctor [UUID]
  extstream catalog-status <UUID>
  extstream recover [--dry-run | --abort]     (resume/abort: offline local tty only)
  extstream recover-delivery UUID --abort     (offline local tty only)

Advanced verification and portable state:
  extstream inspect-source <GITHUB_URL>
  extstream discover <GITHUB_URL>
  extstream verify-package <ZIP> <sha256:DIGEST> <UUID> <GNOME_MAJOR>
  extstream verify-release <GITHUB_URL> <REPO_ID> <OWNER_ID> <RELEASE_ID> <ASSET_ID> <sha256:DIGEST> <UUID> <GNOME_MAJOR>
  extstream export
  extstream import <JSON> [GNOME_MAJOR] [--uuid UUID]
  extstream --version

URL install is the normal graphical install path; UUID install requires an already registered source and selects its exact pin. Existing files require an explicit keep/adopt or eligible verified replacement choice. Adoption records only a local fingerprint and does not verify release provenance; it uses the GNOME catalog check but makes no GitHub request. UUID installation outside GNOME uses the offline installation path. UUID update retains its offline fallback, but --wait-for-quota is unavailable for offline UUID updates. Rollback and recovery mutations require a normal local offline tty; recover --dry-run is a read-only preview. Updates use GNOME 51 Wayland native delivery. Explicit graphical update authorizes ordinary newer verified releases from an accepted baseline; other manual deliveries, including adopted or mismatched baselines and interrupted delivery, require confirmation. Automatic delivery requires explicit per-source consent; notification actions authorize only their exact candidate. Extstream never activates extensions.\nGitHub URLs must be HTTPS repository URLs. verify-package validates a local archive; verify-release downloads the exact selected asset into memory. Periodic discovery defaults to 24 hours per source. Optional EXTSTREAM_GITHUB_TOKEN authorizes GitHub API requests only.";

// Dispatch only; the chosen implementation independently authorizes
// its host session. Failed Shell discovery is not offline authorization.
const SHORT_HELP: &str = "\
Extstream — update user-installed GNOME extensions from trusted releases.

Everyday workflows:
  extstream install <GITHUB_URL | UUID> [--dry-run]  Install or preview (UUID must be registered)
  extstream list [--details]                        Show installed, pending and recorded local state
  extstream update [UUID] [--dry-run] [--wait-for-quota]  Deliver verified updates
  extstream check [UUID] [--wait-for-quota]          Check releases without downloading packages
  extstream status                                  Show scheduled-check health
  extstream mode UUID <notify | auto>               Choose notification or automatic updates
  extstream pause | resume                         Pause or resume scheduled checks
  extstream setup | refresh-companion | unsetup   Install, refresh or remove the GNOME companion
  extstream remove UUID                             Stop tracking; keep extension files

Use `extstream --help-all` for the full command list, diagnostics, recovery, import/export and verification.";

fn update_uuid(
    uuid: &OsStr,
    dry_run: bool,
    wait_for_quota: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let graphical = extstream::gnome::shell_version().is_ok();
    if wait_for_quota && !graphical {
        return Err("--wait-for-quota is not supported for offline UUID updates; use update UUID without it".into());
    }
    if graphical {
        update::update_sources(Some(uuid), dry_run, wait_for_quota)
    } else {
        install_source(uuid, true, dry_run)
    }
}

fn install_uuid(uuid: &OsStr, dry_run: bool) -> Result<(), Box<dyn std::error::Error>> {
    if extstream::gnome::shell_version().is_ok()
        && extstream::state::Registry::open_default()?
            .list()?
            .iter()
            .any(|source| source.uuid.as_str() == uuid.to_string_lossy().as_ref())
    {
        mutation::install_registered_uuid(uuid, dry_run)
    } else {
        install_source(uuid, false, dry_run)
    }
}

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if nix::unistd::geteuid().is_root()
        && !args.is_empty()
        && !matches!(
            args.as_slice(),
            [arg] if arg == "--help" || arg == "--help-all" || arg == "-h" || arg == "--version"
        )
    {
        eprintln!("Extstream must not run as root.");
        return ExitCode::FAILURE;
    }
    match args.as_slice() {
        [] => {
            println!("{SHORT_HELP}");
            ExitCode::SUCCESS
        }
        [arg] if arg == "list" => run(list_sources(false)),
        [command, option] if command == "list" && option == "--details" => run(list_sources(true)),
        [command, option] if command == "sources" && option == "--json" => {
            run(companion::sources_json())
        }
        [command, option] if command == "pending" && option == "--json" => {
            run(companion::pending_json())
        }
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
        [arg] if arg == "check" => run(check_sources(None, None, false)),
        [command, option] if command == "check" && option == "--wait-for-quota" => {
            run(check_sources(None, None, true))
        }
        [command, option, uuid] if command == "check" && option == "--from" => {
            run(check_sources(None, Some(uuid), false))
        }
        [command, option, uuid, wait]
            if command == "check" && option == "--from" && wait == "--wait-for-quota" =>
        {
            run(check_sources(None, Some(uuid), true))
        }
        [command, uuid] if command == "check" && uuid != "--wait-for-quota" => {
            run(check_sources(Some(uuid), None, false))
        }
        [command, uuid, wait] if command == "check" && wait == "--wait-for-quota" => {
            run(check_sources(Some(uuid), None, true))
        }
        [command, uuid, value] if command == "mode" && (value == "notify" || value == "auto") => {
            run(tracking::automatic_updates(uuid, value == "auto"))
        }
        [command, uuid, action, option]
            if command == "source-action" && option == "--preview-json" =>
        {
            run(companion::source_action_preview(uuid, action))
        }
        [command, uuid, action, option]
            if command == "source-action" && option == "--apply-json" =>
        {
            run(companion::apply_source_action(uuid, action))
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
        [arg] if arg == "setup" => run(companion_lifecycle::explicit_setup()),
        [arg] if arg == "resume" => run(setup::configure(setup::SetupMode::Resume)),
        [arg] if arg == "pause" => run(setup::pause(false)),
        [arg] if arg == "unsetup" => run(companion_lifecycle::explicit_unsetup()),
        [arg] if arg == "refresh-companion" => run(companion_lifecycle::refresh_only()),
        [command, uri] if command == "open-install-link" => {
            run(companion_lifecycle::open_install_link(uri))
        }
        [arg] if arg == "status" => run(setup::status()),
        [command, token] if command == "notification-update" => {
            run(notification::notification_update(token))
        }
        [command, uuid] if command == "catalog-status" => run(catalog_status(uuid)),
        [arg] if arg == "doctor" => run(doctor(None)),
        [command, uuid] if command == "doctor" => run(doctor(Some(uuid))),
        [command, uuid] if command == "remove" => run(remove_source(uuid, false)),
        [command, uuid, option] if command == "remove" && option == "--backup-moved" => {
            run(remove_source(uuid, true))
        }
        [command, uuid] if command == "adopt" => run(adopt_source(uuid)),
        [command, uuid] if command == "retrust" => run(tracking::retrust_source(uuid, false)),
        [command, uuid, option] if command == "retrust" && option == "--dry-run" => {
            run(tracking::retrust_source(uuid, true))
        }
        [command, url, option]
            if command == "install"
                && option == "--dry-run"
                && url
                    .to_str()
                    .is_some_and(|value| value.starts_with("https://")) =>
        {
            run(install_url(url, true))
        }
        [command, url, option, mode] if command == "install" && option == "--apply-json" => {
            run(companion::apply_install(url, mode))
        }
        [command, url, option]
            if command == "install"
                && option == "--preview-json"
                && url
                    .to_str()
                    .is_some_and(|value| value.starts_with("https://")) =>
        {
            run(companion::install_preview(url))
        }
        [command, url]
            if command == "install"
                && url
                    .to_str()
                    .is_some_and(|value| value.starts_with("https://")) =>
        {
            run(install_url(url, false))
        }
        [arg] if arg == "update" => run(update::update_sources(None, false, false)),
        [command, wait] if command == "update" && wait == "--wait-for-quota" => {
            run(update::update_sources(None, false, true))
        }
        [command, option, uuid] if command == "update" && option == "--from" => {
            run(update::update_sources_from(None, Some(uuid), false, false))
        }
        [command, option, uuid, dry]
            if command == "update" && option == "--from" && dry == "--dry-run" =>
        {
            run(update::update_sources_from(None, Some(uuid), true, false))
        }
        [command, option, uuid, wait]
            if command == "update" && option == "--from" && wait == "--wait-for-quota" =>
        {
            run(update::update_sources_from(None, Some(uuid), false, true))
        }
        [command, option, uuid, dry, wait]
            if command == "update"
                && option == "--from"
                && dry == "--dry-run"
                && wait == "--wait-for-quota" =>
        {
            run(update::update_sources_from(None, Some(uuid), true, true))
        }
        [command, option] if command == "update" && option == "--dry-run" => {
            run(update::update_sources(None, true, false))
        }
        [command, dry, wait]
            if command == "update" && dry == "--dry-run" && wait == "--wait-for-quota" =>
        {
            run(update::update_sources(None, true, true))
        }
        [command, wait, dry]
            if command == "update" && wait == "--wait-for-quota" && dry == "--dry-run" =>
        {
            run(update::update_sources(None, true, true))
        }
        [command, uuid, option] if command == "update" && option == "--dry-run" => {
            run(update_uuid(uuid, true, false))
        }
        [command, uuid, wait] if command == "update" && wait == "--wait-for-quota" => {
            run(update_uuid(uuid, false, true))
        }
        [command, uuid, dry, wait]
            if command == "update" && dry == "--dry-run" && wait == "--wait-for-quota" =>
        {
            run(update_uuid(uuid, true, true))
        }
        [command, uuid, wait, dry]
            if command == "update" && wait == "--wait-for-quota" && dry == "--dry-run" =>
        {
            run(update_uuid(uuid, true, true))
        }
        [command, uuid] if command == "update" => run(update_uuid(uuid, false, false)),
        [command, uuid, option] if command == "install" && option == "--dry-run" => {
            run(install_uuid(uuid, true))
        }
        [command, uuid] if command == "install" => run(install_uuid(uuid, false)),
        [command, uuid, option] if command == "rollback" && option == "--dry-run" => {
            run(rollback_source(uuid, true))
        }
        [command, uuid] if command == "rollback" => run(rollback_source(uuid, false)),
        [command, option] if command == "recover" && option == "--dry-run" => {
            run(recover_source(RecoveryMode::Inspect))
        }
        [command, option] if command == "recover" && option == "--abort" => {
            run(recover_source(RecoveryMode::Abort))
        }
        [command] if command == "recover" => run(recover_source(RecoveryMode::Resume)),
        [command, uuid, option] if command == "recover-delivery" && option == "--abort" => {
            run(update::abandon_delivery(uuid))
        }
        [command, url] if command == "add" => run(add_source(url, None)),
        [command, url, major] if command == "add" => run(add_source(url, Some(major))),
        [arg] if arg == "--version" => {
            println!("extstream {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        [arg] if arg == "--help" || arg == "-h" => {
            println!("{SHORT_HELP}");
            ExitCode::SUCCESS
        }
        [arg] if arg == "--help-all" => {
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
                    report_retry_deadline(&error);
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
            if let Some(cause) = error.downcast_ref::<github::DiscoveryError>() {
                report_retry_deadline(cause);
            }
            ExitCode::FAILURE
        }
    }
}

/// Local time is presentation only. Keep the quota logic independent of
/// the timezone and avoid a new dependency or unsafe libc conversion.
fn report_retry_deadline(error: &github::DiscoveryError) {
    if let Some(at) = error.retry_deadline()
        && unix_now().is_ok_and(|now| at > now)
    {
        eprintln!("Earliest suggested retry: {}.", local_deadline(at));
    }
}

const FOREGROUND_WAIT_BUDGET: Duration = Duration::from_secs(60 * 60);

fn wait_for_quota(deadline: u64, budget_end: Instant) -> bool {
    let monotonic_now = Instant::now();
    if monotonic_now >= budget_end {
        return false;
    }
    let Ok(now) = unix_now() else { return false };
    if deadline <= now {
        return false;
    }
    let remaining_budget = budget_end.saturating_duration_since(monotonic_now);
    let Some(wait) = quota_wait_duration(deadline, now, remaining_budget) else {
        eprintln!(
            "Quota reset is beyond the one-hour foreground wait budget; stop and continue later."
        );
        return false;
    };
    eprintln!("Waiting for the reported GitHub quota deadline; press Ctrl-C to stop.");
    let until = monotonic_now + wait;
    loop {
        let now = Instant::now();
        if now >= until || now >= budget_end {
            break;
        }
        std::thread::sleep(
            until
                .saturating_duration_since(now)
                .min(Duration::from_secs(1)),
        );
    }
    Instant::now() < budget_end
}

fn quota_wait_duration(deadline: u64, now: u64, remaining_budget: Duration) -> Option<Duration> {
    if remaining_budget.is_zero() {
        return None;
    }
    if deadline <= now {
        return None;
    }
    let wait = Duration::from_secs(deadline - now);
    (wait <= remaining_budget).then_some(wait)
}

fn foreground_quota_deadline(error: &github::DiscoveryError) -> Option<u64> {
    matches!(
        error,
        github::DiscoveryError::RateLimited { .. }
            | github::DiscoveryError::InsufficientQuota { .. }
    )
    .then(|| error.retry_deadline())
    .flatten()
}

fn local_deadline(at: u64) -> String {
    let output = std::process::Command::new("/usr/bin/timeout")
        .args(["--kill-after=1s", "2s", "/usr/bin/date"])
        .arg(format!("--date=@{at}"))
        .arg("+%Y-%m-%d %H:%M:%S %z")
        .env("LC_ALL", "C")
        .env_remove("EXTSTREAM_GITHUB_TOKEN")
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output();
    if let Ok(output) = output
        && output.status.success()
        && let Ok(value) = std::str::from_utf8(&output.stdout)
    {
        let value = value.trim_end_matches('\n');
        if value.len() == 25
            && value
                .bytes()
                .all(|b| b.is_ascii_digit() || matches!(b, b' ' | b':' | b'-' | b'+'))
        {
            return format!("{value} (local time)");
        }
    }
    format!("Unix timestamp {at} (local time unavailable)")
}

#[cfg(test)]
mod foreground_wait_tests {
    use super::*;

    #[test]
    fn foreground_wait_accepts_known_deadlines_within_budget_only() {
        let budget = Duration::from_secs(60 * 60);
        assert_eq!(
            quota_wait_duration(1_060, 1_000, budget),
            Some(Duration::from_secs(60))
        );
        assert_eq!(quota_wait_duration(1_000, 1_000, budget), None);
        assert_eq!(
            quota_wait_duration(1_061, 1_000, Duration::from_secs(60)),
            None
        );
        assert_eq!(quota_wait_duration(1_000, 1_000, Duration::ZERO), None);
        assert_eq!(quota_wait_duration(999, 1_000, Duration::ZERO), None);
    }

    #[test]
    fn expired_monotonic_budget_never_resumes_even_for_a_stale_deadline() {
        assert!(!wait_for_quota(0, Instant::now()));
        assert_eq!(
            quota_wait_duration(999, 1_000, Duration::from_secs(1)),
            None
        );
        assert_eq!(
            quota_wait_duration(1_000, 1_000, Duration::from_secs(1)),
            None
        );
    }

    #[test]
    fn only_server_quota_errors_can_request_a_foreground_wait() {
        assert_eq!(
            foreground_quota_deadline(&github::DiscoveryError::RateLimited {
                retry_at: Some(1234)
            }),
            Some(1234)
        );
        assert_eq!(
            foreground_quota_deadline(&github::DiscoveryError::RateLimited { retry_at: None }),
            None
        );
        assert_eq!(
            foreground_quota_deadline(&github::DiscoveryError::BudgetExhausted),
            None
        );
        assert_eq!(
            foreground_quota_deadline(&github::DiscoveryError::Http(503)),
            None
        );
    }
}

fn unix_now() -> Result<u64, std::time::SystemTimeError> {
    Ok(std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)?
        .as_secs())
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

fn staging_nonempty(path: &Path) -> io::Result<bool> {
    match std::fs::read_dir(path) {
        Ok(mut entries) => Ok(entries.next().transpose()?.is_some()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quota_deadline_is_distinct_from_other_failures() {
        let limited = github::DiscoveryError::RateLimited {
            retry_at: Some(1234),
        };
        assert_eq!(limited.retry_deadline(), Some(1234));
        let insufficient = github::DiscoveryError::InsufficientQuota {
            remaining: 2,
            required: 3,
            retry_at: None,
        };
        assert_eq!(insufficient.retry_deadline(), None);
        assert_eq!(
            github::DiscoveryError::BudgetExhausted.retry_deadline(),
            None
        );
        assert_eq!(github::DiscoveryError::Http(403).retry_deadline(), None);
    }

    #[test]
    fn deadline_display_includes_timezone_or_explicit_fallback() {
        let displayed = local_deadline(1_800_000_000);
        if displayed.ends_with(" (local time)") {
            let value = displayed.strip_suffix(" (local time)").unwrap();
            assert_eq!(value.len(), 25);
            assert!(matches!(value.as_bytes()[20], b'+' | b'-'));
        } else {
            assert_eq!(
                displayed,
                "Unix timestamp 1800000000 (local time unavailable)"
            );
        }
    }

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
    fn local_package_reader_refuses_special_files() {
        assert!(read_package(Path::new("/dev/zero")).is_err());
        assert!(read_package(Path::new("/dev/null")).is_err());
        assert!(read_package(Path::new("/")).is_err());
    }
}
