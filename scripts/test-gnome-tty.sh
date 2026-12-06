#!/usr/bin/env bash
# Ephemeral GitHub-hosted VM only. Use real login/PAM, not a fake session bus.
set -euo pipefail
test "${GITHUB_ACTIONS:-}" = true
logs="${RUNNER_TEMP:?}/extstream-gnome-logs"
mkdir -p "$logs"
if id extstream-ci >/dev/null 2>&1; then
    echo "Refusing to reuse an existing test user"
    exit 1
fi
sudo useradd --create-home --shell /bin/bash extstream-ci
cleanup() {
    sudo loginctl terminate-user extstream-ci || true
    sudo userdel --remove extstream-ci || true
}
trap cleanup EXIT
sudo install -m 0755 "$1" /home/extstream-ci/extstream
sudo install -m 0755 "$2" /home/extstream-ci/host-test
# A login shell executes the fixture after PAM creates the real session.
sudo tee /home/extstream-ci/.bash_profile >/dev/null <<'PROFILE'
set -euo pipefail
export EXTSTREAM_HOST_TEST_BINARY="$HOME/extstream"
loginctl show-session "${XDG_SESSION_ID:?}" -p Type -p Remote -p TTY
systemctl --user is-system-running || true
# Explicitly establish the same XDG environment in this disposable login and
# its real user manager. Do not alter the production authorization checks.
export XDG_DATA_HOME="$HOME/.local/share"
export XDG_STATE_HOME="$HOME/.local/state"
export XDG_DATA_DIRS=/usr/local/share:/usr/share
systemctl --user import-environment HOME XDG_DATA_HOME XDG_STATE_HOME XDG_DATA_DIRS
if XDG_DATA_HOME="$HOME/conflicting-data" "$HOME/extstream" rollback test@example.org; then
    echo "Unexpected authorization with mismatched XDG environment"
    exit 1
fi
"$HOME/host-test" --ignored --exact host_tty_rollback_and_recover --nocapture
touch "$HOME/host-test-passed"
exit 0
PROFILE
sudo chown extstream-ci:extstream-ci /home/extstream-ci/.bash_profile
# Launch outside the runner's own login scope so pam_systemd creates a
# separate session, with a real pseudo-terminal supplied by script.
sudo systemd-run --wait --collect --pipe /usr/bin/script -qefc '/bin/login -f extstream-ci' /dev/null </dev/null 2>&1 | tee "$logs/tty.txt"
sudo test -f /home/extstream-ci/host-test-passed
