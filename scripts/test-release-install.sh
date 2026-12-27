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
# Optional test-only distinct-version overlay (local mode only): an absolute
# directory with the archives and formula from scripts/release_overlay.py. It
# is never a release preview, never published and never feeds publication.
# The selector below decides which distinct-version side is used:
#   fixture: version 1.4.1 (local equal-version preview); overlay to 1.4.2.
#   actual:  version newer than 1.4.1; candidate archives in $dist are used.
#   none:    published 1.4.1 in published mode, or older; no distinct-version gate.
overlay="${6:-}"
overlay_version="${7:-}"
case "$mode" in
    local) test -n "$candidate" && test "${candidate:0:1}" = / && test -d "$candidate" || { echo "Local mode requires an absolute candidate checkout" >&2; exit 1; } ;;
    published) test "$version" != "0.1.0" && test -z "$candidate" && test -z "$overlay" || { echo "Published mode requires a non-preview version, no candidate and no overlay" >&2; exit 1; } ;;
    *) echo "Unknown installation test mode" >&2; exit 1 ;;
esac
gate=$(python3 scripts/release_overlay.py plan "$version" "$mode")
read -r gate_kind gate_version <<< "$gate"
case "$gate_kind" in
    fixture)
        test "$mode" = local && test "${overlay:0:1}" = / && test -d "$overlay" && test "$overlay_version" = "$gate_version" ||
            { echo "Version $version requires the local test-only overlay directory and version $gate_version" >&2; exit 1; }
        ;;
    actual|none)
        test -z "$overlay" && test -z "$overlay_version" ||
            { echo "Version $version must not receive a test-only overlay" >&2; exit 1; }
        ;;
    *) echo "Unknown distinct-version gate: $gate_kind" >&2; exit 1 ;;
