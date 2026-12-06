#!/usr/bin/env bash
# Executed only by cloud-init inside a disposable Fedora guest.
set -euo pipefail
seed=/mnt/extstream-ci
finish() {
    status=$?
    trap - EXIT
    for file in /var/tmp/extstream-ci/gnome/extstream-gnome-logs/*.log /var/tmp/extstream-ci/gnome/extstream-gnome-logs/*.txt /var/tmp/extstream-ci/extstream-gnome-logs/*.txt; do
        if [[ -f "$file" ]]; then
            printf '\n--- %s ---\n' "$file"
            cat "$file"
        fi
    done
    if ((status != 0)); then
        journalctl -b --no-pager -n 150 -u dbus-broker -u systemd-logind || true
        journalctl -b --no-pager -n 100 -t audit || true
    fi
    printf '\nEXTSTREAM_GUEST_RESULT=%s\n' "$status" | tee /dev/ttyS0
    sync
    systemctl poweroff
}
trap finish EXIT
test "$(id -u)" = 0
test "$(rpm -E %fedora)" = 45
# Fedora splits util-linux into subpackages. Ask DNF for the actual
# required executables rather than assuming a package name provides them.
dnf -y install --setopt=install_weak_deps=False gnome-shell gnome-shell-extension-tool gnome-session dbus-daemon mesa-dri-drivers libadwaita glib2 util-linux sudo python3 \
    /usr/bin/script /usr/bin/login /usr/bin/prlimit /usr/bin/glib-compile-schemas
for executable in /usr/bin/script /usr/bin/login /usr/bin/prlimit /usr/bin/glib-compile-schemas; do
    test -x "$executable"
    rpm -qf "$executable"
done
gnome-shell --version | grep -E '^GNOME Shell 51([.]|$)'
export GITHUB_ACTIONS=true RUNNER_TEMP=/var/tmp/extstream-ci
mkdir -p "$RUNNER_TEMP"
chmod 0755 "$RUNNER_TEMP"
install -m 0755 "$seed/extstream" "$RUNNER_TEMP/extstream"
install -m 0755 "$seed/host-test" "$RUNNER_TEMP/host-test"
useradd --create-home --shell /bin/bash extstream-wayland
chmod 0700 /home/extstream-wayland
loginctl enable-linger extstream-wayland
install -d -m 0700 -o extstream-wayland -g extstream-wayland "$RUNNER_TEMP/gnome"
runuser -u extstream-wayland -- env HOME=/home/extstream-wayland RUNNER_TEMP="$RUNNER_TEMP/gnome" \
    bash -c 'umask 077; exec bash "$@"' _ "$seed/test-gnome-wayland.sh" "$RUNNER_TEMP/extstream"
loginctl disable-linger extstream-wayland
loginctl terminate-user extstream-wayland || true
bash "$seed/test-gnome-tty.sh" "$RUNNER_TEMP/extstream" "$RUNNER_TEMP/host-test"
