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
stage_gnome_input_fixture() {
    local seed_dir="$1"
    install -d -m 0755 "$seed_dir/gnome-input-fixture"
    install -m 0644 scripts/gnome-input-fixture/metadata.json \
        scripts/gnome-input-fixture/extension.js "$seed_dir/gnome-input-fixture/"
    test -s "$seed_dir/gnome-input-fixture/metadata.json"
    test -s "$seed_dir/gnome-input-fixture/extension.js"
}
stage_gnome_input_fixture "$root/seed"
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
    scripts/test-gnome-production-link.py \
    scripts/test-gnome-browser-link.py \
    scripts/test-gnome-companion-notify.sh scripts/gnome-notification-verify.py \
    scripts/gnome-companion-installed-client.js scripts/test-install-link.js \
    scripts/install-link-test-app.js scripts/export-gnome-link-captures.py \
    contrib/systemd/extstream-check.{service,timer} "$root/seed/"
install -d -m 0755 "$root/seed/install"
install -m 0644 install/index.html install/bridge.js install/repository-corpus.json "$root/seed/install/"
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
EXTSTREAM_GUEST_PASSED="$guest_passed" python3 scripts/decode-gnome-visual-stream.py \
    "$logs/visual-stream.bin" "$logs/visual-artifacts"
if [[ "$guest_passed" != true ]]; then
    echo 'GNOME guest failed; partial screenshots, manifest and trace were extracted for diagnosis.' >&2
    exit 1
fi
