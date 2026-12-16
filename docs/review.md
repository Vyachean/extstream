# Technical review evidence

This index describes the maintained state after the 1.1.2 publication and formula recovery. Historical source reviews, findings, dispositions and exact-revision evidence remain available in the [complete review archive at 79c00d2](https://github.com/Vyachean/extstream/blob/79c00d261e39a80fce4f9133cd467fcbcf6a5332/docs/review.md). That chronological archive is not a current backlog or a security audit. This review updates factual documentation drift against the 1.1.2 source and its recorded CI/release evidence; it does not certify runtime behavior beyond those observations.

## Current review index

- [Design and scope](design.md), [security and trust model](../SECURITY.md), [CLI/state contract](cli-contract.md), [tested environments](compatibility.md).
- [Maintenance review](maintenance-review.md), [performance measurements](performance.md), [GNOME integration and release safety](gnome-integration.md).
- [Release workflow and recovery](releasing.md).
- [Current issue tracker](https://github.com/Vyachean/extstream/issues?q=is%3Aissue+is%3Aopen) is the authoritative backlog. Do not reopen a historical finding without evidence that it remains relevant.

## Accepted stages

| Stage | Reviewed changes and acceptance |
| --- | --- |
| Technical stabilization | [PR #69](https://github.com/Vyachean/extstream/pull/69) |
| Guided install, quota accounting, lifecycle and notification health | [PR #71](https://github.com/Vyachean/extstream/pull/71), [full CI](https://github.com/Vyachean/extstream/actions/runs/48044208849), [native preparation](https://github.com/Vyachean/extstream/actions/runs/48044208906) |
| Deterministic request tests and registered GNOME scenarios | [PR #72](https://github.com/Vyachean/extstream/pull/72), [full CI](https://github.com/Vyachean/extstream/actions/runs/48061281900), [native preparation](https://github.com/Vyachean/extstream/actions/runs/48061282022) |
| Release automation and authenticated re-trust coverage | [PR #73](https://github.com/Vyachean/extstream/pull/73), [full CI](https://github.com/Vyachean/extstream/actions/runs/48280659390), [native preparation](https://github.com/Vyachean/extstream/actions/runs/48280659353) |
| Published 1.1.1 | [exact source CI](https://github.com/Vyachean/extstream/actions/runs/48385809357), [publication](https://github.com/Vyachean/extstream/actions/runs/48396279053), [release](https://github.com/Vyachean/extstream/releases/tag/v1.1.1) |
| Published formula | [PR #76](https://github.com/Vyachean/extstream/pull/76), [full CI](https://github.com/Vyachean/extstream/actions/runs/48397287414), [HTTPS install and upgrade on both architectures](https://github.com/Vyachean/extstream/actions/runs/48397287371) |
| Release merge-SHA recovery fix | [PR #77](https://github.com/Vyachean/extstream/pull/77), [full CI](https://github.com/Vyachean/extstream/actions/runs/48478094160), [native preparation](https://github.com/Vyachean/extstream/actions/runs/48478094175), [main CI](https://github.com/Vyachean/extstream/actions/runs/48479745443), [non-publishing rehearsal](https://github.com/Vyachean/extstream/actions/runs/48479745481) |

## Accepted scope and remaining limits

- [#51](https://github.com/Vyachean/extstream/issues/51) is closed as completed. Its request and CLI failure evidence does not guarantee that every source or shared anonymous GitHub quota will always be available.
- [#67](https://github.com/Vyachean/extstream/issues/67) is closed as completed. The accepted implementation is recorded in [PR #81](https://github.com/Vyachean/extstream/pull/81), with full CI [49633383584](https://github.com/Vyachean/extstream/actions/runs/49633383584) and native preparation [49633382657](https://github.com/Vyachean/extstream/actions/runs/49633382657). Acceptance evidence includes live GNOME Shell notification title/body, aggregate update names with UUID fallback, and deduplication. Persisted state recovery has deterministic unit-test evidence; separate live GNOME recovery and pixel assertions were not performed.
- [#70](https://github.com/Vyachean/extstream/issues/70): uninterrupted one-dispatch publication and formula integration remain unverified. Version 1.1.2 published successfully, and its formula-only PR [#85](https://github.com/Vyachean/extstream/pull/85) passed exact-head CI and native preparation before automatic merge during recovery. The original run's interruption and complete recovery are documented in [releasing.md](releasing.md); recovery does not establish uninterrupted completion.

Physical Bluefin mutation, ARM64 GNOME session behavior and actual power-loss durability are not certified. No independent security audit. Full review and exact-revision acceptance remain mandatory for subsequent changes.

## Post-1.1.2 review digest

Reviewed the tracked Rust library, CLI, integration/unit tests, Cargo manifest and lockfile; GitHub workflows; release and host-fixture scripts; Homebrew formula; systemd templates; and project documentation. The review considered module boundaries, GitHub source identity and digest checks, archive validation and limits, subprocess inputs/environment, optional token handling, XDG ownership and locks, transaction/recovery boundaries, GNOME-owned pending ingestion, notification authorization, quotas/backoff, CLI guidance, dependency/license controls, and fixture coverage. No first-party `unsafe` block or confirmed functional defect was found in this review. That is a source review result, not an independent security audit or a claim that untested hosts are safe.

| Severity | Finding and evidence | Impact / disposition |
| --- | --- | --- |
| Medium | **Observed:** `docs/extension-publishing.md:5`, `docs/user-guide.md:16`, `docs/cli-contract.md:3` and `docs/background-checks.md:3` characterized shipped install/update/lifecycle commands as under development or unpublished. `README.md:58` described publication status as unresolved despite its 1.1.2 version note. This is contradicted by the 1.1.1/1.1.2 release records and implemented CLI. **Reproduction:** compare those statements with the published release tags and commands in `src/main.rs`. | **Inferred impact:** users could choose an obsolete tag or believe available commands are unavailable. Corrected the introductions and retained older-version caveats. |
| Medium | **Observed:** `docs/compatibility.md:3` called 1.1.1 current and contained no 1.1.2 acceptance evidence. **Reproduction:** exact source CI 49642916418, native publication 49644597546 (8/8), tag v1.1.2, formula head CI/native 49717607967/49718701994, merge `ddc5993d1e53644ba7a9f07280b6dcce59053f03`, and final CI 49719229599. `docs/releasing.md:21` distinguishes the initial 404 from successful original-run recovery. | **Inferred impact:** current distribution evidence and limits were hard to establish. Added exact evidence and recovery distinction. No physical Bluefin mutation or ARM64 GNOME runtime is inferred. |
| Low | **Observed:** `docs/maintenance-review.md:3` and `docs/gnome-integration.md:3` presented 1.1.1 as current; the former described closed #51/#67 as residual. `docs/design.md:37` said digests were checked “where available,” despite the required published SHA-256 for new downloads; `SECURITY.md:5,21` referred to publication status generically and design requirements as “planned.” **Reproduction:** compare the text with `src/github.rs` candidate digest handling and current published release evidence. | **Inferred impact:** stale status and imprecise integrity policy could confuse maintainers. Updated current introductions and policy wording while retaining chronological version notes and recovery caveats. |

### Architecture, trust and validation observations

- The implementation retains a CLI/library structure with focused GNOME transport modules and separates native pending delivery from the legacy offline transaction path. No concrete maintainability defect justified module extraction; large files were not split speculatively.
- Trust checks bind selected GitHub repository/owner/release/asset identities and published digest; redirect credential handling and catalog identity are explicit. ZIP processing is bounded by compressed/expanded size and entry count, rejects unsafe layouts/types, and stages before publication. GitHub and host subprocesses have bounded request/process behavior. No upstream package code is executed.
- Registry/background state use XDG paths and locks; transaction journals classify observed trees and preserve unknown states. GNOME performs later pending ingestion, which is not transactional and creates no rollback backup. Authorization observations are point-in-time and do not lock out same-UID external writers or a concurrent graphical login. Power-loss durability is unproven.
- Tests use local hostile-archive, identity, transaction and interruption fixtures. Registered Fedora GNOME 51 CI covers synthetic installation/delivery, notification and selected ingestion/error cases; this is a CI VM, not a physical desktop. ARM64 CI is native build/test evidence, not an ARM64 GNOME session. Tests do not establish real power-loss recovery or every filesystem/host environment.
- Cargo dependencies are locked; CI pins actions and includes Rust 1.89 MSRV, advisory, native build and release-assembly gates. No dependency/license change is proposed here. The full required checks must succeed on the exact ready-for-review revision; this checkout environment has no `cargo`, so the Rust format, Clippy, test, MSRV and advisory commands could not be run locally. Python release-script tests are recorded separately in the change summary.

No concrete functional defect is being reported for a separate product change. Historical issues #51 and #67 remain closed; #70 remains a separate release-automation validation limit and was not exercised by launching another release.
