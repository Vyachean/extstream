//! Native delivery shared by manual, notification and periodic updates.
use std::ffi::OsStr;

use extstream::delivery::{self, DeliveryStatus};
use extstream::source::{AssetIdentity, ExtensionUuid, Sha256Digest};
use extstream::state::{PendingDelivery, Registry, Source};
use extstream::{github, gnome, prepare};

use super::{parse, prompt};

pub(super) fn authorize(
    source: &Source,
    layout: &gnome::InstallationLayout,
    major: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    if gnome::graphical_major()? != major || major != 51 {
        return Err("Native delivery currently requires GNOME 51 Wayland".into());
    }
    gnome::native_update_policy()?;
    let paths = gnome::ExtensionPaths::resolve(&source.uuid)?;
    if paths.installation_layout(&source.uuid)? != *layout {
        return Err("Installation layout changed".into());
    }
    layout.check_workspace(&source.uuid)?;
    gnome::check_ownership(
        &paths,
        gnome::catalog_status(&source.uuid),
        gnome::running_extension(&source.uuid),
        false,
    )?;
    if gnome::installed_status(&layout.destination, &source.uuid, source.installed.as_ref())?
        != gnome::InstalledStatus::Matches
    {
        return Err("Installed files changed; inspect doctor".into());
    }
    Ok(())
}

pub(super) fn report_pending(
    registry: &Registry,
    record: &PendingDelivery,
    dry_run: bool,
) -> Result<DeliveryStatus, Box<dyn std::error::Error>> {
    let uuid = &record.before.uuid;
    let paths = gnome::ExtensionPaths::resolve(uuid)?;
    let layout = paths.bookkeeping_layout(uuid)?;
    layout.check_workspace(uuid)?;
    let observed = if dry_run {
        delivery::status(&layout, record)?
    } else {
        let guard = registry.transaction()?;
        delivery::reconcile(&guard, &layout, record)?
    };
    report_pending_status(record, observed, dry_run, Some(&layout))?;
    Ok(observed)
}

/// Exceptional recovery: no Shell ingestion may be in progress. Only remove
/// the exact unapplied record and revoke automatic/notification permission.
pub(super) fn abandon_delivery(uuid: &OsStr) -> Result<(), Box<dyn std::error::Error>> {
    let uuid: ExtensionUuid = parse(uuid).ok_or("Invalid extension UUID")?;
    let major = gnome::offline_major()?;
    let registry = Registry::open_default_write()?;
    let record = registry
        .pending_delivery(&uuid)?
        .ok_or("No native delivery recorded")?;
    let layout = gnome::ExtensionPaths::resolve(&uuid)?.bookkeeping_layout(&uuid)?;
    layout.check_workspace(&uuid)?;
    if !delivery::can_abandon(&layout, &record)? {
        return Err("Delivery cannot be safely abandoned; inspect doctor".into());
    }
    println!(
        "Abandon {:?} for {uuid}; all files will be preserved.",
        record.target.release_tag
    );
    println!("Automatic delivery permission will be revoked.");
    if !prompt("Clear the unapplied delivery record? [y/N] ")?.eq_ignore_ascii_case("y") {
        println!("Cancelled; delivery unchanged.");
        return Ok(());
    }
    let session = registry.background()?;
    let guard = registry.transaction()?;
    if gnome::offline_major()? != major
        || gnome::ExtensionPaths::resolve(&uuid)?.bookkeeping_layout(&uuid)? != layout
    {
        return Err("Offline host or layout changed".into());
    }
    guard.check_layout(&layout)?;
    delivery::abandon(&guard, &session, &layout, &record)?;
    println!("Delivery record cleared; files preserved. Inspect doctor before retrying.");
    Ok(())
}

