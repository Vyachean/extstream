use extstream::github::{parse_release, parse_repository};
use extstream::source::RepositoryUrl;
use serde_json::json;

fn source() -> RepositoryUrl {
    "https://github.com/example/extension".parse().unwrap()
}

fn repository() -> serde_json::Value {
    json!({"id": 12, "full_name": "Example/Extension", "private": false, "owner": {"id": 34, "login": "Example"}})
}

fn asset() -> serde_json::Value {
    json!({"id": 56, "name": "extension.zip", "state": "uploaded", "size": 1024, "digest": format!("sha256:{}", "ab".repeat(32))})
}

fn release(assets: Vec<serde_json::Value>) -> serde_json::Value {
    json!({"id": 78, "tag_name": "v1.2", "draft": false, "prerelease": false, "immutable": true, "assets": assets})
}

fn bytes(value: &serde_json::Value) -> Vec<u8> {
    serde_json::to_vec(value).unwrap()
}

#[test]
fn repository_requires_matching_public_identity() {
    let mut data = repository();
    let result = parse_repository(&source(), &bytes(&data)).unwrap();
    assert_eq!(result.repository_id.get(), 12);
    assert_eq!(result.owner_id.get(), 34);
    data["private"] = json!(true);
    assert!(parse_repository(&source(), &bytes(&data)).is_err());
    data = repository();
    data["owner"]["login"] = json!("different");
    assert!(parse_repository(&source(), &bytes(&data)).is_err());
    data = repository();
    data["full_name"] = json!("different/extension");
    assert!(parse_repository(&source(), &bytes(&data)).is_err());
    data = repository();
    data["id"] = json!(0);
    assert!(parse_repository(&source(), &bytes(&data)).is_err());
}

#[test]
fn historical_asset_absence_is_not_filtered_asset_or_identity_change() {
    use extstream::github::missing_historical_asset;
    use extstream::state::Source;

    let repo = parse_repository(&source(), &bytes(&repository())).unwrap();
    let old = parse_release(&bytes(&release(vec![asset()]))).unwrap();
    let tracked = Source {
        uuid: "example@example.org".parse().unwrap(),
        repository: repo,
        asset_name: old.assets[0].name.clone(),
        release_tag: old.tag.clone(),
        accepted_asset: old.assets[0].identity(old.id).unwrap(),
        installed: None,
        previous: None,
    };
    assert!(missing_historical_asset(&tracked, &bytes(&release(vec![]))).is_ok());
    for (field, value) in [
        ("name", json!("changed.zip")),
        ("state", json!("starter")),
        ("size", json!(0)),
        ("digest", json!(null)),
        ("id", json!(57)),
    ] {
        let mut changed = asset();
        changed[field] = value;
        assert!(missing_historical_asset(&tracked, &bytes(&release(vec![changed]))).is_err());
    }
    let mut changed = release(vec![]);
    changed["id"] = json!(79);
    assert!(missing_historical_asset(&tracked, &bytes(&changed)).is_err());
    assert!(missing_historical_asset(&tracked, b"invalid").is_err());
}

#[test]
fn returns_multiple_candidates_without_guessing() {
    let mut second = asset();
    second["id"] = json!(57);
    second["name"] = json!("another.ZIP");
    second["digest"] = json!(null);
    let result = parse_release(&bytes(&release(vec![asset(), second]))).unwrap();
    assert_eq!(result.tag, "v1.2");
    assert!(result.immutable);
    assert_eq!(result.assets.len(), 2);
    assert_eq!(
        result.assets[0].identity(result.id).unwrap().asset_id.get(),
        56
    );
    assert!(result.assets[1].identity(result.id).is_none());
}

#[test]
fn excludes_non_zip_unfinished_empty_and_oversized_assets() {
    let mut entries = Vec::new();
    for (id, field, value) in [
        (1, "name", json!("source.tar.gz")),
        (2, "state", json!("starter")),
        (3, "size", json!(0)),
        (4, "size", json!(32 * 1024 * 1024 + 1)),
    ] {
        let mut entry = asset();
        entry["id"] = json!(id);
        entry[field] = value;
        entries.push(entry);
    }
    assert!(
        parse_release(&bytes(&release(entries)))
            .unwrap()
            .assets
            .is_empty()
    );
}

