use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use extstream::source::{AssetIdentity, RepositoryIdentity, Sha256Digest};
use extstream::state::{InstalledIdentity, Registry, Source, StateError};

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "extstream-state-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("{error}"),
            }
        }
    }

    fn registry(&self) -> Registry {
        Registry::new(self.0.join("extstream")).unwrap()
    }

    fn state(&self) -> PathBuf {
        self.0.join("extstream/state.json")
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn source(uuid: &str) -> Source {
    Source {
        uuid: uuid.parse().unwrap(),
        repository: RepositoryIdentity {
            repository_id: 1.try_into().unwrap(),
            owner_id: 2.try_into().unwrap(),
            url: "https://github.com/example/extension".parse().unwrap(),
        },
        asset_name: "extension.zip".into(),
        release_tag: "v1".into(),
        accepted_asset: AssetIdentity {
            release_id: 3.try_into().unwrap(),
            asset_id: 4.try_into().unwrap(),
            digest: format!("sha256:{}", "ab".repeat(32)).parse().unwrap(),
        },
        installed: None,
        previous: None,
    }
}

fn private_write(path: &Path, data: &[u8]) {
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(path)
        .unwrap();
    file.write_all(data).unwrap();
}

#[test]
fn roundtrip_and_remove_preserve_other_sources() {
    let temp = Temp::new();
    let registry = temp.registry();
    assert!(registry.list().unwrap().is_empty());
    assert!(!temp.0.join("extstream").exists());
    let first = source("one@example.org");
    let second = source("two@example.org");
    registry.add(first.clone()).unwrap();
    registry.add(second.clone()).unwrap();
    assert_eq!(
        temp.registry().list().unwrap(),
        vec![first.clone(), second.clone()]
    );
    assert_eq!(
        fs::metadata(temp.state()).unwrap().permissions().mode() & 0o777,
        0o600
    );
    registry.remove(&first.uuid).unwrap();
    assert_eq!(registry.list().unwrap(), vec![second]);
    assert!(matches!(
        registry.remove(&first.uuid),
        Err(StateError::NotRegistered)
    ));
}

#[test]
fn duplicate_registration_does_not_replace_pin() {
    let temp = Temp::new();
    let registry = temp.registry();
    let original = source("one@example.org");
    registry.add(original.clone()).unwrap();
    let mut changed = original.clone();
    changed.repository.owner_id = 99.try_into().unwrap();
    assert!(matches!(
        registry.add(changed),
        Err(StateError::AlreadyRegistered)
    ));
    assert_eq!(registry.list().unwrap(), vec![original]);
}

#[test]
fn corrupt_or_unknown_schema_is_not_overwritten() {
    let temp = Temp::new();
    let registry = temp.registry();
    let original = source("one@example.org");
    registry.add(original.clone()).unwrap();
    for data in [b"broken json".as_slice(), br#"{"version":2,"sources":[]}"#] {
        private_write(&temp.state(), data);
        assert!(registry.list().is_err());
        assert!(registry.add(original.clone()).is_err());
        assert_eq!(fs::read(temp.state()).unwrap(), data);
    }
}

#[test]
fn lock_contention_and_stale_temp_are_safe() {
    let temp = Temp::new();
    let registry = temp.registry();
    let first = source("one@example.org");
    let second = source("two@example.org");
    registry.add(first.clone()).unwrap();
    let lock = File::open(temp.0.join("extstream/state.lock")).unwrap();
    lock.try_lock().unwrap();
    assert!(matches!(
        registry.add(second.clone()),
        Err(StateError::Busy)
    ));
    drop(lock);
    private_write(
        &temp.0.join("extstream/state.json.tmp"),
        b"interrupted write",
    );
    registry.add(second.clone()).unwrap();
    assert_eq!(registry.list().unwrap(), vec![first, second]);
}

#[test]
fn refuses_symlinked_state_and_temp_without_touching_target() {
    let temp = Temp::new();
    let registry = temp.registry();
    let first = source("one@example.org");
    registry.add(first.clone()).unwrap();
    let outside = temp.0.join("outside");
    private_write(&outside, b"keep");
    let pending = temp.0.join("extstream/state.json.tmp");
    symlink(&outside, &pending).unwrap();
    assert!(registry.add(source("two@example.org")).is_err());
    assert_eq!(registry.list().unwrap(), vec![first]);
    fs::remove_file(temp.state()).unwrap();
    symlink(&outside, temp.state()).unwrap();
    assert!(registry.list().is_err());
    assert!(
        registry
            .remove(&"one@example.org".parse().unwrap())
            .is_err()
    );
    assert_eq!(fs::read(outside).unwrap(), b"keep");
}

#[test]
fn invalid_persisted_identity_and_oversized_state_fail_closed() {
    let temp = Temp::new();
    let registry = temp.registry();
    registry.add(source("one@example.org")).unwrap();
    let original = fs::read(temp.state()).unwrap();
    let mut document: serde_json::Value = serde_json::from_slice(&original).unwrap();
    document["sources"][0]["repository"]["url"] = serde_json::json!("https://evil.test/a/b");
    let invalid = serde_json::to_vec(&document).unwrap();
    private_write(&temp.state(), &invalid);
    assert!(registry.list().is_err());
    assert!(registry.add(source("two@example.org")).is_err());
    assert_eq!(fs::read(temp.state()).unwrap(), invalid);
    let oversized = vec![b' '; 256 * 1024 + 1];
    private_write(&temp.state(), &oversized);
    assert!(registry.list().is_err());
    assert!(
        registry
            .remove(&"one@example.org".parse().unwrap())
            .is_err()
    );
    assert_eq!(fs::read(temp.state()).unwrap(), oversized);
}

#[test]
fn remove_unknown_source_does_not_create_registry() {
    let temp = Temp::new();
    let registry = temp.registry();
    assert!(matches!(
        registry.remove(&"one@example.org".parse().unwrap()),
        Err(StateError::NotRegistered)
    ));
    assert!(!temp.0.join("extstream").exists());
}

#[test]
fn installed_identity_is_separate_and_registration_cannot_set_it() {
    let temp = Temp::new();
    let registry = temp.registry();
    let mut original = source("one@example.org");
    let installed = InstalledIdentity {
        path: temp.0.join("one@example.org"),
        fingerprint: Sha256Digest::from_bytes([7; 32]),
        asset: None,
    };
    original.installed = Some(installed.clone());
    assert!(registry.add(original.clone()).is_err());
    assert!(!temp.state().exists());
    original.installed = None;
    registry.add(original.clone()).unwrap();
    let old: serde_json::Value = serde_json::from_slice(&fs::read(temp.state()).unwrap()).unwrap();
    assert!(old["sources"][0].get("installed").is_none());
    let mut new = old;
    new["sources"][0]["installed"] = serde_json::to_value(installed.clone()).unwrap();
    private_write(&temp.state(), &serde_json::to_vec(&new).unwrap());
    original.installed = Some(installed);
    assert_eq!(registry.list().unwrap(), vec![original]);
    registry.add(source("two@example.org")).unwrap();
    assert!(registry.list().unwrap()[0].installed.is_some());
    new["sources"][0]["installed"]["path"] = serde_json::json!("/wrong@example.org");
    private_write(&temp.state(), &serde_json::to_vec(&new).unwrap());
    assert!(registry.list().is_err());
}

#[test]
fn adoption_preserves_baseline_and_refuses_stale_or_already_managed_source() {
    let temp = Temp::new();
    let registry = temp.registry();
    let source = source("one@example.org");
    registry.add(source.clone()).unwrap();
    let identity = InstalledIdentity {
        path: temp.0.join("one@example.org"),
        fingerprint: Sha256Digest::from_bytes([7; 32]),
        asset: None,
    };
    let mut stale = source.clone();
    stale.release_tag = "v2".into();
    assert!(registry.adopt(&stale, identity.clone()).is_err());
    let mut false_provenance = identity.clone();
    false_provenance.asset = Some(source.accepted_asset);
    assert!(registry.adopt(&source, false_provenance).is_err());
    let mut wrong_path = identity.clone();
    wrong_path.path = temp.0.join("wrong@example.org");
    assert!(registry.adopt(&source, wrong_path).is_err());
    assert_eq!(registry.list().unwrap(), vec![source.clone()]);
    let lock = File::open(temp.0.join("extstream/state.lock")).unwrap();
    lock.try_lock().unwrap();
    assert!(matches!(
        registry.adopt(&source, identity.clone()),
        Err(StateError::Busy)
    ));
    drop(lock);
    registry.adopt(&source, identity.clone()).unwrap();
    let mut expected = source.clone();
    expected.installed = Some(identity.clone());
    assert_eq!(registry.list().unwrap(), vec![expected]);
    assert!(registry.adopt(&source, identity).is_err());
}

#[test]
fn durable_intent_serializes_tracking_and_survives_reopening() {
    use extstream::transaction::{Intent, Operation, Trees, move_tree, observe_tree};

    let temp = Temp::new();
    let registry = temp.registry();
    let before = source("one@example.org");
    registry.add(before.clone()).unwrap();
    let destination = temp.0.join("one@example.org");
    let candidate = temp.0.join("candidate");
    fs::create_dir(&candidate).unwrap();
    fs::write(candidate.join("extension.js"), b"verified package").unwrap();
    let fingerprint = observe_tree(&candidate).unwrap().unwrap();
    let mut after = before.clone();
    after.installed = Some(InstalledIdentity {
        path: destination.clone(),
        fingerprint,
        asset: Some(before.accepted_asset),
    });
    let intent = Intent {
        operation: Operation::Replace,
        before: before.clone(),
        after: after.clone(),
        candidate: candidate.clone(),
        previous: temp.0.join("previous"),
    };
    let observe = || Trees {
        destination: observe_tree(&destination).unwrap(),
        candidate: observe_tree(&candidate).unwrap(),
        previous: None,
    };
    let guard = registry.transaction().unwrap();
    guard.record(&intent, observe()).unwrap();
    assert!(guard.record(&intent, observe()).is_err());
    assert!(guard.commit(observe()).is_err());
    assert!(guard.finish(observe()).is_err());
    assert!(matches!(
        registry.remove(&before.uuid),
        Err(StateError::Busy)
    ));
    drop(guard);
    assert_eq!(
        temp.registry().pending_intent().unwrap(),
        Some(intent.clone())
    );
    assert!(registry.remove(&before.uuid).is_err());
    assert!(registry.add(source("two@example.org")).is_err());
    assert_eq!(registry.list().unwrap(), vec![before.clone()]);
    let guard = registry.transaction().unwrap();
    assert!(
        move_tree(
            &candidate,
            &destination,
            Sha256Digest::from_bytes([0; 32]),
            None
        )
        .is_err()
    );
    assert!(!destination.exists());
    move_tree(&candidate, &destination, fingerprint, None).unwrap();
    drop(guard);
    // Process interruption after the durable rename, before registry commit.
    let reopened = temp.registry();
    let guard = reopened.transaction().unwrap();
    assert_eq!(guard.pending().unwrap(), Some(intent));
    guard.commit(observe()).unwrap();
    drop(guard);
    assert_eq!(reopened.list().unwrap(), vec![after.clone()]);
    assert!(reopened.pending_intent().unwrap().is_some());
    let guard = reopened.transaction().unwrap();
    guard.finish(observe()).unwrap();
    drop(guard);
    assert!(reopened.pending_intent().unwrap().is_none());
    assert_eq!(reopened.list().unwrap(), vec![after]);
}

#[test]
fn atomic_exchange_refuses_unrecognized_or_existing_target() {
    use extstream::transaction::{move_tree, observe_tree};

    let temp = Temp::new();
    let first = temp.0.join("first");
    let second = temp.0.join("second");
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
fn full_transaction_cycle_reopens_at_every_step_and_preserves_conflicts() {
    use extstream::transaction::{Intent, Operation, Recovery, advance, begin, observe_tree};

    let temp = Temp::new();
    let registry = temp.registry();
    let mut current = source("one@example.org");
    registry.add(current.clone()).unwrap();
    let destination = temp.0.join("one@example.org");
    let candidate = temp.0.join("candidate");
    let previous = temp.0.join("previous");

    // Fresh install plus two upgrades exercise both backup rotation cases.
    for version in 1..=3_u8 {
        fs::create_dir(&candidate).unwrap();
        fs::write(candidate.join("extension.js"), [version]).unwrap();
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
        {
            let guard = registry.transaction().unwrap();
            begin(&guard, &intent).unwrap();
            assert_eq!(advance(&guard, false).unwrap(), Recovery::NotApplied);
        }
        // Reopen the registry and release the OS lock after every action,
        // simulating interruption at each completed operation boundary.
        let mut steps = vec![Recovery::NotApplied, Recovery::CommitRegistry];
        if version > 1 {
            steps.push(Recovery::RotateBackup);
        }
        if version > 2 {
            steps.push(Recovery::DiscardSuperseded);
        }
        steps.push(Recovery::Finish);
        for expected in steps {
            let reopened = temp.registry();
            let guard = reopened.transaction().unwrap();
            assert_eq!(advance(&guard, true).unwrap(), expected);
        }
        assert!(registry.pending_intent().unwrap().is_none());
        assert_eq!(registry.list().unwrap(), vec![after.clone()]);
        assert_eq!(fs::read(destination.join("extension.js")).unwrap(), [version]);
        assert!(!candidate.exists());
        if version > 1 {
            assert_eq!(
                fs::read(previous.join("extension.js")).unwrap(),
                [version - 1]
            );
        }
        current = after;
    }

    let mut after = current.clone();
    after.installed = current.previous.clone();
    after.previous = current.installed.clone();
    let intent = Intent {
        operation: Operation::Rollback,
        before: current.clone(),
        after: after.clone(),
        candidate: candidate.clone(),
        previous: previous.clone(),
    };
    {
        let guard = registry.transaction().unwrap();
        begin(&guard, &intent).unwrap();
    }
    fs::write(previous.join("extension.js"), b"external edit").unwrap();
    {
        let guard = registry.transaction().unwrap();
        assert!(advance(&guard, true).is_err());
        assert_eq!(guard.pending().unwrap(), Some(intent));
    }
    assert_eq!(registry.list().unwrap(), vec![current]);
    assert_eq!(fs::read(destination.join("extension.js")).unwrap(), [3]);
    assert_eq!(fs::read(previous.join("extension.js")).unwrap(), b"external edit");
    // Restore the known fingerprint; recovery must be repeatable.
    fs::write(previous.join("extension.js"), [2]).unwrap();
    for expected in [Recovery::NotApplied, Recovery::CommitRegistry, Recovery::Finish] {
        let reopened = temp.registry();
        let guard = reopened.transaction().unwrap();
        assert_eq!(advance(&guard, true).unwrap(), expected);
    }
    assert_eq!(registry.list().unwrap(), vec![after]);
    assert!(registry.pending_intent().unwrap().is_none());
    assert_eq!(fs::read(destination.join("extension.js")).unwrap(), [2]);
    assert_eq!(fs::read(previous.join("extension.js")).unwrap(), [3]);
}