fn resume_prepared(
    registry: &Registry,
    record: &PendingDelivery,
    major: u32,
    dry_run: bool,
    checker: &mut github::Checker,
) -> Result<(), Box<dyn std::error::Error>> {
    let source = &record.before;
    let paths = gnome::ExtensionPaths::resolve(&source.uuid)?;
    let layout = paths.installation_layout(&source.uuid)?;
    authorize(source, &layout, major)?;
    checker.recheck_pin(source)?;
    checker.recheck_pin(&record.target)?;
    println!(
        "{}: interrupted delivery of {:?}; SHA-256 {}",
        source.uuid, record.target.release_tag, record.target.accepted_asset.digest
    );
    if dry_run {
        println!("Dry run; exact prepared package can be resumed with update.");
        return Ok(());
    }
    if !prompt("Resume the previously approved delivery? [y/N] ")?.eq_ignore_ascii_case("y") {
        println!("Cancelled; prepared package preserved.");
        return Ok(());
    }
    let guard = registry.transaction()?;
    if guard.pending()?.is_some()
        || registry.pending_delivery(&source.uuid)?.as_ref() != Some(record)
    {
        return Err("Pending delivery changed; review again".into());
    }
    checker.recheck_pin(source)?;
    checker.recheck_pin(&record.target)?;
    authorize(source, &layout, major)?;
    let metadata = gnome::installed_metadata(
        &layout.staging(&source.uuid).join("candidate"),
        &source.uuid,
    )?;
    if !metadata
        .shell_versions
        .iter()
        .any(|version| version == &major.to_string())
    {
        return Err("Prepared package is incompatible with current GNOME".into());
    }
    layout.allocate_pending(&source.uuid)?;
    delivery::resume(&guard, &layout, record)?;
    println!(
        "{}: {:?} queued for GNOME; log out and back in normally to apply. Not yet recorded as installed.",
        source.uuid, record.target.release_tag
    );
    Ok(())
}

enum Approval {
    Manual { dry_run: bool, routine: bool },
    Guided { dry_run: bool },
    Automatic,
    Notification,
}

impl Approval {
    fn automatic(&self) -> bool {
        matches!(self, Self::Automatic)
    }

    fn requires_prompt(&self) -> bool {
        matches!(
            self,
            Self::Manual { routine: false, .. } | Self::Guided { .. }
        )
    }

    fn manual(&self) -> bool {
        matches!(self, Self::Manual { .. } | Self::Guided { .. })
    }

    fn dry_run(&self) -> bool {
        matches!(
            self,
            Self::Manual { dry_run: true, .. } | Self::Guided { dry_run: true }
        )
    }
}

fn update_one(
    registry: &Registry,
    source: &Source,
    major: u32,
    dry_run: bool,
    checker: &mut github::Checker,
) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(record) = registry.pending_delivery(&source.uuid)? {
        let paths = gnome::ExtensionPaths::resolve(&source.uuid)?;
        let layout = paths.bookkeeping_layout(&source.uuid)?;
        layout.check_workspace(&source.uuid)?;
        let (observed, applied_source) = if dry_run {
            (delivery::status(&layout, &record)?, None)
        } else {
            let guard = registry.transaction()?;
            let observed = delivery::reconcile(&guard, &layout, &record)?;
            let applied_source = if observed == DeliveryStatus::Applied {
                let current = registry
                    .list()?
                    .into_iter()
                    .find(|current| current.uuid == source.uuid)
                    .ok_or("Source disappeared after delivery reconciliation")?;
                if registry.pending_delivery(&source.uuid)?.is_some() {
                    return Err("Applied delivery state changed; run extstream update again".into());
                }
                Some(current)
            } else {
                None
            };
            drop(guard);
            (observed, applied_source)
        };
        if observed == DeliveryStatus::Prepared {
            return resume_prepared(registry, &record, major, dry_run, checker);
        }
        if observed == DeliveryStatus::Pending {
            println!(
                "{}: {:?} queued for GNOME; log out and back in normally to apply. Not yet recorded as installed.",
                source.uuid, record.target.release_tag
            );
            let result = checker.check(&record.target)?;
            if let Some(diagnostic) = pending_diagnostic(&record.target.release_tag, &result) {
                println!("{}: {diagnostic}", source.uuid);
            }
            return Ok(());
        }
        if observed == DeliveryStatus::Conflict {
            report_pending_status(&record, observed, dry_run, Some(&layout))?;
            return Ok(());
        }
        report_pending_status(&record, observed, dry_run, Some(&layout))?;
        if dry_run {
            return Ok(());
        }
        let source = applied_source.ok_or("Applied delivery state was not captured")?;
        return update_ordinary(registry, &source, major, dry_run, checker);
    }
    update_ordinary(registry, source, major, dry_run, checker)
}

fn pending_diagnostic(queued_tag: &str, result: &github::CheckResult) -> Option<String> {
    if result.status == github::CheckStatus::NewerTag {
        return result.latest_tag.as_ref().map(|latest| {
            format!("queued {queued_tag}; newer {latest} available (package not verified); log out/in, then run extstream update again; queue unchanged")
        });
    }
    result.status.requires_review().then(|| {
        format!(
            "queued {queued_tag}; release check requires review: {}",
            result.status
        )
    })
}

