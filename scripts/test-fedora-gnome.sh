#!/usr/bin/env bash
# Run the production CLI in a real Fedora VM, not a mock host or container.
set -euo pipefail
test "${GITHUB_ACTIONS:-}" = true
umask 077
# The workflow grants contents:read only. Never put the credential in
# cloud-init metadata, command-line arguments, or the diagnostic directory.
test -n "${EXTSTREAM_GITHUB_TOKEN:-}"
root="$(mktemp -d "${RUNNER_TEMP:?}/extstream-fedora.XXXXXX")"
logs="$RUNNER_TEMP/extstream-fedora-logs"
mkdir -p "$logs" "$root/seed"
trap 'rm -rf -- "$root"' EXIT
printf '%s' "$EXTSTREAM_GITHUB_TOKEN" > "$root/seed/github-token"
unset EXTSTREAM_GITHUB_TOKEN
# The cache contains only the exact original image; reverify on every use.
# The VM always gets a separate copy before resize or boot.
base_image="$(bash scripts/fetch-fedora-ci-image.sh "${RUNNER_TEMP}/extstream-fedora-base")"
image=guest.qcow2
cp --reflink=auto -- "$base_image" "$root/$image"
qemu-img resize "$root/$image" 20G
install -m 0755 "$1" "$root/seed/extstream"
install -m 0755 "$2" "$root/seed/host-test"
# Test-only distinct-version overlay (CLI and exact bundle) for the Cellar refresh phase.
test -x "$3" && test -s "$4"
install -m 0755 "$3" "$root/seed/extstream-overlay"
install -m 0644 "$4" "$root/seed/companion-overlay.zip"
test -s "$5"
mkdir -p "$root/seed/v140"
tar -xzf "$5" -C "$root/seed/v140"
(cd "$root/seed/v140" && sha256sum -c SHA256SUMS)
test "$(cat "$root/seed/v140/SOURCE_COMMIT")" = f3495c79d3bda6b24993547a0cabc20162e66ff8
cp -R companion "$root/seed/companion"
cp -R prototype "$root/seed/prototype"
cp Cargo.toml "$root/seed/Cargo.toml"
# Render the packaged companion from the checked sources and this Cargo version,
# validate it byte-for-byte against a fresh render, then record its identity for
# the guest. The guest verifies these exact bytes before any use.
# Not isolated mode: the renderer imports its sibling versioning module.
python3 scripts/companion_bundle.py --root "$PWD" render "$root/seed/companion.zip"
python3 scripts/companion_bundle.py --root "$PWD" validate "$root/seed/companion.zip"
(cd "$root/seed" && sha256sum companion.zip > companion.zip.sha256)
printf '%s  %s\n' "$(sha256sum "$1" | cut -d' ' -f1)" extstream > "$root/seed/candidate.sha256"
printf '%s  %s\n' "$(sha256sum "$root/seed/companion.zip" | cut -d' ' -f1)" companion.zip >> "$root/seed/candidate.sha256"
(cd "$root/seed" && sha256sum companion-overlay.zip > companion-overlay.zip.sha256)
cp scripts/test-gnome-tty.sh scripts/test-fedora-guest.sh scripts/test-gnome-registered.sh \
    scripts/gnome-scenario-{setup,delivery}.sh scripts/test-background-host.sh \
    scripts/gnome-companion-source-fixture.py scripts/gnome-companion-source-scenario.js \
    scripts/test-gnome-packaged.sh scripts/gnome-packaged-driver.js scripts/gnome-packaged-verify.py \
    scripts/test-gnome-companion-notify.sh scripts/gnome-notification-verify.py \
    scripts/gnome-companion-installed-client.js scripts/test-install-link.js \
    contrib/systemd/extstream-check.{service,timer} "$root/seed/"
