#!/usr/bin/env bash
# Native disposable CI runner only. Never publish, change a user's tap, or
# replace installed extension files. Exercise real released and built binaries.
set -euo pipefail
test "${GITHUB_ACTIONS:-}" = true
version="${1:?version}"
commit="${2:?commit}"
dist="${3:?absolute artifact directory}"
mode="${4:-local}"
# An explicit absolute candidate checkout selects exact companion validation.
# Published archives must not receive one; their shape follows the historical version.
candidate="${5:-}"
case "$mode" in
    local) test -n "$candidate" && test "${candidate:0:1}" = / && test -d "$candidate" || { echo "Local mode requires an absolute candidate checkout" >&2; exit 1; } ;;
    published) test "$version" != "0.1.0" && test -z "$candidate" || { echo "Published mode requires a non-preview version and no candidate" >&2; exit 1; } ;;
    *) echo "Unknown installation test mode" >&2; exit 1 ;;
esac
arch="$(uname -m)"
root="$(mktemp -d "$HOME/.extstream-release-test.XXXXXX")"
trap 'rm -rf -- "$root"' EXIT
umask 077
mkdir "$root/preview" "$root/candidate" "$root/bin"
preview_commit=8ec10bf0829d31aa328fde898a39d49204cb7972
case "$arch" in
    x86_64) preview_hash=ce3af04397c6da744cca9119f3f5f98ad6e3adb9f6c74e416e395047ed32c70b ;;
    aarch64) preview_hash=1f818a8beab3fe3fe3f4ef57ea4892ca6b6fada856315d10ab330499aa01b6a7 ;;
    *) exit 1 ;;
esac
old="extstream-0.1.0-linux-$arch.tar.gz"
new="extstream-$version-linux-$arch.tar.gz"
curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
    --max-time 90 --max-filesize 8388608 \
    "https://github.com/Vyachean/extstream/releases/download/v0.1.0/$old" -o "$root/preview/$old"
printf '%s  %s\n' "$preview_hash" "$root/preview/$old" | sha256sum -c -
(cd "$dist" && sha256sum -c SHA256SUMS)
# Verify exact archive identities before extraction or execution.
PYTHONPATH=scripts python3 - "$root/preview/$old" "$preview_commit" "$dist/$new" "$version" "$commit" "$arch" "$candidate" <<'PY'
import sys
from pathlib import Path
from release import validate_archive
old, old_commit, new, version, commit, arch, candidate = sys.argv[1:]
validate_archive(Path(old), "0.1.0", arch, old_commit)
validate_archive(Path(new), version, arch, commit, candidate_root=Path(candidate) if candidate else None)
PY
tar -xzf "$root/preview/$old" -C "$root/preview"
tar -xzf "$dist/$new" -C "$root/candidate"
if [[ -n "$candidate" ]]; then
    # The candidate's companion must equal the canonical bundle rendered from the checked-out source.
    PYTHONPATH=scripts python3 - "$root/candidate/companion.zip" "$candidate" <<'PY'
import sys
from pathlib import Path
from companion_bundle import validate_bundle
validate_bundle(Path(sys.argv[1]).read_bytes(), Path(sys.argv[2]))
PY
fi

