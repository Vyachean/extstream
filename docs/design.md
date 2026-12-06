# Product and technical design

Status: proposed design; not an implementation contract until validated against GNOME behavior.

## Purpose and scope

Extstream tracks releases of user-installed GNOME Shell extensions at explicitly selected upstream sources. It complements GNOME's extension tools: it is not a catalog, an extension configuration UI, a source build system, a package manager for system extensions, or a replacement for the official update service.

## User experience

1. Add an upstream repository URL. Display its identity and let the user explicitly accept the source and select a release asset if discovery is ambiguous.
2. Install a compatible release or adopt an existing user extension after confirming its UUID and source. Never silently take ownership of another updater's extension.
3. Check periodically without a resident daemon. Aggregate available updates into a desktop notification; avoid repeated notifications for unchanged results.
4. Show installed and candidate versions, release notes, compatibility and verification status. Download and validate before installation. Ask for explicit consent; do not update silently.
5. Preserve the previous extension files, report activation state separately from installed version, and offer recovery. Never force a GNOME Shell restart.
6. Removing a source stops tracking without uninstalling the extension.

Proposed CLI: add, list, check, update, rollback, remove, doctor, export, import. Machine-readable output and stable exit codes are desirable for automation. An imported source list is not an implicit authorization to install code.

## Architecture

Use a small Rust project, with a shared library for domain logic and a CLI as the initial interface. Prefer synchronous operations and bounded resource usage. Introduce abstractions only for demonstrated boundaries: upstream release retrieval, extension metadata and validation, local state, and GNOME installation/recovery.

- First provider: public GitHub Releases. Use published ZIP assets, not arbitrary source archives or build scripts.
- Persist versioned state using XDG directories; write atomically and lock concurrent mutations.
- Bind tracking to repository identity, extension UUID and an unambiguous asset selection rule. Never guess source ownership from metadata alone.
- Treat version labels and tags as opaque unless an ordering rule is established. Do not silently downgrade or accept prereleases by default.
- Use conditional HTTP requests, bounded timeouts, download size limits and controlled redirects. No account or token required for normal public-source use.
- Schedule checks via a user systemd timer; a six-hour interval is an initial proposal. No persistent daemon, network service, telemetry or root access.
- Prefer existing GNOME installation interfaces where they provide sufficient guarantees; validate their actual behavior before choosing a transaction strategy.
- A future GTK4/libadwaita UI should reuse the same core, not duplicate update logic. Additional providers are deferred until needed.

## Security and recovery requirements

- Treat network responses, manifests, ZIP paths, and extension content as untrusted.
- Validate UUID, target GNOME version, archive layout, file types and resource limits. Reject absolute paths, traversal, symlinks and ambiguous entries. Do not write outside the managed user extension directory.
- Verify published digests where available and clearly distinguish integrity from authenticity. Never claim signature verification without a trusted identity and verified signature.
- Stage and validate the complete package before modifying installed files. Design a recoverable transaction, keep one previous version initially, and prevent simultaneous changes by Extstream.
- Fail safely on missing or ambiguous identity, incompatible metadata or failed required verification. Do not execute upstream scripts.
- Clearly distinguish installed files from running code. A file rollback does not guarantee recovery of settings or extension-managed data.
- Forbid unsafe Rust in first-party code. Review dependencies, commit Cargo.lock for the application, and regularly check for known vulnerabilities.

## Roadmap

### 0.1 — Core CLI

Resolve the open questions below. Implement and test GitHub release discovery, source registration, archive validation, installation and recovery. Test failures, malicious archives and interrupted operations before distributing the first release.

### 0.2 — Background checks

Add user timer integration, aggregated notifications, diagnostics and portable source configuration. Test on a mutable GNOME distribution and Bluefin or a comparable atomic desktop.

### 1.0 — Stable product

Stabilize configuration and CLI contracts, verify release and upgrade procedures, document the threat model and supported environments, and review security and recovery. Evaluate a native GUI based on actual user needs; it is not a prerequisite for a useful CLI.

## Open questions before implementation

- How GNOME's official update mechanism interacts with externally tracked UUIDs, and how to avoid collisions without globally disabling official updates.
- Which installation interface and activation behavior are safe across supported GNOME releases, and how to recover after interruption or external changes.
- How to distribute and update Extstream itself on mutable and atomic desktops without elevated privileges.
- Which Rust dependencies, minimum supported Rust version and release verification scheme provide the best long-term maintenance trade-off.

No supported GNOME version or security guarantee should be advertised until tested.
