#!/usr/bin/env bash
# Executed only by cloud-init inside a disposable Fedora guest.
set -euo pipefail
seed=/mnt/extstream-ci
finish() {
    status=$?
    trap - EXIT
    for file in /var/tmp/extstream-ci/extstream-gnome-logs/*.txt; do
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
dnf -y install --setopt=install_weak_deps=False gnome-shell gnome-shell-extension-tool gnome-session dbus-daemon mesa-dri-drivers libadwaita glib2 util-linux python3 \
    /usr/bin/prlimit /usr/bin/glib-compile-schemas /usr/bin/dbus-update-activation-environment \
    /usr/share/applications/org.gnome.Extensions.desktop
# Native pending updates require a recognized extensions application.
test -f /usr/share/applications/org.gnome.Extensions.desktop
rpm -qf /usr/share/applications/org.gnome.Extensions.desktop
for executable in /usr/bin/prlimit /usr/bin/glib-compile-schemas; do
    test -x "$executable"
    rpm -qf "$executable"
done
gnome-shell --version | grep -E '^GNOME Shell 51([.]|$)'
export GITHUB_ACTIONS=true RUNNER_TEMP=/var/tmp/extstream-ci
mkdir -p "$RUNNER_TEMP"
chmod 0755 "$RUNNER_TEMP"
install -m 0755 "$seed/extstream" "$RUNNER_TEMP/extstream"
install -m 0755 "$seed/host-test" "$RUNNER_TEMP/host-test"
test -s "$seed/github-token"
bash "$seed/test-gnome-tty.sh" "$RUNNER_TEMP/extstream" "$RUNNER_TEMP/host-test" "$seed/github-token"
bash "$seed/test-systemd-gh.sh" "$RUNNER_TEMP/extstream"
