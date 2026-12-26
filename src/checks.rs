//! Manual and scheduled source check commands.

use std::ffi::OsStr;

use extstream::source::ExtensionUuid;
use extstream::state::{Registry, Source};
use extstream::{background, github, gnome};

use super::{parse, unix_now};

fn order_check_sources(sources: &mut Vec<Source>, from: Option<&ExtensionUuid>) {
    if let Some(from) = from {
        sources.retain(|source| source.uuid.as_str() >= from.as_str());
    }
    sources.sort_unstable_by(|a, b| a.uuid.as_str().cmp(b.uuid.as_str()));
}

fn snapshot_suffix_matches(suffix: &[Source], current: &[Source]) -> bool {
    suffix
        .iter()
        .all(|snapshot| current.iter().any(|item| item == snapshot))
}

pub(super) fn check_sources(
    uuid: Option<&OsStr>,
    from: Option<&OsStr>,
    wait_for_quota: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let from: Option<ExtensionUuid> = from
        .map(|value| parse(value).ok_or("Invalid check continuation UUID"))
        .transpose()?;
    let mut sources = Registry::open_default()?.list()?;
    if let Some(uuid) = uuid {
        let uuid: ExtensionUuid = parse(uuid).ok_or("Invalid extension UUID")?;
        sources.retain(|source| source.uuid == uuid);
        if sources.is_empty() {
            return Err("UUID is not registered".into());
        }
    }
    order_check_sources(&mut sources, from.as_ref());
    if sources.is_empty() {
        if from.is_some() {
            println!("No registered sources at or after the continuation UUID.");
        } else {
            println!("No registered sources.");
        }
        return Ok(());
    }
    let mut checker = github::Checker::new();
    println!("GitHub API authentication: {}.", checker.auth_mode());
    let wait_end = std::time::Instant::now() + super::FOREGROUND_WAIT_BUDGET;
    let mut failures = 0usize;
    let mut checked = 0usize;
    let mut candidates = 0usize;
    let mut review = 0usize;
    for (index, source) in sources.iter().enumerate() {
        let mut result = checker.check(source);
        if wait_for_quota {
            let mut retries = 0;
            while let Err(error) = &result {
                let Some(deadline) = super::foreground_quota_deadline(error) else {
                    break;
                };
                if uuid.is_some() {
                    eprintln!(
                        "If interrupted, continue with: extstream check {}",
                        source.uuid
                    );
                } else {
                    eprintln!(
                        "If interrupted, continue with: extstream check --from {}",
                        source.uuid
                    );
                }
                if retries >= 3 || !super::wait_for_quota(deadline, wait_end) {
                    break;
                }
                let current = Registry::open_default()?.list()?;
                let suffix = &sources[index..];
                if !snapshot_suffix_matches(suffix, &current) {
                    eprintln!(
                        "{}: registry source changed while waiting; review and restart the check.",
                        source.uuid
                    );
                    break;
                }
                retries += 1;
                result = checker.check(source);
            }
        }
        match result {
            Ok(result) => {
                checked += 1;
                if result.status == github::CheckStatus::NewerTag {
                    candidates += 1;
                } else if result.status.requires_review() {
                    review += 1;
                }
                match result.latest_tag {
                    Some(tag) => println!(
                        "{}: {:?} -> {:?}: {}",
                        source.uuid, source.release_tag, tag, result.status
                    ),
                    None => println!("{}: {}", source.uuid, result.status),
                }
            }
            Err(error) => {
                eprintln!("Check failed for {}: {error}", source.uuid);
                super::report_retry_deadline(&error);
                failures += 1;
                // A forbidden response may indicate a secondary rate limit.
                // Stop rather than repeatedly requesting more resources.
                if error.stops_batch() {
                    let retry = if uuid.is_none() {
                        format!("extstream check --from {}", source.uuid)
                    } else {
                        format!("extstream check {}", source.uuid)
                    };
                    eprintln!("After the reported problem clears, retry: {retry}");
                    break;
                }
                eprintln!(
                    "Review the source and release at {}/releases before retrying.",
                    source.repository.url
                );
            }
        }
    }
    let skipped = sources.len() - checked - failures;
    println!(
        "Checked: {checked}; newer-tag candidates: {candidates}; review or blocked: {review}; failed: {failures}; skipped: {skipped}."
    );
    println!(
        "Compared with accepted source baselines, not installed extensions. No packages downloaded. No extension files or source registrations changed."
    );
    if failures != 0 || skipped != 0 {
        return Err("Check incomplete; inspect the reported errors".into());
    }
    Ok(())
}

