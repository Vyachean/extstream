# Companion GNOME Shell extension design

Status: production notification polling passed the isolated Fedora 45 GNOME 51 VM fixture on commit `bd2e4d1` (all ten CI jobs and six release preparation jobs passed). The native log showed the production companion baseline at v1 with `hasUpdate=false`, one real native notification across disable/re-enable, and ordinary Shell startup at v2 with no pending tree and `hasUpdate=false`; the original #157 native experiment remained intact. This is automated VM evidence, not physical host acceptance. The companion is not released or installed for users.

## Responsibilities and boundary

The Rust `extstream` CLI remains the only component that owns source state and performs trust decisions, source/catalog checks, release discovery, digest verification, archive validation, download, delivery, reconciliation and registry changes. It remains synchronous and does not gain a resident service.

The companion has exactly two responsibilities:

1. Read the CLI's pending-delivery view and call GNOME Shell's `notifyExtensionUpdate(uuid)` for each verified delivery awaiting native ingestion. This sets GNOME's native update indication; it does not install, enable, activate or restart an extension. GNOME applies queued delivery at a later supported Shell startup. In the test-only #126/#127 fixture, `GetExtensionInfo` reported `hasUpdate=true` and a state value of 1; that observation is fixture evidence, not a promised numeric state contract.
2. Present preferences for adding, listing and removing tracked sources. All changes run fixed `extstream` command paths with an argv array and no shell. The companion never reads, writes or watches registry/state files directly.

The Shell process already has the API needed to publish the native update indication; duplicating release and verification logic in JavaScript would cross the trust boundary and is prohibited.

## CLI interface and change detection

Add these stable machine-readable read commands. They emit one JSON object to stdout, one JSON document per invocation, and no human progress text on stdout. Errors remain nonzero and use the existing human CLI error text on stderr so the preferences window can show the same message. JSON format versioning is explicit; unknown major versions or malformed output are errors.

`extstream sources --json` returns the registry-backed source view:

```json
{
  "format": "extstream-companion-sources",
  "version": 1,
  "sources": [
    {
      "uuid": "example@example.org",
      "url": "https://github.com/owner/repository",
      "mode": "notify",
      "installed_version": "1",
      "available_version": null,
      "state": "installed"
    }
  ]
}
```

Sources are ordered by UUID. `mode` is `notify` or `auto`; version fields are nullable strings because upstream version labels are opaque. `state` is one of `installed`, `registered`, `pending`, `conflict`, or `unknown`. State describes local observations and must not be treated as authorization. `available_version` is populated only from a recorded, verified candidate, never by a preferences-triggered network lookup.

The version-1 read commands are implemented by the real CLI dispatch. Both read one validated registry snapshot, perform filesystem-only observations, emit one compact JSON object, and fail with a nonzero exit and stderr diagnostic if the registry changes, a transaction is unresolved, a trusted path cannot be established, a competing system/pending tree exists, or an observation/output budget is exceeded. They never create the registry directory. Output is capped at 256 KiB and tree observation has a 30-second total budget; a limit is an error, never a truncated successful response.

For `sources --json`, `installed_version` is the opaque accepted release tag only when the observed installed fingerprint is linked to that exact accepted asset. It is `null` for adopted files, a rollback/unmatched asset, or an unverified observation. An exact fully applied target tree is reported as `installed` with that delivery's target tag even before persisted reconciliation advances the registry pin. `available_version` is non-null only for a recorded delivery classified exactly as `Pending`, with the original installed fingerprint intact and the staged tree absent. `registered` means no recorded install and an absent or unmanaged local directory. `conflict` covers changed, missing recorded, path-mismatched, prepared, or otherwise conflicting ownership/delivery observations. `unknown` is reserved for a safe but uninspectable observation; no unknown observation grants a pending entry. A recorded registry row alone never creates an authoritative pending entry.

`extstream pending --json` returns only verified native deliveries not yet confirmed installed:

```json
{
  "format": "extstream-companion-pending",
  "version": 1,
  "pending": [
    { "uuid": "example@example.org", "version": "2" }
  ]
}
```

Entries are ordered by UUID. Empty state is represented by an empty array. This command is read-only and must use the same durable pending-delivery records that the CLI reconciles; a candidate update without a verified staged delivery is not pending.

