# Extstream

**Extensions, straight from the source.**

Extstream is an independent extension updater for GNOME, designed to track and install releases directly from their upstream repositories without relying on a central extension catalog.

> **Version scope:** This source tree describes Extstream 1.0.0, including explicit offline installation, updates, rollback, recovery, background checks and portable configuration. See [Releases](https://github.com/Vyachean/extstream/releases) for actual publication status and use `extstream --version` to identify your installed binary. The earlier [v0.1.0 preview](https://github.com/Vyachean/extstream/releases/tag/v0.1.0) can inspect GNOME, validate packages, register sources and check candidates, but cannot install, update or roll back extensions. See [1.0 changes](docs/changes-1.0.md) and the [compatibility matrix](docs/compatibility.md).

## Supported GNOME versions

Extstream targets current stable GNOME releases (initially GNOME 51). Older versions are not part of the supported/tested compatibility matrix; exact extension metadata compatibility and host safety checks still apply. See [compatibility and evidence](docs/compatibility.md). The preview and 1.0 mutation CLI have different capabilities and verification evidence. Compatibility is defined by Linux host prerequisites, trusted user-owned XDG paths, GNOME session interfaces and filesystem capabilities; background checks additionally require systemd user units and a running notification service. Mutable and atomic desktops are design targets, not a claim that every distribution has been tested.

## Quick start

Install the CLI with [Homebrew](https://brew.sh/) (Linux; tested on Bluefin x86-64 with GNOME 51.1):

```sh
brew tap vyachean/extstream https://github.com/Vyachean/extstream
brew install vyachean/extstream/extstream
extstream --version
extstream doctor
```

Track an independently distributed extension by its GitHub repository URL. For example, Transcode App Search:

```sh
extstream add https://github.com/Vyachean/gnome-extension-transcode-searchapp
extstream list
extstream check
```

Review the UUID, selected ZIP and digest before confirming. Extstream detects the running GNOME major; supply it explicitly as the second argument if necessary. The upstream must publish a stable release with a compatible ZIP asset and SHA-256 digest; raw source archives are not supported. UUIDs listed in the official GNOME catalog are rejected.

Inspect a specific extension or stop tracking it:

```sh
extstream doctor transcode-appsearch@vyachean.github.io
extstream remove transcode-appsearch@vyachean.github.io
```

`add` records a verified source and release baseline; it does not install the extension. `check` compares against that baseline, not installed files. `remove` only removes tracking. No account or token is needed for normal public-source use.

Before upgrading Extstream itself, stop its optional timer/service and finish pending recovery; see the [upgrade and migration instructions](docs/cli-contract.md). Then use `brew update && brew upgrade vyachean/extstream/extstream`. For manual binaries and checksums, see [Releases](https://github.com/Vyachean/extstream/releases). For all commands, run `extstream --help`. See the [CLI and state contract](docs/cli-contract.md) for 1.0, including automation and preview migration limitations.

## Why Extstream?

GNOME extensions can be distributed outside the official catalog, but keeping independently distributed extensions up to date often requires manual downloads or project-specific scripts. Extstream aims to provide a single, lightweight, user-controlled alternative.

## Planned experience

- Add a GitHub repository URL and select an extension release asset if needed.
- Track installed extensions and check for compatible upstream releases.
- Receive a single desktop notification when updates are available.
- Review and install updates explicitly, with recovery of the previous extension files.
- Continue using GNOME's existing tools to enable, disable and configure extensions.

Version 1.0 focuses on GitHub Releases and user-installed extensions. A native GTK4/libadwaita interface and additional providers are outside the 1.0 scope.

## Design principles

- Rust, with a small and auditable dependency set.
- No root privileges, persistent daemon, central service or telemetry.
- No arbitrary build or installation scripts from upstream repositories.
- Explicit source trust, extension identity and compatibility checks.
- Fail safely and provide clear recovery instructions.
- Keep the update mechanism outside GNOME Shell.

Extstream is not an extension store, source-code build system, or replacement for GNOME's extension settings.

## For extension developers

Publish ordinary GNOME extension ZIPs in GitHub Releases with a consistent asset name and stable UUID. No Extstream-specific integration is needed. See the [extension publishing guide](docs/extension-publishing.md) for requirements, release conventions and compatibility checks.

## Development

The current prototype supports local URL validation and GitHub release discovery:

```sh
cargo run --locked -- inspect-source https://github.com/owner/repository
cargo run --locked -- discover https://github.com/owner/repository
```

Discovery lists potential ZIP assets without downloading, verifying or installing them. It uses GitHub's latest stable release endpoint, not a version-ordering policy. A published digest is only a claim until the actual package is checked.

Validate a local archive using an explicitly selected digest, UUID and stable GNOME major version:

```sh
cargo run --locked -- verify-package extension.zip sha256:YOUR_64_HEX_DIGEST extension@example.org 51
```

Validation reads the archive without extracting files or running extension code. It checks SHA-256, ZIP structure, paths and entry types, bounded decompression (32 MiB archive, 128 MiB expanded, 4096 archive entries and 4096 filesystem entries including implicit directories), root metadata and extension.js, UUID and exact stable GNOME major compatibility. A matching digest does not prove publisher authenticity or safe extension behavior. Rust 1.89 is the declared minimum and is tested with the locked Linux dependency graph in CI.

See the [design and roadmap](docs/design.md), [contribution guidelines](CONTRIBUTING.md) and [security policy](SECURITY.md).

### Track a source

```sh
cargo run --locked -- add https://github.com/owner/repository 51
cargo run --locked -- list
cargo run --locked -- check
cargo run --locked -- remove extension@example.org
```

Omit the GNOME major to detect it from a running stable GNOME Shell; otherwise enter it interactively. Add discovers the latest stable release, asks for a ZIP selection if ambiguous, checks the archive and shows the actual UUID and digest before explicit confirmation. Registration also checks the official GNOME catalog by exact UUID and refuses listed UUIDs or uncertain responses. The local registry lives in `$XDG_STATE_HOME/extstream/state.json` (default `~/.local/state/extstream/state.json`). Registration records an accepted source and release baseline, not installed state. Remove only forgets the source. No GNOME files or settings are changed. Checks use exact asset names and pinned repository/owner IDs. The v0.1.0 preview does not install extensions. Version 1.0 supports explicit local adoption with `extstream adopt <UUID>` after registration. It records a local fingerprint, not proof of release provenance, and changes no extension files or settings. It refuses observed catalog, system and pending-update conflicts.

`check [UUID]` compares GitHub's selected latest stable release with the accepted source baseline, not the installed version. Numeric tags with matching prefix and component count (one to three components) are ordered numerically; all other formats require review. Same-release changes, missing digests, ambiguous assets and repository changes are reported separately. A newer tag is only a candidate, not a verified or necessarily compatible package. Checks make no state changes or archive downloads, stop on quota exhaustion, HTTP 403, network errors or server failures, and have a 60-request per-run budget. Use a specific UUID to check one source. Multi-source checks are ordered by UUID; when a shared error or the request budget stops a check, use the printed `extstream check --from UUID` command after resolving the error or waiting for the quota to reset. The starting UUID is inclusive, even if that source was removed; this does not retry earlier individual failures. No check cursor is stored. GitHub Latest is not a complete release history.

Public sources work without an account or token. GitHub's anonymous quota is shared by IP address. For CI or optional authenticated access, supply a least-privilege read-only token through `EXTSTREAM_GITHUB_TOKEN` in the process environment (not a command-line argument or registry setting). Extstream sends it only to the exact HTTPS GitHub API origin, never to the release CDN or GNOME catalog. It is not saved or printed; invalid credentials fail rather than silently falling back. The per-run 60-request safety budget remains even when authenticated. Do not use a broad personal token; unset it when no longer needed.

The experimental `verify-release` command takes the repository URL, numeric repository/owner/release/asset IDs, expected SHA-256, UUID and GNOME major (see `--help`). It downloads and validates the selected asset in memory; it does not save or install it. IDs and digest must be explicitly selected from trusted source information, not guessed.

### Portable source configuration

Export the registered source pins to a new file (shell redirection writes the destination; do not use an existing file or the registry itself):

```sh
(set -C; extstream export > sources.json)
extstream import sources.json 51
```

The portable JSON format is separately versioned and contains no installed paths, local fingerprints, backup identity, credentials, settings, transaction state, or notification history. The file is an untrusted source proposal. Import validates exact repository/owner/release/asset identity, the downloaded archive's SHA-256, UUID, target GNOME version and catalog absence before explicit confirmation; exact identities are rechecked after consent. No source is installed or adopted. Existing identical pins are skipped without altering local state; conflicts abort the whole import. The registry is updated once under its existing lock, only if the reviewed snapshot is unchanged and no transaction is pending. Input is limited to a regular JSON file of 256 KiB and at most 256 sources (the combined registry limits also apply). Omit the GNOME major to detect it or enter it interactively. Each atomic import permits at most 16 new sources (at most 512 MiB of successful archive downloads); existing identical sources do not count. Initial verification and post-confirmation rechecks each have a five-minute monotonic time budget, checked between sources, not a hard interruption deadline for an in-flight request or package validation. Larger imports must select individual UUIDs. Imports may need a read-only GitHub token due to shared API quotas. To import one source without editing the original file, use `extstream import sources.json 51 --uuid extension@example.org`. The whole file must still be structurally valid; only the selected source is checked for conflicts and verified online. Failed verification or quota exhaustion aborts the selected import without registering any of its new sources; repeat later or import smaller subsets one UUID at a time. Importing a historical pin that is no longer available or compatible fails instead of silently selecting a different release.

### Background check

`extstream background-check` checks up to 10 due registered sources within a 30-request background budget, attempts to preserve six requests of observed shared quota, defaults to a seven-day per-source interval (configurable to any positive whole number of hours without an artificial maximum), resumes at a persistent UUID cursor, and submits one desktop notification for newly observed newer-tag candidates. These are compared with accepted source baselines, not installed versions; packages are neither downloaded nor verified. It never installs, updates, activates, or changes extension settings. Private `background.json` and `background.lock` are separate from the source registry and transaction lock. Unchecked, failed or temporarily blocked candidates retain notification history. A notification service acknowledgement is not proof that the user saw the message; if delivery fails or state cannot be saved after delivery, a later run may repeat it. A concurrent source change detected before delivery aborts that batch; the remaining same-user race is harmless notification staleness, not installation permission. For opt-in scheduling, status, stopping, reset and removal, see [background checks](docs/background-checks.md). The example [service](contrib/systemd/extstream-check.service) and [timer](contrib/systemd/extstream-check.timer) require explicit installation and enabling; the release and Homebrew installation do not enable a timer.

### Inspect GNOME without modifying extensions

```sh
cargo run --locked -- doctor
cargo run --locked -- doctor extension@example.org
```

The first command reports the running GNOME version and UUIDs reported by Shell. The second checks the UUID's user/system paths, installed metadata, pending update paths, live state and official catalog status. The host must provide systemd's `/usr/bin/busctl` with JSON support for live diagnostics. Missing session or failed requests are reported as unknown, not absent. XDG paths are resolved from the current process environment, which may differ from the running Shell. On-disk version, Shell-reported version and live state are separate observations; a successful diagnostic does not certify that mutation is safe. The output is diagnostic only, not a mutation safety gate. No extension or tracking data is changed.

### Offline mutation CLI

Version 1.0 supports:

```sh
extstream install extension@example.org --dry-run
extstream update extension@example.org --dry-run
extstream rollback extension@example.org --dry-run
extstream recover --dry-run
```

A preview of installation/update/rollback uses a running stable GNOME Shell or an authorized offline local TTY and never grants permission to write. To apply an operation, log out of GNOME completely, close any extension preferences and switch to a local text console (for example Ctrl+Alt+F3). Log in as the same non-root user, run the corresponding command without `--dry-run`, review the exact release or fingerprint, and confirm. The host must have systemd/logind, the normal user and system buses, a matching HOME/XDG environment, GNOME Shell, and the host schema compiler and prlimit when needed. The initial policy refuses all graphical sessions, unrelated same-user GJS processes, ambiguous paths and unknown observations. Do not start another graphical login or modify extension files during a transaction. Extstream cannot prevent concurrent external writers or logins.

A recorded previous tree is retained for rollback. Rollback checks the current GNOME major and does not change the accepted upstream baseline. A known catalog listing blocks rollback. If remote catalog status cannot be established, explicit rollback of the exact recorded local trees is permitted with a warning; all local ownership, session, path and fingerprint checks still apply. Install, update and adoption require a successful catalog absence check. Identical updates refresh the verified record without exchanging either installed or previous files. No command enables or disables extensions or modifies their settings. Log in again to load the files.

If interrupted, inspect `extstream recover --dry-run` and use `extstream recover` from the local console to explicitly resume. If recovery reports NotApplied and you no longer want or cannot safely apply the operation, use `extstream recover --abort` from an authorized offline local console. After explicit consent and exact local identity checks under the registry lock, it clears only the journal without network access or target GNOME compatibility checks. Installed files, previous trees and registry pins are unchanged. Stop other Extstream operations, inspect and move any preserved staging directory intact outside all scan roots and managed workspace before retrying. An unrelated system extension or official pending update of the same UUID does not prevent inspecting or abandoning a proven NotApplied transaction; it still blocks resuming or replacing files. Applied transactions and conflicts in the recorded registry, managed trees or trusted layout cannot be abandoned. Unknown fingerprints stop recovery; preserve all files and the journal. If the live replacement is already recognized, completing registry/backup bookkeeping does not require network access. Resuming a not-yet-applied replacement requires current catalog and source identity checks. If a superseded staging tree was partially deleted, preserve it and inspect the recorded live and previous fingerprints. Only if both exact recorded final identities and the committed registry are established, move the unknown superseded candidate intact to a separate safe location outside all scan roots and workspace, then inspect recovery again. It must report Finish before you approve completion. Otherwise preserve all trees and seek assistance; do not delete or edit the journal to force recovery. If there is no journal but a nonempty staging directory remains, inspect and move that directory intact outside GNOME scan roots and managed workspace before retrying. Do not edit state JSON or delete unknown files. The backup and staging locations are under the checked XDG data home at `extstream/UUID/previous` and `extstream/UUID/staging`. The registry is separate under XDG state home. To stop tracking when a backup is recorded, move it intact to a safe location, then use `extstream remove UUID --backup-moved`; installed files and competing official or system extensions are not changed. Older adoption records with a different logical path may require explicit review/re-adoption.

## Distribution

Release preparation builds and tests native artifacts on ready PRs. Publication requires an explicit maintainer-authorized workflow dispatch for the exact tested main revision and version. Same-repository Homebrew packaging is described in [the release guide](docs/releasing.md). The v0.1.0 formula has been reviewed, merged and tested on Bluefin x86-64. Native x86-64 and ARM64 archive and Homebrew installation/upgrade tests passed for the preceding development candidate; see the compatibility matrix for version-specific evidence. ARM64 GNOME runtime and physical-host mutation are not certified. The tap formula continues to select its published version until its separate update PR is merged.

## License

[MIT](LICENSE).

Extstream is an independent project and is not affiliated with the GNOME project or GitHub.
