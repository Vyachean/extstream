# Stage review: read-only discovery and package validation

Reviewed 2026-12-06, candidate commit [18037fc](https://github.com/Vyachean/extstream/commit/18037fcfef0aab2c7d840d51c38257bb8387e773). Source review, not an independent security audit. The preceding locked CI passed 19 tests, formatting, Clippy and build ([run](https://github.com/Vyachean/extstream/actions/runs/47625513854)).

## Findings and dispositions

| Severity | Finding | Disposition |
| --- | --- | --- |
| High (release gate) | No advisory audit of resolved dependencies. | Add RustSec CI, deny warnings by default; review results before merge. No advisory exemptions. |
| High (maintenance gate) | Declared Rust 1.89 MSRV is not enforced. | Add locked tests on 1.89.0; adjust the claim only based on evidence. |
| Medium | API response bound applied by network caller but not public parse functions; archive size policy duplicated. | Enforce bounds at parser entry and share package compressed limit. |
| Medium | Missing regression tests for corrupt payload, duplicate required metadata, entry-count and compressed-size boundaries. | Add targeted tests. Expanded-byte limit and malformed central-directory resource consumption still require stress tests. |
| Medium | Live discovery, TLS behavior, redirect rejection, rate limiting, and real release assets are not integration-tested. | Required before enabling remote downloads; fixtures alone cannot establish network correctness. |
| Medium | Discovery does not persist a trusted source or bind a selected asset to a repository in state; latest-release selection is not an ordering policy. | Do not treat discovery output as permission to install. Bind repository, owner, release and asset identity before download; enforce version policy before update. |
| Low | CLI usage did not clearly document all command forms. | Replace with explicit usage. |

## Architectural review

Keep the single Cargo package and three domain modules; no provider trait, async runtime, service framework or GUI code yet. The CLI orchestrates read-only operations and the library owns validation. Introduce a stronger validated-package type only when staging requires it; ensure staging uses exactly the verified bytes and the same path rules/parser. Do not use a second streaming extractor or reopen a user-controlled file after validation. Avoid duplicating security policy constants. The source identity and archive verification layers establish consistency and integrity, not publisher trust or safety of executable extension code.

## Dependencies and security

The manifest has five direct dependencies; the lockfile has 104 package entries including target-specific and build dependencies. `zip` 9.9.0 is newer than fixes for [RUSTSEC-2026-0548](https://rustsec.org/advisories/RUSTSEC-2026-0548) and [GHSA-h5xf-qc2v-94w6](https://github.com/zip-rs/zip2/security/advisories/GHSA-h5xf-qc2v-94w6). The code rejects symlinks and validates local/central headers; it never calls the extraction APIs. This does not establish absence of other vulnerabilities. The archive entry count is checked after central-directory parsing; the compressed input cap limits input size but is not a proven bound on parser allocations or CPU. Stress tests, fuzzing and the complete advisory/license review remain required before release. No new runtime dependency is introduced by this review.

## Remaining gates

- Verify the new locked CI including MSRV and advisory audit; review and resolve failures rather than silently suppress them.
- Exercise live GitHub discovery and representative real GNOME ZIPs. Verify rate limits, redirects, timeouts, resource bounds and the download trust boundary before adding remote package retrieval.
- Validate GNOME integration and filesystem recovery as documented in [gnome-integration.md](gnome-integration.md) before implementing or shipping installation.
- Add deterministic fault and adversarial tests where new trust boundaries are introduced. No performance or security certification is implied by passing the current test suite.

## Review follow-up

The locked [CI run 47625828860](https://github.com/Vyachean/extstream/actions/runs/47625828860) passed formatting, Clippy, 24 tests, build and Rust 1.89.0 tests. The advisory job was not yet complete when checked.

The follow-up adds an expanded-size rejection test, a truncated-archive sweep, a separate network integration job (not a unit-test dependency), and a lockfile license inventory. The live integration job uses two public upstream repositories and two pinned release assets, with expected SHA-256 claims from their GitHub release metadata: [Layout-aware App Search v0.1.0](https://github.com/Vyachean/gnome-extension-transcode-searchapp/releases/tag/v0.1.0) and [AppIndicator v66](https://github.com/ubuntu/gnome-shell-extension-appindicator/releases/tag/v66). Their upstream metadata declares GNOME 51. The CI downloads are test setup only, not the Extstream downloader, and no extension is extracted or executed. Network-dependent smoke tests can fail due to external availability or asset changes; investigate rather than weakening the checks. The license inventory is input to a manual review, not a compatibility verdict. No claim of successful integration or completed license review is made until results are inspected.

## Stage 4 — verified release retrieval

Candidate [5b65985](https://github.com/Vyachean/extstream/commit/5b65985ec358c7df3e5a256226127159e0a6877b). Full-source review and the stage diff; no independent security certification.

- **High, security boundary:** require a pinned repository and owner, explicit stable release and asset ID and digest. Recheck repository and asset membership/digest before and after retrieval; compare downloaded length and SHA-256, and run the existing package validator. This is consistency, not publisher authentication or an atomic snapshot of GitHub. Never infer update ordering from latest release.
- **Medium:** use fixed API endpoints, disable automatic redirects and accept one 302 to exact HTTPS GitHub asset CDN authorities only. Reject fragments, backslashes, excessive redirect URLs, alternate hosts and ports, and do not include signed CDN URLs in application error chains. No credentials are forwarded. GitHub documents 200/302 for [release asset retrieval](https://docs.github.com/en/rest/releases/assets#get-a-release-asset). The allowlist intentionally fails closed if GitHub changes delivery hosts.
- **Medium:** limit each HTTP request to 20 seconds according to the HTTP client timeout semantics; total operation includes multiple requests. Bound downloaded bytes by approved size and package limit; no disk writes. Offline loopback tests exercise exact, short and oversized bodies, forbidden redirects and HTTP errors. Redirect policy is also tested independently. Live network timeout and DNS failure tests, broader malformed-response tests and parser CPU/memory stress remain outstanding.
- **Architecture:** reuse the existing provider and validator. No new dependency, module, service or provider abstraction. CLI accepts explicit IDs as a development verification command; normal user selection and persistence belong to the next stage. Verified bytes are discarded for now; future staging must consume exactly the validated bytes, not download again.
- **Evidence:** bootstrap [CI 47626818462](https://github.com/Vyachean/extstream/actions/runs/47626818462) passed stable checks (28 tests), Rust 1.89 and real GitHub retrieval plus validation of both pinned bundles without curl. The advisory job was not yet complete at review time. The follow-up adds further negative tests and redaction hardening; verify final locked CI before merge. Prior license inventory remains applicable (no lockfile changes). Release remains blocked on GNOME and filesystem integration gates.

Follow-up [CI 47627006298](https://github.com/Vyachean/extstream/actions/runs/47627006298) passed 30 tests, Clippy, build, MSRV, integration and license inventory. The RustSec job was still running when observed. Applied the exact rustfmt corrections from this run and removed the temporary formatting diagnostic; strict CI must pass on the resulting commit before merge.

## Stage 5 — local source registry

Reviewed candidate [7b2a2e5](https://github.com/Vyachean/extstream/commit/7b2a2e5f4b2b26421532c70b91c455c2c8cdab2f) and follow-up changes against the existing source, network, package and CLI boundaries. No independent audit or real GNOME mutation test.

- **High, trust:** registration must not equate source approval with installed state. Discover an archive UUID using the same digest/ZIP checks, show verified release metadata and the UUID, require explicit confirmation, and reject duplicate UUIDs rather than overwrite a pin. The follow-up persists the name/tag from the rechecked release and rejects changes to selected metadata during retrieval. Version ordering, catalog ownership and system UUID collision checks remain mandatory before installation; no existing extension is adopted by registration alone.
- **Medium, filesystem:** one private versioned JSON file, bounded parsing and validated identity types, lock held across read-modify-write. Use Rust 1.89 std File::try_lock rather than adding a crate. Stage in the same directory, flush data, rename and sync directory. Refuse non-private/nonregular/symlinked or multiply-linked state paths. An open reader can legitimately see an unlinked old inode during atomic replacement. Report directory-open/sync failure after rename as potentially committed. State paths and parent directories are trusted to the same user; this is not a defense against a malicious same-UID writer. No claim of power-loss durability for newly created ancestor directories. Filesystem crash fault tests remain required for the later installation backend.
- **Medium, UX:** add defaults to no on confirmation, displays selected source and verification limits; explicit GNOME major input is a prototype choice until host version detection is validated. Exact asset name is the initial future selection rule, not a guess at newer versions. Remove unknown UUID without creating a registry; remove never touches extension files.
- **Architecture:** one new module (`state.rs`), no runtime dependency or lockfile change, no database or service. Existing package validator is shared by registration and pinned verification. Keep CLI orchestration straightforward; split only if actual complexity warrants it.
- **Tests:** initial [CI 47627859979](https://github.com/Vyachean/extstream/actions/runs/47627859979) passed stable checks (35 tests), real source registration/list/removal, and license inventory. Added regressions for invalid persisted identities, oversized state, cancellation, and release/asset rename during retrieval. Final locked CI required. Malicious same-UID interference and power-loss persistence are explicitly outside the current test coverage.

The first review follow-up CI reported a Rust ownership error when returning a release tag while the asset was still borrowed. Corrected field evaluation order, applied CI rustfmt suggestions and restored strict formatting checks. Re-run all gates before merge.
