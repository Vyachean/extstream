#!/usr/bin/env bash
# Exercise the copy/paste README installer against local fixture archives.
set -euo pipefail
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
mkdir -p "$root/home" "$root/fixtures" "$root/bin"
python3 - "$root" <<'PYFIX'
import hashlib, io, pathlib, sys, tarfile
base=pathlib.Path(sys.argv[1])
for version in ("1.1.3", "1.1.4"):
  (base/"fixtures"/f"{version}.sums").write_text("")
  for arch in ("x86_64", "aarch64"):
    archive=base/"fixtures"/f"extstream-{version}-linux-{arch}.tar.gz"
    with tarfile.open(archive,"w:gz") as tar:
      files={"extstream":f"#!/bin/sh\necho extstream {version}\n".encode(), "LICENSE":f"license {version}\n".encode(), "THIRD-PARTY-LICENSES.txt":f"third party {version}\n".encode(), "BUILD-INFO.txt":f"version={version}\n".encode(), "README.md":f"package {version}\n".encode()}
      for name,data in files.items():
        item=tarfile.TarInfo(name); item.size=len(data); item.mode=0o755 if name=="extstream" else 0o644; tar.addfile(item,io.BytesIO(data))
    digest=hashlib.sha256(archive.read_bytes()).hexdigest()
    (base/"fixtures"/f"{version}.sums").open("a").write(f"{digest}  extstream-{version}-linux-{arch}.tar.gz\n")
PYFIX
cat >"$root/bin/curl" <<'MOCKCURL'
#!/usr/bin/env bash
set -euo pipefail
: >"$CURL_MARKER"; args=("$@"); out=${args[${#args[@]}-1]}; url=${args[${#args[@]}-3]}; name=${url##*/}
case "$name" in
 SHA256SUMS) case "${MANIFEST_MODE:-ok}" in missing) printf 'deadbeef  unrelated.tar.gz\n' >"$out";; ambiguous) cat "$FIXTURE_DIR/$FIXTURE_VERSION.sums" "$FIXTURE_DIR/$FIXTURE_VERSION.sums" >"$out";; *) cp "$FIXTURE_DIR/$FIXTURE_VERSION.sums" "$out";; esac;;
 *) [[ ${DOWNLOAD_MODE:-ok} != missing ]] || exit 22; cp "$FIXTURE_DIR/$name" "$out";;
esac
MOCKCURL
cat >"$root/bin/install" <<'MOCKINSTALL'
#!/usr/bin/env bash
set -euo pipefail
if [[ ${FAIL_STAGING_COPY:-no} == yes && "${*: -1}" == */.extstream.* ]]; then
  echo 'simulated staging copy failure' >&2
  exit 1
