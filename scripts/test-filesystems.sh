#!/usr/bin/env bash
# Only use freshly created loopback images on a disposable CI runner.
set -euo pipefail
test "${GITHUB_ACTIONS:-}" = true
root="$(mktemp -d "${RUNNER_TEMP:?}/extstream-fs.XXXXXX")"
mountpoint="$root/mount"
mkdir "$mountpoint"
cleanup() {
    if mountpoint -q "$mountpoint"; then
        sudo umount "$mountpoint"
    fi
    rm -rf -- "$root"
}
trap cleanup EXIT
for fs in ext4 btrfs; do
    image="$root/$fs.img"
    truncate -s 512M "$image"
    if [[ "$fs" == ext4 ]]; then
        mkfs.ext4 -F "$image"
    else
        mkfs.btrfs -f "$image"
    fi
    sudo mount -t "$fs" -o loop "$image" "$mountpoint"
    test "$(findmnt -T "$mountpoint" -no FSTYPE)" = "$fs"
    sudo mkdir "$mountpoint/tests"
    sudo chown "$(id -u):$(id -g)" "$mountpoint/tests"
    EXTSTREAM_TEST_OTHER_FILESYSTEM="$root" TMPDIR="$mountpoint/tests" cargo +stable test --locked --lib transaction::tests
    TMPDIR="$mountpoint/tests" cargo +stable test --locked --lib prepare::tests
    TMPDIR="$mountpoint/tests" cargo +stable test --locked --test prepare prepared_zip_becomes_installed_only_through_transaction
    TMPDIR="$mountpoint/tests" cargo +stable test --locked --test state full_transaction_cycle_reopens_at_every_step_and_preserves_conflicts
    sudo umount "$mountpoint"
done
