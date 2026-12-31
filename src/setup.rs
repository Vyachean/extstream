//! Register the existing periodic oneshot and an on-demand desktop action.
//! Refuse unknown files rather than overwrite user configuration.
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use extstream::gnome;

const APP: &str = gnome::UPDATE_APP;
const SERVICE: &str = "extstream-check.service";
const TIMER: &str = "extstream-check.timer";
const HANDLER: &str = include_str!("notification-handler.js");
// Exact pre-release predecessor; preserve custom handlers during migration.
const PREVIOUS_HANDLER: &str = include_str!("setup-templates/native-handler-before-ux.js");
// Immutable published v1.0.0 template, independent of future examples.
const LEGACY_SERVICE_V1: &str = include_str!("setup-templates/v1.0.0.service");

#[derive(Clone, Copy)]
pub(super) enum SetupMode {
    Resume,
    Migrate,
}

impl SetupMode {
    fn enable_timer(self) -> bool {
        matches!(self, Self::Resume)
    }
}

fn xdg(key: &str, fallback: &str) -> Result<PathBuf, Box<dyn std::error::Error>> {
    std::env::var_os(key)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(fallback))
        })
        .ok_or_else(|| "Missing absolute XDG directory".into())
}

// Use a stable executable path (e.g. Homebrew's bin symlink), not a Cellar
// version path. Restrict generated command paths to an unambiguous alphabet
// shared by systemd, D-Bus and desktop Exec parsers. Never invoke a shell.
fn command_path(path: &Path) -> Result<&str, Box<dyn std::error::Error>> {
    path.to_str()
        .filter(|value| {
            path.is_absolute()
                && !value.contains("//")
                && path.components().all(|component| {
                    matches!(
                        component,
                        std::path::Component::RootDir | std::path::Component::Normal(_)
                    )
                })
                && value
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'/' | b'.' | b'_' | b'-'))
        })
        .ok_or_else(|| "Setup requires a plain absolute command path (no spaces or escapes)".into())
}

fn stable_launcher(candidate: &Path, current: &Path) -> bool {
    command_path(candidate).is_ok()
        && !candidate
            .components()
            .any(|part| part.as_os_str() == "Cellar")
        && fs::canonicalize(candidate).is_ok_and(|resolved| resolved == current)
}

fn executable() -> Result<PathBuf, Box<dyn std::error::Error>> {
    let current = fs::canonicalize(std::env::current_exe()?)?;
    // A systemd unit launches the recorded absolute path, but the user
    // manager's PATH need not include that directory. argv[0] is only a
    // candidate: prove it resolves to the running binary before using it.
    if let Some(invoked) = std::env::args_os().next().map(PathBuf::from)
        && invoked != current
        && invoked.file_name().is_some_and(|name| name == "extstream")
        && stable_launcher(&invoked, &current)
    {
        return Ok(invoked);
    }
    if let Some(path) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&path) {
            let candidate = directory.join("extstream");
            if stable_launcher(&candidate, &current) {
                return Ok(candidate);
            }
        }
    }
    if current
        .components()
        .any(|part| part.as_os_str() == "Cellar")
    {
        return Err("Put the stable Homebrew bin directory on PATH before setup".into());
    }
    command_path(&current)?;
    Ok(current)
}

