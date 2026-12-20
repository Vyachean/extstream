#!/usr/bin/env bash
# Fedora VM evidence for optional gh lookup from a noninteractive user service.
set -Eeuo pipefail
test "$(id -un)" = extstream-ci
binary=${1:?usage: test-systemd-gh.sh EXTSTREAM_BINARY}
root="$HOME/systemd-gh-evidence"
units="$XDG_CONFIG_HOME/systemd/user"
mkdir -m 0700 "$root"
mkdir -p "$root/bin" "$units"
export XDG_STATE_HOME="$root/state"
mkdir -p "$XDG_STATE_HOME/extstream"
cp "$HOME/.local/state/extstream/state.json" "$XDG_STATE_HOME/extstream/state.json"
chmod 0700 "$XDG_STATE_HOME" "$XDG_STATE_HOME/extstream"
cat > "$root/bin/gh" <<'GH'
#!/usr/bin/env bash
printf '%s\n' "$*" >> "$HOME/systemd-gh-evidence/gh.calls"
case "${GH_FIXTURE_MODE:-unavailable}" in
    success) printf '%s\n' 'fixture-token-never-sent-to-network'; exit 0 ;;
    unavailable) printf '%s\n' 'fixture-gh-unavailable' >> "$HOME/systemd-gh-evidence/gh.calls"; exit 1 ;;
    *) exit 2 ;;
esac
GH
chmod 0700 "$root/bin/gh"
cat > "$root/run-service" <<'RUN'
#!/usr/bin/env bash
exec "$EXTSTREAM_TEST_BINARY" background-check
RUN
chmod 0700 "$root/run-service"
service="$units/extstream-gh-evidence.service"
cleanup() {
    status=$?
    trap - EXIT
    systemctl --user stop extstream-gh-evidence.service >/dev/null 2>&1 || true
    rm -f "$service"
    systemctl --user daemon-reload >/dev/null 2>&1 || true
    if ((status)); then cat "$root/service.log" 2>/dev/null || true; fi
    exit "$status"
}
trap cleanup EXIT
cat > "$service" <<UNIT
[Unit]
Description=Extstream optional gh integration fixture
[Service]
Type=oneshot
ExecStart=$root/run-service
Environment=PATH=$root/bin:/usr/bin:/bin
Environment=EXTSTREAM_TEST_BINARY=$binary
Environment=XDG_STATE_HOME=$XDG_STATE_HOME
Environment=HTTPS_PROXY=http://127.0.0.1:1
Environment=ALL_PROXY=http://127.0.0.1:1
Environment=NO_PROXY=
Environment=GH_FIXTURE_MODE=success
UnsetEnvironment=EXTSTREAM_GITHUB_TOKEN
StandardOutput=append:$root/service.log
StandardError=append:$root/service.log
UNIT
systemctl --user daemon-reload
systemctl --user start extstream-gh-evidence.service || true
test "$(systemctl --user show extstream-gh-evidence.service -p Result --value)" = success
grep -Fx 'auth token --hostname github.com --no-refresh' "$root/gh.calls"
# Successful credential lookup was exercised; the forced local proxy proves
# this fixture never needs GitHub or transmits the synthetic token.
grep -Eq 'GitHub request failed|Could not connect to GitHub|GitHub request timed out' "$root/service.log"
! grep -Fq 'fixture-token-never-sent-to-network' "$root/service.log"
rm -f "$root/service.log" "$root/gh.calls"
rm -f "$XDG_STATE_HOME/extstream/background.json"
sed -i 's/Environment=GH_FIXTURE_MODE=success/Environment=GH_FIXTURE_MODE=unavailable/' "$service"
systemctl --user daemon-reload
systemctl --user start extstream-gh-evidence.service || true
test "$(systemctl --user show extstream-gh-evidence.service -p Result --value)" = success
grep -Fx 'auth token --hostname github.com --no-refresh' "$root/gh.calls"
grep -Fx 'fixture-gh-unavailable' "$root/gh.calls"
grep -Eq 'GitHub request failed|Could not connect to GitHub|GitHub request timed out' "$root/service.log"
! grep -Eiq 'Invalid EXTSTREAM_GITHUB_TOKEN|credential.*invalid' "$root/service.log"
