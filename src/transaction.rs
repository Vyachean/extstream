//! Transaction intent and recovery decisions. No production file mutation yet.
//! An observation of absence is valid only after checking the actual path.
//! Unreadable/unrecognized trees must never be mapped to absence.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;

use nix::fcntl::{RenameFlags, renameat2};
use serde::{Deserialize, Serialize};

use crate::package::{PackageError, normalized_absolute};
use crate::prepare::fingerprint_installed;
use crate::source::Sha256Digest;
use crate::state::Source;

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
    pub previous_before: Option<Sha256Digest>,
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
    Finish,
    Conflict,
}

impl Intent {
    /// Decide from complete observed registry identity and tree fingerprints,
    /// not a persisted phase flag. Conflict means preserve all existing trees.
    pub fn classify(&self, current: &Source, trees: Trees) -> Recovery {
        let Some(new) = self.after.installed.as_ref() else {
            return Recovery::Conflict;
        };
        let old = self.before.installed.as_ref();
        if self.before.uuid != self.after.uuid
            || self.before.repository != self.after.repository
            || self.before.asset_name != self.after.asset_name
            || !normalized_absolute(&new.path)
                .is_ok_and(|path| path.as_os_str() == new.path.as_os_str())
            || new.path.file_name() != Some(std::ffi::OsStr::new(self.after.uuid.as_str()))
            || old.is_some_and(|old| old.path != new.path || old.fingerprint == new.fingerprint)
        {
            return Recovery::Conflict;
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
                if old.is_none() && self.previous_before.is_some() {
                    return Recovery::Conflict;
                }
                if before
                    && trees
                        == (Trees {
                            destination: old,
                            candidate: new,
                            previous: self.previous_before,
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
                    return if trees.candidate == old && trees.previous == self.previous_before {
                        Recovery::CommitRegistry
                    } else {
                        Recovery::Conflict
                    };
                }
                if trees.candidate.is_none() && trees.previous == old {
                    return Recovery::Finish;
                }
                if old.is_some()
                    && trees.candidate == old
                    && (trees.previous == self.previous_before || trees.previous.is_none())
                {
                    return Recovery::RotateBackup;
                }
                Recovery::Conflict
            }
            Operation::Rollback => {
                if old.is_none() || self.previous_before != new || trees.candidate.is_some() {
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
        Ok(meta) if meta.is_dir() => {
            fingerprint_installed(path).map(Sha256Digest::from_bytes).map(Some)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
        Ok(_) => Err(PackageError::Invalid("Unexpected transaction tree type")),
    }
}

fn open_parent(path: &Path) -> Result<File, PackageError> {
    let parent = path.parent().ok_or(PackageError::Invalid("Missing tree parent"))?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_DIRECTORY | nix::libc::O_NOFOLLOW)
        .open(parent)?;
    let meta = file.metadata()?;
    if !meta.is_dir()
        || meta.uid() != nix::unistd::geteuid().as_raw()
        || meta.mode() & 0o022 != 0
    {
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
        return Err(PackageError::Invalid("Transaction parents are on different devices"));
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
        from.file_name().ok_or(PackageError::Invalid("Missing source name"))?,
        &to_dir,
        to.file_name().ok_or(PackageError::Invalid("Missing target name"))?,
        flag,
    )
    .map_err(|error| io::Error::from_raw_os_error(error as i32))?;
    from_dir.sync_all()?;
    to_dir.sync_all()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::{AssetIdentity, RepositoryIdentity};
    use crate::state::InstalledIdentity;
    use std::path::PathBuf;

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
            previous_before: None,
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
        let intent = Intent {
            operation: Operation::Replace,
            before: source(Some(1)),
            after: source(Some(2)),
            previous_before: Some(digest(3)),
        };
        for (current, observed, expected) in [
            (&intent.before, trees(Some(1), Some(2), Some(3)), Recovery::NotApplied),
            (&intent.before, trees(Some(2), Some(1), Some(3)), Recovery::CommitRegistry),
            (&intent.after, trees(Some(2), Some(1), Some(3)), Recovery::RotateBackup),
            (&intent.after, trees(Some(2), Some(1), None), Recovery::RotateBackup),
            (&intent.after, trees(Some(2), None, Some(1)), Recovery::Finish),
            (&intent.before, trees(Some(2), Some(1), None), Recovery::Conflict),
            (&intent.after, trees(Some(2), Some(7), Some(3)), Recovery::Conflict),
            (&intent.after, trees(Some(2), None, Some(3)), Recovery::Conflict),
        ] {
            assert_eq!(intent.classify(current, observed), expected);
        }
    }

    #[test]
    fn rollback_and_unknown_identity() {
        let intent = Intent {
            operation: Operation::Rollback,
            before: source(Some(2)),
            after: source(Some(1)),
            previous_before: Some(digest(1)),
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