esac
arch="$(uname -m)"
describe_path() {
    local path="$1"
    if [[ -L "$path" ]]; then
        printf 'path=%s mode=%s owner=%s type=symlink target=%s\n' \
            "$path" "$(stat -c '%a' "$path")" "$(stat -c '%U' "$path")" "$(readlink "$path")" >&2
    elif [[ -e "$path" ]]; then
        printf 'path=%s mode=%s owner=%s type=%s\n' \
            "$path" "$(stat -c '%a' "$path")" "$(stat -c '%U' "$path")" "$(stat -c '%F' "$path")" >&2
    else
        printf 'path=%s missing\n' "$path" >&2
    fi
}
assert_keg_file() {
    local path="$1" kind="$2" mode owner bits
    describe_path "$path"
    [[ -f "$path" && ! -L "$path" ]] || { echo "Expected regular non-symlink keg file: $path" >&2; return 1; }
    mode="$(stat -c '%a' "$path")"
    owner="$(stat -c '%U' "$path")"
    [[ "$owner" = root || "$owner" = "$(id -un)" ]] || { echo "Unexpected keg file owner $owner: $path" >&2; return 1; }
    bits=$((8#$mode))
    if [[ "$kind" = executable ]]; then
        (( (bits & 0111) != 0 )) || { echo "Keg executable has no execute bits: $path" >&2; return 1; }
    fi
}
assert_keg_dir() {
    local path="$1" mode owner bits
    describe_path "$path"
    [[ -d "$path" && ! -L "$path" ]] || { echo "Expected real keg directory: $path" >&2; return 1; }
    mode="$(stat -c '%a' "$path")"
    owner="$(stat -c '%U' "$path")"
    [[ "$owner" = root || "$owner" = "$(id -un)" ]] || { echo "Unexpected keg directory owner $owner: $path" >&2; return 1; }
    bits=$((8#$mode))
}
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

# Verify a real published v1.4.1 archive predecessor and upgrade it in place
# with the exact candidate archive already validated above. Keep source and
# previous-tree identities so the archive replacement must preserve state.
if [[ "$version" != 0.* ]]; then
    predecessor_version=1.4.1
    predecessor_archive="extstream-$predecessor_version-linux-$arch.tar.gz"
    predecessor_dir="$root/manual-v141"
    mkdir "$predecessor_dir"
    curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
        --max-time 90 --max-filesize 8388608 \
        "https://github.com/Vyachean/extstream/releases/download/v$predecessor_version/$predecessor_archive" \
        -o "$predecessor_dir/$predecessor_archive"
    curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
        --max-time 60 --max-filesize 1048576 \
        "https://github.com/Vyachean/extstream/releases/download/v$predecessor_version/SHA256SUMS" \
        -o "$predecessor_dir/SHA256SUMS"
    (cd "$predecessor_dir" && awk -v archive="$predecessor_archive" 'NF == 2 && ($2 == archive || $2 == "*" archive) {n++; line=$0} END {if (n != 1) exit 1; print line}' SHA256SUMS | sha256sum --check --strict)
    python3 -I - "$predecessor_dir/$predecessor_archive" "$predecessor_dir" "$PWD/scripts" "$arch" <<'PYARCHIVE'
import pathlib, sys, tarfile
archive_path, destination, script_dir, expected_arch = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2]), sys.argv[3], sys.argv[4]
sys.path.insert(0, script_dir)
from release import validate_archive
with tarfile.open(archive_path, "r:gz") as archive:
    members = archive.getmembers()
    expected = sorted(["extstream", "LICENSE", "THIRD-PARTY-LICENSES.txt", "BUILD-INFO.txt", "README.md", "companion.zip"])
    assert sorted(member.name for member in members) == expected
    assert all(member.isfile() for member in members)
    info = archive.extractfile("BUILD-INFO.txt").read().decode("utf-8").splitlines()
    assert info[0] == "Version: 1.4.1"
    commit = info[1].removeprefix("Commit: ")
    architecture = info[2].removeprefix("Architecture: ")
assert architecture == expected_arch, (architecture, expected_arch)
validate_archive(archive_path, "1.4.1", architecture, commit)
with tarfile.open(archive_path, "r:gz") as archive:
    archive.extractall(destination)
PYARCHIVE
    test "$("$predecessor_dir/extstream" --version)" = "extstream $predecessor_version"
    test "$(stat -c '%a' "$predecessor_dir/extstream")" = 755
    state="$root/manual-v141-state"
    seed_stable "$predecessor_dir/extstream"
    cp "$root/before.json" "$root/manual-v141-before.json"
    manual_bin="$root/manual-v141-bin"
    manual_data="$root/manual-v141-data"
    mkdir -m 0700 "$manual_bin" "$manual_data"
    install -m 0755 "$predecessor_dir/extstream" "$manual_bin/extstream"
    install -d -m 0755 "$manual_data/extstream-package"
    install -m 0644 "$predecessor_dir/companion.zip" "$manual_data/extstream-package/companion-$predecessor_version.zip"
    test "$("$manual_bin/extstream" --version)" = "extstream $predecessor_version"
    install -m 0755 "$root/candidate/extstream" "$manual_bin/.extstream.next"
    mv -fT "$manual_bin/.extstream.next" "$manual_bin/extstream"
    install -m 0644 "$root/candidate/companion.zip" "$manual_data/extstream-package/companion-$version.zip"
    test "$("$manual_bin/extstream" --version)" = "extstream $version"
    test "$(stat -c '%a' "$manual_bin/extstream")" = 755
    cmp "$root/candidate/extstream" "$manual_bin/extstream"
    cmp "$root/candidate/companion.zip" "$manual_data/extstream-package/companion-$version.zip"
    run_cli "$manual_bin/extstream" list | grep -F 'keep@example.org'
    run_cli "$manual_bin/extstream" export > "$root/manual-v141-export.json"
    cmp "$root/manual-v141-before.json" "$state/extstream/state.json"
    cmp "$root/stable-export.json" "$root/manual-v141-export.json"
    test ! -e "$root/data/gnome-shell/extensions/keep@example.org"
    test ! -e "$state/extstream/intent.json"
    echo "Verified published v1.4.1 manual archive upgrade to $version preserved source and previous identity ($arch)"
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
# Distinct-version Homebrew upgrade of the genuine published v1.4.1 keg. The
# candidate side is a 1.4.2 test-only overlay for today's equal-version preview,
# or its own verified archives and formula for a later candidate. Brew's stable
# launcher must resolve to the new canonical keg, and cleanup removes the old keg.
if [[ "$gate_kind" != none ]]; then
    set -E
    trap 'status=$?; echo "Distinct-version Homebrew assertion failed at line $LINENO: $BASH_COMMAND (status $status)" >&2; for diagnostic_path in "${old_keg:-}" "${new_keg:-}" "${stable_launcher:-}"; do [[ -n "$diagnostic_path" ]] && describe_path "$diagnostic_path"; done; exit "$status"' ERR
    # Local mode passes local archive and formula URLs for the new side only; published
    # mode keeps the exact published HTTPS formula for the candidate.
    if [[ "$gate_kind" = fixture ]]; then
        new_dir="$overlay"
    else
        new_dir="$dist"
    fi
    new_version="$gate_version"
    new_archive="$new_dir/extstream-$new_version-linux-$arch.tar.gz"
    predecessor_version=1.4.1
    predecessor_x86_hash=12a66a19b8d83c4cbd7dc0f77a1f78a66db5adbb096d9130c0a48c100de761e0
    predecessor_arm_hash=97bc12bb8481c214711d9881dc0da608e7aea8e3198d4c0af3027850092a46b0
    predecessor_formula_hash=3ad671b8ce4509856525c9696f4a5425c46839df3e97efe7a7b216de5b0961b6
    case "$arch" in
        x86_64) predecessor_hash="$predecessor_x86_hash" ;;
        aarch64) predecessor_hash="$predecessor_arm_hash" ;;
        *) exit 1 ;;
    esac
    predecessor_dir="$root/predecessor"
    predecessor_archive="extstream-$predecessor_version-linux-$arch.tar.gz"
    mkdir "$predecessor_dir"
    curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
        --max-time 90 --max-filesize 8388608 \
        "https://github.com/Vyachean/extstream/releases/download/v$predecessor_version/$predecessor_archive" \
        -o "$predecessor_dir/$predecessor_archive"
    curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
        --max-time 60 --max-filesize 1048576 \
        "https://github.com/Vyachean/extstream/releases/download/v$predecessor_version/extstream.rb" \
        -o "$predecessor_dir/extstream.rb"
    printf '%s  %s\n' "$predecessor_hash" "$predecessor_dir/$predecessor_archive" | sha256sum -c -
    printf '%s  %s\n' "$predecessor_formula_hash" "$predecessor_dir/extstream.rb" | sha256sum -c -
    PYTHONPATH=scripts python3 - "$predecessor_dir/$predecessor_archive" "$predecessor_dir/extstream.rb" \
        "$arch" "$predecessor_x86_hash" "$predecessor_arm_hash" <<'PY'
