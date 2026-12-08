#!/usr/bin/env bash
# CI-only real user-manager timer and running GNOME notification service.
# Historical pin in a separate registry, never install or execute remote code.
set -Eeuo pipefail
umask 077
test "$(id -un)" = extstream-ci
test "$HOME" = /home/extstream-ci
source_registry="$XDG_STATE_HOME/extstream/state.json"
root="$HOME/background-host"
units="$XDG_CONFIG_HOME/systemd/user"
mkdir -m 0700 "$root"
mkdir -p "$root/state/extstream" "$units"
chmod 0700 "$root/state/extstream"
cp "$source_registry" "$root/registry-before.json"
cp "$source_registry" "$root/state/extstream/state.json"
export XDG_STATE_HOME="$root/state"
state="$XDG_STATE_HOME/extstream/background.json"
registry="$XDG_STATE_HOME/extstream/state.json"
python3 - "$registry" <<'PY'
import json, pathlib, sys
p = pathlib.Path(sys.argv[1])
data = json.loads(p.read_text())
assert len(data["sources"]) == 1
source = data["sources"][0]
assert source["uuid"] == "transcode-appsearch@vyachean.github.io"
source["release_tag"] = "v0.1.0"
source["accepted_asset"] = {
    "release_id": 470984917,
    "asset_id": 839934070,
    "digest": "sha256:ab8bbb50e2e256ee96773eb594c6c88f577b22cc08ea99ab2f3e882c5f89cf19",
}
p.write_text(json.dumps(data))
PY
cp "$registry" "$root/historical.json"
# Hash the actual running extension tree and settings before/after.
snapshot() {
    find "$XDG_DATA_HOME/gnome-shell/extensions" -type f -print0 |
        sort -z | xargs -0 sha256sum
    gsettings get org.gnome.shell enabled-extensions
    gsettings get org.gnome.shell disable-user-extensions
}
snapshot > "$root/files-before"
# Offline failure persists backoff; immediate repeat must not request network.
offline() {
    env -u EXTSTREAM_GITHUB_TOKEN HTTPS_PROXY=http://127.0.0.1:1 \
        https_proxy=http://127.0.0.1:1 ALL_PROXY=http://127.0.0.1:1 \
        all_proxy=http://127.0.0.1:1 NO_PROXY= no_proxy= "$HOME/extstream" "$@"
}
if offline background-check > "$root/offline.log" 2>&1; then
    echo "Unexpected online check via unavailable proxy"
    exit 1
fi
cat "$root/offline.log"
grep -Ex 'transcode-appsearch@vyachean\.github\.io: (GitHub request failed \(network or HTTP transport error\)|GitHub request timed out|GitHub hostname could not be resolved \(DNS\)|GitHub TLS connection failed; check the network and certificate trust|Could not connect to GitHub)' "$root/offline.log"
cp "$state" "$root/deferred.json"
offline background-check | grep -F 'No background checks due or checks deferred; no network requests.'
cmp "$state" "$root/deferred.json"
"$HOME/extstream" background-reset
# Install the shipped examples for the disposable user. Only test-specific
# executable, state, accelerated timer and scoped credential are overridden.
for unit in extstream-check.service extstream-check.timer; do
    test ! -e "$units/$unit"
    cp "$HOME/$unit" "$units/$unit"
done
mkdir "$units/extstream-check.service.d" "$units/extstream-check.timer.d"
cleanup_background() {
    status=$?
    trap - EXIT
    systemctl --user stop extstream-check.timer extstream-check.service || true
    cat "$root/service.log" 2>/dev/null || true
    rm -f "$root/credential"
    rm -f "$units/extstream-check.service" "$units/extstream-check.timer" \
        "$units/extstream-check.service.d/test.conf" "$units/extstream-check.timer.d/test.conf"
    rmdir "$units/extstream-check.service.d" "$units/extstream-check.timer.d"
    systemctl --user daemon-reload || true
    exit "$status"
}
trap cleanup_background EXIT
printf 'EXTSTREAM_GITHUB_TOKEN=%s\n' "$(cat "$HOME/.extstream-ci-token")" > "$root/credential"
cat > "$units/extstream-check.service.d/test.conf" <<UNIT
[Service]
ExecStart=
ExecStart=$HOME/extstream background-check
Environment=XDG_STATE_HOME=$XDG_STATE_HOME
EnvironmentFile=$root/credential
StandardOutput=append:$root/service.log
StandardError=append:$root/service.log
UNIT
cat > "$units/extstream-check.timer.d/test.conf" <<'UNIT'
[Timer]
OnStartupSec=
OnCalendar=
OnActiveSec=1s
RandomizedDelaySec=0
AccuracySec=1s
UNIT
systemctl --user daemon-reload
systemctl --user start extstream-check.timer
ready=false
for ((attempt=0; attempt<60; attempt++)); do
    if test -f "$root/service.log" &&
        grep -qF 'Desktop notification service acknowledged the candidate summary.' "$root/service.log" &&
        python3 - "$state" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    data = json.load(f)
assert len(data["notified"]) == 1
assert len(data["checked"]) == 1
PY
    then
        ready=true
        break
    fi
    sleep 1
done
test "$ready" = true
# A completed state file is not proof the service process has exited.
# Wait for the oneshot to finish before touching test-only state or retrying.
systemctl --user stop extstream-check.timer
for ((attempt=0; attempt<10; attempt++)); do
    if test "$(systemctl --user show extstream-check.service -p ActiveState --value)" = inactive; then
        break
    fi
    sleep 1
done
test "$(systemctl --user show extstream-check.service -p ActiveState --value)" = inactive
test "$(systemctl --user show extstream-check.service -p Result --value)" = success
# No fresh network work when not due, even with a failing proxy.
cp "$state" "$root/notified.json"
offline background-check | grep -F 'No background checks due or checks deferred; no network requests.'
cmp "$state" "$root/notified.json"
# Simulate elapsed time in test-only state; same upstream identity is silent.
python3 - "$state" <<'PY'
import json, pathlib, sys
p = pathlib.Path(sys.argv[1])
data = json.loads(p.read_text())
data["checked"][0]["at"] = 0
p.write_text(json.dumps(data))
PY
systemctl --user start extstream-check.service
test "$(grep -cF 'Desktop notification service acknowledged the candidate summary.' "$root/service.log")" = 1
cmp "$registry" "$root/historical.json"
"$HOME/extstream" remove transcode-appsearch@vyachean.github.io
"$HOME/extstream" background-check
python3 - "$state" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    data = json.load(f)
assert not data["notified"] and not data["checked"] and data["cursor"] is None
PY
cmp "$source_registry" "$root/registry-before.json"
snapshot | cmp "$root/files-before" -
echo "Background host timer, offline backoff, real notification, due and dedup checks passed"
