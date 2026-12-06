//! Bounded read-only batches and notification deduplication policy.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::github::{CheckResult, CheckStatus, DiscoveryError};
use crate::source::{ExtensionUuid, Sha256Digest};
use crate::state::{Source, StateError};

/// A normal complete check needs three API requests. Keep the existing
/// 60-request checker budget and also bound the number of sources attempted.
const MAX_BATCH_SOURCES: usize = 20;

pub struct Batch {
    pub cursor: Option<ExtensionUuid>,
    pub results: Vec<(ExtensionUuid, Result<CheckResult, DiscoveryError>)>,
    pub skipped: usize,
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

const STATE_VERSION: u32 = 1;
const MAX_NOTIFIED: usize = 256;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Notified {
    uuid: ExtensionUuid,
    key: Sha256Digest,
}

/// Separate from source pins and transaction intents. Only successful
/// desktop deliveries are acknowledged. Errors and unchecked sources never
/// erase notification history.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackgroundState {
    version: u32,
    cursor: Option<ExtensionUuid>,
    notified: Vec<Notified>,
}

impl Default for BackgroundState {
    fn default() -> Self {
        Self {
            version: STATE_VERSION,
            cursor: None,
            notified: Vec::new(),
        }
    }
}

pub struct Notification {
    pub uuid: ExtensionUuid,
    pub tag: String,
    key: Sha256Digest,
}

impl BackgroundState {
    pub fn cursor(&self) -> Option<&ExtensionUuid> {
        self.cursor.as_ref()
    }

    pub(crate) fn validate(&self) -> Result<(), StateError> {
        if self.version != STATE_VERSION || self.notified.len() > MAX_NOTIFIED {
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
        Ok(())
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
            if result.status != CheckStatus::NewerTag {
                // A temporarily blocked or unavailable release must not
                // cause another notification when the same candidate returns.
                continue;
            }
            let (Some(tag), Some(asset)) = (&result.latest_tag, result.candidate_asset) else {
                return Err(StateError::Invalid(
                    "Background candidate has no exact identity",
                ));
            };
            // Include the accepted baseline and upstream identity, not the
            // installed fingerprint. Reusing a UUID must not inherit consent
            // or deduplication from an unrelated source or changed release.
            let bytes = serde_json::to_vec(&(
                &source.repository,
                &source.asset_name,
                &source.release_tag,
                source.accepted_asset,
                tag,
                asset,
            ))?;
            let key = Sha256Digest::from_bytes(Sha256::digest(bytes).into());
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
