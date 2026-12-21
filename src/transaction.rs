//! Durable transaction intent, checked tree transitions and recovery decisions.
//! An observation of absence is valid only after checking the actual path.
//! Unreadable/unrecognized trees must never be mapped to absence.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use nix::fcntl::{RenameFlags, renameat2};
use serde::{Deserialize, Serialize};

use crate::package::{PackageError, normalized_absolute};
use crate::prepare::{fingerprint_installed, prepare, sync_installed};
use crate::source::Sha256Digest;
use crate::state::{InstalledIdentity, RegistryTransaction, Source};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Replace,
    Rollback,
    Refresh,
}

/// One durable intent identifies both registry states and every tree.
/// The prior backup fingerprint must come from a verified local record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Intent {
    pub operation: Operation,
    pub before: Source,
    pub after: Source,
    pub candidate: PathBuf,
    pub previous: PathBuf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Trees {
    pub destination: Option<Sha256Digest>,
    pub candidate: Option<Sha256Digest>,
    pub previous: Option<Sha256Digest>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Recovery {
    NotApplied,
    CommitRegistry,
    RotateBackup,
    DiscardSuperseded,
    Finish,
    Conflict,
}

impl Intent {
    fn paths_valid(&self, destination: &Path) -> bool {
        let paths = [
            destination,
            self.candidate.as_path(),
            self.previous.as_path(),
        ];
        paths.iter().all(|path| {
            normalized_absolute(path)
                .is_ok_and(|normalized| normalized.as_os_str() == path.as_os_str())
                && path.file_name().is_some()
        }) && !paths.iter().enumerate().any(|(i, first)| {
            paths
                .iter()
                .skip(i + 1)
                .any(|second| first.starts_with(second) || second.starts_with(first))
        })
    }

    /// Decide from complete observed registry identity and tree fingerprints,
    /// not a persisted phase flag. Conflict means preserve all existing trees.
    pub(crate) fn classify(&self, current: &Source, trees: Trees) -> Recovery {
        let Some(new) = self.after.installed.as_ref() else {
            return Recovery::Conflict;
        };
        let old = self.before.installed.as_ref();
        if !self.paths_valid(&new.path)
            || self.before.uuid != self.after.uuid
            || self.before.repository != self.after.repository
            || self.before.asset_name != self.after.asset_name
            || new.path.file_name() != Some(std::ffi::OsStr::new(self.after.uuid.as_str()))
            || old.is_some_and(|old| old.path != new.path)
        {
            return Recovery::Conflict;
        }
        let identical = old.is_some_and(|old| old.fingerprint == new.fingerprint);
        if self.operation == Operation::Refresh {
            if !identical
                || self.before == self.after
                || self.after.previous != self.before.previous
            {
                return Recovery::Conflict;
            }
        } else if identical || self.after.previous.as_ref() != old {
            return Recovery::Conflict;
        }
        let previous_before = self.before.previous.as_ref().map(|tree| tree.fingerprint);
        if self
            .before
            .previous
            .as_ref()
            .is_some_and(|tree| old.is_none_or(|old| tree.path != old.path))
        {
            return Recovery::Conflict;
        }
        match self.operation {
            Operation::Replace | Operation::Refresh
                if new.asset != Some(self.after.accepted_asset) =>
            {
                return Recovery::Conflict;
            }
            Operation::Rollback
                if self.before.previous.as_ref() != Some(new)
                    || self.before.accepted_asset != self.after.accepted_asset
                    || self.before.release_tag != self.after.release_tag =>
            {
                return Recovery::Conflict;
            }
            _ => {}
        }
        let old = old.map(|identity| identity.fingerprint);
        let new = Some(new.fingerprint);
        let before = current == &self.before;
        let after = current == &self.after;
        if !before && !after {
            return Recovery::Conflict;
        }

        match self.operation {
            Operation::Refresh => {
                if trees.destination != new || trees.previous != previous_before {
                    return Recovery::Conflict;
                }
                match (before, trees.candidate) {
                    (true, candidate) if candidate == new => Recovery::NotApplied,
                    (false, candidate) if candidate == new => Recovery::DiscardSuperseded,
                    (false, None) => Recovery::Finish,
                    _ => Recovery::Conflict,
                }
            }
            Operation::Replace => {
                if before
                    && trees
                        == (Trees {
                            destination: old,
                            candidate: new,
                            previous: previous_before,
                        })
                {
                    return Recovery::NotApplied;
                }
                if trees.destination != new {
                    return Recovery::Conflict;
                }
                // Fresh rename consumes the candidate. Exchange leaves the
                // old live tree in the candidate slot. Do not rotate until
                // registry commit; the existing previous tree must survive.
                if before {
                    return if trees.candidate == old && trees.previous == previous_before {
                        Recovery::CommitRegistry
                    } else {
                        Recovery::Conflict
                    };
                }
                if trees.candidate.is_none() && trees.previous == old {
                    return Recovery::Finish;
                }
                // If the old live tree and the retained backup have the
                // same fingerprint, rotation is unnecessary and would
                // repeat forever. Keep the exact backup and discard only
                // the redundant staged tree after registry commit.
                if previous_before.is_some()
                    && trees.previous == old
                    && trees.candidate == previous_before
                {
                    return Recovery::DiscardSuperseded;
                }
                if old.is_some() && trees.candidate == old && trees.previous == previous_before {
                    return Recovery::RotateBackup;
                }
                Recovery::Conflict
            }
            Operation::Rollback => {
                if old.is_none() || previous_before != new || trees.candidate.is_some() {
                    return Recovery::Conflict;
                }
                if before && trees.destination == old && trees.previous == new {
                    return Recovery::NotApplied;
                }
                if trees.destination == new && trees.previous == old {
                    return if before {
                        Recovery::CommitRegistry
                    } else {
                        Recovery::Finish
                    };
                }
                Recovery::Conflict
            }
        }
    }
}

/// Observe the complete local tree. Unreadable, unexpected or modified
/// directory types are errors; only a missing final entry means absence.
pub fn observe_tree(path: &Path) -> Result<Option<Sha256Digest>, PackageError> {
    inspect_tree(path, false)
}

fn inspect_tree(path: &Path, sync: bool) -> Result<Option<Sha256Digest>, PackageError> {
    let parent = open_parent(path)?;
    let digest = match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => {
            let digest = if sync {
                sync_installed(path)?
            } else {
                fingerprint_installed(path)?
            };
            Some(Sha256Digest::from_bytes(digest))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(error) => return Err(error.into()),
        Ok(_) => return Err(PackageError::Invalid("Unexpected transaction tree type")),
    };
    if sync {
        parent.sync_all()?;
    }
    Ok(digest)
}

fn open_parent(path: &Path) -> Result<File, PackageError> {
    let parent = path
        .parent()
        .ok_or(PackageError::Invalid("Missing tree parent"))?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_DIRECTORY | nix::libc::O_NOFOLLOW)
        .open(parent)?;
    let meta = file.metadata()?;
    if !meta.is_dir() || meta.uid() != nix::unistd::geteuid().as_raw() || meta.mode() & 0o022 != 0 {
        return Err(PackageError::Invalid("Untrusted tree parent"));
    }
    Ok(file)
}

