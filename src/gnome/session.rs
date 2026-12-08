//! Host D-Bus, process and logind session observations.

use std::ffi::OsStr;
use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

use crate::source::{ExtensionUuid, Sha256Digest};

use super::DiagnosticError;

const SHELL: &str = "org.gnome.Shell";
const SHELL_PATH: &str = "/org/gnome/Shell";
const EXTENSIONS: &str = "org.gnome.Shell.Extensions";
const MAX_BUS_REPLY: u64 = 2 * 1024 * 1024;
pub const UPDATE_APP: &str = "io.github.Vyachean.Extstream";

fn invalid_reply() -> DiagnosticError {
    DiagnosticError("Unexpected GNOME D-Bus response")
}

/// Call only the running Shell, not an activatable extension service. The
/// systemd tool is a host prerequisite, not a dependency embedded in Extstream.
/// Its own D-Bus timeout bounds the normal request path.
fn shell_call(interface: &str, method: &str, args: &[&str]) -> Result<Value, DiagnosticError> {
    bus_call("--user", SHELL, SHELL_PATH, interface, method, args)
}

fn bus_call(
    scope: &str,
    destination: &str,
    path: &str,
    interface: &str,
    method: &str,
    args: &[&str],
) -> Result<Value, DiagnosticError> {
    let mut child = Command::new("/usr/bin/busctl")
        .env_remove("EXTSTREAM_GITHUB_TOKEN")
        .args([
            scope,
            "--json=short",
            "--no-pager",
            "--timeout=5s",
            "--auto-start=no",
            "--allow-interactive-authorization=no",
            "call",
            destination,
            path,
            interface,
            method,
        ])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| DiagnosticError("Cannot launch host busctl"))?;
    let mut bytes = Vec::new();
    let result = child
        .stdout
        .take()
        .expect("piped stdout")
        .take(MAX_BUS_REPLY + 1)
        .read_to_end(&mut bytes);
    if result.is_err() || bytes.len() as u64 > MAX_BUS_REPLY {
        let _ = child.kill();
        let _ = child.wait();
        return Err(DiagnosticError(
            "Host D-Bus response unreadable or too large",
        ));
    }
    if !child
        .wait()
        .map_err(|_| DiagnosticError("Cannot wait for busctl"))?
        .success()
    {
        return Err(DiagnosticError(
            "Requested D-Bus service unavailable or call failed",
        ));
    }
    serde_json::from_slice(&bytes).map_err(|_| invalid_reply())
}

fn variant<'a>(value: &'a Value, kind: &str) -> Result<&'a Value, DiagnosticError> {
    if value.get("type").and_then(Value::as_str) != Some(kind) {
        return Err(invalid_reply());
    }
    value.get("data").ok_or_else(invalid_reply)
}

fn single_reply<'a>(value: &'a Value, kind: &str) -> Result<&'a Value, DiagnosticError> {
    let values = variant(value, kind)?.as_array().ok_or_else(invalid_reply)?;
    match values.as_slice() {
        [value] => Ok(value),
        _ => Err(invalid_reply()),
    }
}

/// Submit a single aggregate candidate notification to the already-running
/// desktop notification service. No markup from upstream metadata, activation
/// of a service, actions, or installed-file changes.
pub fn notify_candidates(count: usize) -> Result<(), DiagnosticError> {
    if count == 0 || count > 10 {
        return Err(DiagnosticError("Invalid notification candidate count"));
    }
    let message = format!(
        "{count} source(s) have new release candidates. Run extstream check to review. Packages not verified or installed."
    );
    notify_summary("Extension release candidates", &message)
}

pub fn notify_delivery_conflicts(count: usize) -> Result<(), DiagnosticError> {
    if count == 0 || count > 10 {
        return Err(DiagnosticError("Invalid delivery warning count"));
    }
    let message = format!(
        "{count} pending delivery(s) need review. Run extstream update or doctor; preserve conflicting files."
    );
    notify_summary("Extension update needs review", &message)
}

