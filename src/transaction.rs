//! Transaction intent and recovery decisions. No production file mutation yet.
//! An observation of absence is valid only after checking the actual path.
//! Unreadable/unrecognized trees must never be mapped to absence.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use nix::fcntl::{RenameFlags, renameat2};
use serde::{Deserialize, Serialize};

use crate::package::{PackageError, normalized_absolute};
use crate::prepare::{fingerprint_installed, sync_installed};
use crate::source::Sha256Digest;
use crate::state::{RegistryTransaction, Source};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Operation {
    Replace,
    Rollback,
}

/// One durable intent will identify both registry states and every tree.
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
pub struct Trees {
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
        let paths = [destination, self.candidate.as_path(), self.previous.as_path()];
        paths.iter().all(|path| {
            normalized_absolute(path)
                .is_ok_and(|normalized| normalized.as_os_str() == path.as_os_str())
                && path.file_name().is_some()
        }) && !paths.iter().enumerate().any(|(i, first)| {
            paths.iter().skip(i + 1).any(|second| {
                first.starts_with(second) || second.starts_with(first)
            })
        })
    }

    /// Decide from complete observed registry identity and tree fingerprints,
    /// not a persisted phase flag. Conflict means preserve all existing trees.
    pub fn classify(&self, current: &Source, trees: Trees) -> Recovery {
        let Some(new) = self.after.installed.as_ref() else {
            return Recovery::Conflict;
        };
        let old = self.before.installed.as_ref();
        if !self.paths_valid(&new.path)
            || self.before.uuid != self.after.uuid
            || self.before.repository != self.after.repository
            || self.before.asset_name != self.after.asset_name
            || !normalized_absolute(&new.path)
                .is_ok_and(|path| path.as_os_str() == new.path.as_os_str())
            || new.path.file_name() != Some(std::ffi::OsStr::new(self.after.uuid.as_str()))
            || old.is_some_and(|old| old.path != new.path || old.fingerprint == new.fingerprint)
        {
            return Recovery::Conflict;
        }
        if self.after.previous.as_ref() != old {
            return Recovery::Conflict;
        }
        let previous_before = self.before.previous.as_ref().map(|tree| tree.fingerprint);
        if self.before.previous.as_ref().is_some_and(|tree| {
            old.is_none_or(|old| tree.path != old.path || tree.fingerprint == old.fingerprint)
        }) {
            return Recovery::Conflict;
        }
        match self.operation {
            Operation::Replace if new.asset != Some(self.after.accepted_asset) => {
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
            Operation::Replace => {
                if old.is_none() && previous_before.is_some() {
                    return Recovery::Conflict;
                }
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
                if old.is_some() && trees.candidate == old && trees.previous == previous_before {
                    return Recovery::RotateBackup;
                }
                if previous_before.is_some()
                    && trees.previous == old
                    && trees.candidate == previous_before
                {
                    return Recovery::DiscardSuperseded;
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
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => fingerprint_installed(path)
            .map(Sha256Digest::from_bytes)
            .map(Some),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
        Ok(_) => Err(PackageError::Invalid("Unexpected transaction tree type")),
    }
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
pub fn move_tree(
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
    from_dir.sync_all()?;
    to_dir.sync_all()?;
    Ok(())
}

fn observe_intent(intent: &Intent) -> Result<Trees, PackageError> {
    let destination = &intent
        .after
        .installed
        .as_ref()
        .ok_or(PackageError::Invalid("Missing target identity"))?
        .path;
    if !intent.paths_valid(destination) {
        return Err(PackageError::Invalid("Transaction paths conflict"));
    }
    // Verify that every parent exists, including for absent trees.
    for path in [destination, &intent.candidate, &intent.previous] {
        open_parent(path)?;
    }
    Ok(Trees {
        destination: observe_tree(destination)?,
        candidate: observe_tree(&intent.candidate)?,
        previous: observe_tree(&intent.previous)?,
    })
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
    let observed = observe_intent(intent)?;
    if intent.classify(&guard.current(intent)?, observed) != Recovery::NotApplied {
        return Err("Transaction initial identity conflict".into());
    }
    let destination = &intent.after.installed.as_ref().ok_or("Missing target")?.path;
    for (path, expected) in [
        (destination, observed.destination),
        (&intent.candidate, observed.candidate),
        (&intent.previous, observed.previous),
    ] {
        if let Some(expected) = expected {
            if Sha256Digest::from_bytes(sync_installed(path)?) != expected {
                return Err("Transaction tree changed during sync".into());
            }
        }
        open_parent(path)?.sync_all()?;
    }
    if observe_intent(intent)? != observed {
        return Err("Transaction tree changed before recording intent".into());
    }
    guard.record(intent, observed)?;
    Ok(())
}

/// Execute a single recovery step using real observations, not caller-supplied
/// fingerprints. All paths and the session must already be authorized by the
/// future production coordinator. A caller must explicitly authorize resuming
/// a not-yet-applied operation. No CLI invokes this function yet.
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
    if !intent.paths_valid(destination) {
        return Err("Transaction paths conflict".into());
    }
    let observe = || observe_intent(&intent);
    let current = guard.current(&intent)?;
    let observed = observe()?;
    let action = intent.classify(&current, observed);
    if action == Recovery::Conflict {
        return Err("Transaction identity conflict; preserve all trees".into());
    }
    if action == Recovery::NotApplied && !resume {
        return Ok(action);
    }

    // Re-establish durability after a process interruption or failed fsync.
    // Refuse to proceed if any recognized tree changes during flushing.
    for (path, expected) in [
        (destination, observed.destination),
        (candidate, observed.candidate),
        (previous, observed.previous),
    ] {
        if let Some(expected) = expected {
            if Sha256Digest::from_bytes(sync_installed(path)?) != expected {
                return Err("Transaction tree changed during sync".into());
            }
        }
        open_parent(path)?.sync_all()?;
    }
    guard.sync()?;
    if observe()? != observed {
        return Err("Transaction tree changed before recovery step".into());
    }

    match action {
        Recovery::NotApplied => {
            let from = match intent.operation {
                Operation::Replace => candidate,
                Operation::Rollback => previous,
            };
            move_tree(
                from,
                destination,
                installed.fingerprint,
                observed.destination,
            )?;
        }
        Recovery::CommitRegistry => guard.commit(observe()?)?,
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
            fs::remove_dir_all(candidate)?;
            open_parent(candidate)?.sync_all()?;
        }
        Recovery::Finish => guard.finish(observe()?)?,
        Recovery::Conflict => unreachable!(),
    }
    Ok(action)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{AssetIdentity, RepositoryIdentity};
    use crate::state::InstalledIdentity;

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
}
