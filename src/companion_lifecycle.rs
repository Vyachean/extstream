//! Explicit companion setup and unsetup, composed with scheduling integration.
//!
//! Every refusal happens before the first mutation, under the existing registry
//! background lock. Only explicit `setup` and `unsetup` change the companion;
//! `resume`, implicit offers, migration and `pause` never do. Nothing here
//! enables the extension, changes its settings or claims hot reload: GNOME Shell
//! applies a changed companion at its next ordinary restart or login.

use std::error::Error;
use std::path::Path;

use extstream::companion_bundle;
use extstream::companion_install::{self, Context, Pending, Plan};
use extstream::companion_location;
use extstream::gnome::{self, ExtensionPaths, RunningExtension};
use extstream::source::ExtensionUuid;
use extstream::state::Registry;

use super::{mutation, setup};

type Failure = Box<dyn Error>;

const APPLIED_LATER: &str = "GNOME Shell applies this change at its next ordinary restart or login; Extstream does not enable the extension or hot-reload it.";

/// Install or refresh the companion from the verified bundled package, then
/// configure scheduling as `resume` does. A scheduling failure after a companion
/// change reports that the companion is current and that only scheduling needs a retry.
pub(super) fn explicit_setup() -> Result<(), Failure> {
    let result = install_then_schedule();
    if result.is_err() {
        setup::report_configure_failure();
    }
    result
}

fn install_then_schedule() -> Result<(), Failure> {
    setup::scheduling_preflight()?;
    let uuid = companion_uuid()?;
    let paths = ExtensionPaths::resolve(&uuid)?;
    let destination = paths.installation_layout(&uuid)?.destination;
    // The package is verified before any companion or scheduling write.
    let installation = companion_location::running()?;
    let package = companion_location::read_package(installation.package())?;
    let bundle = companion_bundle::verify(&package)?;

    let registry = Registry::open_default_write()?;
    let session = registry.background()?;
    // Scheduling files may change between the first check and the lock. Repeat
    // the read-only check before any companion recovery or installation.
    setup::scheduling_preflight()?;
    refuse_registry_conflicts(&registry, &uuid)?;
    refuse_workspace_conflicts(&paths, &uuid)?;
    refuse_shell_conflicts(&uuid, &destination)?;
    let ctx = Context::from_environment()?;
    recover_companion(&ctx)?;
    companion_install::preflight_install(&ctx, &installation)?;
    let plan = companion_install::install_or_refresh(&ctx, &bundle, &installation)?;
    let state = match plan {
        Plan::Install => "installed",
        Plan::Refresh => "refreshed",
        Plan::Unchanged => "already current",
        Plan::Remove | Plan::Absent => return Err("Unexpected companion plan during setup".into()),
    };
    println!(
        "Companion {state} at {} (package {}).",
        destination.display(),
        bundle.version()
    );
    println!("{APPLIED_LATER}");
    if let Err(error) = setup::configure_locked(&session, setup::SetupMode::Resume, true) {
        return Err(format!(
            "Companion {state}, but scheduling was not confirmed: {error}. Resolve it, then retry extstream resume; the companion needs no retry."
        )
        .into());
    }
    Ok(())
}

/// Remove scheduling, then the recognized companion. Extension data, settings
/// and the registry stay. The package is not needed for removal.
pub(super) fn explicit_unsetup() -> Result<(), Failure> {
    // Read-only scheduling check first: a competing or customized integration
    // refuses before any companion recovery can mutate anything.
    setup::removal_check()?;
    let uuid = companion_uuid()?;
    let paths = ExtensionPaths::resolve(&uuid)?;
    let destination = paths.installation_layout(&uuid)?.destination;
    let registry = Registry::open_default_write()?;
    let session = registry.background()?;
    refuse_registry_conflicts(&registry, &uuid)?;
    refuse_workspace_conflicts(&paths, &uuid)?;
    refuse_shell_conflicts(&uuid, &destination)?;
    let ctx = Context::from_environment()?;
    refuse_unknown_companion_before_recovery(&ctx)?;
    recover_companion(&ctx)?;
    // Refuse an unknown or tampered companion before pausing any schedule.
    companion_install::preflight_remove(&ctx)?;
    setup::pause_locked(&session, true)?;
    let plan = companion_install::remove(&ctx).map_err(|error| {
        Failure::from(format!(
            "Scheduling integration was removed, but the companion was not: {error}. Retry extstream unsetup after resolving it; scheduling needs no retry."
        ))
    })?;
    match plan {
        Plan::Remove => println!("Companion removed from {}.", destination.display()),
        Plan::Absent => println!("No recognized companion was installed."),
        Plan::Install | Plan::Refresh | Plan::Unchanged => {
            return Err("Unexpected companion plan during unsetup".into());
        }
    }
    println!("{APPLIED_LATER}");
    Ok(())
}