state="$root/state"
run_cli() {
    XDG_STATE_HOME="$state" XDG_DATA_HOME="$root/data" XDG_DATA_DIRS="$root/system-data" "$@"
}
# Seed the historical source-only schema, then require the actual published
# binary to write it using its supported remove command. No live API quota.
seed_preview() {
    mkdir -p "$state/extstream"
    python3 - "$state/extstream/state.json" <<'PY'
import json
import pathlib
import sys
source = {
    "uuid": "keep@example.org",
    "repository": {
        "repository_id": 1, "owner_id": 2,
        "url": "https://github.com/example/extension",
    },
    "asset_name": "extension.zip",
    "release_tag": "v1",
    "accepted_asset": {"release_id": 3, "asset_id": 4, "digest": "sha256:" + "ab" * 32},
}
pathlib.Path(sys.argv[1]).write_text(json.dumps({
    "version": 1, "sources": [source, dict(source, uuid="remove@example.org")],
}))
PY
    chmod 600 "$state/extstream/state.json"
    run_cli "$1" remove remove@example.org
    run_cli "$1" list | grep -F 'keep@example.org'
    cp "$state/extstream/state.json" "$root/before.json"
}
# Exercise mutation-capable historical registry metadata, not a live GNOME
# installation. The old binary actually validates and rewrites this state.
# A separate disposable GNOME fixture covers real files and integration.
seed_stable() {
    mkdir -p "$state/extstream"
    python3 - "$state/extstream/state.json" "$root/data" <<'PY'
import json
import pathlib
import sys
path, data = map(pathlib.Path, sys.argv[1:])
asset = {"release_id": 3, "asset_id": 4, "digest": "sha256:" + "ab" * 32}
source = {
    "uuid": "keep@example.org",
    "repository": {
        "repository_id": 1, "owner_id": 2,
        "url": "https://github.com/example/extension",
    },
    "asset_name": "extension.zip",
    "release_tag": "v1",
    "accepted_asset": asset,
}
installed = {
    "path": str(data / "gnome-shell/extensions/keep@example.org"),
    "fingerprint": "sha256:" + "12" * 32,
    "asset": asset,
}
previous = dict(installed, fingerprint="sha256:" + "34" * 32, asset=None)
keep = dict(source, installed=installed, previous=previous)
path.write_text(json.dumps({
    "version": 1, "sources": [keep, dict(source, uuid="remove@example.org")],
}))
PY
    chmod 600 "$state/extstream/state.json"
    run_cli "$1" remove remove@example.org
    run_cli "$1" list | grep -F 'keep@example.org'
    run_cli "$1" export > "$root/stable-export.json"
    cp "$state/extstream/state.json" "$root/before.json"
}
check_candidate() {
    test "$("$1" --version)" = "extstream $version"
    run_cli "$1" list | grep -F 'keep@example.org'
    run_cli "$1" export > "$root/export.json"
    python3 - "$root/export.json" <<'PY'
import json
import sys
with open(sys.argv[1]) as f:
    data = json.load(f)
assert data["format"] == "extstream-sources" and data["version"] == 1
assert len(data["sources"]) == 1 and data["sources"][0]["uuid"] == "keep@example.org"
assert not {"installed", "previous"} & data["sources"][0].keys()
PY
    cmp "$root/before.json" "$state/extstream/state.json"
    test ! -e "$root/data"
    test ! -e "$state/extstream/intent.json"
}
# Installed Homebrew package must carry the exact archive companion bytes, never a symlink.
check_companion_keg() {
    if [[ -f "$root/candidate/companion.zip" ]]; then
        test ! -L "$1/share/extstream/companion.zip"
        cmp "$root/candidate/companion.zip" "$1/share/extstream/companion.zip"
        echo "Companion $version $arch $mode keg matches candidate sha256:$(sha256sum "$root/candidate/companion.zip" | cut -d' ' -f1)"
    fi
}
# Clean user-local install then replacement of an actual published binary.
install -m 0755 "$root/candidate/extstream" "$root/bin/extstream"
run_cli "$root/bin/extstream" list | grep -F 'No registered sources.'
test ! -e "$state"
install -m 0755 "$root/preview/extstream" "$root/bin/extstream"
test "$("$root/bin/extstream" --version)" = "extstream 0.1.0"
seed_preview "$root/bin/extstream"
install -m 0755 "$root/candidate/extstream" "$root/bin/extstream.new"
mv -T "$root/bin/extstream.new" "$root/bin/extstream"
cmp "$root/candidate/extstream" "$root/bin/extstream"
check_candidate "$root/bin/extstream"
echo "Native archive clean install and preview replacement passed ($arch)"

