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

fn seed_action(
    session: &extstream::state::BackgroundSession<'_>,
    tracked: &Source,
) -> extstream::background::UpdateAction {
    use extstream::background::{BackgroundState, check_batch};
    use extstream::github::{CheckResult, CheckStatus};

    let sources = [tracked.clone()];
    let mut asset = tracked.accepted_asset;
    asset.release_id = 5.try_into().unwrap();
    asset.asset_id = 6.try_into().unwrap();
    let batch = check_batch(&sources, None, |_| {
        Ok(CheckResult {
            status: CheckStatus::NewerTag,
            latest_tag: Some("v2".into()),
            candidate_asset: Some(asset),
        })
    });
    let mut state = BackgroundState::default();
    let notices = state.observe(&sources, &batch).unwrap();
    let action = state.prepare_action(tracked, &notices[0]).unwrap();
    state.acknowledge(&notices);
    session.save(&state).unwrap();
    action
}

#[test]
fn explicit_retrust_preserves_local_history_and_revokes_auto() {
    let temp = Temp::new();
    let registry = temp.registry();
    let mut old = source("one@example.org");
    old.installed = Some(InstalledIdentity {
        path: temp.0.join(old.uuid.as_str()),
        fingerprint: Sha256Digest::from_bytes([1; 32]),
        asset: Some(old.accepted_asset),
    });
    let mut backup = old.installed.clone().unwrap();
    backup.fingerprint = Sha256Digest::from_bytes([2; 32]);
    old.previous = Some(backup);
    registry.add(source("one@example.org")).unwrap();
    private_write(
        &temp.state(),
        &serde_json::to_vec(&serde_json::json!({
            "version": 1, "sources": [&old], "automatic": [&old.uuid]
        }))
        .unwrap(),
    );
    let mut target = old.clone();
    target.release_tag = "v2".into();
    target.accepted_asset.release_id = 5.try_into().unwrap();
    target.accepted_asset.asset_id = 6.try_into().unwrap();
    let mut changed = target.clone();
    changed.repository.owner_id = 99.try_into().unwrap();
    assert!(registry.retrust(&old, &changed).is_err());
    changed = target.clone();
    changed.previous = None;
    assert!(registry.retrust(&old, &changed).is_err());
    assert_eq!(registry.list().unwrap(), vec![old.clone()]);
    assert!(registry.automatic_updates(&old.uuid).unwrap());
    registry.retrust(&old, &target).unwrap();
    assert_eq!(registry.list().unwrap(), vec![target.clone()]);
    assert!(!registry.automatic_updates(&old.uuid).unwrap());
    assert!(!target.has_verified_baseline());
    assert!(registry.retrust(&old, &target).is_err());
    assert!(registry.set_automatic_updates(&target, true).is_err());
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
fn automatic_permission_is_explicit_local_and_revoked_on_remove() {
    let temp = Temp::new();
    let registry = temp.registry();
    let original = source("one@example.org");
    registry.add(original.clone()).unwrap();
    assert!(!registry.automatic_updates(&original.uuid).unwrap());
    assert!(registry.set_automatic_updates(&original, true).is_err());
    let identity = InstalledIdentity {
        path: temp.0.join(original.uuid.as_str()),
        fingerprint: Sha256Digest::from_bytes([7; 32]),
        asset: None,
    };
    registry.adopt(&original, identity).unwrap();
    let adopted = registry.list().unwrap().pop().unwrap();
    assert!(registry.set_automatic_updates(&original, true).is_err());
    assert!(registry.set_automatic_updates(&adopted, true).is_err());
    assert!(!registry.automatic_updates(&original.uuid).unwrap());

    // A previous development registry may already contain explicit consent
    // for an unverified tree. It remains readable and consent is revocable.
    private_write(
        &temp.state(),
        &serde_json::to_vec(&serde_json::json!({
            "version": 1, "sources": [&adopted], "automatic": [&original.uuid]
        }))
        .unwrap(),
    );
    assert!(registry.automatic_updates(&original.uuid).unwrap());
    registry.set_automatic_updates(&adopted, false).unwrap();
    assert!(!registry.automatic_updates(&original.uuid).unwrap());

    // Seed a different recorded release (e.g. after rollback), then an
    // exactly verified installed baseline, using isolated registry fixtures.
    let mut verified = adopted.clone();
    let mut different = original.accepted_asset;
    different.release_id = 99.try_into().unwrap();
    verified.installed.as_mut().unwrap().asset = Some(different);
    private_write(
        &temp.state(),
        &serde_json::to_vec(&serde_json::json!({
            "version": 1, "sources": [&verified]
        }))
        .unwrap(),
    );
    assert!(registry.set_automatic_updates(&verified, true).is_err());
    verified.installed.as_mut().unwrap().asset = Some(original.accepted_asset);
    private_write(
        &temp.state(),
        &serde_json::to_vec(&serde_json::json!({
            "version": 1, "sources": [&verified]
        }))
        .unwrap(),
    );
    registry.set_automatic_updates(&verified, true).unwrap();
    assert!(registry.automatic_updates(&original.uuid).unwrap());
    let exported = extstream::state::PortableConfig::from_sources(std::slice::from_ref(&verified));
    let bytes = exported.encode().unwrap();
    assert!(!String::from_utf8(bytes).unwrap().contains("automatic"));
    registry.set_automatic_updates(&verified, false).unwrap();
    assert!(!registry.automatic_updates(&original.uuid).unwrap());
    registry.set_automatic_updates(&verified, true).unwrap();
    registry.remove(&original.uuid).unwrap();
    registry.add(original.clone()).unwrap();
    assert!(!registry.automatic_updates(&original.uuid).unwrap());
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
    use extstream::transaction::{Intent, Operation, Recovery, advance, begin, observe_tree};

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
    let guard = registry.transaction().unwrap();
    begin(&guard, &intent).unwrap();
    assert!(begin(&guard, &intent).is_err());
    assert_eq!(advance(&guard, false).unwrap(), Recovery::NotApplied);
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
    fs::create_dir(&destination).unwrap();
    fs::write(destination.join("extension.js"), b"unrecognized").unwrap();
    assert!(advance(&guard, true).is_err());
    assert_eq!(
        fs::read(destination.join("extension.js")).unwrap(),
        b"unrecognized"
    );
    assert_eq!(observe_tree(&candidate).unwrap(), Some(fingerprint));
    fs::remove_dir_all(&destination).unwrap();
    assert_eq!(advance(&guard, true).unwrap(), Recovery::NotApplied);
    drop(guard);
    // Process interruption after the durable rename, before registry commit.
    let reopened = temp.registry();
    let guard = reopened.transaction().unwrap();
    assert_eq!(guard.pending().unwrap(), Some(intent));
    assert_eq!(advance(&guard, true).unwrap(), Recovery::CommitRegistry);
    drop(guard);
    assert_eq!(reopened.list().unwrap(), vec![after.clone()]);
    assert!(reopened.pending_intent().unwrap().is_some());
    let guard = reopened.transaction().unwrap();
    assert_eq!(advance(&guard, true).unwrap(), Recovery::Finish);
    drop(guard);
    assert!(reopened.pending_intent().unwrap().is_none());
    assert_eq!(reopened.list().unwrap(), vec![after]);
}

#[test]
fn full_transaction_cycle_reopens_at_every_step_and_preserves_conflicts() {
    use extstream::transaction::{
        Intent, Operation, Recovery, abandon, advance, begin, observe_tree,
    };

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
            let before_trees = [
                observe_tree(&destination).unwrap(),
                observe_tree(&candidate).unwrap(),
                observe_tree(&previous).unwrap(),
            ];
            let before_state = fs::read(temp.state()).unwrap();
            abandon(&guard, &intent).unwrap();
            assert!(guard.pending().unwrap().is_none());
            assert_eq!(fs::read(temp.state()).unwrap(), before_state);
            assert_eq!(
                before_trees,
                [
                    observe_tree(&destination).unwrap(),
                    observe_tree(&candidate).unwrap(),
                    observe_tree(&previous).unwrap(),
                ]
            );
            // Re-recording the same recognized intent is safe in this fixture.
            begin(&guard, &intent).unwrap();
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
            if expected == Recovery::NotApplied {
                assert!(abandon(&guard, &intent).is_err());
                assert_eq!(guard.pending().unwrap(), Some(intent.clone()));
            }
        }
        assert!(registry.pending_intent().unwrap().is_none());
        assert_eq!(registry.list().unwrap(), vec![after.clone()]);
        assert_eq!(
            fs::read(destination.join("extension.js")).unwrap(),
            [version]
        );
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
    let intent = extstream::transaction::rollback_intent(&current, &candidate, &previous).unwrap();
    assert_eq!(intent.after, after);
    {
        let guard = registry.transaction().unwrap();
        begin(&guard, &intent).unwrap();
    }
    assert_eq!(
        extstream::transaction::inspect_recovery(&registry, &intent).unwrap(),
        Recovery::NotApplied
    );
    {
        let guard = registry.transaction().unwrap();
        abandon(&guard, &intent).unwrap();
        assert_eq!(registry.list().unwrap(), vec![current.clone()]);
        assert!(guard.pending().unwrap().is_none());
        assert_eq!(fs::read(destination.join("extension.js")).unwrap(), [3]);
        assert_eq!(fs::read(previous.join("extension.js")).unwrap(), [2]);
        begin(&guard, &intent).unwrap();
    }
    fs::write(previous.join("extension.js"), b"external edit").unwrap();
    assert_eq!(
        extstream::transaction::inspect_recovery(&registry, &intent).unwrap(),
        Recovery::Conflict
    );
    {
        let guard = registry.transaction().unwrap();
        assert!(advance(&guard, true).is_err());
        assert!(abandon(&guard, &intent).is_err());
        assert_eq!(guard.pending().unwrap(), Some(intent.clone()));
    }
    assert_eq!(registry.list().unwrap(), vec![current]);
    assert_eq!(fs::read(destination.join("extension.js")).unwrap(), [3]);
    assert_eq!(
        fs::read(previous.join("extension.js")).unwrap(),
        b"external edit"
    );
    // Restore the known fingerprint; recovery must be repeatable.
    fs::write(previous.join("extension.js"), [2]).unwrap();
    for expected in [
        Recovery::NotApplied,
        Recovery::CommitRegistry,
        Recovery::Finish,
    ] {
        let reopened = temp.registry();
        let guard = reopened.transaction().unwrap();
        assert_eq!(advance(&guard, true).unwrap(), expected);
    }
    assert_eq!(registry.list().unwrap(), vec![after.clone()]);
    assert!(registry.pending_intent().unwrap().is_none());
    assert_eq!(fs::read(destination.join("extension.js")).unwrap(), [2]);
    assert_eq!(fs::read(previous.join("extension.js")).unwrap(), [3]);

    fs::create_dir(&candidate).unwrap();
    fs::write(candidate.join("extension.js"), [2]).unwrap();
    let mut refreshed = after.clone();
    refreshed.accepted_asset.release_id = 9.try_into().unwrap();
    refreshed.release_tag = "v9".into();
    refreshed.installed.as_mut().unwrap().asset = Some(refreshed.accepted_asset);
    let intent = Intent {
        operation: Operation::Refresh,
        before: after.clone(),
        after: refreshed,
        candidate: candidate.clone(),
        previous: previous.clone(),
    };
    let guard = registry.transaction().unwrap();
    begin(&guard, &intent).unwrap();
    abandon(&guard, &intent).unwrap();
    assert_eq!(registry.list().unwrap(), vec![after.clone()]);
    assert_eq!(fs::read(candidate.join("extension.js")).unwrap(), [2]);
    assert_eq!(fs::read(previous.join("extension.js")).unwrap(), [3]);
    assert!(guard.pending().unwrap().is_none());
    drop(guard);
    // Abandonment releases the global registry mutation gate.
    registry.add(source("other@example.org")).unwrap();
    let guard = registry.transaction().unwrap();
    begin(&guard, &intent).unwrap();
    assert_eq!(advance(&guard, true).unwrap(), Recovery::NotApplied);
    assert!(abandon(&guard, &intent).is_err());
    assert_eq!(guard.pending().unwrap(), Some(intent));
}

