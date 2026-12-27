# Periodic updates and notifications

This guide describes the 1.1 series background-check and notification behavior. Version 1.0.0 supports read-only periodic checks; use the [v1.0.0 documentation](https://github.com/Vyachean/extstream/tree/v1.0.0) for that older workflow. See [published releases](https://github.com/Vyachean/extstream/releases) for availability by version.

## Enable

Graphical URL installation offers to configure or resume periodic checks and notifications if needed. Decline to leave scheduling unchanged. If it reports a setup error, resolve the issue before enabling scheduling explicitly:

```sh
extstream setup
extstream mode extension@example.org notify
```

Use the UUID printed by `extstream list`. In `notify` mode, click **Update** on an actionable notification to approve that candidate. In `auto` mode, grant explicit per-source permission with `extstream mode UUID auto`. A verified installed baseline is required for unattended delivery or an actionable notification. Enabling auto is refused until the recorded installed asset matches the accepted release; adopted or rolled-back files need a manually verified update first. Older explicit auto permissions remain readable but are reported as blocked while that baseline is unverified, and can always be revoked with `mode UUID notify`. Sending or dismissing a notification alone does not update files. Neither mode activates extensions or changes their settings.

Setup requires GNOME 51 Wayland, the normal systemd user manager and user bus, trusted non-overlapping XDG paths, a matching manager configuration root and unit search path, and the host GJS, systemctl and D-Bus tools. Native delivery also requires GNOME installation policy to allow updates and an available GNOME Extensions or Extension Manager desktop entry. Use a stable executable path on PATH (not a versioned Homebrew Cellar path); generated command paths cannot contain spaces or escapes. The recorded absolute launcher also works when invoked by systemd with a different PATH, provided it resolves to the running executable. Setup preserves unknown files and drop-ins. An explicit `extstream setup` first installs or refreshes the bundled GNOME companion from the verified package beside the running executable, then enables or resumes the timer; `extstream resume` changes only scheduling and never touches the companion. After setup, the user-owned GNOME login hook refreshes a recognized companion from the verified current local package after an upgrade. Existing active timers also attempt this local refresh before source checks. A dormant legacy install can run `extstream refresh-companion` once to establish the hook without changing timer state. Repeated migration preserves an existing pause.

Background credential selection is covered by deterministic local Rust tests for missing `gh`, an unauthenticated/nonzero `gh`, closed stdin with prompting disabled, anonymous fallback and recovery after a token becomes available. The remaining host-dependent limitation is access to a real user's systemd manager and keyring-backed GitHub CLI login from the user service; this behavior is not established by the local tests. Follow-up runtime validation is tracked with sibling issue [#133](https://github.com/Vyachean/extstream/issues/133).

## Upgrade existing integration

After upgrading the executable from v1.0.0, existing integration is refreshed automatically during the next background check or normal graphical update, including when no newer release is available. It replaces only the exact published legacy service (with the current stable executable path), accepts the exact unchanged timer, and installs missing notification files. It never enables or starts a timer, even if the timer file had to be created. Existing enabled/active states, custom drop-ins, source pins, local permissions and extension files are preserved; old read-only registration is not automatic delivery consent. If no local timer or service exists, automatic migration does not create scheduling. Read-only commands and dry runs do not migrate.

A customized service, timer or notification file is a conflict, not permission to overwrite it. The CLI reports a warning and preserves it; manual delivery remains independent of scheduling. Inspect the reported path, preserve your changes, and move the customization to a drop-in or reconcile it manually before retrying. Exact known older templates must be added to the migration policy before changing shipped templates in a future release. Setup publishes files individually; if interrupted, a later normal operation can complete recognized missing files and reload stale registration. Current integration is not reloaded on every check. Use ordinary `extstream setup` only when you intend to enable/resume scheduling.

## Status, pause and resume

```sh
extstream status
extstream pause
extstream resume
```

Status is read-only and shows observed scheduling and recorded check outcomes. Pausing stops future timer invocations; a busy background operation can require retrying after it finishes. It does not stop an active delivery, cancel a package already delivered to GNOME or revoke per-source authorization. To revoke automatic delivery, use `extstream mode UUID notify`. Manual `extstream update` remains independent of the timer. Do not start competing extension-file operations during delivery.

The timer evaluates due sources after user-manager startup and at approximately 30-minute intervals plus jitter. A source is normally checked every 24 hours, or after its accepted pin or verified-installation eligibility changes. Previously recorded notification/check keys may be refreshed once after upgrading; old actions cannot authorize a different candidate. The existing oneshot service has a 25-minute ceiling, and a run attempts up to ten sources within a 30-request local API-call budget while preserving a six-request reserve against observed GitHub primary quota. The local budget is independent of GitHub's anonymous or authenticated primary quota and secondary throttling. There is no resident daemon, wake-up from suspend or root requirement. The desired interval is not a guarantee for a large registry, an unavailable network or exhausted quota. To change the interval, use a systemd user-service drop-in with a stable absolute executable path:

```ini
[Service]
ExecStart=
ExecStart=/home/linuxbrew/.linuxbrew/bin/extstream background-check --interval-hours 336
```

Failures use bounded retries; the scheduler rotates its cursor and deduplicates candidates. Native pending delivery is reconciled separately from update discovery. Unknown, changed or partially ingested files block further delivery to that UUID. A desktop acknowledgement is not proof the notification was read. An interruption can cause a repeated notice, but an old action cannot authorize a different candidate.

## Reset and remove

Pause scheduling and wait for existing work to finish before `extstream background-reset`. This clears recognized history, cursors and notification actions, not source pins or permissions.

```sh
extstream unsetup
```

Unsetup pauses the recognized timer, refuses a busy service/handler or unknown competing integration, and removes only exact recognized integration files. It then removes the recognized GNOME companion; that removal does not need the package. Custom drop-ins, directories, extension files, settings, source pins and pending records remain. GNOME Shell applies a removed companion at its next ordinary restart or login. If removal stops partway, review the reported error and retry only after resolving it. Do not delete registry, locks, pending packages or unknown configuration. Use `journalctl --user -u extstream-check.service` for additional diagnosis. Never put a broad GitHub token in unit files or logs.

Persistent problems are reported after at least six hours and two observations for a source or three observations for a shared connection/quota problem. Guidance identifies anonymous primary quota (shared by IP, with optional GitHub CLI login), authenticated primary quota (wait for reset), and local request-budget exhaustion (ordinary timer spacing; no quota recovery action). Secondary throttling guidance says to wait because authentication does not bypass it. Local request-budget exhaustion alone does not raise an alert. After login, a previously persisted anonymous primary-quota delay is cleared so the next scheduled check can use the authenticated quota; other backoffs, including secondary throttling, remain in force. An acknowledged episode is not repeatedly announced; changed problems and observed recovery reset it. Names in update notifications come from bounded local display metadata and fall back to UUID.

Pending packages are normal and do not fail a background check. A reconciliation error (including an interrupted prepared delivery or conflicting/missing installed files) makes the oneshot report failure even when no network checks are due. The independent cursor still rotates; an aggregate desktop warning is deduplicated by exact delivery record until a successful observation or changed record. A failed notification is retried on a later bounded batch. Inspect the journal and `extstream doctor UUID`; do not overwrite unknown files.

A successful metadata fetch may still report a blocked or review-required source. The scheduler retains the normal configured interval for these outcomes, separate from transient failures and queued native deliveries. New background observations include an optional last-outcome field; existing history without that field remains readable (unknown outcome). A known transient failure during notification action discovery or pre-publication verification/registry locking consumes the failed token and allows a fresh candidate notification after bounded backoff. Unknown or potentially durable failures are not automatically re-offered by this path. Failure to acquire the background lock itself cannot safely change its history; inspect the existing notification and status before retrying. An older binary may reject new background history fields; do not downgrade in place without reviewing the state contract.