# Also exercise the currently published stable binary, not just the preview.
# Keep its historical bytes and release identity fixed independently of latest.
if [[ "$version" != 0.* ]]; then
    stable_version=1.0.0
    stable_commit=bcf3fd22f9cd14d623d81c1923705b329abfba93
    case "$arch" in
        x86_64) stable_hash=2b135958737f66864564eaa368639743cdb27fc01a324b71680b693689c27e5c ;;
        aarch64) stable_hash=f4943548acf11a858f335a7938e2958fafd4d206e98599a8dec7cda0ad421cdc ;;
    esac
    mkdir "$root/stable"
    stable_archive="extstream-$stable_version-linux-$arch.tar.gz"
    curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
        --max-time 90 --max-filesize 8388608 \
        "https://github.com/Vyachean/extstream/releases/download/v$stable_version/$stable_archive" \
        -o "$root/stable/$stable_archive"
    printf '%s  %s\n' "$stable_hash" "$root/stable/$stable_archive" | sha256sum -c -
    PYTHONPATH=scripts python3 - "$root/stable/$stable_archive" "$stable_version" "$arch" "$stable_commit" <<'PY'
import sys
from pathlib import Path
from release import validate_archive
archive, version, arch, commit = sys.argv[1:]
validate_archive(Path(archive), version, arch, commit)
PY
    tar -xzf "$root/stable/$stable_archive" -C "$root/stable"
    install -m 0755 "$root/stable/extstream" "$root/bin/extstream"
    test "$("$root/bin/extstream" --version)" = "extstream $stable_version"
    state="$root/stable-state"
    seed_stable "$root/bin/extstream"
    install -m 0755 "$root/candidate/extstream" "$root/bin/extstream.new"
    mv -T "$root/bin/extstream.new" "$root/bin/extstream"
    check_candidate "$root/bin/extstream"
    cmp "$root/stable-export.json" "$root/export.json"
    echo "Published v1.0.0 archive replacement preserved installed and backup registry identities ($arch)"
fi

# Use the preinstalled Homebrew on the disposable Ubuntu 24.04 runner.
# Create a private local tap. Local preparation uses checked local archives;
# published mode retains the actual HTTPS URLs and uses a fresh download
# cache. A same-version preview uses a test-only formula revision.
brew=/home/linuxbrew/.linuxbrew/bin/brew
test -x "$brew"
eval "$("$brew" shellenv)"
export HOMEBREW_NO_AUTO_UPDATE=1 HOMEBREW_NO_INSTALL_CLEANUP=1 HOMEBREW_NO_ANALYTICS=1
if [[ "$mode" = published ]]; then
    export HOMEBREW_CACHE="$root/brew-cache"
fi
tap=extstream-ci/fixture
qualified="$tap/extstream"
test -z "$(brew list --formula | grep -x extstream || true)"
if brew tap | grep -Fxq "$tap"; then
    echo "Unexpected pre-existing test tap" >&2
    exit 1
fi
mkdir -p "$root/tap/Formula"
git -C "$root/tap" init -q
PYTHONPATH=scripts python3 - "$root/tap/Formula/extstream.rb" "$root/preview" "$mode" <<'PY'
import sys
from pathlib import Path
from release import formula, REPOSITORY
hashes = {
    "x86_64": "ce3af04397c6da744cca9119f3f5f98ad6e3adb9f6c74e416e395047ed32c70b",
    "aarch64": "1f818a8beab3fe3fe3f4ef57ea4892ca6b6fada856315d10ab330499aa01b6a7",
}
text = formula("0.1.0", hashes)
if sys.argv[3] == "local":
    text = text.replace(f"{REPOSITORY}/releases/download/v0.1.0", Path(sys.argv[2]).as_uri())
Path(sys.argv[1]).write_text(text)
PY
git -C "$root/tap" add Formula/extstream.rb
git -C "$root/tap" -c user.name=CI -c user.email=ci@example.invalid commit -qm preview
brew tap "$tap" "$root/tap"
brew install "$qualified"
brew test "$qualified"
preview_prefix="$(brew --prefix "$qualified")"
test "$("$preview_prefix/bin/extstream" --version)" = "extstream 0.1.0"
cmp "$root/preview/BUILD-INFO.txt" "$preview_prefix/share/extstream/BUILD-INFO.txt"
state="$root/brew-state"
seed_preview "$preview_prefix/bin/extstream"
formula_path="$(brew --repo "$tap")/Formula/extstream.rb"
python3 - "$dist/extstream.rb" "$formula_path" "$dist" "$version" "$mode" <<'PY'
import sys
from pathlib import Path
source, target, dist, version, mode = sys.argv[1:]
text = Path(source).read_text()
base = f"https://github.com/Vyachean/extstream/releases/download/v{version}"
assert text.count(base) == 2
if mode == "local":
    text = text.replace(base, Path(dist).as_uri())