cat > "$root/seed/user-data" <<'CLOUD'
#cloud-config
ssh_pwauth: false
disable_root: true
runcmd:
  - [mkdir, -p, /mnt/extstream-ci]
  - [mount, -o, ro, LABEL=cidata, /mnt/extstream-ci]
  - [bash, /mnt/extstream-ci/test-fedora-guest.sh]
CLOUD
printf 'instance-id: extstream-ci\nlocal-hostname: extstream-ci\n' > "$root/seed/meta-data"
genisoimage -quiet -volid cidata -joliet -rock -output "$root/seed.iso" "$root/seed"
# KVM is not guaranteed on hosted runners. TCG keeps the job usable without
# an extra runner or privileged host configuration.
accel=(-accel tcg,thread=multi -cpu max)
if [[ -r /dev/kvm && -w /dev/kvm ]]; then
    accel=(-accel kvm -cpu host)
fi
printf '%s\n' "${accel[*]}" | tee "$logs/acceleration.txt"
# Capture a small anonymous baseline on the hosted runner for comparison with
# the guest. Do not include headers, bodies, credentials, or proxy settings.
{
    printf '%s\n' 'Host route:'
    ip route get 1.1.1.1 2>&1 || true
    printf '%s\n' 'Host DNS (api.github.com):'
    getent ahosts api.github.com 2>&1 || true
    for family in -4 -6; do
        printf 'Host HTTPS %s: ' "$family"
        curl "$family" --silent --show-error --output /dev/null --max-time 10 \
            --write-out 'http=%{http_code} remote=%{remote_ip} connect=%{time_connect} tls=%{time_appconnect} total=%{time_total} verify=%{ssl_verify_result}\n' \
            https://api.github.com/rate_limit 2>&1 || true
    done
} | tee "$logs/network-host.txt"
timeout --kill-after=15s 38m qemu-system-x86_64 "${accel[@]}" \
    -m 6144 -smp 4 -display none -serial stdio -monitor none -no-reboot \
    -device virtio-serial-pci \
    -chardev "file,id=visual,path=$logs/visual-stream.bin" \
    -device virtserialport,chardev=visual,name=org.extstream.visual \
    -drive "file=$root/$image,format=qcow2,if=virtio" \
    -drive "file=$root/seed.iso,format=raw,media=cdrom,readonly=on" \
    -netdev user,id=net0 -device virtio-net-pci,netdev=net0 \
    </dev/null 2>&1 |
    python3 -u -c '
import pathlib, sys
token = pathlib.Path(sys.argv[1]).read_bytes()
assert token
leaked = False
for line in sys.stdin.buffer:
    if token in line:
        leaked = True
        line = line.replace(token, b"[REDACTED CI TOKEN]")
    sys.stdout.buffer.write(line)
    sys.stdout.buffer.flush()
if leaked:
    raise SystemExit("Credential appeared in guest output; redacted, failing CI")
' "$root/seed/github-token" | tee "$logs/serial.txt"
guest_passed=false
if tr -d '\r' < "$logs/serial.txt" | grep -Fx 'EXTSTREAM_GUEST_RESULT=0'; then
    guest_passed=true
fi
EXTSTREAM_GUEST_PASSED="$guest_passed" python3 - "$logs/visual-stream.bin" "$logs/visual-artifacts" <<'PY'
import base64
import hashlib
import os
import pathlib
import sys
import zipfile

serial, target = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2])
required = {"overview.png", "add-review.png", "add-review-dark.png", "source-review.png", "source-review-light.png", "restricted-remove.png", "empty.png", "standalone-link-compact.png", "standalone-link-narrow.png", "standalone-link-dark.png", "standalone-link-compact.json", "standalone-link-narrow.json", "standalone-link-dark.json", "manifest.json"}
allowed = required | {"partial-capture.png", "driver-trace.jsonl", "shell-trace.log", "driver-heartbeat.txt", "partial-manifest.json"}
if serial.stat().st_size > 12 * 1024 * 1024:
    raise SystemExit("Dedicated visual stream exceeded its aggregate transfer bound")
