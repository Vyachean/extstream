//! Bounded read-only batches and notification deduplication policy.

use std::collections::HashSet;
use std::io::Read;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::github::{CheckResult, CheckStatus, DiscoveryError};
use crate::source::{ExtensionUuid, Sha256Digest};
use crate::state::{Source, StateError};

/// A normal complete check needs three API requests. Keep the existing
/// 30-request background budget and also bound the number of sources attempted.
const MAX_BATCH_SOURCES: usize = 10;

pub struct Batch {
    pub cursor: Option<ExtensionUuid>,
    pub results: Vec<(ExtensionUuid, Result<CheckResult, DiscoveryError>)>,
    pub skipped: usize,
    queued: HashSet<ExtensionUuid>,
}

impl Batch {
    /// Native delivery is not a GitHub discovery outcome. Preserve the
    /// observed candidate and record its separate delivery disposition.
    pub fn mark_queued(&mut self, uuid: ExtensionUuid) -> Result<(), StateError> {
        if !self.results.iter().any(|(key, result)| {
            key == &uuid
                && result
                    .as_ref()
                    .is_ok_and(|result| result.status == CheckStatus::NewerTag)
        }) {
            return Err(StateError::Invalid(
                "Queued update has no observed candidate",
            ));
        }
        self.queued.insert(uuid);
        Ok(())
    }

    pub fn outcome(
        &self,
        uuid: &ExtensionUuid,
        result: &Result<CheckResult, DiscoveryError>,
    ) -> CheckOutcome {
        match result {
            Ok(_) if self.queued.contains(uuid) => CheckOutcome::Queued,
            Ok(result) => CheckOutcome::Observed(result.status),
            Err(error) if error.stops_batch() => CheckOutcome::SharedFailure,
            Err(_) => CheckOutcome::Failed,
        }
    }
}

/// Last observation for local health reporting, not proof of current
/// remote availability or installation. Old checked entries have no outcome.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CheckOutcome {
    Observed(CheckStatus),
    Queued,
    Failed,
    SharedFailure,
}

impl CheckOutcome {
    pub fn requires_review(self) -> bool {
        matches!(self, Self::Observed(status) if status.requires_review())
    }
}

/// Resume strictly after the last attempted UUID in sorted order and wrap.
/// A deleted cursor remains a useful ordering boundary. On a failed attempt
/// advance past that source as well, so it cannot starve the rest forever.
/// The production caller uses one fresh, bounded Checker for the whole batch.
pub fn check_batch(
    sources: &[Source],
    cursor: Option<&ExtensionUuid>,
    mut check: impl FnMut(&Source) -> Result<CheckResult, DiscoveryError>,
) -> Batch {
    let mut ordered: Vec<_> = sources.iter().collect();
    ordered.sort_unstable_by(|a, b| a.uuid.as_str().cmp(b.uuid.as_str()));
    let start = cursor.map_or(0, |uuid| {
        ordered.partition_point(|source| source.uuid.as_str() <= uuid.as_str())
    });
    let mut batch = Batch {
        cursor: None,
        results: Vec::new(),
        skipped: sources.len(),
        queued: HashSet::new(),
    };
    for source in ordered
        .iter()
        .skip(start)
        .chain(ordered.iter().take(start))
        .take(MAX_BATCH_SOURCES)
    {
        let result = check(source);
        let stop = result.as_ref().is_err_and(DiscoveryError::stops_batch);
        batch.cursor = Some(source.uuid.clone());
        batch.results.push((source.uuid.clone(), result));
        batch.skipped -= 1;
        if stop {
            break;
        }
    }
    batch
}

pub const DEFAULT_INTERVAL_HOURS: u64 = 24;
const RETRY_MIN: u64 = 30 * 60;
const RETRY_MAX: u64 = 6 * 60 * 60;
const MAX_REMOTE_DELAY: u64 = 7 * 24 * 60 * 60;