#[test]
fn rejects_unsafe_or_inconsistent_release_data() {
    for (field, value) in [
        ("name", json!("../extension.zip")),
        ("name", json!("bad\n.zip")),
        ("digest", json!("sha256:bad")),
        ("id", json!(0)),
    ] {
        let mut entry = asset();
        entry[field] = value;
        assert!(parse_release(&bytes(&release(vec![entry]))).is_err());
    }
    assert!(parse_release(&bytes(&release(vec![asset(), asset()]))).is_err());
    let mut data = release(vec![]);
    data["prerelease"] = json!(true);
    assert!(parse_release(&bytes(&data)).is_err());
    data["prerelease"] = json!(false);
    data["draft"] = json!(true);
    assert!(parse_release(&bytes(&data)).is_err());
    assert!(parse_release(b"not json").is_err());
}

#[test]
fn rejects_oversized_api_documents_before_parsing() {
    let oversized = vec![b' '; 2 * 1024 * 1024 + 1];
    assert!(parse_repository(&source(), &oversized).is_err());
    assert!(parse_release(&oversized).is_err());
}

#[test]
fn rejects_duplicate_zip_names_and_invalid_tags() {
    let mut duplicate = asset();
    duplicate["id"] = json!(57);
    assert!(parse_release(&bytes(&release(vec![asset(), duplicate]))).is_err());
    for tag in ["", "bad\nversion", &"a".repeat(1025)] {
        let mut data = release(vec![asset()]);
        data["tag_name"] = json!(tag);
        assert!(parse_release(&bytes(&data)).is_err());
    }
}

fn pinned_source() -> extstream::state::Source {
    let repository = parse_repository(&source(), &bytes(&repository())).unwrap();
    let release = parse_release(&bytes(&release(vec![asset()]))).unwrap();
    extstream::state::Source {
        uuid: "test@example.org".parse().unwrap(),
        repository,
        asset_name: release.assets[0].name.clone(),
        release_tag: release.tag.clone(),
        accepted_asset: release.assets[0].identity(release.id).unwrap(),
        installed: None,
        previous: None,
    }
}

#[test]
fn check_compares_identity_before_version() {
    use extstream::github::{CheckStatus, classify_check};
    use extstream::source::RepositoryChange;
    let source = pinned_source();
    let mut observed = source.repository.clone();
    let mut release = parse_release(&bytes(&release(vec![asset()]))).unwrap();
    assert_eq!(
        classify_check(&source, &observed, &release),
        CheckStatus::Unchanged
    );
    release.tag = "v1.3".into();
    assert_eq!(
        classify_check(&source, &observed, &release),
        CheckStatus::ReleaseChanged
    );
    release.id = 79.try_into().unwrap();
    release.assets[0].id = 57.try_into().unwrap();
    assert_eq!(
        classify_check(&source, &observed, &release),
        CheckStatus::NewerTag
    );
    release.tag = "v1.1".into();
    assert_eq!(
        classify_check(&source, &observed, &release),
        CheckStatus::OlderTag
    );
    observed.owner_id = 99.try_into().unwrap();
    assert_eq!(
        classify_check(&source, &observed, &release),
        CheckStatus::RepositoryChanged(RepositoryChange::OwnershipChanged)
    );
    observed.repository_id = 99.try_into().unwrap();
    assert_eq!(
        classify_check(&source, &observed, &release),
        CheckStatus::RepositoryChanged(RepositoryChange::DifferentRepository)
    );
}

#[test]
fn check_requires_exact_name_and_digest() {
    use extstream::github::{CheckStatus, classify_check};
    let source = pinned_source();
    let mut release = parse_release(&bytes(&release(vec![asset()]))).unwrap();
    release.assets[0].name = "other.zip".into();
    assert_eq!(
        classify_check(&source, &source.repository, &release),
        CheckStatus::AssetUnavailable
    );
    release.assets[0].name = source.asset_name.clone();
    release.assets[0].digest = None;
    assert_eq!(
        classify_check(&source, &source.repository, &release),
        CheckStatus::DigestUnavailable
    );
    let duplicate = release.assets[0].clone();
    release.assets.push(duplicate);
    assert_eq!(
        classify_check(&source, &source.repository, &release),
        CheckStatus::AssetAmbiguous
    );
}

