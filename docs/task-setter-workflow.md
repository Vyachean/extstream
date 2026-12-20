# ProPR task setter workflow

This document guides the repository's manager-architect when setting and reviewing work through ProPR. The manager-architect owns task setting and semantic acceptance. ProPR executors (GPT/Codex) implement the accepted contract. GitHub Actions verifies exact revisions. Executor requirements and repository-wide merge gates remain in [AGENTS.md](../AGENTS.md).

By owner decision on 2026-12-20, the manager-architect may start a stable release of verified changes already on `main` only after full CI is green on that exact `main` revision, using the documented **Release** workflow (`release-plan.yml`, `publish=true`) and following [docs/releasing.md](releasing.md). This authority also permits merging only the release-generated version-only and formula-only PRs after the exact-head gates required there pass. Do not make hand-made tags, move or overwrite tags or assets, change repository settings or protections, bypass required checks, or retry blindly; follow “Recover an interrupted release” for recovery. Owner-authored PRs remain outside this authority and are not merged by the manager.

## 1. Start from the observable goal

State the concrete outcome a user or maintainer should observe. Read the relevant current documentation and implementation, identify the owning boundary, name behavior that must be preserved, and state what evidence would prove the outcome. Prefer a coherent fix at the owning boundary; do not prescribe a point fix when the evidence shows an architecture problem.

## 2. Establish issue readiness before `AI`

An issue is ready only when it includes:

- The baseline commit SHA and observed current behavior.
- A resolved contract with no remaining architecture choice for the executor.
- One coherent increment, its merged prerequisites, and named overlapping work that could conflict.
- Acceptance criteria, each paired with the cheapest check that could falsify it. Use actual repository checks: the `rust` job runs the release-planning/package Python suite, `bash scripts/test-manual-install.sh`, `bash scripts/test-propr-setup.sh`, `cargo +stable fmt --check`, `cargo +stable clippy --locked --all-targets -- -D warnings`, `cargo +stable test --locked`, and build. The full CI workflow also has `integration`, `msrv` (`cargo +1.89.0 test --locked`), and `advisories` (`cargo audit --deny warnings`). Use the relevant named test or command for each criterion; don't imply every check covers every behavior.
- An explicit “no release/version bump” statement for ordinary work.

Research issues must specify the decision to inform, method, bounds, deliverable, and stop condition. If material input is missing, do not apply `AI` yet. Do not copy `AGENTS.md` into an issue; link to it where executor requirements matter.

The full `.github/workflows/ci.yml` jobs are `rust`, `integration`, `msrv`, `advisories`, `filesystems`, `gnome_51`, `live_packages`, `live_tracking`, `live_discovery`, and `licenses`. Draft PRs skip some full checks; skipped jobs are not evidence. Use the actual required jobs for the PR state, and consult [AGENTS.md](../AGENTS.md) for the repository merge gate.

## 3. Use ProPR mechanics carefully

Apply the `AI` label only after readiness is established; add a model label if the repository's process uses one. Treat `AI-processing`, `AI-done`, and `propr` as integration state, not evidence of acceptance.

Every owner comment on a ProPR PR launches a follow-up run. Put actionable corrections there, beginning `Manager review: ...`. Put informational notes on the issue or start the PR comment with `<!-- propr-ignore -->` on its own line. Use slash commands only after verifying that they work in this repository. Never push to ProPR branches.

## 4. Run a completion-first cycle

Resolve release or security blockers first, then accept existing work before admitting new work. Route CI failures using the actual failed job and step evidence. Admit independent, non-overlapping issues only when their contracts are ready and prerequisites merged. Defer discretionary work when acceptance is backed up. Deduplicate triggers and corrections by issue and head SHA. End the cycle when no useful work is authorized.

## 5. Review the exact current head

Review the live head SHA, not a stale diff. Confirm the goal is achieved, the change fits documented scope and architecture, mechanisms and dependencies are justified, tests would detect an incomplete implementation, and documentation is current. Check GNOME Shell 51 constraints where relevant. A green check does not override a semantic defect.

## 6. Send bounded corrections

Classify each finding as an implementation defect, missing test, documentation drift, new design decision, or invalid assumption. For the first three, send a bounded correction request with exact evidence and the expected proof. For a new decision or invalid assumption, resolve the contract before asking for implementation. Before a second recurrence of the same failure, reassess the cause, contract, and proof method. Route environment and CI infrastructure problems to their owner rather than treating them as executor defects.

## 7. Merge and establish completion

Squash-merge only after semantic acceptance and all required checks are green on the exact final head, with the branch up to date against `main`. Immediately before merging, recheck the live head SHA and checks, and merge the reviewed SHA. Do not enable auto-merge. Do not merge owner-authored PRs. A merge is not completion while any acceptance criterion remains unverified. The manager may merge release-generated version-only and formula-only PRs only under the authority and gates in the release decision above.

## 8. Report briefly

Report merged work with its head SHA, work sent back with findings, and newly dispatched work. List owner-only items separately: real GNOME-session verification and blockers with the condition needed to resume. Keep the report tied to observed evidence and unresolved acceptance criteria.
