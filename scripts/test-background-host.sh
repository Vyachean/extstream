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
# Exercise the persistent health notification through the live Shell message
# tray. The source identity is redirected only in this disposable registry to
# the already-running, in-tree sentinel; no upstream extension code is used.
health_root="$HOME/background-health"
cp "$state" "$root/pre-health-state.json"
mkdir -m 0700 "$health_root"
mkdir -p "$health_root/state/extstream"
chmod 0700 "$health_root/state/extstream"
cp "$source_registry" "$health_root/state/extstream/state.json"
python3 - "$health_root/state/extstream/state.json" <<'PY'
import json, pathlib, sys
p = pathlib.Path(sys.argv[1])
data = json.loads(p.read_text())
assert len(data["sources"]) == 1
source = data["sources"][0]
assert source["uuid"] == "transcode-appsearch@vyachean.github.io"
source["uuid"] = "extstream-test@example.org"
source["installed"]["path"] = str(pathlib.Path.home() / ".local/share/gnome-shell/extensions/extstream-test@example.org")
p.write_text(json.dumps(data))
PY
health_state="$health_root/state/extstream/background.json"
offline_health() {
    XDG_STATE_HOME="$health_root/state" env -u EXTSTREAM_GITHUB_TOKEN \
        HTTPS_PROXY=http://127.0.0.1:1 https_proxy=http://127.0.0.1:1 \
        ALL_PROXY=http://127.0.0.1:1 all_proxy=http://127.0.0.1:1 \
        NO_PROXY= no_proxy= "$HOME/extstream" background-check
}
if offline_health > "$health_root/first-failure.log" 2>&1; then
    echo "Unexpected health fixture network success"
    exit 1
fi
# Make the persisted episode old and warning-eligible. The next failed
# attempt preserves the shared network episode and adds a source-local one.
python3 - "$health_state" <<'PY'
import json, pathlib, sys
p = pathlib.Path(sys.argv[1])
d = json.loads(p.read_text())
d["retry_at"] = d["retry_from"] = 0
d["shared_health"] = {"problem": "Network", "since": 0, "attempts": 3, "acknowledged": False}
assert len(d["checked"]) == 1
d["checked"][0]["at"] = 0
d["checked"][0]["health"] = {"problem": "Network", "since": 0, "attempts": 3, "acknowledged": False}
fallback = json.loads(json.dumps(d["checked"][0]))
fallback["uuid"] = "extstream-fallback@example.org"
d["checked"].append(fallback)
p.write_text(json.dumps(d))
PY
python3 - "$health_root/state/extstream/state.json" <<'PY'
import json, pathlib, sys
p = pathlib.Path(sys.argv[1]); data = json.loads(p.read_text())
fallback = json.loads(json.dumps(data["sources"][0]))
fallback["uuid"] = "extstream-fallback@example.org"
fallback["installed"]["path"] = str(pathlib.Path.home() / ".local/share/gnome-shell/extensions/extstream-fallback@example.org")
data["sources"].append(fallback)
p.write_text(json.dumps(data))
PY
cp "$health_state" "$health_root/health-state-baseline.json"
cp "$health_root/state/extstream/state.json" "$health_root/registry-baseline.json"
python3 - "$health_root/registry-baseline.json" <<'PY'
import json, pathlib, sys
data = json.loads(pathlib.Path(sys.argv[1]).read_text())
assert {source["uuid"] for source in data["sources"]} == {
    "extstream-test@example.org", "extstream-fallback@example.org"
}
assert all(source["repository"]["url"] == "https://github.com/Vyachean/gnome-extension-transcode-searchapp"
           for source in data["sources"])
PY
rm -f "$HOME/native-ui-result" "$HOME/native-ui-request"
printf 'health\n' > "$HOME/native-ui-request"
if offline_health > "$health_root/warning.log" 2>&1; then
    echo "Unexpected health fixture network success"
    exit 1
fi
grep -Fx 'Desktop notification acknowledged persistent update problems.' "$health_root/warning.log"
ready=false
for ((attempt=0; attempt<20; attempt++)); do
    if test -s "$HOME/native-ui-result"; then ready=true; break; fi
    sleep 1
done
test "$ready" = true
python3 - "$HOME/native-ui-result" "$health_state" "$health_root/state/extstream/state.json" <<'PY'
import json, pathlib, sys
n = json.loads(pathlib.Path(sys.argv[1]).read_text())
assert n["title"] == "Extstream updates need attention", n
assert "CI sentinel (extstream-test@example.org): GitHub connection repeatedly failed." in n["body"], n
assert "extstream-fallback@example.org: GitHub connection repeatedly failed." in n["body"], n
assert n["body"].count("Inspect extstream") == 3, n
assert "available" not in n["body"].lower() and "queued" not in n["body"].lower(), n
s = json.loads(pathlib.Path(sys.argv[2]).read_text())
assert s["shared_health"]["acknowledged"]
assert all(entry["health"]["acknowledged"] for entry in s["checked"])
r = json.loads(pathlib.Path(sys.argv[3]).read_text())
assert not r.get("deliveries", []), r
PY
# Retain a baseline of the continuously observed health notification objects.
# The sentinel polls every 100 ms, including while no request is active.
rm -f "$HOME/native-ui-result" "$HOME/native-ui-request"
printf 'health-count\n' > "$HOME/native-ui-request"
for ((attempt=0; attempt<10; attempt++)); do
    test -s "$HOME/native-ui-result" && break
    sleep 1
done
baseline_count=$(cat "$HOME/native-ui-result")
test "$baseline_count" -ge 1
# Both warning episodes are acknowledged together. A subsequent forced
# retry must not create another health notification for the same episodes.
python3 - "$health_state" <<'PY'
import json, pathlib, sys
p = pathlib.Path(sys.argv[1]); d = json.loads(p.read_text())
d["retry_at"] = d["retry_from"] = 0
d["checked"][0]["at"] = 0
p.write_text(json.dumps(d))
PY
rm -f "$HOME/native-ui-result" "$HOME/native-ui-request"
if offline_health > "$health_root/deduplicated.log" 2>&1; then
    echo "Unexpected health fixture network success"
    exit 1
fi
if grep -F 'Desktop notification acknowledged persistent update problems.' "$health_root/deduplicated.log"; then
    echo "Duplicate health notification was acknowledged"
    exit 1
fi
rm -f "$HOME/native-ui-result" "$HOME/native-ui-request"
printf 'health-count\n' > "$HOME/native-ui-request"
for ((attempt=0; attempt<10; attempt++)); do
    test -s "$HOME/native-ui-result" && break
    sleep 1
done
retry_count=$(cat "$HOME/native-ui-result")
test "$retry_count" = "$baseline_count"
python3 - "$health_state" <<'PY'
import json, sys
d=json.load(open(sys.argv[1]))
assert d["shared_health"]["acknowledged"] and all(entry["health"]["acknowledged"] for entry in d["checked"])
PY
cmp "$health_root/registry-baseline.json" "$health_root/state/extstream/state.json"
python3 - "$health_root/health-state-baseline.json" "$health_state" <<'PY'
import json, pathlib, sys
def stable(path):
    data = json.loads(pathlib.Path(path).read_text())
    for key in ("retry_at", "retry_from", "failures", "shared_health"):
        data.pop(key, None)
    for entry in data.get("checked", []):
        entry.pop("at", None)
        entry.pop("health", None)
    return data
assert stable(sys.argv[1]) == stable(sys.argv[2])
PY
cmp "$root/pre-health-state.json" "$state"
echo "Live GNOME health notification aggregated safe name/UUID and acknowledged duplicate episodes"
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