#[test]
fn refuses_transaction_if_final_registry_would_exceed_size_limit() {
    use extstream::transaction::{Intent, Operation, begin, observe_tree};

    let temp = Temp::new();
    let registry = temp.registry();
    let before = source("one@example.org");
    registry.add(before.clone()).unwrap();
    let mut sources = vec![before.clone()];
    for index in 0..200 {
        sources.push(source(&format!("filler{index}@example.org")));
    }
    const LIMIT: usize = 256 * 1024;
    let encoded = |sources: &[Source]| {
        serde_json::to_vec_pretty(&serde_json::json!({
            "version": 1,
            "sources": sources,
        }))
        .unwrap()
    };
    // Leave 32 bytes of headroom in a valid registry. Every filler tag
    // remains within the individual tag limit; no malformed state is used.
    let mut remaining = LIMIT - 32 - encoded(&sources).len();
    for item in sources.iter_mut().skip(1) {
        let add = remaining.min(1024 - item.release_tag.len());
        item.release_tag.push_str(&"x".repeat(add));
        remaining -= add;
    }
    assert_eq!(remaining, 0);
    let original = encoded(&sources);
    assert_eq!(original.len(), LIMIT - 32);
    private_write(&temp.state(), &original);
    assert_eq!(registry.list().unwrap(), sources);

    let destination = temp.0.join(before.uuid.as_str());
    let candidate = temp.0.join("candidate");
    fs::create_dir(&candidate).unwrap();
    fs::write(candidate.join("extension.js"), b"new").unwrap();
    let fingerprint = observe_tree(&candidate).unwrap().unwrap();
    let mut after = before.clone();
    after.installed = Some(InstalledIdentity {
        path: destination.clone(),
        fingerprint,
        asset: Some(after.accepted_asset),
    });
    let intent = Intent {
        operation: Operation::Replace,
        before,
        after,
        candidate: candidate.clone(),
        previous: temp.0.join("previous"),
    };
    let guard = registry.transaction().unwrap();
    let error = begin(&guard, &intent).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("Registry record exceeds size limit")
    );
    assert!(guard.pending().unwrap().is_none());
    assert!(!destination.exists());
    assert_eq!(observe_tree(&candidate).unwrap(), Some(fingerprint));
    assert_eq!(fs::read(temp.state()).unwrap(), original);
}