fn report_pending_status(
    record: &PendingDelivery,
    observed: DeliveryStatus,
    dry_run: bool,
    layout: Option<&gnome::InstallationLayout>,
) -> Result<(), Box<dyn std::error::Error>> {
    let uuid = &record.before.uuid;
    match observed {
        DeliveryStatus::Pending => println!("{uuid}: {:?} queued for GNOME; log out and back in normally to apply. Not yet recorded as installed.", record.target.release_tag),
        DeliveryStatus::Applied => println!("{uuid}: {:?} observed on disk{}; activation is managed by GNOME.", record.target.release_tag, if dry_run { " (preview; record unchanged)" } else { " and recorded as installed" }),
        DeliveryStatus::Prepared => return Err(format!("Delivery interrupted before publication; prepared files preserved. Review extstream update {uuid} --dry-run.").into()),
        DeliveryStatus::Conflict => {
            let guidance = if layout.is_some_and(|layout| delivery::can_abandon(layout, record).unwrap_or(false)) {
                format!("Native delivery conflict; exact old tree preserved. In a local offline console, extstream recover-delivery {uuid} --abort can clear the unapplied record.")
            } else {
                format!("Native delivery conflict; preserve all installed, pending and staged files. Inspect extstream doctor {uuid}. Automatic recovery is not safe.")
            };
            return Err(guidance.into());
        }
    }
    Ok(())
}

fn update_ordinary(
    registry: &Registry,
    source: &Source,
    major: u32,
    dry_run: bool,
    checker: &mut github::Checker,
) -> Result<(), Box<dyn std::error::Error>> {
    if source.installed.is_none() {
        let sources = registry.list()?;
        let shared_url = sources
            .iter()
            .filter(|candidate| candidate.repository.url == source.repository.url)
            .count()
            > 1;
        for line in registered_only_guidance(&source.uuid, shared_url) {
            println!("{line}");
        }
        return Ok(());
    }
    let paths = gnome::ExtensionPaths::resolve(&source.uuid)?;
    let layout = paths.installation_layout(&source.uuid)?;
    authorize(source, &layout, major)?;
    let (repository, release) = checker.discover(&source.repository.url)?;
    let status = github::classify_check(source, &repository, &release);
    let verified_baseline = source.has_verified_baseline();
    if status == github::CheckStatus::Unchanged && verified_baseline {
        println!(
            "{}: up to date (recorded verified release {:?}).",
            source.uuid, source.release_tag
        );
        return Ok(());
    }
    let target = github::update_target(source, &repository, &release)?;
    deliver_candidate(
        registry,
        source,
        target,
        major,
        Approval::Manual {
            dry_run,
            routine: verified_baseline && status == github::CheckStatus::NewerTag,
        },
        checker,
    )
}

fn registered_only_guidance(uuid: &ExtensionUuid, shared_url: bool) -> Vec<String> {
    let mut lines = vec![format!(
        "{uuid}: registered only; no recorded installation."
    )];
    lines.push(format!(
        "Review the accepted pin with: extstream install {uuid} --dry-run"
    ));
    lines.push(
        "This verifies the exact registered pin without installing files or choosing the latest release."
            .into(),
    );
    lines.push(format!(
        "After reviewing the preview, retry that same pin with: extstream install {uuid}"
    ));
    if !shared_url {
        lines.push(format!(
            "If local files already exist, extstream install {uuid} offers keep/adopt locally before remote checks."
        ));
        lines.push(
            "Adoption records an unverified local fingerprint; it does not grant automatic update permission."
                .into(),
        );
    } else {
        lines.push(
            "Multiple UUIDs share this repository URL; install UUID selects this exact registered pin without ambiguity."
                .into(),
        );
    }
    lines.push(format!(
        "For offline installation of this UUID, use: extstream install {uuid}"
    ));
    lines.push(format!(
        "To adopt existing files, use `extstream adopt {uuid}` after reviewing the local snapshot."
    ));
    lines
}

/// Repeated URL installation is a guided operation, not an implicit
/// manual update authorization. Keep the ordinary native delivery path and
/// require an explicit decision even for a verified newer release.
pub(super) fn guided_candidate(
    registry: &Registry,
    source: &Source,
    target: Source,
    major: u32,
    dry_run: bool,
    checker: &mut github::Checker,
) -> Result<(), Box<dyn std::error::Error>> {
    deliver_candidate(
        registry,
        source,
        target,
        major,
        Approval::Guided { dry_run },
        checker,
    )
}

