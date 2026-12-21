//! User-manager environment and unit search-path observations.
//! Scheduling has a config-root constraint distinct from manual delivery.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use super::DiagnosticError;
use super::bus::{bus_call, invalid_reply, require_host_buses, single_reply, variant};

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

fn parse_environment(entries: Vec<String>) -> Result<BTreeMap<String, String>, DiagnosticError> {
    let mut environment = BTreeMap::new();
    for entry in entries {
        let (key, value) = entry.split_once('=').ok_or_else(invalid_reply)?;
        if environment
            .insert(key.to_owned(), value.to_owned())
            .is_some()
        {
            return Err(invalid_reply());
        }
    }
    Ok(environment)
}

fn manager_environment() -> Result<BTreeMap<String, String>, DiagnosticError> {
    parse_environment(manager_strings("Environment")?)
}

pub(super) fn require_manager_environment() -> Result<(), DiagnosticError> {
    let environment = manager_environment()?;
    for key in ["HOME", "XDG_DATA_HOME", "XDG_DATA_DIRS", "XDG_STATE_HOME"] {
        let value = environment.get(key).map(OsStr::new);
        let local = std::env::var_os(key);
        if local.as_deref() != value {
            return Err(DiagnosticError::new(match key {
                "HOME" => "Session and systemd user manager HOME differ",
                "XDG_DATA_HOME" => "Session and systemd user manager XDG_DATA_HOME differ",
                "XDG_DATA_DIRS" => "Session and systemd user manager XDG_DATA_DIRS differ",
                _ => "Session and systemd user manager XDG_STATE_HOME differ",
            }));
        }
    }
    Ok(())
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
    let environment = manager_environment()?;
    let configured = environment.get("XDG_CONFIG_HOME").map(String::as_str);
    let home = Path::new(environment.get("HOME").ok_or_else(invalid_reply)?);
    if !home.is_absolute() || !same_config_path(config, &effective_config(home, configured)) {
        return Err(DiagnosticError::new(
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
        return Err(DiagnosticError::new(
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
                    return Err(DiagnosticError::new(
                        "Competing systemd unit path; inspect existing Extstream units before setup",
                    ));
                }
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn manager_environment_refuses_malformed_and_duplicate_entries() {
        assert!(parse_environment(vec!["HOME".into()]).is_err());
        assert!(parse_environment(vec!["HOME=/first".into(), "HOME=/second".into()]).is_err());
        let environment =
            parse_environment(vec!["HOME=/home/user".into(), "VAR=a=b".into()]).unwrap();
        assert_eq!(environment.get("VAR").map(String::as_str), Some("a=b"));
    }

    #[test]
    fn config_root_normalizes_unset_or_relative_values() {
        let home = Path::new("/home/user");
        assert_eq!(effective_config(home, None), home.join(".config"));
        assert_eq!(
            effective_config(home, Some("relative")),
            home.join(".config")
        );
        assert_eq!(
            effective_config(home, Some("/other/config")),
            PathBuf::from("/other/config")
        );
    }
}
