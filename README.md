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

For a manual installation, use the archive and manifest from [Releases](https://github.com/Vyachean/extstream/releases).

### Without Homebrew

Download the archive for your architecture and `SHA256SUMS` from the **same published release**. In the directory containing the downloads, run the following (Linux, Bash). Replace the example version with the published version you downloaded.

```bash
(
    set -euo pipefail
    version=1.1.3
    case "$(uname -m)" in
        x86_64) arch=x86_64 ;;
        aarch64) arch=aarch64 ;;
        *) echo 'Unsupported architecture' >&2; exit 1 ;;
    esac
    archive="extstream-$version-linux-$arch.tar.gz"
    awk -v name="$archive" '$2 == name || $2 == "*" name {print}' SHA256SUMS |
        sha256sum --check --strict
    work=$(mktemp -d)
    trap 'rm -rf -- "$work"' EXIT
    tar -xzf "$archive" -C "$work" -- extstream LICENSE THIRD-PARTY-LICENSES.txt BUILD-INFO.txt README.md
    install -d -m 0755 "$HOME/.local/bin" "$HOME/.local/share/extstream-package"
    install -m 0755 "$work/extstream" "$HOME/.local/bin/extstream"
    install -m 0644 "$work/"{LICENSE,THIRD-PARTY-LICENSES.txt,BUILD-INFO.txt,README.md} \
        "$HOME/.local/share/extstream-package/"
    "$HOME/.local/bin/extstream" --version
)
```

Ensure `$HOME/.local/bin` is on PATH in your normal login environment. Keep the same executable path when upgrading. The manifest verifies integrity against the publisher's release; it does not independently authenticate the publisher. See the [user guide](docs/user-guide.md#8-upgrade-or-remove-extstream-itself) before upgrading. Do not run as root.

## Quick start

Install an extension directly from its GitHub repository:

```sh
extstream install https://github.com/Vyachean/gnome-extension-transcode-searchapp
```

Review the verified release, choose notifications (recommended) or explicitly authorize automatic delivery, and choose whether to enable periodic checks. Existing unmanaged files can be kept for tracking or explicitly replaced through GNOME's native update queue if eligible. Existing managed sources are checked before downloading another archive. Enter declines a confirmation. After installation, log out and back in normally if needed, then enable the extension through GNOME's normal extension tools. Extstream never activates extensions or changes their settings.

**Version note:** this documentation describes Extstream 1.1.3. Consult the Releases page for publication status; a source version alone does not establish availability.

Downloadable assets and newer versions are listed on the [Releases page](https://github.com/Vyachean/extstream/releases).

| Command | What it does |
| --- | --- |
| `extstream list` / `list --details` | Recorded extensions, accepted releases and update modes |
| `extstream status` | Observed scheduler health and recorded background results |
| `extstream update [UUID]` | Deliver compatible updates from trusted sources |
| `extstream mode UUID notify` / `auto` | Change per-source update authorization |
| `extstream pause` / `resume` | Pause or resume scheduled checks |
| `extstream unsetup` | Remove recognized scheduling/notification integration; retain extension data |
| `extstream doctor [UUID]` | Inspect local state and GNOME conflicts |
| `extstream remove UUID` | Stop tracking; keep extension files |

A queued update is not yet installed. GNOME applies queued packages at a later supported Shell startup, usually after logout/login, without a new rollback backup. Manual updates remain available when scheduling is disabled. If setup fails after installation, resolve the reported problem and use `extstream resume`; do not reinstall unnecessarily. If a GitHub quota error occurs, follow the reported retry guidance rather than repeatedly retrying. Public repositories do not require an account or token; anonymous quota is shared by IP and can be exhausted.

Extstream requires a compatible publisher-provided release ZIP and published SHA-256. It does not install source archives or take over extensions in the official GNOME catalog. Integrity verification does not establish publisher authenticity or code safety. Exceptional re-trust and offline recovery are described in the user guide.

## Learn more

- [User guide](docs/user-guide.md) — step-by-step installation, adoption, updates, rollback, recovery and upgrading Extstream itself.
- [Background notifications](docs/background-checks.md) — optional scheduling ([service](contrib/systemd/extstream-check.service), [timer](contrib/systemd/extstream-check.timer)).
- [CLI reference](docs/cli-contract.md) · [Exceptional source re-trust](docs/source-retrust.md) · [1.1 changes](docs/changes-1.1.md) · [1.0 changes](docs/changes-1.0.md) · [Security](SECURITY.md).
- [For extension developers](docs/extension-publishing.md) · [Contributing](CONTRIBUTING.md).

Run `extstream --help` for everyday workflows and `extstream --help-all` for diagnostics, recovery and verification commands.

[MIT license](LICENSE). Independent project, not affiliated with GNOME or GitHub.
