//! Read-only diagnostic commands.

use std::ffi::OsStr;

use extstream::gnome;
use extstream::source::ExtensionUuid;
use extstream::state::Registry;

use super::{parse, staging_nonempty};

pub(super) fn catalog_status(uuid: &OsStr) -> Result<(), Box<dyn std::error::Error>> {
    let uuid: ExtensionUuid = parse(uuid).ok_or("Invalid extension UUID")?;
    match gnome::catalog_status(&uuid)? {
        gnome::CatalogStatus::Listed => println!("{uuid}: listed in official GNOME catalog"),
        gnome::CatalogStatus::NotFound => println!("{uuid}: not found in official GNOME catalog"),
    }
    Ok(())
}

pub(super) fn doctor(uuid: Option<&OsStr>) -> Result<(), Box<dyn std::error::Error>> {
    let uuid = uuid
        .map(|value| parse::<ExtensionUuid>(value).ok_or("Invalid extension UUID"))
        .transpose()?;
    let mut incomplete = false;
    let pending = Registry::open_default().and_then(|registry| registry.pending_intent());
    match &pending {
        Ok(Some(intent)) => {
            println!(
                "Pending transaction: {} ({:?})",
                intent.before.uuid, intent.operation
            );
            incomplete = true;
        }
        Ok(None) => {}
        Err(error) => {
            println!("Transaction state: unknown ({error})");
            incomplete = true;
        }
    }
    match gnome::session_types() {
        Ok(types) => println!("Logind session types: {types:?} (diagnostic only)"),
        Err(error) => {
            println!("Logind session types: unknown ({error})");
            incomplete = true;
        }
    }
    match gnome::shell_services_present() {
        Ok(present) => println!("Shell/preferences bus services present: {present}"),
        Err(error) => {
            println!("Shell/preferences bus services: unknown ({error})");
            incomplete = true;
        }
    }
    match gnome::shell_processes_present() {
        Ok(present) => println!("Shell/GJS processes present: {present}"),
        Err(error) => {
            println!("Shell/GJS processes: unknown ({error})");
            incomplete = true;
        }
    }
    match gnome::offline_session_candidate() {
        Ok(candidate) => println!("Offline session candidate: {candidate} (diagnostic only)"),
        Err(error) => {
            println!("Offline session candidate: unknown ({error})");
            incomplete = true;
        }
    }
    match gnome::shell_version() {
        Ok(version) => {
            println!("Running GNOME Shell: {version:?}");
            if gnome::stable_major(&version).is_none() {
                println!("Stable supported GNOME major not established.");
                incomplete = true;
            }
        }
        Err(error) => {
            println!("Running GNOME Shell: unknown ({error})");
            incomplete = true;
        }
    }
    if let Some(uuid) = uuid {
        let paths = gnome::ExtensionPaths::resolve(&uuid)?;
        let native = Registry::open_default().and_then(|registry| registry.pending_delivery(&uuid));
        match &native {
            Ok(Some(record)) => {
                println!("Recorded native update: {:?}", record.target.release_tag);
                let observation = paths
                    .bookkeeping_layout(&uuid)
                    .map_err(|error| -> Box<dyn std::error::Error> { error.into() })
                    .and_then(|layout| {
                        layout.check_workspace(&uuid)?;
                        extstream::delivery::status(&layout, record)
                    });
                match observation {
                    Ok(extstream::delivery::DeliveryStatus::Prepared) => {
                        println!(
                            "Native delivery: prepared; preview extstream update {uuid} --dry-run before approving resumption."
                        );
                        incomplete = true;
                    }
                    Ok(extstream::delivery::DeliveryStatus::Pending) => {
                        println!(
                            "Native delivery: pending GNOME startup. Log out and back in normally to apply."
                        );
                    }
                    Ok(extstream::delivery::DeliveryStatus::Applied) => {
                        println!(
                            "Native delivery: observed on disk; run extstream update {uuid} to reconcile."
                        );
                    }
                    Ok(extstream::delivery::DeliveryStatus::Conflict) => {
                        println!(
                            "Native delivery: conflict; preserve installed, pending and staged files."
                        );
                        incomplete = true;
                    }
                    Err(error) => {
                        println!("Native delivery: unknown ({error})");
                        incomplete = true;
                    }
                }
            }
            Ok(None) => {}
            Err(error) => {
                println!("Native delivery record: unknown ({error})");
                incomplete = true;
            }
        }
        for (label, path) in std::iter::once(("User extension", &paths.user))
            .chain(paths.system.iter().map(|path| ("System extension", path)))
            .chain(paths.pending.iter().map(|path| ("Pending update", path)))
        {
            match gnome::presence(path) {
                Ok(presence) => {
                    println!("{label}: {path:?}: {presence}");
                    if label != "User extension"
                        && presence != gnome::Presence::Missing
                        && !(label == "Pending update" && matches!(&native, Ok(Some(_))))
                    {
                        println!("  Conflict: {label} path exists");
                    }
                    if presence == gnome::Presence::Unexpected {
                        incomplete = true;
                    }
                    if label != "Pending update" && presence == gnome::Presence::Directory {
                        match gnome::installed_metadata(path, &uuid) {
                            Ok(metadata) => println!(
                                "  On disk: version {:?}; version-name {:?}; shell-version {:?}",
                                metadata.version, metadata.version_name, metadata.shell_versions
                            ),
                            Err(error) => {
                                println!("  Metadata unknown: {error}");
                                incomplete = true;
                            }
                        }
                    }
                }
                Err(error) => {
                    println!("{label}: {path:?}: unknown ({error})");
                    incomplete = true;
                }
            }
        }
        match paths.installation_layout(&uuid) {
            Ok(layout) => {
                println!("Planned destination: {:?}", layout.destination);
                println!("Planned workspace parent: {:?}", layout.workspace_parent);
                let staging = layout.staging(&uuid);
                println!("Staging: {staging:?}");
                if let Err(error) = layout.check_workspace(&uuid) {
                    println!("Staging workspace unknown or untrusted: {error}");
                    incomplete = true;
                } else {
                    match staging_nonempty(&staging) {
                        Ok(true) if matches!(&pending, Ok(None)) && matches!(&native, Ok(None)) => {
                            println!(
                                "Orphan staging: stop other Extstream operations, inspect and preserve it; move the intact directory outside all GNOME scan roots and managed workspace before retrying."
                            );
                            incomplete = true;
                        }
                        Ok(true) => println!(
                            "Nonempty staging; inspect transaction state before moving any files."
                        ),
                        Ok(false) => println!("Staging absent or empty."),
                        Err(error) => {
                            println!("Staging contents unknown: {error}");
                            incomplete = true;
                        }
                    }
                }
            }
            Err(error) => {
                println!("Installation layout unavailable: {error}");
                incomplete = true;
            }
        }
        match Registry::open_default().and_then(|registry| registry.list()) {
            Ok(sources) => {
                let recorded = sources
                    .iter()
                    .find(|source| source.uuid == uuid)
                    .and_then(|source| source.installed.as_ref());
                match gnome::installed_status(&paths.user, &uuid, recorded) {
                    Ok(status) => {
                        println!("Installed identity: {status}");
                        if matches!(
                            status,
                            gnome::InstalledStatus::Changed
                                | gnome::InstalledStatus::MissingRecorded
                                | gnome::InstalledStatus::PathMismatch
                        ) {
                            println!(
                                "  Preserve local files and recorded state; resolve the discrepancy before updating."
                            );
                        }
                    }
                    Err(error) => {
                        println!("Installed identity: unknown ({error})");
                        incomplete = true;
                    }
                }
            }
            Err(error) => {
                println!("Installed identity: unknown ({error})");
                incomplete = true;
            }
        }
        match gnome::running_extension(&uuid) {
            Ok(Some(info)) => {
                println!(
                    "Shell state: {}; type: {}; path: {:?}; enabled: {:?}; update flag: {:?}",
                    info.state,
                    if info.system { "system" } else { "per-user" },
                    info.path,
                    info.enabled,
                    info.pending_update
                );
                println!(
                    "Shell-reported version: {:?}; version-name {:?}",
                    info.version, info.version_name
                );
                if info.system || info.pending_update == Some(true) {
                    println!("Conflict: Shell reports system ownership or a pending update");
                }
                if info.state == "unknown"
                    || info.enabled.is_none()
                    || info.pending_update.is_none()
                {
                    incomplete = true;
                }
            }
            Ok(None) => println!("Shell state: UUID not reported by running Shell"),
            Err(error) => {
                println!("Shell state: unknown ({error})");
                incomplete = true;
            }
        }
        match gnome::catalog_status(&uuid) {
            Ok(gnome::CatalogStatus::Listed) => println!("Official catalog: listed (conflict)"),
            Ok(gnome::CatalogStatus::NotFound) => {
                println!("Official catalog: not found at time of check")
            }
            Err(error) => {
                println!("Official catalog: unknown ({error})");
                incomplete = true;
            }
        }
    } else {
        match gnome::running_uuids() {
            Ok(uuids) => {
                println!("Extensions reported by Shell: {}", uuids.len());
                for uuid in uuids {
                    println!("  {uuid:?}");
                }
            }
            Err(error) => {
                println!("Extensions reported by Shell: unknown ({error})");
                incomplete = true;
            }
        }
    }
    println!("Read-only diagnostic snapshot; not permission to modify an extension.");
    if incomplete {
        return Err("Diagnostic incomplete; unknown is not absent or inactive".into());
    }
    Ok(())
}