if version == "0.1.0":
    text = text.replace('  version "0.1.0"\n', '  version "0.1.0"\n  revision 1\n')
Path(target).write_text(text)
PY
brew upgrade "$qualified"
brew test "$qualified"
prefix="$(brew --prefix "$qualified")"
check_candidate "$prefix/bin/extstream"
check_companion_keg "$prefix"
for file in LICENSE THIRD-PARTY-LICENSES.txt BUILD-INFO.txt README.md; do
    cmp "$root/candidate/$file" "$prefix/share/extstream/$file"
done
brew uninstall --force "$qualified"
cmp "$root/before.json" "$state/extstream/state.json"
# Fresh install of the candidate from the same generated test formula.
state="$root/brew-clean-state"
brew install "$qualified"
brew test "$qualified"
prefix="$(brew --prefix "$qualified")"
cmp "$root/candidate/BUILD-INFO.txt" "$prefix/share/extstream/BUILD-INFO.txt"
check_companion_keg "$prefix"
run_cli "$prefix/bin/extstream" export > "$root/clean-export.json"
python3 - "$root/clean-export.json" <<'PY'
import json
import sys
with open(sys.argv[1]) as f:
    assert json.load(f) == {"format": "extstream-sources", "version": 1, "sources": []}
PY
run_cli "$prefix/bin/extstream" list | grep -F 'No registered sources.'
test ! -e "$state"
brew uninstall --force "$qualified"
echo "Homebrew clean install, preview upgrade and state preservation passed ($arch, $mode URLs)"

# A new stable version must also upgrade the actual previous stable release
# through Homebrew, including mutation-capable registry metadata. Do not use
# a synthetic formula revision to claim a distinct-version upgrade.
if [[ "$version" != 0.* && "$version" != "$stable_version" ]]; then
    cp "$formula_path" "$root/candidate-formula.rb"
    PYTHONPATH=scripts python3 - "$formula_path" "$root/stable" "$mode" <<'PY'
import sys
from pathlib import Path
from release import formula, REPOSITORY
hashes = {
    "x86_64": "2b135958737f66864564eaa368639743cdb27fc01a324b71680b693689c27e5c",
    "aarch64": "f4943548acf11a858f335a7938e2958fafd4d206e98599a8dec7cda0ad421cdc",
}
text = formula("1.0.0", hashes)
if sys.argv[3] == "local":
    text = text.replace(f"{REPOSITORY}/releases/download/v1.0.0", Path(sys.argv[2]).as_uri())
Path(sys.argv[1]).write_text(text)
PY
    brew install "$qualified"
    brew test "$qualified"
    stable_prefix="$(brew --prefix "$qualified")"
    test "$("$stable_prefix/bin/extstream" --version)" = "extstream $stable_version"
    cmp "$root/stable/BUILD-INFO.txt" "$stable_prefix/share/extstream/BUILD-INFO.txt"
    state="$root/brew-stable-state"
    seed_stable "$stable_prefix/bin/extstream"
    cp "$root/candidate-formula.rb" "$formula_path"
    brew upgrade "$qualified"
    brew test "$qualified"
    prefix="$(brew --prefix "$qualified")"
    check_candidate "$prefix/bin/extstream"
    cmp "$root/stable-export.json" "$root/export.json"
    cmp "$root/candidate/BUILD-INFO.txt" "$prefix/share/extstream/BUILD-INFO.txt"
    check_companion_keg "$prefix"
    brew uninstall --force "$qualified"
    cmp "$root/before.json" "$state/extstream/state.json"
    echo "Homebrew v1.0.0 to $version upgrade preserved installed and backup registry identities ($arch, $mode URLs)"
fi
brew untap "$tap"
