//! Publish complete verified packages to GNOME's native pending directory.
use std::fs::File;
use std::path::Path;

use crate::gnome::{self, InstallationLayout, Presence};
use crate::prepare::{fingerprint_delivery, sync_installed};
use crate::source::{ExtensionUuid, Sha256Digest};
use crate::state::{
    BackgroundSession, InstalledIdentity, PendingDelivery, Registry, RegistryTransaction, Source,
};
use crate::transaction::{move_tree, observe_tree};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliveryStatus {
    Prepared,
    Pending,
    Applied,
    Conflict,
}

fn exact(path: &Path) -> Result<Option<Sha256Digest>, Box<dyn std::error::Error>> {
    match gnome::presence(path)? {
        Presence::Missing => Ok(None),
        Presence::Directory => Ok(observe_tree(path)?),
        Presence::Unexpected => Err("Unexpected delivery tree type".into()),
    }
}

/// Classify only recognized trees; missing or partial delivery is not success.
pub fn status(
    layout: &InstallationLayout,
    record: &PendingDelivery,
) -> Result<DeliveryStatus, Box<dyn std::error::Error>> {
    let uuid = &record.before.uuid;
    let old = record
        .before
        .installed
        .as_ref()
        .ok_or("Missing installed identity")?;
    if old.path != layout.destination {
        return Err("Recorded delivery path changed".into());
    }
    let pending = exact(&layout.pending_path(uuid)?)?;
    let staged = exact(&layout.staging(uuid).join("candidate"))?;
    let installed = exact(&layout.destination)?;
    if installed == Some(old.fingerprint) {
        if pending == Some(record.candidate) && staged.is_none() {
            return Ok(DeliveryStatus::Pending);
        }
        if pending.is_none() && staged == Some(record.candidate) {
            return Ok(DeliveryStatus::Prepared);
        }
    }
    if pending.is_none()
        && staged.is_none()
        && installed.is_some()
        && Sha256Digest::from_bytes(fingerprint_delivery(&layout.destination)?) == record.delivered
    {
        return Ok(DeliveryStatus::Applied);
    }
    Ok(DeliveryStatus::Conflict)
}

/// Publish after the approved record is durable. Never overwrite a pending
/// entry or touch the live tree. Caller holds the lock and authorizes source,
/// package, session and paths before calling this low-level operation.
pub fn publish(
    guard: &RegistryTransaction<'_>,
    layout: &InstallationLayout,
    record: &PendingDelivery,
) -> Result<(), Box<dyn std::error::Error>> {
    let candidate = checked_candidate(guard, layout, record)?;
    guard.record_delivery(record)?;
    publish_candidate(layout, record, &candidate)
}

/// Retry only a previously recorded, exact prepared package. The CLI must
/// reauthorize the source and current host layout and obtain fresh consent.
pub fn resume(
    guard: &RegistryTransaction<'_>,
    layout: &InstallationLayout,
    record: &PendingDelivery,
) -> Result<(), Box<dyn std::error::Error>> {
    guard.verify_delivery(record)?;
    guard.sync()?;
    let candidate = checked_candidate(guard, layout, record)?;
    publish_candidate(layout, record, &candidate)
}

fn checked_candidate(
    guard: &RegistryTransaction<'_>,
    layout: &InstallationLayout,
    record: &PendingDelivery,
) -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    let uuid = &record.before.uuid;
    guard.check_layout(layout)?;
    layout.check_workspace(uuid)?;
    let candidate = layout.staging(uuid).join("candidate");
    if status(layout, record)? != DeliveryStatus::Prepared
        || Sha256Digest::from_bytes(fingerprint_delivery(&candidate)?) != record.delivered
    {
        return Err("Prepared delivery identity conflict".into());
    }
    Ok(candidate)
}

fn publish_candidate(
    layout: &InstallationLayout,
    record: &PendingDelivery,
    candidate: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    move_tree(
        candidate,
        &layout.pending_path(&record.before.uuid)?,
        record.candidate,
        None,
    )?;
    Ok(())
}

/// A missing queue is not proof of success. Allow explicit abandonment only
/// when the old tree is exact and any staged candidate is exact or absent.
/// The caller must establish an offline host session before abandonment.
pub fn can_abandon(
    layout: &InstallationLayout,
    record: &PendingDelivery,
) -> Result<bool, Box<dyn std::error::Error>> {
    let uuid = &record.before.uuid;
    let old = record
        .before
        .installed
        .as_ref()
        .ok_or("Missing installed identity")?;
    if old.path != layout.destination
        || exact(&layout.destination)? != Some(old.fingerprint)
        || exact(&layout.pending_path(uuid)?)?.is_some()
        || status(layout, record)? == DeliveryStatus::Applied
    {
        return Ok(false);
    }
    let staged = exact(&layout.staging(uuid).join("candidate"))?;
    Ok(staged.is_none() || staged == Some(record.candidate))
}