const STATE_VERSION: u32 = 1;
const MAX_NOTIFIED: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Notified {
    uuid: ExtensionUuid,
    key: Sha256Digest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Checked {
    uuid: ExtensionUuid,
    baseline: Sha256Digest,
    at: u64,
    failed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    outcome: Option<CheckOutcome>,
}

/// Separate from source pins and transaction intents. Only successful
/// desktop deliveries are acknowledged. Errors and unchecked sources never
/// erase notification history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackgroundState {
    version: u32,
    cursor: Option<ExtensionUuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delivery_cursor: Option<ExtensionUuid>,
    notified: Vec<Notified>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    delivery_warnings: Vec<Notified>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    actions: Vec<UpdateAction>,
    #[serde(default)]
    checked: Vec<Checked>,
    #[serde(default)]
    retry_at: u64,
    #[serde(default)]
    retry_from: u64,
    #[serde(default)]
    failures: u8,
}

impl Default for BackgroundState {
    fn default() -> Self {
        Self {
            version: STATE_VERSION,
            cursor: None,
            delivery_cursor: None,
            notified: Vec::new(),
            delivery_warnings: Vec::new(),
            actions: Vec::new(),
            checked: Vec::new(),
            retry_at: 0,
            retry_from: 0,
            failures: 0,
        }
    }
}

#[derive(Clone)]
pub struct Notification {
    pub uuid: ExtensionUuid,
    pub tag: String,
    key: Sha256Digest,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateAction {
    pub uuid: ExtensionUuid,
    pub token: Sha256Digest,
    source: Sha256Digest,
    candidate: Sha256Digest,
}

impl UpdateAction {
    /// The exact installed snapshot, source pin and latest observed candidate
    /// must still match before the notification can authorize delivery.
    pub fn matches(&self, source: &Source, result: &CheckResult) -> Result<bool, StateError> {
        if self.uuid != source.uuid || self.source != source_key(source)? {
            return Ok(false);
        }
        Ok(notification_key(source, result)? == Some(self.candidate))
    }
}

fn source_key(source: &Source) -> Result<Sha256Digest, StateError> {
    let bytes = serde_json::to_vec(source)?;
    Ok(Sha256Digest::from_bytes(Sha256::digest(bytes).into()))
}

fn notification_key(
    source: &Source,
    result: &CheckResult,
) -> Result<Option<Sha256Digest>, StateError> {
    if result.status != CheckStatus::NewerTag {
        return Ok(None);
    }
    let (Some(tag), Some(asset)) = (&result.latest_tag, result.candidate_asset) else {
        return Err(StateError::Invalid(
            "Background candidate has no exact identity",
        ));
    };
    let bytes = serde_json::to_vec(&(
        &source.repository,
        &source.asset_name,
        &source.release_tag,
        source.accepted_asset,
        source.has_verified_baseline(),
        tag,
        asset,
    ))?;
    Ok(Some(Sha256Digest::from_bytes(Sha256::digest(bytes).into())))
}

impl BackgroundState {
    pub fn cursor(&self) -> Option<&ExtensionUuid> {
        self.cursor.as_ref()
    }

    pub(crate) fn validate(&self) -> Result<(), StateError> {
        if self.version != STATE_VERSION
            || self.notified.len() > MAX_NOTIFIED
            || self.delivery_warnings.len() > MAX_NOTIFIED
            || self.actions.len() > MAX_NOTIFIED
            || self.checked.len() > MAX_NOTIFIED
            || self.failures > 5
            || self.retry_at < self.retry_from
            || self.retry_at - self.retry_from > MAX_REMOTE_DELAY
        {
            return Err(StateError::Invalid(
                "Unsupported or oversized background state",
            ));
        }
        let mut uuids = HashSet::new();
        if self.notified.iter().any(|entry| !uuids.insert(&entry.uuid)) {
            return Err(StateError::Invalid(
                "Duplicate background notification UUID",
            ));
        }
        uuids.clear();
        if self
            .delivery_warnings
            .iter()
            .any(|entry| !uuids.insert(&entry.uuid))
        {
            return Err(StateError::Invalid("Duplicate delivery warning UUID"));
        }
        uuids.clear();
        if self.checked.iter().any(|entry| !uuids.insert(&entry.uuid)) {
            return Err(StateError::Invalid("Duplicate background check UUID"));
        }
        if self.checked.iter().any(|entry| {
            entry.outcome.is_some_and(|outcome| {
                entry.failed
                    != matches!(outcome, CheckOutcome::Failed | CheckOutcome::SharedFailure)
            })
        }) {
            return Err(StateError::Invalid("Inconsistent background check outcome"));
        }
        uuids.clear();
        let mut tokens = HashSet::new();
        if self
            .actions
            .iter()
            .any(|action| !uuids.insert(&action.uuid) || !tokens.insert(action.token.to_string()))
        {
            return Err(StateError::Invalid("Duplicate notification action"));
        }
        Ok(())
    }

