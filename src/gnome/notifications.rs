//! Desktop notification transport and on-demand action registration.

use std::ffi::OsStr;
use std::process::{Command, Stdio};

use crate::source::Sha256Digest;
use crate::state::Source;

use super::filesystem::extension_name;

use super::DiagnosticError;
use super::bus::{bus_call, invalid_reply, require_host_buses, single_reply};

pub const UPDATE_APP: &str = "io.github.Vyachean.Extstream";

/// Submit a single aggregate candidate notification to the already-running
/// desktop notification service. No markup from upstream metadata, activation
/// of a service, actions, or installed-file changes.
pub fn notify_candidates(sources: &[&Source]) -> Result<(), DiagnosticError> {
    let message = candidate_message(sources)?;
    notify_summary("Extension release candidates", &message)
}

fn candidate_message(sources: &[&Source]) -> Result<String, DiagnosticError> {
    if sources.is_empty() || sources.len() > 10 {
        return Err(DiagnosticError::new("Invalid notification candidate count"));
    }
    let mut message = candidate_message_with_names(sources, true);
    if message.len() > 4096 {
        message = candidate_message_with_names(sources, false);
    }
    if message.len() > 4096 {
        return Err(DiagnosticError::new(
            "Candidate notification exceeds size limit",
        ));
    }
    Ok(message)
}

fn candidate_message_with_names(sources: &[&Source], include_names: bool) -> String {
    let mut message = String::from("Release candidates (not downloaded, verified or installed):\n");
    for source in sources {
        let uuid = &source.uuid;
        let identity = if include_names {
            extension_name(source)
                .map_or_else(|| uuid.to_string(), |name| format!("{name} ({uuid})"))
        } else {
            uuid.to_string()
        };
        message.push_str(&format!("• {identity}\n"));
    }
    message
        .push_str("Run extstream check to review. No action or automatic permission was granted.");
    message
}

/// Aggregate persisted health warnings. Only fixed problem descriptions,
/// validated display names and UUIDs enter notification text; no remote
/// messages or tokens.
pub fn notify_health(
    warnings: &[crate::background::HealthWarning],
    sources: &[Source],
) -> Result<(), DiagnosticError> {
    if warnings.is_empty() || warnings.len() > 10 {
        return Err(DiagnosticError::new("Invalid health warning count"));
    }
    let mut message = String::new();
    for warning in warnings {
        match &warning.uuid {
            Some(uuid) => {
                let name = sources
                    .iter()
                    .find(|source| &source.uuid == uuid)
                    .and_then(extension_name);
                let identity =
                    name.map_or_else(|| uuid.to_string(), |name| format!("{name} ({uuid})"));
                message.push_str(&format!(
                    "{identity}: {}. Inspect extstream doctor {uuid}.\n",
                    warning.problem
                ));
            }
            None => message.push_str(&format!("{}. Inspect extstream status.\n", warning.problem)),
        }
    }
    notify_summary("Extstream updates need attention", message.trim_end())
}

pub fn notify_delivery_conflicts(count: usize) -> Result<(), DiagnosticError> {
    if count == 0 || count > 10 {
        return Err(DiagnosticError::new("Invalid delivery warning count"));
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
        return Err(DiagnosticError::new(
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
        return Err(DiagnosticError::new(
            "Invalid desktop notification acknowledgement",
        ));
    }
    Ok(())
}

/// Confirm the user bus knows the on-demand handler. Newly created
/// service directories may not have been watched when the bus started.
pub fn notification_handler_available() -> Result<(), DiagnosticError> {
    if notification_handler_registered()? {
        Ok(())
    } else {
        Err(DiagnosticError::new(
            "Update notification handler is not registered; run extstream setup",
        ))
    }
}

pub fn notification_handler_registered() -> Result<bool, DiagnosticError> {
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
    Ok(names.iter().any(|name| name.as_str() == Some(UPDATE_APP)))
}

pub fn notification_handler_active() -> Result<bool, DiagnosticError> {
    require_host_buses()?;
    let reply = bus_call(
        "--user",
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "NameHasOwner",
        &["s", UPDATE_APP],
    )?;
    single_reply(&reply, "b")?
        .as_bool()
        .ok_or_else(invalid_reply)
}

pub fn reload_notification_registration() -> Result<(), DiagnosticError> {
    reload_notification_bus()?;
    notification_handler_available()
}

pub fn reload_notification_bus() -> Result<(), DiagnosticError> {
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
        .map_err(|_| DiagnosticError::new("Cannot refresh user D-Bus service registration"))?;
    if !status.success() {
        return Err(DiagnosticError::new("User D-Bus service reload failed"));
    }
    Ok(())
}

/// GNOME GTK notifications support app.* actions that activate a desktop
/// application after this short-lived checking process has exited.
pub fn notify_update(
    source: &Source,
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
        return Err(DiagnosticError::new("Invalid notification version tag"));
    }
    let uuid = &source.uuid;
    let label =
        extension_name(source).map_or_else(|| uuid.to_string(), |name| format!("{name} ({uuid})"));
    let notification = format!(
        "{{'title': <'Extension update available'>, 'body': <'{label}: {tag} available. GNOME applies queued files after normal logout and login. No new rollback backup.'>, 'buttons': <[{{'label': <'Update'>, 'action': <'app.update'>, 'target': <'{token}'>}}]>}}"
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
        .map_err(|_| DiagnosticError::new("Cannot send update notification"))?;
    if !output.status.success() || output.stdout != b"()\n" {
        return Err(DiagnosticError::new(
            "Actionable GNOME notification not accepted; inspect setup",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidate_summary_lists_fallback_uuids_and_disclaims_package_state() {
        let source: Source = serde_json::from_value(serde_json::json!({
            "uuid": "sample@example.org",
            "repository": {
                "repository_id": 1,
                "owner_id": 2,
                "url": "https://github.com/example/sample"
            },
            "asset_name": "sample.zip",
            "release_tag": "v2",
            "accepted_asset": {
                "release_id": 3,
                "asset_id": 4,
                "digest": format!("sha256:{}", "00".repeat(32))
            }
        }))
        .unwrap();
        let mut second = source.clone();
        second.uuid = "another@example.org".parse().unwrap();
        let message = candidate_message(&[&source, &second]).unwrap();
        assert!(message.contains("sample@example.org"));
        assert!(message.contains("another@example.org"));
        assert!(message.contains("not downloaded, verified or installed"));
        assert!(message.contains("No action or automatic permission was granted"));
        assert!(candidate_message(&[]).is_err());
    }
}