/// The scheduled path receives the exact latest candidate observed by the
/// bounded Checker. It cannot restore an adopted or rolled-back baseline.
pub(super) fn automatic_candidate(
    registry: &Registry,
    source: &Source,
    tag: &str,
    asset: AssetIdentity,
    checker: &mut github::Checker,
) -> Result<(), Box<dyn std::error::Error>> {
    if !registry.automatic_updates(&source.uuid)? || !source.has_verified_baseline() {
        return Err(
            "Automatic delivery requires a verified installed baseline and explicit permission"
                .into(),
        );
    }
    let mut target = source.clone();
    target.release_tag = tag.to_owned();
    target.accepted_asset = asset;
    let major = gnome::graphical_major()?;
    deliver_candidate(
        registry,
        source,
        target,
        major,
        Approval::Automatic,
        checker,
    )
}

pub(super) fn notification_candidate(
    registry: &Registry,
    source: &Source,
    result: &github::CheckResult,
    checker: &mut github::Checker,
) -> Result<(), Box<dyn std::error::Error>> {
    if registry.automatic_updates(&source.uuid)?
        || !source.has_verified_baseline()
        || result.status != github::CheckStatus::NewerTag
    {
        return Err("Notification candidate no longer eligible".into());
    }
    let mut target = source.clone();
    target.release_tag = result.latest_tag.clone().ok_or("Missing candidate tag")?;
    target.accepted_asset = result.candidate_asset.ok_or("Missing candidate asset")?;
    deliver_candidate(
        registry,
        source,
        target,
        gnome::graphical_major()?,
        Approval::Notification,
        checker,
    )
}

fn deliver_candidate(
    registry: &Registry,
    source: &Source,
    target: Source,
    major: u32,
    approval: Approval,
    checker: &mut github::Checker,
) -> Result<(), Box<dyn std::error::Error>> {
    let paths = gnome::ExtensionPaths::resolve(&source.uuid)?;
    let layout = paths.installation_layout(&source.uuid)?;
    authorize(source, &layout, major)?;
    // Preview does not publish. A same-pin replacement also needs only
    // one final pin recheck, rather than two distinct identity checks.
    let final_cost = if approval.dry_run() {
        0
    } else if source == &target {
        3
    } else {
        6
    };
    checker.require_requests(8 + final_cost)?;
    if let Err(error) = checker.recheck_pin(source) {
        if matches!(
            error,
            github::DiscoveryError::Http(404)
                | github::DiscoveryError::Invalid("Selected ZIP asset is unavailable")
        ) {
            eprintln!(
                "If the historical pin is unavailable, review extstream retrust {} --dry-run. No automatic re-trust.",
                source.uuid
            );
        }
        return Err(error.into());
    }
    checker.require_requests(5 + final_cost)?;
    let (verified, bytes) = checker.download_pin(&target, major)?;
    let guided = matches!(approval, Approval::Guided { .. });
    if guided {
        super::tracking::report_candidate(
            &target.repository,
            &verified,
            &target.accepted_asset,
            approval.dry_run(),
        );
        println!("Previously accepted release: {:?}", source.release_tag);
    } else {
        println!(
            "{}: {:?} -> {:?}, SHA-256 {}",
            source.uuid, source.release_tag, target.release_tag, target.accepted_asset.digest
        );
    }
    if matches!(approval, Approval::Guided { .. })
        && !source.has_verified_baseline()
        && super::mutation::replacement_downgrade(
            &layout.destination,
            &source.uuid,
            &verified,
            &target.release_tag,
        )?
    {
        return Err("Choose a release that is not older than the installed extension".into());
    }
    if approval.manual() {
        if !guided {
            println!("Source: {}", target.repository.url);
            println!("Asset: {:?}", verified.asset_name);
        }
        super::mutation::print_release_notes(verified.notes.as_deref(), &target.repository.url);
    }
    if approval.dry_run() {
        println!("Dry run; no files or tracking state changed.");
        return Ok(());
    }
    if approval.manual() {
        println!(
            "GNOME applies delivered files; native ingestion is not transactional and creates no new rollback backup."
        );
    }
    if approval.requires_prompt()
        && !prompt("Deliver this verified update? [y/N] ")?.eq_ignore_ascii_case("y")
    {
        println!("Cancelled; no files or tracking state changed.");
        return Ok(());
    }
    publish_verified(
        registry,
        source,
        target,
        (&verified, &bytes),
        (&layout, major),
        approval,
        checker,
    )
}

