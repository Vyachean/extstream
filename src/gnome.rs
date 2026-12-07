//! Read-only GNOME catalog, session and installed-file diagnostics.
use std::ffi::OsStr;
use std::fmt;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::Value;

use serde::Deserialize;

use crate::package::normalized_absolute;
use crate::prepare::fingerprint_installed;
use crate::source::ExtensionUuid;
use crate::state::InstalledIdentity;

const CATALOG: &str = "https://extensions.gnome.org/api/v1/extensions";
const MAX_RESPONSE: u64 = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CatalogStatus {
    Listed,
    NotFound,
}

#[derive(Debug)]
pub struct CatalogError;

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Cannot establish official GNOME catalog status")
    }
}

impl std::error::Error for CatalogError {}

#[derive(Deserialize)]
struct Extension {
    uuid: ExtensionUuid,
}

#[derive(Deserialize)]
struct NotFound {
    detail: String,
}

/// The API's exact UUID endpoint uses the full extension queryset in the
/// reviewed upstream implementation. A 404 is still a point-in-time result,
/// not proof that an extension cannot become listed later.
pub fn catalog_status(uuid: &ExtensionUuid) -> Result<CatalogStatus, CatalogError> {
    let url = format!("{CATALOG}/{uuid}/");
    let mut response = crate::https_agent()
        .get(url)
        .header("Accept", "application/json")
        .header("Accept-Language", "en")
        .header(
            "User-Agent",
            concat!("extstream/", env!("CARGO_PKG_VERSION")),
        )
        .call()
        .map_err(|_| CatalogError)?;
    let code = response.status().as_u16();
    let content_type = response
        .headers()
        .get("content-type")
        .and_then(|value| value.to_str().ok())
        .ok_or(CatalogError)?;
    if !matches!(code, 200 | 404)
        || content_type.split(';').next().map(str::trim) != Some("application/json")
    {
        return Err(CatalogError);
    }
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE)
        .read_to_vec()
        .map_err(|_| CatalogError)?;
    classify(uuid, code, &body)
}

fn classify(uuid: &ExtensionUuid, code: u16, body: &[u8]) -> Result<CatalogStatus, CatalogError> {
    match code {
        200 => {
            let extension: Extension = serde_json::from_slice(body).map_err(|_| CatalogError)?;
            if extension.uuid != *uuid {
                return Err(CatalogError);
            }
            Ok(CatalogStatus::Listed)
        }
        404 => {
            let missing: NotFound = serde_json::from_slice(body).map_err(|_| CatalogError)?;
            if missing.detail != "Not found."
                && missing.detail != "No Extension matches the given query."
            {
                return Err(CatalogError);
            }
            Ok(CatalogStatus::NotFound)
        }
        _ => Err(CatalogError),
    }
}

const SHELL: &str = "org.gnome.Shell";
const SHELL_PATH: &str = "/org/gnome/Shell";
const EXTENSIONS: &str = "org.gnome.Shell.Extensions";
const MAX_BUS_REPLY: u64 = 2 * 1024 * 1024;
const MAX_METADATA: u64 = 64 * 1024;

#[derive(Debug)]
pub struct DiagnosticError(&'static str);

impl fmt::Display for DiagnosticError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for DiagnosticError {}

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
    let message = format!(
        "{count} source(s) have new release candidates. Run extstream check to review. Packages not verified or installed."
    );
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
            "Extension release candidates",
            &message,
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
    if !local_tty_session()? || !offline_session_candidate()? {
        return Err(DiagnosticError(
            "Log out of GNOME, close preferences and use a local tty session",
        ));
    }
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
                "HOME" => "TTY and systemd user manager HOME differ",
                "XDG_DATA_HOME" => "TTY and systemd user manager XDG_DATA_HOME differ",
                "XDG_DATA_DIRS" => "TTY and systemd user manager XDG_DATA_DIRS differ",
                _ => "TTY and systemd user manager XDG_STATE_HOME differ",
            }));
        }
    }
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

#[derive(Debug, PartialEq, Eq)]
pub enum Presence {
    Missing,
    Directory,
    Unexpected,
}