#[test]
fn check_does_not_guess_version_order() {
    use extstream::github::{CheckStatus, classify_check};
    let source = pinned_source();
    let mut release = parse_release(&bytes(&release(vec![asset()]))).unwrap();
    release.id = 79.try_into().unwrap();
    release.assets[0].id = 57.try_into().unwrap();
    for tag in [
        "v1.2",
        "v1.2.1",
        "1.3",
        "v01.3",
        "v1.3-beta",
        "v1.3+build",
        "release-2",
        "v1.9999999999999999999999999999",
    ] {
        release.tag = tag.into();
        assert_eq!(
            classify_check(&source, &source.repository, &release),
            CheckStatus::ReviewVersion,
            "{tag}"
        );
    }
    release.tag = "v1.10".into();
    assert_eq!(
        classify_check(&source, &source.repository, &release),
        CheckStatus::NewerTag
    );
}

#[test]
fn check_rejects_reused_asset_identity_and_same_release_digest_change() {
    use extstream::github::{CheckStatus, classify_check};
    let source = pinned_source();
    let mut release = parse_release(&bytes(&release(vec![asset()]))).unwrap();
    release.assets[0].digest = Some(format!("sha256:{}", "cd".repeat(32)).parse().unwrap());
    assert_eq!(
        classify_check(&source, &source.repository, &release),
        CheckStatus::ReleaseChanged
    );
    release.id = 79.try_into().unwrap();
    release.tag = "v1.3".into();
    assert_eq!(
        classify_check(&source, &source.repository, &release),
        CheckStatus::ReleaseChanged
    );
}

#[test]
fn update_target_preserves_pin_on_refusal_and_supports_rollback_baseline() {
    use extstream::github::update_target;
    use extstream::state::InstalledIdentity;

    let mut pinned = pinned_source();
    let mut latest = parse_release(&bytes(&release(vec![asset()]))).unwrap();
    assert!(update_target(&pinned, &pinned.repository, &latest).is_err());
    pinned.installed = Some(InstalledIdentity {
        path: "/home/test/test@example.org".into(),
        fingerprint: pinned.accepted_asset.digest,
        asset: Some(pinned.accepted_asset),
    });
    assert!(update_target(&pinned, &pinned.repository, &latest).is_err());
    pinned.installed.as_mut().unwrap().asset = None;
    assert_eq!(
        update_target(&pinned, &pinned.repository, &latest).unwrap(),
        pinned
    );
    latest.tag = "v1.3".into();
    latest.id = 79.try_into().unwrap();
    latest.assets[0].id = 57.try_into().unwrap();
    let target = update_target(&pinned, &pinned.repository, &latest).unwrap();
    assert_eq!(target.release_tag, "v1.3");
    assert_eq!(target.installed, pinned.installed);
    assert_eq!(pinned.release_tag, "v1.2");
    latest.tag = "v1.1".into();
    assert!(update_target(&pinned, &pinned.repository, &latest).is_err());
}

#[test]
fn background_batches_are_bounded_and_fair_across_registry_changes() {
    use extstream::background::check_batch;
    use extstream::github::{CheckResult, CheckStatus};

    let mut sources: Vec<_> = (0..25)
        .rev()
        .map(|i| {
            let mut source = pinned_source();
            source.uuid = format!("extension-{i:02}@example.org").parse().unwrap();
            source
        })
        .collect();
    let check = |_: &extstream::state::Source| {
        Ok(CheckResult {
            status: CheckStatus::Unchanged,
            latest_tag: None,
            candidate_asset: None,
        })
    };
    let first = check_batch(&sources, None, check);
    assert_eq!(first.results.len(), 10);
    assert_eq!(first.skipped, 15);
    assert_eq!(
        first.cursor.as_ref().unwrap().as_str(),
        "extension-09@example.org"
    );
    sources.retain(|source| Some(&source.uuid) != first.cursor.as_ref());
    let second = check_batch(&sources, first.cursor.as_ref(), check);
    assert_eq!(second.results.len(), 10);
    assert_eq!(second.skipped, 14);
    assert_eq!(second.results[0].0.as_str(), "extension-10@example.org");
    assert_eq!(second.results[5].0.as_str(), "extension-15@example.org");
    assert_eq!(
        second.cursor.as_ref().unwrap().as_str(),
        "extension-19@example.org"
    );
    let third = check_batch(&sources, second.cursor.as_ref(), check);
    assert_eq!(third.results[0].0.as_str(), "extension-20@example.org");
    assert_eq!(third.results[5].0.as_str(), "extension-00@example.org");
    let empty = check_batch(&[], None, check);
    assert!(empty.cursor.is_none());
    assert!(empty.results.is_empty());
    assert_eq!(empty.skipped, 0);
}