/// Already approved adopted baseline: reuse the downloaded verified archive.
/// No automatic permission is granted until GNOME applies the verified files.
pub(super) fn deliver_adopted(
    registry: &Registry,
    source: &Source,
    package: (&github::VerifiedRelease, &[u8]),
    host: (&gnome::InstallationLayout, u32),
    checker: &mut github::Checker,
) -> Result<(), Box<dyn std::error::Error>> {
    if source
        .installed
        .as_ref()
        .is_none_or(|entry| entry.asset.is_some())
    {
        return Err("Expected an adopted, unverified installation".into());
    }
    publish_verified(
        registry,
        source,
        source.clone(),
        package,
        host,
        Approval::Guided { dry_run: false },
        checker,
    )
}

fn publish_verified(
    registry: &Registry,
    source: &Source,
    target: Source,
    package: (&github::VerifiedRelease, &[u8]),
    host: (&gnome::InstallationLayout, u32),
    approval: Approval,
    checker: &mut github::Checker,
) -> Result<(), Box<dyn std::error::Error>> {
    let (verified, bytes) = package;
    if verified.package.uuid != target.uuid
        || verified.release_tag != target.release_tag
        || verified.asset_name != target.asset_name
    {
        return Err("Verified archive does not match the approved source".into());
    }
    let (layout, major) = host;
    let guard = registry.transaction()?;
    guard.check_layout(layout)?;
    if guard.pending()?.is_some()
        || registry.pending_delivery(&source.uuid)?.is_some()
        || !registry.list()?.iter().any(|current| current == source)
    {
        return Err("Tracking or pending state changed; review again".into());
    }
    if (approval.automatic() && !registry.automatic_updates(&source.uuid)?)
        || (matches!(approval, Approval::Notification)
            && registry.automatic_updates(&source.uuid)?)
    {
        return Err("Update mode changed; skipping delivery".into());
    }
    checker.require_requests(if source == &target { 3 } else { 6 })?;
    if source != &target {
        checker.recheck_pin(source)?;
    }
    checker.recheck_registered(&target, verified.notes.as_deref())?;
    authorize(source, layout, major)?;
    layout.allocate(&source.uuid)?;
    let pending = layout.allocate_pending(&source.uuid)?;
    let prepared = prepare::prepare(
        bytes,
        target.accepted_asset.digest,
        &source.uuid,
        major,
        &layout.staging(&source.uuid),
        pending.parent().ok_or("Missing pending parent")?,
    )?;
    let record = PendingDelivery {
        before: source.clone(),
        target,
        candidate: Sha256Digest::from_bytes(prepared.fingerprint),
        delivered: Sha256Digest::from_bytes(prepare::fingerprint_delivery(&prepared.candidate)?),
    };
    authorize(source, layout, major)?;
    delivery::publish(&guard, layout, &record)?;
    println!(
        "{}: {:?} verified and queued for GNOME; apply at the next supported Shell startup. Not yet recorded as installed.",
        source.uuid, record.target.release_tag
    );
    drop(guard);
    if matches!(approval, Approval::Guided { .. }) {
        super::setup::offer_updates();
    }
    Ok(())
}

pub(super) fn update_sources(
    uuid: Option<&OsStr>,
    dry_run: bool,
    wait_for_quota: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    update_sources_from(uuid, None, dry_run, wait_for_quota)
}