impl fmt::Display for Presence {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Missing => "not found",
            Self::Directory => "directory present",
            Self::Unexpected => "unexpected file type or symlink",
        })
    }
}

#[derive(Debug)]
pub struct ExtensionPaths {
    pub user: PathBuf,
    pub system: Vec<PathBuf>,
    pub pending: Vec<PathBuf>,
}

impl ExtensionPaths {
    pub fn resolve(uuid: &ExtensionUuid) -> Result<Self, DiagnosticError> {
        let user = std::env::var_os("XDG_DATA_HOME");
        let home = std::env::var_os("HOME");
        let system = std::env::var_os("XDG_DATA_DIRS");
        Self::from_environment(uuid, user.as_deref(), home.as_deref(), system.as_deref())
    }

    fn from_environment(
        uuid: &ExtensionUuid,
        user: Option<&OsStr>,
        home: Option<&OsStr>,
        system: Option<&OsStr>,
    ) -> Result<Self, DiagnosticError> {
        let (base, system_dirs) = data_directories(user, home, system)?;
        let extensions = |base: &Path| base.join("gnome-shell/extensions").join(uuid.as_str());
        let pending = |base: &Path| {
            base.join("gnome-shell/extension-updates")
                .join(uuid.as_str())
        };
        let mut pending_dirs = vec![pending(&base)];
        for dir in &system_dirs {
            let path = pending(dir);
            if !pending_dirs.contains(&path) {
                pending_dirs.push(path);
            }
        }
        Ok(Self {
            user: extensions(&base),
            system: system_dirs.iter().map(|dir| extensions(dir)).collect(),
            pending: pending_dirs,
        })
    }
}

fn data_directories(
    user: Option<&OsStr>,
    home: Option<&OsStr>,
    system: Option<&OsStr>,
) -> Result<(PathBuf, Vec<PathBuf>), DiagnosticError> {
    let base = user
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| {
            home.map(PathBuf::from)
                .filter(|path| path.is_absolute())
                .map(|home| home.join(".local/share"))
        })
        .ok_or(DiagnosticError("No absolute XDG_DATA_HOME or HOME"))?;
    let system = system
        .filter(|value| !value.is_empty())
        .unwrap_or(OsStr::new("/usr/local/share:/usr/share"));
    let mut system_dirs = Vec::new();
    for dir in std::env::split_paths(system) {
        if !dir.is_absolute() {
            return Err(DiagnosticError(
                "XDG_DATA_DIRS contains a nonabsolute directory",
            ));
        }
        if !system_dirs.contains(&dir) {
            system_dirs.push(dir);
        }
    }
    Ok((base, system_dirs))
}

/// All registry and scheduler writes must remain outside extension scan
/// directories and the package workspace. Resolve trusted XDG aliases without
/// creating any directories; no Shell/session authorization is needed.
pub(crate) fn check_state_directory(directory: &Path) -> Result<(), DiagnosticError> {
    let (base, system) = data_directories(
        std::env::var_os("XDG_DATA_HOME").as_deref(),
        std::env::var_os("HOME").as_deref(),
        std::env::var_os("XDG_DATA_DIRS").as_deref(),
    )?;
    let base = checked_directory(&base, true)?;
    let workspace = checked_directory(&base.join("extstream"), false)?;
    if overlap(directory, &workspace) {
        return Err(DiagnosticError("State overlaps package workspace"));
    }
    for root in std::iter::once(&base).chain(system.iter()) {
        // A system data root may be read-only or managed by the distribution.
        // Resolve existing aliases without requiring ownership of system roots.
        let shell = checked_directory(&root.join("gnome-shell"), true)?;
        // The scan directories themselves can also be trusted aliases
        // outside the resolved Shell directory.
        for scan in [
            shell.clone(),
            checked_directory(&shell.join("extensions"), true)?,
            checked_directory(&shell.join("extension-updates"), true)?,
        ] {
            if overlap(directory, &scan) {
                return Err(DiagnosticError("State overlaps GNOME scan paths"));
            }
        }
    }
    Ok(())
}