#[test]
fn background_batches_stop_on_shared_errors_and_advance_cursor() {
    use extstream::background::check_batch;
    use extstream::github::{CheckResult, CheckStatus, DiscoveryError};

    let mut a = pinned_source();
    a.uuid = "a@example.org".parse().unwrap();
    let mut b = pinned_source();
    b.uuid = "b@example.org".parse().unwrap();
    let sources = [b, a];
    for error in [
        DiscoveryError::RateLimited { retry_at: None },
        DiscoveryError::BudgetExhausted,
        DiscoveryError::Http(401),
        DiscoveryError::Http(403),
        DiscoveryError::Http(503),
    ] {
        let mut error = Some(error);
        let batch = check_batch(&sources, None, |_| Err(error.take().unwrap()));
        assert_eq!(batch.results.len(), 1);
        assert_eq!(batch.skipped, 1);
        assert_eq!(batch.cursor.as_ref().unwrap().as_str(), "a@example.org");
        let next = check_batch(&sources, batch.cursor.as_ref(), |_| {
            Ok(CheckResult {
                status: CheckStatus::Unchanged,
                latest_tag: None,
                candidate_asset: None,
            })
        });
        assert_eq!(next.results[0].0.as_str(), "b@example.org");
        assert_eq!(next.skipped, 0);
    }
    let batch = check_batch(&sources, None, |_| Err(DiscoveryError::Http(404)));
    assert_eq!(batch.results.len(), 2);
    assert_eq!(batch.skipped, 0);
}

#[test]
fn notification_history_tracks_exact_identity_not_rotating_batches() {
    use extstream::background::{BackgroundState, check_batch};
    use extstream::github::{CheckResult, CheckStatus, DiscoveryError};

    let mut a = pinned_source();
    a.uuid = "a@example.org".parse().unwrap();
    let mut b = pinned_source();
    b.uuid = "b@example.org".parse().unwrap();
    let mut state = BackgroundState::default();
    let mut candidate = a.accepted_asset;
    candidate.release_id = 79.try_into().unwrap();
    candidate.asset_id = 57.try_into().unwrap();
    let newer = |_: &extstream::state::Source| {
        Ok(CheckResult {
            status: CheckStatus::NewerTag,
            latest_tag: Some("v1.3".into()),
            candidate_asset: Some(candidate),
        })
    };
    let sources = [a.clone(), b.clone()];
    let batch = check_batch(&sources, None, newer);
    let pending = state.observe(&sources, &batch).unwrap();
    assert_eq!(pending.len(), 2);
    // No acknowledgement on failure, so delivery is retryable.
    assert_eq!(state.observe(&sources, &batch).unwrap().len(), 2);
    state.acknowledge(&pending);
    assert!(state.observe(&sources, &batch).unwrap().is_empty());

    let failed = check_batch(&sources, None, |_| {
        Err(DiscoveryError::RateLimited { retry_at: None })
    });
    assert!(state.observe(&sources, &failed).unwrap().is_empty());
    assert!(state.observe(&sources, &batch).unwrap().is_empty());

    let blocked = check_batch(&sources, None, |_| {
        Ok(CheckResult {
            status: CheckStatus::AssetUnavailable,
            latest_tag: Some("v1.3".into()),
            candidate_asset: None,
        })
    });
    assert!(state.observe(&sources, &blocked).unwrap().is_empty());
    assert!(state.observe(&sources, &batch).unwrap().is_empty());

    // Same tag but a changed asset digest is not the same notification.
    let changed = check_batch(&sources, None, |_| {
        let mut result = newer(&a).unwrap();
        result.candidate_asset.as_mut().unwrap().digest =
            extstream::source::Sha256Digest::from_bytes([5; 32]);
        Ok(result)
    });
    assert_eq!(state.observe(&sources, &changed).unwrap().len(), 2);

    // Removal prunes only that source; retaining/rechecking b is silent.
    let remaining = [b];
    let batch_b = check_batch(&remaining, None, newer);
    assert!(state.observe(&remaining, &batch_b).unwrap().is_empty());
    let batch = check_batch(&sources, None, newer);
    let pending = state.observe(&sources, &batch).unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].uuid, a.uuid);
}