/// Atomic directory rename (absent destination) or exchange (known existing
/// destination). Never falls back to copy/delete. Both parent directories
/// are synced after the syscall; an error then means recover from the journal.
/// Caller must hold the registry lock, have a durable intent, sync tree
/// contents and authorize actual paths/session; not a production entrypoint.
pub(crate) fn move_tree(
    from: &Path,
    to: &Path,
    expected_from: Sha256Digest,
    expected_to: Option<Sha256Digest>,
) -> Result<(), PackageError> {
    if nix::unistd::geteuid().is_root() {
        return Err(PackageError::Invalid("Extstream must not run as root"));
    }
    let from = normalized_absolute(from)?;
    let to = normalized_absolute(to)?;
    if from.starts_with(&to) || to.starts_with(&from) {
        return Err(PackageError::Invalid("Transaction trees overlap"));
    }
    let from_dir = open_parent(&from)?;
    let to_dir = open_parent(&to)?;
    if from_dir.metadata()?.dev() != to_dir.metadata()?.dev() {
        return Err(PackageError::Invalid(
            "Transaction parents are on different devices",
        ));
    }
    if observe_tree(&from)? != Some(expected_from) || observe_tree(&to)? != expected_to {
        return Err(PackageError::Invalid("Transaction tree identity conflict"));
    }
    let flag = if expected_to.is_some() {
        RenameFlags::RENAME_EXCHANGE
    } else {
        RenameFlags::RENAME_NOREPLACE
    };
    #[cfg(test)]
    crate::faults::hit("tree-rename")?;
    renameat2(
        &from_dir,
        from.file_name()
            .ok_or(PackageError::Invalid("Missing source name"))?,
        &to_dir,
        to.file_name()
            .ok_or(PackageError::Invalid("Missing target name"))?,
        flag,
    )
    .map_err(|error| io::Error::from_raw_os_error(error as i32))?;
    #[cfg(test)]
    crate::faults::hit("tree-source-sync")?;
    from_dir.sync_all()?;
    #[cfg(test)]
    crate::faults::hit("tree-target-sync")?;
    to_dir.sync_all()?;
    Ok(())
}

