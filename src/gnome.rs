//! GNOME catalog, session and installed-file diagnostics.

use std::borrow::Cow;
use std::fmt;

mod bus;
mod catalog;
mod filesystem;
mod notifications;
mod session;
mod systemd;

pub use catalog::{CatalogError, CatalogStatus, catalog_status};
pub use filesystem::{
    ExtensionPaths, InstallationLayout, InstalledMetadata, InstalledStatus, Presence,
    adoption_snapshot, check_ownership, extension_name, installed_metadata, installed_status,
    presence, setup_directory, setup_path,
};
pub(crate) use filesystem::{check_state_directory, registry_directory};
pub use notifications::{
    UPDATE_APP, notification_handler_active, notification_handler_available,
    notification_handler_registered, notify_candidates, notify_delivery_conflicts, notify_health,
    notify_update, reload_notification_bus, reload_notification_registration,
};
pub use session::{
    RunningExtension, graphical_major, native_update_policy, offline_major,
    offline_session_candidate, running_extension, running_uuids, session_types,
    shell_processes_present, shell_services_present, shell_version, stable_major,
};
pub use systemd::check_setup_config;

#[derive(Debug)]
pub struct DiagnosticError(Cow<'static, str>);

impl DiagnosticError {
    pub const fn new(message: &'static str) -> Self {
        Self(Cow::Borrowed(message))
    }

    pub fn new_owned(message: String) -> Self {
        Self(Cow::Owned(message))
    }
}

impl fmt::Display for DiagnosticError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DiagnosticError {}