fn notify_summary(title: &str, message: &str) -> Result<(), DiagnosticError> {
    let runtime = format!("/run/user/{}", nix::unistd::geteuid().as_raw());
    let address = format!("unix:path={runtime}/bus");
    if std::env::var_os("XDG_RUNTIME_DIR").as_deref() != Some(OsStr::new(&runtime))
        || std::env::var_os("DBUS_SESSION_BUS_ADDRESS")
            .is_some_and(|value| value != OsStr::new(&address))
    {
        return Err(DiagnosticError(
            "Use the normal host user bus for notifications",
        ));
    }
    let reply = bus_call(
        "--user",
        "org.freedesktop.Notifications",
        "/org/freedesktop/Notifications",
        "org.freedesktop.Notifications",
        "Notify",
        &[
            "susssasa{sv}i",
            "Extstream",
            "0",
            "software-update-available",
            title,
            message,
            "0",
            "0",
            "5000",
        ],
    )?;
    if single_reply(&reply, "u")?
        .as_u64()
        .is_none_or(|id| id == 0 || id > u64::from(u32::MAX))
    {
        return Err(DiagnosticError(
            "Invalid desktop notification acknowledgement",
        ));
    }
    Ok(())
}

/// Confirm the user bus knows the on-demand handler. Newly created
/// service directories may not have been watched when the bus started.
pub fn notification_handler_available() -> Result<(), DiagnosticError> {
    require_host_buses()?;
    let reply = bus_call(
        "--user",
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "ListActivatableNames",
        &[],
    )?;
    let names = single_reply(&reply, "as")?
        .as_array()
        .ok_or_else(invalid_reply)?;
    if !names.iter().any(|name| name.as_str() == Some(UPDATE_APP)) {
        return Err(DiagnosticError(
            "Update notification handler is not registered; run extstream setup",
        ));
    }
    Ok(())
}

pub fn reload_notification_registration() -> Result<(), DiagnosticError> {
    require_host_buses()?;
    let status = Command::new("/usr/bin/busctl")
        .args([
            "--user",
            "--timeout=5s",
            "--auto-start=no",
            "--allow-interactive-authorization=no",
            "call",
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "ReloadConfig",
        ])
        .env_remove("EXTSTREAM_GITHUB_TOKEN")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(|_| DiagnosticError("Cannot refresh user D-Bus service registration"))?;
    if !status.success() {
        return Err(DiagnosticError("User D-Bus service reload failed"));
    }
    notification_handler_available()
}

/// GNOME GTK notifications support app.* actions that activate a desktop
/// application after this short-lived checking process has exited.
pub fn notify_update(
    uuid: &ExtensionUuid,
    tag: &str,
    token: Sha256Digest,
) -> Result<(), DiagnosticError> {
    notification_handler_available()?;
    if tag.is_empty()
        || tag.len() > 64
        || !tag
            .bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'v' | b'.'))
    {
        return Err(DiagnosticError("Invalid notification version tag"));
    }
    let notification = format!(
        "{{'title': <'Extension update available'>, 'body': <'{uuid}: {tag}. GNOME applies delivered files without a new rollback backup.'>, 'buttons': <[{{'label': <'Update'>, 'action': <'app.update'>, 'target': <'{token}'>}}]>}}"
    );
    let output = Command::new("/usr/bin/timeout")
        .args([
            "--kill-after=1s",
            "5s",
            "/usr/bin/gdbus",
            "call",
            "--session",
            "--dest",
            "org.gtk.Notifications",
            "--object-path",
            "/org/gtk/Notifications",
            "--method",
            "org.gtk.Notifications.AddNotification",
            UPDATE_APP,
            uuid.as_str(),
            &notification,
        ])
        .env_remove("EXTSTREAM_GITHUB_TOKEN")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| DiagnosticError("Cannot send update notification"))?;
    if !output.status.success() || output.stdout != b"()\n" {
        return Err(DiagnosticError(
            "Actionable GNOME notification not accepted; inspect setup",
        ));
    }
    Ok(())
}

pub fn shell_version() -> Result<String, DiagnosticError> {
    let reply = shell_call(
        "org.freedesktop.DBus.Properties",
        "Get",
        &["ss", EXTENSIONS, "ShellVersion"],
    )?;
    parse_shell_version(&reply)
}