fn observe_intent(intent: &Intent, sync: bool) -> Result<Trees, PackageError> {
    let destination = &intent
        .after
        .installed
        .as_ref()
        .ok_or(PackageError::Invalid("Missing target identity"))?
        .path;
    if !intent.paths_valid(destination) {
        return Err(PackageError::Invalid("Transaction paths conflict"));
    }
    Ok(Trees {
        destination: inspect_tree(destination, sync)?,
        candidate: inspect_tree(&intent.candidate, sync)?,
        previous: inspect_tree(&intent.previous, sync)?,
    })
}

/// Prepare the approved ZIP in an already authorized private workspace,
/// then build the exact transaction intent. No live files are changed.
/// The production caller must still establish layout/session authorization,
/// hold the registry lock, and explicitly approve the source and target.
pub fn prepare_replacement(
    before: &Source,
    target: &Source,
    bytes: &[u8],
    gnome_major: u32,
    destination: &Path,
    workspace: &Path,
    previous: &Path,
) -> Result<Intent, Box<dyn std::error::Error>> {
    if before.uuid != target.uuid
        || before.repository != target.repository
        || before.asset_name != target.asset_name
        || before.installed != target.installed
        || before.previous != target.previous
        || before
            .installed
            .as_ref()
            .is_some_and(|old| old.path != destination)
    {
        return Err("Approved source or destination changed".into());
    }
    if before == target
        && before
            .installed
            .as_ref()
            .is_some_and(|installed| installed.asset == Some(target.accepted_asset))
    {
        return Err("Installed release already matches the accepted pin".into());
    }
    let prepared = prepare(
        bytes,
        target.accepted_asset.digest,
        &target.uuid,
        gnome_major,
        workspace,
        destination.parent().ok_or("Missing destination parent")?,
    )?;
    let fingerprint = Sha256Digest::from_bytes(prepared.fingerprint);
    let identical = before
        .installed
        .as_ref()
        .is_some_and(|installed| installed.fingerprint == fingerprint);
    let mut after = target.clone();
    if !identical {
        after.previous = before.installed.clone();
    }
    after.installed = Some(InstalledIdentity {
        path: destination.to_owned(),
        fingerprint,
        asset: Some(target.accepted_asset),
    });
    let intent = Intent {
        operation: if identical {
            Operation::Refresh
        } else {
            Operation::Replace
        },
        before: before.clone(),
        after,
        candidate: prepared.candidate,
        previous: previous.to_owned(),
    };
    if intent.classify(before, observe_intent(&intent, false)?) != Recovery::NotApplied {
        return Err("Prepared transaction conflicts with local files; preserve workspace".into());
    }
    Ok(intent)
}

/// Build an offline rollback intent from the recorded identities, without
/// changing the accepted upstream baseline or touching the filesystem.
pub fn rollback_intent(
    before: &Source,
    candidate: &Path,
    previous: &Path,
) -> Result<Intent, Box<dyn std::error::Error>> {
    let mut after = before.clone();
    after.installed = Some(before.previous.clone().ok_or("No recorded previous tree")?);
    after.previous = Some(before.installed.clone().ok_or("No recorded installation")?);
    let intent = Intent {
        operation: Operation::Rollback,
        before: before.clone(),
        after,
        candidate: candidate.to_owned(),
        previous: previous.to_owned(),
    };
    if intent.classify(before, observe_intent(&intent, false)?) != Recovery::NotApplied {
        return Err("Rollback tree identity conflict; preserve all trees".into());
    }
    Ok(intent)
}

