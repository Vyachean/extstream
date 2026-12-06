# Security policy

## Status

Extstream is under design and has no supported releases yet. Do not treat the proposed safeguards as implemented or audited.

## Reporting vulnerabilities

Use GitHub's private vulnerability reporting feature if enabled for this repository. If it is not available, open an issue requesting a private contact channel without including vulnerability details, exploit code, credentials or personal information.

Include the affected version or commit, impact, reproduction steps and relevant sanitized logs in your private report.

## Trust model

Extstream will install code selected by the user from explicitly trusted upstream sources. GNOME extensions can execute with the user's privileges; archive validation and checksums cannot establish that extension code is benign. A checksum supplied by the same source is not protection against compromise of that source.

Extstream must not run as root, execute upstream installation scripts, silently change a source's identity, or bypass compatibility checks. Signature verification, where supported, must use independently trusted keys or identities. See the [design](docs/design.md) for planned controls.