/// Observe logind login sessions of the current user. The systemd user
/// manager's own non-login session is not a graphical login. This does not
/// prove that Shell or preferences processes are absent.
pub fn session_types() -> Result<Vec<String>, DiagnosticError> {
    const LOGIN: &str = "org.freedesktop.login1";
    let reply = bus_call(
        "--system",
        LOGIN,
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
        "ListSessions",
        &[],
    )?;
    let sessions = user_sessions(&reply, nix::unistd::geteuid().as_raw())?;
    let mut types = Vec::new();
    for path in &sessions {
        let property = |name: &str| {
            bus_call(
                "--system",
                LOGIN,
                path,
                "org.freedesktop.DBus.Properties",
                "Get",
                &["ss", "org.freedesktop.login1.Session", name],
            )
        };
        if let Some(kind) = login_session_type(&property("Class")?, &property("Type")?)? {
            types.push(kind);
        }
    }
    // Refuse a changing session list, rather than accepting a stale snapshot.
    let reply = bus_call(
        "--system",
        LOGIN,
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
        "ListSessions",
        &[],
    )?;
    if sessions != user_sessions(&reply, nix::unistd::geteuid().as_raw())? {
        return Err(DiagnosticError("Logind session list changed"));
    }
    Ok(types)
}

fn login_session_type(class: &Value, kind: &Value) -> Result<Option<String>, DiagnosticError> {
    fn session_property(reply: &Value) -> Result<&str, DiagnosticError> {
        let value = variant(single_reply(reply, "v")?, "s")?
            .as_str()
            .ok_or_else(invalid_reply)?;
        if value.is_empty() || value.len() > 32 || value.chars().any(char::is_control) {
            return Err(invalid_reply());
        }
        Ok(value)
    }

    let class = session_property(class)?;
    let kind = session_property(kind)?;
    // Fedora 45/systemd registers user@.service as a separate session
    // (manager/unspecified). Exclude only this exact non-login observation.
    // Unknown classes/types must not hide potentially graphical sessions.
    if class == "manager" && kind == "unspecified" {
        return Ok(None);
    }
    Ok(Some(kind.to_owned()))
}

fn user_sessions(reply: &Value, uid: u32) -> Result<Vec<String>, DiagnosticError> {
    let entries = single_reply(reply, "a(susso)")?
        .as_array()
        .ok_or_else(invalid_reply)?;
    let mut sessions = Vec::new();
    for entry in entries {
        let fields = entry.as_array().ok_or_else(invalid_reply)?;
        let [_, owner, _, _, path] = fields.as_slice() else {
            return Err(invalid_reply());
        };
        let owner = owner.as_u64().ok_or_else(invalid_reply)?;
        if owner == u64::from(uid) {
            let path = path.as_str().ok_or_else(invalid_reply)?;
            if !path.starts_with("/org/freedesktop/login1/session/")
                || path.len() > 256
                || sessions.len() >= 16
            {
                return Err(invalid_reply());
            }
            sessions.push(path.to_owned());
        }
    }
    sessions.sort();
    if sessions.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err(invalid_reply());
    }
    Ok(sessions)
}

/// Check the actual user bus for Shell and the separate preferences service.
pub fn shell_services_present() -> Result<bool, DiagnosticError> {
    let reply = bus_call(
        "--user",
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "ListNames",
        &[],
    )?;
    let names = single_reply(&reply, "as")?
        .as_array()
        .ok_or_else(invalid_reply)?;
    let mut present = false;
    for name in names {
        let name = name.as_str().ok_or_else(invalid_reply)?;
        present |= matches!(name, SHELL | EXTENSIONS);
    }
    Ok(present)
}