pub(super) fn background_check(interval_hours: u64) -> Result<(), Box<dyn std::error::Error>> {
    if interval_hours == 0 {
        return Err("Background interval must be positive".into());
    }
    let registry = Registry::open_default_write()?;
    let session = registry.background()?;
    let mut state = session.load()?;
    // Local companion maintenance is independent of source discovery. A
    // companion conflict is reported but cannot suppress this background run.
    super::companion_lifecycle::background_refresh(&session);
    // Serialize migration with setup, pause and removal using the same
    // lock as notification actions and periodic delivery.
    super::setup::migrate_if_configured(&session);
    let records = registry.pending_deliveries()?;
    let reconciliations = state.reconciliation_batch(&records);
    let reconciled = !reconciliations.is_empty();
    let mut reconciliation_failures = 0;
    let mut warnings = Vec::new();
    for record in reconciliations {
        match super::update::report_pending(&registry, &record, false) {
            Ok(_) => state.clear_delivery_warning(&record.before.uuid),
            Err(error) => {
                reconciliation_failures += 1;
                eprintln!("{}: {error}", record.before.uuid);
                if state.delivery_warning_due(&record)? {
                    warnings.push(record);
                }
            }
        }
    }
    let waiting = registry.pending_deliveries()?;
    let warnings_pruned = state.prune_delivery_warnings(&waiting);
    warnings.retain(|record| waiting.contains(record));
    if !warnings.is_empty() {
        match gnome::notify_delivery_conflicts(warnings.len()) {
            Ok(()) => {
                for record in &warnings {
                    state.acknowledge_delivery_warning(record)?;
                }
                println!("Desktop notification acknowledged delivery conflicts.");
            }
            Err(error) => eprintln!("Cannot report delivery conflicts on desktop: {error}"),
        }
    }
    // Persist rotation and acknowledged warnings even if the network phase
    // subsequently fails; a later tick can retry unacknowledged warnings.
    if reconciled || warnings_pruned {
        session.save(&state)?;
    }
    let sources = registry.list()?;
    let pruned = state.prune(&sources);
    let mut checker = github::Checker::background();
    state.recover_anonymous_quota_after_login(checker.auth_mode());
    let mut due = state.due(&sources, unix_now()?, interval_hours)?;
    due.retain(|source| {
        !waiting
            .iter()
            .any(|record| record.before.uuid == source.uuid)
    });
    if due.is_empty() && !sources.is_empty() {
        if pruned {
            session.save(&state)?;
        }
        println!("No background checks due or checks deferred; no network requests.");
        if reconciliation_failures != 0 {
            return Err(
                "Native delivery reconciliation incomplete; inspect reported errors".into(),
            );
        }
        return Ok(());
    }
    println!("GitHub API authentication: {}.", checker.auth_mode());
    let mut queued = Vec::new();
    let mut batch = background::check_batch(&due, state.cursor(), |source| {
        let result = checker.check(source)?;
        if result.status == github::CheckStatus::NewerTag
            && registry.automatic_updates(&source.uuid).map_err(|_| {
                github::DiscoveryError::Invalid("Cannot read automatic delivery permission")
            })?
        {
            let (Some(tag), Some(asset)) = (&result.latest_tag, result.candidate_asset) else {
                return Err(github::DiscoveryError::Invalid(
                    "Missing exact candidate identity",
                ));
            };
            if let Err(error) =
                super::update::automatic_candidate(&registry, source, tag, asset, &mut checker)
            {
                return match error.downcast::<github::DiscoveryError>() {
                    Ok(error) => Err(*error),
                    Err(error) => {
                        eprintln!("{}: {error}", source.uuid);
                        Err(github::DiscoveryError::Invalid(
                            "Automatic delivery blocked; inspect update or doctor",
                        ))
                    }
                };
            }
            // Delivery is complete; do not send a notification asking for
            // approval or mark the target as installed. The pending record
            // remains authoritative until GNOME ingestion is observed.
            queued.push(source.uuid.clone());
        }
        Ok(result)
    });
    for uuid in queued {
        batch.mark_queued(uuid)?;
    }
    let failures = batch
        .results
        .iter()
        .filter(|(_, result)| result.is_err())
        .count();
    let review = batch
        .results
        .iter()
        .filter(|(uuid, result)| batch.outcome(uuid, result).requires_review())
        .count();
    for (uuid, result) in &batch.results {
        match result {
            Ok(_) if batch.outcome(uuid, result) == background::CheckOutcome::Queued => {
                println!("{uuid}: verified update queued for GNOME.");
            }
            Ok(result) => println!("{uuid}: {}", result.status),
            Err(error) => eprintln!("{uuid}: {error}"),
        }
    }
    println!(
        "Background check: {} attempted; {review} review or blocked; {failures} failed; {} deferred.",
        batch.results.len(),
        batch.skipped
    );
    // The background lock does not block manual source changes. Do not
    // deliver candidates from a snapshot already known to be obsolete.
    if registry.list()? != sources {
        return Err("Source registry changed during background check; retry later".into());
    }
    let now = unix_now()?;
    let pending = state.observe(&sources, &batch)?;
    state.record_attempts_with_auth(
        &sources,
        &batch,
        now,
        checker.retry_at(),
        checker.auth_mode(),
    )?;
    let health = state.health_warnings(&sources, now)?;
    if !health.is_empty() {
        // Persist before the desktop call, preserving candidate retry
        // eligibility even if the process stops during health notification.
        let mut retry = state.clone();
        if !pending.is_empty() {
            retry.defer_notification(&pending, now);
        }
        session.save(&retry)?;
        match gnome::notify_health(&health, &sources) {
            Ok(()) => {
                state.acknowledge_health(&health);
                println!("Desktop notification acknowledged persistent update problems.");
            }
            Err(error) => eprintln!("Cannot report persistent update problems: {error}"),
        }
    }
    // Persist a retryable state BEFORE delivery. A killed process or failed
    // acknowledgement save must not postpone an undelivered candidate for a
    // full normal interval. Success replaces it with the completed state.
    if pending.is_empty() {
        session.save(&state)?;
    } else {
        let mut retry = state.clone();
        retry.defer_notification(&pending, now);
        session.save(&retry)?;
        for candidate in &pending {
            println!("New candidate: {} {:?}", candidate.uuid, candidate.tag);
        }
        let mut remaining = pending.clone();
        let mut informational = Vec::new();
        for candidate in pending {
            let source = sources
                .iter()
                .find(|source| source.uuid == candidate.uuid)
                .ok_or("Notification source disappeared")?;
            if source.has_verified_baseline() && !registry.automatic_updates(&source.uuid)? {
                // Persist the exact action before showing it. Preserve retry
                // state until the native notification call succeeds.
                let action = state.prepare_action(source, &candidate)?;
                let mut retry = state.clone();
                retry.defer_notification(&remaining, now);
                session.save(&retry)?;
                gnome::notify_update(source, &candidate.tag, action.token)?;
                state.acknowledge(std::slice::from_ref(&candidate));
                remaining.retain(|item| item.uuid != candidate.uuid);
                // Persist each acknowledgement without losing retry eligibility
                // for any later item in this batch.
                let mut retry = state.clone();
                if !remaining.is_empty() {
                    retry.defer_notification(&remaining, now);
                }
                session.save(&retry)?;
            } else {
                informational.push(candidate);
            }
        }
        if !informational.is_empty() {
            let mut retry = state.clone();
            retry.defer_notification(&remaining, now);
            session.save(&retry)?;
            let informational_sources: Vec<_> = informational
                .iter()
                .map(|candidate| {
                    sources
                        .iter()
                        .find(|source| source.uuid == candidate.uuid)
                        .ok_or("Notification source disappeared")
                })
                .collect::<Result<_, _>>()?;
            gnome::notify_candidates(&informational_sources)?;
            println!("Desktop notification service acknowledged the candidate summary.");
            state.acknowledge(&informational);
        }
        session.save(&state)?;
    }
    if failures != 0 || reconciliation_failures != 0 {
        return Err("Background check incomplete; inspect the reported errors".into());
    }
    Ok(())
}

