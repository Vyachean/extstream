# Product and technical design

Status: source-reviewed design; runtime behavior and transaction guarantees remain subject to the [technical validation plan](gnome-integration.md).

## Purpose and scope

Extstream tracks releases of user-installed GNOME Shell extensions at explicitly selected upstream sources. It complements GNOME's extension tools: it is not a catalog, a source build system, a package manager for system extensions, or a replacement for the official update service. The companion GNOME Shell extension provides a source-management preferences window and native pending-update indication; the Rust CLI retains all trust, verification, delivery and registry responsibilities. See the [companion design contract](companion.md).

## User experience

1. Add an upstream repository URL. Display its identity and let the user explicitly accept the source and select a release asset if discovery is ambiguous.
2. Install a compatible release or adopt an existing user extension after confirming its UUID and source. For an already registered UUID with trusted local files, offer keep/adopt before GitHub release discovery; replacement still requires fresh verification and explicit informed confirmation. Never silently take ownership of another updater's extension.
3. Check periodically without a resident daemon. Aggregate available updates into a desktop notification; avoid repeated notifications for unchanged results.
4. Show installed and candidate versions, release notes, compatibility and verification status. Download and validate before delivery. Explicit manual invocation authorizes routine newer releases from verified installed baselines, while adopted/rolled-back baselines and recovery require confirmation. Unattended delivery requires separate per-source consent.
5. Keep any existing legacy backup; native GNOME ingestion does not create a new rollback backup. Report installed and pending files separately from activation state, and offer conservative exceptional recovery. Never force a GNOME Shell restart.
6. Removing a source stops tracking without uninstalling the extension.

CLI: guided install, add, list, status, check, update, rollback, remove, doctor, export, import, mode, setup, pause, resume and unsetup, with optional background checks. Preserve the [CLI and state contract](cli-contract.md), including 0/1/2 exit statuses and versioned source-only export as the initial machine-readable interface. Other output is human-readable. An imported source list is not an implicit authorization to install code. The portable format carries only exact upstream pins, separate from local state; verify the selected source(s), require fresh consent and catalog absence, then atomically add nonconflicting registrations. No transferred local provenance or installation permission. The companion adds a versioned JSON read contract for source and pending-delivery status; it invokes existing guided CLI flows for changes and never edits state files.

## Architecture

Use a small Rust project, with a shared library for domain logic and a CLI as the initial interface. Prefer synchronous operations and bounded resource usage. Introduce abstractions only for demonstrated boundaries: upstream release retrieval, extension metadata and validation, local state, and GNOME installation/recovery.

- First provider: public GitHub Releases. Use published ZIP assets, not arbitrary source archives or build scripts.
- Persist versioned state using XDG directories; write atomically and lock concurrent mutations.
- Bind tracking to repository identity, extension UUID and an unambiguous asset selection rule. Never guess source ownership from metadata alone.
- Treat version labels and tags as opaque unless an ordering rule is established. Do not silently downgrade or accept prereleases by default.
- Use bounded timeouts, download size limits and controlled redirects. GitHub documents that a `304 Not Modified` conditional REST request avoids primary quota only when correctly authenticated. Extstream's anonymous requests cannot rely on that saving, and must retain public no-token operation. Do not persist anonymous validators as a quota optimization or weaken identity checks; re-evaluate if authentication becomes an explicit product feature.
- Schedule checks via an opt-in user systemd timer. Evaluate due sources locally at startup and half-hour ticks; the default per-source interval is 24 hours, configurable in positive whole hours, with independent error backoff and quota-aware bounded batches. No persistent daemon, network service, telemetry or root access.
- Use GNOME interfaces for status and diagnostics. Do not use `gnome-extensions install --force` as the update transaction: it removes the old files before replacement and compiles schemas afterward. Stage and validate independently, then use a recoverable same-filesystem transaction as specified in [GNOME integration](gnome-integration.md).
- Additional providers are not part of the active implementation. The companion described in [docs/companion.md](companion.md) is an approved, narrowly scoped GNOME interface and must reuse the existing CLI/core.

## Security and recovery requirements

- Treat network responses, manifests, ZIP paths, and extension content as untrusted.
- Validate UUID, target GNOME version, archive layout, file types and resource limits. Reject absolute paths, traversal, symlinks and ambiguous entries. Do not write outside the managed user extension directory.
- Require a published SHA-256 digest for new downloads and verify it before delivery. A digest establishes integrity against the published value, not publisher authenticity. Never claim signature verification without a trusted identity and verified signature.
- Stage and validate the complete package before publication. Legacy offline replacement uses a recoverable transaction and retained previous tree; native delivery uses a durable pending record and GNOME-owned ingestion, which creates no new rollback backup. Reconciliation synchronizes the installed tree and the installed, pending and staged parent entries before committing the observed installed identity; this does not make Shell ingestion transactional or certify power-loss recovery. Serialize Extstream state mutations.
- Fail safely on missing or ambiguous identity, incompatible metadata or failed required verification. Do not execute upstream scripts.
- Explicit adoption records only a consented, locally rechecked fingerprint for an already registered UUID. It does not claim that local files came from the accepted release, grant automatic permission, or modify extension files. Adoption still requires the GNOME catalog and host ownership checks, but does not fetch the GitHub package; every later delivery independently rechecks the historical pin and validates the selected archive/digest/compatibility.
- Clearly distinguish installed files from running code. Do not replace active extension code or automatically toggle it. In supported GNOME 51 Wayland, publish complete verified native pending packages and observe ingestion; direct replacement/rollback remains an offline operation. A file rollback does not guarantee recovery of settings or extension-managed data.
- Forbid unsafe Rust in first-party code. Review dependencies, commit Cargo.lock for the application, and regularly check for known vulnerabilities.

## Current scope and maintenance

The core CLI, background checking, portable configuration, stable packaging and native delivery are implemented in the 1.x series. Version 1.1.1 also provides guided URL installation, local-first status, lifecycle commands and bounded background health reporting. The companion GNOME Shell extension and its source-add preferences flow are implemented on unreleased `main`; native GUI acceptance is recorded in [docs/companion.md](companion.md), and packaging awaits a published release. They are not part of the published 1.x product. Additional providers and a resident daemon are not active roadmap items. Track remaining validation and concrete problems in the [issue tracker](https://github.com/Vyachean/extstream/issues?q=is%3Aissue+is%3Aopen), and consult [compatibility](compatibility.md) for actual supported environments. The historical 0.x/1.0 roadmap remains in Git history.

## Supported versions

Focus on current stable GNOME releases, initially GNOME 51. No mandatory legacy-version CI or version-specific shims; advance the integration target with stable GNOME releases. Keep exact package compatibility and host safety checks.

## Validation gates

See [GNOME integration](gnome-integration.md) for source-reviewed decisions, the remaining runtime experiments, and the release acceptance criteria. No supported GNOME version or security guarantee should be advertised until tested.