    /// Rotate the independent reconciliation cursor even when the first
    /// records remain pending or conflicting. No network work is involved.
    pub fn reconciliation_batch(
        &mut self,
        records: &[crate::state::PendingDelivery],
    ) -> Vec<crate::state::PendingDelivery> {
        let mut ordered: Vec<_> = records.iter().collect();
        ordered.sort_unstable_by(|a, b| a.before.uuid.as_str().cmp(b.before.uuid.as_str()));
        let start = self.delivery_cursor.as_ref().map_or(0, |uuid| {
            ordered.partition_point(|record| record.before.uuid.as_str() <= uuid.as_str())
        });
        let batch: Vec<_> = ordered
            .iter()
            .skip(start)
            .chain(ordered.iter().take(start))
            .take(MAX_BATCH_SOURCES)
            .map(|record| (**record).clone())
            .collect();
        self.delivery_cursor = batch.last().map(|record| record.before.uuid.clone());
        batch
    }

    fn delivery_key(record: &crate::state::PendingDelivery) -> Result<Sha256Digest, StateError> {
        Ok(Sha256Digest::from_bytes(
            Sha256::digest(serde_json::to_vec(record)?).into(),
        ))
    }

    /// Warn at most once per acknowledged failed record until a later
    /// successful observation, replacement or removal. Failed desktop
    /// delivery is retried on a subsequent bounded reconciliation batch.
    pub fn delivery_warning_due(
        &self,
        record: &crate::state::PendingDelivery,
    ) -> Result<bool, StateError> {
        let key = Self::delivery_key(record)?;
        Ok(!self
            .delivery_warnings
            .iter()
            .any(|entry| entry.uuid == record.before.uuid && entry.key == key))
    }

    pub fn acknowledge_delivery_warning(
        &mut self,
        record: &crate::state::PendingDelivery,
    ) -> Result<(), StateError> {
        let key = Self::delivery_key(record)?;
        self.clear_delivery_warning(&record.before.uuid);
        self.delivery_warnings.push(Notified {
            uuid: record.before.uuid.clone(),
            key,
        });
        Ok(())
    }

    pub fn clear_delivery_warning(&mut self, uuid: &ExtensionUuid) {
        self.delivery_warnings.retain(|entry| &entry.uuid != uuid);
    }

    pub fn prune_delivery_warnings(&mut self, records: &[crate::state::PendingDelivery]) -> bool {
        let before = self.delivery_warnings.len();
        self.delivery_warnings.retain(|entry| {
            records
                .iter()
                .any(|record| record.before.uuid == entry.uuid)
        });
        self.delivery_warnings.len() != before
    }

    /// Prune forgotten sources even when no remaining source is due.
    pub fn prune(&mut self, sources: &[Source]) -> bool {
        let before = self.checked.len() + self.notified.len() + self.actions.len();
        self.checked
            .retain(|entry| sources.iter().any(|source| source.uuid == entry.uuid));
        self.notified
            .retain(|entry| sources.iter().any(|source| source.uuid == entry.uuid));
        let invalid: Vec<_> = self
            .actions
            .iter()
            .filter(|action| {
                !sources.iter().any(|source| {
                    source.uuid == action.uuid
                        && source_key(source).is_ok_and(|key| key == action.source)
                })
            })
            .map(|action| action.uuid.clone())
            .collect();
        for uuid in invalid {
            self.revoke_action(&uuid);
        }
        self.checked.len() + self.notified.len() + self.actions.len() != before
    }

