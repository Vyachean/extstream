# Extstream 1.1.0

Changes from v1.0.0; this document describes the candidate version, not publication status.

- Native URL installation and verified pending delivery in GNOME 51 Wayland; manual, actionable notification or explicitly authorized automatic mode. GNOME owns loading and activation.
- Routine trusted manual updates need no extra prompt. Unverified baselines and exceptional operations require fresh confirmation.
- Existing v1.0.0 scheduling integration migrates on ordinary update/check without restarting a paused timer or overwriting custom files.
- Pending delivery reconciliation refuses unknown or partial trees, preserves legacy backup identities and reports deduplicated conflict warnings.
- Narrow explicit source re-trust for unavailable historical pins, preserving local history and revoking unattended authorization.
- Daily default source checks, clearer installation consent and delivery guidance, and notification eligibility-aware deduplication.
- Shared bounded manual update request accounting and improved CI artifact/cache reuse. No additional runtime dependencies.

## Upgrade from 1.0.0

Finish pending legacy recovery, stop periodic checks while replacing the binary, preserve a private copy of state and retained trees, and use the verified release archive or published Homebrew formula once available. Existing source pins and local identities are preserved. The next normal graphical update or background check migrates recognized integration files automatically; only resume scheduling if intended. Do not downgrade after creating native state. No extension is activated by an Extstream binary upgrade.

Native GNOME ingestion is not transactional and creates no new Extstream rollback backup. Unknown or partial files remain blocked; preserve all evidence and follow the [user guide](user-guide.md). Physical-host mutation, ARM64 GNOME runtime and actual power-loss durability remain unverified. See [compatibility](compatibility.md), [security](../SECURITY.md) and [release workflow](releasing.md) for exact evidence and limits.