import sys
from pathlib import Path
from release import formula, validate_archive
archive, published, arch, x86_hash, arm_hash = sys.argv[1:]
import tarfile
with tarfile.open(archive, "r:gz") as package:
    info = package.extractfile("BUILD-INFO.txt").read().decode("utf-8").splitlines()
    commit = info[1].removeprefix("Commit: ")
validate_archive(Path(archive), "1.4.1", arch, commit)
generated = formula("1.4.1", {"x86_64": x86_hash, "aarch64": arm_hash}, companion=True)
if Path(published).read_text(encoding="utf-8") != generated:
    raise SystemExit("Published 1.4.1 formula differs from the companion-bearing generated formula")
PY
    mkdir "$predecessor_dir/unpacked"
    tar -xzf "$predecessor_dir/$predecessor_archive" -C "$predecessor_dir/unpacked"
    test -f "$predecessor_dir/unpacked/companion.zip"
    test "$(head -n 1 "$predecessor_dir/unpacked/BUILD-INFO.txt")" = "Version: 1.4.1"
    # Predecessor formula: local file URLs only for the
    # archives verified above; the bytes and version identities are unchanged.
    python3 - "$predecessor_dir/extstream.rb" "$formula_path" "$predecessor_dir" "$predecessor_version" <<'PY'