pub(super) fn update_sources_from(
    uuid: Option<&OsStr>,
    from: Option<&OsStr>,
    dry_run: bool,
    wait_for_quota: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let single_uuid = uuid.is_some();
    // Reject malformed continuation input before opening or creating state.
    let from: Option<ExtensionUuid> = from
        .map(|value| parse(value).ok_or("Invalid update continuation UUID"))
        .transpose()?;
    let registry = if dry_run {
        Registry::open_default()?
    } else {
        Registry::open_default_write()?
    };
    let all_sources = registry.list()?;
    let mut sources = all_sources.clone();
    if let Some(from) = from {
        sources.retain(|source| source.uuid.as_str() >= from.as_str());
    }
    if let Some(uuid) = uuid {
        let uuid: ExtensionUuid = parse(uuid).ok_or("Invalid extension UUID")?;
        sources.retain(|source| source.uuid == uuid);
        if sources.is_empty() {
            return Err("UUID is not registered".into());
        }
    }
    if sources.is_empty() {
        println!("No registered sources in the selected update range.");
        return Ok(());
    }
    let major = gnome::graphical_major()?;
    if !dry_run {
        match registry.background() {
            Ok(session) => super::setup::migrate_if_configured(&session),
            Err(error) => eprintln!("Existing update integration not migrated: {error}"),
        }
    }
    sources.sort_unstable_by(|a, b| a.uuid.as_str().cmp(b.uuid.as_str()));
    let mut checker = github::Checker::manual_updates(sources.len());
    println!("GitHub API authentication: {}.", checker.auth_mode());
    let wait_end = std::time::Instant::now() + super::FOREGROUND_WAIT_BUDGET;
    let outcome = run_update_batch_resumable(
        &sources,
        |source| update_one(&registry, source, major, dry_run, &mut checker),
        |source, error| {
            eprintln!("Update failed for {}: {error}", source.uuid);
            if let Some(cause) = error.downcast_ref::<github::DiscoveryError>() {
                super::report_retry_deadline(cause);
            }
            report_update_outcome(&registry, source);
        },
        |error| {
            error
                .downcast_ref::<github::DiscoveryError>()
                .is_some_and(github::DiscoveryError::stops_batch)
        },
        |index, source, error| {
            if !wait_for_quota {
                return false;
            }
            let Some(cause) = error.downcast_ref::<github::DiscoveryError>() else {
                return false;
            };
            let Some(deadline) = super::foreground_quota_deadline(cause) else {
                return false;
            };
            if single_uuid {
                eprintln!(
                    "If interrupted, continue with: extstream update {}{}",
                    source.uuid,
                    if dry_run { " --dry-run" } else { "" }
                );
            } else {
                eprintln!(
                    "If interrupted, continue with: extstream update --from {}{}",
                    source.uuid,
                    if dry_run { " --dry-run" } else { "" }
                );
            }
            if !super::wait_for_quota(deadline, wait_end) {
                return false;
            }
            // `update_one` has returned before this callback runs, so any
            // transaction guard from a publication attempt has been dropped.
            let suffix = &sources[index..];
            match registry.list() {
                Ok(current) if snapshot_suffix_matches(suffix, &current) => true,
                _ => {
                    eprintln!(
                        "{}: registry source changed while waiting; review and restart the update.",
                        source.uuid
                    );
                    false
                }
            }
        },
    );
    if outcome.stopped {
        eprintln!(
            "Attempted: {}; failed: {}; not attempted: {}. Earlier successful operations are not rolled back.",
            outcome.attempted,
            outcome.failed,
            sources.len() - outcome.attempted
        );
        if outcome.failed > 1 {
            eprintln!(
                "Earlier failed sources need separate review; this continuation starts at the current failure."
            );
        }
        let failed_uuid = outcome.stopped_uuid.expect("stopping failure has a UUID");
        if single_uuid {
            eprintln!(
                "Retry only this source after the limit resets: extstream update {failed_uuid}{}",
                if dry_run { " --dry-run" } else { "" }
            );
        } else {
            eprintln!(
                "After the quota or service limit resets, continue with: extstream update --from {failed_uuid}{}",
                if dry_run { " --dry-run" } else { "" }
            );
        }
        return Err("Update stopped; inspect the reported cause before retrying".into());
    }
    if outcome.failed != 0 {
        eprintln!(
            "Review each listed failed source separately; successful earlier deliveries remain recorded."
        );
        return Err("Some updates could not be delivered; inspect the reported errors".into());
    }
    Ok(())
}

fn snapshot_suffix_matches(suffix: &[Source], current: &[Source]) -> bool {
    suffix
        .iter()
        .all(|snapshot| current.iter().any(|item| item == snapshot))
}

struct UpdateBatchOutcome {
    attempted: usize,
    failed: usize,
    stopped: bool,
    stopped_uuid: Option<ExtensionUuid>,
}

fn run_update_batch_resumable<E>(
    sources: &[Source],
    mut update: impl FnMut(&Source) -> Result<(), E>,
    mut failed: impl FnMut(&Source, &E),
    stops_batch: impl Fn(&E) -> bool,
    mut may_resume: impl FnMut(usize, &Source, &E) -> bool,
) -> UpdateBatchOutcome {
    let mut outcome = UpdateBatchOutcome {
        attempted: 0,
        failed: 0,
        stopped: false,
        stopped_uuid: None,
    };
    for (index, source) in sources.iter().enumerate() {
        outcome.attempted += 1;
        let mut result = update(source);
        let mut retries = 0;
        while let Err(error) = &result {
            if !stops_batch(error) || retries >= 3 || !may_resume(index, source, error) {
                break;
            }
            retries += 1;
            result = update(source);
        }
        if let Err(error) = result {
            outcome.failed += 1;
            failed(source, &error);
            if stops_batch(&error) {
                outcome.stopped = true;
                outcome.stopped_uuid = Some(source.uuid.clone());
                break;
            }
        }
    }
    outcome
}

