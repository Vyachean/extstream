# Technical review evidence

This index describes the maintained state after the 1.1.2 publication and formula recovery. Historical source reviews, findings, dispositions and exact-revision evidence remain available in the [complete review archive at 79c00d2](https://github.com/Vyachean/extstream/blob/79c00d261e39a80fce4f9133cd467fcbcf6a5332/docs/review.md). That chronological archive is not a current backlog or a security audit.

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