Existing operations are `install URL --dry-run`, `install URL`, `install URL --preview-json`, `install URL --apply-json <notify|auto>`, `add URL` (register only), `remove UUID` (stop tracking; keep extension files), `setup`, and `unsetup`. The preview command is read-only and returns one JSON object with format `extstream-companion-install-preview`, version 1, on stdout. It is capped at 256 KiB; errors are nonzero on stderr with empty stdout. Its fields are canonical `repository_url`, `repository_id`, `owner_id`, `uuid`, `display_name`, opaque `release_tag`, `release_id`, exact `asset_name`, `asset_id`, `digest`, `gnome_major`, `registered_only`, nullable `existing_mode`, and `available_modes` (`notify` and `auto`). GitHub numeric IDs are decimal strings to preserve exact values in JavaScript. It requires a graphical supported GNOME session, verifies the exact downloaded ZIP and digest, and rejects unresolved intent, conflicting or existing local state, ambiguous ZIPs and candidate UUID collisions. An unknown repository must have exactly one supported ZIP; multiple candidates fail with guidance to use the interactive CLI. A registered-only repository resumes its accepted pin instead of checking latest. It does not create state, lock, workspace or staging paths, and does not authorize a later write.

For apply, send the complete unmodified preview object on stdin to `extstream install <GITHUB_URL> --apply-json <notify|auto>` (for example, `extstream install https://github.com/owner/repository --apply-json notify < preview.json`). The input must be one JSON object, at most 256 KiB, with exactly the version-1 preview fields and types; unknown or duplicate fields, trailing data and invalid identifiers are rejected. The command re-prepares and compares every preview field, including URL, mode and registered-only state, before opening the write registry. A changed identity or unsafe local state fails for a new preview; there is no fallback to a changed latest release. The explicit mode argument authorizes only that exact candidate. Success emits one `extstream-companion-install-result` version-1 JSON object containing `uuid`, `installed_tag` and actual `mode`, with no progress text on stdout:

```json
{"format":"extstream-companion-install-result","version":1,"uuid":"example@example.org","installed_tag":"v1","mode":"notify"}
```

A mode-finalization failure is reported as a partial installation on stderr with a nonzero status and no success JSON. The command never activates the extension or enables scheduled checks.

Source actions use typed commands rather than a generic interface: `extstream source-action UUID <notify|auto|remove> --preview-json` returns one read-only JSON object with format `extstream-companion-source-action-preview`, version 1, containing exactly `uuid`, `action`, canonical `repository_url`, decimal `repository_id`, `owner_id`, `release_tag`, `release_id`, `asset_id`, `digest`, `current_mode`, booleans `verified_baseline`, `pending` and `has_previous`, string array `restrictions`, string `warning` and opaque `state_binding`. Apply sends that complete preview object unmodified on stdin to `extstream source-action UUID <action> --apply-json`. The CLI rejects unknown or duplicate fields, a UUID or action that differs from the command, and any state that no longer matches the reviewed binding. Success emits exactly `format`, `version`, `uuid` and `action` as `extstream-companion-source-action-result` version 1. `notify` revokes automatic permission and does not change pending or installed content. `auto` requires a verified baseline and no pending delivery. `remove` stops tracking only and keeps installed extension files and settings; it is refused while a pending delivery or recorded previous tree exists.

The Shell companion reads `pending --json` and cross-checks each UUID/version against `sources --json` before calling GNOME's native `notifyExtensionUpdate(uuid)`. It polls immediately and every 60 seconds, serializes reads, and uses Shell's native `hasUpdate` flag as the authoritative deduplication state. Disable cancels the subprocess, removes its timer and any owned idle source, and ignores stale completions; a re-enable starts an immediate poll once the cancelled invocation unwinds. Preferences reads immediately and every 30 seconds, permits only one read at a time, preserves its last complete rows on errors, and cancels and removes its timer when the window closes. Neither process accesses state files.

## Location, runtime and packaging

Place source under `companion/` in this repository. Implement it as a GNOME Shell 51 ES module extension, with preferences using GTK 4 and libadwaita (Adw). It is an optional user-installed companion; the CLI remains usable without it. The extension subprocess must resolve an approved executable path and invoke it using argv, never a shell command string.

`extstream setup` installs or updates the companion from a versioned package bundled with the matching CLI distribution. It must verify the bundled package identity/integrity before installation and use a safe user-owned GNOME extension destination. `extstream unsetup` removes the recognized companion installation while preserving unrelated files and all tracked extension data. Setup/update must refuse a conflicting or unrecognized destination rather than overwrite it. The companion does not install itself or update its own files.

The CLI and companion share the exact same release version. One repository version source drives the CLI version, companion metadata version, bundled package name and archive contents; CI fails if any rendered version differs. Release archives include the companion package plus its notice/license material. The Homebrew formula installs the bundled package alongside the CLI in its versioned package data location so `extstream setup` can install it without network access. Formula packaging and native archives must contain the same package bytes for a given release.

