#!/usr/bin/env bash
# Disposable Fedora CI guest only. Use real PAM/logind and the normal user bus.
set -euo pipefail
test "${GITHUB_ACTIONS:-}" = true
logs="${RUNNER_TEMP:?}/extstream-gnome-logs"
mkdir -p "$logs"
test "$(id -u)" = 0
gnome-shell --version | grep -E '^GNOME Shell 51([.]|$)'
if id extstream-ci >/dev/null 2>&1; then
    echo "Refusing to reuse an existing test user"
    exit 1
fi
if getent group extstream-ci >/dev/null 2>&1; then
    echo 'Refusing to reuse an existing extstream-ci group'
    exit 1
fi
useradd --create-home --shell /bin/bash extstream-ci
chmod 0700 /home/extstream-ci
if ! test -c /dev/uinput || [[ "$(stat -c '%u' /dev/uinput)" != 0 ]] || (( (8#$(stat -c '%a' /dev/uinput) & 0007) != 0 )); then
    echo 'Input transport preflight failed: /dev/uinput must be a root-owned character device with no world rights' >&2
    exit 1
fi
uinput_uid=$(stat -c '%u' /dev/uinput)
uinput_gid=$(stat -c '%g' /dev/uinput)
uinput_mode=$(stat -c '%a' /dev/uinput)
uinput_acl_backup="$(mktemp /run/extstream-uinput-acl.XXXXXX)"
getfacl -p /dev/uinput > "$uinput_acl_backup"
test -s "$uinput_acl_backup"
test "$(id -u extstream-ci)" -ne 0
test "$(id -g extstream-ci)" = "$(getent group extstream-ci | cut -d: -f3)"
group_line=$(getent group extstream-ci)
test -n "$group_line"
test "$(printf '%s\n' "$group_line" | cut -d: -f4)" = ""
primary_members=$(getent passwd | awk -F: -v gid="$(id -g extstream-ci)" '$4 == gid { print $1 }')
test "$primary_members" = extstream-ci
for input in Cargo.toml companion/render-dev-fixture.sh companion/metadata.json \
    companion/extension.js companion/prefs.js companion/client.js companion/poll.js \
    companion/install-link.js companion/test-client.js; do
    runuser -u extstream-ci -- test -r "/var/tmp/extstream-ci/$input"
done
restore_uinput() {
    if [[ -n "$uinput_acl_backup" ]]; then
        chown "$uinput_uid:$uinput_gid" /dev/uinput || echo 'Failed to restore /dev/uinput owner' >&2
        setfacl --restore="$uinput_acl_backup" || echo 'Failed to restore /dev/uinput ACL' >&2
        chmod "$uinput_mode" /dev/uinput || echo 'Failed to restore /dev/uinput mode' >&2
        rm -f -- "$uinput_acl_backup"
        uinput_acl_backup=""
    fi
}
cleanup() {
    # Export only the bounded standalone-link captures while the disposable
    # user's home still exists; the guest finish handler transports this set.
    # Keep restoration reachable even if an artifact export or session cleanup
    # command fails while this EXIT handler is running.
    set +e
    local export_dir="${RUNNER_TEMP:?}/gnome-visual-export"
    install -d -o root -g root -m 0700 "$export_dir"
    python3 "$(dirname "$0")/export-gnome-link-captures.py" \
        /home/extstream-ci/extstream-link-captures "$export_dir" || {
        echo 'Standalone link visual export validation failed' >&2
    }
    local source=/home/extstream-ci/gnome-visual-artifacts
    if [[ -d "$source" && ! -L "$source" ]]; then
        for name in overview.png add-review.png add-review-dark.png source-review.png source-review-light.png restricted-remove.png empty.png manifest.json partial-capture.png driver-trace.jsonl shell-trace.log driver-heartbeat.txt partial-manifest.json unsetup-before.log v140-setup.log candidate-setup.log candidate-unsetup.log restored-setup.log; do
            file="$source/$name"
            if [[ -f "$file" && ! -L "$file" ]]; then
                size=$(stat -c '%s' "$file") || continue
                if ((size > 0 && size <= 1048576)); then
                    install -o root -g root -m 0600 -- "$file" "$export_dir/$name" || true
                fi
            fi
        done
    fi
    loginctl terminate-user extstream-ci || true
    for attempt in {1..20}; do
        if ! loginctl show-user extstream-ci >/dev/null 2>&1; then
            break
        fi
        sleep 1
    done
    restore_uinput
    userdel --remove extstream-ci || true
}
trap cleanup EXIT
# Private file in the disposable user home; only live API commands load it.
install -o extstream-ci -g extstream-ci -m 0600 "$3" /home/extstream-ci/.extstream-ci-token
install -m 0755 "$1" /home/extstream-ci/extstream
install -m 0755 "$2" /home/extstream-ci/host-test
# The packaged companion sits beside the canonical $HOME/extstream (unpacked layout).
# Verify the exact identity the host recorded before the account can use it.
test -s "$4" && test -s "$5"
(cd "$(dirname "$4")" && sha256sum -c "$(basename "$5")")
install -o extstream-ci -g extstream-ci -m 0644 "$4" /home/extstream-ci/companion.zip
install -o extstream-ci -g extstream-ci -m 0644 "$5" /home/extstream-ci/companion.zip.sha256
# Test-only distinct-version overlay for the Cellar refresh phase; never a release.
test -s "$6" && test -s "$7" && test -s "$8"
(cd "$(dirname "$7")" && sha256sum -c "$(basename "$8")")
install -o extstream-ci -g extstream-ci -m 0755 "$6" /home/extstream-ci/extstream-overlay
install -o extstream-ci -g extstream-ci -m 0644 "$7" /home/extstream-ci/companion-overlay.zip
install -o extstream-ci -g extstream-ci -m 0644 "$8" /home/extstream-ci/companion-overlay.zip.sha256
test -x "$9" && test -s "${10}"
install -o extstream-ci -g extstream-ci -m 0755 "$9" /home/extstream-ci/extstream-v140
install -o extstream-ci -g extstream-ci -m 0644 "${10}" /home/extstream-ci/companion-v140.zip
install -d -o extstream-ci -g extstream-ci -m 0755 /home/extstream-ci/v140
install -o extstream-ci -g extstream-ci -m 0644 "${11}" /home/extstream-ci/v140/Cargo.toml
# Test a PAM-registered compositor of the same account as the tty.
install -m 0755 "$(dirname "$0")/test-gnome-registered.sh" /home/extstream-ci/graphical-test
install -m 0644 "$(dirname "$0")/gnome-scenario-setup.sh" \
    "$(dirname "$0")/gnome-scenario-delivery.sh" /home/extstream-ci/
install -m 0644 "$(dirname "$0")/gnome-companion-source-fixture.py" \
    "$(dirname "$0")/gnome-companion-source-scenario.js" /home/extstream-ci/
# Companion D2 installed-client driver: rendered per phase by gnome-scenario-setup.sh.
install -m 0644 "$(dirname "$0")/gnome-companion-installed-client.js" /home/extstream-ci/
install -m 0755 "$(dirname "$0")/test-background-host.sh" /home/extstream-ci/background-host-test
# Packaged companion UI phase: a separate PAM session with its own driver and verifier.
install -m 0755 "$(dirname "$0")/test-gnome-packaged.sh" /home/extstream-ci/packaged-test
install -m 0644 "$(dirname "$0")/gnome-packaged-driver.js" "$(dirname "$0")/gnome-packaged-verify.py" /home/extstream-ci/
# Companion notification phase: real packaged companion, observer and compiled host helpers; runs after packaged.
install -m 0755 "$(dirname "$0")/test-gnome-companion-notify.sh" /home/extstream-ci/notification-test
install -m 0644 "$(dirname "$0")/gnome-notification-verify.py" /home/extstream-ci/
install -m 0644 "$(dirname "$0")/test-gnome-production-link.py" /home/extstream-ci/
install -m 0644 "$(dirname "$0")/extstream-check.service" "$(dirname "$0")/extstream-check.timer" /home/extstream-ci/
stop_user() {
    loginctl terminate-user extstream-ci || true
    for attempt in {1..30}; do
        if ! loginctl show-user extstream-ci >/dev/null 2>&1; then
            return 0
        fi
        sleep 1
    done
    echo "Test user still has a logind session or user manager"
    return 1
}
run_logged_unit() {
    local unit="$1" log="$2" status=0
    shift 2
    # Do not pass caller-owned pipe descriptors across D-Bus. SELinux can
    # reject this in confined services (Fedora bug 2461071). Let PID 1
    # connect stdout/stderr to journald; retain the actual unit exit status.
    systemd-run --unit="$unit" --wait --collect \
        --property=StandardOutput=journal \
        --property=StandardError=journal "$@" > "$log" 2>&1 || status=$?
    journalctl --sync
    journalctl -b -u "$unit.service" --no-pager -o cat >> "$log"
    cat "$log"
    return "$status"
}
graphical() {
    local phase="$1" script="${2:-graphical-test}" runtime="${3:-600}" status=0
    run_logged_unit "extstream-graphical-$1" "$logs/registered-$1.txt" \
        --uid=extstream-ci --property=PAMName=login --property=RuntimeMaxSec="$runtime" \
        --setenv=XDG_SESSION_TYPE=wayland --setenv=XDG_SESSION_CLASS=user \
        /bin/bash "/home/extstream-ci/$script" "$phase" || status=$?
    local transcript="/home/extstream-ci/registered-$phase-test.log"
    if [[ -f "$transcript" ]]; then
        cat "$transcript" >> "$logs/registered-$phase.txt"
        cat "$transcript"
    else
        echo "Missing graphical fixture transcript: $phase"
        return 1
    fi
    test "$status" = 0 || return "$status"
    test -f "/home/extstream-ci/registered-$phase-passed"
}
graphical_before=0
graphical before || graphical_before=$?
stop_user
if ((graphical_before != 0)); then
    # Preserve the failed graphical fixture intact. Its state, downloaded
    # packages, native queue and enabled user units must not contaminate
    # the independent TTY regression or activate downloaded code.
    # This is the fresh, disposable CI account and the user manager is stopped.
    failed=/home/extstream-ci/failed-graphical
    install -d -o extstream-ci -g extstream-ci -m 0700 "$failed"
    for entry in .local .config; do
        if [[ -e "/home/extstream-ci/$entry" ]]; then
            mv -- "/home/extstream-ci/$entry" "$failed/$entry"
        fi
    done
    echo "Preserved failed graphical fixture outside XDG scan and state paths"
fi
# Execute the fixture only after PAM creates the real local tty session.
tee /home/extstream-ci/.bash_profile >/dev/null <<'PROFILE'
set -euo pipefail
umask 077
export EXTSTREAM_HOST_TEST_BINARY="$HOME/extstream"
test "$(id -un)" = extstream-ci
test "$HOME" = /home/extstream-ci
test -t 0
# Keep the real TTY on stdin, but preserve test diagnostics independently of
# PAM/journald routing. The parent collects this file even on failure.
exec > "$HOME/tty-test.log" 2>&1
terminal="$(tty)"
loginctl show-session "${XDG_SESSION_ID:?}" -p Type -p Remote -p TTY
test "$(loginctl show-session "$XDG_SESSION_ID" -p Type --value)" = tty
test "$(loginctl show-session "$XDG_SESSION_ID" -p Remote --value)" = no
test "$(loginctl show-session "$XDG_SESSION_ID" -p TTY --value)" = "${terminal#/dev/}"
test "${XDG_RUNTIME_DIR:?}" = "/run/user/$(id -u)"
export DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus"
unset DBUS_SYSTEM_BUS_ADDRESS
systemctl --user is-system-running || true
# Explicitly establish the same XDG environment in this disposable login and
# its real user manager. Do not alter the production authorization checks.
export XDG_DATA_HOME="$HOME/.local/share"
export XDG_STATE_HOME="$HOME/.local/state"
# Use only the distro's system GNOME directory in this disposable login.
# Runner-provisioned /usr/local may be writable by the runner's group.
export XDG_DATA_DIRS=/usr/share
mkdir -p "$XDG_DATA_HOME"
namei -l "$XDG_DATA_HOME" /usr/share/gnome-shell/extensions /usr/local/share/gnome-shell/extensions || true
systemctl --user import-environment HOME XDG_DATA_HOME XDG_STATE_HOME XDG_DATA_DIRS
# Print the exact session classes and gate observations before mutation.
# The user manager is registered as manager/unspecified on current systemd.
loginctl list-sessions --no-pager
"$HOME/extstream" doctor > "$HOME/tty-doctor.txt" 2>&1 || true
cat "$HOME/tty-doctor.txt"
grep -F 'Offline session candidate: true' "$HOME/tty-doctor.txt"
if XDG_DATA_HOME="$HOME/conflicting-data" "$HOME/extstream" rollback test@example.org > "$HOME/mismatch.txt" 2>&1; then
    echo "Unexpected authorization with mismatched XDG environment"
    exit 1
fi
cat "$HOME/mismatch.txt"
grep -F 'Session and systemd user manager XDG_DATA_HOME differ' "$HOME/mismatch.txt"
"$HOME/host-test" --ignored --exact host_tty_rollback_and_recover --nocapture
# Real upstream CLI smoke test in separate data; never activate its code.
export XDG_DATA_HOME="$HOME/live/share"
export XDG_STATE_HOME="$HOME/live/state"
mkdir -p "$XDG_DATA_HOME" "$XDG_STATE_HOME"
systemctl --user import-environment XDG_DATA_HOME XDG_STATE_HOME
test -s "$HOME/.extstream-ci-token"
EXTSTREAM_GITHUB_TOKEN="$(cat "$HOME/.extstream-ci-token")" \
    "$HOME/host-test" --ignored --exact host_tty_live_github --nocapture
touch "$HOME/host-test-passed"
exit 0
PROFILE
chown extstream-ci:extstream-ci /home/extstream-ci/.bash_profile
# The Fedora VM already passed PAMName=login for the graphical phase.
# Use the same PAM entry point on a real, unused virtual terminal rather
# than nesting util-linux login under script, which failed to exec bash.
# Never modify SELinux policy or bypass Extstream's session checks.
test -c /dev/tty2
if systemctl is-active --quiet getty@tty2.service; then
    echo "Refusing to use an occupied virtual terminal"
    exit 1
fi
tty_status=0
run_logged_unit extstream-tty "$logs/tty.txt" \
    --uid=extstream-ci --property=PAMName=login --property=RuntimeMaxSec=900 \
    --property=StandardInput=tty-fail --property=TTYPath=/dev/tty2 \
    --setenv=XDG_SESSION_TYPE=tty --setenv=XDG_SESSION_CLASS=user \
    /bin/bash /home/extstream-ci/.bash_profile || tty_status=$?
if [[ -f /home/extstream-ci/tty-test.log ]]; then
    cat /home/extstream-ci/tty-test.log >> "$logs/tty.txt"
    cat /home/extstream-ci/tty-test.log
fi
test "$tty_status" = 0
test -f /home/extstream-ci/host-test-passed
stop_user
test "$graphical_before" = 0
graphical after
stop_user
graphical again
stop_user
# After the registered phases: explicit packaged setup, one ordinary Shell restart and the real GTK-to-CLI UI.
uinput_group_gid=$(id -g extstream-ci)
test "$(getent group extstream-ci | cut -d: -f3)" = "$uinput_group_gid"
setfacl -b /dev/uinput
chown "0:$uinput_group_gid" /dev/uinput
chmod 0660 /dev/uinput
test -c /dev/uinput
test "$(stat -c '%u:%g:%a' /dev/uinput)" = "0:$uinput_group_gid:660"
if (( (8#$(stat -c '%a' /dev/uinput) & 0007) != 0 )); then
    echo 'Input transport setup failed: /dev/uinput has world access' >&2
    exit 1
fi
if ! runuser -u extstream-ci -- test -r /dev/uinput || ! runuser -u extstream-ci -- test -w /dev/uinput; then
    echo 'Input transport setup failed: extstream-ci lacks actual read/write access to /dev/uinput' >&2
    exit 1
fi
if runuser -u nobody -- test -r /dev/uinput || runuser -u nobody -- test -w /dev/uinput; then
    echo 'Input transport setup failed: /dev/uinput is accessible to an unrelated user' >&2
    exit 1
fi
graphical packaged packaged-test
stop_user
restore_uinput
# After the packaged UI phase: the packaged companion is explicitly enabled and notifies once for a verified
# synthetic v2 candidate, then applies it at the next ordinary Shell startup. Runtime covers ~8 bounded minutes.
graphical notification notification-test 1200
stop_user
