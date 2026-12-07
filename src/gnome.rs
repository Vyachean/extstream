//! GNOME catalog, session and installed-file diagnostics.

use std::fmt;

mod catalog;
mod filesystem;
mod session;

pub use catalog::{CatalogError, CatalogStatus, catalog_status};
pub use filesystem::{
    ExtensionPaths, InstallationLayout, InstalledMetadata, InstalledStatus, Presence,
    adoption_snapshot, check_ownership, installed_metadata, installed_status, presence,
    setup_directory,
};
pub(crate) use filesystem::{check_state_directory, registry_directory};
pub use session::{
    RunningExtension, UPDATE_APP, check_setup_config, graphical_major, native_update_policy,
    notification_handler_available, notify_candidates, notify_delivery_conflicts, notify_update,
    offline_major, offline_session_candidate, reload_notification_registration, running_extension,
    running_uuids, session_types, shell_processes_present, shell_services_present, shell_version,
    stable_major,
};

#[derive(Debug)]
pub struct DiagnosticError(&'static str);

impl fmt::Display for DiagnosticError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.0)
    }
}

impl std::error::Error for DiagnosticError {}