/// Check visible processes for Shell and GJS (including preferences).
/// Deliberately also blocks unrelated GJS processes. This is a snapshot,
/// not proof against hidden processes, other namespaces or new logins.
pub fn shell_processes_present() -> Result<bool, DiagnosticError> {
    let uid = nix::unistd::geteuid().as_raw();
    let entries = fs::read_dir("/proc").map_err(|_| DiagnosticError("Cannot inspect procfs"))?;
    for (index, entry) in entries.enumerate() {
        if index >= 65536 {
            return Err(DiagnosticError("Process inspection limit exceeded"));
        }
        let entry = entry.map_err(|_| DiagnosticError("Cannot inspect process entry"))?;
        if !entry
            .file_name()
            .to_str()
            .is_some_and(|name| !name.is_empty() && name.bytes().all(|b| b.is_ascii_digit()))
        {
            continue;
        }
        let file = match OpenOptions::new()
            .read(true)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
            .open(entry.path().join("status"))
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(_) => return Err(DiagnosticError("Cannot read process status")),
        };
        let mut bytes = Vec::new();
        if let Err(error) = file.take(65537).read_to_end(&mut bytes) {
            if error.kind() == io::ErrorKind::NotFound
                || error.raw_os_error() == Some(nix::libc::ESRCH)
            {
                continue;
            }
            return Err(DiagnosticError("Cannot read process status"));
        }
        if bytes.len() > 65536 {
            return Err(DiagnosticError("Process status exceeds limit"));
        }
        if relevant_process(&String::from_utf8_lossy(&bytes), uid)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn relevant_process(status: &str, uid: u32) -> Result<bool, DiagnosticError> {
    let name = status
        .lines()
        .find_map(|line| line.strip_prefix("Name:"))
        .ok_or_else(invalid_reply)?
        .trim();
    let owners = status
        .lines()
        .find_map(|line| line.strip_prefix("Uid:"))
        .ok_or_else(invalid_reply)?;
    let owners = owners
        .split_whitespace()
        .map(str::parse::<u32>)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| invalid_reply())?;
    if owners.len() != 4 || name.is_empty() {
        return Err(invalid_reply());
    }
    Ok(owners.contains(&uid)
        && (name.starts_with("gnome-shell")
            || name.starts_with("gnome-extension")
            || name == "gjs"
            || name.starts_with("gjs-")))
}

/// Only positively identified terminal sessions qualify for the initial
/// offline policy. Unknown/empty/graphical observations fail closed.
pub fn offline_session_candidate() -> Result<bool, DiagnosticError> {
    let types = session_types()?;
    if types.is_empty() || types.iter().any(|kind| kind != "tty") {
        return Ok(false);
    }
    if shell_services_present()? || shell_processes_present()? {
        return Ok(false);
    }
    // Check again after process inspection; this cannot lock out new logins.
    Ok(session_types()? == types && !shell_services_present()?)
}

/// Establish the supported host environment before any offline write.
/// Diagnostic calls on an isolated bus are not sufficient authorization.
pub fn offline_major() -> Result<u32, DiagnosticError> {
    require_host_buses()?;
    if !local_tty_session()? || !offline_session_candidate()? {
        return Err(DiagnosticError(
            "Log out of GNOME, close preferences and use a local tty session",
        ));
    }
    require_manager_environment()?;
    let mut child = Command::new("/usr/bin/timeout")
        .args(["--kill-after=1s", "5s", "/usr/bin/gnome-shell", "--version"])
        .env_clear()
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| DiagnosticError("Cannot query installed host GNOME version"))?;
    let mut bytes = Vec::new();
    let result = child
        .stdout
        .take()
        .expect("piped stdout")
        .take(1025)
        .read_to_end(&mut bytes);
    if result.is_err() || bytes.len() > 1024 {
        let _ = child.kill();
        let _ = child.wait();
        return Err(DiagnosticError("Invalid host GNOME version output"));
    }
    if !child
        .wait()
        .map_err(|_| DiagnosticError("Cannot wait for host GNOME version"))?
        .success()
    {
        return Err(DiagnosticError(
            "Cannot establish installed host GNOME version",
        ));
    }
    let version = std::str::from_utf8(&bytes)
        .ok()
        .and_then(|version| version.trim().strip_prefix("GNOME Shell "))
        .and_then(stable_major)
        .ok_or(DiagnosticError("Stable host GNOME major not established"))?;
    if !local_tty_session()? || !offline_session_candidate()? {
        return Err(DiagnosticError(
            "GNOME session changed during authorization",
        ));
    }
    Ok(version)
}