// Re-observe durable records, without reconciling or claiming a package
// is installed merely because a delivery was recorded.
fn report_update_outcome(registry: &Registry, source: &Source) {
    let uuid = &source.uuid;
    if let (Ok(snapshot), Ok(intent)) = (registry.snapshot(), registry.pending_intent()) {
        if intent.is_some() {
            eprintln!("A transaction is recorded; inspect extstream recover --dry-run.");
            return;
        }
        if let Some(record) = snapshot.pending_delivery(uuid) {
            eprintln!(
                "Recorded delivery: {:?}; not confirmed installed.",
                record.target.release_tag
            );
        } else if let Some(current) = snapshot.sources().iter().find(|entry| &entry.uuid == uuid) {
            eprintln!(
                "Recorded accepted release: {:?}; no pending delivery recorded. Installed files have not been reverified.",
                current.release_tag
            );
        } else {
            eprintln!("Source is no longer recorded; local files have not been reverified.");
        }
    } else {
        eprintln!("Local update outcome could not be established.");
    }
    eprintln!("Inspect extstream doctor {uuid} before retrying; preserve pending or staged files.");
}

#[cfg(test)]
mod guidance_tests {
    use super::*;

    fn source(uuid: &str) -> Source {
        serde_json::from_value(serde_json::json!({
            "uuid": uuid,
            "repository": {"repository_id": 1, "owner_id": 2, "url": "https://github.com/example/repo"},
            "asset_name": "repo.zip",
            "release_tag": "v1",
            "accepted_asset": {"release_id": 3, "asset_id": 4, "digest": format!("sha256:{}", "00".repeat(32))}
        }))
        .unwrap()
    }

    #[test]
    fn pending_diagnostic_formats_newer_and_review_statuses() {
        use github::CheckStatus;
        let result = |status, latest: Option<&str>| github::CheckResult {
            status,
            latest_tag: latest.map(str::to_owned),
            candidate_asset: None,
        };
        assert_eq!(
            pending_diagnostic("v1.1.6", &result(CheckStatus::NewerTag, Some("v1.1.7"))).as_deref(),
            Some(
                "queued v1.1.6; newer v1.1.7 available (package not verified); log out/in, then run extstream update again; queue unchanged"
            )
        );
        assert_eq!(
            pending_diagnostic("v1.1.6", &result(CheckStatus::Unchanged, Some("v1.1.6"))),
            None
        );
        for status in [
            CheckStatus::OlderTag,
            CheckStatus::DigestUnavailable,
            CheckStatus::RepositoryChanged(extstream::source::RepositoryChange::Renamed),
        ] {
            let diagnostic = pending_diagnostic("v1.1.6", &result(status, Some("v1.1.5"))).unwrap();
            assert!(diagnostic.contains("queued v1.1.6; release check requires review:"));
            assert!(diagnostic.contains(&status.to_string()));
        }
    }

    #[test]
    fn registered_only_guidance_describes_local_adoption_and_shared_urls() {
        let uuid: ExtensionUuid = "sample@example.org".parse().unwrap();
        let unique = registered_only_guidance(&uuid, false).join("\n");
        assert!(unique.contains(
            "Review the accepted pin with: extstream install sample@example.org --dry-run"
        ));
        assert!(unique.contains(
            "This verifies the exact registered pin without installing files or choosing the latest release."
        ));
        assert!(unique.contains(
            "After reviewing the preview, retry that same pin with: extstream install sample@example.org"
        ));
        assert!(unique.contains("before remote checks"));
        assert!(unique.contains("does not grant automatic update permission"));
        let shared = registered_only_guidance(&uuid, true).join("\n");
        assert!(shared.contains("install UUID selects this exact registered pin"));
    }

    #[test]
    fn production_runner_bounds_cached_quota_retries_and_counts_unique_sources() {
        let sources = [source("a@example.org"), source("b@example.org")];
        let mut trace = Vec::new();
        let outcome = run_update_batch_resumable(
            &sources,
            |item| {
                trace.push(item.uuid.clone());
                if item.uuid.as_str() == "a@example.org" {
                    Ok(())
                } else {
                    Err(github::DiscoveryError::RateLimited { retry_at: Some(1) })
                }
            },
            |_, _| {},
            github::DiscoveryError::stops_batch,
            |_, _, _| true,
        );
        assert!(outcome.stopped);
        assert_eq!(outcome.attempted, 2);
        assert_eq!(outcome.failed, 1);
        assert_eq!(
            trace.iter().map(ExtensionUuid::as_str).collect::<Vec<_>>(),
            [
                "a@example.org",
                "b@example.org",
                "b@example.org",
                "b@example.org",
                "b@example.org"
            ]
        );
    }