/// Proposed locations only. The directories need not exist yet. Callers must
/// recheck immediately before mutation and separately establish session safety.
#[derive(Debug, PartialEq, Eq)]
pub struct InstallationLayout {
    pub destination: PathBuf,
    pub workspace_parent: PathBuf,
}

fn trusted_directory(meta: &fs::Metadata) -> bool {
    let uid = nix::unistd::geteuid().as_raw();
    meta.is_dir() && (meta.uid() == 0 || meta.uid() == uid) && meta.mode() & 0o022 == 0
}

// Resolve existing trusted directory prefixes without creating missing paths.
// Permit aliases only for XDG base directories / system scan paths, not for
// user-managed children. A dangling alias is not an absent directory.
fn checked_directory(path: &Path, aliases: bool) -> Result<PathBuf, DiagnosticError> {
    resolve_directory(path, aliases, 0)
}

fn resolve_directory(path: &Path, aliases: bool, depth: usize) -> Result<PathBuf, DiagnosticError> {
    if depth > 16 {
        return Err(DiagnosticError("Too many directory aliases"));
    }
    // Caller-supplied paths still reject parent traversal. A trusted
    // symlink may legitimately use a relative target such as ../var/share.
    // Walk that target in order, never lexically cancel an unchecked path.
    let path = if depth == 0 {
        normalized_absolute(path).map_err(|_| DiagnosticError("Invalid directory path"))?
    } else {
        path.to_path_buf()
    };
    let mut resolved = PathBuf::from("/");
    for part in path.components().skip(1) {
        if part == Component::ParentDir {
            if !fs::symlink_metadata(&resolved).is_ok_and(|meta| trusted_directory(&meta)) {
                return Err(DiagnosticError(
                    "Untrusted directory before parent component",
                ));
            }
            resolved.pop();
            continue;
        }
        resolved.push(part.as_os_str());
        match fs::symlink_metadata(&resolved) {
            Ok(meta) if trusted_directory(&meta) => {}
            Ok(meta)
                if aliases
                    && meta.file_type().is_symlink()
                    && (meta.uid() == 0 || meta.uid() == nix::unistd::geteuid().as_raw()) =>
            {
                let target = fs::read_link(&resolved)
                    .map_err(|_| DiagnosticError("Cannot read directory alias"))?;
                let target = if target.is_absolute() {
                    target
                } else {
                    resolved
                        .parent()
                        .ok_or(DiagnosticError("Invalid directory alias"))?
                        .join(target)
                };
                resolved = resolve_directory(&target, true, depth + 1)?;
                if !fs::symlink_metadata(&resolved).is_ok_and(|meta| trusted_directory(&meta)) {
                    return Err(DiagnosticError(
                        "Missing or untrusted directory alias target",
                    ));
                }
            }
            Ok(_) => return Err(DiagnosticError("Untrusted directory or unexpected link")),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(_) => return Err(DiagnosticError("Cannot inspect directory ancestors")),
        }
    }
    Ok(resolved)
}

/// Resolve the state base like an XDG data base, but never follow a link at
/// the managed registry directory itself. No directory is created here.
pub(crate) fn registry_directory(path: &Path) -> Result<PathBuf, DiagnosticError> {
    let base = path
        .parent()
        .ok_or(DiagnosticError("Missing registry parent"))?;
    if path.file_name() != Some(OsStr::new("extstream")) {
        return Err(DiagnosticError("Unexpected registry directory name"));
    }
    let base = checked_directory(base, true)?;
    let directory = checked_directory(&base.join("extstream"), false)?;
    user_directory_if_present(&directory)?;
    Ok(directory)
}

fn user_directory_if_present(path: &Path) -> Result<(), DiagnosticError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if trusted_directory(&meta) && meta.uid() == nix::unistd::geteuid().as_raw() => {
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => Err(DiagnosticError("Expected user-owned directory")),
    }
}

fn overlap(first: &Path, second: &Path) -> bool {
    first.starts_with(second) || second.starts_with(first)
}