fn require_host_buses() -> Result<(), DiagnosticError> {
    let uid = nix::unistd::geteuid().as_raw();
    let runtime = format!("/run/user/{uid}");
    let address = format!("unix:path={runtime}/bus");
    if std::env::var_os("XDG_RUNTIME_DIR").as_deref() != Some(OsStr::new(&runtime))
        || std::env::var_os("DBUS_SESSION_BUS_ADDRESS")
            .is_some_and(|value| value != OsStr::new(&address))
        || std::env::var_os("DBUS_SYSTEM_BUS_ADDRESS").is_some()
    {
        return Err(DiagnosticError("Use the normal host user and system buses"));
    }
    Ok(())
}

fn require_manager_environment() -> Result<(), DiagnosticError> {
    let reply = bus_call(
        "--user",
        "org.freedesktop.systemd1",
        "/org/freedesktop/systemd1",
        "org.freedesktop.DBus.Properties",
        "Get",
        &["ss", "org.freedesktop.systemd1.Manager", "Environment"],
    )?;
    let environment = variant(single_reply(&reply, "v")?, "as")?
        .as_array()
        .ok_or_else(invalid_reply)?;
    for key in ["HOME", "XDG_DATA_HOME", "XDG_DATA_DIRS", "XDG_STATE_HOME"] {
        let mut value = None;
        for entry in environment {
            let entry = entry.as_str().ok_or_else(invalid_reply)?;
            if let Some((name, data)) = entry.split_once('=') {
                if name == key && value.replace(OsStr::new(data)).is_some() {
                    return Err(invalid_reply());
                }
            } else {
                return Err(invalid_reply());
            }
        }
        let local = std::env::var_os(key);
        if local.as_deref() != value {
            return Err(DiagnosticError(match key {
                "HOME" => "Session and systemd user manager HOME differ",
                "XDG_DATA_HOME" => "Session and systemd user manager XDG_DATA_HOME differ",
                "XDG_DATA_DIRS" => "Session and systemd user manager XDG_DATA_DIRS differ",
                _ => "Session and systemd user manager XDG_STATE_HOME differ",
            }));
        }
    }
    Ok(())
}

// Scheduling has an additional config-root constraint; keep it separate
// from manual extension delivery and offline authorization.
fn manager_strings(property: &str) -> Result<Vec<String>, DiagnosticError> {
    let reply = bus_call(
        "--user",
        "org.freedesktop.systemd1",
        "/org/freedesktop/systemd1",
        "org.freedesktop.DBus.Properties",
        "Get",
        &["ss", "org.freedesktop.systemd1.Manager", property],
    )?;
    variant(single_reply(&reply, "v")?, "as")?
        .as_array()
        .ok_or_else(invalid_reply)?
        .iter()
        .map(|entry| entry.as_str().map(str::to_owned).ok_or_else(invalid_reply))
        .collect()
}

fn same_config_path(a: &Path, b: &Path) -> bool {
    a == b
        || fs::canonicalize(a)
            .ok()
            .zip(fs::canonicalize(b).ok())
            .is_some_and(|(a, b)| a == b)
}

fn effective_config(home: &Path, configured: Option<&str>) -> PathBuf {
    configured
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".config"))
}

/// The manager's service environment alone is insufficient: UnitPath
/// describes the actual search path established by the running manager.
pub fn check_setup_config(config: &Path, require_unit_path: bool) -> Result<(), DiagnosticError> {
    require_host_buses()?;
    let environment = manager_strings("Environment")?;
    let mut home = None;
    let mut configured = None;
    for entry in &environment {
        let (key, value) = entry.split_once('=').ok_or_else(invalid_reply)?;
        match key {
            "HOME" if home.replace(value).is_some() => return Err(invalid_reply()),
            "XDG_CONFIG_HOME" if configured.replace(value).is_some() => {
                return Err(invalid_reply());
            }
            _ => {}
        }
    }
    let home = Path::new(home.ok_or_else(invalid_reply)?);
    if !home.is_absolute() || !same_config_path(config, &effective_config(home, configured)) {
        return Err(DiagnosticError(
            "Session and systemd user manager XDG_CONFIG_HOME differ; use the normal login environment",
        ));
    }
    let units = config.join("systemd/user");
    let search = manager_strings("UnitPath")?;
    // The manager can omit empty or absent search directories until reload.
    // Before writing, verify the effective environment and competing units;
    // after reload, require the now populated directory to be visible.
    if require_unit_path
        && !search
            .iter()
            .any(|path| same_config_path(Path::new(path), &units))
    {
        return Err(DiagnosticError(
            "Systemd user manager does not search the selected configuration directory",
        ));
    }
    for path in search {
        let path = Path::new(&path);
        if same_config_path(path, &units) {
            continue;
        }
        for name in ["extstream-check.service", "extstream-check.timer"] {
            match fs::symlink_metadata(path.join(name)) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                _ => {
                    return Err(DiagnosticError(
                        "Competing systemd unit path; inspect existing Extstream units before setup",
                    ));
                }
            }
        }
    }
    Ok(())
}

