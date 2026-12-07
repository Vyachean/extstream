# CLI and state contract (1.0 candidate)

This document describes the unreleased development CLI. Published v0.1.0 is a read-only preview (source tracking is supported, extension-file mutation is not). It does not promise a released 1.0 yet.

## Commands and exit status

Use `extstream --help` for the authoritative command syntax. No root, persistent daemon, implicit adoption, automatic activation or unattended installation. Every write to extension files requires the host/session/path gates and explicit consent. `add` and `import` register source pins, not installations; `remove` forgets tracking, not files or settings.

| Status | Meaning |
| --- | --- |
| 0 | Command completed, including an explicit negative confirmation, no-op, or a successful preview. It does not establish that any files changed, an extension is safe, or a future operation is authorized. |
| 1 | Operational error, incomplete verification/diagnostics, refused safety gate, invalid values handled by a command, I/O/network failure or incomplete confirmation (EOF). A failed mutation or registry directory sync may have committed part of a transaction; inspect before retrying. |
| 2 | Unrecognized command/argument shape, or invalid arguments to the direct inspect-source/discover/verify-package/verify-release parsers. |

`check` reports newer candidates, changed/blocked pins and other review states; those known results alone do not make the command fail. An incomplete batch does. `check --from UUID` checks registered sources in UUID order starting at the inclusive UUID boundary, even if that UUID is no longer registered. An empty suffix is a successful no-op; a stopped batch prints a continuation command that includes the failed source. Earlier individual failures still need separate review. `background-check` can succeed without a network request when no checks are due or checks are deferred, or with some sources deferred by the batch limit. `doctor` may report a known conflict with exit 0; unknown/incomplete observations are failures, not proof of absence. Do not use its exit status as a write authorization. `recover --dry-run` is diagnostic; no pending intent is a successful no-op.

Only `export` produces the stable machine-readable document: JSON with `format: "extstream-sources"`, `version: 1`, and `sources` ordered by UUID. Formatting whitespace is not an API (compact export is permitted). `--version` returns `extstream VERSION` followed by a newline. Other stdout/stderr messages and ordering are for humans and may change. No JSON diagnostic mode or new exit-code taxonomy in the initial stable scope. The CLI reads bounded confirmation input from standard input; it does not authenticate a human or require that the input descriptor itself be a TTY. Scripts must not pipe automatic affirmative responses into real install/update/rollback/recover. The separate offline host session authorization still applies. Interactive selection and consent remain required by the operating policy.

## Local state and migration

Use absolute XDG_STATE_HOME (default HOME/.local/state) and XDG_DATA_HOME (default HOME/.local/share) and trusted directory ancestry. All state writers reject overlap with GNOME scan directories or the package workspace before any write. Use the same HOME/XDG environment for CLI and systemd user service. The source registry is `$XDG_STATE_HOME/extstream/state.json`, private to the current user; its schema is version 1. v0.1.0 source-only records read without migration writes: the optional installed and previous identities default to absent. Reading or upgrading the binary must not imply adoption. A subsequent explicit registry write preserves the approved source pins. Unknown versions, malformed state, unsafe permissions or symlinks are refused, not reset.

The local state schema is not an interchange API. Do not edit the registry, journal or lock files. `intent.json` is private transaction state, not portable JSON. Resolve pending transactions with the version that created them before changing Extstream versions; future changes to the journal format require explicit compatibility handling. Preserve unrecognized files and trees. `background.json` is separately versioned private scheduler history; use `background-reset` with the timer and service stopped to clear recognized history, not source state.

Before upgrade, stop the optional timer and service, finish pending recovery, and save a source-only export using a version that supports it. For v0.1.0, preserve a private copy of the existing source registry (stop all Extstream processes first); export becomes available after upgrade. A portable export is not a backup of extensions, settings, fingerprints or previous trees. Do not downgrade to v0.1.0 after creating mutation-capable state or while a journal exists: the old binary does not recognize transaction state and rejects newer optional source fields. Do not remove state files to force compatibility. Uninstalling/replacing the Extstream binary does not uninstall extensions, remove the state directory, or stop a user-created timer automatically.

Portable import verifies the exact exported pin and target GNOME compatibility again. Repeated identical pins are no-ops, different pins for the same UUID are conflicts. The import never transfers installed identity or authorization. See [README](../README.md) and [security policy](../SECURITY.md) for recovery and trust limits.

A single import accepts at most 16 new pins; identical registered pins do not count. Initial verification and post-consent rechecks each have a five-minute elapsed-time budget checked at source boundaries. In-flight work is not interrupted. Oversized or expired imports do not commit any pins; use the existing `--uuid` selection for smaller imports.
