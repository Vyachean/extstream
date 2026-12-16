#!/usr/bin/env bash
# Exercise the copy/paste README installer against local fixture archives.
set -euo pipefail
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
mkdir -p "$root/home" "$root/fixtures" "$root/bin"

python3 - "$root" <<'PY'
import io
import pathlib
import sys
import tarfile

root = pathlib.Path(sys.argv[1])
for version in ("1.1.3", "1.1.4"):
    archive = root / "fixtures" / f"extstream-{version}-linux-{__import__('platform').machine()}.tar.gz"
    with tarfile.open(archive, "w:gz") as tar:
        files = {
            "extstream": f"#!/bin/sh\necho extstream {version}\n".encode(),
            "LICENSE": f"license {version}\n".encode(),
            "THIRD-PARTY-LICENSES.txt": f"third party {version}\n".encode(),
            "BUILD-INFO.txt": f"version={version}\n".encode(),
            "README.md": f"package {version}\n".encode(),
        }
        for name, data in files.items():
            info = tarfile.TarInfo(name)
            info.size = len(data)
            info.mode = 0o755 if name == "extstream" else 0o644
            tar.addfile(info, io.BytesIO(data))
    digest = __import__('hashlib').sha256(archive.read_bytes()).hexdigest()
    (root / "fixtures" / f"{version}.sums").write_text(
        f"{digest}  extstream-{version}-linux-{__import__('platform').machine()}.tar.gz\n"
    )
PY

cat >"$root/bin/curl" <<'SH'
#!/usr/bin/env bash
set -euo pipefail
 : >"$CURL_MARKER"
args=("$@")
out=${args[${#args[@]}-1]}
url=${args[${#args[@]}-3]}
name=${url##*/}
case "$name" in
    SHA256SUMS) cp "$FIXTURE_DIR/$FIXTURE_VERSION.sums" "$out" ;;
    *) cp "$FIXTURE_DIR/$name" "$out" ;;
esac
SH
chmod +x "$root/bin/curl"
cat >"$root/bin/id" <<'SH'
#!/usr/bin/env bash
if [[ ${1:-} == -u ]]; then echo "${FAKE_UID:-1000}"; else exec /usr/bin/id "$@"; fi
SH
chmod +x "$root/bin/id"

python3 - "$root" <<'PY'
import pathlib
import re
import sys
text = pathlib.Path("README.md").read_text()
match = re.search(r"```bash\n(.*?)\n```", text, re.S)
assert match, "README installer block not found"
pathlib.Path(sys.argv[1], "installer.sh").write_text(match.group(1) + "\n")
PY

run_installer() {
    local version=$1 operation=$2 bad_checksum=${3:-no}
    if [[ $bad_checksum == yes ]]; then
        cp "$root/fixtures/extstream-$version-linux-$(uname -m).tar.gz" "$root/fixtures/original.tar.gz"
        printf 'corrupt' >> "$root/fixtures/extstream-$version-linux-$(uname -m).tar.gz"
    fi
    if env HOME="$root/home" PATH="$root/bin:/usr/bin:/bin" FIXTURE_DIR="$root/fixtures" \
        CURL_MARKER="$root/curl-called" FAKE_UID="${FAKE_UID:-1000}" \
        FIXTURE_VERSION="$version" VERSION="$version" OPERATION="$operation" \
        bash <(sed -e "s/^    version=.*/    version=$version/" \
               -e "s/^    operation=.*/    operation=$operation/" \
               -e 's/^    recovery_confirmed=.*/    recovery_confirmed=yes/' "$root/installer.sh"); then
        status=0
    else
        status=$?
    fi
    if [[ $bad_checksum == yes ]]; then
        mv "$root/fixtures/original.tar.gz" "$root/fixtures/extstream-$version-linux-$(uname -m).tar.gz"
    fi
    return "$status"
}

if env HOME="$root/home" PATH="$root/bin:/usr/bin:/bin" FIXTURE_DIR="$root/fixtures" \
    CURL_MARKER="$root/curl-called" FAKE_UID=0 bash "$root/installer.sh"; then
    echo 'root install unexpectedly proceeded' >&2
    exit 1
fi
test ! -e "$root/curl-called"
run_installer 1.1.3 install
dest="$root/home/.local/bin/extstream"
notices="$root/home/.local/share/extstream-package"
test "$("$dest")" = 'extstream 1.1.3'
rm -f "$root/curl-called"
if run_installer 1.1.3 install; then
    echo 'first-install path check unexpectedly allowed replacement' >&2
    exit 1
fi
test ! -e "$root/curl-called"
printf 'preserve state\n' >"$root/home/state.json"
sha256sum "$dest" "$notices"/* "$root/home/state.json" >"$root/before.sha256"
run_installer 1.1.4 upgrade
test "$("$dest")" = 'extstream 1.1.4'
grep -F 'version=1.1.4' "$notices/BUILD-INFO.txt"
grep -F 'preserve state' "$root/home/state.json"
sha256sum "$dest" "$notices"/* "$root/home/state.json" >"$root/upgraded.sha256"
cp "$root/upgraded.sha256" "$root/expected.sha256"
if run_installer 1.1.3 upgrade yes; then
    echo 'corrupt archive unexpectedly installed' >&2
    exit 1
fi
sha256sum -c "$root/expected.sha256"
echo 'README manual installer first install, verified replacement and checksum failure passed'