/// Authorize the normal user bus and matching XDG environment for a fresh
/// placement only. This never authorizes replacing a loaded extension.
pub fn graphical_major() -> Result<u32, DiagnosticError> {
    require_host_buses()?;
    if session_types()? != ["wayland"] {
        return Err(DiagnosticError("Use one normal GNOME Wayland session"));
    }
    require_manager_environment()?;
    let version = shell_version()?;
    let major =
        stable_major(&version).ok_or(DiagnosticError("Stable GNOME major not established"))?;
    if session_types()? != ["wayland"] || shell_version()? != version {
        return Err(DiagnosticError(
            "GNOME session changed during authorization",
        ));
    }
    Ok(major)
}

/// Check GNOME 51's native ingestion prerequisites. A desktop file is a
/// conservative observation, not proof of Shell's internal application lookup.
pub fn native_update_policy() -> Result<(), DiagnosticError> {
    let output = Command::new("/usr/bin/timeout")
        .args([
            "--kill-after=1s",
            "5s",
            "/usr/bin/gsettings",
            "get",
            "org.gnome.shell",
            "allow-extension-installation",
        ])
        .env_remove("EXTSTREAM_GITHUB_TOKEN")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|_| DiagnosticError("Cannot inspect GNOME installation policy"))?;
    if !output.status.success() || output.stdout != b"true\n" {
        return Err(DiagnosticError(
            "GNOME extension installation is not allowed",
        ));
    }
    let data = std::env::var_os("XDG_DATA_HOME")
        .filter(|path| PathBuf::from(path).is_absolute())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/share")))
        .ok_or(DiagnosticError("No XDG data home"))?;
    let system = std::env::var_os("XDG_DATA_DIRS")
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    if !std::iter::once(data)
        .chain(std::env::split_paths(&system))
        .any(|root| {
            [
                "org.gnome.Extensions.desktop",
                "com.mattjakeman.ExtensionManager.desktop",
            ]
            .iter()
            .any(|name| root.join("applications").join(name).is_file())
        })
    {
        return Err(DiagnosticError(
            "GNOME Extensions or Extension Manager is required for native updates",
        ));
    }
    Ok(())
}

fn local_tty_session() -> Result<bool, DiagnosticError> {
    const LOGIN: &str = "org.freedesktop.login1";
    let reply = bus_call(
        "--system",
        LOGIN,
        "/org/freedesktop/login1",
        "org.freedesktop.login1.Manager",
        "GetSessionByPID",
        &["u", &std::process::id().to_string()],
    )?;
    let path = single_reply(&reply, "o")?
        .as_str()
        .ok_or_else(invalid_reply)?;
    if !path.starts_with("/org/freedesktop/login1/session/") || path.len() > 256 {
        return Err(invalid_reply());
    }
    let property = |name: &str| {
        bus_call(
            "--system",
            LOGIN,
            path,
            "org.freedesktop.DBus.Properties",
            "Get",
            &["ss", "org.freedesktop.login1.Session", name],
        )
    };
    let kind = property("Type")?;
    let remote = property("Remote")?;
    let tty = property("TTY")?;
    Ok(
        variant(single_reply(&kind, "v")?, "s")?.as_str() == Some("tty")
            && variant(single_reply(&remote, "v")?, "b")?.as_bool() == Some(false)
            && variant(single_reply(&tty, "v")?, "s")?
                .as_str()
                .is_some_and(|tty| !tty.is_empty()),
    )
}

fn parse_shell_version(reply: &Value) -> Result<String, DiagnosticError> {
    let version = variant(single_reply(reply, "v")?, "s")?
        .as_str()
        .ok_or_else(invalid_reply)?;
    if version.is_empty() || version.len() > 64 || version.chars().any(char::is_control) {
        return Err(invalid_reply());
    }
    Ok(version.to_owned())
}

