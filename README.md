# Extstream

**Extensions, straight from the source.**

A lightweight command-line tool for installing and updating independently distributed GNOME extensions directly from GitHub Releases. No root, resident daemon or automatic installation.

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
extstream check
```

Review the source and confirm. In a normal GNOME Wayland session, Extstream installs fresh files or offers explicit adoption of existing files. GNOME recognizes a fresh installation at the next Shell startup. The separate `add` command only registers a source. Extstream supports compatible release ZIPs, not source archives or extensions listed in the official GNOME catalog.

Use the UUID printed by Extstream:

| Command | What it does |
| --- | --- |
| `extstream adopt UUID` | Track existing local extension files |
| `extstream install UUID --dry-run` | Preview a new installation |
| `extstream update UUID --dry-run` | Preview an update |
| `extstream rollback UUID --dry-run` | Preview a rollback |
| `extstream doctor [UUID]` | Inspect GNOME or an extension |
| `extstream remove UUID` | Stop tracking; keep extension files |

**To apply a UUID-based installation, update or rollback:** log out of GNOME completely, log in as the same user at a local text console (e.g. Ctrl+Alt+F3), repeat the command without `--dry-run`, review and confirm. Log back into GNOME afterward. Extstream does not activate extensions or change their settings.

## Learn more

- [User guide](docs/user-guide.md) — step-by-step installation, adoption, updates, rollback, recovery and upgrading Extstream itself.
- [Background notifications](docs/background-checks.md) — optional scheduling ([service](contrib/systemd/extstream-check.service), [timer](contrib/systemd/extstream-check.timer)).
- [CLI reference](docs/cli-contract.md) · [1.0 changes](docs/changes-1.0.md) · [Security](SECURITY.md).
- [For extension developers](docs/extension-publishing.md) · [Contributing](CONTRIBUTING.md).

Run `extstream --help` for all commands.

[MIT license](LICENSE). Independent project, not affiliated with GNOME or GitHub.