    /// Choose only due sources. A new registration or changed accepted pin
    /// is due immediately. Backwards clock steps must not defer indefinitely.
    pub fn due(
        &self,
        sources: &[Source],
        now: u64,
        interval_hours: u64,
    ) -> Result<Vec<Source>, StateError> {
        if interval_hours == 0 {
            return Err(StateError::Invalid("Background interval must be positive"));
        }
        if now >= self.retry_from && now < self.retry_at {
            return Ok(Vec::new());
        }
        let mut due = Vec::new();
        for source in sources {
            let baseline = baseline_key(source)?;
            let entry = self
                .checked
                .iter()
                .find(|entry| entry.uuid == source.uuid && entry.baseline == baseline);
            let is_due = entry.is_none_or(|entry| {
                let interval = if entry.outcome == Some(CheckOutcome::SharedFailure) {
                    0 // Global backoff above controls retries for shared failures.
                } else if entry.failed {
                    RETRY_MAX
                } else {
                    interval_hours.saturating_mul(3600)
                };
                now < entry.at || now - entry.at >= interval
            });
            if is_due {
                due.push(source.clone());
            }
        }
        Ok(due)
    }

    /// Persist completed observations; shared transport/quota failures
    /// defer the whole batch but leave the failed source due for later.
    pub fn record_attempts(
        &mut self,
        sources: &[Source],
        batch: &Batch,
        now: u64,
        quota_retry_at: Option<u64>,
    ) -> Result<(), StateError> {
        self.checked
            .retain(|entry| sources.iter().any(|source| source.uuid == entry.uuid));
        let mut stopped = false;
        for (uuid, result) in &batch.results {
            let outcome = batch.outcome(uuid, result);
            let source = sources
                .iter()
                .find(|source| &source.uuid == uuid)
                .ok_or(StateError::Invalid("Background result has no source"))?;
            self.checked.retain(|entry| &entry.uuid != uuid);
            self.checked.push(Checked {
                uuid: uuid.clone(),
                baseline: baseline_key(source)?,
                at: now,
                failed: result.is_err(),
                outcome: Some(outcome),
            });
            if outcome == CheckOutcome::SharedFailure {
                stopped = true;
                break;
            }
        }
        if stopped || quota_retry_at.is_some_and(|at| at > now) {
            self.defer(now, quota_retry_at);
        } else {
            self.retry_at = 0;
            self.retry_from = 0;
            self.failures = 0;
        }
        Ok(())
    }

    /// The last recorded outcome for this exact baseline, if known.
    pub fn last_outcome(&self, source: &Source) -> Result<Option<CheckOutcome>, StateError> {
        let baseline = baseline_key(source)?;
        Ok(self
            .checked
            .iter()
            .find(|entry| entry.uuid == source.uuid && entry.baseline == baseline)
            .and_then(|entry| entry.outcome))
    }

    /// A known transient pre-publication action failure consumes the old
    /// capability and permits a new check, never unattended delivery.
    pub fn retry_action(&mut self, uuid: &ExtensionUuid, now: u64, remote: Option<u64>) {
        if !self.revoke_action(uuid) {
            return;
        }
        if now >= self.retry_from && now < self.retry_at {
            if let Some(remote) = remote {
                self.retry_at = self
                    .retry_at
                    .max(remote.min(self.retry_from.saturating_add(MAX_REMOTE_DELAY)));
            }
        } else {
            self.defer(now, remote);
        }
    }

    fn defer(&mut self, now: u64, remote: Option<u64>) {
        let delay = (RETRY_MIN << self.failures).min(RETRY_MAX);
        self.failures = (self.failures + 1).min(5);
        self.retry_from = now;
        self.retry_at = now.saturating_add(delay).max(
            remote
                .unwrap_or(0)
                .min(now.saturating_add(MAX_REMOTE_DELAY)),
        );
    }

    /// An unavailable desktop service must not consume the full normal
    /// interval. Recheck only undelivered candidates after bounded backoff.
    pub fn defer_notification(&mut self, pending: &[Notification], now: u64) {
        self.checked
            .retain(|entry| !pending.iter().any(|item| item.uuid == entry.uuid));
        if !(now >= self.retry_from && now < self.retry_at) {
            self.defer(now, None);
        }
    }