/// Stable GNOME version numbers only; development suffixes must not be
/// silently interpreted as supported stable versions.
pub fn stable_major(version: &str) -> Option<u32> {
    let mut parts = version.split('.');
    let major = parts.next()?;
    if major.is_empty() || !major.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if parts.any(|part| part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit())) {
        return None;
    }
    major.parse::<u32>().ok().filter(|major| *major >= 45)
}

pub fn running_uuids() -> Result<Vec<String>, DiagnosticError> {
    let reply = shell_call(EXTENSIONS, "ListExtensions", &[])?;
    let entries = single_reply(&reply, "a{sa{sv}}")?
        .as_object()
        .ok_or_else(invalid_reply)?;
    Ok(entries.keys().cloned().collect())
}

#[derive(Debug, PartialEq, Eq)]
pub struct RunningExtension {
    pub path: PathBuf,
    pub system: bool,
    pub state: &'static str,
    pub enabled: Option<bool>,
    pub pending_update: Option<bool>,
    pub version: Option<serde_json::Number>,
    pub version_name: Option<String>,
}

pub fn running_extension(
    uuid: &ExtensionUuid,
) -> Result<Option<RunningExtension>, DiagnosticError> {
    let reply = shell_call(EXTENSIONS, "GetExtensionInfo", &["s", uuid.as_str()])?;
    parse_running_extension(uuid, &reply)
}

