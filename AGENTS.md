# Agent guidelines

Manager-architects setting ProPR work follow [docs/task-setter-workflow.md](docs/task-setter-workflow.md).

Read README.md, docs/design.md and SECURITY.md before making implementation changes.

- Preserve the project scope: upstream updates for user-installed GNOME extensions.
- Prefer clear, small Rust modules and synchronous code; do not introduce a daemon, plugin framework or extra abstraction without a concrete requirement.
- Forbid unsafe in first-party Rust. Never run upstream scripts, bypass validation, or require root.
- Do not invent GNOME behavior: verify interfaces against upstream documentation/source and test the intended environment.
- Use deterministic tests with local fixtures for hostile archives, source mismatches and interrupted installations. Do not require live GitHub or a GNOME session for unit tests.
- Once a Cargo project exists, run available local `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` checks before handoff. If a required local tool or host is unavailable, report the exact blocker and use the corresponding repository CI on the exact final revision; do not treat an unrun check as passing.
- Keep user-facing documentation accurate about implemented versus planned features. Record unresolved security and compatibility issues explicitly.
- Keep changes focused and reviewable. Executors must not publish releases or change repository settings unless requested; the manager-architect's release authority is defined in [docs/task-setter-workflow.md](docs/task-setter-workflow.md).

## ProPR Rust environment

In ProPR, prepend `export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"` in every independent shell invocation running Rust commands. Verify `cargo --version` and `rustc --version` against the manifest MSRV before building. Hook exports do not persist into agent shells; never silently use system Rust.

## Mandatory executor self-verification before handoff

The implementing agent owns verification, not just implementation. Before reporting a task or follow-up as complete, reread the acceptance criteria and inspect the actual final diff against the current base, perform a self-review of the complete affected paths (including callers, tests, docs, and error paths), and correct material findings. Verify every requested scenario, including negative cases and the actual CLI dispatch path. Check the committed tree for unintended files, generated artifacts, stale base content and unrelated changes. A successful commit, opened PR, or plausible test by inspection is not completion.

For Rust changes run `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`, and `cargo test --locked`, plus relevant local integration, script syntax and regression checks. For release automation or changes affecting its inputs, run `PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s scripts -p 'test_*.py'`. Run `git diff --check` and inspect the staged/committed diff. Do not claim that a command passed unless it actually ran against the stated revision. If the local environment lacks a required tool or host, use the corresponding repository CI on the exact committed head instead. A missing local tool is not a waiver of the check.

Open or update a PR as needed to obtain CI evidence; a PR awaiting required CI is work in progress, not a completed handoff. Inspect failed job logs, diagnose and fix implementation or fixture defects, rerun the affected checks and required final-head gates, and verify the new results yourself. Do not hand routine compilation, formatting, test failures or missing acceptance coverage to the manager to discover. Do not suppress, skip or weaken checks to obtain a pass. If the agent cannot access CI results, lacks a required permission, or encounters an external blocker it cannot resolve, report the precise blocker and mark verification incomplete rather than claiming success. Avoid unbounded retry loops.

The handoff must identify the final commit SHA, self-review findings and their disposition, exact commands and outcomes (or CI run/job links), acceptance scenarios covered, and any remaining limitations. All required checks must pass on the final ready-for-review revision; any subsequent change invalidates stale verification. Independent manager review and the merge gate below remain mandatory.

## Mandatory review gate

Before merging a completed functional stage, review the complete current codebase and the proposed diff, not just CI results. Examine architecture and unnecessary abstractions, correctness and error paths, security/trust boundaries, dependency and license changes, resource limits, regression risks, UX, documentation and test coverage. Record concrete findings with severity, fix material issues and add regression tests. Run the locked CI suite, declared minimum Rust version check and dependency advisory audit; do not merge while relevant checks fail or blocking findings remain. Distinguish confirmed defects from risks and untested assumptions. Do not claim a security audit or runtime guarantee from a source review alone.

Use one focused PR per completed functional stage; group related implementation and tests instead of making a PR for each helper. Work on independent components in parallel while CI is running; do not build on unresolved correctness/security blockers. Follow roadmap issue acceptance criteria without requesting repeated approval for routine steps. Keep intermediate commits reviewable. Run fast Rust and local integration CI on draft changes. Full CI runs on ready-for-review PRs, main pushes, scheduled runs and manual dispatch (including a draft branch). Use manual full CI for runtime investigation before a PR is ready. Skipped draft jobs are not acceptance evidence. Confirm every required full CI job actually succeeded on the final ready-for-review revision, not merely that a draft run was green. Run full native release preparation on that same final revision (or explicitly dispatch it). A skipped draft release job is not evidence of successful native builds. Squash merge only after full review, strict CI, actual native builds and assembly succeed on the final revision. Runtime and security gates still apply before exposing mutation or publishing.


## Release-only automation

A maintainer's explicit **Release** dispatch with publication enabled may automate only the exact deterministic version-marker changes and the formula generated from the actual published assets. This is not authorization to merge other product changes. Require full CI and native preparation on the exact candidate head via explicit dispatch, then the normal GitHub squash merge without admin/protection bypass. Verify the resulting parent and entire tree and require full CI on the exact merged main revision (push or explicit main dispatch); the standard GitHub token does not automatically trigger push CI. Retain all actual native release and published HTTPS formula checks on both architectures. Stop on stale revisions, unexpected changes, missing permissions or required review. Read-only rehearsal is the default; no publication merely to test automation. See docs/releasing.md for recovery and outstanding validation limits.

## Companion TypeScript increment

The companion's only TypeScript authorities in this increment are `companion/config.ts` and `companion/poll.ts`. Their checked-in TypeScript 7 emit remains at the original runtime paths `companion/config.js` and `companion/poll.js`; do not hand edit these outputs. Use the Node 24 version in `.nvmrc`, then run `npm ci --ignore-scripts` and `npm run check` to verify the pinned toolchain, GNOME 51/GJS declarations, strict typecheck (source and Node test projects), type-aware Oxlint, Oxfmt, deterministic emit/drift checks and the typed poll and drift tests under `tests/`. These npm tests are not part of the offline Python discovery. The drift checker rejects missing or changed outputs and any additional TypeScript source until the mapping is deliberately reviewed. The other six JavaScript modules remain the explicit legacy allowlist: `extension.js`, `prefs.js`, `preferences-ui.js`, `client.js`, `install-link.js` and `install-link-app.js`. Keep generated output disjoint from that legacy list and preserve the canonical bundle member names and order. Node is development/CI tooling only; Rust packaging, installs and consumers use the checked-in emitted JavaScript.

The next companion migration increments may convert one bounded group from that legacy allowlist at a time, add its actual GNOME declarations and focused behavioral tests, then extend the source/output mapping and generated-file drift checks. Do not claim those six modules are migrated until their source authority and strict tests are present.