#[test]
fn notification_action_is_bound_to_installed_source_and_candidate() {
    use extstream::background::{BackgroundState, check_batch};
    use extstream::github::{CheckResult, CheckStatus};

    let mut tracked = source("one@example.org");
    tracked.installed = Some(InstalledIdentity {
        path: "/home/local/extensions/one@example.org".into(),
        fingerprint: Sha256Digest::from_bytes([1; 32]),
        asset: Some(tracked.accepted_asset),
    });
    let sources = [tracked.clone()];
    let mut asset = tracked.accepted_asset;
    asset.release_id = 10.try_into().unwrap();
    asset.asset_id = 11.try_into().unwrap();
    let candidate = || CheckResult {
        status: CheckStatus::NewerTag,
        latest_tag: Some("v2".into()),
        candidate_asset: Some(asset),
    };
    let mut state = BackgroundState::default();
    let batch = check_batch(&sources, None, |_| Ok(candidate()));
    let pending = state.observe(&sources, &batch).unwrap();
    let first = state.prepare_action(&tracked, &pending[0]).unwrap();
    assert!(first.matches(&tracked, &candidate()).unwrap());

    let mut changed = candidate();
    changed.latest_tag = Some("v3".into());
    assert!(!first.matches(&tracked, &changed).unwrap());
    changed = candidate();
    changed.candidate_asset.as_mut().unwrap().digest = Sha256Digest::from_bytes([9; 32]);
    assert!(!first.matches(&tracked, &changed).unwrap());
    let mut changed_source = tracked.clone();
    changed_source.installed.as_mut().unwrap().fingerprint = Sha256Digest::from_bytes([2; 32]);
    assert!(!first.matches(&changed_source, &candidate()).unwrap());
    changed_source = tracked.clone();
    changed_source.repository.owner_id = 99.try_into().unwrap();
    assert!(!first.matches(&changed_source, &candidate()).unwrap());

    let second = state.prepare_action(&tracked, &pending[0]).unwrap();
    assert_ne!(first.token, second.token);
    assert!(state.action(first.token).is_none());
    assert_eq!(state.action(second.token), Some(&second));
    state.acknowledge(&pending);
    state.record_attempts(&sources, &batch, 100, None).unwrap();
    assert!(state.prune(&[changed_source]));
    assert!(state.action(second.token).is_none());
    assert_eq!(state.due(&sources, 101, 24).unwrap(), sources);
    assert_eq!(state.observe(&sources, &batch).unwrap().len(), 1);

    let mut adopted = tracked.clone();
    adopted.installed.as_mut().unwrap().asset = None;
    assert!(state.prepare_action(&adopted, &pending[0]).is_err());
}

