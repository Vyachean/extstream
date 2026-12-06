# GNOME integration and release safety

Status: source review completed on 2026-12-06. The v0.1.0 read-only CLI was installed through Homebrew on Bluefin x86-64, and both general and per-UUID diagnostics worked on GNOME 51.1. Development mutation and filesystem fault-injection fixtures are implemented; the full registered lifecycle is not yet verified. The following requirements are not blanket runtime guarantees.

## Upstream evidence

Reviewed GNOME Shell branch `gnome-51` at commit [29ce2aa](https://github.com/GNOME/gnome-shell/tree/29ce2aaacbdd3f0b9eee8418a931487ca39289d0) and the extensions-web mirror at [3ec607f](https://github.com/GNOME/extensions-web/tree/3ec607f022c4795918d8acf2ce95ea9084fa6375). The deployed catalog may differ from the mirror.

| Area | Finding | Source |
| --- | --- | --- |
| Official update checks | Shell checks per-user extensions by UUID and numeric metadata version, without considering the installation origin; pending updates are skipped. It handles both upgrades and downgrades. | [extensionDownloader.js](https://github.com/GNOME/gnome-shell/blob/29ce2aaacbdd3f0b9eee8418a931487ca39289d0/js/ui/extensionDownloader.js), checkForUpdates |
| Catalog response | The reviewed server skips unknown UUIDs and unknown installed numeric versions. Known versions can be upgraded or downgraded. | [views.py](https://github.com/GNOME/extensions-web/blob/3ec607f022c4795918d8acf2ce95ea9084fa6375/sweettooth/extensions/views.py#L121-L177) |
| Pending official updates | Shell stages files in its extension-updates directory and later replaces installed files, including during startup and major-version upgrades. | [extensionSystem.js](https://github.com/GNOME/gnome-shell/blob/29ce2aaacbdd3f0b9eee8418a931487ca39289d0/js/ui/extensionSystem.js#L661-L686), _handleMajorUpdate |
| CLI install | Extracts into cache, deletes an existing destination with --force, moves files to user data and compiles schemas afterward. Failure can occur after deletion or replacement. It is not a rollback transaction. | [command-install.c](https://github.com/GNOME/gnome-shell/blob/29ce2aaacbdd3f0b9eee8418a931487ca39289d0/subprojects/extensions-tool/src/command-install.c) |
| Activation | Shell records unloaded versions and refuses some different-version reloads because JS code remains cached. | [extensionSystem.js](https://github.com/GNOME/gnome-shell/blob/29ce2aaacbdd3f0b9eee8418a931487ca39289d0/js/ui/extensionSystem.js#L403-L463) |
| Metadata | UUID must match directory name; name, description and a nonempty string array shell-version are required. | [extensionUtils.js](https://github.com/GNOME/gnome-shell/blob/29ce2aaacbdd3f0b9eee8418a931487ca39289d0/js/misc/extensionUtils.js#L120-L172), [GNOME extension anatomy](https://gjs.guide/extensions/overview/anatomy.html) |

## 1. Ownership and coexistence

First release: support upstream-only UUIDs. Refuse mutations for a UUID with a known catalog listing, a pending official update, or a system extension collision. Do not modify GNOME global settings, remove official pending updates or alter extension metadata to evade catalog checks. Developers of independently distributed forks should choose their own UUID.

Check the catalog on registration and before mutations; a negative lookup is only evidence of absence from the publicly visible catalog, not proof of permanent exclusivity. The legacy [extension-info endpoint](https://github.com/GNOME/extensions-web/blob/3ec607f022c4795918d8acf2ce95ea9084fa6375/sweettooth/extensions/views.py#L872-L889) filters visible entries, so a 404 does not exclude hidden entries. Validate exact-UUID API behavior on known and unknown UUIDs before choosing a production endpoint. Distinguish unavailable/ambiguous from absent; block online mutations when ownership cannot be checked. Do not infer absence from an empty update-info response. Do not send unrelated installed extension metadata to the catalog. Local rollback may be needed offline: allow only recovery of a recorded locally verified backup with no observed pending update or external change; communicate unknown remote status.

Store a fingerprint of installed files and source identity. If files differ from the recorded installation (including edits by another manager), stop and explain the conflict instead of overwriting them. Extstream's lock does not coordinate external writers. Detect/recheck changes immediately before mutation; document residual races and never claim exclusive control over GNOME.

## 2. Installation backend

Do not wrap --force as a transaction. Proposed Linux-native approach:

- Resolve XDG user data paths and validate UUID syntax before any filesystem access. Reject symlinks or unexpected directory types at mutation boundaries; use directory-relative operations where appropriate. Check system data directories for duplicate UUIDs.
- Download into a private temporary location with byte/time limits. Verify the selected asset identity, size and SHA-256 from GitHub metadata when available before extraction. For first public release, require a published digest for new downloads unless a separately designed explicit trust policy is approved.
- Extract into a private staging directory on the same filesystem as the destination, outside GNOME's scanned extensions directory. Require root metadata.json and extension.js; reject unsafe paths, duplicate entries, symlinks, special files, unsupported compression and resource-limit violations. Initial limits for evaluation: 32 MiB compressed, 128 MiB expanded, 4096 entries. Enforce actual streamed sizes as well as declared sizes.
- Validate metadata and strict compatibility for the current stable GNOME major. Reject ambiguous or pre-release compatibility for now. Do not depend on GNOME's permissive prefix match or disabled validation settings.
- If schemas exist, use the trusted host glib-compile-schemas --strict on staged XML, reject failure before touching live files. Never execute extension scripts during installation. Preserve package resources and ordinary file modes without setuid or special permissions.
- Record intent durably before mutation. Prefer same-filesystem rename for new installations and atomic directory exchange (Linux renameat2 RENAME_EXCHANGE via safe Rust wrapper) for replacement. Keep the previous tree and enough journal information to identify both trees after interruption. Flush relevant files and directories; test filesystem behavior. If exchange or durability requirements cannot be met, fail without changing existing files rather than silently falling back to delete/copy. Do not place backups or transaction directories where Shell scans them.
- Commit local state only after the filesystem change and durable journal steps; make recovery idempotent. On uncertainty, preserve both trees, stop and provide doctor diagnostics. Never delete an unrecognized external modification.
- Limit backups to one known previous tree after successful transaction finalization. Rollback is an explicit recovery action and restores files only, not settings migrations.

Atomic directory exchange prevents a missing destination but does not guarantee an active Shell cannot mix files from old and new versions. Do not mutate active extensions. Require verified inactive state and warn about session restart before enabling the new version; if inactive-state checks cannot establish adequate safety, require mutation outside the running GNOME session. Do not forcibly disable, enable, log out or restart Shell. Preserve existing enabled settings and verify interaction with preferences processes. A first install may need a new login before GNOME recognizes it.

## 3. GitHub provider and distribution

Use numeric repository ID, release ID, asset ID and digest as provenance; names/tags are labels rather than trustworthy immutable identities. If a repository is renamed with the same ID, show the change; if ownership changes, require new consent. Reject a different repository ID. Require explicit selection when a release contains multiple plausible assets. Changed assets for an already seen release require review; never silently replace a previously accepted digest. Stable releases only by default. Establish ordering via explicit supported version policy; otherwise present an ambiguous version as requiring user action, not a safe upgrade.

[GitHub Releases API](https://docs.github.com/en/rest/releases/releases) exposes asset digests and immutable status. [Immutable releases](https://docs.github.com/en/code-security/concepts/supply-chain-security/immutable-releases) also create an attestation. Encourage immutable releases for Extstream and participating extension repositories. A digest is integrity evidence, not a publisher signature. Do not advertise attestation verification until actually implemented with a maintained verifier.

Distribute Extstream initially as versioned Linux amd64/arm64 binaries with documented minimum glibc and OS requirements, checksums and build provenance. Use the user's ~/.local/bin for an optional user-local install and an absolute executable path in the user timer. No package layering, privileged installation, curl-pipe-shell bootstrap or self-replacement in 0.1. [Bluefin recommends Homebrew for CLI tools](https://docs.projectbluefin.io/command-line/); consider a formula after release automation stabilizes. Test actual host environment, user session timer and GNOME CLI availability. A native GUI/Flatpak distribution remains a separate decision because the updater needs controlled host filesystem access.

## 4. Rust implementation candidates

Do not finalize crate versions until checking current releases, MSRV, features, advisories, license and transitive dependencies. Prefer blocking HTTP (ureq with rustls/native trust-store support if suitable), serde/serde_json, zip with only necessary decompression features, sha2, clap if CLI parsing warrants it, and rustix for safe Linux filesystem operations. Prefer std for paths, locking if supported by the selected MSRV, processes and error handling; use a vetted temporary-directory crate if required. No direct custom TLS, crypto or ZIP parser; no async runtime merely for this workload. No first-party unsafe. Select and document a supported Rust toolchain; commit Cargo.lock, run locked builds, Clippy, formatting, tests, dependency advisory/license checks and release CI with least-privilege permissions and pinned actions. Pin the release artifacts to the built commit and publish checksums. Rebuild for relevant toolchain/dependency security updates.

## 5. Validation gates

The following are required before calling installation/recovery supported:

| Gate | Acceptance test |
| --- | --- |
| Catalog | Public exact-UUID lookup distinguishes known/unknown/error; verify unknown numeric versions and pending updates against a GNOME 51 test account; no global settings changes. |
| Installation | Fresh install, compatible upgrade, rollback, disabled and enabled cases; ensure unchanged settings and explain activation/re-login. Confirm offline or inactive update path using real GNOME Wayland. |
| Atomicity | Fault injection at each journal, exchange and state-write boundary; recovery preserves original or fully validated new tree; verify on ext4 and btrfs, with unsupported filesystem failure. |
| Hostile packages | Traversal, symlinks, duplicate names, decompression bombs, malformed metadata, UUID mismatch, schema failures; no writes outside staging and no installed changes. |
| External writers | Pending EGO update, duplicate system UUID, external edit, conflicting process; fail without deleting user data. |
| Source security | Repo replacement, ownership change, changed asset, invalid digest, untrusted redirect, network interruption and rate limit; no unauthorized mutation. |
| Distribution | Test clean mutable GNOME and Bluefin host with user-local install, no root, no layering; test x86-64 and arm64 before advertising support. |
| UX | Show verification level, source conflicts and activation pending separately; no notification spam or surprise activation; remove tracking without uninstall. |

Implementation can proceed with pure Rust domain types, fixture-driven GitHub discovery and validation independently of the unresolved runtime tests. Do not ship the mutation backend until the relevant gates pass. Read-only runtime evidence is available for GNOME 51.1 and Bluefin; filesystem fault-injection evidence exists, but the complete registered mutation/activation lifecycle and actual power-loss guarantees are not established.

## 6. Implemented development backend

The unreleased CLI implements registered source pins, adoption, install/update/rollback/recover, read-only previews and diagnostics. The released v0.1.0 remains read-only.

- Diagnostics query the running Shell via bounded JSON busctl calls without service activation. Unknown is not absent. Installed metadata, Shell state, official catalog and recorded fingerprint are separate observations.
- The workspace is outside all resolved Shell scan roots. Trusted XDG base aliases are resolved; managed symlinks and unsafe ancestry, system or pending collisions, and differing devices are refused. Private workspace and registry permissions are checked. The default registry writers share a canonical path and lock; retry flushes user-owned ancestor directories and the first non-user-owned parent.
- ZIP staging limits: 32 MiB compressed, 128 MiB expanded, 4096 archive/filesystem entries. Schema compilation uses the fixed host compiler under prlimit, a cleared environment and bounded resources. No extension code runs during preparation. Fingerprints include paths, file types, permission bits and contents.
- Installation requires explicit consent to the exact source, asset digest and compatibility. New mutation requires a normal local logind tty, matching systemd user manager environment, no Shell/preferences services or same-user Shell/GJS processes, and trusted paths. The exact logind manager/unspecified session of the systemd user manager is not an interactive login; other unspecified sessions remain blocking. Shell/preferences service and process checks and the caller's own local TTY are still required. This excludes observable graphical sessions, not concurrent external logins or same-UID writers. No active or inactive in-session replacement is allowed.
- One durable intent stores before/after source identities and exact paths; one previous tree is kept. Rename/exchange and synced registry transitions are classified by exact observed fingerprints. Unknown remnants are preserved. Completing an already applied transaction does not require an online catalog lookup. Resuming an unapplied replacement requires fresh checks. Explicit rollback (including resuming an unapplied rollback) tolerates unknown remote catalog status with a warning and consent, never a known listing; local checks remain mandatory. Rollback restores files only. See README and SECURITY for limitations and recovery.
- No new dependency, daemon, automatic activation, privileged operation or extra transaction framework.

## 7. Supported-version policy and CI

Target current stable GNOME releases, initially GNOME 51. No mandatory legacy-version coverage or compatibility shims. Older releases may work if their metadata and host prerequisites match, but are not supported or advertised solely because validation accepts them. Update the current GNOME integration target when a new stable major is adopted.

Use one Fedora VM lifecycle: registered Wayland with normal user bus, active/disabled/preferences refusal and settings checks; stop the user; real local TTY with normal PAM/logind and XDG environment; local transaction/rollback/recovery and real upstream CLI fixture; stop the user; registered Wayland again with unchanged settings and explicit activation of only the synthetic updated fixture. No GDM or physical display claim. Host package code from GitHub stays outside the re-login scan path. The final graphical phase also exercises explicit CLI adoption and forgetting tracking after moving a recorded backup intact; no code or enabled settings may change. Preserve actual success markers and journal logs. No legacy Ubuntu GNOME job or duplicate isolated compositor session.

Strict Rust/MSRV, live upstream/catalog, hostile ZIP including malformed ZIP64, real ext4/Btrfs and cross-device checks, injected preparation/journal/rename/state failures, partial cleanup preservation and advisories/licenses remain required. Fault injection is not a power-loss guarantee. Native x86-64 and ARM64 release builds are required on the final ready revision. Actual stable upstream release-to-release update remains distinct from the one-stable-release adoption fixture.

Evidence before simplification: [CI 47672296978](https://github.com/Vyachean/extstream/actions/runs/47672296978) passed strict Rust, MSRV, filesystem, live and advisory/license checks and the registered graphical refusal on GNOME 51.1. Its TTY login failed before executing the fixture. [CI 47679487874](https://github.com/Vyachean/extstream/actions/runs/47679487874) established a real local tty2 PAM session but exposed a production gate defect: logind also registers the user manager as manager/unspecified, preventing the prior all-tty rule. The exact non-login class/type pair is now excluded, with parser regression coverage and explicit offline diagnostics before mutation. The correction still requires CI evidence. Earlier isolated Wayland preference and unchanged-settings checks passed, but the consolidated same-user lifecycle needs new evidence. Review findings and historical development details remain in PR #25 and Git history, rather than an accumulating log here.

The mandatory release gate is still open: no merge or mutation-capable release until all applicable checks pass, final full review and native preparation succeed. Manual Bluefin-specific coverage is optional; disclose unsupported/untested hosts.