    #[test]
    fn default_runner_does_not_resume_quota_stops() {
        let sources = [source("a@example.org"), source("b@example.org")];
        let mut trace = Vec::new();
        let outcome = run_update_batch_resumable(
            &sources,
            |item| {
                trace.push(item.uuid.clone());
                Err::<(), _>(github::DiscoveryError::RateLimited { retry_at: Some(1) })
            },
            |_, _| {},
            github::DiscoveryError::stops_batch,
            |_, _, _| false,
        );
        assert!(outcome.stopped);
        assert_eq!(outcome.attempted, 1);
        assert_eq!(
            outcome.stopped_uuid.as_ref().unwrap().as_str(),
            "a@example.org"
        );
        assert_eq!(
            trace.iter().map(ExtensionUuid::as_str).collect::<Vec<_>>(),
            ["a@example.org"]
        );
    }

    #[test]
    fn snapshot_validation_covers_every_remaining_source_identity() {
        let suffix = [source("b@example.org"), source("c@example.org")];
        assert!(snapshot_suffix_matches(&suffix, &suffix));
        let mut changed = suffix.clone();
        changed[1].accepted_asset.asset_id = 5.try_into().unwrap();
        assert!(!snapshot_suffix_matches(&suffix, &changed));
        assert!(!snapshot_suffix_matches(&suffix, &[suffix[0].clone()]));
    }

    #[test]
    fn resumable_batch_retries_only_stopped_source_and_keeps_prior_success() {
        let sources = [source("a@example.org"), source("b@example.org")];
        let mut seen = Vec::new();
        let mut b_attempts = 0;
        let outcome = run_update_batch_resumable(
            &sources,
            |item| {
                seen.push(item.uuid.clone());
                if item.uuid.as_str() == "a@example.org" {
                    Ok(())
                } else {
                    b_attempts += 1;
                    if b_attempts == 1 {
                        Err(github::DiscoveryError::RateLimited {
                            retry_at: Some(1234),
                        })
                    } else {
                        Ok(())
                    }
                }
            },
            |_, _| {},
            |error| error.stops_batch(),
            |_, _, _| true,
        );
        assert!(!outcome.stopped);
        assert_eq!(outcome.failed, 0);
        assert_eq!(outcome.attempted, 2);
        assert_eq!(b_attempts, 2);
        assert_eq!(
            seen.iter()
                .filter(|uuid| uuid.as_str() == "a@example.org")
                .count(),
            1
        );
        assert_eq!(
            seen.iter()
                .filter(|uuid| uuid.as_str() == "b@example.org")
                .count(),
            2
        );
    }

    #[test]
    fn cancellation_or_expired_wait_and_ambiguous_mutation_never_repeat_work() {
        #[derive(Debug)]
        enum Failure {
            Quota,
            AmbiguousMutation,
        }

        let sources = [source("a@example.org"), source("b@example.org")];
        let trace = std::cell::RefCell::new(Vec::new());
        let mut a_attempts = 0;
        let outcome = run_update_batch_resumable(
            &sources,
            |item| {
                trace.borrow_mut().push(("attempt", item.uuid.to_string()));
                if item.uuid.as_str() == "a@example.org" {
                    a_attempts += 1;
                    Err(Failure::AmbiguousMutation)
                } else {
                    Err(Failure::Quota)
                }
            },
            |item, _| trace.borrow_mut().push(("failed", item.uuid.to_string())),
            |error| matches!(error, Failure::Quota),
            |_, item, _| {
                trace.borrow_mut().push(("wait", item.uuid.to_string()));
                // Simulate cancellation or an exhausted foreground budget.
                false
            },
        );
        assert_eq!(a_attempts, 1);
        assert!(outcome.stopped);
        assert_eq!(
            outcome.stopped_uuid.as_ref().unwrap().as_str(),
            "b@example.org"
        );
        assert_eq!(outcome.attempted, 2);
        assert_eq!(outcome.failed, 2);
        let trace = trace.into_inner();
        assert_eq!(
            trace
                .iter()
                .map(|(action, uuid)| (*action, uuid.as_str()))
                .collect::<Vec<_>>(),
            [
                ("attempt", "a@example.org"),
                ("failed", "a@example.org"),
                ("attempt", "b@example.org"),
                ("wait", "b@example.org"),
                ("failed", "b@example.org")
            ]
        );
    }
}