impl ExtensionPaths {
    /// Validate a fixed workspace outside all resolved GNOME scan roots.
    /// This is a filesystem layout check, not permission to mutate.
    pub fn installation_layout(
        &self,
        uuid: &ExtensionUuid,
    ) -> Result<InstallationLayout, DiagnosticError> {
        if nix::unistd::geteuid().is_root() {
            return Err(DiagnosticError("Extstream must not run as root"));
        }
        let suffix = Path::new("gnome-shell/extensions").join(uuid.as_str());
        let base = self
            .user
            .ancestors()
            .nth(3)
            .filter(|base| base.join(&suffix) == self.user)
            .ok_or(DiagnosticError("Unexpected user extension path"))?;
        let base = checked_directory(base, true)?;
        if !fs::symlink_metadata(&base).is_ok_and(|meta| {
            trusted_directory(&meta) && meta.uid() == nix::unistd::geteuid().as_raw()
        }) {
            return Err(DiagnosticError(
                "Expected existing user-owned XDG data home",
            ));
        }
        let shell = checked_directory(&base.join("gnome-shell"), false)?;
        let extensions = checked_directory(&shell.join("extensions"), false)?;
        let updates = checked_directory(&shell.join("extension-updates"), false)?;
        let workspace = checked_directory(&base.join("extstream"), false)?;
        for directory in [&shell, &extensions, &updates, &workspace] {
            user_directory_if_present(directory)?;
        }
        let destination = extensions.join(uuid.as_str());
        user_directory_if_present(&destination)?;
        let pending = updates.join(uuid.as_str());
        if presence(&pending).map_err(|_| DiagnosticError("Cannot inspect pending update"))?
            != Presence::Missing
        {
            return Err(DiagnosticError("Official pending update exists"));
        }
        for path in self.system.iter().chain(&self.pending) {
            let parent = path
                .parent()
                .ok_or(DiagnosticError("Invalid GNOME scan path"))?;
            if path.file_name() != Some(OsStr::new(uuid.as_str())) {
                return Err(DiagnosticError("Invalid GNOME scan UUID"));
            }
            let root = checked_directory(parent, true)?;
            if overlap(&workspace, &root) {
                return Err(DiagnosticError("Workspace overlaps GNOME scan path"));
            }
            if root == updates && self.pending.contains(path) {
                continue; // Already checked the user pending directory.
            }
            if overlap(&extensions, &root) {
                return Err(DiagnosticError("User and system GNOME scan paths overlap"));
            }
            if presence(&root.join(uuid.as_str()))
                .map_err(|_| DiagnosticError("Cannot inspect GNOME conflict path"))?
                != Presence::Missing
            {
                return Err(DiagnosticError(
                    "System extension or official pending update exists",
                ));
            }
        }
        // Existing directories can be on different filesystems. Preparation
        // must additionally check actual rename support after creation.
        let device = |path: &Path| match fs::symlink_metadata(path) {
            Ok(meta) if trusted_directory(&meta) => Ok(Some(meta.dev())),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            _ => Err(DiagnosticError("Cannot inspect directory device")),
        };
        let work_device = device(&workspace)?;
        let dest_device = device(&extensions)?;
        if work_device.is_some() && dest_device.is_some() && work_device != dest_device {
            return Err(DiagnosticError(
                "Workspace and destination filesystems differ",
            ));
        }
        Ok(InstallationLayout {
            destination,
            workspace_parent: workspace,
        })
    }
}

impl InstallationLayout {
    /// Fixed per-extension private paths; staging is created exclusively by
    /// prepare. Previous is a sibling, never inside the staging tree.
    pub fn workspace(&self, uuid: &ExtensionUuid) -> PathBuf {
        self.workspace_parent.join(uuid.as_str())
    }

    pub fn staging(&self, uuid: &ExtensionUuid) -> PathBuf {
        self.workspace(uuid).join("staging")
    }

    pub fn previous(&self, uuid: &ExtensionUuid) -> PathBuf {
        self.workspace(uuid).join("previous")
    }