    /// Reconcile a batch with the registry snapshot used to check it. Keep
    /// per-source history rather than a batch hash: rotating subsets must not
    /// re-notify unchanged candidates. Missing or failed results are unknown.
    pub fn observe(
        &mut self,
        sources: &[Source],
        batch: &Batch,
    ) -> Result<Vec<Notification>, StateError> {
        self.cursor = batch.cursor.clone();
        self.notified
            .retain(|entry| sources.iter().any(|source| source.uuid == entry.uuid));
        let mut notifications = Vec::new();
        for (uuid, result) in &batch.results {
            let Ok(result) = result else {
                continue;
            };
            let Some(source) = sources.iter().find(|source| &source.uuid == uuid) else {
                return Err(StateError::Invalid("Background result has no source"));
            };
            if batch.queued.contains(uuid) {
                continue;
            }
            if result.status != CheckStatus::NewerTag {
                // A temporarily blocked or unavailable release must not
                // cause another notification when the same candidate returns.
                continue;
            }
            let Some(tag) = &result.latest_tag else {
                return Err(StateError::Invalid("Missing candidate tag"));
            };
            let key = notification_key(source, result)?
                .ok_or(StateError::Invalid("Missing candidate identity"))?;
            if !self
                .notified
                .iter()
                .any(|entry| &entry.uuid == uuid && entry.key == key)
            {
                notifications.push(Notification {
                    uuid: uuid.clone(),
                    tag: tag.clone(),
                    key,
                });
            }
        }
        Ok(notifications)
    }

    /// Record the capability before sending the notification. A failed send
    /// remains retryable; a stale/replaced capability cannot authorize another
    /// candidate. Randomness prevents a forgotten source inheriting old clicks.
    pub fn prepare_action(
        &mut self,
        source: &Source,
        notification: &Notification,
    ) -> Result<UpdateAction, StateError> {
        if notification.uuid != source.uuid || !source.has_verified_baseline() {
            return Err(StateError::Invalid(
                "Notification requires verified installed baseline",
            ));
        }
        let mut bytes = [0; 32];
        std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
        let action = UpdateAction {
            uuid: source.uuid.clone(),
            token: Sha256Digest::from_bytes(bytes),
            source: source_key(source)?,
            candidate: notification.key,
        };
        self.actions.retain(|entry| entry.uuid != source.uuid);
        self.actions.push(action.clone());
        Ok(action)
    }

    pub fn action(&self, token: Sha256Digest) -> Option<&UpdateAction> {
        self.actions.iter().find(|entry| entry.token == token)
    }

    /// Invalidate notifications on explicit source removal/mode change and
    /// make the source due for a new notification if it is still registered.
    pub fn revoke_action(&mut self, uuid: &ExtensionUuid) -> bool {
        let before = self.actions.len() + self.notified.len() + self.checked.len();
        self.actions.retain(|entry| &entry.uuid != uuid);
        self.notified.retain(|entry| &entry.uuid != uuid);
        self.checked.retain(|entry| &entry.uuid != uuid);
        self.actions.len() + self.notified.len() + self.checked.len() != before
    }

    /// Call only after the aggregate notification was successfully delivered.
    /// If delivery fails, retain the old acknowledgement and retry on the
    /// source's next successful check.
    pub fn acknowledge(&mut self, delivered: &[Notification]) {
        for notification in delivered {
            self.notified
                .retain(|entry| entry.uuid != notification.uuid);
            self.notified.push(Notified {
                uuid: notification.uuid.clone(),
                key: notification.key,
            });
        }
    }
}

fn baseline_key(source: &Source) -> Result<Sha256Digest, StateError> {
    let bytes = serde_json::to_vec(&(
        &source.repository,
        &source.asset_name,
        &source.release_tag,
        source.accepted_asset,
        source.has_verified_baseline(),
    ))?;
    Ok(Sha256Digest::from_bytes(Sha256::digest(bytes).into()))
}
