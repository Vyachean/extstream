# GNOME integration and release safety

Status: source review completed on 2026-12-06. The v0.1.0 read-only CLI was installed through Homebrew on Bluefin x86-64, and both general and per-UUID diagnostics worked on GNOME 51.1. Mutation and filesystem fault-injection tests have not been run. The following decisions define the implementation direction, not verified runtime guarantees.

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

Implementation can proceed with pure Rust domain types, fixture-driven GitHub discovery and validation independently of the unresolved runtime tests. Do not ship the mutation backend until the relevant gates pass. Read-only runtime evidence is now available for GNOME 51.1 and Bluefin; mutation, activation, offline-session and crash durability tests remain outstanding.

## 6. Diagnostic implementation

The read-only doctor commands use the running org.gnome.Shell service directly (no service activation), via systemd busctl JSON output with bounded response and a five-second D-Bus request timeout. This avoids parsing translated CLI output and adding a Rust D-Bus stack. The interface and numeric types/states are based on the pinned [D-Bus interface](https://github.com/GNOME/gnome-shell/blob/29ce2aaacbdd3f0b9eee8418a931487ca39289d0/data/dbus-interfaces/org.gnome.Shell.Extensions.xml) and [serialization implementation](https://github.com/GNOME/gnome-shell/blob/29ce2aaacbdd3f0b9eee8418a931487ca39289d0/js/misc/extensionUtils.js). Pending paths follow [collectFromDatadirs](https://github.com/GNOME/gnome-shell/blob/29ce2aaacbdd3f0b9eee8418a931487ca39289d0/js/misc/fileUtils.js) across user and system data directories. Disk metadata is read with a size bound and final-component symlink/type checks. A catalog lookup for an explicit UUID is read-only; doctor without UUID sends no catalog requests.

Diagnostics cannot authorize replacement. The process XDG environment may differ from Shell's, Shell can omit broken/unloaded extensions, session state may change immediately, and a path snapshot cannot exclude external writers or parent-path races. Actual GNOME/Bluefin read-only checks are confirmed. Wayland mutation experiments, installed fingerprints, session/preference process safety and filesystem recovery remain mandatory before shipping mutation operations. CI without a running Shell verifies unknown handling, not a real desktop.

## 7. Private staging (development only)

The first backend step validates the exact archive bytes and creates a new owner-only candidate directory in a caller-provided private workspace. Validation and staging share a bounded filesystem layout including implicit directories (4096 files and directories combined, excluding the candidate root). Staging creates files exclusively, normalizes modes and syncs files and directories. No extension files, settings or registry state are modified by this step. The caller must provide a trusted, same-filesystem workspace outside all GNOME scan paths; the staging helper is not a standalone installer or a path authorization boundary. A failed I/O operation can leave an incomplete candidate; do not use it or automatically delete an unrecognized tree. Schema compilation, fingerprints, journal/atomic exchange, recovery, coordination with the source registry and actual session safety are next gates. No mutation CLI is exposed.

## 8. Prepared package (development only)

The preparation helper creates a fresh workspace under a caller-provided trusted private parent, checks that it is separate from the existing destination parent and on the same device, stages the validated archive and compiles immediate schemas/*.gschema.xml with the fixed host /usr/bin/glib-compile-schemas --strict. Bundled compiled schemas are replaced only when XML is present; compiled-only packages and override-only inputs are rejected. The compiler runs through /usr/bin/prlimit with a cleared environment, 512 MiB address space, 128 MiB file size, 10 seconds CPU and a 15-second wall timeout. Host tools are required only for schema-bearing packages. A deterministic SHA-256 fingerprint includes relative paths, types, permissions, sizes and contents (including generated schemas); the prepared tree is synced and bounded to 4096 entries and 128 MiB total file content. This is not a sandbox for GLib parser vulnerabilities, a production workspace allocator, or an installed-tree fingerprint. The caller must establish trusted ancestors, all GNOME scan paths, filesystem semantics and absence of concurrent writers. Failure can leave a private incomplete workspace; existence is not readiness. No live mutation or new CLI command is introduced.

Preparation and fingerprint paths must be absolute without parent components. Trailing separators and dot components are normalized before checking directory types, so a final symlink cannot be accepted by adding a slash. Intermediate ancestors remain trusted by contract. The final fingerprint limits use the same constants as archive validation; generated files count toward these limits.