#[test]
fn scheduled_checks_use_daily_source_age_and_bounded_backoff() {
    use extstream::background::{BackgroundState, DEFAULT_INTERVAL_HOURS, check_batch};
    use extstream::github::{CheckResult, CheckStatus, DiscoveryError};

    let a = pinned_source();
    let mut b = a.clone();
    b.uuid = "second@example.org".parse().unwrap();
    let sources = [a.clone(), b.clone()];
    let mut state = BackgroundState::default();
    let now = 100_000;
    let interval = DEFAULT_INTERVAL_HOURS;
    assert_eq!(interval, 24);
    let check = |_: &extstream::state::Source| {
        Ok(CheckResult {
            status: CheckStatus::Unchanged,
            latest_tag: None,
            candidate_asset: None,
        })
    };
    assert_eq!(state.due(&sources, now, interval).unwrap().len(), 2);
    let batch = check_batch(&sources, None, check);
    state.record_attempts(&sources, &batch, now, None).unwrap();
    assert!(
        state
            .due(&sources, now + 86_399, interval)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        state.due(&sources, now + 86_400, interval).unwrap().len(),
        2
    );
    assert_eq!(state.due(&sources, now + 3600, 1).unwrap().len(), 2);
    assert!(state.due(&sources, now, 0).is_err());
    assert!(state.due(&sources, now + 86_400, 169).unwrap().is_empty());
    assert!(
        state
            .due(&sources, now + 86_400, u64::MAX)
            .unwrap()
            .is_empty()
    );
    assert_eq!(state.due(&sources, now - 1, interval).unwrap().len(), 2);

    let mut changed = b;
    changed.release_tag = "v1.1".into();
    let changed_sources = [a, changed.clone()];
    assert_eq!(
        state.due(&changed_sources, now, interval).unwrap(),
        vec![changed.clone()]
    );
    let batch = check_batch(&[changed], None, |_| {
        Err(DiscoveryError::RateLimited { retry_at: None })
    });
    state
        .record_attempts(&changed_sources, &batch, now, Some(now + 4000))
        .unwrap();
    assert!(
        state
            .due(&changed_sources, now + 3999, interval)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        state
            .due(&changed_sources, now + 4000, interval)
            .unwrap()
            .len(),
        1
    );
    state
        .record_attempts(&changed_sources, &batch, now + 4000, None)
        .unwrap();
    assert!(
        state
            .due(&changed_sources, now + 7599, interval)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        state
            .due(&changed_sources, now + 7600, interval)
            .unwrap()
            .len(),
        1
    );
}

#[test]
fn interrupted_notification_remains_due_without_forgetting_other_sources() {
    use extstream::background::{BackgroundState, check_batch};
    use extstream::github::{CheckResult, CheckStatus};

    let a = pinned_source();
    let mut b = a.clone();
    b.uuid = "other@example.org".parse().unwrap();
    let sources = [a.clone(), b.clone()];
    let now = 100_000;
    let batch = check_batch(&sources, None, |source| {
        let mut asset = source.accepted_asset;
        asset.release_id = 79.try_into().unwrap();
        asset.asset_id = 57.try_into().unwrap();
        Ok(CheckResult {
            status: CheckStatus::NewerTag,
            latest_tag: Some("v1.3".into()),
            candidate_asset: Some(asset),
        })
    });
    let mut completed = BackgroundState::default();
    let pending = completed.observe(&sources, &batch).unwrap();
    completed
        .record_attempts(&sources, &batch, now, None)
        .unwrap();
    let mut retry = completed.clone();
    retry.defer_notification(&pending[..1], now);
    let mut restored: BackgroundState =
        serde_json::from_slice(&serde_json::to_vec(&retry).unwrap()).unwrap();
    assert!(restored.due(&sources, now + 1799, 168).unwrap().is_empty());
    assert_eq!(
        restored.due(&sources, now + 1800, 168).unwrap(),
        vec![
            sources
                .iter()
                .find(|source| source.uuid == pending[0].uuid)
                .unwrap()
                .clone()
        ]
    );
    completed.acknowledge(&pending);
    assert!(completed.due(&sources, now + 1800, 168).unwrap().is_empty());
    // The interrupted source was already made due by removing its check
    // entry. Remove the OTHER source, whose completed check still exists.
    let remaining: Vec<_> = sources
        .iter()
        .filter(|source| source.uuid == pending[0].uuid)
        .cloned()
        .collect();
    assert!(restored.prune(&remaining));
    assert!(!restored.prune(&remaining));
}