fn inspect(path: &Path, content: &[u8]) -> Result<bool, Box<dyn std::error::Error>> {
    let file = match OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let meta = file.metadata()?;
    if !meta.is_file()
        || meta.uid() != nix::unistd::geteuid().as_raw()
        || meta.mode() & 0o022 != 0
        || meta.nlink() != 1
        || meta.len() != content.len() as u64
    {
        return Err(format!("Existing setup file conflicts: {}", path.display()).into());
    }
    let mut bytes = Vec::new();
    file.take(content.len() as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes != content {
        return Err(format!("Existing setup file differs: {}", path.display()).into());
    }
    Ok(true)
}

/// Write a complete file outside the final name, sync, then publish.
/// Only the exact known previous shipped service may be replaced.
fn install_file(
    path: &Path,
    content: &[u8],
    previous: Option<&[u8]>,
) -> Result<(), Box<dyn std::error::Error>> {
    let replace = match inspect(path, content) {
        Ok(true) => return Ok(()),
        Ok(false) => false,
        Err(error) => {
            if let Some(previous) = previous
                && inspect(path, previous)?
            {
                true
            } else {
                return Err(error);
            }
        }
    };
    let parent = path.parent().ok_or("Missing setup file parent")?;
    let mut nonce = [0u8; 8];
    File::open("/dev/urandom")?.read_exact(&mut nonce)?;
    let temporary = parent.join(format!(
        ".extstream-setup-{:016x}",
        u64::from_ne_bytes(nonce)
    ));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temporary)?;
    let result = (|| -> Result<(), Box<dyn std::error::Error>> {
        file.write_all(content)?;
        file.sync_all()?;
        if replace {
            if !inspect(path, previous.ok_or("Missing old setup template")?)? {
                return Err("Previous setup file changed".into());
            }
            // Same-user concurrent writers are outside the trust model.
            fs::rename(&temporary, path)?;
        } else {
            nix::fcntl::renameat2(
                nix::fcntl::AT_FDCWD,
                &temporary,
                nix::fcntl::AT_FDCWD,
                path,
                nix::fcntl::RenameFlags::RENAME_NOREPLACE,
            )?;
        }
        File::open(parent)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

fn systemctl(args: &[&str]) -> Result<(), Box<dyn std::error::Error>> {
    let status = Command::new("/usr/bin/timeout")
        .args(["--kill-after=1s", "15s", "/usr/bin/systemctl", "--user"])
        .args(args)
        .env_remove("EXTSTREAM_GITHUB_TOKEN")
        .stdin(Stdio::null())
        .status()?;
    if !status.success() {
        return Err("Could not configure the systemd user timer".into());
    }
    Ok(())
}

// Do not reload the manager every half-hour on an already current setup.
// NeedDaemonReload also catches an interrupted migration after publication.
fn manager_current() -> bool {
    [SERVICE, TIMER].iter().all(|unit| {
        Command::new("/usr/bin/timeout")
            .args([
                "--kill-after=1s",
                "5s",
                "/usr/bin/systemctl",
                "--user",
                "show",
                "--property=NeedDaemonReload",
                "--value",
                unit,
            ])
            .env_remove("EXTSTREAM_GITHUB_TOKEN")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .is_ok_and(|output| output.status.success() && output.stdout == b"no\n")
    })
}

struct Integration {
    config: PathBuf,
    data: PathBuf,
    executable: PathBuf,
}

struct SetupFile {
    path: PathBuf,
    content: String,
    previous: Option<String>,
}

fn integration_paths() -> Result<Integration, Box<dyn std::error::Error>> {
    Ok(Integration {
        config: xdg("XDG_CONFIG_HOME", ".config")?,
        data: xdg("XDG_DATA_HOME", ".local/share")?,
        executable: executable()?,
    })
}

impl Integration {
    fn files(&self) -> Result<[SetupFile; 5], Box<dyn std::error::Error>> {
        let exe = command_path(&self.executable)?;
        let units = gnome::setup_path(&self.config, Path::new("systemd/user"))?;
        let apps = gnome::setup_path(&self.data, Path::new("applications"))?;
        let bus = gnome::setup_path(&self.data, Path::new("dbus-1/services"))?;
        let helper =
            gnome::setup_path(&self.data, Path::new("extstream-notifications"))?.join("handler.js");
        let handler = command_path(&helper)?;
        let service = format!(
            "[Unit]\nDescription=Check and deliver Extstream updates\n\n[Service]\nType=oneshot\nExecStart={exe} background-check\nTimeoutStartSec=25min\nNoNewPrivileges=yes\nUMask=0077\n"
        );
        let desktop = format!(
            "[Desktop Entry]\nType=Application\nName=Extstream\nExec=/usr/bin/gjs {handler} {exe}\nDBusActivatable=true\nNoDisplay=true\nIcon=software-update-available\n"
        );
        let activation =
            format!("[D-BUS Service]\nName={APP}\nExec=/usr/bin/gjs {handler} {exe}\n");
        let old_service =
            LEGACY_SERVICE_V1.replace("/home/linuxbrew/.linuxbrew/bin/extstream", exe);
        Ok([
            SetupFile {
                path: helper,
                content: HANDLER.into(),
                previous: Some(PREVIOUS_HANDLER.into()),
            },
            SetupFile {
                path: apps.join(format!("{APP}.desktop")),
                content: desktop,
                previous: None,
            },
            SetupFile {
                path: bus.join(format!("{APP}.service")),
                content: activation,
                previous: None,
            },
            SetupFile {
                path: units.join(SERVICE),
                content: service,
                previous: Some(old_service),
            },
            SetupFile {
                path: units.join(TIMER),
                content: include_str!("../contrib/systemd/extstream-check.timer").into(),
                previous: None,
            },
        ])
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Scheduling {
    Missing,
    Incomplete,
    Paused,
    Running,
}

impl std::fmt::Display for Scheduling {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Missing => "not configured (manual updates only)",
            Self::Incomplete => "integration incomplete or outdated",
            Self::Paused => "paused or not enabled persistently",
            Self::Running => {
                "configured; timer enabled and active, notification handler registered"
            }
        })
    }
}

// A read-only observation of the manager, not a claim that a future check
// or desktop notification has succeeded.
fn timer_state(command: &str) -> Result<String, Box<dyn std::error::Error>> {
    let output = Command::new("/usr/bin/timeout")
        .args([
            "--kill-after=1s",
            "5s",
            "/usr/bin/systemctl",
            "--user",
            command,
            TIMER,
        ])
        .env_remove("EXTSTREAM_GITHUB_TOKEN")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    let state = std::str::from_utf8(&output.stdout)?.trim();
    match (command, state, output.status.success()) {
        ("is-enabled", "enabled" | "enabled-runtime", true)
        | ("is-enabled", "disabled" | "masked" | "masked-runtime", false)
        | ("is-active", "active", true)
        | ("is-active", "inactive" | "failed", false) => Ok(state.to_owned()),
        _ => Err("Cannot establish systemd timer state".into()),
    }
}

pub(super) fn scheduling() -> Result<Scheduling, Box<dyn std::error::Error>> {
    scheduling_with_details(false)
}

fn scheduling_with_details(details: bool) -> Result<Scheduling, Box<dyn std::error::Error>> {
    if gnome::graphical_major()? != 51 {
        return Err("Scheduling status requires GNOME 51 Wayland".into());
    }
    let integration = integration_paths()?;
    gnome::check_setup_config(&integration.config, false)?;
    let files = integration.files()?;
    let mut current = 0;
    let mut previous = 0;
    for file in &files {
        match inspect(&file.path, file.content.as_bytes()) {
            Ok(true) => current += 1,
            Ok(false) => {}
            Err(error) => {
                if file
                    .previous
                    .as_deref()
                    .is_some_and(|old| inspect(&file.path, old.as_bytes()).is_ok_and(|known| known))
                {
                    previous += 1;
                } else {
                    return Err(error);
                }
            }
        }
    }
    if current + previous == 0 {
        return Ok(Scheduling::Missing);
    }
    if current != files.len()
        || !manager_current()
        || gnome::check_setup_config(&integration.config, true).is_err()
        || gnome::notification_handler_available().is_err()
    {
        return Ok(Scheduling::Incomplete);
    }
    let enabled = timer_state("is-enabled")?;
    let active = timer_state("is-active")?;
    if details {
        println!("Update timer: {enabled}; {active}.");
    }
    if enabled.starts_with("masked") {
        return Err("Update timer is masked; inspect the user configuration".into());
    }
    Ok(if enabled == "enabled" && active == "active" {
        Scheduling::Running
    } else {
        Scheduling::Paused
    })
}

/// Offer explicit setup/resume only when necessary. An optional integration
/// failure must not erase the preceding successful installation outcome.
pub(super) fn offer_updates() {
    if let Err(error) = offer_updates_inner() {
        eprintln!("Update scheduling could not be confirmed: {error}");
        eprintln!("Inspect extstream status; use extstream setup after resolving the issue.");
    }
}

fn offer_updates_inner() -> Result<(), Box<dyn std::error::Error>> {
    let status = scheduling()?;
    if status == Scheduling::Running {
        println!("Scheduled updates: enabled (periodic checks and notifications configured).");
        return Ok(());
    }
    if status != Scheduling::Missing {
        println!("Scheduled updates: {status}.");
    }
    let question = match status {
        Scheduling::Missing => {
            "Enable periodic update checks and notifications for tracked extensions? [y/N] "
        }
        Scheduling::Incomplete => "Repair integration and enable scheduled updates? [y/N] ",
        Scheduling::Paused => "Enable or resume scheduled updates? [y/N] ",
        Scheduling::Running => unreachable!(),
    };
    let approved = match super::prompt(question) {
        Ok(answer) => answer.eq_ignore_ascii_case("y"),
        Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => false,
        Err(error) => return Err(error.into()),
    };
    if !approved {
        if status == Scheduling::Missing {
            println!("Scheduling unchanged; manual updates only.");
        } else {
            println!("Scheduling unchanged; automatic checks are not confirmed enabled.");
        }
        return Ok(());
    }
    println!("Configuring periodic updates...");
    configure_reported(SetupMode::Resume, false)
}

pub(super) fn status() -> Result<(), Box<dyn std::error::Error>> {
    let schedule = scheduling_with_details(true);
    match &schedule {
        Ok(status) => println!("Scheduled updates: {status}."),
        Err(error) => println!("Scheduled updates: unknown ({error})."),
    }
    let registry = extstream::state::Registry::open_default()?;
    let snapshot = registry.snapshot()?;
    let history = registry.background_snapshot()?;
    let now = super::unix_now()?;
    if let Some(deadline) = history.retry_deadline(now) {
        println!(
            "Checks deferred for about {} more minute(s), until {}.",
            (deadline - now).div_ceil(60),
            super::local_deadline(deadline)
        );
    }
    if let Some(problem) = history.shared_problem() {
        println!("Last unresolved shared problem: {problem}.");
    }
    if registry.pending_intent()?.is_some() {
        println!("Pending transaction; inspect recover --dry-run.");
    }
    if snapshot.sources().is_empty() {
        println!("No registered sources.");
    }
    for source in snapshot.sources() {
        println!("{}", source.uuid);
        match history.last_check(source)? {
            Some((at, outcome)) if at <= now => {
                let age = (now - at) / 60;
                match outcome {
                    Some(outcome) => {
                        println!("  Last recorded check: {age} minute(s) ago; {outcome}.")
                    }
                    None => {
                        println!("  Last recorded check: {age} minute(s) ago; outcome unknown.")
                    }
                }
            }
            _ => println!("  Last recorded check: unknown for this baseline."),
        }
        if let Some(problem) = history.source_problem(source)? {
            println!("  Last unresolved source problem: {problem}.");
        }
        if let Some(record) = snapshot.pending_delivery(&source.uuid) {
            println!(
                "  Recorded delivery {:?}; inspect doctor to establish current state.",
                record.target.release_tag
            );
        }
    }
    println!("Local observations only. No GitHub requests or configuration changes.");
    schedule.map(|_| ())
}

/// Recognize an exact current or frozen predecessor template, never a
/// custom file, link or partial write. Absence is safe for interrupted cleanup.
fn recognized(file: &SetupFile) -> Result<bool, Box<dyn std::error::Error>> {
    match inspect(&file.path, file.content.as_bytes()) {
        Ok(present) => Ok(present),
        Err(error) => {
            if file
                .previous
                .as_deref()
                .is_some_and(|old| inspect(&file.path, old.as_bytes()).is_ok_and(|present| present))
            {
                Ok(true)
            } else {
                Err(error)
            }
        }
    }
}

struct UnitObservation {
    present: bool,
    idle: bool,
}

fn observe_unit(
    file: &SetupFile,
    unit: &str,
) -> Result<UnitObservation, Box<dyn std::error::Error>> {
    let output = Command::new("/usr/bin/timeout")
        .args([
            "--kill-after=1s",
            "5s",
            "/usr/bin/systemctl",
            "--user",
            "show",
            "--property=LoadState",
            "--property=ActiveState",
            "--property=FragmentPath",
            unit,
        ])
        .env_remove("EXTSTREAM_GITHUB_TOKEN")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()?;
    let text = std::str::from_utf8(&output.stdout)?;
    let mut load = None;
    let mut active = None;
    let mut fragment = None;
    for line in text.lines() {
        let (key, value) = line.split_once('=').ok_or("Invalid systemd observation")?;
        match key {
            "LoadState" if load.is_none() => load = Some(value),
            "ActiveState" if active.is_none() => active = Some(value),
            "FragmentPath" if fragment.is_none() => fragment = Some(value),
            _ => return Err("Unexpected systemd unit observation".into()),
        }
    }
    let idle = matches!(active, Some("inactive" | "failed"));
    let present = recognized(file)?;
    if present {
        if !output.status.success() || load != Some("loaded") || fragment != file.path.to_str() {
            return Err(format!("Cannot confirm ownership of loaded unit {unit}").into());
        }
    } else if load != Some("not-found") || fragment != Some("") || !idle {
        return Err(
            format!("Unexpected remaining or active unit {unit}; inspect configuration").into(),
        );
    }
    Ok(UnitObservation { present, idle })
}

fn removal_preflight(
    integration: &Integration,
) -> Result<[SetupFile; 5], Box<dyn std::error::Error>> {
    gnome::check_setup_config(&integration.config, false)?;
    let files = integration.files()?;
    for file in &files {
        recognized(file)?;
    }
    Ok(files)
}

fn pause_owned_timer(
    integration: &Integration,
    files: &[SetupFile; 5],
) -> Result<(), Box<dyn std::error::Error>> {
    // A stale loaded fragment after a partial cleanup must not be mistaken
    // for a competing unit. Only reload after every managed file is checked.
    systemctl(&["daemon-reload"])?;
    gnome::check_setup_config(&integration.config, false)?;
    observe_unit(&files[3], SERVICE)?;
    let timer = observe_unit(&files[4], TIMER)?;
    if timer.present {
        systemctl(&["disable", "--now", TIMER])?;
        if timer_state("is-enabled")? != "disabled" || timer_state("is-active")? != "inactive" {
            return Err("Timer pause could not be confirmed; inspect extstream status".into());
        }
    }
    println!("Scheduled checks paused; existing deliveries and permissions preserved.");
    Ok(())
}

/// Pause only future timer work, never stop an in-flight service or revoke
/// source permission. Unsetup additionally requires idle service/handler.
pub(super) fn pause(remove: bool) -> Result<(), Box<dyn std::error::Error>> {
    if gnome::graphical_major()? != 51 {
        return Err("Integration management requires GNOME 51 Wayland".into());
    }
    let integration = integration_paths()?;
    removal_preflight(&integration)?;
    let registry = extstream::state::Registry::open_default_write()?;
    let session = registry.background()?;
    pause_locked(&session, remove)
}

/// Pause, and optionally remove, scheduling while the caller holds the lock.
pub(super) fn pause_locked(
    _session: &extstream::state::BackgroundSession<'_>,
    remove: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let integration = integration_paths()?;
    let files = removal_preflight(&integration)?;
    pause_owned_timer(&integration, &files)?;
    if !remove {
        println!("Resume with extstream resume; any already running check may finish.");
        return Ok(());
    }
    if !observe_unit(&files[3], SERVICE)?.idle || gnome::notification_handler_active()? {
        return Err("Timer paused, but a service or notification handler is still active. Retry unsetup after it exits; no integration files removed.".into());
    }
    // The lock excludes production background checks, setup migration and
    // notification-update children. Recheck every file immediately before
    // deletion; retain directories, drop-ins, and all registry/package data.
    let files = removal_preflight(&integration)?;
    for index in [4, 3, 2, 1, 0] {
        let file = &files[index];
        if recognized(file)? {
            fs::remove_file(&file.path)?;
            File::open(file.path.parent().ok_or("Missing integration parent")?)?.sync_all()?;
        }
    }
    systemctl(&["daemon-reload"])?;
    gnome::reload_notification_bus()?;
    observe_unit(&files[3], SERVICE)?;
    observe_unit(&files[4], TIMER)?;
    if gnome::notification_handler_registered()? || gnome::notification_handler_active()? {
        return Err("Owned files removed, but notification registration remains; inspect the user D-Bus configuration.".into());
    }
    println!(
        "Scheduling integration removed. Extension files, registry, permissions, pending deliveries and custom drop-ins preserved."
    );
    Ok(())
}

/// Refresh an existing integration only, in a supported graphical session.
/// Never create scheduling for users who have not configured it, and never
/// make manual delivery depend on an unrelated custom setup.
pub(super) fn migrate_if_configured(_session: &extstream::state::BackgroundSession<'_>) {
    if let Err(error) = migrate_existing() {
        eprintln!("Existing update integration not migrated: {error}");
    }
}

/// Establish or remove the exact user-owned graphical-login refresh hook.
/// The hook is independently owned from systemd scheduling and never changes
/// timer state.
pub(super) fn companion_login_hook(install: bool) -> Result<(), Box<dyn std::error::Error>> {
    let (path, content) = companion_login_hook_file()?;
    if install {
        let config = path
            .parent()
            .and_then(Path::parent)
            .ok_or("Missing autostart configuration parent")?;
        gnome::setup_directory(config, Path::new("autostart"))?;
        install_file(&path, content.as_bytes(), None)?;
    } else if inspect(&path, content.as_bytes())? {
        fs::remove_file(&path)?;
        File::open(path.parent().ok_or("Missing autostart parent")?)?.sync_all()?;
    }
    Ok(())
}

pub(super) fn companion_login_hook_preflight() -> Result<(), Box<dyn std::error::Error>> {
    let (path, content) = companion_login_hook_file()?;
    let _ = inspect(&path, content.as_bytes())?;
    Ok(())
}

/// Install the owned per-user GIO scheme handler from the same stable launcher
/// accepted by the login hook. It does not change the user's default handler.
pub(super) fn install_link_handler(install: bool) -> Result<(), Box<dyn std::error::Error>> {
    let (path, applications, content) = install_link_handler_file()?;
    let mut changed = false;
    if install {
        gnome::setup_directory(
            applications.parent().ok_or("Missing data parent")?,
            Path::new("applications"),
        )?;
        changed = !inspect(&path, content.as_bytes())?;
        install_file(&path, content.as_bytes(), None)?;
    } else if inspect(&path, content.as_bytes())? {
        fs::remove_file(&path)?;
        File::open(&applications)?.sync_all()?;
        changed = true;
    }
    if let Err(error) = update_user_mime_cache(&applications, &path, changed) {
        eprintln!(
            "Install-link integration degraded: GIO's per-user MIME cache could not be refreshed: {error}. Install desktop-file-utils (update-desktop-database) or repair its trusted /usr/bin installation, then run extstream refresh-companion."
        );
    }
    Ok(())
}

fn update_user_mime_cache(
    applications: &Path,
    handler: &Path,
    changed: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let cache = applications.join("mimeinfo.cache");
    inspect_user_mime_cache(&cache)?;
    if !changed && !handler.exists() && !cache.exists() {
        return Ok(());
    }
    update_user_mime_cache_with(
        applications,
        handler,
        changed,
        trusted_desktop_database_updater()?,
    )
}

fn inspect_user_mime_cache(cache: &Path) -> Result<(), Box<dyn std::error::Error>> {
    match fs::symlink_metadata(cache) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error.into()),
        Ok(metadata)
            if metadata.is_file()
                && !metadata.file_type().is_symlink()
                && metadata.uid() == nix::unistd::geteuid().as_raw()
                && metadata.mode() & 0o022 == 0
                && metadata.nlink() == 1 =>
        {
            Ok(())
        }
        Ok(_) => Err(format!(
            "existing MIME cache is not a private regular user file: {}",
            cache.display()
        )
        .into()),
    }
}

