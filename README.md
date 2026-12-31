# Extstream

**Extensions, straight from the source.**

A lightweight command-line tool for installing and updating independently distributed GNOME extensions directly from GitHub Releases. No root or resident daemon. Verified updates can be delivered manually, through desktop notifications or automatically after explicit per-source authorization.

## Install

Linux with GNOME 51 is the current tested target. Native packages are available for x86-64 and ARM64; see [compatibility](docs/compatibility.md) for runtime limitations.

Choose an installation method:

- **Homebrew:** use the commands below.
- **No Homebrew:** follow [Without Homebrew](#without-homebrew) for a verified archive install to `$HOME/.local/bin`; it works with an internet connection or with a separately downloaded archive and checksum.

```sh
brew tap vyachean/extstream https://github.com/Vyachean/extstream
brew install vyachean/extstream/extstream
extstream --version
```

For Homebrew, run `extstream --version` after installation. The manual procedure below verifies the archive against the release's SHA-256 manifest before extracting or installing it.

## Quick start

Install an extension directly from its GitHub repository:

```sh
extstream install https://github.com/Vyachean/gnome-extension-transcode-searchapp
```

Review the verified release, choose notifications (recommended) or explicitly authorize automatic delivery, and choose whether to enable periodic checks. For an already registered UUID with existing unmanaged files, Extstream offers local keep/adopt before GitHub release discovery; catalog and host checks still apply. Adoption records only a local fingerprint, leaves release provenance unverified, and does not enable automatic delivery or scheduling. Choose replacement to verify the accepted release and continue to an informed confirmation if replacement is eligible. Existing managed sources are checked before downloading another archive. Enter declines a confirmation. After installation, log out and back in normally if needed, then enable the extension through GNOME's normal extension tools. Extstream never activates extensions or changes their settings.

**Version note:** this documentation describes Extstream 1.4.3. Consult the Releases page for publication status; a source version alone does not establish availability.

Downloadable assets and newer versions are listed on the [Releases page](https://github.com/Vyachean/extstream/releases).

| Command | What it does |
| --- | --- |
| `extstream list` / `list --details` | Installed and pending files, recorded local state, accepted releases and update modes |
| `extstream status` | Observed scheduler health and recorded background results |
| `extstream update [UUID]` | Deliver compatible updates from trusted sources |
| `extstream mode UUID notify` / `auto` | Change per-source update authorization |
| `extstream pause` / `resume` | Pause or resume scheduled checks |
| `extstream setup` | Install or refresh the bundled GNOME companion from the verified package, then enable scheduled checks; `resume` changes only scheduling |
| `extstream refresh-companion` | Refresh a recognized companion and establish its login hook without changing scheduling |
| `extstream open-install-link URI` | Open a validated GitHub repository in the native Add review |
| `extstream unsetup` | Remove the recognized companion and scheduling/notification integration; retain extension data and settings |
| `extstream doctor [UUID]` | Inspect local state and GNOME conflicts |
| `extstream remove UUID` | Stop tracking; keep extension files |

Releases through 1.3.1 predate `companion.zip`; their `setup` commands configure scheduling only. Current packages bundle the matching companion. Explicit `extstream setup` installs or refreshes it and establishes a per-user GNOME login refresh hook while configuring scheduling. Existing users with a recognized companion receipt are migrated when their already-enabled service next runs `background-check`; local refresh runs before normal source checks and does not enable or resume scheduling. A dormant legacy install with no active timer needs one `extstream refresh-companion` invocation to establish the hook without changing timer state. If no recognized companion exists, `refresh-companion` leaves source state, the hook, receipt and companion tree absent; it can create the private state directory and `background.lock` used to serialize pending/conflict checks. That empty lock is benign synchronization metadata. Companion auto-refresh requires a private trusted installation: group- or world-writable path components, including some Linuxbrew prefixes, are refused. After a package upgrade, the hook refreshes only a recognized companion from its verified local package. It never installs an absent companion, changes extension settings or activation, or forces a Shell reload; GNOME uses refreshed files after an ordinary Shell restart or login. Modified or mismatched companion state is preserved and reported. See [docs/companion.md](docs/companion.md) for validation limits.

A queued update is not yet installed. GNOME applies queued packages at a later supported Shell startup, usually after logout/login, without a new rollback backup. Manual updates remain available when scheduling is disabled. If login-hook setup fails after the companion was installed or refreshed, resolve the reported hook issue and retry `extstream refresh-companion`. If companion installation or refresh itself fails, resolve the reported issue and retry the command it names. Use `extstream resume` only when the error says companion setup succeeded and scheduling configuration alone needs retry; it changes scheduling and is not needed for a hook-only failure. Do not reinstall unnecessarily. If anonymous GitHub primary quota is exhausted, optional recovery is to install GitHub CLI, run `gh auth login --hostname github.com`, then retry the same safe operation. Extstream can reuse an existing GitHub CLI login; it never prompts or logs in itself. Authenticated quota may also be exhausted, and secondary throttling still requires waiting. Public repositories continue to work anonymously; that quota is shared by IP.

Extstream requires a compatible publisher-provided release ZIP and published SHA-256. It does not install source archives or take over extensions in the official GNOME catalog. Integrity verification does not establish publisher authenticity or code safety. Exceptional re-trust and offline recovery are described in the user guide.

### Without Homebrew

Prerequisites: Linux, Bash, `curl`, `tar`, `sha256sum`, and `install`. This procedure downloads one explicitly selected published stable release over HTTPS, verifies it before extraction, and installs to `$HOME/.local/bin/extstream`. The pinned `version` marker below can be ahead of publication: choose an already published version on the [Releases page](https://github.com/Vyachean/extstream/releases) and set `version` to that exact release. Set `operation=upgrade` to replace an existing manual installation in place.

```bash
(
    set -euo pipefail
    if [ "$(id -u)" -eq 0 ]; then echo 'Do not install Extstream as root' >&2; exit 1; fi
    operation=install # change to upgrade only for an existing manual installation
    recovery_confirmed=no # set yes after completing the upgrade preparation steps below
    version=1.4.3
    case "$(uname -m)" in
        x86_64) arch=x86_64 ;;
        aarch64) arch=aarch64 ;;
        *) echo 'Unsupported architecture' >&2; exit 1 ;;
    esac
    dest="$HOME/.local/bin/extstream"
    package_dir="$HOME/.local/share/extstream-package"
    # Releases through 1.3.1 predate companion.zip; later releases must include it.
    companion_required=yes
    if [ "$(printf '%s\n' 1.3.1 "$version" | sort -V | sed -n '1p')" = "$version" ]; then companion_required=no; fi
    companion_dest="$package_dir/companion-$version.zip"
    case "$operation" in
        install)
            if [ -e "$dest" ] || [ -L "$dest" ]; then echo "$dest exists; inspect it and use operation=upgrade" >&2; exit 1; fi
            if command -v extstream >/dev/null 2>&1; then echo 'An extstream command is already on PATH; inspect it first' >&2; exit 1; fi
            ;;
        upgrade)
            if [ ! -f "$dest" ] || [ -L "$dest" ]; then echo "Expected a regular executable at $dest" >&2; exit 1; fi
            for notice in LICENSE THIRD-PARTY-LICENSES.txt BUILD-INFO.txt README.md; do
                if [ ! -f "$package_dir/$notice" ] || [ -L "$package_dir/$notice" ]; then echo "Expected a regular notice at $package_dir/$notice" >&2; exit 1; fi
            done
            ;;
        *) echo 'operation must be install or upgrade' >&2; exit 1 ;;
    esac
    # Resolve all upgrade hazards before creating a temporary download or using the network.
    if [ "$operation" = upgrade ]; then
        if [ "$recovery_confirmed" != yes ]; then
            echo 'Stop Extstream work and its timer/service, resolve pending recovery, save a private registry backup or source export, then set recovery_confirmed=yes.' >&2
            exit 1
        fi
    fi
    work=$(mktemp -d)
    staged=
    companion_staged=
    trap 'rm -rf -- "$work"; if [ -n "$staged" ]; then rm -f -- "$staged"; fi; if [ -n "$companion_staged" ]; then rm -f -- "$companion_staged"; fi' EXIT
    base="https://github.com/Vyachean/extstream/releases/download/v$version"
    archive="extstream-$version-linux-$arch.tar.gz"
    curl --fail --location --proto '=https' --tlsv1.2 "$base/$archive" -o "$work/$archive"
    curl --fail --location --proto '=https' --tlsv1.2 "$base/SHA256SUMS" -o "$work/SHA256SUMS"
    cd "$work"
    matches=$(awk -v name="$archive" 'NF == 2 && ($2 == name || $2 == "*" name) {n++; line=$0} END {if (n == 1) print line; else exit 1}' "$work/SHA256SUMS") || { echo "Expected exactly one SHA256SUMS entry for $archive" >&2; exit 1; }
    printf '%s\n' "$matches" | sha256sum --check --strict
    if [ "$companion_required" = yes ]; then
        expected_members=$(printf '%s\n' extstream LICENSE THIRD-PARTY-LICENSES.txt BUILD-INFO.txt README.md companion.zip | LC_ALL=C sort)
        listed_members=$(tar -tzf "$work/$archive" | LC_ALL=C sort)
        if [ "$listed_members" != "$expected_members" ]; then echo "$archive does not contain exactly the expected Extstream members" >&2; exit 1; fi
        # Names alone do not prove type: each of the six records must be a regular file (type '-') before extraction.
        listed_records=$(tar -tvzf "$work/$archive")
        if [ -n "$(printf '%s\n' "$listed_records" | awk 'substr($0, 1, 1) != "-"')" ]; then echo "$archive contains a non-regular archive member" >&2; exit 1; fi
        tar -xzf "$work/$archive" -C "$work" -- extstream LICENSE THIRD-PARTY-LICENSES.txt BUILD-INFO.txt README.md companion.zip
        if [ ! -f "$work/companion.zip" ] || [ -L "$work/companion.zip" ]; then echo 'companion.zip is not a regular archive member' >&2; exit 1; fi
    else
        tar -xzf "$work/$archive" -C "$work" -- extstream LICENSE THIRD-PARTY-LICENSES.txt BUILD-INFO.txt README.md
    fi
    if [ "$operation" = install ]; then
        for notice in LICENSE THIRD-PARTY-LICENSES.txt BUILD-INFO.txt README.md; do
            if [ -e "$package_dir/$notice" ] || [ -L "$package_dir/$notice" ]; then
                if [ ! -f "$package_dir/$notice" ] || [ -L "$package_dir/$notice" ] || ! cmp -s "$work/$notice" "$package_dir/$notice"; then
                    echo "$package_dir/$notice exists and does not match the verified package; inspect it and resolve manually" >&2
                    exit 1
                fi
            fi
        done
    fi
    if [ "$companion_required" = yes ] && { [ -e "$companion_dest" ] || [ -L "$companion_dest" ]; }; then
        if [ ! -f "$companion_dest" ] || [ -L "$companion_dest" ] || ! cmp -s "$work/companion.zip" "$companion_dest"; then
            echo "$companion_dest exists and does not match the verified package; inspect it and resolve manually" >&2
            exit 1
        fi
    fi
    install -d -m 0755 "$HOME/.local/bin" "$package_dir"
    install -m 0644 "$work/"{LICENSE,THIRD-PARTY-LICENSES.txt,BUILD-INFO.txt,README.md} \
        "$package_dir/"
    if [ "$companion_required" = yes ]; then
        companion_staged=$(mktemp "$package_dir/.companion.XXXXXX")
        install -m 0644 "$work/companion.zip" "$companion_staged"
        mv -fT "$companion_staged" "$companion_dest"
        companion_staged=
    fi
    staged=$(mktemp "$HOME/.local/bin/.extstream.XXXXXX")
    install -m 0755 "$work/extstream" "$staged"
    mv -fT "$staged" "$dest"
    staged=
    "$dest" --version
)
```

The command prints the installed version. If it cannot find the executable afterward, add `export PATH="$HOME/.local/bin:$PATH"` to your shell's login configuration and start a new login shell. Then run `extstream --version` and continue with [Quick start](#quick-start). For `operation=upgrade`, first stop other Extstream processes and any enabled timer/service, resolve pending recovery using the current executable, and save a private registry backup or source export. Set `recovery_confirmed=yes` only after completing those steps. The procedure verifies the archive before extraction, refreshes notices, and atomically replaces the executable at the same path using a unique same-directory staging file; a checksum failure leaves the old executable, notices and state unchanged. If a first install stops after writing some notices, rerun with `operation=install`: byte-identical regular notices from the verified package are accepted and missing notices are completed. Any differing, symlink or non-regular notice, or an existing executable, is preserved and requires inspection; do not delete files blindly. The manifest verifies integrity against the publisher's release; it does not independently authenticate the publisher. The procedure does not enable scheduling. For a release after 1.3.1, the verified archive must contain exactly the Extstream members plus `companion.zip`, each as a regular file (links, FIFOs, devices and duplicates are refused before extraction); the procedure stores that package as `$HOME/.local/share/extstream-package/companion-$version.zip` before replacing the executable, keeps earlier versioned copies, and refuses a differing or non-regular existing copy. It does not install or activate the GNOME extension, and it does not check the package against source; a later setup stage does that before use. Do not run as root.

For a browser-only or offline transfer, download `extstream-$version-linux-ARCH.tar.gz` and `SHA256SUMS` from the same exact [published release](https://github.com/Vyachean/extstream/releases) into a new private directory, where `ARCH` is `x86_64` or `aarch64` and the tag is `v` followed by the `version` shown above. In the procedure above, replace the two `curl` lines with `cp ./"$archive" "$work/$archive"` and `cp ./SHA256SUMS "$work/SHA256SUMS"`. Keep the exact-entry check and `sha256sum --check --strict`; do not extract until verification succeeds. This works without network access in the installation shell. The [user guide](docs/user-guide.md#9-upgrade-or-remove-extstream-itself) covers upgrades at the same path.

## Learn more

- [User guide](docs/user-guide.md) — routine installation and updates, with advanced adoption, rollback, recovery and upgrade guidance.
- [Manual installation](#without-homebrew) — verified first install and in-place upgrade procedure.
- [Background notifications](docs/background-checks.md) — optional scheduling ([service](contrib/systemd/extstream-check.service), [timer](contrib/systemd/extstream-check.timer)).
- [CLI reference](docs/cli-contract.md) · [Exceptional source re-trust](docs/source-retrust.md) · [1.1 changes](docs/changes-1.1.md) · [1.0 changes](docs/changes-1.0.md) · [Security](SECURITY.md).
- [For extension developers](docs/extension-publishing.md) · [Contributing](CONTRIBUTING.md) · [ProPR task setter workflow](docs/task-setter-workflow.md).
- [Click-to-install links](docs/install-link-prototype.md) — setup registers the native `extstream:` handler; bridge source is in `install/` and is not published until Pages is enabled.

Run `extstream --help` for everyday commands or `extstream --help-all` for the full command list.

[MIT license](LICENSE). Independent project, not affiliated with GNOME or GitHub.