fn parse_running_extension(
    uuid: &ExtensionUuid,
    reply: &Value,
) -> Result<Option<RunningExtension>, DiagnosticError> {
    let info = single_reply(reply, "a{sv}")?
        .as_object()
        .ok_or_else(invalid_reply)?;
    if info.is_empty() {
        return Ok(None);
    }
    let field = |key: &str, kind: &str| variant(info.get(key).ok_or_else(invalid_reply)?, kind);
    if field("uuid", "s")?.as_str() != Some(uuid.as_str()) {
        return Err(invalid_reply());
    }
    let path = PathBuf::from(field("path", "s")?.as_str().ok_or_else(invalid_reply)?);
    if !path.is_absolute() {
        return Err(invalid_reply());
    }
    let system = match field("type", "d")?.as_f64() {
        Some(1.0) => true,
        Some(2.0) => false,
        _ => return Err(invalid_reply()),
    };
    let state = match field("state", "d")?.as_f64() {
        Some(1.0) => "active",
        Some(2.0) => "inactive",
        Some(3.0) => "error",
        Some(4.0) => "out of date",
        Some(5.0) => "downloading",
        Some(6.0) => "initialized",
        Some(7.0) => "deactivating",
        Some(8.0) => "activating",
        _ => "unknown",
    };
    let optional_bool = |key: &str| -> Result<Option<bool>, DiagnosticError> {
        info.get(key)
            .map(|value| variant(value, "b")?.as_bool().ok_or_else(invalid_reply))
            .transpose()
    };
    Ok(Some(RunningExtension {
        path,
        system,
        state,
        enabled: optional_bool("enabled")?,
        pending_update: optional_bool("hasUpdate")?,
        version: info
            .get("version")
            .map(|value| {
                variant(value, "d")?
                    .as_number()
                    .cloned()
                    .ok_or_else(invalid_reply)
            })
            .transpose()?,
        version_name: info
            .get("version-name")
            .map(|value| {
                variant(value, "s")?
                    .as_str()
                    .map(str::to_owned)
                    .ok_or_else(invalid_reply)
            })
            .transpose()?,
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_shell_version_and_stable_major() {
        let value = serde_json::json!({"type":"v","data":[{"type":"s","data":"51.1"}]});
        assert_eq!(parse_shell_version(&value).unwrap(), "51.1");
        assert_eq!(stable_major("51.1"), Some(51));
        assert_eq!(stable_major("51"), Some(51));
        for version in [
            "",
            "44.9",
            "51.beta",
            "51.1-rc",
            "GNOME Shell 51",
            "51.",
            "+51",
        ] {
            assert_eq!(stable_major(version), None);
        }
        assert!(parse_shell_version(&serde_json::json!({"type":"s","data":"51"})).is_err());
    }

    #[test]
    fn running_status_distinguishes_absence_and_unknown() {
        let uuid = "test@example.org".parse().unwrap();
        let mut value = serde_json::json!({"type":"a{sv}","data":[{
            "uuid":{"type":"s","data":"test@example.org"},
            "path":{"type":"s","data":"/home/test/.local/share/gnome-shell/extensions/test@example.org"},
            "type":{"type":"d","data":2.0},
            "state":{"type":"d","data":1.0},
            "enabled":{"type":"b","data":true},
            "hasUpdate":{"type":"b","data":false},
            "version":{"type":"d","data":3},
            "version-name":{"type":"s","data":"v0.3"}
        }]});
        let info = parse_running_extension(&uuid, &value).unwrap().unwrap();
        assert!(!info.system);
        assert_eq!(info.state, "active");
        assert_eq!(info.pending_update, Some(false));
        assert_eq!(info.version.unwrap().as_u64(), Some(3));
        assert_eq!(info.version_name.as_deref(), Some("v0.3"));
        value["data"][0]["state"]["data"] = serde_json::json!(99);
        assert_eq!(
            parse_running_extension(&uuid, &value)
                .unwrap()
                .unwrap()
                .state,
            "unknown"
        );
        value["data"][0]["uuid"]["data"] = serde_json::json!("other@example.org");
        assert!(parse_running_extension(&uuid, &value).is_err());
        assert!(
            parse_running_extension(&uuid, &serde_json::json!({"type":"a{sv}","data":[{}]}))
                .unwrap()
                .is_none()
        );
        assert!(
            parse_running_extension(&uuid, &serde_json::json!({"type":"a{sv}","data":[]})).is_err()
        );
    }

    #[test]
    fn process_status_checks_user_and_preferences() {
        let status =
            |name: &str, uid: u32| format!("Name:\t{name}\nUid:\t{uid}\t{uid}\t{uid}\t{uid}\n");
        for name in [
            "gnome-shell",
            "gnome-shell-ext",
            "gjs",
            "gjs-console",
            "gnome-extension",
        ] {
            assert!(relevant_process(&status(name, 1000), 1000).unwrap());
            assert!(!relevant_process(&status(name, 1001), 1000).unwrap());
        }
        assert!(!relevant_process(&status("bash", 1000), 1000).unwrap());
        assert!(relevant_process("Name: gjs\nUid: invalid", 1000).is_err());
        assert!(relevant_process("Name: gjs", 1000).is_err());
    }

    #[test]
    fn manager_session_is_not_an_interactive_login() {
        let property =
            |value: &str| serde_json::json!({"type":"v","data":[{"type":"s","data":value}]});
        assert_eq!(
            login_session_type(&property("manager"), &property("unspecified")).unwrap(),
            None
        );
        for (class, kind) in [
            ("user", "tty"),
            ("user", "unspecified"),
            ("user", "wayland"),
            ("manager", "wayland"),
            ("unknown", "unspecified"),
            ("background", "unspecified"),
        ] {
            assert_eq!(
                login_session_type(&property(class), &property(kind)).unwrap(),
                Some(kind.to_owned())
            );
        }
        assert!(login_session_type(&property(""), &property("tty")).is_err());
        assert!(login_session_type(&property("manager"), &serde_json::json!({})).is_err());
    }

    #[test]
    fn logind_sessions_filter_uid_and_reject_duplicates() {
        let reply = serde_json::json!({
            "type": "a(susso)",
            "data": [[
                ["1", 1000, "test", "seat0", "/org/freedesktop/login1/session/_31"],
                ["2", 1001, "other", "", "/org/freedesktop/login1/session/_32"]
            ]]
        });
        assert_eq!(
            user_sessions(&reply, 1000).unwrap(),
            vec!["/org/freedesktop/login1/session/_31"]
        );
        assert!(user_sessions(&reply, 1002).unwrap().is_empty());
        let mut invalid = reply.clone();
        invalid["data"][0][1] = invalid["data"][0][0].clone();
        assert!(user_sessions(&invalid, 1000).is_err());
        assert!(user_sessions(&serde_json::json!({}), 1000).is_err());
    }
}