    /// Read-only check of all existing private workspace components. Missing
    /// components remain missing; creation is a separate authorized step.
    pub fn check_workspace(&self, uuid: &ExtensionUuid) -> Result<(), DiagnosticError> {
        for path in [
            self.workspace_parent.clone(),
            self.workspace(uuid),
            self.staging(uuid),
        ] {
            checked_directory(&path, false)?;
            match fs::symlink_metadata(&path) {
                Ok(meta)
                    if trusted_directory(&meta)
                        && meta.uid() == nix::unistd::geteuid().as_raw()
                        && meta.mode() & 0o077 == 0 => {}
                Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                _ => return Err(DiagnosticError("Workspace must be private and user-owned")),
            }
        }
        Ok(())
    }

    pub fn check_registry(&self, directory: &Path) -> Result<(), DiagnosticError> {
        let extensions = self
            .destination
            .parent()
            .ok_or(DiagnosticError("Missing extension parent"))?;
        let shell = extensions
            .parent()
            .ok_or(DiagnosticError("Missing Shell directory"))?;
        if overlap(directory, shell) || overlap(directory, &self.workspace_parent) {
            return Err(DiagnosticError(
                "Registry overlaps Shell or package workspace",
            ));
        }
        Ok(())
    }

    /// Create only the checked user extension parent and private workspace.
    /// Caller holds the registry lock and has established offline eligibility.
    pub fn allocate(&self, uuid: &ExtensionUuid) -> Result<(), Box<dyn std::error::Error>> {
        self.check_workspace(uuid)?;
        let extensions = self
            .destination
            .parent()
            .ok_or("Missing extension parent")?;
        let shell = extensions.parent().ok_or("Missing Shell directory")?;
        for (path, private) in [
            (shell.to_owned(), false),
            (extensions.to_owned(), false),
            (self.workspace_parent.clone(), true),
            (self.workspace(uuid), true),
        ] {
            checked_directory(&path, false)?;
            match DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
                Err(error) => return Err(error.into()),
            }
            let meta = fs::symlink_metadata(&path)?;
            if !trusted_directory(&meta)
                || meta.uid() != nix::unistd::geteuid().as_raw()
                || (private && meta.mode() & 0o077 != 0)
            {
                return Err("Untrusted allocated directory".into());
            }
            File::open(&path)?.sync_all()?;
            File::open(path.parent().ok_or("Missing directory parent")?)?.sync_all()?;
        }
        self.check_workspace(uuid)?;
        Ok(())
    }

    /// Compare recorded logical paths against the same checked XDG base.
    /// Do not canonicalize arbitrary untrusted installed-tree symlinks.
    pub fn matches_destination(&self, path: &Path) -> bool {
        checked_directory(path, true).is_ok_and(|resolved| resolved == self.destination)
            && fs::symlink_metadata(path).is_ok_and(|meta| {
                trusted_directory(&meta) && meta.uid() == nix::unistd::geteuid().as_raw()
            })
    }
}

/// This is a diagnostic snapshot, not a race-free filesystem authorization.
/// Even a broken symlink at the final component is reported as unexpected.
pub fn presence(path: &Path) -> io::Result<Presence> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => Ok(Presence::Directory),
        Ok(_) => Ok(Presence::Unexpected),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Presence::Missing),
        Err(error) => Err(error),
    }
}

/// Refuse observed catalog, system or official-update conflicts. This is a
/// snapshot of the resolved paths, not proof of a safe session or authority
/// to replace files. Unknown local observations always fail. Only explicit
/// rollback of a recorded tree may tolerate unknown remote catalog status.
pub fn check_ownership(
    paths: &ExtensionPaths,
    catalog: Result<CatalogStatus, CatalogError>,
    running: Result<Option<RunningExtension>, DiagnosticError>,
    allow_unknown_catalog: bool,
) -> Result<(), DiagnosticError> {
    match catalog {
        Ok(CatalogStatus::NotFound) => {}
        Ok(CatalogStatus::Listed) => {
            return Err(DiagnosticError("UUID listed in official catalog"));
        }
        Err(_) if allow_unknown_catalog => {}
        Err(_) => return Err(DiagnosticError("Official catalog status unknown")),
    }
    for path in paths.system.iter().chain(&paths.pending) {
        if presence(path).map_err(|_| DiagnosticError("Cannot check conflict path"))?
            != Presence::Missing
        {
            return Err(DiagnosticError(
                "System extension or official pending update exists",
            ));
        }
    }
    if running?.is_some_and(|info| {
        info.system || info.path != paths.user || info.pending_update != Some(false)
    }) {
        return Err(DiagnosticError(
            "Shell ownership, path or update flag conflicts or is unknown",
        ));
    }
    Ok(())
}

