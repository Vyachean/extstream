# Security policy

## Status

Extstream v0.1.0 is a read-only preview, not an extension installer. This 1.0 source tree implements the offline transaction coordinator; registered GNOME and filesystem integration gates passed on the preceding development revision. See the compatibility matrix and release-specific checks for evidence and limitations. Publication status is determined by the Releases page, not this source document. Do not treat Extstream as independently audited.

## Reporting vulnerabilities

Use GitHub's private vulnerability reporting feature if enabled for this repository. If it is not available, open an issue requesting a private contact channel without including vulnerability details, exploit code, credentials or personal information.

Include the affected version or commit, impact, reproduction steps and relevant sanitized logs in your private report.

## Trust model

Extstream will install code selected by the user from explicitly trusted upstream sources. GNOME extensions can execute with the user's privileges; archive validation and checksums cannot establish that extension code is benign. A checksum supplied by the same source is not protection against compromise of that source.

Optional `EXTSTREAM_GITHUB_TOKEN` is read from the process environment only. Use a least-privilege token for public read access; the token is sent only to `https://api.github.com` and is never forwarded to CDN redirects, persisted in state, or printed by CLI diagnostics. Environment variables are not a secret store; do not set a broad token or put its value in shell history. CI uses a job-scoped read-only GitHub token only on live API steps.

Portable configuration is untrusted input. Export excludes local installation/backup identity, paths, credentials, settings and transaction/background state. Import validates the exact pinned package and catalog absence, requires new explicit trust and refuses conflicting or stale registry snapshots. Imported registration is not authorization to install code. Rechecking remote identity is point-in-time, not a guarantee against later changes.

Extstream must not run as root, execute upstream installation scripts, silently change a source's identity, or bypass compatibility checks. Signature verification, where supported, must use independently trusted keys or identities. See the [design](docs/design.md) for planned controls.

The URL fresh-install path permits only absent UUIDs in a single normal Wayland session, with matching host user-manager XDG environment, confirmed catalog absence, trusted paths and no competing installed/pending/system trees. The complete package and schemas are prepared before atomic no-replace placement. GNOME loads the new files on a later startup; Extstream never replaces an existing extension in a graphical session through this path. The existing offline replacement/recovery policy requires a normal local logind tty, matching systemd user-manager paths, absent Shell/preferences services and visible same-user Shell/GJS processes, trusted user-owned directories, explicit consent, and exact verified source and filesystem identities. These are point-in-time observations, not a lock against a new graphical login, hidden processes or external same-UID writers. Do not use the write commands in an untrusted or containerized session or while another updater is modifying the same files. Explicit rollback may restore a recorded local tree with unknown remote catalog status, after warning and consent; a known listing or any local conflict still blocks it. Install, update and adoption require confirmed catalog absence. A durable journal permits recognized recovery states; explicit abandonment is allowed only for the exact unapplied state under the existing lock and offline local authorization, even if a competing official pending or system extension appears outside the managed paths. The competing trees are untouched; normal mutation still refuses ownership conflicts. It removes only the journal and preserves every tree and source pin. Unknown or partially removed trees are preserved for manual inspection. CI fault injection does not certify recovery after physical power loss.