fn companion_uuid() -> Result<ExtensionUuid, Failure> {
    companion_install::UUID
        .parse()
        .map_err(|_| "The fixed companion UUID is invalid".into())
}

/// Complete recorded companion work under the lock, or refuse with its state.
fn recover_companion(ctx: &Context) -> Result<(), Failure> {
    if companion_install::pending(ctx)? != Pending::Clear {
        companion_install::recover(ctx)?;
    }
    Ok(())
}

/// With no recorded work, an unknown or tampered companion is refused before
/// recovery runs. Recorded work is left to recovery, which checks each step.
fn refuse_unknown_companion_before_recovery(ctx: &Context) -> Result<(), Failure> {
    if companion_install::pending(ctx)? == Pending::Clear {
        companion_install::preflight_remove(ctx)?;
    }
    Ok(())
}

/// The fixed companion UUID must not be a tracked source or have recorded work.
fn refuse_registry_conflicts(registry: &Registry, uuid: &ExtensionUuid) -> Result<(), Failure> {
    if registry.list()?.iter().any(|source| source.uuid == *uuid) {
        return Err("The companion UUID is a registered source; stop tracking it before changing the companion".into());
    }
    if registry.pending_delivery(uuid)?.is_some() {
        return Err("A native delivery for the companion UUID is pending; resolve it first".into());
    }
    if registry.pending_intent()?.is_some() {
        return Err("A pending source transaction must be resolved first; inspect extstream doctor, then recover --dry-run".into());
    }
    Ok(())
}

/// A source workspace, staging slot or previous tree for the companion UUID is
/// recovery ownership of a tracked source, not companion state.
fn refuse_workspace_conflicts(paths: &ExtensionPaths, uuid: &ExtensionUuid) -> Result<(), Failure> {
    let layout = paths.installation_layout(uuid)?;
    layout.check_workspace(uuid)?;
    mutation::require_empty_staging(&layout.staging(uuid))?;
    companion_install::check_previous_absent(paths, uuid)?;
    Ok(())
}

fn refuse_shell_conflicts(uuid: &ExtensionUuid, destination: &Path) -> Result<(), Failure> {
    check_shell_report(gnome::running_extension(uuid)?.as_ref(), destination)
}

/// An absent report is clean. A report on any other path, a system copy, or a
/// pending or unknown update state is refused: the change could not be verified
/// by a restart.
fn check_shell_report(
    running: Option<&RunningExtension>,
    destination: &Path,
) -> Result<(), Failure> {
    let Some(info) = running else {
        return Ok(());
    };
    // Only a known "no pending update" is accepted; unknown state is refused.
    if info.system || info.path.as_path() != destination || info.pending_update != Some(false) {
        return Err("GNOME Shell reports the companion UUID on an unexpected path or with a pending update; resolve it at the next Shell restart, then retry".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn report(path: &str, system: bool, pending: Option<bool>) -> RunningExtension {
        RunningExtension {
            path: PathBuf::from(path),
            system,
            state: "ENABLED",
            enabled: Some(true),
            pending_update: pending,
            version: None,
            version_name: None,
        }
    }

    #[test]
    fn absent_shell_report_is_clean() {
        assert!(
            check_shell_report(
                None,
                Path::new("/home/u/.local/share/gnome-shell/extensions/x")
            )
            .is_ok()
        );
    }

    #[test]
    fn shell_report_at_the_recognized_destination_is_accepted() {
        let destination = Path::new("/home/u/.local/share/gnome-shell/extensions/x");
        let info = report(
            "/home/u/.local/share/gnome-shell/extensions/x",
            false,
            Some(false),
        );
        assert!(check_shell_report(Some(&info), destination).is_ok());
    }

    #[test]
    fn unexpected_system_or_pending_shell_reports_are_refused() {
        let destination = Path::new("/home/u/.local/share/gnome-shell/extensions/x");
        for info in [
            report("/usr/share/gnome-shell/extensions/x", false, Some(false)),
            report(
                "/home/u/.local/share/gnome-shell/extensions/x",
                true,
                Some(false),
            ),
            report(
                "/home/u/.local/share/gnome-shell/extensions/x",
                false,
                Some(true),
            ),
            report("/home/u/other/x", false, None),
            // Unknown pending state at the recognized destination is not clean.
            report("/home/u/.local/share/gnome-shell/extensions/x", false, None),
        ] {
            assert!(
                check_shell_report(Some(&info), destination).is_err(),
                "{:?}",
                info.path
            );
        }
    }
}
