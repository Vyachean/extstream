# Completion checklist — stable CLI 1.0

This is the execution checklist for the [product roadmap](design.md#roadmap), not a replacement for the [GNOME integration requirements and validation gates](gnome-integration.md). Detailed findings and test evidence belong in [review.md](review.md). Update this checklist in the PR that completes a gate; link evidence (PR, CI run, or recorded host test). A checked implementation item is not a runtime or security guarantee.

Baseline: main at `40b64925a444b3c2d894fd06eab9f0d9a04df8fb` (2026-12-06). PR #12 is in progress at that baseline and is not counted as complete. v0.1.0 is a read-only preview; milestone 0.1 below means completing its intended core scope in a subsequent release, not retroactively changing that tag.

## 0.1 — Core CLI

### A. Implemented foundation

- [x] Strict source/UUID and pinned GitHub release/asset identity, bounded discovery ([#1](https://github.com/Vyachean/extstream/pull/1), [#2](https://github.com/Vyachean/extstream/pull/2)).
- [x] Bounded archive and digest validation, verified download ([#3](https://github.com/Vyachean/extstream/pull/3), [#4](https://github.com/Vyachean/extstream/pull/4)).
- [x] Local tracking registry, explicit consent, catalog check at registration, read-only candidate comparison ([#5](https://github.com/Vyachean/extstream/pull/5), [#6](https://github.com/Vyachean/extstream/pull/6)). Accepted baseline is not installed state.
- [x] Read-only GNOME diagnostics, including actual GNOME 51.1 / Bluefin x86-64 evidence ([#7](https://github.com/Vyachean/extstream/pull/7), [review evidence](review.md)).
- [x] Native preview release builds, automatic publication after exact main CI, checksums/notices, reviewed Homebrew formula; actual Bluefin x86-64 install and brew test ([#8](https://github.com/Vyachean/extstream/pull/8)–[#10](https://github.com/Vyachean/extstream/pull/10)).
- [x] Private staging of verified bytes, bounded layout, owner-only modes and file/directory sync; preview Quick Start ([#11](https://github.com/Vyachean/extstream/pull/11)). No live mutation.

### B. Prepare a fully verified candidate (next; #12)

- [ ] Authorize trusted XDG workspace and destination paths; reject unsafe types/symlinks, enforce same-filesystem staging outside Shell scan paths, never reuse incomplete candidates.
- [ ] Compile staged GSettings XML using trusted host compiler with strict validation and bounded resource use; reject unsupported schema layouts and failures before mutation.
- [ ] Fingerprint the prepared tree and verify it at use; test partial I/O, compiler failure and resource bounds, including real GLib compiler integration.
- [ ] Complete parser stress and adversarial ZIP64/size/count fixtures; prove validation and extraction reject hostile inputs without modifying live files.

Acceptance: a fully validated, synced candidate with reproducible identity; every failure leaves live files and registry unchanged. Dependencies: A. No mutation CLI.

### C. Ownership, installed state and safe session policy

- [ ] Store installed identity, source provenance and file fingerprint separately from accepted candidate baseline; define explicit adoption of an existing user extension, never infer ownership or overwrite external edits.
- [ ] Recheck exact-UUID catalog ownership before online mutations, including known/unknown/error behavior and numeric-version/pending-update experiments per integration plan; block listed/uncertain UUIDs and system or pending official copies.
- [ ] Validate real session/XDG identity, enabled/disabled state, cached code and preferences processes on GNOME Wayland; establish safe inactive or offline-only mutation policy. Unknown session state is not proof of inactivity.
- [ ] Recheck path, fingerprint, source and session preconditions immediately before mutation; document unavoidable external-writer races.

Acceptance: conflicts and uncertainty fail closed; no changes to global GNOME settings, official pending files, active code or enabled settings. Explicit user consent is required. Dependencies: A; runtime experiments may run alongside B.

### D. Durable transaction and recovery

- [ ] Integrate registry/mutation locking, private workspace, destination and source preconditions; serialize Extstream operations and prevent unrecognized-tree cleanup.
- [ ] Persist versioned intent journal and identities durably before modifying live files; define recovery states for all filesystem and registry transitions.
- [ ] Implement same-filesystem fresh rename and safe atomic directory exchange for replacement, including sync ordering and unsupported-filesystem rejection; no delete/copy fallback.
- [ ] Commit installed state only after durable filesystem transition; retain one recognized previous tree; idempotent recovery on interruption, preserve both trees on uncertainty and surface doctor diagnostics.
- [ ] Implement explicit rollback of locally verified backup, including offline recovery policy and external-change/pending-update checks. Restore files only, not settings or extension data.
- [ ] Fault-inject every journal, rename/exchange, sync and state-write boundary; exercise interrupted recovery, concurrent commands, filesystem errors, ext4 and btrfs, and unsupported-filesystem fail-closed behavior.

Acceptance: interrupted operations recover to original or fully validated new tree, or stop with both trees preserved and clear recovery instructions; no silent overwrite or deletion of user data. Dependencies: B and C before exposing mutation.

### E. Usable core CLI and first mutation-capable release

- [ ] Expose explicit install/adopt/update/rollback workflow (command naming follows design and reviewed CLI); show installed versus candidate version, release notes, compatibility, verification level and consent before mutation.
- [ ] Connect verified download and preparation to the transaction; preserve enabled state; report activation/re-login separately from installed version; never auto-enable, force logout or restart Shell.
- [ ] Exercise fresh install, adoption, compatible upgrade, rollback, remove-tracking-without-uninstall, incompatible/ambiguous versions, ownership changes, changed assets, digest/redirect/network failures, rate limit and external modifications.
- [ ] Demonstrate real GNOME Wayland mutation lifecycle, including enabled-case refusal, disabled/offline behavior, preferences processes and unchanged settings. Record host, GNOME version, filesystem and results.
- [ ] Update Quick Start, CLI help, recovery instructions, threat limitations and supported environments; review full code and run locked CI, MSRV, advisories, licenses and native release preparation.

Release gate: B–E complete with evidence and applicable [integration gates](gnome-integration.md#5-validation-gates) passed. No mutation-capable release while a blocking defect or untested required safety assumption remains. Unsupported environments must fail safely and be documented.

## 0.2 — Background checks

- [ ] Make read-only checks quota-aware and fair across large registries, bounded in time and requests; use conditional HTTP where useful, preserve explicit rate-limit/network error reporting.
- [ ] Add opt-in user systemd timer/service with absolute executable path, documented interval (six hours initially proposed), start/stop/status and removal instructions; no persistent daemon or root.
- [ ] Aggregate available updates into a desktop notification, persist deduplication state, avoid repeated unchanged or misleading notifications; never install without explicit consent.
- [ ] Add portable export/import of source configuration with version validation, conflicts handled explicitly and no implicit installation/trust authorization.
- [ ] Test timer, notification and registry concurrency, offline/rate-limited behavior, large registries, update/reset/removal and clean mutable GNOME plus Bluefin or comparable atomic desktop.

Release gate: core mutation release gates remain satisfied; unattended checks never mutate extension files and notifications are demonstrably deduplicated.

## 1.0 — Stable product

- [ ] Stabilize documented CLI and state/configuration contracts, migration and failure behavior; decide and document machine-readable output/exit-code contract for automation.
- [ ] Validate installation and upgrade of Extstream itself from released artifacts/Homebrew, including clean host, exact hashes, notices, version/tag and release/upgrade recovery procedure; real x86-64 and ARM64 host tests before advertising those platforms as supported.
- [ ] Complete recorded compatibility matrix (GNOME versions, mutable/atomic desktop, filesystem, session mode, architectures); unsupported/untested combinations clearly distinguished.
- [ ] Review security/threat model, resource limits, parser and network failure handling, dependency advisories and licenses, external-writer limitations, crash recovery and documented activation/settings limitations; resolve blocking findings with regression tests.
- [ ] Complete user documentation for setup, upstream package requirements, consent, timer, migration, recovery and uninstall/tracking semantics.
- [ ] Run full end-to-end regression, locked CI and release preparation; record final review and release acceptance evidence; publish 1.0 only after required gates and maintainer release authorization.

## Completion and scope control

1. Work in dependency order: B/C → D → E → 0.2 → 1.0. Runtime experiments can proceed independently; do not ship operations before their gates. Use one focused PR per logical change.
2. Follow [AGENTS.md](../AGENTS.md): complete-codebase and diff review, recorded severity and evidence, resolve blocking findings, strict locked CI and squash merge. Never mark a task complete solely because code exists or CI is green.
3. Any new mandatory task must identify the unmet acceptance criterion or blocking finding; record its reason here. Do not keep adding optional improvements to the release gate.
4. GUI (GTK4/libadwaita), additional providers, catalog, extension configuration UI, source builds, system extension management, daemon and silent installation are not prerequisites for stable CLI 1.0. Revisit optional scope separately after core stability; several are explicitly outside project scope.

1.0 is complete when the required checklist and applicable integration gates have evidence, no blocking findings remain, and the supported product is released with accurate documentation. Future maintenance is not a reason to defer that milestone.