fn update_user_mime_cache_with(
    applications: &Path,
    handler: &Path,
    changed: bool,
    updater: PathBuf,
) -> Result<(), Box<dyn std::error::Error>> {
    let cache = applications.join("mimeinfo.cache");
    let expected_entry = handler.file_name().ok_or("handler has no filename")?;
    let expected_entry = expected_entry.to_string_lossy();
    let present = mime_cache_contains_handler(&cache, &expected_entry)?;
    if !changed && present == handler.exists() {
        return Ok(());
    }
    let mut child = Command::new(updater)
        .arg(applications)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
        if let Some(status) = child.try_wait()? {
            if status.success() {
                inspect_user_mime_cache(&cache)?;
                let present_after = mime_cache_contains_handler(&cache, &expected_entry)?;
                if present_after != handler.exists() {
                    return Err("update-desktop-database completed without the expected Extstream MIME mapping".into());
                }
                return Ok(());
            }
            return Err(format!("update-desktop-database exited with {status}").into());
        }
        if std::time::Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Err("update-desktop-database exceeded its 5 second limit".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(25));
    }
}

fn mime_cache_contains_handler(
    cache: &Path,
    expected_entry: &str,
) -> Result<bool, Box<dyn std::error::Error>> {
    let file = match File::open(cache) {
        Ok(file) => file,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(false),
        Err(error) => return Err(error.into()),
    };
    let mut bytes = Vec::with_capacity(16 * 1024);
    file.take(1024 * 1024 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > 1024 * 1024 {
        return Err("MIME cache exceeds the 1 MiB inspection limit".into());
    }
    let contents = std::str::from_utf8(&bytes).map_err(|_| "MIME cache is not UTF-8")?;
    let mut in_cache = false;
    for line in contents.lines() {
        let line = line.trim();
        if line.starts_with('[') && line.ends_with(']') {
            in_cache = line == "[MIME Cache]";
            continue;
        }
        if !in_cache {
            continue;
        }
        if let Some((mime, entries)) = line.split_once('=')
            && mime == "x-scheme-handler/extstream"
        {
            return Ok(entries.split(';').any(|entry| entry == expected_entry));
        }
    }
    Ok(false)
}

fn trusted_desktop_database_updater() -> Result<PathBuf, Box<dyn std::error::Error>> {
    trusted_desktop_database_updater_at(Path::new("/"), 0)
}

fn trusted_desktop_database_updater_at(
    root: &Path,
    expected_owner: u32,
) -> Result<PathBuf, Box<dyn std::error::Error>> {
    for relative in [Path::new("."), Path::new("usr"), Path::new("usr/bin")] {
        let directory = root.join(relative);
        let metadata = fs::symlink_metadata(&directory)?;
        if !metadata.is_dir()
            || metadata.file_type().is_symlink()
            || metadata.uid() != expected_owner
            || metadata.mode() & 0o022 != 0
        {
            return Err(format!("unsafe trusted system directory {}", directory.display()).into());
        }
    }
    let path = root.join("usr/bin/update-desktop-database");
    let metadata = fs::symlink_metadata(&path)
        .map_err(|_| "Install desktop-file-utils to provide /usr/bin/update-desktop-database")?;
    if !metadata.is_file()
        || metadata.file_type().is_symlink()
        || metadata.uid() != expected_owner
        || metadata.mode() & 0o022 != 0
        || metadata.mode() & 0o111 == 0
    {
        return Err("update-desktop-database has unsafe ownership, type, or permissions".into());
    }
    if root == Path::new("/") {
        Ok(PathBuf::from("/usr/bin/update-desktop-database"))
    } else {
        Ok(path)
    }
}

pub(super) fn install_link_handler_preflight() -> Result<(), Box<dyn std::error::Error>> {
    let (path, _, content) = install_link_handler_file()?;
    let _ = inspect(&path, content.as_bytes())?;
    Ok(())
}

fn install_link_handler_file() -> Result<(PathBuf, PathBuf, String), Box<dyn std::error::Error>> {
    let data = xdg("XDG_DATA_HOME", ".local/share")?;
    let canonical = fs::canonicalize(std::env::current_exe()?)?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let launcher = extstream::companion_location::login_launcher(&canonical, home.as_deref())?;
    let launcher = command_path(&launcher)?;
    let applications = gnome::setup_path(&data, Path::new("applications"))?;
    let path = applications.join("extstream-install-link.desktop");
    let content = install_link_handler_content(launcher)?;
    Ok((path, applications, content))
}

fn install_link_handler_content(executable: &str) -> Result<String, Box<dyn std::error::Error>> {
    command_path(Path::new(executable))?;
    Ok(format!(
        "[Desktop Entry]\nType=Application\nName=Extstream\nExec={executable} open-install-link %u\nTryExec={executable}\nNoDisplay=true\nTerminal=false\nMimeType=x-scheme-handler/extstream;\n"
    ))
}

fn companion_login_hook_file() -> Result<(PathBuf, String), Box<dyn std::error::Error>> {
    let config = xdg("XDG_CONFIG_HOME", ".config")?;
    gnome::check_setup_config(&config, false)?;
    let canonical = fs::canonicalize(std::env::current_exe()?)?;
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let launcher = extstream::companion_location::login_launcher(&canonical, home.as_deref())?;
    let executable = command_path(&launcher)?;
    let path = gnome::setup_path(&config, Path::new("autostart"))?
        .join("extstream-companion-refresh.desktop");
    let content = login_hook_content(executable)?;
    Ok((path, content))
}

fn login_hook_content(executable: &str) -> Result<String, Box<dyn std::error::Error>> {
    // Keep this validation at the formatter boundary too: Desktop Entry Exec
    // is parsed as argv, not by a shell, and the stable launcher must remain a
    // single plain absolute executable token.
    command_path(Path::new(executable))?;
    Ok(format!(
        "[Desktop Entry]\nType=Application\nName=Extstream companion refresh\nExec=/usr/bin/timeout --kill-after=2s 30s {executable} refresh-companion\nTryExec=/usr/bin/timeout\nOnlyShowIn=GNOME;GNOME-Classic;\nNoDisplay=true\nX-GNOME-Autostart-enabled=true\n"
    ))
}

fn migrate_existing() -> Result<(), Box<dyn std::error::Error>> {
    let units = xdg("XDG_CONFIG_HOME", ".config")?.join("systemd/user");
    let mut exists = false;
    for name in [SERVICE, TIMER] {
        match fs::symlink_metadata(units.join(name)) {
            Ok(_) => exists = true,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
    }
    if !exists {
        return Ok(());
    }
    configure_inner(SetupMode::Migrate)
}

/// Explicitly approved setup enables or resumes the timer.
/// Migration never enables or starts a timer.
pub(super) fn configure(mode: SetupMode) -> Result<(), Box<dyn std::error::Error>> {
    configure_reported(mode, true)
}

fn configure_reported(mode: SetupMode, details: bool) -> Result<(), Box<dyn std::error::Error>> {
    let result = configure_approved(mode, details);
    if result.is_err() {
        report_configure_failure();
    }
    result
}

/// Explain a failed scheduling setup using the observed state, never a guess.
pub(super) fn report_configure_failure() {
    eprintln!("Update scheduling setup did not complete.");
    match scheduling() {
        Ok(status) => eprintln!("Observed scheduled updates: {status}."),
        Err(_) => eprintln!("Scheduled update state could not be established."),
    }
    eprintln!("Inspect extstream status; resolve the reported issue before resuming.");
}

/// Read-only explicit-setup preflight: GNOME 51, trusted configuration and no
/// competing or customized scheduling files. It never writes.
pub(super) fn scheduling_preflight() -> Result<(), Box<dyn std::error::Error>> {
    if gnome::graphical_major()? != 51 {
        return Err("Update scheduling currently requires GNOME 51 Wayland".into());
    }
    let integration = integration_paths()?;
    gnome::check_setup_config(&integration.config, false)?;
    scheduling().map(|_| ())
}

/// Read-only scheduling-removal check for explicit unsetup. It refuses a
/// competing or customized integration before any companion recovery can run.
pub(super) fn removal_check() -> Result<(), Box<dyn std::error::Error>> {
    if gnome::graphical_major()? != 51 {
        return Err("Integration management requires GNOME 51 Wayland".into());
    }
    let integration = integration_paths()?;
    removal_preflight(&integration).map(|_| ())
}

fn configure_approved(mode: SetupMode, details: bool) -> Result<(), Box<dyn std::error::Error>> {
    if gnome::graphical_major()? != 51 {
        return Err("Update scheduling currently requires GNOME 51 Wayland".into());
    }
    let integration = integration_paths()?;
    gnome::check_setup_config(&integration.config, false)?;
    let registry = extstream::state::Registry::open_default_write()?;
    let session = registry.background()?;
    configure_locked(&session, mode, details)
}

/// Configure scheduling while the caller holds the background lock. Explicit
/// companion setup shares this lock so both changes are serialized together.
pub(super) fn configure_locked(
    _session: &extstream::state::BackgroundSession<'_>,
    mode: SetupMode,
    details: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    configure_inner(mode)?;
    let observed = scheduling_with_details(details)?;
    if mode.enable_timer() && observed != Scheduling::Running {
        return Err("Scheduling not confirmed active and enabled".into());
    }
    if !details && observed == Scheduling::Running {
        println!("Scheduled updates: enabled (periodic checks and notifications configured).");
    } else {
        println!("Scheduled updates: {observed}.");
        if mode.enable_timer() {
            println!("Periodic updates configured.");
        }
    }
    Ok(())
}

fn configure_inner(mode: SetupMode) -> Result<(), Box<dyn std::error::Error>> {
    // Migration is best-effort outside a supported graphical session.
    // Check the session before any integration writes.
    match gnome::graphical_major() {
        Ok(51) => {}
        _ if matches!(mode, SetupMode::Migrate) => return Ok(()),
        Ok(_) => return Err("Update scheduling currently requires GNOME 51 Wayland".into()),
        Err(error) => return Err(error.into()),
    }
    for path in ["/usr/bin/gjs", "/usr/bin/gdbus", "/usr/bin/systemctl"] {
        if !Path::new(path).is_file() {
            return Err(format!("Required GNOME host executable missing: {path}").into());
        }
    }
    let integration = integration_paths()?;
    gnome::check_setup_config(&integration.config, false)?;
    for (base, relative) in [
        (&integration.config, "systemd/user"),
        (&integration.data, "applications"),
        (&integration.data, "dbus-1/services"),
        (&integration.data, "extstream-notifications"),
    ] {
        gnome::setup_directory(base, Path::new(relative))?;
    }
    let files = integration.files()?;
    let config = &integration.config;
    let mut changed = false;
    for file in &files {
        match inspect(&file.path, file.content.as_bytes()) {
            Ok(true) => {}
            Ok(false) => changed = true,
            Err(error) => {
                if !file.previous.as_deref().is_some_and(|previous| {
                    inspect(&file.path, previous.as_bytes()).is_ok_and(|known| known)
                }) {
                    return Err(error);
                }
                changed = true;
            }
        }
    }
    if matches!(mode, SetupMode::Migrate)
        && !changed
        && manager_current()
        && gnome::check_setup_config(config, true).is_ok()
        && gnome::notification_handler_available().is_ok()
    {
        return Ok(());
    }
    for file in &files {
        install_file(
            &file.path,
            file.content.as_bytes(),
            file.previous.as_deref().map(str::as_bytes),
        )?;
    }
    gnome::check_setup_config(config, false)?;
    systemctl(&["daemon-reload"])?;
    gnome::check_setup_config(config, true)?;
    gnome::reload_notification_registration()?;
    if mode.enable_timer() {
        systemctl(&["--quiet", "enable", "--now", TIMER])?;
    } else {
        println!(
            "Periodic update integration configured; timer enablement and start state unchanged."
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_migrates_only_known_files_and_never_overwrites_custom_content() {
        use std::os::unix::fs::DirBuilderExt;

        let root =
            std::env::temp_dir().join(format!("extstream-setup-test-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let file = root.join("extstream-check.service");
        let old = LEGACY_SERVICE_V1.as_bytes();
        let new = b"new known service";
        install_file(&file, old, None).unwrap();
        install_file(&file, new, Some(old)).unwrap();
        assert_eq!(fs::read(&file).unwrap(), new);
        install_file(&file, new, Some(old)).unwrap();
        fs::write(&file, b"custom user service").unwrap();
        assert!(install_file(&file, new, Some(old)).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"custom user service");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        let handler = root.join("handler.js");
        install_file(&handler, PREVIOUS_HANDLER.as_bytes(), None).unwrap();
        install_file(
            &handler,
            HANDLER.as_bytes(),
            Some(PREVIOUS_HANDLER.as_bytes()),
        )
        .unwrap();
        assert_eq!(fs::read(&handler).unwrap(), HANDLER.as_bytes());
        fs::write(&handler, b"custom handler").unwrap();
        assert!(
            install_file(
                &handler,
                HANDLER.as_bytes(),
                Some(PREVIOUS_HANDLER.as_bytes())
            )
            .is_err()
        );
        assert_eq!(fs::read(&handler).unwrap(), b"custom handler");
    }

    #[test]
    fn migration_never_enables_or_resumes_timer() {
        assert!(!SetupMode::Migrate.enable_timer());
        assert!(SetupMode::Resume.enable_timer());
    }

    #[test]
    fn command_paths_are_unambiguous() {
        assert!(command_path(Path::new("/home/user/.local/bin/extstream")).is_ok());
        for path in [
            "relative",
            "/tmp/a b",
            "/tmp/a%h",
            "/tmp/a\nb",
            "/tmp/a;cmd",
        ] {
            assert!(command_path(Path::new(path)).is_err());
        }
    }

    #[test]
    fn install_link_handler_is_single_uri_non_default_and_terminal_free() {
        let content = install_link_handler_content("/home/user/.local/bin/extstream").unwrap();
        assert!(content.contains("Exec=/home/user/.local/bin/extstream open-install-link %u\n"));
        assert!(content.contains("MimeType=x-scheme-handler/extstream;\n"));
        assert!(content.contains("Terminal=false\n"));
        assert!(!content.contains("%U"));
        assert!(!content.contains("Default"));
        for launcher in [
            "relative/extstream",
            "/tmp/extstream;sh",
            "/tmp/extstream %u",
        ] {
            assert!(install_link_handler_content(launcher).is_err());
        }
    }

    #[test]
    fn owned_mime_cache_refresh_is_scoped_and_skips_only_fresh_unchanged_state() {
        use std::os::unix::fs::PermissionsExt;
        let root =
            std::env::temp_dir().join(format!("extstream-mime-cache-{}", std::process::id()));
        let applications = root.join("applications");
        fs::create_dir_all(&applications).unwrap();
        let handler = applications.join("extstream-install-link.desktop");
        let unrelated = applications.join("other.desktop");
        fs::write(&handler, b"owned").unwrap();
        fs::write(&unrelated, b"unrelated").unwrap();
        let command = root.join("updater");
        let log = root.join("argv");
        fs::write(
            &command,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$1\" >> '{}'\nif [ -e \"$1/extstream-install-link.desktop\" ]; then printf '[MIME Cache]\\nx-scheme-handler/extstream=extstream-install-link.desktop;\\napplication/x-other=other.desktop;\\n' > \"$1/mimeinfo.cache\"; else printf '[MIME Cache]\\napplication/x-other=other.desktop;\\n' > \"$1/mimeinfo.cache\"; fi\n",
                log.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&command, fs::Permissions::from_mode(0o700)).unwrap();
        update_user_mime_cache_with(&applications, &handler, true, command.clone()).unwrap();
        assert!(
            fs::read_to_string(applications.join("mimeinfo.cache"))
                .unwrap()
                .contains("application/x-other=other.desktop;"),
            "unrelated GIO cache associations must be retained by the updater"
        );
        assert_eq!(
            fs::read_to_string(&log).unwrap().trim(),
            applications.to_string_lossy()
        );
        assert_eq!(fs::read(&unrelated).unwrap(), b"unrelated");
        let before = fs::read(&log).unwrap();
        update_user_mime_cache_with(&applications, &handler, false, command.clone()).unwrap();
        assert_eq!(
            fs::read(&log).unwrap(),
            before,
            "healthy unchanged cache must not rebuild"
        );
        fs::write(applications.join("mimeinfo.cache"), b"stale").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        fs::write(&handler, b"owned").unwrap();
        update_user_mime_cache_with(&applications, &handler, false, command.clone()).unwrap();
        assert!(
            fs::read(&log).unwrap().len() > before.len(),
            "stale cache must rebuild even for identical desktop bytes"
        );
        let after_stale = fs::read(&log).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        fs::write(
            applications.join("mimeinfo.cache"),
            b"[MIME Cache]\nx-scheme-handler/extstream=other.desktop;\n",
        )
        .unwrap();
        update_user_mime_cache_with(&applications, &handler, false, command.clone()).unwrap();
        assert!(
            fs::read(&log).unwrap().len() > after_stale.len(),
            "newer cache without the owned mapping must rebuild"
        );
        fs::remove_file(&handler).unwrap();
        fs::remove_file(applications.join("mimeinfo.cache")).unwrap();
        let before_absent_unsetup = fs::read(&log).unwrap();
        update_user_mime_cache_with(&applications, &handler, false, command.clone()).unwrap();
        assert_eq!(
            fs::read(&log).unwrap(),
            before_absent_unsetup,
            "unsetup with no handler or cache must not invoke updater"
        );
        assert_eq!(fs::read(&unrelated).unwrap(), b"unrelated");
        assert!(!applications.join("extstream-install-link.desktop").exists());
        let failed = root.join("failed-updater");
        fs::write(&failed, "#!/bin/sh\nexit 9\n").unwrap();
        fs::set_permissions(&failed, fs::Permissions::from_mode(0o700)).unwrap();
        assert!(update_user_mime_cache_with(&applications, &handler, true, failed).is_err());
        assert!(
            update_user_mime_cache_with(
                &applications,
                &handler,
                true,
                root.join("missing-updater")
            )
            .is_err()
        );
        let shared = root.join("shared-cache");
        fs::write(&shared, b"preserve shared").unwrap();
        let cache = applications.join("mimeinfo.cache");
        let replacing_updater = root.join("replacing-updater");
        fs::write(
            &replacing_updater,
            format!(
                "#!/bin/sh\nrm -f -- \"$1/mimeinfo.cache\"\nln -s '{}' \"$1/mimeinfo.cache\"\n",
                shared.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&replacing_updater, fs::Permissions::from_mode(0o700)).unwrap();
        fs::write(
            &cache,
            b"[MIME Cache]\nx-scheme-handler/extstream=old.desktop;\n",
        )
        .unwrap();
        assert!(
            update_user_mime_cache_with(&applications, &handler, true, replacing_updater).is_err()
        );
        assert_eq!(fs::read(&shared).unwrap(), b"preserve shared");
        fs::remove_file(&cache).unwrap();
        fs::write(&cache, vec![b'x'; 1024 * 1024 + 8]).unwrap();
        assert!(mime_cache_contains_handler(&cache, "extstream-install-link.desktop").is_err());
        fs::write(&cache, b"private cache").unwrap();
        fs::remove_file(&cache).unwrap();
        std::os::unix::fs::symlink(&shared, &cache).unwrap();
        assert!(inspect_user_mime_cache(&cache).is_err());
        assert_eq!(fs::read(&shared).unwrap(), b"preserve shared");
        fs::remove_file(&cache).unwrap();
        fs::hard_link(&shared, &cache).unwrap();
        assert!(inspect_user_mime_cache(&cache).is_err());
        assert_eq!(fs::read(&shared).unwrap(), b"preserve shared");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn desktop_database_trust_boundary_accepts_only_fixed_owned_system_shape() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let root =
            std::env::temp_dir().join(format!("extstream-mime-trust-{}", std::process::id()));
        let bin = root.join("usr/bin");
        fs::create_dir_all(&bin).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(root.join("usr"), fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        let executable = bin.join("update-desktop-database");
        fs::write(&executable, b"#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
        let owner = fs::metadata(&root).unwrap().uid();
        assert_eq!(
            trusted_desktop_database_updater_at(&root, owner).unwrap(),
            executable
        );
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o775)).unwrap();
        assert!(trusted_desktop_database_updater_at(&root, owner).is_err());
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o755)).unwrap();
        fs::remove_file(&executable).unwrap();
        std::os::unix::fs::symlink("/usr/bin/true", &executable).unwrap();
        assert!(trusted_desktop_database_updater_at(&root, owner).is_err());
        fs::remove_file(&executable).unwrap();
        assert!(trusted_desktop_database_updater_at(&root, owner).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn login_hook_uses_stable_absolute_launcher_and_preserves_conflicts() {
        use std::os::unix::fs::DirBuilderExt;

        let root =
            std::env::temp_dir().join(format!("extstream-login-hook-test-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let path = root.join("autostart.desktop");
        let content = login_hook_content("/home/user/.local/bin/extstream").unwrap();
        assert!(content.contains("30s /home/user/.local/bin/extstream refresh-companion"));
        assert!(content.contains("TryExec=/usr/bin/timeout"));
        for unsafe_launcher in [
            "relative/extstream",
            "/home/user/bin/extstream --help",
            "/home/user/bin/extstream;touch",
            "/home/user/My Tools/extstream",
        ] {
            assert!(
                login_hook_content(unsafe_launcher).is_err(),
                "accepted unsafe desktop launcher: {unsafe_launcher}"
            );
        }
        install_file(&path, content.as_bytes(), None).unwrap();
        assert!(inspect(&path, content.as_bytes()).unwrap());
        let custom = b"[Desktop Entry]\nExec=/usr/bin/false\n";
        fs::write(&path, custom).unwrap();
        assert!(install_file(&path, content.as_bytes(), None).is_err());
        assert_eq!(fs::read(&path).unwrap(), custom);
    }
}