pub(super) fn background_reset() -> Result<(), Box<dyn std::error::Error>> {
    let registry = Registry::open_default_write()?;
    let session = registry.background()?;
    // Preserve unknown or unsafe files; this explicit reset applies only
    // to recognized background state and never touches source pins.
    session.load()?;
    session.save(&background::BackgroundState::default())?;
    println!(
        "Background cursor, check timestamps, retry delay and notification history reset; source registry unchanged."
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    use extstream::source::{AssetIdentity, RepositoryIdentity, Sha256Digest};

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
                digest: Sha256Digest::from_bytes([0; 32]),
            },
            installed: None,
            previous: None,
        }
    }

    #[test]
    fn suffix_validation_rejects_changed_or_removed_later_sources() {
        let suffix = [source("b@example.org"), source("c@example.org")];
        assert!(snapshot_suffix_matches(&suffix, &suffix));
        let mut changed = suffix.to_vec();
        changed[1].accepted_asset.asset_id = 5.try_into().unwrap();
        assert!(!snapshot_suffix_matches(&suffix, &changed));
        assert!(!snapshot_suffix_matches(&suffix, &[suffix[0].clone()]));
    }

    #[test]
    fn check_continuation_is_sorted_inclusive_and_accepts_missing_boundaries() {
        for (boundary, expected) in [
            (
                None,
                vec!["a@example.org", "c@example.org", "e@example.org"],
            ),
            (
                Some("c@example.org"),
                vec!["c@example.org", "e@example.org"],
            ),
            (
                Some("b@example.org"),
                vec!["c@example.org", "e@example.org"],
            ),
            (Some("z@example.org"), vec![]),
        ] {
            let mut sources = vec![
                source("e@example.org"),
                source("a@example.org"),
                source("c@example.org"),
            ];
            let from = boundary.map(|uuid| uuid.parse().unwrap());
            order_check_sources(&mut sources, from.as_ref());
            let observed: Vec<_> = sources.iter().map(|source| source.uuid.as_str()).collect();
            assert_eq!(observed, expected);
        }
    }
}