fn check_entrypoint(path: &Path) -> Result<(), DiagnosticError> {
    if !fs::symlink_metadata(path.join("extension.js"))
        .is_ok_and(|meta| meta.is_file() && meta.len() > 0)
    {
        return Err(DiagnosticError("Missing or invalid root extension.js"));
    }
    Ok(())
}

/// Create a read-only snapshot for explicit adoption. Not a mutation gate.
pub fn adoption_snapshot(uuid: &ExtensionUuid) -> Result<InstalledIdentity, DiagnosticError> {
    let paths = ExtensionPaths::resolve(uuid)?;
    check_ownership(&paths, catalog_status(uuid), running_extension(uuid), false)?;
    let path = paths.installation_layout(uuid)?.destination;
    installed_metadata(&path, uuid)?;
    check_entrypoint(&path)?;
    let fingerprint = fingerprint_installed(&path)
        .map_err(|_| DiagnosticError("Cannot fingerprint installed tree"))?;
    Ok(InstalledIdentity {
        path,
        fingerprint: crate::source::Sha256Digest::from_bytes(fingerprint),
        asset: None,
    })
}

/// Installed ownership diagnostics; never grants mutation permission.
#[derive(Debug, PartialEq, Eq)]
pub enum InstalledStatus {
    Absent,
    Unmanaged,
    Matches,
    Changed,
    MissingRecorded,
    PathMismatch,
}

impl fmt::Display for InstalledStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Absent => "no installed files recorded or found",
            Self::Unmanaged => "installed files not adopted or managed",
            Self::Matches => "matches recorded local fingerprint",
            Self::Changed => "conflict: installed files changed",
            Self::MissingRecorded => "conflict: recorded installation missing",
            Self::PathMismatch => "conflict: installed path differs from record",
        })
    }
}