/// Diagnose a pending intent without taking a write lock, syncing or changing
/// files. The snapshot can become stale; advance always rechecks under lock.
pub fn inspect_recovery(
    registry: &crate::state::Registry,
    intent: &Intent,
) -> Result<Recovery, Box<dyn std::error::Error>> {
    let current = registry
        .list()?
        .into_iter()
        .find(|source| source.uuid == intent.before.uuid)
        .ok_or("Transaction source missing")?;
    Ok(intent.classify(&current, observe_intent(intent, false)?))
}

/// Sync all initial trees before publishing an intent. The caller must
/// hold the registry lock and authorize the exact paths and session.
pub fn begin(
    guard: &RegistryTransaction<'_>,
    intent: &Intent,
) -> Result<(), Box<dyn std::error::Error>> {
    if guard.pending()?.is_some() {
        return Err("Pending transaction; recover first".into());
    }
    // Hash and flush in one traversal. The registry compares the complete
    // expected source under its lock before publishing the journal.
    let observed = observe_intent(intent, true)?;
    guard.record(intent, observed)?;
    Ok(())
}

/// Abandon a fully recognized, not-yet-applied transaction. The caller must
/// hold the registry lock and authorize the exact local paths and offline
/// session. No remote identity or target compatibility is needed because
/// no extension files or source pins are changed. Preserve every tree.
pub fn abandon(
    guard: &RegistryTransaction<'_>,
    expected: &Intent,
) -> Result<(), Box<dyn std::error::Error>> {
    if guard.pending()?.as_ref() != Some(expected) {
        return Err("Pending transaction changed; review recovery again".into());
    }
    let current = guard.current(expected)?;
    let observed = observe_intent(expected, false)?;
    if expected.classify(&current, observed) != Recovery::NotApplied {
        return Err("Only a recognized not-applied transaction can be abandoned".into());
    }
    let synced = observe_intent(expected, true)?;
    if observed != synced {
        return Err("Transaction trees changed; preserve all trees".into());
    }
    guard.abandon(expected, synced)?;
    Ok(())
}

