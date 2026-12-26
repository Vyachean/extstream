#!/usr/bin/env bash
# Exercise the copy/paste README installer against local fixture archives.
set -euo pipefail
root=$(mktemp -d)
trap 'rm -rf -- "$root"' EXIT
mkdir -p "$root/home" "$root/fixtures" "$root/bin"
python3 - "$root" <<'PYFIX'
import hashlib, io, pathlib, sys, tarfile
base=pathlib.Path(sys.argv[1])
# 1.1.x and 1.3.1-or-earlier fixtures are historical; 1.4.x fixtures carry companion.zip.
# 1.4.2 is missing it, 1.4.3 links it, 1.4.4 adds an unexpected member. 1.4.5 makes it a
# hard link to another member, 1.4.6 a FIFO, and 1.4.7 repeats the regular member.
companion_versions={"1.4.0","1.4.1","1.4.3","1.4.4","1.4.5","1.4.6","1.4.7"}
for version in ("1.1.3", "1.1.4", "1.4.0", "1.4.1", "1.4.2", "1.4.3", "1.4.4", "1.4.5", "1.4.6", "1.4.7", "1.4.8"):
  (base/"fixtures"/f"{version}.sums").write_text("")
  companion=f"companion bundle {version}\n".encode()
  (base/"fixtures"/f"{version}.companion").write_bytes(companion)
  for arch in ("x86_64", "aarch64"):
    archive=base/"fixtures"/f"extstream-{version}-linux-{arch}.tar.gz"
    files={"extstream":f"#!/bin/sh\necho extstream {version}\n".encode(), "LICENSE":f"license {version}\n".encode(), "THIRD-PARTY-LICENSES.txt":f"third party {version}\n".encode(), "BUILD-INFO.txt":f"version={version}\n".encode(), "README.md":f"package {version}\n".encode()}
    if version in companion_versions or version=="1.4.8": files["companion.zip"]=companion
    if version=="1.4.4": files["extra.txt"]=b"unexpected\n"
    entries=list(files.items())
    if version=="1.4.7": entries.append(("companion.zip",companion))
    with tarfile.open(archive,"w:gz") as tar:
      for name,data in entries:
        if name=="companion.zip" and version=="1.4.3":
          link=tarfile.TarInfo(name); link.type=tarfile.SYMTYPE; link.linkname="/etc/passwd"; tar.addfile(link); continue
        if name=="companion.zip" and version=="1.4.5":
          link=tarfile.TarInfo(name); link.type=tarfile.LNKTYPE; link.linkname="extstream"; tar.addfile(link); continue
        if name=="companion.zip" and version=="1.4.6":
          fifo=tarfile.TarInfo(name); fifo.type=tarfile.FIFOTYPE; fifo.mode=0o644; tar.addfile(fifo); continue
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
test ! -e "$notices/companion-1.1.3.zip"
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

