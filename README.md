# Extstream

**Extensions, straight from the source.**

Extstream helps you install and update GNOME Shell extensions that their publishers distribute through GitHub Releases. It supports compatible release ZIPs with published SHA-256 checksums, rather than source builds or extensions already managed by GNOME’s official catalog. You choose each source; Extstream verifies packages before delivery and never runs publisher install scripts.

The product includes a command-line tool and a native GNOME companion with preferences for reviewing sources and pending updates. There is no resident daemon, root access, automatic activation, or promise that an extension is safe because its archive checksum matches. GNOME 51 Wayland on Linux is the tested target; see [compatibility and evidence](docs/compatibility.md) for limits and unverified environments.

## Install

Choose Homebrew or the [verified manual install](#without-homebrew). Both install for your user and verify release assets; the manual option also supports a separately downloaded archive and checksum for offline transfer.

```sh
brew tap vyachean/extstream https://github.com/Vyachean/extstream
brew install vyachean/extstream/extstream
extstream --version
```

Downloadable assets and the currently published version are listed on the [Releases page](https://github.com/Vyachean/extstream/releases).

## Quick start

Install an extension from its GitHub repository:

```sh
extstream install https://github.com/Vyachean/gnome-extension-transcode-searchapp
```

Review the source and verified release, then choose notifications or explicitly authorize automatic delivery. For the graphical source list and preferences, run `extstream setup` in a supported GNOME 51 session to install the bundled companion. GNOME picks it up after an ordinary Shell restart or login; enable it with GNOME’s extension tools if needed. Setup also configures optional scheduled checks. Extstream does not activate extensions or change their settings.

After delivery, GNOME applies queued packages at a later supported Shell startup. Manual updates remain available when scheduling is off. Start with the [user guide](docs/user-guide.md) for everyday use and troubleshooting.

**Version note:** this documentation describes Extstream 1.4.3. Consult the Releases page for publication status; a source version alone does not establish availability.

## Without Homebrew

Prerequisites: Linux, Bash, `curl`, `tar`, `sha256sum`, and `install`. This procedure downloads one explicitly selected published stable release over HTTPS, verifies it before extraction, and installs to `$HOME/.local/bin/extstream`. The pinned `version` marker below can be ahead of publication: choose an already published version on the [Releases page](https://github.com/Vyachean/extstream/releases) and set `version` to that exact release. Set `operation=upgrade` to replace an existing manual installation in place.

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


## Everyday commands

| Command | What it does |
| --- | --- |
| `extstream list` / `list --details` | Show installed and pending files, local state, accepted releases and update modes |
| `extstream check [UUID]` | Check release metadata without delivering files |
| `extstream update [UUID]` | Deliver compatible updates from trusted sources |
| `extstream mode UUID notify` / `auto` | Change per-source update authorization |
| `extstream setup` | Install or refresh the bundled GNOME companion and configure scheduled checks |
| `extstream status`, `pause`, `resume` | Inspect or control scheduled checks |
| `extstream doctor [UUID]` | Inspect local state and GNOME conflicts |
| `extstream remove UUID` | Stop tracking while keeping extension files |

<details>
<summary>Advanced behavior, recovery, and older releases</summary>

Releases through 1.3.1 predate `companion.zip`; their `setup` commands configure scheduling only. Current packages bundle the matching companion. Explicit `extstream setup` installs or refreshes it and establishes a per-user GNOME login refresh hook while configuring scheduling. Existing users with a recognized companion receipt are migrated when their already-enabled service next runs `background-check`; local refresh runs before normal source checks and does not enable or resume scheduling. A dormant legacy install with no active timer needs one `extstream refresh-companion` invocation to establish the hook without changing timer state. If no recognized companion exists, `refresh-companion` leaves source state, the hook, receipt and companion tree absent; it can create the private state directory and `background.lock` used to serialize pending/conflict checks. That empty lock is benign synchronization metadata. Companion auto-refresh requires a private trusted installation: group- or world-writable path components, including some Linuxbrew prefixes, are refused. After a package upgrade, the hook refreshes only a recognized companion from its verified local package. It never installs an absent companion, changes extension settings or activation, or forces a Shell reload; GNOME uses refreshed files after an ordinary Shell restart or login. Modified or mismatched companion state is preserved and reported. See [companion validation limits](docs/companion.md).

A queued update is not yet installed. GNOME applies queued packages at a later supported Shell startup, usually after logout/login, without a new rollback backup. If login-hook setup fails after the companion was installed or refreshed, resolve the reported hook issue and retry `extstream refresh-companion`. If companion installation or refresh itself fails, resolve the reported issue and retry the command it names. Use `extstream resume` only when the error says companion setup succeeded and scheduling configuration alone needs retry. If anonymous GitHub primary quota is exhausted, optional recovery is to install GitHub CLI, run `gh auth login --hostname github.com`, then retry the same safe operation. Extstream can reuse an existing GitHub CLI login; it never prompts or logs in itself. Authenticated quota may also be exhausted, and secondary throttling still requires waiting. Public repositories continue to work anonymously; that quota is shared by IP.

Extstream requires a compatible publisher-provided release ZIP and published SHA-256. It does not install source archives or take over extensions in the official GNOME catalog. Integrity verification does not establish publisher authenticity or code safety. Exceptional re-trust and offline recovery are described in the [user guide](docs/user-guide.md).

</details>

## Documentation

- [User guide](docs/user-guide.md) — install, routine updates, troubleshooting and advanced recovery.
- [Compatibility and evidence](docs/compatibility.md) — tested environments and explicit limits.
- [Background checks](docs/background-checks.md) — optional scheduling and desktop notifications; see the shipped [systemd service](contrib/systemd/extstream-check.service) and [timer](contrib/systemd/extstream-check.timer).
- [CLI reference](docs/cli-contract.md) · [Security policy](SECURITY.md) · [Exceptional source re-trust](docs/source-retrust.md) · [Historical 1.0 changes](docs/changes-1.0.md).
- [Extension publisher guide](docs/extension-publishing.md) · [Contributing](CONTRIBUTING.md) · [Development](docs/development.md).
- [Click-to-install link design](docs/install-link-prototype.md) — setup can register the native `extstream:` handler; HTTPS bridge hosting is not published while Pages is off.

Run `extstream --help` for everyday commands or `extstream --help-all` for the full command list.

[MIT license](LICENSE). Independent project, not affiliated with GNOME or GitHub.
