//! Bounded read-only batch policy for periodic checks. No scheduling or
//! filesystem writes here; the caller persists the cursor and notifications.

use crate::github::{CheckResult, DiscoveryError};
use crate::source::ExtensionUuid;
use crate::state::Source;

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