import sys
from pathlib import Path
source, target, directory, version = sys.argv[1:]
text = Path(source).read_text(encoding="utf-8")
base = f"https://github.com/Vyachean/extstream/releases/download/v{version}"
assert text.count(base) == 2
Path(target).write_text(text.replace(base, Path(directory).as_uri()), encoding="utf-8")
PY
    brew install "$qualified"
    brew test "$qualified"
    old_prefix="$(brew --prefix "$qualified")"
    old_keg="$(realpath "$old_prefix")"
    test "$(basename "$old_keg")" = "$predecessor_version"
    test "$(basename "$(dirname "$old_keg")")" = extstream
    test "$("$old_prefix/bin/extstream" --version)" = "extstream $predecessor_version"
    assert_keg_dir "$old_keg"
    assert_keg_dir "$old_keg/bin"
    assert_keg_dir "$old_keg/share"
    assert_keg_dir "$old_keg/share/extstream"
    assert_keg_file "$old_keg/bin/extstream" executable
    assert_keg_file "$old_keg/share/extstream/companion.zip" data
    cmp "$predecessor_dir/unpacked/BUILD-INFO.txt" "$old_keg/share/extstream/BUILD-INFO.txt"
    cmp "$predecessor_dir/unpacked/companion.zip" "$old_keg/share/extstream/companion.zip"
    state="$root/brew-distinct-state"
    seed_stable "$old_prefix/bin/extstream"
    cp "$state/extstream/state.json" "$root/distinct-before.json"
    # The new side's archive is verified as an exact bundle for its own version and commit.
    # The fixture is built from this commit; the actual candidate was checked above.
    PYTHONPATH=scripts python3 - "$new_archive" "$new_version" "$arch" "$commit" <<'PY'
import sys
from pathlib import Path
from release import validate_archive
archive, version, arch, commit = sys.argv[1:]
validate_archive(Path(archive), version, arch, commit)
PY
    # Local mode points the new formula at its local archives; published mode keeps HTTPS URLs.
    python3 - "$new_dir/extstream.rb" "$formula_path" "$new_dir" "$new_version" "$mode" <<'PY'
import sys
from pathlib import Path
source, target, directory, version, mode = sys.argv[1:]
text = Path(source).read_text(encoding="utf-8")
base = f"https://github.com/Vyachean/extstream/releases/download/v{version}"
assert text.count(base) == 2
if mode == "local":
    text = text.replace(base, Path(directory).as_uri())
Path(target).write_text(text, encoding="utf-8")
PY
    brew upgrade "$qualified"
    brew test "$qualified"
    new_prefix="$(brew --prefix "$qualified")"
    new_keg="$(realpath "$new_prefix")"
    test "$new_keg" = "$(dirname "$old_keg")/$new_version"
    test -x "$old_keg/bin/extstream"
    test "$("$new_prefix/bin/extstream" --version)" = "extstream $new_version"
    # Upgrade alone keeps the old keg (HOMEBREW_NO_INSTALL_CLEANUP); cleanup removes it explicitly.
    brew cleanup "$qualified"
    test ! -e "$old_keg"
    test ! -e "$old_keg/bin/extstream"
    test "$(realpath "$old_prefix")" = "$new_keg"
    stable_launcher="$(brew --prefix)/bin/extstream"
    describe_path "$stable_launcher"
    test -L "$stable_launcher"
    launcher_owner="$(stat -c '%U' "$stable_launcher")"
    [[ "$launcher_owner" = root || "$launcher_owner" = "$(id -un)" ]]
    test "$(realpath "$stable_launcher")" = "$new_keg/bin/extstream"
    test "$(readlink "$stable_launcher")" = "../Cellar/extstream/$new_version/bin/extstream"
    test "$("$stable_launcher" --version)" = "extstream $new_version"
    new_unpacked="$root/new-unpacked"
    mkdir "$new_unpacked"
    tar -xzf "$new_archive" -C "$new_unpacked"
    assert_keg_dir "$new_keg"
    assert_keg_dir "$new_keg/bin"
    assert_keg_dir "$new_keg/share"
    assert_keg_dir "$new_keg/share/extstream"
    assert_keg_file "$new_keg/bin/extstream" executable
    assert_keg_file "$new_keg/share/extstream/companion.zip" data
    cmp "$new_unpacked/extstream" "$new_keg/bin/extstream"
    cmp "$new_unpacked/companion.zip" "$new_keg/share/extstream/companion.zip"
    cmp "$new_unpacked/BUILD-INFO.txt" "$new_keg/share/extstream/BUILD-INFO.txt"
    cmp "$root/distinct-before.json" "$state/extstream/state.json"
    run_cli "$stable_launcher" list | grep -F 'keep@example.org'
    echo "Distinct-version Homebrew packaging upgrade ($gate_kind, $mode URLs): $predecessor_version keg removed; $new_version keg resolved by exact stable launcher; package bytes, file types, owners and execute bits verified; observed permissions are diagnostic only; registry unchanged ($arch). GNOME companion runtime trust is covered separately by the private-prefix fixture."
    brew uninstall --force "$qualified"
    cmp "$root/distinct-before.json" "$state/extstream/state.json"
    trap - ERR
fi
brew untap "$tap"