#[test]
fn informational_candidate_becomes_due_and_actionable_after_verified_install() {
    use extstream::background::{BackgroundState, DEFAULT_INTERVAL_HOURS, check_batch};
    use extstream::github::{CheckResult, CheckStatus};

    let mut tracked = source("one@example.org");
    let check = |source: &Source| {
        let mut asset = source.accepted_asset;
        asset.release_id = 10.try_into().unwrap();
        asset.asset_id = 11.try_into().unwrap();
        Ok(CheckResult {
            status: CheckStatus::NewerTag,
            latest_tag: Some("v2".into()),
            candidate_asset: Some(asset),
        })
    };
    let mut state = BackgroundState::default();
    let batch = check_batch(std::slice::from_ref(&tracked), None, check);
    let pending = state
        .observe(std::slice::from_ref(&tracked), &batch)
        .unwrap();
    assert_eq!(pending.len(), 1);
    assert!(state.prepare_action(&tracked, &pending[0]).is_err());
    state.acknowledge(&pending);
    state
        .record_attempts(std::slice::from_ref(&tracked), &batch, 100, None)
        .unwrap();
    let mut state: BackgroundState =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    assert!(
        state
            .due(std::slice::from_ref(&tracked), 101, DEFAULT_INTERVAL_HOURS)
            .unwrap()
            .is_empty()
    );
    tracked.installed = Some(InstalledIdentity {
        path: "/home/local/extensions/one@example.org".into(),
        fingerprint: Sha256Digest::from_bytes([1; 32]),
        asset: Some(tracked.accepted_asset),
    });
    let sources = [tracked.clone()];
    assert_eq!(
        state.due(&sources, 101, DEFAULT_INTERVAL_HOURS).unwrap(),
        sources
    );
    let batch = check_batch(&sources, None, check);
    let pending = state.observe(&sources, &batch).unwrap();
    assert_eq!(pending.len(), 1);
    let action = state.prepare_action(&tracked, &pending[0]).unwrap();
    assert!(action.matches(&tracked, &check(&tracked).unwrap()).unwrap());
    state.acknowledge(&pending);
    state.record_attempts(&sources, &batch, 101, None).unwrap();
    assert!(state.observe(&sources, &batch).unwrap().is_empty());
    assert!(
        state
            .due(&sources, 102, DEFAULT_INTERVAL_HOURS)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn delivery_warning_is_deduplicated_and_retried_after_resolution() {
    use extstream::background::BackgroundState;
    use extstream::state::PendingDelivery;

    let before = source("one@example.org");
    let mut target = before.clone();
    target.release_tag = "v2".into();
    let record = PendingDelivery {
        before,
        target,
        candidate: Sha256Digest::from_bytes([1; 32]),
        delivered: Sha256Digest::from_bytes([2; 32]),
    };
    let mut state = BackgroundState::default();
    assert!(state.delivery_warning_due(&record).unwrap());
    assert!(state.delivery_warning_due(&record).unwrap());
    state.acknowledge_delivery_warning(&record).unwrap();
    let mut state: BackgroundState =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    assert!(!state.delivery_warning_due(&record).unwrap());
    let mut changed = record.clone();
    changed.candidate = Sha256Digest::from_bytes([3; 32]);
    assert!(state.delivery_warning_due(&changed).unwrap());
    state.clear_delivery_warning(&record.before.uuid);
    assert!(state.delivery_warning_due(&record).unwrap());
    state.acknowledge_delivery_warning(&record).unwrap();
    assert!(state.prune_delivery_warnings(&[]));
    assert!(state.delivery_warning_due(&record).unwrap());
}

#[test]
fn reconciliation_rotation_does_not_starve_later_sources() {
    use extstream::background::BackgroundState;
    use extstream::state::PendingDelivery;

    let records: Vec<_> = (0..23)
        .rev()
        .map(|index| {
            let before = source(&format!("{index:02}@example.org"));
            let mut target = before.clone();
            target.release_tag = "v2".into();
            PendingDelivery {
                before,
                target,
                candidate: Sha256Digest::from_bytes([1; 32]),
                delivered: Sha256Digest::from_bytes([2; 32]),
            }
        })
        .collect();
    let mut state = BackgroundState::default();
    for (start, end) in [
        ("00@example.org", "09@example.org"),
        ("10@example.org", "19@example.org"),
        ("20@example.org", "06@example.org"),
    ] {
        let batch = state.reconciliation_batch(&records);
        assert_eq!(batch.len(), 10);
        assert_eq!(batch[0].before.uuid.as_str(), start);
        assert_eq!(batch[9].before.uuid.as_str(), end);
    }
}

#[test]
fn background_revoke_without_action_makes_source_due() {
    use extstream::background::{BackgroundState, check_batch};
    use extstream::github::{CheckResult, CheckStatus};

    let tracked = source("one@example.org");
    let sources = [tracked.clone()];
    let mut state = BackgroundState::default();
    let batch = check_batch(&sources, None, |_| {
        Ok(CheckResult {
            status: CheckStatus::Unchanged,
            latest_tag: Some("v1".into()),
            candidate_asset: None,
        })
    });
    state.record_attempts(&sources, &batch, 100, None).unwrap();
    assert!(state.due(&sources, 101, 24).unwrap().is_empty());
    assert!(state.revoke_action(&tracked.uuid));
    assert_eq!(state.due(&sources, 101, 24).unwrap(), sources);
    assert!(!state.revoke_action(&tracked.uuid));
}

#[test]
fn notification_retry_keeps_all_unsent_sources_due() {
    use extstream::background::{BackgroundState, check_batch};
    use extstream::github::{CheckResult, CheckStatus};

    let sources = [
        source("a@example.org"),
        source("b@example.org"),
        source("c@example.org"),
    ];
    let mut state = BackgroundState::default();
    let batch = check_batch(&sources, None, |source| {
        let mut asset = source.accepted_asset;
        asset.release_id = 10.try_into().unwrap();
        Ok(CheckResult {
            status: CheckStatus::NewerTag,
            latest_tag: Some("v2".into()),
            candidate_asset: Some(asset),
        })
    });
    let pending = state.observe(&sources, &batch).unwrap();
    state.record_attempts(&sources, &batch, 100, None).unwrap();
    state.acknowledge(&pending[..1]);
    let mut retry = state.clone();
    retry.defer_notification(&pending[1..], 100);
    assert_eq!(retry.due(&sources, 1901, 168).unwrap(), sources[1..]);
    assert_eq!(retry.observe(&sources, &batch).unwrap().len(), 2);
}

#[test]
fn background_state_is_private_atomic_and_independently_locked() {
    use extstream::background::check_batch;
    use extstream::github::{CheckResult, CheckStatus};

    let temp = Temp::new();
    let registry = temp.registry();
    let tracked = source("one@example.org");
    registry.add(tracked.clone()).unwrap();
    let original = fs::read(temp.state()).unwrap();
    let session = registry.background().unwrap();
    assert!(matches!(registry.background(), Err(StateError::Busy)));
    assert!(registry.transaction().is_ok());
    let mut state = session.load().unwrap();
    let sources = registry.list().unwrap();
    let batch = check_batch(&sources, None, |source| {
        let mut asset = source.accepted_asset;
        asset.release_id = 10.try_into().unwrap();
        asset.asset_id = 11.try_into().unwrap();
        Ok(CheckResult {
            status: CheckStatus::NewerTag,
            latest_tag: Some("v2".into()),
            candidate_asset: Some(asset),
        })
    });
    let pending = state.observe(&sources, &batch).unwrap();
    assert_eq!(pending.len(), 1);
    state.acknowledge(&pending);
    session.save(&state).unwrap();
    drop(session);
    let session = registry.background().unwrap();
    let mut restored = session.load().unwrap();
    assert_eq!(restored, state);
    assert_eq!(restored.cursor(), Some(&tracked.uuid));
    assert!(restored.observe(&sources, &batch).unwrap().is_empty());
    let path = temp.0.join("extstream/background.json");
    assert_eq!(
        fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    assert_eq!(fs::read(temp.state()).unwrap(), original);
    drop(session);

    // Unknown schemas and symlinks must not be overwritten by a normal run.
    let invalid = br#"{"version":2,"cursor":null,"notified":[]}"#;
    private_write(&path, invalid);
    let session = registry.background().unwrap();
    assert!(session.load().is_err());
    assert_eq!(fs::read(&path).unwrap(), invalid);
    drop(session);
    fs::remove_file(&path).unwrap();
    symlink(temp.state(), &path).unwrap();
    assert!(registry.background().unwrap().load().is_err());
    assert_eq!(fs::read(temp.state()).unwrap(), original);
}

#[test]
fn portable_roundtrip_excludes_local_identity_and_preserves_existing_state() {
    use extstream::state::PortableConfig;

    let mut first = source("one@example.org");
    first.installed = Some(InstalledIdentity {
        path: "/home/local/private/one@example.org".into(),
        fingerprint: Sha256Digest::from_bytes([1; 32]),
        asset: Some(first.accepted_asset),
    });
    let second = source("two@example.org");
    let config = PortableConfig::from_sources(&[second.clone(), first.clone()]);
    let bytes = config.encode().unwrap();
    assert_eq!(
        bytes,
        PortableConfig::from_sources(&[first.clone(), second.clone()])
            .encode()
            .unwrap()
    );
    let json = String::from_utf8(bytes.clone()).unwrap();
    for excluded in [
        "installed",
        "previous",
        "/home/local/private",
        "fingerprint",
    ] {
        assert!(!json.contains(excluded));
    }
    let decoded = PortableConfig::decode(&bytes).unwrap();
    assert_eq!(decoded, config);
    assert_eq!(
        decoded.new_sources(std::slice::from_ref(&first)).unwrap(),
        vec![second]
    );
    assert_eq!(decoded.new_sources(&[]).unwrap()[0].installed, None);
    first.repository.owner_id = 99.try_into().unwrap();
    assert!(matches!(
        decoded.new_sources(std::slice::from_ref(&first)),
        Err(StateError::PortableConflict(uuid)) if uuid == first.uuid
    ));
    let mut selected = decoded;
    assert!(
        selected
            .select(&"missing@example.org".parse().unwrap())
            .is_err()
    );
    selected
        .select(&"two@example.org".parse().unwrap())
        .unwrap();
    assert_eq!(selected.new_sources(&[first]).unwrap().len(), 1);
}

#[test]
fn portable_rejects_untrusted_fields_duplicates_and_oversized_input() {
    use extstream::state::{MAX_PORTABLE_BYTES, PortableConfig};

    let config = PortableConfig::from_sources(&[source("one@example.org")]);
    let bytes = config.encode().unwrap();
    let original: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    for (key, value) in [
        ("version", serde_json::json!(2)),
        ("format", serde_json::json!("registry")),
        ("token", serde_json::json!("secret")),
    ] {
        let mut modified = original.clone();
        modified[key] = value;
        assert!(PortableConfig::decode(&serde_json::to_vec(&modified).unwrap()).is_err());
    }
    for key in ["installed", "previous", "trusted", "path"] {
        let mut modified = original.clone();
        modified["sources"][0][key] = serde_json::Value::Null;
        assert!(PortableConfig::decode(&serde_json::to_vec(&modified).unwrap()).is_err());
    }
    let mut duplicate = original.clone();
    duplicate["sources"] = serde_json::json!([
        original["sources"][0].clone(),
        original["sources"][0].clone()
    ]);
    assert!(PortableConfig::decode(&serde_json::to_vec(&duplicate).unwrap()).is_err());
    assert!(PortableConfig::decode(&vec![b' '; MAX_PORTABLE_BYTES as usize + 1]).is_err());
    assert!(PortableConfig::decode(b"{invalid").is_err());
}

#[test]
fn portable_import_is_atomic_and_refuses_stale_snapshot_or_local_identity() {
    let temp = Temp::new();
    let registry = temp.registry();
    let first = source("one@example.org");
    let second = source("two@example.org");
    let third = source("three@example.org");
    registry.add(first.clone()).unwrap();
    let snapshot = registry.list().unwrap();
    let original = fs::read(temp.state()).unwrap();
    let guard = registry.transaction().unwrap();
    assert!(matches!(
        registry.import_verified(&snapshot, std::slice::from_ref(&second)),
        Err(StateError::Busy)
    ));
    drop(guard);
    // A pending intent (including an unreadable or incomplete one) blocks
    // import even when no other process currently holds the registry lock.
    let intent = temp.0.join("extstream/intent.json");
    private_write(&intent, b"unrecognized pending intent");
    assert!(
        registry
            .import_verified(&snapshot, std::slice::from_ref(&second))
            .is_err()
    );
    assert_eq!(fs::read(temp.state()).unwrap(), original);
    fs::remove_file(intent).unwrap();
    let mut invalid = third.clone();
    invalid.installed = Some(InstalledIdentity {
        path: "/home/local/three@example.org".into(),
        fingerprint: Sha256Digest::from_bytes([1; 32]),
        asset: None,
    });
    assert!(
        registry
            .import_verified(&snapshot, &[second.clone(), invalid])
            .is_err()
    );
    assert!(
        registry
            .import_verified(&snapshot, &[second.clone(), first.clone()])
            .is_err()
    );
    assert_eq!(fs::read(temp.state()).unwrap(), original);
    registry.add(third.clone()).unwrap();
    let after = fs::read(temp.state()).unwrap();
    assert!(
        registry
            .import_verified(&snapshot, std::slice::from_ref(&second))
            .is_err()
    );
    assert_eq!(fs::read(temp.state()).unwrap(), after);
    registry
        .import_verified(
            &[first.clone(), third.clone()],
            std::slice::from_ref(&second),
        )
        .unwrap();
    assert_eq!(registry.list().unwrap(), vec![first, third, second]);
}

#[test]
fn portable_export_compacts_at_registry_size_boundary() {
    use extstream::state::{MAX_PORTABLE_BYTES, PortableConfig};

    // Fill a valid registry to its byte limit using bounded, valid release
    // tags. The portable format marker adds bytes to the pretty envelope.
    let mut sources: Vec<_> = (0..256)
        .map(|index| {
            let mut entry = source(&format!("source-{index:03}@example.org"));
            entry.release_tag = "x".repeat(900);
            entry
        })
        .collect();
    let internal = |entries: &[Source]| {
        serde_json::to_vec_pretty(&serde_json::json!({
            "version": 1,
            "sources": entries,
        }))
        .unwrap()
        .len()
    };
    while internal(&sources) >= MAX_PORTABLE_BYTES as usize {
        sources.pop().unwrap();
    }
    let mut remaining = MAX_PORTABLE_BYTES as usize - 1 - internal(&sources);
    for entry in &mut sources {
        let extra = remaining.min(1024 - entry.release_tag.len());
        entry.release_tag.push_str(&"x".repeat(extra));
        remaining -= extra;
    }
    assert_eq!(remaining, 0);
    assert_eq!(internal(&sources), MAX_PORTABLE_BYTES as usize - 1);
    let registry = Temp::new();
    registry.registry().import_verified(&[], &sources).unwrap();
    let config = PortableConfig::from_sources(&sources);
    assert!(serde_json::to_vec_pretty(&config).unwrap().len() >= MAX_PORTABLE_BYTES as usize);
    let bytes = config.encode().unwrap();
    assert!(bytes.len() <= MAX_PORTABLE_BYTES as usize);
    assert_eq!(bytes.iter().filter(|&&byte| byte == b'\n').count(), 1);
    assert_eq!(PortableConfig::decode(&bytes).unwrap(), config);
}

#[test]
fn published_preview_schema_one_is_read_without_rewriting_or_adoption() {
    let temp = Temp::new();
    let registry = temp.registry();
    fs::DirBuilder::new()
        .mode(0o700)
        .create(temp.0.join("extstream"))
        .unwrap();
    // Exact source-only record shape from published v0.1.0 src/state.rs.
    // Do not generate the fixture using today's Source serializer.
    let preview = br#"{
  "version": 1,
  "sources": [{
    "uuid": "one@example.org",
    "repository": {
      "repository_id": 1,
      "owner_id": 2,
      "url": "https://github.com/example/extension"
    },
    "asset_name": "extension.zip",
    "release_tag": "v1",
    "accepted_asset": {
      "release_id": 3,
      "asset_id": 4,
      "digest": "sha256:abababababababababababababababababababababababababababababababab"
    }
  }]
}"#;
    private_write(&temp.state(), preview);
    let tracked = source("one@example.org");
    assert_eq!(registry.list().unwrap(), vec![tracked.clone()]);
    assert!(registry.pending_intent().unwrap().is_none());
    assert!(!temp.0.join("extstream/background.json").exists());
    assert_eq!(fs::read(temp.state()).unwrap(), preview);

    let exported = extstream::state::PortableConfig::from_sources(&registry.list().unwrap());
    assert!(
        exported
            .new_sources(std::slice::from_ref(&tracked))
            .unwrap()
            .is_empty()
    );
    assert_eq!(fs::read(temp.state()).unwrap(), preview);
    let next = source("two@example.org");
    registry.add(next.clone()).unwrap();
    assert_eq!(registry.list().unwrap(), vec![tracked, next]);
    let written: serde_json::Value =
        serde_json::from_slice(&fs::read(temp.state()).unwrap()).unwrap();
    assert_eq!(written["version"], 1);
    for entry in written["sources"].as_array().unwrap() {
        assert!(entry.get("installed").is_none());
        assert!(entry.get("previous").is_none());
    }
}

#[test]
fn snapshot_keeps_source_mode_and_delivery_from_one_read() {
    let temp = Temp::new();
    let registry = temp.registry();
    let empty = registry.snapshot().unwrap();
    assert!(empty.sources().is_empty());
    assert!(!temp.0.join("extstream").exists());

    let mut tracked = source("one@example.org");
    registry.add(tracked.clone()).unwrap();
    tracked.installed = Some(InstalledIdentity {
        path: temp.0.join(tracked.uuid.as_str()),
        fingerprint: Sha256Digest::from_bytes([1; 32]),
        asset: Some(tracked.accepted_asset),
    });
    let mut target = tracked.clone();
    target.release_tag = "v2".into();
    target.accepted_asset.release_id = 5.try_into().unwrap();
    target.accepted_asset.asset_id = 6.try_into().unwrap();
    let delivery = extstream::state::PendingDelivery {
        before: tracked.clone(),
        target,
        candidate: Sha256Digest::from_bytes([2; 32]),
        delivered: Sha256Digest::from_bytes([3; 32]),
    };
    private_write(
        &temp.state(),
        &serde_json::to_vec(&serde_json::json!({
            "version": 1, "sources": [&tracked], "automatic": [&tracked.uuid],
            "deliveries": [&delivery]
        }))
        .unwrap(),
    );
    let snapshot = registry.snapshot().unwrap();
    // No filesystem reads through the snapshot, even if a later read fails.
    private_write(&temp.state(), b"invalid JSON");
    assert!(registry.snapshot().is_err());
    assert_eq!(snapshot.sources(), std::slice::from_ref(&tracked));
    assert!(snapshot.automatic_updates(&tracked.uuid));
    assert_eq!(snapshot.pending_delivery(&tracked.uuid), Some(&delivery));
}

#[test]
fn refused_tracking_changes_preserve_notification_history() {
    use extstream::background::{BackgroundState, check_batch};
    use extstream::github::{CheckResult, CheckStatus};

    let temp = Temp::new();
    let registry = temp.registry();
    let mut tracked = source("one@example.org");
    registry.add(tracked.clone()).unwrap();
    tracked.installed = Some(InstalledIdentity {
        path: temp.0.join(tracked.uuid.as_str()),
        fingerprint: Sha256Digest::from_bytes([1; 32]),
        asset: Some(tracked.accepted_asset),
    });
    tracked.previous = tracked.installed.clone();
    private_write(
        &temp.state(),
        &serde_json::to_vec(&serde_json::json!({
            "version": 1, "sources": [&tracked]
        }))
        .unwrap(),
    );
    let sources = [tracked.clone()];
    let mut asset = tracked.accepted_asset;
    asset.release_id = 5.try_into().unwrap();
    asset.asset_id = 6.try_into().unwrap();
    let batch = check_batch(&sources, None, |_| {
        Ok(CheckResult {
            status: CheckStatus::NewerTag,
            latest_tag: Some("v2".into()),
            candidate_asset: Some(asset),
        })
    });
    let mut state = BackgroundState::default();
    let notices = state.observe(&sources, &batch).unwrap();
    let action = state.prepare_action(&tracked, &notices[0]).unwrap();
    state.acknowledge(&notices);
    state.record_attempts(&sources, &batch, 100, None).unwrap();
    let session = registry.background().unwrap();
    session.save(&state).unwrap();
    let before = fs::read(temp.0.join("extstream/background.json")).unwrap();
    assert!(session.remove_source(&tracked.uuid, false).is_err());
    let mut stale = tracked.clone();
    stale.release_tag = "v0".into();
    assert!(session.set_automatic_updates(&stale, true).is_err());

    let mut target = tracked.clone();
    target.release_tag = "v2".into();
    target.accepted_asset = asset;
    assert!(session.retrust(&stale, &target).is_err());

    let registry_before = fs::read(temp.state()).unwrap();
    let delivery = extstream::state::PendingDelivery {
        before: tracked.clone(),
        target: target.clone(),
        candidate: Sha256Digest::from_bytes([2; 32]),
        delivered: Sha256Digest::from_bytes([3; 32]),
    };
    private_write(
        &temp.state(),
        &serde_json::to_vec(&serde_json::json!({
            "version": 1, "sources": [&tracked], "deliveries": [&delivery]
        }))
        .unwrap(),
    );
    assert!(session.remove_source(&tracked.uuid, false).is_err());
    assert!(session.retrust(&tracked, &target).is_err());
    private_write(&temp.state(), &registry_before);

    let guard = registry.transaction().unwrap();
    assert!(matches!(
        session.set_automatic_updates(&tracked, true),
        Err(StateError::Busy)
    ));
    drop(guard);
    assert_eq!(
        fs::read(temp.0.join("extstream/background.json")).unwrap(),
        before
    );
    assert_eq!(session.load().unwrap().action(action.token), Some(&action));

    // A file conflict after the pre-commit invalidation is conservative:
    // the source is unchanged and the capability is never resurrected.
    let blocked_temp = temp.0.join("extstream/state.json.tmp");
    fs::create_dir(&blocked_temp).unwrap();
    assert!(session.set_automatic_updates(&tracked, true).is_err());
    assert_eq!(fs::read(temp.state()).unwrap(), registry_before);
    assert!(blocked_temp.is_dir());
    assert!(session.load().unwrap().action(action.token).is_none());
    fs::remove_dir(&blocked_temp).unwrap();

    session.set_automatic_updates(&tracked, true).unwrap();
    assert!(session.load().unwrap().action(action.token).is_none());
    assert!(registry.automatic_updates(&tracked.uuid).unwrap());
}

#[test]
fn conditional_mode_revoke_preserves_pending_and_installed_identity() {
    let temp = Temp::new();
    let registry = temp.registry();
    let mut tracked = source("one@example.org");
    tracked.installed = Some(InstalledIdentity {
        path: temp.0.join(tracked.uuid.as_str()),
        fingerprint: Sha256Digest::from_bytes([1; 32]),
        asset: Some(tracked.accepted_asset),
    });
    registry.add(source("one@example.org")).unwrap();
    let mut target = tracked.clone();
    target.release_tag = "v2".into();
    target.accepted_asset.release_id = 5.try_into().unwrap();
    target.accepted_asset.asset_id = 6.try_into().unwrap();
    let pending = extstream::state::PendingDelivery {
        before: tracked.clone(),
        target,
        candidate: Sha256Digest::from_bytes([2; 32]),
        delivered: Sha256Digest::from_bytes([3; 32]),
    };
    private_write(
        &temp.state(),
        &serde_json::to_vec(&serde_json::json!({
            "version": 1, "sources": [&tracked], "automatic": [&tracked.uuid],
            "deliveries": [&pending]
        }))
        .unwrap(),
    );
    let session = registry.background().unwrap();
    session
        .set_automatic_updates_if(&tracked, true, Some(&pending), false)
        .unwrap();
    assert_eq!(registry.list().unwrap(), vec![tracked.clone()]);
    assert_eq!(
        registry.pending_delivery(&tracked.uuid).unwrap(),
        Some(pending)
    );
    assert!(!registry.automatic_updates(&tracked.uuid).unwrap());
}

#[test]
fn conditional_state_mismatches_do_not_write_registry_or_background() {
    for mismatch in ["source", "mode", "pending"] {
        let temp = Temp::new();
        let registry = temp.registry();
        let mut tracked = source("one@example.org");
        tracked.installed = Some(InstalledIdentity {
            path: temp.0.join(tracked.uuid.as_str()),
            fingerprint: Sha256Digest::from_bytes([1; 32]),
            asset: Some(tracked.accepted_asset),
        });
        registry.add(source("one@example.org")).unwrap();
        let mut target = tracked.clone();
        target.release_tag = "v2".into();
        target.accepted_asset.release_id = 5.try_into().unwrap();
        target.accepted_asset.asset_id = 6.try_into().unwrap();
        let pending = extstream::state::PendingDelivery {
            before: tracked.clone(),
            target,
            candidate: Sha256Digest::from_bytes([2; 32]),
            delivered: Sha256Digest::from_bytes([3; 32]),
        };
        let mode = mismatch == "mode";
        let has_pending = mismatch == "pending";
        private_write(
            &temp.state(),
            &serde_json::to_vec(&serde_json::json!({
                "version": 1, "sources": [&tracked],
                "automatic": if mode { vec![&tracked.uuid] } else { vec![] },
                "deliveries": if has_pending { vec![&pending] } else { vec![] }
            }))
            .unwrap(),
        );
        let session = registry.background().unwrap();
        let action = seed_action(&session, &tracked);
        let state_before = fs::read(temp.state()).unwrap();
        let background_path = temp.0.join("extstream/background.json");
        let background_before = fs::read(&background_path).unwrap();
        let mut stale = tracked.clone();
        stale.release_tag = "v0".into();
        let expected_source = if mismatch == "source" {
            &stale
        } else {
            &tracked
        };
        let expected_mode = false;
        let expected_pending = if mismatch == "pending" {
            None
        } else if has_pending {
            Some(&pending)
        } else {
            None
        };
        assert_eq!(expected_source != &tracked, mismatch == "source");
        assert_eq!(expected_mode != mode, mismatch == "mode");
        assert_eq!(
            expected_pending != if has_pending { Some(&pending) } else { None },
            mismatch == "pending"
        );
        assert!(
            session
                .set_automatic_updates_if(expected_source, expected_mode, expected_pending, true)
                .is_err(),
            "grant {mismatch}"
        );
        assert!(
            session
                .remove_source_if(expected_source, expected_mode, expected_pending)
                .is_err(),
            "remove {mismatch}"
        );
        assert_eq!(
            fs::read(temp.state()).unwrap(),
            state_before,
            "state {mismatch}"
        );
        assert_eq!(
            fs::read(background_path).unwrap(),
            background_before,
            "background {mismatch}"
        );
        assert_eq!(
            session.load().unwrap().action(action.token),
            Some(&action),
            "action {mismatch}"
        );
    }
}

#[test]
fn conditional_remove_refuses_pending_backup_and_intent() {
    let temp = Temp::new();
    let registry = temp.registry();
    let mut tracked = source("one@example.org");
    tracked.installed = Some(InstalledIdentity {
        path: temp.0.join(tracked.uuid.as_str()),
        fingerprint: Sha256Digest::from_bytes([1; 32]),
        asset: Some(tracked.accepted_asset),
    });
    registry.add(source("one@example.org")).unwrap();
    let mut target = tracked.clone();
    target.release_tag = "v2".into();
    target.accepted_asset.release_id = 5.try_into().unwrap();
    target.accepted_asset.asset_id = 6.try_into().unwrap();
    let pending = extstream::state::PendingDelivery {
        before: tracked.clone(),
        target,
        candidate: Sha256Digest::from_bytes([2; 32]),
        delivered: Sha256Digest::from_bytes([3; 32]),
    };
    private_write(
        &temp.state(),
        &serde_json::to_vec(&serde_json::json!({
            "version": 1, "sources": [&tracked], "deliveries": [&pending]
        }))
        .unwrap(),
    );
    let session = registry.background().unwrap();
    assert!(
        session
            .remove_source_if(&tracked, false, Some(&pending))
            .is_err()
    );
    assert!(session.remove_source_if(&tracked, false, None).is_err());

    private_write(
        &temp.state(),
        &serde_json::to_vec(&serde_json::json!({
            "version": 1, "sources": [&tracked]
        }))
        .unwrap(),
    );
    let mut with_backup = tracked.clone();
    with_backup.previous = Some(with_backup.installed.clone().unwrap());
    private_write(
        &temp.state(),
        &serde_json::to_vec(&serde_json::json!({
            "version": 1, "sources": [&with_backup]
        }))
        .unwrap(),
    );
    assert!(session.remove_source_if(&with_backup, false, None).is_err());
    private_write(
        &temp.state(),
        &serde_json::to_vec(&serde_json::json!({
            "version": 1, "sources": [&tracked]
        }))
        .unwrap(),
    );
    let guard = registry.transaction().unwrap();
    assert!(session.remove_source_if(&tracked, false, None).is_err());
    drop(guard);
    let state_before = fs::read(temp.state()).unwrap();
    let action = seed_action(&session, &tracked);
    let background_path = temp.0.join("extstream/background.json");
    let background_before = fs::read(&background_path).unwrap();
    let valid_intent = extstream::transaction::Intent {
        operation: extstream::transaction::Operation::Replace,
        before: tracked.clone(),
        after: tracked.clone(),
        candidate: temp.0.join("candidate"),
        previous: temp.0.join("previous"),
    };
    let malformed = b"not-json".to_vec();
    let valid = serde_json::to_vec(&valid_intent).unwrap();
    for intent in [malformed, valid] {
        private_write(&temp.0.join("extstream/intent.json"), &intent);
        assert!(session.remove_source_if(&tracked, false, None).is_err());
        assert_eq!(fs::read(temp.state()).unwrap(), state_before);
        assert_eq!(fs::read(&background_path).unwrap(), background_before);
        assert_eq!(session.load().unwrap().action(action.token), Some(&action));
        fs::remove_file(temp.0.join("extstream/intent.json")).unwrap();
    }
}

#[test]
fn conditional_remove_forgets_only_registration_and_consent() {
    let temp = Temp::new();
    let registry = temp.registry();
    let mut tracked = source("one@example.org");
    let files = temp.0.join(tracked.uuid.as_str());
    fs::create_dir(&files).unwrap();
    private_write(&files.join("sentinel"), b"preserve");
    tracked.installed = Some(InstalledIdentity {
        path: files,
        fingerprint: Sha256Digest::from_bytes([1; 32]),
        asset: Some(tracked.accepted_asset),
    });
    registry.add(source("one@example.org")).unwrap();
    private_write(
        &temp.state(),
        &serde_json::to_vec(&serde_json::json!({
            "version": 1, "sources": [&tracked], "automatic": [&tracked.uuid]
        }))
        .unwrap(),
    );
    let session = registry.background().unwrap();
    let action = seed_action(&session, &tracked);
    session.remove_source_if(&tracked, true, None).unwrap();
    assert!(session.load().unwrap().action(action.token).is_none());
    assert!(registry.list().unwrap().is_empty());
    assert!(!registry.automatic_updates(&tracked.uuid).unwrap());
    assert_eq!(
        fs::read(tracked.installed.unwrap().path.join("sentinel")).unwrap(),
        b"preserve"
    );
}

#[test]
fn conditional_auto_grant_requires_verified_baseline_and_no_pending_delivery() {
    let temp = Temp::new();
    let registry = temp.registry();
    let unverified = source("one@example.org");
    registry.add(unverified.clone()).unwrap();
    let session = registry.background().unwrap();
    assert!(
        session
            .set_automatic_updates_if(&unverified, false, None, true)
            .is_err()
    );
    let mut tracked = source("one@example.org");
    tracked.installed = Some(InstalledIdentity {
        path: temp.0.join(tracked.uuid.as_str()),
        fingerprint: Sha256Digest::from_bytes([1; 32]),
        asset: Some(tracked.accepted_asset),
    });
    let mut target = tracked.clone();
    target.release_tag = "v2".into();
    target.accepted_asset.release_id = 5.try_into().unwrap();
    target.accepted_asset.asset_id = 6.try_into().unwrap();
    let pending = extstream::state::PendingDelivery {
        before: tracked.clone(),
        target,
        candidate: Sha256Digest::from_bytes([2; 32]),
        delivered: Sha256Digest::from_bytes([3; 32]),
    };
    private_write(
        &temp.state(),
        &serde_json::to_vec(&serde_json::json!({
            "version": 1, "sources": [&tracked], "deliveries": [&pending]
        }))
        .unwrap(),
    );
    assert!(
        session
            .set_automatic_updates_if(&tracked, false, Some(&pending), true)
            .is_err()
    );
    assert!(!registry.automatic_updates(&tracked.uuid).unwrap());
    assert_eq!(
        registry.pending_delivery(&tracked.uuid).unwrap(),
        Some(pending)
    );
}

#[test]
fn conditional_auto_grant_and_revoke_invalidate_action_on_success() {
    let temp = Temp::new();
    let registry = temp.registry();
    let mut tracked = source("one@example.org");
    tracked.installed = Some(InstalledIdentity {
        path: temp.0.join(tracked.uuid.as_str()),
        fingerprint: Sha256Digest::from_bytes([1; 32]),
        asset: Some(tracked.accepted_asset),
    });
    registry.add(source("one@example.org")).unwrap();
    private_write(
        &temp.state(),
        &serde_json::to_vec(&serde_json::json!({
            "version": 1, "sources": [&tracked]
        }))
        .unwrap(),
    );
    let session = registry.background().unwrap();
    let action = seed_action(&session, &tracked);
    session
        .set_automatic_updates_if(&tracked, false, None, true)
        .unwrap();
    assert!(registry.automatic_updates(&tracked.uuid).unwrap());
    assert!(session.load().unwrap().action(action.token).is_none());

    let action = seed_action(&session, &tracked);
    session
        .set_automatic_updates_if(&tracked, true, None, false)
        .unwrap();
    assert!(!registry.automatic_updates(&tracked.uuid).unwrap());
    assert!(session.load().unwrap().action(action.token).is_none());
}

#[test]
fn locked_registration_refuses_replacement_and_installed_claims() {
    let temp = Temp::new();
    let registry = temp.registry();
    let tracked = source("one@example.org");
    let guard = registry.transaction().unwrap();
    let mut invalid = tracked.clone();
    invalid.installed = Some(InstalledIdentity {
        path: temp.0.join(tracked.uuid.as_str()),
        fingerprint: Sha256Digest::from_bytes([1; 32]),
        asset: Some(tracked.accepted_asset),
    });
    assert!(guard.register(invalid).is_err());
    assert!(registry.list().unwrap().is_empty());
    guard.register(tracked.clone()).unwrap();
    let mut changed = tracked.clone();
    changed.release_tag = "v2".into();
    assert!(guard.register(changed).is_err());
    assert_eq!(registry.list().unwrap(), vec![tracked]);
}
