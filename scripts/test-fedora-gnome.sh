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
image=Fedora-Cloud-Base-Generic-45-1.4.x86_64.qcow2
base=https://dl.fedoraproject.org/pub/fedora/linux/releases/45/Cloud/x86_64/images
# Pinned official Fedora download: https://fedoraproject.org/cloud/download/
curl --fail --location --retry 3 --proto '=https' --proto-redir '=https' --max-time 300 \
    "$base/$image" -o "$root/$image"
printf '50bdc5e70f6a24f540932d15411c1c6ae9fcfa40fb990d876d83c5cc823b2ad0  %s\n' "$root/$image" | sha256sum -c -
qemu-img resize "$root/$image" 20G
install -m 0755 "$1" "$root/seed/extstream"
install -m 0755 "$2" "$root/seed/host-test"
cp scripts/test-gnome-tty.sh scripts/test-fedora-guest.sh scripts/test-gnome-registered.sh \
    scripts/test-background-host.sh contrib/systemd/extstream-check.{service,timer} "$root/seed/"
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
timeout --kill-after=15s 38m qemu-system-x86_64 "${accel[@]}" \
    -m 6144 -smp 4 -display none -serial stdio -monitor none -no-reboot \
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
tr -d '\r' < "$logs/serial.txt" | grep -Fx 'EXTSTREAM_GUEST_RESULT=0'
