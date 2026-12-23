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
    curl iproute \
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
network_logs="$RUNNER_TEMP/extstream-gnome-logs"
mkdir -p "$network_logs"
{
    printf '%s\n' 'Guest route:'
    ip route get 1.1.1.1 2>&1 || true
    printf '%s\n' 'Guest DNS (api.github.com):'
    getent ahosts api.github.com 2>&1 || true
    for family in -4 -6; do
        printf 'Guest HTTPS %s: ' "$family"
        curl "$family" --silent --show-error --output /dev/null --max-time 10 \
            --write-out 'http=%{http_code} remote=%{remote_ip} connect=%{time_connect} tls=%{time_appconnect} total=%{time_total} verify=%{ssl_verify_result}\n' \
            https://api.github.com/rate_limit 2>&1 || true
    done
} > "$network_logs/network-guest.txt" 2>&1
install -m 0755 "$seed/extstream" "$RUNNER_TEMP/extstream"
install -m 0755 "$seed/host-test" "$RUNNER_TEMP/host-test"
cp -R "$seed/companion" "$RUNNER_TEMP/companion"
gjs -m "$RUNNER_TEMP/companion/test-client.js"
# Render and stage the development extension before PAM starts the registered
# Shell. The private XDG tree belongs to the disposable test account.
install -d -o extstream-ci -g extstream-ci -m 0755 \
    /home/extstream-ci/.local/share/gnome-shell/extensions/extstream@vyachean.github.io
install -o extstream-ci -g extstream-ci -m 0755 "$seed/extstream" /home/extstream-ci/extstream
bash "$RUNNER_TEMP/companion/render-dev-fixture.sh" /home/extstream-ci/extstream \
    /home/extstream-ci/.local/share/gnome-shell/extensions/extstream@vyachean.github.io
chown extstream-ci:extstream-ci /home/extstream-ci/.local/share/gnome-shell/extensions/extstream@vyachean.github.io/*
chmod 0644 /home/extstream-ci/.local/share/gnome-shell/extensions/extstream@vyachean.github.io/*
test -s "$seed/github-token"
bash "$seed/test-gnome-tty.sh" "$RUNNER_TEMP/extstream" "$RUNNER_TEMP/host-test" "$seed/github-token"