/// Clear only bookkeeping. Never remove a staged, installed or pending tree.
/// The caller holds the background lock before acquiring the registry lock.
pub fn abandon(
    guard: &RegistryTransaction<'_>,
    background: &BackgroundSession<'_>,
    layout: &InstallationLayout,
    record: &PendingDelivery,
) -> Result<(), Box<dyn std::error::Error>> {
    guard.check_layout(layout)?;
    layout.check_workspace(&record.before.uuid)?;
    guard.verify_delivery(record)?;
    if !can_abandon(layout, record)? {
        return Err("Delivery cannot be safely abandoned; preserve all files".into());
    }
    let old = record
        .before
        .installed
        .as_ref()
        .ok_or("Missing installed identity")?;
    if Sha256Digest::from_bytes(sync_installed(&layout.destination)?) != old.fingerprint {
        return Err("Installed tree changed during abandonment".into());
    }
    sync_delivery_parents(layout, &record.before.uuid)?;
    if !can_abandon(layout, record)? {
        return Err("Delivery files changed during abandonment".into());
    }
    guard.abandon_delivery(record, background)?;
    Ok(())
}

// Flush the first existing directory so a missing child entry is durable.
// The caller has already checked the managed layout and workspace.
fn sync_existing_ancestor(mut path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    loop {
        match gnome::presence(path)? {
            Presence::Directory => {
                File::open(path)?.sync_all()?;
                return Ok(());
            }
            Presence::Missing => {
                path = path.parent().ok_or("Missing directory ancestor")?;
            }
            Presence::Unexpected => return Err("Unexpected delivery parent type".into()),
        }
    }
}

fn sync_delivery_parents(
    layout: &InstallationLayout,
    uuid: &ExtensionUuid,
) -> Result<(), Box<dyn std::error::Error>> {
    let pending = layout.pending_path(uuid)?;
    let staged = layout.staging(uuid);
    for directory in [
        layout
            .destination
            .parent()
            .ok_or("Missing installed parent")?,
        pending.parent().ok_or("Missing pending parent")?,
        &staged,
    ] {
        sync_existing_ancestor(directory)?;
    }
    Ok(())
}

/// Observe completed ingestion, recording the actual exact installed hash.
/// No extension file mutation takes place during reconciliation.
pub fn reconcile(
    guard: &RegistryTransaction<'_>,
    layout: &InstallationLayout,
    record: &PendingDelivery,
) -> Result<DeliveryStatus, Box<dyn std::error::Error>> {
    guard.check_layout(layout)?;
    layout.check_workspace(&record.before.uuid)?;
    guard.verify_delivery(record)?;
    let observed = status(layout, record)?;
    if observed == DeliveryStatus::Applied {
        let fingerprint = Sha256Digest::from_bytes(sync_installed(&layout.destination)?);
        // GNOME owns ingestion and may not have flushed the removal of
        // its pending directory. Do not clear our durable record until
        // both installed and absent queue entries have been synchronized.
        sync_delivery_parents(layout, &record.before.uuid)?;
        if status(layout, record)? != DeliveryStatus::Applied
            || exact(&layout.destination)? != Some(fingerprint)
        {
            return Err("Delivered files changed during reconciliation".into());
        }
        guard.finish_delivery(
            record,
            InstalledIdentity {
                path: layout.destination.clone(),
                fingerprint,
                asset: Some(record.target.accepted_asset),
            },
        )?;
    }
    Ok(observed)
}

/// Reconcile a completed native delivery and capture the exact persisted
/// source while the registry transaction remains held.
pub fn reconcile_and_capture(
    registry: &Registry,
    guard: &RegistryTransaction<'_>,
    layout: &InstallationLayout,
    record: &PendingDelivery,
) -> Result<(DeliveryStatus, Option<Source>), Box<dyn std::error::Error>> {
    let observed = reconcile(guard, layout, record)?;
    let source = if observed == DeliveryStatus::Applied {
        let current = registry
            .list()?
            .into_iter()
            .find(|current| current.uuid == record.before.uuid)
            .ok_or("Source disappeared after delivery reconciliation")?;
        if registry.pending_delivery(&record.before.uuid)?.is_some() {
            return Err("Applied delivery state changed; run extstream update again".into());
        }
        Some(current)
    } else {
        None
    };
    Ok((observed, source))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::DirBuilderExt;
    use std::path::PathBuf;

    #[test]
    fn sync_absent_delivery_parent_without_creating_directories() {
        let root =
            std::env::temp_dir().join(format!("extstream-delivery-sync-{}", std::process::id()));
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let absent = root.join("queue/absent");
        sync_existing_ancestor(&absent).unwrap();
        assert!(!root.join("queue").exists());
        let file = root.join("file");
        fs::write(&file, b"preserve").unwrap();
        assert!(sync_existing_ancestor(&file).is_err());
        assert_eq!(fs::read(&file).unwrap(), b"preserve");
    }
}
