//! Bounded host D-Bus calls, response parsing and host-bus identity checks.

use std::ffi::OsStr;
use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;

use serde_json::Value;

use super::DiagnosticError;

const MAX_BUS_REPLY: u64 = 2 * 1024 * 1024;
const MAX_BUS_ERROR: u64 = 4096;

pub(super) fn invalid_reply() -> DiagnosticError {
    DiagnosticError::new("Unexpected GNOME D-Bus response")
}

pub(super) fn bus_call(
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
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|_| DiagnosticError::new("Cannot launch host busctl"))?;
    let mut bytes = Vec::new();
    let stderr = child.stderr.take().expect("piped stderr");
    let stderr_reader = thread::spawn(move || {
        let mut error = Vec::new();
        let result = stderr.take(MAX_BUS_ERROR + 1).read_to_end(&mut error);
        (result, error)
    });
    let result = child
        .stdout
        .take()
        .expect("piped stdout")
        .take(MAX_BUS_REPLY + 1)
        .read_to_end(&mut bytes);
    if result.is_err() || bytes.len() as u64 > MAX_BUS_REPLY {
        let _ = child.kill();
        let _ = child.wait();
        return Err(DiagnosticError::new(
            "Host D-Bus response unreadable or too large",
        ));
    }
    let (result, error) = stderr_reader
        .join()
        .map_err(|_| DiagnosticError::new("Cannot read host bus diagnostic"))?;
    if result.is_err() || error.len() as u64 > MAX_BUS_ERROR {
        let _ = child.kill();
        let _ = child.wait();
        return Err(DiagnosticError::new(
            "Host D-Bus call failed; diagnostic exceeded limit",
        ));
    }
    if !child
        .wait()
        .map_err(|_| DiagnosticError::new("Cannot wait for busctl"))?
        .success()
    {
        // Never print raw busctl stderr: it can contain paths or arbitrary
        // service-provided text. Map only known protocol outcomes to labels.
        let text = String::from_utf8_lossy(&error);
        let reason = if text.contains("NoReply") || text.contains("Timed out") {
            "timed out"
        } else if text.contains("ServiceUnknown") || text.contains("NameHasNoOwner") {
            "service unavailable"
        } else if text.contains("AccessDenied") {
            "access denied"
        } else {
            "call failed"
        };
        eprintln!("Host D-Bus phase {interface}.{method} at {destination}: {reason}.");
        return Err(DiagnosticError::new(
            "Host D-Bus request failed; see phase diagnostic",
        ));
    }
    serde_json::from_slice(&bytes).map_err(|_| invalid_reply())
}

pub(super) fn variant<'a>(value: &'a Value, kind: &str) -> Result<&'a Value, DiagnosticError> {
    if value.get("type").and_then(Value::as_str) != Some(kind) {
        return Err(invalid_reply());
    }
    value.get("data").ok_or_else(invalid_reply)
}

pub(super) fn single_reply<'a>(value: &'a Value, kind: &str) -> Result<&'a Value, DiagnosticError> {
    let values = variant(value, kind)?.as_array().ok_or_else(invalid_reply)?;
    match values.as_slice() {
        [value] => Ok(value),
        _ => Err(invalid_reply()),
    }
}

pub(super) fn require_host_buses() -> Result<(), DiagnosticError> {
    let uid = nix::unistd::geteuid().as_raw();
    let runtime = format!("/run/user/{uid}");
    let address = format!("unix:path={runtime}/bus");
    if std::env::var_os("XDG_RUNTIME_DIR").as_deref() != Some(OsStr::new(&runtime))
        || std::env::var_os("DBUS_SESSION_BUS_ADDRESS")
            .is_some_and(|value| value != OsStr::new(&address))
        || std::env::var_os("DBUS_SYSTEM_BUS_ADDRESS").is_some()
    {
        return Err(DiagnosticError::new(
            "Use the normal host user and system buses",
        ));
    }
    Ok(())
}