pub fn installed_status(
    path: &Path,
    uuid: &ExtensionUuid,
    recorded: Option<&InstalledIdentity>,
) -> Result<InstalledStatus, DiagnosticError> {
    let path = normalized_absolute(path).map_err(|_| DiagnosticError("Invalid installed path"))?;
    if path.file_name() != Some(OsStr::new(uuid.as_str())) {
        return Err(DiagnosticError("Installed path does not match UUID"));
    }
    if recorded.is_some_and(|record| {
        record.path != path
            && !checked_directory(&path, true)
                .and_then(|resolved| {
                    checked_directory(&record.path, true).map(|recorded| resolved == recorded)
                })
                .unwrap_or(false)
    }) {
        return Ok(InstalledStatus::PathMismatch);
    }
    match presence(&path).map_err(|_| DiagnosticError("Cannot inspect installed path"))? {
        Presence::Missing => Ok(if recorded.is_some() {
            InstalledStatus::MissingRecorded
        } else {
            InstalledStatus::Absent
        }),
        Presence::Unexpected => Err(DiagnosticError("Unexpected installed path type")),
        Presence::Directory => {
            let Some(record) = recorded else {
                return Ok(InstalledStatus::Unmanaged);
            };
            installed_metadata(&path, uuid)?;
            let fingerprint = fingerprint_installed(&path)
                .map_err(|_| DiagnosticError("Cannot fingerprint installed tree"))?;
            Ok(if &fingerprint == record.fingerprint.as_bytes() {
                InstalledStatus::Matches
            } else {
                InstalledStatus::Changed
            })
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct InstalledMetadata {
    uuid: ExtensionUuid,
    pub version: Option<serde_json::Number>,
    #[serde(rename = "version-name")]
    pub version_name: Option<String>,
    #[serde(rename = "shell-version")]
    pub shell_versions: Vec<String>,
}

pub fn installed_metadata(
    path: &Path,
    uuid: &ExtensionUuid,
) -> Result<InstalledMetadata, DiagnosticError> {
    if presence(path).ok() != Some(Presence::Directory) {
        return Err(DiagnosticError("Extension directory missing or unexpected"));
    }
    let path = path.join("metadata.json");
    if !fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
        return Err(DiagnosticError("Expected regular installed metadata file"));
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(path)
        .map_err(|_| DiagnosticError("Cannot open installed metadata"))?;
    let meta = file
        .metadata()
        .map_err(|_| DiagnosticError("Cannot inspect installed metadata"))?;
    if !meta.is_file() || meta.len() > MAX_METADATA {
        return Err(DiagnosticError(
            "Installed metadata is not a bounded regular file",
        ));
    }
    let mut bytes = Vec::new();
    file.take(MAX_METADATA + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| DiagnosticError("Cannot read installed metadata"))?;
    if bytes.len() as u64 > MAX_METADATA {
        return Err(DiagnosticError("Installed metadata exceeds size limit"));
    }
    let metadata: InstalledMetadata = serde_json::from_slice(&bytes)
        .map_err(|_| DiagnosticError("Invalid installed metadata"))?;
    if &metadata.uuid != uuid
        || metadata.shell_versions.is_empty()
        || metadata.shell_versions.iter().any(String::is_empty)
    {
        return Err(DiagnosticError("Installed UUID or shell-version mismatch"));
    }
    Ok(metadata)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adoption_entrypoint_must_be_nonempty_regular_file() {
        let path =
            std::env::temp_dir().join(format!("extstream-entrypoint-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(path.clone());
        let entry = path.join("extension.js");
        assert!(check_entrypoint(&path).is_err());
        fs::write(&entry, b"").unwrap();
        assert!(check_entrypoint(&path).is_err());
        fs::write(&entry, b"code").unwrap();
        assert!(check_entrypoint(&path).is_ok());
        fs::remove_file(&entry).unwrap();
        std::os::unix::fs::symlink("/dev/null", &entry).unwrap();
        assert!(check_entrypoint(&path).is_err());
    }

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
    fn resolves_xdg_paths_and_checks_pending_in_all_data_dirs() {
        let uuid = "test@example.org".parse().unwrap();
        let paths = ExtensionPaths::from_environment(
            &uuid,
            Some(OsStr::new("relative")),
            Some(OsStr::new("/home/test")),
            Some(OsStr::new("/usr/share:/opt/share:/usr/share")),
        )
        .unwrap();
        assert_eq!(
            paths.user,
            PathBuf::from("/home/test/.local/share/gnome-shell/extensions/test@example.org")
        );
        assert_eq!(paths.system.len(), 2);
        assert_eq!(paths.pending.len(), 3);
        assert_eq!(
            paths.pending[2],
            PathBuf::from("/opt/share/gnome-shell/extension-updates/test@example.org")
        );
        assert!(
            ExtensionPaths::from_environment(
                &uuid,
                Some(OsStr::new("/data")),
                None,
                Some(OsStr::new("relative:/usr/share"))
            )
            .is_err()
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

    #[test]
    fn installation_layout_checks_aliases_and_does_not_create_directories() {
        use std::os::unix::fs::PermissionsExt;
        let home = PathBuf::from(std::env::var_os("HOME").expect("test HOME"));
        let base = fs::canonicalize(home)
            .unwrap()
            .join(format!("extstream-layout-test-{}", std::process::id()));
        fs::create_dir(&base).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(base.clone());
        let data = base.join("data");
        fs::create_dir(&data).unwrap();
        let alias = base.join("alias");
        std::os::unix::fs::symlink(&data, &alias).unwrap();
        let uuid = "test@example.org".parse().unwrap();
        let mut paths = ExtensionPaths::from_environment(
            &uuid,
            Some(alias.as_os_str()),
            None,
            Some(base.join("system").as_os_str()),
        )
        .unwrap();
        let layout = paths.installation_layout(&uuid).unwrap();
        assert_eq!(
            layout.destination,
            data.join("gnome-shell/extensions/test@example.org")
        );
        assert_eq!(layout.workspace_parent, data.join("extstream"));
        assert!(!layout.workspace_parent.exists());
        assert!(!data.join("gnome-shell").exists());
        let unsafe_dir = base.join("unsafe");
        fs::create_dir(&unsafe_dir).unwrap();
        fs::set_permissions(&unsafe_dir, fs::Permissions::from_mode(0o777)).unwrap();
        std::os::unix::fs::symlink(&data, unsafe_dir.join("link")).unwrap();
        let indirect = base.join("indirect");
        std::os::unix::fs::symlink(unsafe_dir.join("link"), &indirect).unwrap();
        assert!(checked_directory(&indirect, true).is_err());
        let system = base.join("system");
        fs::create_dir(&system).unwrap();
        let relative = system.join("share");
        std::os::unix::fs::symlink("../data", &relative).unwrap();
        assert_eq!(checked_directory(&relative, true).unwrap(), data);
        assert!(checked_directory(&relative, false).is_err());
        assert!(checked_directory(&system.join("../data"), true).is_err());
        let unsafe_parent = system.join("unsafe-parent");
        std::os::unix::fs::symlink("../unsafe/../data", &unsafe_parent).unwrap();
        assert!(checked_directory(&unsafe_parent, true).is_err());
        let missing_parent = system.join("missing-parent");
        std::os::unix::fs::symlink("../missing/../data", &missing_parent).unwrap();
        assert!(checked_directory(&missing_parent, true).is_err());
        let cycle = base.join("cycle");
        std::os::unix::fs::symlink(&cycle, &cycle).unwrap();
        assert!(checked_directory(&cycle, true).is_err());
        fs::create_dir(data.join("gnome-shell")).unwrap();
        std::os::unix::fs::symlink(&base, data.join("gnome-shell/extensions")).unwrap();
        assert!(paths.installation_layout(&uuid).is_err());
        fs::remove_file(data.join("gnome-shell/extensions")).unwrap();
        fs::create_dir(data.join("gnome-shell/extensions")).unwrap();
        fs::create_dir(data.join("gnome-shell/extension-updates")).unwrap();
        let pending = data.join("gnome-shell/extension-updates/test@example.org");
        fs::create_dir(&pending).unwrap();
        assert!(paths.installation_layout(&uuid).is_err());
        fs::remove_dir(&pending).unwrap();
        paths
            .system
            .push(data.join("gnome-shell/extensions/test@example.org"));
        assert!(paths.installation_layout(&uuid).is_err());
        paths.system.pop();
        paths.system.push(data.join("extstream/test@example.org"));
        assert!(paths.installation_layout(&uuid).is_err());
        paths.system.pop();
        fs::create_dir(data.join("extstream")).unwrap();
        fs::set_permissions(data.join("extstream"), fs::Permissions::from_mode(0o777)).unwrap();
        assert!(paths.installation_layout(&uuid).is_err());
    }

    #[test]
    fn catalog_requires_exact_uuid_and_recognizable_absence() {
        let uuid = "test@example.org".parse().unwrap();
        assert_eq!(
            classify(&uuid, 200, br#"{"uuid":"test@example.org"}"#).unwrap(),
            CatalogStatus::Listed
        );
        assert_eq!(
            classify(&uuid, 404, br#"{"detail":"Not found."}"#).unwrap(),
            CatalogStatus::NotFound
        );
        assert!(classify(&uuid, 200, br#"{"uuid":"other@example.org"}"#).is_err());
        assert!(classify(&uuid, 404, b"<html>Not found</html>").is_err());
        assert!(classify(&uuid, 404, br#"{"detail":"proxy unavailable"}"#).is_err());
        assert!(classify(&uuid, 503, br#"{"detail":"Not found."}"#).is_err());
    }
}