#[test]
fn background_health_distinguishes_blocked_failed_and_queued() {
    use extstream::background::{BackgroundState, CheckOutcome, check_batch};
    use extstream::github::{CheckResult, CheckStatus, DiscoveryError};

    let source = pinned_source();
    let sources = [source.clone()];
    let mut state = BackgroundState::default();
    let blocked = check_batch(&sources, None, |_| {
        Ok(CheckResult {
            status: CheckStatus::AssetUnavailable,
            latest_tag: None,
            candidate_asset: None,
        })
    });
    state
        .record_attempts(&sources, &blocked, 100, None)
        .unwrap();
    assert_eq!(
        state.last_outcome(&source).unwrap(),
        Some(CheckOutcome::Observed(CheckStatus::AssetUnavailable))
    );
    assert!(
        state
            .last_outcome(&source)
            .unwrap()
            .unwrap()
            .requires_review()
    );
    assert!(state.due(&sources, 100 + 86_399, 24).unwrap().is_empty());
    assert!(state.observe(&sources, &blocked).unwrap().is_empty());

    let failed = check_batch(&sources, None, |_| {
        Err(DiscoveryError::RateLimited { retry_at: None })
    });
    state
        .record_attempts(&sources, &failed, 90_000, None)
        .unwrap();
    assert_eq!(
        state.last_outcome(&source).unwrap(),
        Some(CheckOutcome::SharedFailure)
    );
    assert!(state.due(&sources, 91_799, 24).unwrap().is_empty());
    assert_eq!(state.due(&sources, 91_800, 24).unwrap(), sources);

    let mut asset = source.accepted_asset;
    asset.release_id = 99.try_into().unwrap();
    asset.asset_id = 100.try_into().unwrap();
    let mut queued = check_batch(&sources, None, |_| {
        Ok(CheckResult {
            status: CheckStatus::NewerTag,
            latest_tag: Some("v9".into()),
            candidate_asset: Some(asset),
        })
    });
    assert_eq!(state.observe(&sources, &queued).unwrap().len(), 1);
    queued.mark_queued(source.uuid.clone()).unwrap();
    assert!(state.observe(&sources, &queued).unwrap().is_empty());
    state
        .record_attempts(&sources, &queued, 91_800, None)
        .unwrap();
    assert_eq!(
        state.last_outcome(&source).unwrap(),
        Some(CheckOutcome::Queued)
    );
    let unchanged = check_batch(&sources, None, |_| {
        Ok(CheckResult {
            status: CheckStatus::Unchanged,
            latest_tag: None,
            candidate_asset: None,
        })
    });
    state
        .record_attempts(&sources, &unchanged, 200_000, None)
        .unwrap();
    assert_eq!(
        state.last_outcome(&source).unwrap(),
        Some(CheckOutcome::Observed(CheckStatus::Unchanged))
    );
    let serialized = serde_json::to_vec(&state).unwrap();
    let restored: BackgroundState = serde_json::from_slice(&serialized).unwrap();
    assert_eq!(restored, state);
}

