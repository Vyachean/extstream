# Extstream 1.0.0

Changes from v0.1.0 (read-only preview). This document describes the version, not publication status.

## Features

- Track explicitly approved GitHub repository, owner, release and ZIP asset identities. Check candidates with bounded requests and inclusive continuation.
- Install and update compatible user extensions from verified archives, explicitly adopt existing local files and roll back to the retained previous tree. Recover interrupted transactions or explicitly abandon an exact unapplied transaction without changing extension trees.
- Every extension-file mutation requires a supported offline local TTY, trusted paths and explicit consent. No automatic activation, settings changes, upstream script execution or root.
- Export source-only JSON and import independently verified pins in bounded batches. The portable format and local registry use schema version 1.
- Optional systemd user timer with bounded background candidate checks and notification deduplication. No resident daemon or automatic installation.
- Native x86-64 and ARM64 Linux packages, checksums, third-party notices and generated Homebrew formula. GNOME runtime evidence is for GNOME 51 on a Fedora x86-64 VM; ARM64 native binary evidence is not ARM64 GNOME certification.

## Upgrading from v0.1.0

Read the [CLI and state contract](cli-contract.md). Stop all Extstream processes and any optional timer/service, preserve a private copy of the old source registry, and replace the binary using a checked release archive or the published Homebrew formula when updated. The old source-only registry is read without migration writes or implicit adoption. Export is available in 1.0. Do not downgrade to the preview once mutation-capable state exists or recovery is pending. Neither upgrading nor removing the binary installs or removes extensions.

See [README](../README.md), [compatibility](compatibility.md), [security](../SECURITY.md) and [release workflow](releasing.md). Extension code runs with your user privileges; validation and a matching upstream digest are not a security audit or publisher authentication.