The offline bundle renderer `scripts/companion_bundle.py` is an implemented packaging prerequisite, not a shipped package. It renders a deterministic `companion.zip` from exactly `companion/{metadata.json,extension.js,prefs.js,client.js,poll.js,config.js}` and the project `LICENSE`, uses `Cargo.toml` as the only version source with bounded MAJOR.MINOR.PATCH values and GNOME numeric encoding, keeps `config.js` as the null placeholder, and validates a candidate by exact byte comparison with a fresh render. It makes no network request and does not run GNOME. Candidate native archives carry the exact bundle as `companion.zip` beside the binary and notices, and the candidate Homebrew formula installs it into the keg at `share/extstream/companion.zip`. Published archives through 1.3.1 predate it. For a release after 1.3.1, the manual installer stores the verified member as `$HOME/.local/share/extstream-package/companion-$version.zip`; the Homebrew keg is the canonical package location. Setup does not yet install this bundle, no native GNOME fixture covers it, and the setup stage must verify the package against the compiled source authority rather than trust any adjacent checksum or copy.

## Preferences behavior

The source list shows UUID, source URL, mode, installed version, available version, and state from `sources --json`. It refreshes from the CLI and does not imply that a version comparison or source trust decision happened in the UI.

The preferences add flow accepts a copied GitHub repository URL, normalizes surrounding whitespace, case and one trailing slash, then runs `install URL --preview-json`. It displays the returned repository and owner IDs, extension identity, exact release and asset, published SHA-256, GNOME major and existing registration mode. The user must explicitly choose notification or automatic delivery and confirm. Apply receives the exact immutable preview object returned by the client; URL edits and new previews invalidate previous review. Reads and previews can be cancelled when the window closes. Apply has no cancel control and the CLI child is never force-exited by close or cancel logic. While an apply runs, the window's native close affordance is disabled (`Gtk.Window.deletable` is false before the CLI is invoked and restored when the operation settles), the close request is refused, and a second apply is suppressed. This is a UI guard only: GNOME Shell may still tear down the preferences dialog on a forced or programmatic close, and the CLI mutation is not rolled back. Confirmed limitation: the companion makes no host-lifetime or forced-close survival guarantee. After an interrupted apply, inspect with `extstream list` and `extstream doctor`; `extstream recover --dry-run` is the read-only preview for interrupted offline transactions (recovery itself is local-tty only). Reopening preferences refreshes the actual registry. The companion never retries automatically. Errors are rendered as plain text, and an uncertain apply result instructs the user to inspect the CLI state instead of retrying. Source rows are retained after failed refreshes and refreshed after a completed apply. Source-action review follows the same rules: a failed preview preserves the rows and produces no review.

Each source row has a compact action control with three explicit choices: Notify me, Apply automatically and Stop tracking. Selecting a choice requests `source-action UUID <action> --preview-json` only; clicking a row or refreshing never mutates. The shared read-only review area shows the returned identity as plain text (UUID, canonical repository URL, repository and owner IDs, accepted release tag and ID, asset ID, published digest, current mode, pending, previous-tree and verified-baseline flags), the backend restrictions and the backend warning. Confirm sends exactly the returned immutable preview as bounded stdin to `source-action UUID <action> --apply-json`; the client revalidates the reviewed fields and never reconstructs them. Confirm is unavailable while the backend reports any restriction, and the CLI remains the authority that refuses changed state. Automatic mode carries the CLI warning that future compatible verified releases may be delivered without prompts and that extensions run user code. Stop tracking does not uninstall or disable the GNOME extension and keeps its files and settings; it does not invoke `remove UUID` directly. Only one review exists across add and source actions: changing the action, editing the add URL or cancelling discards it. A refresh keeps a source review only while that exact row's URL, mode, versions and state are unchanged; it rebinds the reviewed choice to the refreshed row without a new preview. If the row changed or disappeared, the review is discarded with a review-again message and is never retargeted. While a source action runs, the window's native close affordance is disabled, the close request is refused and duplicate operations are suppressed; uncertain or refused results are reported as plain text, are never retried automatically, and the source list is refreshed after the operation settles. Source titles and subtitles are untrusted text and are rendered without markup. The list refreshes after each successful operation.

## Security requirements

