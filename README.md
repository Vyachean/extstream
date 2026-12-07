# Extstream

**Extensions, straight from the source.**

A lightweight command-line tool for installing and updating independently distributed GNOME extensions directly from GitHub Releases. No root or resident daemon. Verified updates can be delivered manually, through desktop notifications or automatically after explicit per-source authorization.

## Install

Linux with GNOME 51 is the current tested target. Native packages are available for x86-64 and ARM64; see [compatibility](docs/compatibility.md) for runtime limitations.

```sh
brew tap vyachean/extstream https://github.com/Vyachean/extstream
brew install vyachean/extstream/extstream
extstream --version
```

Or download a binary and checksums from [Releases](https://github.com/Vyachean/extstream/releases).

## Quick start

Install an extension directly from its GitHub repository, then list sources and check for updates. For example:

```sh
extstream install https://github.com/Vyachean/gnome-extension-transcode-searchapp
extstream list
extstream update
```

Review the source and choose notification approval (recommended) or explicitly authorize automatic delivery. Enter cancels installation. In GNOME Wayland, Extstream places fresh files without replacing existing files or offers explicit adoption. GNOME recognizes fresh files and applies native pending updates on its own schedule. New native updates do not create an Extstream rollback backup. `add` only registers a source. Extstream supports compatible release ZIPs, not source archives or extensions listed in the official GNOME catalog.

This documentation targets 1.1.0. Check `extstream --version` and Releases before following it; 1.0.0 uses the older offline update workflow described at its [release tag](https://github.com/Vyachean/extstream/tree/v1.0.0).

Use the UUID printed by Extstream:

| Command | What it does |
| --- | --- |
| `extstream adopt UUID` | Track existing local extension files |
| `extstream install UUID --dry-run` | Preview a new installation |
| `extstream update [UUID]` | Deliver compatible updates from trusted sources |
| `extstream mode UUID notify` / `auto` | Choose the update mode |
| `extstream retrust UUID --dry-run` | Preview exceptional source re-trust after historical pin loss |
| `extstream setup` | Configure or resume periodic updates |
| `extstream rollback UUID --dry-run` | Preview a rollback |
| `extstream doctor [UUID]` | Inspect GNOME or an extension |
| `extstream remove UUID` | Stop tracking; keep extension files |

**Normal updates:** run `extstream update` in GNOME 51 Wayland to deliver newer verified releases without another prompt, approve the notification, or choose automatic delivery for trusted sources. Use `--dry-run` to preview. Adopted or rolled-back baselines without matching release provenance and interrupted deliveries still require explicit confirmation. Fresh URL installation attempts to configure daily periodic checks; if it fails, run `extstream setup`. Adoption preserves existing files and prints the verified-update and scheduling steps. UUID-based installation, legacy rollback and exceptional offline recovery still require a local text console with GNOME logged out. Extstream never activates extensions or changes their settings.

## Learn more

- [User guide](docs/user-guide.md) — step-by-step installation, adoption, updates, rollback, recovery and upgrading Extstream itself.
- [Background notifications](docs/background-checks.md) — optional scheduling ([service](contrib/systemd/extstream-check.service), [timer](contrib/systemd/extstream-check.timer)).
- [CLI reference](docs/cli-contract.md) · [Exceptional source re-trust](docs/source-retrust.md) · [1.1 changes](docs/changes-1.1.md) · [1.0 changes](docs/changes-1.0.md) · [Security](SECURITY.md).
- [For extension developers](docs/extension-publishing.md) · [Contributing](CONTRIBUTING.md).

Run `extstream --help` for all commands.

[MIT license](LICENSE). Independent project, not affiliated with GNOME or GitHub.
