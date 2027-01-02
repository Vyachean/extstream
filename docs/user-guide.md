# User guide

Extstream is a command-line tool for managing **independently distributed, user-installed GNOME extensions** from public GitHub Releases. It does not replace the official GNOME catalog or the Extensions app. The examples below use a real independently distributed extension, Transcode App Search. Substitute the repository and UUID of the extension you want to manage. See [published releases](https://github.com/Vyachean/extstream/releases) and [compatibility evidence](compatibility.md) for version-specific availability and tested environments.

## 1. Install Extstream

Choose Homebrew or the [verified manual installation](../README.md#without-homebrew). The manual procedure supports an offline transfer and verifies the published archive before extraction.

On a supported Linux host with Homebrew:

```sh
brew tap vyachean/extstream https://github.com/Vyachean/extstream
brew install vyachean/extstream/extstream
extstream --version
extstream doctor
```

The available commands depend on the installed release. Check `extstream --version` and [GitHub Releases](https://github.com/Vyachean/extstream/releases) before following version-specific guidance. Current packages include guided installation, lifecycle commands, native pending delivery and the bundled GNOME companion; older releases may not. See [compatibility](compatibility.md) for tested GNOME, Linux, filesystem and architecture requirements. No root privileges are needed. The manual procedure uses a stable user-owned executable path and preserves the supplied notices. Do not run an unverified archive or upstream installer.

## 2. Install directly

For a fresh extension in a normal GNOME Wayland session:

The graphical path requires a reachable GNOME Shell 51 on the user bus. The offline path requires a local tty session with no Shell running; helper sessions from the systemd user manager are ignored unless logind reports them as graphical or tty sessions.

```sh
extstream install https://github.com/Vyachean/gnome-extension-transcode-searchapp
```

For a new extension, select notifications (`y`, recommended) or unattended delivery (`a`), then explicitly approve scheduling if offered. Enter or `n` declines. For an existing unmanaged extension associated with this registered UUID, Extstream first offers local keep/adopt without GitHub release requests; catalog and local host checks still apply. Adoption records the local fingerprint only and leaves provenance unverified and automatic delivery disabled. Choose `r` to verify the accepted release and continue to an informed confirmation before eligible replacement. Local provenance remains unverified until the verified release is applied and observed. A known lower numeric metadata version blocks guided replacement; unknown version order is not proof of an upgrade. Native queued delivery preserves the old tree until GNOME applies it and does not create a new rollback backup. A repeated URL install checks the recorded state first, reports pending deliveries without another download, offers a newer release with consent, or resumes a uniquely registered but uninstalled pin. `--dry-run` does not register, install, reconcile, or configure scheduling. When a candidate package is verified, the preview also displays exact repository, owner, release and asset IDs and SHA-256; ordinary guided installation displays the name, source, release, package and trust warning instead. After an error, follow the reported local outcome and recovery guidance. If installation succeeds but scheduling fails, fix the integration and use `extstream resume`. Declining scheduling does not undo installation. There is no automatic activation.

The examples below use `transcode-appsearch@vyachean.github.io`; use the UUID actually shown by `extstream list`, not a guessed identifier. An extension distributed through the official GNOME catalog is not eligible, even if the same project also has GitHub releases. The source needs a stable release with a compatible ZIP asset and SHA-256 digest.

## 3. Check and apply updates

For a routine manual update, run:

```sh
extstream update
```

This checks registered installations and delivers compatible verified updates. To review the operation without changing files, add `--dry-run`; add a UUID to target one source. To check release metadata only, use `extstream check [UUID]`. Manual update does not enable automatic delivery or scheduling. For an explicit foreground wait after a known GitHub quota deadline, add `--wait-for-quota` to `check` or `update`. The total wait is capped at one hour per invocation and keeps the same local request budget; unknown or later deadlines stop with the printed continuation. Source changes during the wait stop the resumed operation. For `update UUID` outside GNOME, the existing offline fallback remains available without this option; `--wait-for-quota` is rejected before mutation because that path cannot resume a quota-stopped batch. This option does not enable or alter scheduled checks.

Checks compare release metadata with accepted upstream baselines rather than installed files. A newer tag is a candidate, not proof of compatibility. The preview validates the proposed operation without writing extension files.

To deliver a compatible newer release from an already verified source in GNOME 51 Wayland, run:

```sh
extstream update transcode-appsearch@vyachean.github.io
```

An explicit update authorizes ordinary newer verified releases when the installed asset matches the accepted baseline. Adopted files, a rolled-back baseline that does not match the accepted asset, and interrupted delivery still require confirmation. Native delivery publishes a verified package to GNOME's pending directory without replacing the live tree. GNOME applies it at a later Shell startup; Extstream records the new installed identity only after observing the matching delivered files. Native ingestion is not transactional and creates no new rollback backup. The legacy UUID-based update remains available in an authorized offline console. If a check or preview refuses the operation, inspect with `doctor UUID`; do not force it.

If an exact delivery is still queued, `extstream update UUID` compares the latest stable release with the queued release and reports a newer candidate only when its stable numeric ordering, repository identity, selected asset and published digest are known. It does not download or replace the queue because Shell may already be consuming it. If Shell has applied the exact queued package, a real update reconciles the observed identity and continues to select the newest release in that same invocation. Dry run only reports the observed local status and leaves registry state unchanged.

If a historical accepted release or asset is unavailable, ordinary updates remain blocked. See [exceptional source re-trust](source-retrust.md) for the narrow explicit pin-only recovery workflow. It never installs or authorizes unattended updates.

## 4. Day-to-day update choices

Choose a per-source mode with `extstream mode UUID notify` (review and click an actionable notification) or `extstream mode UUID auto` (explicitly authorize unattended delivery from a verified installed baseline). To leave scheduling off, decline setup and run `extstream update` when you want to check and deliver manually. `extstream status` shows observed scheduling and recent outcomes; `pause` and `resume` control scheduling. Delivery queues files for GNOME; it does not activate or enable the extension. At a normal login, GNOME may ingest queued files; use GNOME's extension tools to enable it if desired.

For ongoing checks and notifications, see [background checks](background-checks.md).

## Troubleshooting

| Symptom | Safe next step |
| --- | --- |
| Network, quota or server error | Wait until the printed retry time/problem clears, then run the exact retry command printed by Extstream. For a multi-source check, use its `check --from UUID` continuation. |
| “registered only” | Registration accepts a source pin but does not install it. Use the exact-pin command Extstream prints for that UUID; a repository URL shared by multiple UUIDs cannot select a pin unambiguously. In a supported GNOME session, UUID installation uses the guided flow and offers local keep/adopt for existing user-owned files before GitHub release discovery. Otherwise, legacy UUID installation uses the authorized offline console. Offline authorization describes the required local session; it does not mean the operation is network-free, since catalog or source verification may still need network access. |
| “Already managed: UUID. Recorded verified release is current.” | This exact message means the recorded installation matches its current accepted verified release. Run `extstream check UUID` to review metadata; a newer tag is only a candidate. Other “already managed” or identity conflict errors are different conditions: stop and inspect `extstream doctor UUID`; do not treat them as an up-to-date result. |
| Files already exist but Extstream does not track them | Adoption requires prior source registration. For an unregistered extension, use the normal guided `extstream install URL` flow, which can offer keep-files adoption after validating the URL; for UUID-based adoption, first register with `extstream add URL`, then inspect `doctor UUID` and adopt only if you intend to track those files. Adoption records local identity and does not prove release provenance. |
| Update is pending | Do not submit another update. Let GNOME process it at a later ordinary Shell startup, then inspect `extstream list --details` or `doctor UUID`. |
| Scheduling failed after installation | The extension installation remains recorded separately from scheduling. Resolve the reported integration issue, inspect `extstream status`, then run `extstream resume` if you want scheduled checks. |
| Catalog, system or ownership conflict | Stop and use GNOME's official update mechanism for catalog extensions. For other conflicts, inspect `extstream doctor UUID`; do not move or delete conflicting files to force a retry. |
| Unsupported host/session, ZIP or checksum | Do not retry in a different/unsupported session or bypass verification. Check the documented [compatibility](compatibility.md) and publisher's stable release assets. |

The [CLI and state contract](cli-contract.md) has detailed diagnostic and recovery rules. It explains uncertain outcomes and when a retry is unsafe.

## Advanced operations

The following sections cover adoption, UUID-based installation, offline mutation, rollback, recovery and portable state. These are not part of the ordinary first-install/update sequence.

## 5. Adopt or install by UUID

First inspect the extension:

```sh
extstream doctor transcode-appsearch@vyachean.github.io
```

**Already installed:** explicitly adopt its current user-owned files while GNOME is running. Review the fingerprint and confirm.

```sh
extstream adopt transcode-appsearch@vyachean.github.io
```

Adoption changes the registry only. It does not prove that the local files came from the registered release, or that the installed version matches the accepted release baseline. After adoption, an explicit update can install the verified baseline even if `check` reports no release metadata changes.

**Registered source:** preview the exact pinned installation with the command shown by Extstream:

```sh
extstream install transcode-appsearch@vyachean.github.io --dry-run
```

In a supported GNOME session, UUID installation uses the guided flow. If existing files are present, it offers local keep/adopt before GitHub release discovery; replacement requires fresh remote verification and explicit confirmation. Outside GNOME, the legacy UUID installation path remains subject to the authorized offline-console procedure below. That offline gate is a session requirement, not a promise of network-free operation: catalog and source checks may still require network access. If the preview is acceptable, run:

```sh
extstream install transcode-appsearch@vyachean.github.io
```

Review the exact release and follow the confirmation prompt in the guided GNOME flow or authorized offline console. After logging into GNOME again, use the usual GNOME extension tools to enable the extension if desired.

## 6. Exceptional offline file operations

1. Preview the operation in GNOME. Close extension preferences and stop other programs that might change extension files.
2. Log out of GNOME completely (locking the screen or disabling one extension is not enough).
3. Switch to a local text console, for example Ctrl+Alt+F3, and log in as the same ordinary user. Use the same HOME and XDG paths. If Homebrew is not on PATH, use its stable absolute executable path (find it beforehand with `command -v extstream`).
4. Run the corresponding command without `--dry-run`. Review and explicitly confirm it. Never use sudo or pipe an automatic yes into a real file operation.
5. Wait for the operation to finish before returning to GNOME. Do not start a graphical login or allow another tool to change extension files during the transaction.

Extstream refuses unsafe or ambiguous sessions, paths and ownership; a successful preview does not authorize a future write. Read [host requirements and recovery](#offline-mutation-details) below if an operation is refused.

## 7. Roll back or recover

To restore the recorded previous tree after a successful replacement:

```sh
extstream rollback transcode-appsearch@vyachean.github.io --dry-run
```

Follow the offline procedure and repeat without `--dry-run` to apply it. A recorded previous tree must exist and be compatible. Rolling back files is not a backup or restoration of extension settings or extension-managed data.

If a transaction was interrupted, inspect it first:

```sh
extstream recover --dry-run
```

From the authorized offline console, `extstream recover` explicitly resumes a recognized transaction. Only an exact unapplied transaction reported as NotApplied may be abandoned using `extstream recover --abort`. Do not delete journals, unknown files or backups. Read the detailed [recovery rules](#offline-mutation-details) before moving retained staging or backups.

For interrupted native delivery, inspect `extstream doctor UUID`. A prepared package can be reviewed and resumed with `extstream update UUID`. If the package is no longer wanted or delivery failed before replacing the original tree, log out of GNOME and run `extstream recover-delivery UUID --abort` from the authorized local console. This clears only an exact unapplied record, revokes unattended delivery and invalidates its notification action. It requires the original installed fingerprint, an absent native pending entry, and an absent or exact staged candidate. Preserve any retained staging and move it intact outside scan and workspace directories before retrying. If GNOME has removed or partially changed the old tree, preserve the files and record for manual inspection; do not edit registry JSON. This is not a rollback of GNOME ingestion.

## 8. Notifications, portable configuration and removal

Run `extstream status` to inspect local scheduling and recorded check outcomes; `extstream setup` installs or refreshes the bundled GNOME companion from the verified package, then explicitly enables or resumes scheduling in GNOME 51 Wayland; `extstream resume` configures scheduling only. Use `extstream mode UUID notify` or `extstream mode UUID auto` to select how a source is updated. Automatic delivery requires a verified installed baseline and explicit authorization; imported or legacy registrations are not automatically authorized. See the [background notifications guide](background-checks.md) for status, pause, resume and removal.

Export a source-only list to a new file, or verify and import a previously exported list:

```sh
(set -C; extstream export > sources.json)
extstream import sources.json
```

Import does not install or adopt files, and export is not a backup of installed files, settings or previous trees.

Stop tracking a registered source with:

```sh
extstream remove transcode-appsearch@vyachean.github.io
```

This does not uninstall the extension. If a previous tree is recorded, removal refuses until the backup is handled explicitly as described below.

## 9. Upgrade or remove Extstream itself

Before upgrading, stop other Extstream processes and any enabled timer/service, resolve pending recovery with the current version, and save a private registry backup or a source export as described in the [CLI and state contract](cli-contract.md). Do not downgrade to the read-only preview after creating mutation-capable state.

```sh
brew update
brew upgrade vyachean/extstream/extstream
extstream --version
extstream list
extstream doctor
```

If you installed the GNOME companion with `extstream setup`, the setup-owned login hook refreshes a recognized companion from the verified local package after a package upgrade. Existing active timers also attempt the local refresh before source checks. This requires a private trusted installation: Extstream refuses group or world-writable prefixes, keg directories, launchers and other path components. Some Linuxbrew prefixes may be group-writable; package installation and upgrade checks do not establish that such a prefix is trusted for companion refresh. The refresh never contacts GitHub, installs an absent companion, changes extension settings or activation, or enables/resumes scheduling. A dormant legacy install with no active timer can run `extstream refresh-companion` once from a GNOME 51 session to establish the hook without changing timer state; later ordinary logins refresh it. Modified or mismatched companion files are preserved and reported. GNOME applies refreshed files after a later ordinary Shell restart or login; Extstream does not force a reload. A trust refusal requires resolving the installation permissions or path before retrying.

Re-enable your optional timer only if it was previously enabled. For a manual upgrade, use the [verified manual procedure](../README.md#without-homebrew) with `operation=upgrade` and `recovery_confirmed=yes` only after stopping work and resolving pending recovery. Choose an already published release; the README's pinned version marker may be ahead of publication. To remove Extstream itself, first run `extstream unsetup` using a binary that supports it; for older binaries follow the version-specific [background checks guide](background-checks.md). Resolve any reported conflicts or pending recovery before removing the executable. For Homebrew, use `brew uninstall vyachean/extstream/extstream`; for manual installation, remove the exact installed executable and supplied notices after checking their paths. The source registry, installed extensions, settings and retained backups are not automatically deleted.

## Command details and troubleshooting

### Tracking and verification details

To register a source without installing or adopting files, run `extstream add URL` and review the repository, selected ZIP, UUID, release and trust warning before confirming. Extstream detects the GNOME major version; use `extstream add URL 51` when an explicit version is needed. `extstream list --details` shows the resulting pin. Registration is an advanced source-tracking operation and is not needed for ordinary guided URL installation.

Omit the GNOME major to detect it from a running stable GNOME Shell; otherwise enter it interactively. Add discovers the latest stable release, asks for a ZIP selection if ambiguous, checks the archive and shows the actual UUID and digest before explicit confirmation. Registration also checks the official GNOME catalog by exact UUID and refuses listed UUIDs or uncertain responses. The local registry lives in `$XDG_STATE_HOME/extstream/state.json` (default `~/.local/state/extstream/state.json`). Registration records an accepted source and release baseline, not installed state. Remove only forgets the source. No GNOME files or settings are changed. Checks use exact asset names and pinned repository/owner IDs. The v0.1.0 preview does not install extensions. Version 1.0 supports explicit local adoption with `extstream adopt <UUID>` after registration. It records a local fingerprint, not proof of release provenance, and changes no extension files or settings. It refuses observed catalog, system and pending-update conflicts.

`check [UUID]` compares GitHub's selected latest stable release with the accepted source baseline, not the installed version. Numeric tags with matching prefix and component count (one to three components) are ordered numerically; all other formats require review. Same-release changes, missing digests, ambiguous assets and repository changes are reported separately. A newer tag is only a candidate, not a verified or necessarily compatible package. Checks make no state changes or archive downloads, stop on quota exhaustion, HTTP 403, network errors or server failures, and have a 60-request per-run budget. Use a specific UUID to check one source. Multi-source checks are ordered by UUID; when a shared error or the request budget stops a check, use the printed `extstream check --from UUID` command after resolving the error or waiting for the quota to reset. The starting UUID is inclusive, even if that source was removed; this does not retry earlier individual failures. No check cursor is stored. GitHub Latest is not a complete release history.

If GitHub throttles a request or the observed quota cannot cover the required phase, Extstream reports the distinction and an estimated wait when the deadline is known. Foreground commands also show the earliest suggested retry in local time (including the UTC offset; an explicit Unix timestamp fallback is used if the host date formatter is unavailable). This is not a guarantee of available quota at that time. Local request-budget exhaustion does not imply server throttling. Retry the indicated operation only after the relevant problem clears; preserve any recorded pending delivery or transaction and inspect it first.

Public sources work without an account or token. GitHub's anonymous quota is shared by IP address. When `EXTSTREAM_GITHUB_TOKEN` is absent, each network-using process checks once for an existing `gh` authentication on `github.com` using a noninteractive, no-refresh command. The token stays in memory for that process and is used only for `api.github.com`; it is never saved, displayed, or sent to the release CDN or GNOME catalog. Missing `gh`, unavailable authentication, malformed output, or timeout falls back to anonymous requests. An explicit environment token takes precedence; invalid explicit tokens fail rather than silently falling back. `check` reports the effective mode without identity or token. Local-only commands do not invoke `gh`. Disable optional reuse with `EXTSTREAM_GITHUB_CLI=0`; normal anonymous use remains supported. The per-run request safety budgets remain in force when authenticated.

For a primary anonymous quota exhaustion, the safe recovery option is to install GitHub CLI, run `gh auth login --hostname github.com`, then retry the same Extstream operation. Setup does not launch a browser, log in, or ask for credentials. Authenticated quota can also be exhausted, and GitHub secondary throttling still requires waiting; do not repeatedly retry either condition. A scheduled systemd user service only finds `gh` if its PATH includes the executable. It may also lack the desktop session's keyring environment; in that case authentication lookup fails closed to anonymous operation. Extstream does not inspect or change the keyring. Set `EXTSTREAM_GITHUB_CLI=0` in a user service drop-in to disable lookup there.

The experimental `verify-release` command takes the repository URL, numeric repository/owner/release/asset IDs, expected SHA-256, UUID and GNOME major (see `--help`). It downloads and validates the selected asset in memory; it does not save or install it. IDs and digest must be explicitly selected from trusted source information, not guessed.

### Portable source configuration

Export the registered source pins to a new file (shell redirection writes the destination; do not use an existing file or the registry itself):

```sh
(set -C; extstream export > sources.json)
extstream import sources.json 51
```

The portable JSON format is separately versioned and contains no installed paths, local fingerprints, backup identity, credentials, settings, transaction state, or notification history. The file is an untrusted source proposal. Import validates exact repository/owner/release/asset identity, the downloaded archive's SHA-256, UUID, target GNOME version and catalog absence before explicit confirmation; exact identities are rechecked after consent. No source is installed or adopted. Existing identical pins are skipped without altering local state; conflicts abort the whole import. The registry is updated once under its existing lock, only if the reviewed snapshot is unchanged and no transaction is pending. Input is limited to a regular JSON file of 256 KiB and at most 256 sources (the combined registry limits also apply). Omit the GNOME major to detect it or enter it interactively. Each atomic import permits at most 16 new sources (at most 512 MiB of successful archive downloads); existing identical sources do not count. Initial verification and post-confirmation rechecks each have a five-minute monotonic time budget, checked between sources, not a hard interruption deadline for an in-flight request or package validation. Larger imports must select individual UUIDs. Imports may need a read-only GitHub token due to shared API quotas. To import one source without editing the original file, use `extstream import sources.json 51 --uuid extension@example.org`. The whole file must still be structurally valid; only the selected source is checked for conflicts and verified online. Failed verification or quota exhaustion aborts the selected import without registering any of its new sources; repeat later or import smaller subsets one UUID at a time. Importing a historical pin that is no longer available or compatible fails instead of silently selecting a different release.

### Background check

`extstream background-check` processes up to ten due sources within a 30-request API budget, tries to preserve six requests of observed shared quota, and uses a 24-hour per-source interval by default. It reconciles recorded deliveries, skips sources with unresolved native delivery, and rotates the cursor for fairness. In notify mode, a verified installed baseline can receive an actionable desktop notification; its exact candidate is revalidated when clicked. Other sources receive informational notices. In auto mode, an explicitly authorized verified baseline may receive a compatible stable package without another prompt. Both paths retain verification, ownership and host checks. No operation activates extensions or modifies their settings. Background state and its lock remain private and separate from the registry. Failed notification delivery can be retried; acknowledgement does not establish that the user saw the notification. See [background checks](background-checks.md).

### Inspect GNOME without modifying extensions

```sh
extstream doctor
extstream doctor extension@example.org
```

The first command reports the running GNOME version and UUIDs reported by Shell. The second checks the UUID's user/system paths, installed metadata, pending update paths, live state and official catalog status. The host must provide systemd's `/usr/bin/busctl` with JSON support for live diagnostics. Missing session or failed requests are reported as unknown, not absent. XDG paths are resolved from the current process environment, which may differ from the running Shell. On-disk version, Shell-reported version and live state are separate observations; a successful diagnostic does not certify that mutation is safe. The output is diagnostic only, not a mutation safety gate. No extension or tracking data is changed.

### Offline mutation details

The legacy offline path supports:

```sh
extstream install extension@example.org --dry-run
extstream update extension@example.org --dry-run
extstream rollback extension@example.org --dry-run
extstream recover --dry-run
```

A preview of installation/update/rollback never grants permission to write. For the legacy offline path, log out of GNOME completely, close extension preferences and switch to a local text console (for example Ctrl+Alt+F3). Log in as the same non-root user, run the corresponding command without `--dry-run`, review the exact release or fingerprint, and confirm. The host must have systemd/logind, the normal user and system buses, matching HOME/XDG environment, GNOME Shell, and the host schema compiler and prlimit when needed. Offline authorization refuses graphical sessions, unrelated same-user GJS processes, ambiguous paths and unknown observations. Do not start another graphical login or modify extension files during a transaction. Extstream cannot prevent concurrent external writers or logins.

A recorded previous tree is retained for rollback. Rollback checks the current GNOME major and does not change the accepted upstream baseline. A known catalog listing blocks rollback. If remote catalog status cannot be established, explicit rollback of the exact recorded local trees is permitted with a warning; all local ownership, session, path and fingerprint checks still apply. Install, update and adoption require a successful catalog absence check. Identical updates refresh the verified record without exchanging either installed or previous files. No command enables or disables extensions or modifies their settings. Log in again to load the files.

If interrupted, inspect `extstream recover --dry-run` and use `extstream recover` from the local console to explicitly resume. If recovery reports NotApplied and you no longer want or cannot safely apply the operation, use `extstream recover --abort` from an authorized offline local console. After explicit consent and exact local identity checks under the registry lock, it clears only the journal without network access or target GNOME compatibility checks. Installed files, previous trees and registry pins are unchanged. Stop other Extstream operations, inspect and move any preserved staging directory intact outside all scan roots and managed workspace before retrying. An unrelated system extension or official pending update of the same UUID does not prevent inspecting or abandoning a proven NotApplied transaction; it still blocks resuming or replacing files. Applied transactions and conflicts in the recorded registry, managed trees or trusted layout cannot be abandoned. Unknown fingerprints stop recovery; preserve all files and the journal. If the live replacement is already recognized, completing registry/backup bookkeeping does not require network access. Resuming a not-yet-applied replacement requires current catalog and source identity checks. If a superseded staging tree was partially deleted, preserve it and inspect the recorded live and previous fingerprints. Only if both exact recorded final identities and the committed registry are established, move the unknown superseded candidate intact to a separate safe location outside all scan roots and workspace, then inspect recovery again. It must report Finish before you approve completion. Otherwise preserve all trees and seek assistance; do not delete or edit the journal to force recovery. If there is no journal but a nonempty staging directory remains, inspect and move that directory intact outside GNOME scan roots and managed workspace before retrying. Do not edit state JSON or delete unknown files. The backup and staging locations are under the checked XDG data home at `extstream/UUID/previous` and `extstream/UUID/staging`. The registry is separate under XDG state home. To stop tracking when a backup is recorded, move it intact to a safe location, then use `extstream remove UUID --backup-moved`; installed files and competing official or system extensions are not changed. Older adoption records with a different logical path may require explicit review/re-adoption.

See [CLI and state contract](cli-contract.md) for complete command semantics, [security](../SECURITY.md) for trust boundaries and [compatibility](compatibility.md) for tested environments. A matching package digest does not establish publisher authenticity or safe extension behavior. Extension code runs with your user privileges.

## Native ingestion failure

GNOME owns pending-package ingestion and may delete the old tree before moving the new one. Extstream does not retain a new rollback copy for native delivery. A missing queue alone is not proof of application: the installed tree must match the verified delivered contents. If `doctor UUID` reports a prepared delivery, a normal manual update can resume only an exact prepared package with fresh consent. If the old installed tree is still exact and no pending queue exists, exceptional offline `recover-delivery UUID --abort` may clear the record after confirmation, preserving all files and revoking automatic permission. If the installed tree is missing, partial, changed, or the pending tree conflicts, neither ordinary update nor abandonment overwrites or deletes it. Preserve every installed/pending/staged tree and the registry, stop periodic checks, and inspect the conflict; do not remove records or force-reinstall over uncertain files. There is currently no supported automatic repair of an ambiguous native ingestion. A separately reviewed explicit recovery procedure is needed if the complete approved tree cannot be recovered. A legacy recorded backup is not silently discarded or automatically restored. No forced restart or routine TTY is introduced.

The registered GNOME fixture models missing and partial on-disk ingestion outcomes and then restores exact synthetic trees for the existing actual successful startup-ingestion test. These fault states are injected by the test, not evidence that a particular failure was reproduced inside GNOME's mover. CI must confirm preservation/refusal and successful normal ingestion; physical power loss and actual GNOME move interruption remain unverified.

A retained legacy backup may have exactly the same file fingerprint as a later verified native delivery. Its independent identity and files are retained; no-op rollback is refused rather than exchanging identical trees. Subsequent offline replacement may retain an identical previous tree and discard only a redundant staged copy after committing the new registry identity.