lines = serial.read_text(errors="strict").splitlines()
found = {}
i = 0
while i < len(lines):
    parts = lines[i].split()
    i += 1
    if len(parts) != 4 or parts[0] != "EXTSTREAM_VISUAL_BEGIN":
        raise SystemExit("Unexpected bytes in the dedicated visual stream")
    name = parts[1]
    if name not in allowed or name in found:
        raise SystemExit("Unexpected or duplicate guest visual artifact")
    try:
        size = int(parts[2])
        expected_hash = parts[3]
    except ValueError:
        raise SystemExit("Malformed guest visual artifact header")
    if not 0 < size <= 1048576:
        raise SystemExit("Guest visual artifact exceeded its transfer bound")
    chunks = []
    while i < len(lines) and lines[i] != f"EXTSTREAM_VISUAL_END {name}":
        if not lines[i] or any(char not in "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/=" for char in lines[i]):
            raise SystemExit("Malformed screenshot base64 framing")
        chunks.append(lines[i])
        i += 1
    if i == len(lines):
        raise SystemExit("Incomplete guest visual artifact transfer")
    i += 1
    data = base64.b64decode("".join(chunks), validate=True)
    if len(data) != size or hashlib.sha256(data).hexdigest() != expected_hash:
        raise SystemExit("Guest visual artifact size or SHA-256 mismatch")
    found[name] = data
link_names = ("standalone-link-compact", "standalone-link-narrow", "standalone-link-dark")
for name in link_names:
    png_name, record_name = name + ".png", name + ".json"
    if png_name not in found or record_name not in found:
        continue
    try:
        record = json.loads(found[record_name])
        png = found[png_name]
        if len(png) < 24 or png[:8] != b"\x89PNG\r\n\x1a\n" or png[12:16] != b"IHDR":
            raise ValueError("invalid PNG header")
        width, height = int.from_bytes(png[16:20], "big"), int.from_bytes(png[20:24], "big")
        if not (0 < width <= 8192 and 0 < height <= 8192 and width * height <= 16777216):
            raise ValueError("PNG dimensions outside bounds")
        if record.get("width") != width or record.get("height") != height:
            raise ValueError("PNG dimensions differ from capture record")
        if record.get("sha256") != hashlib.sha256(png).hexdigest():
            raise ValueError("PNG SHA-256 differs from capture record")
    except (ValueError, TypeError, json.JSONDecodeError) as error:
        raise SystemExit(f"Invalid standalone link visual evidence {name}: {error}")
guest_passed = os.environ.get("EXTSTREAM_GUEST_PASSED") == "true"
if guest_passed and not required <= found.keys():
    raise SystemExit("The GNOME guest did not transfer every required visual artifact")
if guest_passed and serial.stat().st_size == 0:
    raise SystemExit("The GNOME guest visual stream was empty")
target.mkdir(parents=True, exist_ok=True)
for name, data in found.items():
    (target / name).write_bytes(data)
archive = target.parent / "visual-artifacts.zip"
with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as output:
    for name in sorted(found):
        output.writestr(name, found[name])
with zipfile.ZipFile(archive) as check:
    names = check.namelist()
    if len(names) != len(set(names)) or set(names) != set(found):
        raise SystemExit("Visual evidence archive entries do not match the verified guest files")
    for name in names:
        payload = check.read(name)
        if not payload or hashlib.sha256(payload).hexdigest() != hashlib.sha256(found[name]).hexdigest():
            raise SystemExit(f"Visual evidence archive payload mismatch: {name}")
if guest_passed and not required <= set(names):
    raise SystemExit("Visual evidence archive is missing required successful-run entries")
print("Verified visual evidence archive entries: " + ", ".join(names))
PY
if [[ "$guest_passed" != true ]]; then
    echo 'GNOME guest failed; partial screenshots, manifest and trace were extracted for diagnosis.' >&2
    exit 1
fi