/// Execute a single recovery step using real observations, not caller-supplied
/// fingerprints. All paths and the session must already be authorized by the
/// production coordinator. A caller must explicitly authorize resuming
/// a not-yet-applied operation.
pub fn advance(
    guard: &RegistryTransaction<'_>,
    resume: bool,
) -> Result<Recovery, Box<dyn std::error::Error>> {
    let intent = guard.pending()?.ok_or("No pending transaction")?;
    let installed = intent
        .after
        .installed
        .as_ref()
        .ok_or("Missing target identity")?;
    let destination = installed.path.as_path();
    let candidate = intent.candidate.as_path();
    let previous = intent.previous.as_path();
    let current = guard.current(&intent)?;
    // A non-resuming inspection must not apply a pending fresh operation.
    // Recheck the observed state if a second, synced traversal is needed.
    let inspected = if resume {
        None
    } else {
        let trees = observe_intent(&intent, false)?;
        match intent.classify(&current, trees) {
            Recovery::NotApplied => return Ok(Recovery::NotApplied),
            Recovery::Conflict => {
                return Err("Transaction identity conflict; preserve all trees".into());
            }
            _ => Some(trees),
        }
    };
    let observed = observe_intent(&intent, true)?;
    if inspected.is_some_and(|trees| trees != observed) {
        return Err("Transaction tree changed during recovery".into());
    }
    let action = intent.classify(&current, observed);
    if action == Recovery::Conflict {
        return Err("Transaction identity conflict; preserve all trees".into());
    }
    // Ensure any earlier registry rename is durable before backup cleanup or
    // filesystem replacement. finish performs its own directory sync.
    if action != Recovery::Finish {
        guard.sync()?;
    }

    match action {
        Recovery::NotApplied => match intent.operation {
            Operation::Refresh => guard.commit(observed)?,
            Operation::Replace | Operation::Rollback => {
                let from = if intent.operation == Operation::Replace {
                    candidate
                } else {
                    previous
                };
                move_tree(
                    from,
                    destination,
                    installed.fingerprint,
                    observed.destination,
                )?;
            }
        },
        Recovery::CommitRegistry => guard.commit(observed)?,
        Recovery::RotateBackup => {
            let old = observed.candidate.ok_or("Missing old tree")?;
            move_tree(candidate, previous, old, observed.previous)?;
        }
        Recovery::DiscardSuperseded => {
            // Keep the live and previous trees intact. A partially removed
            // superseded tree is an unknown fingerprint and stops recovery.
            let expected = observed.candidate.ok_or("Missing superseded tree")?;
            if observe_tree(candidate)? != Some(expected) {
                return Err("Superseded tree changed".into());
            }
            #[cfg(test)]
            crate::faults::hit("superseded-remove")?;
            fs::remove_dir_all(candidate)?;
            #[cfg(test)]
            crate::faults::hit("superseded-sync")?;
            open_parent(candidate)?.sync_all()?;
        }
        Recovery::Finish => guard.finish(observed)?,
        Recovery::Conflict => unreachable!(),
    }
    Ok(action)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{AssetIdentity, RepositoryIdentity};
    use crate::state::{InstalledIdentity, Registry, RegistryTransaction, StateError};

    fn transaction_retry(registry: &Registry) -> RegistryTransaction<'_> {
        // Parallel tests spawn gh; a forked child can briefly retain this flock across exec.
        for attempt in 0..200 {
            match registry.transaction() {
                Ok(transaction) => return transaction,
                Err(StateError::Busy) if attempt < 199 => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(error) => panic!("could not acquire registry transaction: {error}"),
            }
        }
        unreachable!("the final transaction attempt returns or panics")
    }

    fn digest(value: u8) -> Sha256Digest {
        Sha256Digest::from_bytes([value; 32])
    }

    fn source(installed: Option<u8>) -> Source {
        let asset = AssetIdentity {
            release_id: 1.try_into().unwrap(),
            asset_id: 2.try_into().unwrap(),
            digest: digest(9),
        };
        Source {
            uuid: "test@example.org".parse().unwrap(),
            repository: RepositoryIdentity {
                repository_id: 3.try_into().unwrap(),
                owner_id: 4.try_into().unwrap(),
                url: "https://github.com/test/example".parse().unwrap(),
            },
            asset_name: "extension.zip".into(),
            release_tag: "v1".into(),
            accepted_asset: asset,
            installed: installed.map(|value| InstalledIdentity {
                path: PathBuf::from("/home/test/extensions/test@example.org"),
                fingerprint: digest(value),
                asset: Some(asset),
            }),
            previous: None,
        }
    }

    fn trees(destination: Option<u8>, candidate: Option<u8>, previous: Option<u8>) -> Trees {
        Trees {
            destination: destination.map(digest),
            candidate: candidate.map(digest),
            previous: previous.map(digest),
        }
    }

    #[test]
    fn identical_legacy_backup_does_not_require_repeated_rotation() {
        let mut before = source(Some(1));
        before.previous = before.installed.clone();
        let mut after = before.clone();
        after.installed.as_mut().unwrap().fingerprint = digest(2);
        let intent = Intent {
            operation: Operation::Replace,
            before,
            after,
            candidate: PathBuf::from("/home/test/work/candidate"),
            previous: PathBuf::from("/home/test/work/previous"),
        };
        assert_eq!(
            intent.classify(&intent.before, trees(Some(1), Some(2), Some(1))),
            Recovery::NotApplied
        );
        assert_eq!(
            intent.classify(&intent.before, trees(Some(2), Some(1), Some(1))),
            Recovery::CommitRegistry
        );
        assert_eq!(
            intent.classify(&intent.after, trees(Some(2), Some(1), Some(1))),
            Recovery::DiscardSuperseded
        );
        assert_eq!(
            intent.classify(&intent.after, trees(Some(2), None, Some(1))),
            Recovery::Finish
        );
    }

    #[test]
    fn fresh_install_boundaries() {
        let intent = Intent {
            operation: Operation::Replace,
            before: source(None),
            after: source(Some(2)),
            candidate: PathBuf::from("/home/test/work/candidate"),
            previous: PathBuf::from("/home/test/work/previous"),
        };
        assert_eq!(
            intent.classify(&intent.before, trees(None, Some(2), None)),
            Recovery::NotApplied
        );
        assert_eq!(
            intent.classify(&intent.before, trees(Some(2), None, None)),
            Recovery::CommitRegistry
        );
        assert_eq!(
            intent.classify(&intent.after, trees(Some(2), None, None)),
            Recovery::Finish
        );
        assert_eq!(
            intent.classify(&intent.after, trees(None, Some(2), None)),
            Recovery::Conflict
        );
    }

    #[test]
    fn replacement_and_backup_rotation_boundaries() {
        let mut before = source(Some(1));
        before.previous = source(Some(3)).installed;
        let mut after = source(Some(2));
        after.previous = before.installed.clone();
        let intent = Intent {
            operation: Operation::Replace,
            before,
            after,
            candidate: PathBuf::from("/home/test/work/candidate"),
            previous: PathBuf::from("/home/test/work/previous"),
        };
        for (current, observed, expected) in [
            (
                &intent.before,
                trees(Some(1), Some(2), Some(3)),
                Recovery::NotApplied,
            ),
            (
                &intent.before,
                trees(Some(2), Some(1), Some(3)),
                Recovery::CommitRegistry,
            ),
            (
                &intent.after,
                trees(Some(2), Some(1), Some(3)),
                Recovery::RotateBackup,
            ),
            (
                &intent.after,
                trees(Some(2), Some(1), None),
                Recovery::Conflict,
            ),
            (
                &intent.after,
                trees(Some(2), Some(3), Some(1)),
                Recovery::DiscardSuperseded,
            ),
            (
                &intent.after,
                trees(Some(2), None, Some(1)),
                Recovery::Finish,
            ),
            (
                &intent.before,
                trees(Some(2), Some(1), None),
                Recovery::Conflict,
            ),
            (
                &intent.after,
                trees(Some(2), Some(7), Some(3)),
                Recovery::Conflict,
            ),
            (
                &intent.after,
                trees(Some(2), None, Some(3)),
                Recovery::Conflict,
            ),
        ] {
            assert_eq!(intent.classify(current, observed), expected);
        }
    }

    #[test]
    fn rollback_and_unknown_identity() {
        let mut before = source(Some(2));
        before.previous = source(Some(1)).installed;
        let mut after = source(Some(1));
        after.previous = before.installed.clone();
        let intent = Intent {
            operation: Operation::Rollback,
            before,
            after,
            candidate: PathBuf::from("/home/test/work/candidate"),
            previous: PathBuf::from("/home/test/work/previous"),
        };
        assert_eq!(
            intent.classify(&intent.before, trees(Some(2), None, Some(1))),
            Recovery::NotApplied
        );
        assert_eq!(
            intent.classify(&intent.before, trees(Some(1), None, Some(2))),
            Recovery::CommitRegistry
        );
        assert_eq!(
            intent.classify(&intent.after, trees(Some(1), None, Some(2))),
            Recovery::Finish
        );
        assert_eq!(
            intent.classify(&source(Some(7)), trees(Some(1), None, Some(2))),
            Recovery::Conflict
        );
        assert_eq!(
            intent.classify(&intent.before, trees(Some(2), Some(8), Some(1))),
            Recovery::Conflict
        );
        let encoded = serde_json::to_vec(&intent).unwrap();
        assert_eq!(serde_json::from_slice::<Intent>(&encoded).unwrap(), intent);
    }
    #[test]
    fn atomic_exchange_refuses_unrecognized_or_existing_target() {
        let root = std::env::temp_dir().join(format!("extstream-exchange-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let first = root.join("first");
        let second = root.join("second");
        fs::create_dir(&first).unwrap();
        fs::create_dir(&second).unwrap();
        fs::write(first.join("extension.js"), b"first").unwrap();
        fs::write(second.join("extension.js"), b"second").unwrap();
        let old = observe_tree(&first).unwrap().unwrap();
        let new = observe_tree(&second).unwrap().unwrap();
        assert!(move_tree(&first, &second, old, None).is_err());
        assert!(move_tree(&first, &second, old, Some(old)).is_err());
        assert_eq!(observe_tree(&first).unwrap(), Some(old));
        assert_eq!(observe_tree(&second).unwrap(), Some(new));
        move_tree(&first, &second, old, Some(new)).unwrap();
        assert_eq!(observe_tree(&first).unwrap(), Some(new));
        assert_eq!(observe_tree(&second).unwrap(), Some(old));
    }

    #[test]
    fn injected_io_failures_recover_without_losing_live_or_backup() {
        use crate::state::Registry;
        use std::os::unix::fs::DirBuilderExt;

        for point in [
            "intent-write",
            "intent-file-sync",
            "intent-rename",
            "intent-dir-sync",
            "tree-rename",
            "tree-source-sync",
            "tree-target-sync",
            "state-write",
            "state-file-sync",
            "state-rename",
            "state-dir-sync",
            "superseded-remove",
            "partial-superseded",
            "superseded-sync",
            "intent-remove",
            "intent-final-sync",
        ] {
            let root = std::env::temp_dir()
                .join(format!("extstream-fault-{}-{point}", std::process::id()));
            fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
            struct Cleanup(PathBuf);
            impl Drop for Cleanup {
                fn drop(&mut self) {
                    let _ = fs::remove_dir_all(&self.0);
                }
            }
            let _cleanup = Cleanup(root.clone());
            let registry = Registry::new(root.join("state")).unwrap();
            let mut current = source(None);
            registry.add(current.clone()).unwrap();
            let destination = root.join(current.uuid.as_str());
            let candidate = root.join("candidate");
            let previous = root.join("previous");
            for version in 1..=3_u8 {
                fs::create_dir(&candidate).unwrap();
                fs::write(candidate.join("version"), [version]).unwrap();
                let mut after = current.clone();
                after.previous = current.installed.clone();
                after.installed = Some(InstalledIdentity {
                    path: destination.clone(),
                    fingerprint: observe_tree(&candidate).unwrap().unwrap(),
                    asset: Some(after.accepted_asset),
                });
                let intent = Intent {
                    operation: Operation::Replace,
                    before: current.clone(),
                    after: after.clone(),
                    candidate: candidate.clone(),
                    previous: previous.clone(),
                };
                if version == 3 && point != "partial-superseded" {
                    crate::faults::arm(point);
                }
                {
                    let guard = transaction_retry(&registry);
                    if begin(&guard, &intent).is_err() {
                        assert_eq!(version, 3);
                        assert!(crate::faults::consumed(), "{point}");
                    }
                }
                // A failed journal publication may leave only a temp file.
                // The recognized candidate remains available for a retry.
                if registry.pending_intent().unwrap().is_none() {
                    let guard = transaction_retry(&registry);
                    begin(&guard, &intent).unwrap();
                }
                for _ in 0..8 {
                    let reopened = Registry::new(root.join("state")).unwrap();
                    let guard = transaction_retry(&reopened);
                    if guard.pending().unwrap().is_none() {
                        break;
                    }
                    if version == 3
                        && point == "partial-superseded"
                        && inspect_recovery(&reopened, &intent).unwrap()
                            == Recovery::DiscardSuperseded
                    {
                        // Simulate a real partial removal, not just a returned
                        // error before remove_dir_all. Keep an unknown remnant.
                        fs::remove_file(candidate.join("version")).unwrap();
                        fs::write(candidate.join("remnant"), b"preserve").unwrap();
                        assert_eq!(
                            inspect_recovery(&reopened, &intent).unwrap(),
                            Recovery::Conflict
                        );
                        assert!(advance(&guard, true).is_err());
                        assert_eq!(fs::read(destination.join("version")).unwrap(), [3]);
                        assert_eq!(fs::read(previous.join("version")).unwrap(), [2]);
                        assert_eq!(fs::read(candidate.join("remnant")).unwrap(), b"preserve");
                        assert_eq!(guard.pending().unwrap(), Some(intent.clone()));
                        // Explicit manual quarantine of the unknown staging
                        // remnant; the recognized live and previous stay put.
                        let quarantine = root.join("quarantine");
                        fs::rename(&candidate, &quarantine).unwrap();
                        assert_eq!(
                            inspect_recovery(&reopened, &intent).unwrap(),
                            Recovery::Finish
                        );
                        assert_eq!(fs::read(quarantine.join("remnant")).unwrap(), b"preserve");
                    }
                    match advance(&guard, true) {
                        Ok(_) => {}
                        Err(error) => {
                            assert_eq!(version, 3, "{point}: {error}");
                            assert!(crate::faults::consumed(), "{point}: {error}");
                            assert!(destination.is_dir());
                            assert!(previous.is_dir());
                        }
                    }
                }
                assert!(registry.pending_intent().unwrap().is_none(), "{point}");
                assert_eq!(registry.list().unwrap(), vec![after.clone()], "{point}");
                assert_eq!(fs::read(destination.join("version")).unwrap(), [version]);
                if version > 1 {
                    assert_eq!(fs::read(previous.join("version")).unwrap(), [version - 1]);
                }
                assert!(!candidate.exists());
                current = after;
            }
            assert!(crate::faults::consumed(), "{point} not exercised");
        }
    }

    #[test]
    fn abandonment_failures_preserve_the_initial_state_and_candidate() {
        use crate::state::Registry;
        use std::os::unix::fs::DirBuilderExt;

        for point in ["intent-remove", "intent-final-sync"] {
            let root = std::env::temp_dir()
                .join(format!("extstream-abort-{}-{point}", std::process::id()));
            fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
            struct Cleanup(PathBuf);
            impl Drop for Cleanup {
                fn drop(&mut self) {
                    let _ = fs::remove_dir_all(&self.0);
                }
            }
            let _cleanup = Cleanup(root.clone());
            let registry = Registry::new(root.join("state")).unwrap();
            let before = source(None);
            registry.add(before.clone()).unwrap();
            let destination = root.join(before.uuid.as_str());
            let candidate = root.join("candidate");
            fs::create_dir(&candidate).unwrap();
            fs::write(candidate.join("extension.js"), b"candidate").unwrap();
            let fingerprint = observe_tree(&candidate).unwrap().unwrap();
            let mut after = before.clone();
            after.installed = Some(InstalledIdentity {
                path: destination.clone(),
                fingerprint,
                asset: Some(after.accepted_asset),
            });
            let intent = Intent {
                operation: Operation::Replace,
                before: before.clone(),
                after,
                candidate: candidate.clone(),
                previous: root.join("previous"),
            };
            let guard = registry.transaction().unwrap();
            begin(&guard, &intent).unwrap();
            crate::faults::arm(point);
            assert!(abandon(&guard, &intent).is_err());
            assert!(crate::faults::consumed());
            assert_eq!(registry.list().unwrap(), vec![before.clone()]);
            assert!(!destination.exists());
            assert_eq!(observe_tree(&candidate).unwrap(), Some(fingerprint));
            drop(guard);
            let reopened = Registry::new(root.join("state")).unwrap();
            let guard = reopened.transaction().unwrap();
            if let Some(pending) = guard.pending().unwrap() {
                assert_eq!(pending, intent);
                abandon(&guard, &intent).unwrap();
            }
            assert!(guard.pending().unwrap().is_none());
            assert_eq!(reopened.list().unwrap(), vec![before]);
            assert_eq!(observe_tree(&candidate).unwrap(), Some(fingerprint));
        }
    }

    #[test]
    fn cross_device_rename_preserves_both_trees() {
        use std::fs::DirBuilder;
        use std::os::unix::fs::DirBuilderExt;

        let Some(other) = std::env::var_os("EXTSTREAM_TEST_OTHER_FILESYSTEM") else {
            return;
        };
        let name = format!("extstream-cross-device-{}", std::process::id());
        let first = std::env::temp_dir().join(&name);
        let second = PathBuf::from(other).join(&name);
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        DirBuilder::new().mode(0o700).create(&first).unwrap();
        let _first = Cleanup(first.clone());
        DirBuilder::new().mode(0o700).create(&second).unwrap();
        let _second = Cleanup(second.clone());
        assert_ne!(
            fs::metadata(&first).unwrap().dev(),
            fs::metadata(&second).unwrap().dev()
        );
        let from = first.join("candidate");
        let to = second.join("destination");
        fs::create_dir(&from).unwrap();
        fs::create_dir(&to).unwrap();
        fs::write(from.join("extension.js"), b"new").unwrap();
        fs::write(to.join("extension.js"), b"old").unwrap();
        let a = observe_tree(&from).unwrap().unwrap();
        let b = observe_tree(&to).unwrap().unwrap();
        assert!(move_tree(&from, &to, a, Some(b)).is_err());
        assert_eq!(observe_tree(&from).unwrap(), Some(a));
        assert_eq!(observe_tree(&to).unwrap(), Some(b));
    }
}
