#!/usr/bin/env bash
# Ephemeral GitHub-hosted VM only. Use real login/PAM, not a fake session bus.
set -euo pipefail
test "${GITHUB_ACTIONS:-}" = true
logs="${RUNNER_TEMP:?}/extstream-gnome-logs"
mkdir -p "$logs"
# Use the already privileged cloud-init process in Fedora. On the Ubuntu
# runner escalate only fixture administration; Extstream always runs as user.
admin=()
if (( EUID != 0 )); then
    admin=(sudo)
fi
if id extstream-ci >/dev/null 2>&1; then
    echo "Refusing to reuse an existing test user"
    exit 1
fi
"${admin[@]}" useradd --create-home --shell /bin/bash extstream-ci
"${admin[@]}" chmod 0700 /home/extstream-ci
cleanup() {
    "${admin[@]}" loginctl terminate-user extstream-ci || true
    for attempt in {1..20}; do
        if ! "${admin[@]}" loginctl show-user extstream-ci >/dev/null 2>&1; then
            break
        fi
        sleep 1
    done
    "${admin[@]}" userdel --remove extstream-ci || true
}
trap cleanup EXIT
"${admin[@]}" install -m 0755 "$1" /home/extstream-ci/extstream
"${admin[@]}" install -m 0755 "$2" /home/extstream-ci/host-test
# On GNOME 51 test a real headless compositor on the normal systemd user
# bus in a PAM-registered Wayland session of the SAME account as the tty.
registered=false
graphical_before=0
if gnome-shell --version | grep -Eq '^GNOME Shell 51([.]|$)'; then
    registered=true
    "${admin[@]}" install -m 0755 "$(dirname "$0")/test-gnome-registered.sh" /home/extstream-ci/graphical-test
fi
stop_user() {
    "${admin[@]}" loginctl terminate-user extstream-ci || true
    for attempt in {1..30}; do
        if ! "${admin[@]}" loginctl show-user extstream-ci >/dev/null 2>&1; then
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
    "${admin[@]}" systemd-run --unit="$unit" --wait --collect \
        --property=StandardOutput=journal \
        --property=StandardError=journal "$@" > "$log" 2>&1 || status=$?
    "${admin[@]}" journalctl --sync
    "${admin[@]}" journalctl -b -u "$unit.service" --no-pager -o cat >> "$log"
    cat "$log"
    return "$status"
}
graphical() {
    run_logged_unit "extstream-graphical-$1" "$logs/registered-$1.txt" \
        --uid=extstream-ci --property=PAMName=login --property=RuntimeMaxSec=300 \
        --setenv=XDG_SESSION_TYPE=wayland --setenv=XDG_SESSION_CLASS=user \
        /bin/bash /home/extstream-ci/graphical-test "$1" || return $?
    "${admin[@]}" test -f "/home/extstream-ci/registered-$1-passed"
}
if [[ "$registered" == true ]]; then
    # Report the graphical failure independently; still run the tty smoke
    # test if the graphical user and processes have been fully stopped.
    graphical before || graphical_before=$?
    stop_user
fi
# Execute the fixture only after PAM creates the real local tty session.
"${admin[@]}" tee /home/extstream-ci/.bash_profile >/dev/null <<'PROFILE'
set -euo pipefail
umask 077
export EXTSTREAM_HOST_TEST_BINARY="$HOME/extstream"
test "$(id -un)" = extstream-ci
test "$HOME" = /home/extstream-ci
test -t 0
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
if XDG_DATA_HOME="$HOME/conflicting-data" "$HOME/extstream" rollback test@example.org > "$HOME/mismatch.txt" 2>&1; then
    echo "Unexpected authorization with mismatched XDG environment"
    exit 1
fi
cat "$HOME/mismatch.txt"
grep -F 'TTY and systemd user manager XDG_DATA_HOME differ' "$HOME/mismatch.txt"
"$HOME/host-test" --ignored --exact host_tty_rollback_and_recover --nocapture
if gnome-shell --version | grep -Eq '^GNOME Shell 51([.]|$)'; then
    # Fresh data and state for real upstream CLI tests. No mock transport,
    # no GitHub credentials passed to the guest and no package code executed.
    export XDG_DATA_HOME="$HOME/live/share"
    export XDG_STATE_HOME="$HOME/live/state"
    mkdir -p "$XDG_DATA_HOME" "$XDG_STATE_HOME"
    systemctl --user import-environment XDG_DATA_HOME XDG_STATE_HOME
    "$HOME/host-test" --ignored --exact host_tty_live_github --nocapture
fi
touch "$HOME/host-test-passed"
exit 0
PROFILE
"${admin[@]}" chown extstream-ci:extstream-ci /home/extstream-ci/.bash_profile
# The Fedora VM already passed PAMName=login for the graphical phase.
# Use the same PAM entry point on a real, unused virtual terminal rather
# than nesting util-linux login under script, which failed to exec bash.
# Never modify SELinux policy or bypass Extstream's session checks.
if [[ "$registered" == true ]]; then
    test -c /dev/tty2
    if "${admin[@]}" systemctl is-active --quiet getty@tty2.service; then
        echo "Refusing to use an occupied virtual terminal"
        exit 1
    fi
    run_logged_unit extstream-tty "$logs/tty.txt" \
        --uid=extstream-ci --property=PAMName=login --property=RuntimeMaxSec=900 \
        --property=StandardInput=tty-fail --property=TTYPath=/dev/tty2 \
        --setenv=XDG_SESSION_TYPE=tty --setenv=XDG_SESSION_CLASS=user \
        /bin/bash /home/extstream-ci/.bash_profile
else
    # Keep the existing Ubuntu compatibility harness.
    run_logged_unit extstream-tty "$logs/tty.txt" --property=RuntimeMaxSec=600 \
        /usr/bin/script -qefc '/usr/bin/login -f extstream-ci' /dev/null
fi
"${admin[@]}" test -f /home/extstream-ci/host-test-passed
if [[ "$registered" == true ]]; then
    stop_user
    test "$graphical_before" = 0
    graphical after
    stop_user
fi