fi
exec /usr/bin/install "$@"
MOCKINSTALL
cat >"$root/bin/uname" <<'MOCKUNAME'
#!/usr/bin/env bash
if [[ ${1:-} == -m ]]; then echo "${FAKE_ARCH:-$(/usr/bin/uname -m)}"; else exec /usr/bin/uname "$@"; fi
MOCKUNAME
cat >"$root/bin/id" <<'MOCKID'
#!/usr/bin/env bash
if [[ ${1:-} == -u ]]; then echo "${FAKE_UID:-1000}"; else exec /usr/bin/id "$@"; fi
MOCKID
chmod +x "$root/bin/curl" "$root/bin/install" "$root/bin/uname" "$root/bin/id"
python3 - "$root" <<'PYEXTRACT'
import pathlib,re,sys
text=pathlib.Path("README.md").read_text(); match=re.search(r"```bash\n(.*?)\n```",text,re.S)
assert match,"README installer block not found"
pathlib.Path(sys.argv[1],"installer.sh").write_text(match.group(1)+"\n")
PYEXTRACT
expect_failure(){ local label=$1; shift; if "$@"; then echo "$label unexpectedly succeeded" >&2; exit 1; fi; }
run_installer(){
 local version=$1 operation=$2 bad=${3:-no} arch=${4:-x86_64}
 local fixture="$root/fixtures/extstream-$version-linux-$arch.tar.gz"
 if [[ $bad == yes ]]; then cp "$fixture" "$root/fixtures/original.tar.gz"; printf corrupt >>"$fixture"; fi
 local status=0
 env HOME="${TEST_HOME:-$root/home}" PATH="$root/bin:/usr/bin:/bin" FIXTURE_DIR="$root/fixtures" CURL_MARKER="$root/curl-called" FAKE_UID=1000 FAKE_ARCH="$arch" FIXTURE_VERSION="$version" FAIL_STAGING_COPY="${FAIL_STAGING_COPY:-no}" bash <(sed -e "s/^    version=.*/    version=$version/" -e "s/^    operation=.*/    operation=$operation/" -e 's/^    recovery_confirmed=.*/    recovery_confirmed=yes/' "$root/installer.sh") || status=$?
 if [[ $bad == yes ]]; then mv "$root/fixtures/original.tar.gz" "$fixture"; fi
 return "$status"
}
if env HOME="$root/home" PATH="$root/bin:/usr/bin:/bin" FIXTURE_DIR="$root/fixtures" CURL_MARKER="$root/curl-called" FAKE_UID=0 bash "$root/installer.sh"; then exit 1; fi
test ! -e "$root/curl-called"
expect_failure unsupported env HOME="$root/home" PATH="$root/bin:/usr/bin:/bin" FIXTURE_DIR="$root/fixtures" CURL_MARKER="$root/curl-called" FAKE_UID=1000 FAKE_ARCH=mips bash "$root/installer.sh"
test ! -e "$root/curl-called"
mkdir -p "$root/otherpath"; printf '#!/bin/sh\n' >"$root/otherpath/extstream"; chmod +x "$root/otherpath/extstream"
expect_failure path-command env HOME="$root/home" PATH="$root/otherpath:$root/bin:/usr/bin:/bin" FIXTURE_DIR="$root/fixtures" CURL_MARKER="$root/curl-called" FAKE_UID=1000 bash "$root/installer.sh"
test ! -e "$root/curl-called"
run_installer 1.1.3 install no x86_64
dest="$root/home/.local/bin/extstream"; notices="$root/home/.local/share/extstream-package"; test "$("$dest")" = 'extstream 1.1.3'
rm -rf "$root/home/.local/bin" "$notices"; run_installer 1.1.3 install no aarch64; test "$("$dest")" = 'extstream 1.1.3'
# Partial first install: one verified notice already exists and matching retry must finish.
rm -f "$dest"; rm -rf "$notices"; mkdir -p "$notices"
python3 - "$root" <<'PYNOTICE'
import pathlib,tarfile,sys
r=pathlib.Path(sys.argv[1])
with tarfile.open(r/'fixtures/extstream-1.1.3-linux-aarch64.tar.gz') as t: (r/'home/.local/share/extstream-package/LICENSE').write_bytes(t.extractfile('LICENSE').read())
PYNOTICE
run_installer 1.1.3 install no aarch64; test -x "$dest"; test -f "$notices/README.md"
# A failed first-install staging copy leaves notices recoverable and no partial executable.
rm -f "$dest"; rm -rf "$notices"; mkdir -p "$notices"; printf 'keep unknown\n' >"$notices/unknown.txt"
printf 'preserve state\n' >"$root/home/state.json"
if FAIL_STAGING_COPY=yes run_installer 1.1.3 install no aarch64; then echo 'staging failure unexpectedly succeeded' >&2; exit 1; fi
test ! -e "$dest"; grep -Fx 'keep unknown' "$notices/unknown.txt"; grep -F 'preserve state' "$root/home/state.json"
run_installer 1.1.3 install no aarch64
test "$($dest)" = 'extstream 1.1.3'; grep -Fx 'keep unknown' "$notices/unknown.txt"; test -f "$notices/README.md"
rm -f "$root/curl-called"; expect_failure existing run_installer 1.1.3 install no aarch64; test ! -e "$root/curl-called"
# Require explicit recovery acknowledgement before upgrade network access.
sed -e 's/^    operation=.*/    operation=upgrade/' -e 's/^    recovery_confirmed=.*/    recovery_confirmed=no/' "$root/installer.sh" >"$root/unconfirmed.sh"
rm -f "$root/curl-called"
if env HOME="$root/home" PATH="$root/bin:/usr/bin:/bin" FIXTURE_DIR="$root/fixtures" CURL_MARKER="$root/curl-called" FAKE_UID=1000 bash "$root/unconfirmed.sh" 2>"$root/unconfirmed.err"; then exit 1; fi
grep -F 'Stop Extstream work and its timer/service, resolve pending recovery' "$root/unconfirmed.err"
test ! -e "$root/curl-called"
printf 'preserve state\n' >"$root/home/state.json"; printf 'unrelated staging file\n' >"$dest.new"
run_installer 1.1.4 upgrade no aarch64; test "$("$dest")" = 'extstream 1.1.4'; grep -Fx 'unrelated staging file' "$dest.new"
test -z "$(find "$(dirname "$dest")" -maxdepth 1 -name '.extstream.*' -print)"; grep -F 'preserve state' "$root/home/state.json"
sha256sum "$dest" "$notices"/* "$root/home/state.json" >"$root/expected.sha256"
expect_failure checksum run_installer 1.1.3 upgrade yes aarch64; sha256sum -c "$root/expected.sha256"
for mode in missing ambiguous; do
 rm -rf "$root/negative-home"; mkdir -p "$root/negative-home"
 if env HOME="$root/negative-home" PATH="$root/bin:/usr/bin:/bin" FIXTURE_DIR="$root/fixtures" CURL_MARKER="$root/curl-called" FAKE_UID=1000 FAKE_ARCH=x86_64 FIXTURE_VERSION=1.1.3 MANIFEST_MODE="$mode" bash <(sed 's/^    version=.*/    version=1.1.3/' "$root/installer.sh"); then exit 1; fi
 test ! -e "$root/negative-home/.local/bin/extstream"
done
rm -rf "$root/negative-home"; mkdir -p "$root/negative-home"
if env HOME="$root/negative-home" PATH="$root/bin:/usr/bin:/bin" FIXTURE_DIR="$root/fixtures" CURL_MARKER="$root/curl-called" FAKE_UID=1000 FAKE_ARCH=x86_64 FIXTURE_VERSION=1.1.3 DOWNLOAD_MODE=missing bash <(sed 's/^    version=.*/    version=1.1.3/' "$root/installer.sh"); then exit 1; fi
test ! -e "$root/negative-home/.local/bin/extstream"
echo 'README manual installer local fixture checks passed'