- No access token, credential storage, token prompt or authenticated GitHub request exists in the companion. It invokes the local CLI, which retains its existing credential policy.
- Use `Gio.Subprocess` (or an equivalent argv-based API) with an argument vector; never invoke a shell, construct shell syntax, or use `Eval`/dynamic code evaluation.
- Never patch Shell internals, monkey-patch methods, or modify extension metadata to imitate catalog state. Use only the supported `notifyExtensionUpdate(uuid)` interface for verified pending deliveries.
- Resolve the CLI only from a trusted absolute location established by setup. Refuse PATH search, relative paths, symlinks or non-regular/untrusted executable paths. Do not let preferences settings choose an executable.
- Treat subprocess output as untrusted text/JSON: impose output and time limits, validate the protocol/version and UUIDs, and render errors as plain text. The companion never interprets release notes or error text as markup or code.
- Do not directly access CLI state, extension package staging or download paths. No new network access is added to the companion.

## Verification plan

Rust unit tests use local fixtures to assert exact JSON format/version, stable ordering, null handling, valid state values, pending-only semantics, bounded output and nonzero/error behavior. Tests cover absent, malformed and interrupted state, including reconciliation changing pending to installed; they require no GitHub or GNOME session.

CI runs companion lint and build/package checks and verifies that CLI and companion versions match and that the package is present in release archives and Homebrew's staged payload. Companion fixtures cover malformed schemas and CLI errors, unknown and mismatched sources, already-set native `hasUpdate`, repeated polls, and a later unseen UUID after many prior notifications. The `gnome_51` native fixture exercises the production companion with real GNOME notification state, disable/re-enable, and next-startup ingestion. This remains isolated Fedora VM evidence and does not establish physical host acceptance.

The typed source-action client protocol (preview, apply, result, restrictions, cancellation, timeouts and the shared active slot) is covered by `companion/test-client.sh` with fake-executable argv and stdin recording. The source-action GTK controls were smoke-tested locally against a fake CLI on a GTK 4/libadwaita runtime; that smoke is not the isolated GNOME 51 native acceptance. Native GNOME 51 fixture cases for source actions are not yet recorded and are not claimed here.

The current add-source acceptance is composed coverage: the registered GNOME 51 fixture drives the actual GTK preferences controls against a strict fake CLI protocol, while separate checks exercise the actual native Rust CLI and backend acceptance paths. It does not yet prove an end-to-end flow from the packaged GTK preferences UI through the real CLI. Defer that isolated packaged GTK-to-real-CLI gap to final packaged acceptance #179; no owner manual test is required.

Before release, automated real-GNOME 51 isolated-desktop UI and machine assertions must pass on the final candidate. The current stage 2 evidence is from the isolated VM, not a physical host; source-only tests do not establish GNOME rendering or Shell lifecycle behavior.

## Ordered implementation increments

1. **Add stable companion JSON reads.** Add `sources --json` and `pending --json` with versioned schemas and fixture-backed Rust tests. Acceptance: deterministic ordering and output; all documented states/nulls; pending contains verified unconfirmed deliveries only; malformed or unsafe local state fails closed; existing human command output and exit behavior remain unchanged.
2. **Build the GNOME 51 companion shell and preferences.** Implemented in `companion/`: minimal ESM enable/disable, GTK4/libadwaita source rows and guided add-source preview/apply UI, a fixed `extstream` subprocess client with trust, schema, output and deadline bounds, and a local GJS client fixture. `render-dev-fixture.sh` renders Cargo-derived metadata and a canonical absolute executable into a disposable development package. This source renderer is not release packaging. Fedora 45 GNOME 51 VM acceptance previously covered read-only source rows; the add-source GTK workflow requires native fixture acceptance.
3. **Connect pending delivery notification and guided add/remove.** Bounded polling and supported `notifyExtensionUpdate` are implemented. Guided add delegates the exact preview and apply operations to the CLI, with explicit mode selection. Source actions (notify, automatic, stop tracking) use the typed `source-action` preview/apply protocol with the same review and confirmation guards. Acceptance includes real native GUI verification of identity display, cancellation, failure preservation and successful refresh; the client protocol has deterministic local fixtures.
4. **Bundle and install the companion through setup.** Add verified companion install/update and safe uninstall to `setup`/`unsetup`; include the package in native archives and Homebrew. Acceptance: setup installs/updates only the exact trusted bundled package; conflicts and tampering fail closed; unsetup removes only recognized companion files; one version source is enforced; archive and formula payloads match.
5. **Complete release-facing validation.** Wire companion lint/build and GNOME 51 fixture checks into CI and update user documentation to describe availability accurately. Acceptance: Rust JSON contract, companion checks, packaging/version checks and automated actual-GNOME 51 acceptance all pass on the final release candidate; CI evidence covers that exact revision. Physical-host review may add evidence but is not a substitute for the automated final-candidate gate.