#[test]
fn persistent_health_is_retry_aware_deduplicated_and_recovers() {
    use extstream::background::{BackgroundState, HealthProblem, check_batch};
    use extstream::github::{CheckResult, CheckStatus, DiscoveryError};

    let a = pinned_source();
    let mut b = a.clone();
    b.uuid = "second@example.org".parse().unwrap();
    let sources = [a.clone(), b.clone()];
    let mut state = BackgroundState::default();
    let quota = |_: &extstream::state::Source| Err(DiscoveryError::RateLimited { retry_at: None });
    for (time, cursor) in [(100, None), (3700, Some(&a.uuid)), (7300, None)] {
        let batch = check_batch(&sources, cursor, quota);
        state.record_attempts(&sources, &batch, time, None).unwrap();
        assert!(state.health_warnings(&sources, time).unwrap().is_empty());
    }
    let batch = check_batch(&sources, Some(&a.uuid), quota);
    state
        .record_attempts(&sources, &batch, 22_000, None)
        .unwrap();
    let warnings = state.health_warnings(&sources, 22_000).unwrap();
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].uuid, None);
    assert_eq!(warnings[0].problem, HealthProblem::AnonymousPrimaryQuota);
    let mut state: BackgroundState =
        serde_json::from_slice(&serde_json::to_vec(&state).unwrap()).unwrap();
    assert_eq!(state.health_warnings(&sources, 22_000).unwrap(), warnings);
    state.acknowledge_health(&warnings);
    assert!(state.health_warnings(&sources, 23_000).unwrap().is_empty());
    assert_eq!(state.retry_deadline(23_000), Some(36_400));
    state.recover_anonymous_quota_after_login(extstream::github::AuthMode::GitHubCli);
    assert_eq!(state.retry_deadline(23_000), None);
    let blocked = check_batch(&sources, None, |_| {
        Ok(CheckResult {
            status: CheckStatus::AssetUnavailable,
            latest_tag: None,
            candidate_asset: None,
        })
    });
    state
        .record_attempts(&sources, &blocked, 30_000, None)
        .unwrap();
    assert_eq!(state.shared_problem(), None);
    assert!(state.health_warnings(&sources, 60_000).unwrap().is_empty());
    state
        .record_attempts(&sources, &blocked, 120_000, None)
        .unwrap();
    let warnings = state.health_warnings(&sources, 120_000).unwrap();
    assert_eq!(warnings.len(), 2);
    assert!(warnings.iter().all(|warning| warning.uuid.is_some()));
    state.acknowledge_health(&warnings);
    let recovered = check_batch(&sources, None, |_| {
        Ok(CheckResult {
            status: CheckStatus::Unchanged,
            latest_tag: None,
            candidate_asset: None,
        })
    });
    state
        .record_attempts(&sources, &recovered, 210_000, None)
        .unwrap();
    assert!(state.health_warnings(&sources, 210_000).unwrap().is_empty());
    assert_eq!(
        state.shared_problem(),
        None,
        "successful observation clears the shared network episode"
    );
    state
        .record_attempts(&sources, &blocked, 300_000, None)
        .unwrap();
    state
        .record_attempts(&sources, &blocked, 390_000, None)
        .unwrap();
    assert_eq!(state.health_warnings(&sources, 390_000).unwrap().len(), 2);
    let budget = check_batch(&sources, None, |_| Err(DiscoveryError::BudgetExhausted));
    state
        .record_attempts(&sources, &budget, 480_000, None)
        .unwrap();
    assert_eq!(state.shared_problem(), None);
}

#[test]
fn authenticated_primary_quota_guidance_does_not_suggest_login() {
    use extstream::background::{BackgroundState, HealthProblem, check_batch};
    use extstream::github::{AuthMode, DiscoveryError};
    let source = pinned_source();
    let sources = [source];
    let mut state = BackgroundState::default();
    let batch = check_batch(&sources, None, |_| {
        Err(DiscoveryError::RateLimited { retry_at: None })
    });
    state
        .record_attempts_with_auth(&sources, &batch, 100, None, AuthMode::GitHubCli)
        .unwrap();
    for time in [22_000, 43_600, 65_200] {
        state
            .record_attempts_with_auth(&sources, &batch, time, None, AuthMode::GitHubCli)
            .unwrap();
    }
    let warnings = state.health_warnings(&sources, 65_200).unwrap();
    assert!(
        warnings
            .iter()
            .any(|warning| warning.problem == HealthProblem::AuthenticatedPrimaryQuota)
    );
    assert!(
        warnings
            .iter()
            .all(|warning| !warning.problem.to_string().contains("gh auth login"))
    );
}

