//! On-demand notification action authorization and retry policy.

use std::ffi::OsStr;

use extstream::source::{ExtensionUuid, Sha256Digest};
use extstream::state::{BackgroundSession, Registry, StateError};
use extstream::{background, github};

use super::{parse, unix_now};

// Only typed transient errors from the pre-publication phases qualify
// for a re-offer. In particular, a durability or unknown I/O failure
// cannot establish that publication did not occur.
fn reoffer_after_transient(
    session: &BackgroundSession<'_>,
    state: &mut background::BackgroundState,
    uuid: &ExtensionUuid,
    error: &(dyn std::error::Error + 'static),
    retry_at: Option<u64>,
) -> Result<(), Box<dyn std::error::Error>> {
    if error
        .downcast_ref::<github::DiscoveryError>()
        .is_some_and(github::DiscoveryError::retryable)
        || matches!(error.downcast_ref::<StateError>(), Some(StateError::Busy))
    {
        state.retry_action(uuid, unix_now()?, retry_at);
        session.save(state)?;
    }
    Ok(())
}

/// Called by the on-demand desktop action handler, never by a timer.
pub(super) fn notification_update(token: &OsStr) -> Result<(), Box<dyn std::error::Error>> {
    let token: Sha256Digest = parse(token).ok_or("Invalid notification action")?;
    let registry = Registry::open_default_write()?;
    let session = registry.background()?;
    let mut state = session.load()?;
    let action = state
        .action(token)
        .cloned()
        .ok_or("Expired notification action")?;
    let source = registry
        .list()?
        .into_iter()
        .find(|source| source.uuid == action.uuid)
        .ok_or("Notification source removed")?;
    if registry.automatic_updates(&source.uuid)?
        || registry.pending_delivery(&source.uuid)?.is_some()
    {
        return Err("Notification is no longer applicable".into());
    }
    let mut checker = github::Checker::background();
    let result = match checker.check(&source) {
        Ok(result) => result,
        Err(error) => {
            reoffer_after_transient(
                &session,
                &mut state,
                &source.uuid,
                &error,
                checker.retry_at(),
            )?;
            return Err(error.into());
        }
    };
    if !action.matches(&source, &result)? {
        state.revoke_action(&source.uuid);
        session.save(&state)?;
        return Err("Notification is stale; check for a new update".into());
    }
    if let Err(error) =
        super::update::notification_candidate(&registry, &source, &result, &mut checker)
    {
        reoffer_after_transient(
            &session,
            &mut state,
            &source.uuid,
            error.as_ref(),
            checker.retry_at(),
        )?;
        return Err(error);
    }
    state.revoke_action(&source.uuid);
    session.save(&state)?;
    Ok(())
}