# Later releases must place their verified companion as a versioned package file.
companion_home="$root/companion-home"
companion_dir="$companion_home/.local/share/extstream-package"
companion_run(){ TEST_HOME="$companion_home" run_installer "$@"; }
expect_companion_failure(){ if TEST_HOME="$companion_home" run_installer "$@"; then echo "companion case unexpectedly succeeded: $*" >&2; exit 1; fi; }
snapshot(){ sha256sum "$companion_home/.local/bin/extstream" "$companion_dir"/* >"$1"; }
no_staging(){ test -z "$(find "$companion_dir" "$companion_home/.local/bin" -maxdepth 1 -name '.*' -print)"; }
rm -rf "$companion_home"; mkdir -p "$companion_home"
companion_run 1.4.0 install no x86_64
test "$("$companion_home/.local/bin/extstream")" = 'extstream 1.4.0'
cmp "$root/fixtures/1.4.0.companion" "$companion_dir/companion-1.4.0.zip"
no_staging
companion_run 1.4.1 upgrade no x86_64
test "$("$companion_home/.local/bin/extstream")" = 'extstream 1.4.1'
# Predecessor package is preserved byte-for-byte beside the new versioned package.
cmp "$root/fixtures/1.4.0.companion" "$companion_dir/companion-1.4.0.zip"
cmp "$root/fixtures/1.4.1.companion" "$companion_dir/companion-1.4.1.zip"
no_staging
snapshot "$root/companion-expected.sha256"
# Missing, symlinked, hard-linked, FIFO, duplicate and extra members fail before any executable or package changes.
for case_version in 1.4.2 1.4.3 1.4.4 1.4.5 1.4.6 1.4.7; do
 expect_companion_failure "$case_version" upgrade no x86_64
 sha256sum -c "$root/companion-expected.sha256"
 test ! -e "$companion_dir/companion-$case_version.zip"
 no_staging
done
# Checksum failure on a companion-bearing archive preserves the predecessor too.
expect_companion_failure 1.4.1 upgrade yes aarch64
sha256sum -c "$root/companion-expected.sha256"
# Drive the same documented install/upgrade entrypoint used by users, with
# verified local release-shaped fixtures. This checks its canonical manual
# layout instead of manually copying binaries and packages into lookalike dirs.
entrypoint_home="$root/manual-entrypoint-home"
env HOME="$entrypoint_home" PATH="$root/bin:/usr/bin:/bin" FIXTURE_DIR="$root/fixtures" \
    CURL_MARKER="$root/curl-called" FAKE_UID=1000 FAKE_ARCH=x86_64 FIXTURE_VERSION=1.4.1 \
    bash <(sed -e 's/^    version=.*/    version=1.4.1/' -e 's/^    operation=.*/    operation=install/' "$root/installer.sh")
test "$("$entrypoint_home/.local/bin/extstream")" = 'extstream 1.4.1'
env HOME="$entrypoint_home" PATH="$root/bin:/usr/bin:/bin" FIXTURE_DIR="$root/fixtures" \
    CURL_MARKER="$root/curl-called" FAKE_UID=1000 FAKE_ARCH=x86_64 FIXTURE_VERSION=1.4.8 \
    bash <(sed -e 's/^    version=.*/    version=1.4.8/' -e 's/^    operation=.*/    operation=upgrade/' \
        -e 's/^    recovery_confirmed=.*/    recovery_confirmed=yes/' "$root/installer.sh")
test "$("$entrypoint_home/.local/bin/extstream")" = 'extstream 1.4.8'
test "$(stat -c '%a' "$entrypoint_home/.local/bin/extstream")" = 755
test "$(stat -c '%a' "$entrypoint_home/.local/share/extstream-package/companion-1.4.8.zip")" = 644
cmp "$root/fixtures/1.4.8.companion" "$entrypoint_home/.local/share/extstream-package/companion-1.4.8.zip"
for notice in LICENSE THIRD-PARTY-LICENSES.txt BUILD-INFO.txt README.md; do test -f "$entrypoint_home/.local/share/extstream-package/$notice"; done
cmp "$root/fixtures/1.4.1.companion" "$entrypoint_home/.local/share/extstream-package/companion-1.4.1.zip"
# A differing or symlinked existing versioned package is a conflict, not an overwrite.
mv "$companion_dir/companion-1.4.1.zip" "$root/companion-1.4.1.keep"
printf 'other bundle\n' >"$companion_dir/companion-1.4.1.zip"
snapshot "$root/conflict-expected.sha256"
expect_companion_failure 1.4.1 upgrade no x86_64
sha256sum -c "$root/conflict-expected.sha256"
rm -f "$companion_dir/companion-1.4.1.zip"
ln -s "$root/companion-1.4.1.keep" "$companion_dir/companion-1.4.1.zip"
expect_companion_failure 1.4.1 upgrade no x86_64
test -L "$companion_dir/companion-1.4.1.zip"
rm -f "$companion_dir/companion-1.4.1.zip"
mv "$root/companion-1.4.1.keep" "$companion_dir/companion-1.4.1.zip"
# Retrying the identical verified package is accepted and keeps exact bytes.
companion_run 1.4.1 upgrade no x86_64
cmp "$root/fixtures/1.4.1.companion" "$companion_dir/companion-1.4.1.zip"
sha256sum -c "$root/companion-expected.sha256"
# A first install must not adopt an existing differing package for that version.
conflict_home="$root/companion-conflict-home"
mkdir -p "$conflict_home/.local/share/extstream-package"
printf 'stale bundle\n' >"$conflict_home/.local/share/extstream-package/companion-1.4.0.zip"
if TEST_HOME="$conflict_home" run_installer 1.4.0 install no x86_64; then echo 'install over stale package unexpectedly succeeded' >&2; exit 1; fi
test ! -e "$conflict_home/.local/bin/extstream"
grep -Fx 'stale bundle' "$conflict_home/.local/share/extstream-package/companion-1.4.0.zip"
# The aarch64 archive carries identical companion bytes and installs the same package.
arch_home="$root/companion-arm-home"
TEST_HOME="$arch_home" run_installer 1.4.0 install no aarch64
cmp "$root/fixtures/1.4.0.companion" "$arch_home/.local/share/extstream-package/companion-1.4.0.zip"
echo 'README manual installer local fixture checks passed'