#[test]
fn generic_forbidden_is_not_reported_as_secondary_throttle() {
    use extstream::background::{BackgroundState, HealthProblem, check_batch};
    use extstream::github::{AuthMode, DiscoveryError};
    let source = pinned_source();
    let sources = [source];
    let mut state = BackgroundState::default();
    let batch = check_batch(&sources, None, |_| Err(DiscoveryError::Http(403)));
    state
        .record_attempts_with_auth(&sources, &batch, 100, None, AuthMode::Anonymous)
        .unwrap();
    for time in [22_000, 43_600, 65_200] {
        state
            .record_attempts_with_auth(&sources, &batch, time, None, AuthMode::Anonymous)
            .unwrap();
    }
    let warnings = state.health_warnings(&sources, 65_200).unwrap();
    assert!(
        warnings
            .iter()
            .any(|warning| warning.problem == HealthProblem::Http(403))
    );
    assert!(
        !warnings
            .iter()
            .any(|warning| warning.problem == HealthProblem::SecondaryThrottle)
    );
    assert_eq!(state.shared_problem(), Some(HealthProblem::Http(403)));
}

#[test]
fn invalid_explicit_token_quota_is_not_described_as_anonymous() {
    use extstream::background::{BackgroundState, HealthProblem, check_batch};
    use extstream::github::{AuthMode, DiscoveryError};
    let source = pinned_source();
    let sources = [source];
    let mut state = BackgroundState::default();
    let batch = check_batch(&sources, None, |_| {
        Err(DiscoveryError::RateLimited { retry_at: None })
    });
    for time in [100, 22_000, 43_600, 65_200] {
        state
            .record_attempts_with_auth(
                &sources,
                &batch,
                time,
                None,
                AuthMode::InvalidEnvironmentToken,
            )
            .unwrap();
    }
    let warnings = state.health_warnings(&sources, 65_200).unwrap();
    assert!(warnings.iter().any(|warning| {
        warning.problem == HealthProblem::PrimaryQuotaCredentialUnavailable
            && warning
                .problem
                .to_string()
                .contains("explicit environment token was invalid")
            && !warning.problem.to_string().contains("anonymous")
            && !warning.problem.to_string().contains("gh auth login")
    }));
}

#[test]
fn login_does_not_clear_secondary_throttle_backoff() {
    use extstream::background::{BackgroundState, HealthProblem, check_batch};
    use extstream::github::{AuthMode, DiscoveryError};
    let source = pinned_source();
    let sources = [source];
    let mut state = BackgroundState::default();
    let batch = check_batch(&sources, None, |_| {
        Err(DiscoveryError::SecondaryThrottle {
            retry_at: Some(10_000),
        })
    });
    state
        .record_attempts_with_auth(&sources, &batch, 100, Some(10_000), AuthMode::Anonymous)
        .unwrap();
    assert_eq!(
        state.shared_problem(),
        Some(HealthProblem::SecondaryThrottle)
    );
    let deadline = state.retry_deadline(101);
    state.recover_anonymous_quota_after_login(AuthMode::GitHubCli);
    assert_eq!(state.retry_deadline(101), deadline);
}

#[test]
fn local_budget_stop_leaves_sources_due_without_remote_backoff() {
    use extstream::background::{BackgroundState, check_batch};
    use extstream::github::DiscoveryError;

    let source = pinned_source();
    let sources = [source];
    let batch = check_batch(&sources, None, |_| Err(DiscoveryError::BudgetExhausted));
    let mut state = BackgroundState::default();
    for now in [90_000, 91_800, 93_600] {
        state.record_attempts(&sources, &batch, now, None).unwrap();
        assert_eq!(state.retry_deadline(now), None);
        assert_eq!(state.due(&sources, now, 24).unwrap(), sources);
        assert_eq!(state.shared_problem(), None);
    }
    // A separate known remote deadline remains authoritative.
    state
        .record_attempts(&sources, &batch, 95_400, Some(99_000))
        .unwrap();
    assert_eq!(state.retry_deadline(95_400), Some(99_000));
    assert!(state.due(&sources, 95_400, 24).unwrap().is_empty());
}
