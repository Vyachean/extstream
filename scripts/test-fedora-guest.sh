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
    visual_dir=/var/tmp/extstream-ci/gnome-visual-export
    if [[ -d "$visual_dir" ]]; then
        for name in overview.png add-review.png add-review-dark.png source-review.png source-review-light.png restricted-remove.png empty.png standalone-link-compact.png standalone-link-narrow.png standalone-link-dark.png standalone-link-compact.json standalone-link-narrow.json standalone-link-dark.json standalone-link-atspi-failure.png manifest.json partial-capture.png driver-trace.jsonl shell-trace.log driver-heartbeat.txt partial-manifest.json unsetup-before.log v140-setup.log candidate-setup.log candidate-unsetup.log restored-setup.log; do
            file="$visual_dir/$name"
            if [[ -f "$file" && ! -L "$file" ]]; then
                size=$(stat -c '%s' "$file")
                test "$size" -gt 0 && test "$size" -le 1048576 || { echo "Visual artifact outside size bounds: $name" >&2; continue; }
                digest=$(sha256sum "$file" | cut -d' ' -f1)
                visual_port=/dev/virtio-ports/org.extstream.visual
                test -w "$visual_port"
                printf 'EXTSTREAM_VISUAL_BEGIN %s %s %s\n' "$name" "$size" "$digest" > "$visual_port"
                base64 -w0 "$file" > "$visual_port"
                printf '\nEXTSTREAM_VISUAL_END %s\n' "$name" > "$visual_port"
            fi
        done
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
dnf -y install --setopt=install_weak_deps=False gnome-shell gnome-shell-extension-tool gnome-session gnome-screenshot dbus-daemon at-spi2-core mesa-dri-drivers libadwaita glib2 util-linux python3 python3-pyatspi python3-pillow ydotool gh curl iproute \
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
# ydotool is test-guest input transport only; never install it from project setup.
ydotool_bin=$(command -v ydotool) || { echo 'Input transport preflight failed: Fedora ydotool package did not provide ydotool' >&2; exit 1; }
ydotoold_bin=$(command -v ydotoold) || { echo 'Input transport preflight failed: Fedora ydotool package did not provide ydotoold' >&2; exit 1; }
ydotoold_help="$($ydotoold_bin --help 2>&1)" || { echo "Input transport preflight failed: ydotoold --help failed: $ydotoold_help" >&2; exit 1; }
for option in '--socket-path' '--socket-perm'; do
    grep -Fq -- "$option" <<<"$ydotoold_help" || { echo "Input transport preflight failed: ydotoold lacks required option $option" >&2; exit 1; }
done
test -c /dev/uinput || { echo 'Input transport preflight failed: Fedora VM has no character device at /dev/uinput (virtual input unavailable)' >&2; exit 1; }
uinput_mode=$(stat -c '%a' /dev/uinput)
uinput_group=$(stat -c '%G' /dev/uinput)
if [[ ! "$uinput_mode" =~ ^[0-7]{3,4}$ ]] || (( (8#$uinput_mode & 0022) != 0 )); then
    echo "Input transport preflight failed: /dev/uinput has unsafe rights mode=$uinput_mode group=$uinput_group; refusing group/world write" >&2
    exit 1
fi
if [[ "$uinput_group" != input ]] || (( (8#$uinput_mode & 0060) != 0060 )); then
    echo "Input transport preflight failed: /dev/uinput must be group input with group read/write (mode=$uinput_mode group=$uinput_group)" >&2
    exit 1
fi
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
install -d -m 0755 "$RUNNER_TEMP/companion"
install -m 0644 "$seed/companion/render-dev-fixture.sh" \
    "$seed/companion/metadata.json" "$seed/companion/extension.js" \
    "$seed/companion/prefs.js" "$seed/companion/preferences-ui.js" "$seed/companion/client.js" "$seed/companion/poll.js" \
    "$seed/companion/install-link.js" "$seed/companion/install-link-app.js" \
    "$seed/companion/test-client.js" "$RUNNER_TEMP/companion/"
install -d -m 0755 "$RUNNER_TEMP/scripts"
install -m 0644 "$seed/test-install-link.js" "$seed/gnome-companion-source-scenario.js" \
    "$seed/install-link-test-app.js" "$RUNNER_TEMP/scripts/"
install -m 0644 "$seed/test-gnome-production-link.py" "$RUNNER_TEMP/scripts/"
install -d -m 0755 "$RUNNER_TEMP/install"
install -m 0644 "$seed/install/bridge.js" "$seed/install/repository-corpus.json" "$RUNNER_TEMP/install/"
gjs -m "$RUNNER_TEMP/scripts/test-install-link.js"
install -m 0644 "$seed/Cargo.toml" "$RUNNER_TEMP/Cargo.toml"
gjs -m "$RUNNER_TEMP/companion/test-client.js"
test -s "$seed/github-token"
install -m 0644 "$seed/companion.zip" "$seed/companion.zip.sha256" "$RUNNER_TEMP/"
(cd "$RUNNER_TEMP" && sha256sum -c companion.zip.sha256)
install -m 0644 "$seed/candidate.sha256" "$RUNNER_TEMP/candidate.sha256"
(cd "$RUNNER_TEMP" && sha256sum -c candidate.sha256)
# Test-only distinct-version overlay: verified by identity before any account uses it.
install -m 0755 "$seed/extstream-overlay" "$RUNNER_TEMP/extstream-overlay"
install -m 0644 "$seed/companion-overlay.zip" "$seed/companion-overlay.zip.sha256" "$RUNNER_TEMP/"
(cd "$RUNNER_TEMP" && sha256sum -c companion-overlay.zip.sha256)
install -d -m 0755 "$RUNNER_TEMP/v140"
install -m 0755 "$seed/v140/extstream" "$RUNNER_TEMP/v140/extstream"
install -m 0644 "$seed/v140/companion.zip" "$RUNNER_TEMP/v140/companion.zip"
install -m 0644 "$seed/v140/Cargo.toml" "$RUNNER_TEMP/v140/Cargo.toml"
bash "$seed/test-gnome-tty.sh" "$RUNNER_TEMP/extstream" "$RUNNER_TEMP/host-test" "$seed/github-token" \
    "$RUNNER_TEMP/companion.zip" "$RUNNER_TEMP/companion.zip.sha256" \
    "$RUNNER_TEMP/extstream-overlay" "$RUNNER_TEMP/companion-overlay.zip" "$RUNNER_TEMP/companion-overlay.zip.sha256" \
    "$RUNNER_TEMP/v140/extstream" "$RUNNER_TEMP/v140/companion.zip" "$RUNNER_TEMP/v140/Cargo.toml"
