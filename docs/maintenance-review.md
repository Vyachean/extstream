# Maintenance review: integration, CLI and request budget (#49–51)

## Setup migration

The published v1.0.0 has only service/timer templates; it has no shipped handler. PR #54 recognizes that exact old service and the unchanged timer, creates missing known descriptors, refuses custom files and never resumes a paused timer. Evidence includes CI 47872697877. Current templates are byte-checked and unchanged files avoid reload when registered. A future release changing the handler or descriptors must freeze the exact published predecessors, add them to the per-file allowlist and test interrupted/mixed-version upgrades before publishing; no speculative migration framework or acceptance of arbitrary older bytes. Existing systemctl stop/disable and documented removal suffice; do not add a second scheduling manager. Partial files and conflicts are not proof of a valid registration.

## Command/session matrix

- `install URL`: native fresh installation/adoption in graphical session, with existing explicit trust selection; offline path retains its own checks.
- `update UUID`: dispatch to native when Shell is observed, otherwise legacy offline path; both independently authorize the session. Failure to observe Shell does not establish offline eligibility. The same decision applies to dry run.
- `update` without UUID: GNOME 51 Wayland only; batch uses the native coordinator, not a series of offline replacements.
- UUID install, rollback and recovery: legacy operation-specific offline authorization; read-only previews may inspect a graphical session without mutating files. Ambiguous/unsupported hosts fail closed.
- `retrust UUID`: explicit pin-only exception; GNOME 51 Wayland and verified candidate, no extension delivery.

Deduplicate the single-UUID dispatch without unifying incompatible native/legacy guarantees. Existing real GNOME fixture, offline lifecycle and invalid-bus CLI tests remain required. No new activation or lifecycle code.

## Request accounting

Static successful-path request accounting (not a measured live HTTP benchmark): ordinary discovery/check 3 API requests (repository before/latest/repository after), native delivery 14 (old pin 3, verified download 5, old + target final checks 6); full discovery plus delivery 17, excluding a possible CDN request and GNOME catalog traffic. Prepared delivery rechecks both pins twice (12 API requests; preview 6). A normal background run has a 30-request shared cap and six-request observed-quota reserve, with a maximum ten sources per batch. Manual native batch previously reset its Checker per source and used a separate discovery connection. Reuse one Checker and a bounded budget of 17 API requests per selected source (at most 256 sources / 4352 requests) for manual batch discovery, preparation and delivery, including explicit dry runs. A fixed 60-request batch cap would repeatedly stop at early unchanged sources in large registries, so it is not retained. The observed API quota guard remains authoritative and may stop the batch earlier. Report the interrupted UUID on budget/network/quota failures; per-UUID updates can handle remaining sources. No unsafe caching across consent or transaction boundaries. The deterministic budget test models four completed 17-request deliveries, 25 unchanged source discoveries, the registry limit and quota refusal; it does not instrument actual HTTP traffic. No throughput improvement claimed until measured on representative live runs. Retain exact identity rechecks, rate-limit guards and all existing tests. No speculative removal of security checks.


## Live request measurement follow-up

An ignored test-only ureq middleware counts actual API and CDN request dispatches on a successful read-only sequence using the existing historical pinned source and a second real public repository. It times discovery plus verified candidate retrieval and final pin checks, then two further checks using the same pool. It also tests the observed-quota guard before delivery without spending extra live quota. The CI step runs only for full checks; no runtime instrumentation, extra dependency, persistent telemetry or secret/URL logging. It counts application HTTP requests, not TCP/TLS retransmission or GitHub server-side quota accounting. Exact results and limitations must be recorded from CI; simulated quota exhaustion is not a real 429 or throughput benchmark for a large registry.

Measured on [CI 47889103073, rust job 146874145411](https://github.com/Vyachean/extstream/actions/runs/47889103073/job/146874145411) at cf674be: 17 API requests and one CDN dispatch for the full read-only update-verification sequence, 5577 ms; six further API requests for two checks, 1846 ms. Simulated insufficient quota blocked delivery before another request. This is one successful sample, not a controlled comparison against 1.0.0, a large-registry throughput test or a real rate-limit response. No reduction of verification calls or caching is justified by these measurements. The expanded mixed/partial migration fixture also passed on the real GNOME host before a later unrelated missing-release assertion failed.
