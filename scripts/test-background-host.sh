#!/usr/bin/env bash
# CI-only real user-manager timer and running GNOME notification service.
# Historical pin in a separate registry, never install or execute remote code.
set -Eeuo pipefail
umask 077
health_root="$HOME/background-health"
gh_case_log=
dump_health_failure() {
    status=$?
    trap - ERR
    printf 'Background health fixture failed (status=%s, line=%s, command=%s)\n' "$status" "$LINENO" "$BASH_COMMAND" >&2
    for log in "$health_root"/*.log; do
        if test -f "$log"; then
            printf '\n--- %s ---\n' "$log" >&2
            cat "$log" >&2
        fi
    done
    if test -n "$gh_case_log" && test -f "$gh_case_log"; then
        printf '\n--- %s ---\n' "$gh_case_log" >&2
        cat "$gh_case_log" >&2
    fi
    for json in "$health_root"/health-state-baseline.json "$health_root"/state/extstream/background.json "$health_root"/state/extstream/state.json; do
        if test -f "$json"; then
            printf '\n--- %s ---\n' "$json" >&2
            python3 -m json.tool "$json" >&2 || cat "$json" >&2
        fi
    done
    exit "$status"
}
trap dump_health_failure ERR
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
source["installed"]["asset"] = None
p.write_text(json.dumps(data))
PY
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
# Keep the offline/backoff check above on its original single source. Add a
# second disposable source only for the aggregate candidate notification.
python3 - "$registry" <<'PY'
import json, pathlib, sys
p = pathlib.Path(sys.argv[1])
data = json.loads(p.read_text())
assert len(data["sources"]) == 1
source = data["sources"][0]
fallback = json.loads(json.dumps(source))
fallback["uuid"] = "extstream-candidate-fallback@example.org"
fallback["installed"] = None
fallback["previous"] = None
data["sources"].append(fallback)
p.write_text(json.dumps(data))
PY
cp "$registry" "$root/historical.json"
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
    rm -rf "$root/gh-auth-test"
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

wait_service_quiescent() {
    local attempt service_state timer_state jobs
    for ((attempt=0; attempt<30; attempt++)); do
        service_state=$(systemctl --user show extstream-check.service -p ActiveState --value)
        timer_state=$(systemctl --user show extstream-check.timer -p ActiveState --value)
        jobs=$(systemctl --user list-jobs --no-legend | awk '$2 == "extstream-check.service" || $2 == "extstream-check.timer" { print }')
        if test "$service_state" = inactive && test "$timer_state" = inactive && test -z "$jobs"; then
            return 0
        fi
        sleep 1
    done
    echo "Background service and timer did not become explicitly inactive without queued jobs" >&2
    systemctl --user show extstream-check.service -p ActiveState -p SubState -p Result -p Job >&2 || true
    systemctl --user show extstream-check.timer -p ActiveState -p SubState -p Result -p Job >&2 || true
    systemctl --user list-jobs >&2 || true
    return 1
}

# A completed oneshot may be garbage-collected as soon as its timer is
# stopped. Reset only a loaded failed unit; an absent or inactive unit is
# already clean and needs no reset.
reset_failed_service_if_needed() {
    local load_state active_state
    load_state=$(systemctl --user show extstream-check.service -p LoadState --value)
    if test "$load_state" = not-found; then
        return 0
    fi
    test "$load_state" = loaded
    active_state=$(systemctl --user show extstream-check.service -p ActiveState --value)
    if test "$active_state" = failed; then
        systemctl --user reset-failed extstream-check.service
    else
        test "$active_state" = inactive
    fi
}

# Exercise CLI credential discovery from the real user timer in isolated
# state/HOME-independent configs. The token is the same scoped CI token used
# by the later fixture; it is never passed on argv or written to a transcript.
gh_test="$root/gh-auth-test"
mkdir -m 0700 "$gh_test" "$gh_test/auth-config" "$gh_test/anonymous-config"
chmod 0700 "$gh_test/auth-config" "$gh_test/anonymous-config"
gh_help=
gh_help_status=0
gh_help=$(gh auth token --help 2>&1) || gh_help_status=$?
if test "$gh_help_status" -ne 0 || test "${#gh_help}" -gt 65536 ||
    ! grep -Fq -- '--hostname' <<< "$gh_help" ||
    ! grep -Fq -- '--no-refresh' <<< "$gh_help"; then
    echo "Fedora gh does not support gh auth token --hostname github.com --no-refresh" >&2
    gh --version >&2 || true
    if test "$gh_help_status" -ne 0; then
        printf 'gh auth token --help failed (status=%s)\n' "$gh_help_status" >&2
    elif test "${#gh_help}" -gt 65536; then
        echo 'gh auth token --help exceeded 65536 bytes' >&2
    else
        printf '%s\n' "$gh_help" >&2
    fi
    exit 1
fi
token=$(cat "$HOME/.extstream-ci-token")
cat > "$gh_test/auth-config/hosts.yml" <<GHCONFIG
github.com:
    oauth_token: $token
    git_protocol: https
GHCONFIG
unset token
chmod 0600 "$gh_test/auth-config/hosts.yml"
env -u EXTSTREAM_GITHUB_TOKEN -u GH_TOKEN -u GITHUB_TOKEN -u GH_ENTERPRISE_TOKEN \
    -u GITHUB_ENTERPRISE_TOKEN -u GH_HOST GH_CONFIG_DIR="$gh_test/auth-config" \
    gh auth token --hostname github.com --no-refresh >/dev/null || {
    echo "Fedora gh could not read the controlled CI credential config" >&2
    exit 1
}

run_gh_timer_case() {
    local name="$1" config="$2" state_home="$3" log="$4" proxy="$5" attempt
    local service_result service_status
    gh_case_log="$log"
    systemctl --user stop extstream-check.timer extstream-check.service || true
    wait_service_quiescent
    reset_failed_service_if_needed
    rm -f "$log"
    mkdir -p "$state_home/extstream"
    chmod 0700 "$state_home" "$state_home/extstream"
    python3 - "$root/historical.json" "$state_home/extstream/state.json" <<'PY'
import json, pathlib, sys
source = pathlib.Path(sys.argv[1])
target = pathlib.Path(sys.argv[2])
data = json.loads(source.read_text())
data["sources"] = [item for item in data["sources"] if item["uuid"] == "transcode-appsearch@vyachean.github.io"]
assert len(data["sources"]) == 1
target.write_text(json.dumps(data))
PY
    cp "$state_home/extstream/state.json" "$state_home/registry-before.json"
    cat > "$gh_test/assert-clean-env" <<'CHECKENV'
#!/usr/bin/bash
for name in EXTSTREAM_GITHUB_TOKEN GH_TOKEN GITHUB_TOKEN GH_ENTERPRISE_TOKEN GITHUB_ENTERPRISE_TOKEN GH_HOST; do
    if /usr/bin/printenv "$name" >/dev/null; then exit 1; fi
done
CHECKENV
    chmod 0700 "$gh_test/assert-clean-env"
    cat > "$units/extstream-check.service.d/test.conf" <<UNIT
[Service]
ExecStart=
ExecStart=$HOME/extstream background-check
Environment=XDG_STATE_HOME=$state_home
Environment=GH_CONFIG_DIR=$config
UnsetEnvironment=EXTSTREAM_GITHUB_TOKEN GH_TOKEN GITHUB_TOKEN GH_ENTERPRISE_TOKEN GITHUB_ENTERPRISE_TOKEN GH_HOST
Environment=EXTSTREAM_GITHUB_CLI=1
Environment=HTTPS_PROXY=$proxy
Environment=https_proxy=$proxy
Environment=ALL_PROXY=$proxy
Environment=all_proxy=$proxy
Environment=NO_PROXY=
Environment=no_proxy=
StandardOutput=append:$log
StandardError=append:$log
ExecStartPre=$gh_test/assert-clean-env
UNIT
    systemctl --user daemon-reload
    test "$(systemctl --user show extstream-check.service -p UnsetEnvironment --value)" = 'EXTSTREAM_GITHUB_TOKEN GH_TOKEN GITHUB_TOKEN GH_ENTERPRISE_TOKEN GITHUB_ENTERPRISE_TOKEN GH_HOST'
    local previous_invocation
    previous_invocation=$(systemctl --user show extstream-check.service -p InvocationID --value)
    local previous_trigger
    previous_trigger=$(systemctl --user show extstream-check.timer -p LastTriggerUSec --value)
    systemctl --user start extstream-check.timer
    local captured_invocation= captured_result= captured_status= captured_trigger= snapshot_ready= service_state timer_state jobs
    for ((attempt=0; attempt<60; attempt++)); do
        if grep -qF 'GitHub API authentication:' "$log" 2>/dev/null; then
            service_state=$(systemctl --user show extstream-check.service -p ActiveState --value)
            timer_state=$(systemctl --user show extstream-check.timer -p ActiveState --value)
            jobs=$(systemctl --user list-jobs --no-legend | awk '$2 == "extstream-check.service" || $2 == "extstream-check.timer" { print }')
            captured_invocation=$(systemctl --user show extstream-check.service -p InvocationID --value)
            captured_result=$(systemctl --user show extstream-check.service -p Result --value)
            captured_status=$(systemctl --user show extstream-check.service -p ExecMainStatus --value)
            captured_trigger=$(systemctl --user show extstream-check.timer -p LastTriggerUSec --value)
            if test "$captured_invocation" != "$previous_invocation" &&
                test -n "$captured_trigger" && test "$captured_trigger" != "$previous_trigger" &&
                test "$timer_state" = active && test -z "$jobs" &&
                { test "$service_state" = inactive || test "$service_state" = failed; } &&
                { { test "$name" = authenticated && test "$captured_result" = success && test "$captured_status" = 0; } ||
                  { test "$name" = anonymous && test "$captured_result" = exit-code && test "$captured_status" = 1; }; }; then
                snapshot_ready=1
                break
            fi
        fi
        sleep 1
    done
    grep -qF 'GitHub API authentication:' "$log"
    test "$snapshot_ready" = 1
    test -n "$captured_invocation" && test "$captured_invocation" != "$previous_invocation"
    test -n "$captured_trigger" && test "$captured_trigger" != "$previous_trigger"
    systemctl --user stop extstream-check.timer
    if test "$name" = anonymous; then
        local service_state timer_state jobs
        for ((attempt=0; attempt<30; attempt++)); do
            service_state=$(systemctl --user show extstream-check.service -p ActiveState --value)
            timer_state=$(systemctl --user show extstream-check.timer -p ActiveState --value)
            jobs=$(systemctl --user list-jobs --no-legend | awk '$2 == "extstream-check.service" || $2 == "extstream-check.timer" { print }')
            if test "$service_state" = failed && test "$timer_state" = inactive && test -z "$jobs"; then
                break
            fi
            sleep 1
        done
        test "$service_state" = failed && test "$timer_state" = inactive && test -z "$jobs"
    else
        wait_service_quiescent
    fi
    cmp "$state_home/registry-before.json" "$state_home/extstream/state.json"
    case "$name" in
        authenticated)
            service_result=$captured_result
            service_status=$captured_status
            test "$service_result" = success
            test "$service_status" = 0
            grep -Fx 'GitHub API authentication: GitHub CLI.' "$log"
            grep -Ex 'transcode-appsearch@vyachean\.github\.io: (Candidate: newer numeric tag \(package not verified\)|No release metadata changes)' "$log"
            grep -Fx 'Background check: 1 attempted; 0 review or blocked; 0 failed; 0 deferred.' "$log"
            ;;
        anonymous)
            service_result=$captured_result
            service_status=$captured_status
            test "$service_result" = exit-code
            test "$service_status" = 1
            grep -Fx 'GitHub API authentication: anonymous.' "$log"
            grep -Fx 'Background check incomplete; inspect the reported errors' "$log"
            grep -Ex 'transcode-appsearch@vyachean\.github\.io: (GitHub request failed \(network or HTTP transport error\)|GitHub request timed out|GitHub hostname could not be resolved \(DNS\)|GitHub TLS connection failed; check the network and certificate trust|Could not connect to GitHub)' "$log"
            grep -Fx 'Background check: 1 attempted; 0 review or blocked; 1 failed; 0 deferred.' "$log"
            ;;
    esac
    journal="$gh_test/$name.journal"
    journalctl --user -u extstream-check.service --no-pager -o cat > "$journal"
    python3 - "$name" "$state_home/extstream/state.json" "$state_home/extstream/background.json" "$log" "$journal" "$HOME/.extstream-ci-token" <<'PY'
import json, pathlib, sys
import hashlib
mode = sys.argv[1]
assert mode in {"authenticated", "anonymous"}
state_path = pathlib.Path(sys.argv[2])
state = json.loads(state_path.read_text())
background = json.loads(pathlib.Path(sys.argv[3]).read_text())
assert len(background["checked"]) == 1, background
checked = background["checked"][0]
assert checked["uuid"] == "transcode-appsearch@vyachean.github.io", checked
assert checked["failed"] is (mode == "anonymous"), checked
source = state["sources"][0]
assert source["uuid"] == checked["uuid"] and source["release_tag"] == "v0.1.0", source
baseline = json.dumps([source["repository"], source["asset_name"], source["release_tag"],
                       source["accepted_asset"], False], separators=(",", ":"))
assert checked["baseline"] == "sha256:" + hashlib.sha256(baseline.encode()).hexdigest(), checked
if mode == "anonymous":
    assert checked["outcome"] == "SharedFailure", checked
else:
    assert checked["outcome"] == {"Observed": "NewerTag"} or checked["outcome"] == {"Observed": "Unchanged"}, checked
token = pathlib.Path(sys.argv[6]).read_bytes()
assert token
for name in sys.argv[2:6]:
    p = pathlib.Path(name)
    if p.exists():
        assert token not in p.read_bytes(), f"credential leaked into {p}"
PY
    printf '%s: timer-trigger=%s invocation=%s result=%s exit=%s ready=%s auth=%s failures=%s checked=%s registry=unchanged token=not-logged\n' \
        "$name" "$captured_trigger" "$captured_invocation" "$captured_result" \
        "$captured_status" "$snapshot_ready" \
        "$name" "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["failures"])' "$state_home/extstream/background.json")" \
        "$(python3 -c 'import json,sys; print(len(json.load(open(sys.argv[1]))["checked"]))' "$state_home/extstream/background.json")"
    if test "$name" = anonymous; then
        reset_failed_service_if_needed
    fi
    gh_case_log=
}

# Restore the fixture's original scoped explicit-token drop-in before its
# notification and background health scenarios.
cat > "$units/extstream-check.service.d/test.conf" <<UNIT
[Service]
ExecStart=
ExecStart=$HOME/extstream background-check
Environment=XDG_STATE_HOME=$XDG_STATE_HOME
EnvironmentFile=$root/credential
StandardOutput=append:$root/service.log
StandardError=append:$root/service.log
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
assert len(data["notified"]) == 2
assert len(data["checked"]) == 2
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
wait_service_quiescent
test "$(systemctl --user show extstream-check.service -p Result --value)" = success
# Confirm the aggregate informational candidate notice in GNOME's persistent
# tray, including a trusted installed display name and the UUID fallback.
rm -f "$HOME/native-ui-result" "$HOME/native-ui-request"
printf '%s\n' candidate-summary > "$HOME/native-ui-request.tmp"
mv "$HOME/native-ui-request.tmp" "$HOME/native-ui-request"
ready=false
for ((attempt=0; attempt<20; attempt++)); do
    if test -s "$HOME/native-ui-result"; then ready=true; break; fi
    sleep 1
done
test "$ready" = true
python3 - "$HOME/native-ui-result" "$XDG_DATA_HOME/gnome-shell/extensions/transcode-appsearch@vyachean.github.io/metadata.json" <<'PY'
import json, pathlib, sys
n = json.loads(pathlib.Path(sys.argv[1]).read_text())
name = json.loads(pathlib.Path(sys.argv[2]).read_text())["name"].strip()
assert n["title"] == "Extension release candidates", f"Unexpected candidate title: {n!r}"
assert n["shell_source"], f"Candidate notice was not found in a Shell tray source: {n!r}"
assert f"{name} (transcode-appsearch@vyachean.github.io)" in n["body"], f"Missing safe name and UUID: {n!r}"
assert "extstream-candidate-fallback@example.org" in n["body"], f"Missing UUID fallback: {n!r}"
assert n["body"].count("transcode-appsearch@vyachean.github.io") == 1
assert n["body"].count("extstream-candidate-fallback@example.org") == 1
assert "not downloaded, verified or installed" in n["body"]
assert "No action or automatic permission was granted" in n["body"]
assert n["acknowledged"] is True, f"Candidate notice was not acknowledged by GNOME: {n!r}"
assert n["actions"] == [], f"Informational candidate notice has actions: {n!r}"
PY
python3 - "$state" <<'PY'
import json, sys
data = json.load(open(sys.argv[1]))
expected = {"transcode-appsearch@vyachean.github.io", "extstream-candidate-fallback@example.org"}
assert {entry["uuid"] for entry in data["notified"]} == expected, f"Candidate identities not recorded exactly: {data!r}"
assert not data.get("actions"), f"Informational candidates created update actions: {data!r}"
PY
cp "$state" "$root/candidate-state-baseline.json"
python3 - "$state" <<'PY'
import json, pathlib, sys
p = pathlib.Path(sys.argv[1]); data = json.loads(p.read_text())
for entry in data["checked"]:
    entry["at"] = 0
p.write_text(json.dumps(data))
PY
systemctl --user start extstream-check.service
wait_service_quiescent
test "$(systemctl --user show extstream-check.service -p Result --value)" = success
test "$(grep -cF 'Desktop notification service acknowledged the candidate summary.' "$root/service.log")" = 1
python3 - "$root/candidate-state-baseline.json" "$state" <<'PY'
import json, pathlib, sys
before, after = (json.loads(pathlib.Path(path).read_text()) for path in sys.argv[1:])
assert len(before["notified"]) == len(after["notified"]) == 2
assert before["notified"] == after["notified"], f"Candidate acknowledgement history changed: {before!r} -> {after!r}"
PY
# Exercise the persistent health notification through the live Shell message
# tray. The named health source uses the separate in-tree native-fresh fixture;
# the sentinel remains only the notification observer. No upstream extension
# code is used.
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
uuid = "extstream-native-fresh@example.org"
tree = pathlib.Path.home() / ".local/share/gnome-shell/extensions" / uuid
pending = pathlib.Path.home() / ".local/share/gnome-shell/extension-updates" / uuid
metadata = json.loads((tree / "metadata.json").read_text())
assert metadata["uuid"] == uuid, f"Unexpected native-fresh fixture UUID: {metadata!r}"
assert metadata["name"] == "Native CI fixture", f"Unexpected native-fresh fixture name: {metadata!r}"
assert not pending.exists(), f"Native-fresh fixture unexpectedly has a pending package: {pending}"
source["uuid"] = uuid
source["installed"]["path"] = str(tree)
p.write_text(json.dumps(data))
PY
health_state="$health_root/state/extstream/background.json"
offline_health() {
    XDG_STATE_HOME="$health_root/state" env -u EXTSTREAM_GITHUB_TOKEN \
        HTTPS_PROXY=http://127.0.0.1:1 https_proxy=http://127.0.0.1:1 \
        ALL_PROXY=http://127.0.0.1:1 all_proxy=http://127.0.0.1:1 \
        NO_PROXY= no_proxy= "$HOME/extstream" background-check
}
publish_health_ui_request() {
    rm -f "$HOME/native-ui-result"
    printf '%s\n' "$1" > "$HOME/native-ui-request.tmp"
    mv "$HOME/native-ui-request.tmp" "$HOME/native-ui-request"
}
if offline_health > "$health_root/first-failure.log" 2>&1; then
    echo "Unexpected health fixture network success"
    exit 1
fi
grep -Fx 'extstream-native-fresh@example.org: GitHub request failed (network or HTTP transport error)' "$health_root/first-failure.log" ||
    grep -Ex 'extstream-native-fresh@example.org: (GitHub request timed out|GitHub hostname could not be resolved \(DNS\)|GitHub TLS connection failed; check the network and certificate trust|Could not connect to GitHub)' "$health_root/first-failure.log"
# Make the persisted episode old and warning-eligible. The next failed
# attempt preserves the shared network episode and adds a source-local one.
python3 - "$health_state" <<'PY'
import json, pathlib, sys
p = pathlib.Path(sys.argv[1])
d = json.loads(p.read_text())
d["retry_at"] = d["retry_from"] = 0
d["shared_health"] = {"problem": "Network", "since": 0, "attempts": 3, "acknowledged": False}
assert len(d["checked"]) == 1
native_fresh = next(entry for entry in d["checked"] if entry["uuid"] == "extstream-native-fresh@example.org")
native_fresh["at"] = 0
native_fresh["failed"] = True
native_fresh["outcome"] = "SharedFailure"
native_fresh["health"] = {"problem": "Network", "since": 0, "attempts": 3, "acknowledged": False}
fallback = json.loads(json.dumps(native_fresh))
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
    "extstream-native-fresh@example.org", "extstream-fallback@example.org"
}
assert all(source["repository"]["url"] == "https://github.com/vyachean/gnome-extension-transcode-searchapp"
           for source in data["sources"])
PY
publish_health_ui_request health
if offline_health > "$health_root/warning.log" 2>&1; then
    echo "Unexpected health fixture network success"
    exit 1
fi
grep -Fx 'extstream-fallback@example.org: GitHub request failed (network or HTTP transport error)' "$health_root/warning.log" ||
    grep -Ex 'extstream-fallback@example.org: (GitHub request timed out|GitHub hostname could not be resolved \(DNS\)|GitHub TLS connection failed; check the network and certificate trust|Could not connect to GitHub)' "$health_root/warning.log"
grep -Fx 'Desktop notification acknowledged persistent update problems.' "$health_root/warning.log"
ready=false
for ((attempt=0; attempt<20; attempt++)); do
    if test -s "$HOME/native-ui-result"; then ready=true; break; fi
    sleep 1
done
test "$ready" = true
python3 - "$HOME/native-ui-result" "$health_state" "$health_root/state/extstream/state.json" "$health_root/health-state-baseline.json" <<'PY'
import json, pathlib, sys
n = json.loads(pathlib.Path(sys.argv[1]).read_text())
assert n["title"] == "Extstream updates need attention", f"Unexpected health title: {n!r}"
assert n["shell_source"], f"Health notice was not found in a Shell tray source: {n!r}"
assert "Native CI fixture (extstream-native-fresh@example.org): GitHub connection repeatedly failed." in n["body"], f"Missing safe display name/UUID warning: {n!r}"
assert "extstream-fallback@example.org: GitHub connection repeatedly failed." in n["body"], f"Missing UUID fallback warning: {n!r}"
assert n["body"].count("Inspect extstream") == 3, f"Unexpected warning aggregation/recovery guidance: {n!r}"
assert "available" not in n["body"].lower() and "queued" not in n["body"].lower(), f"Health notice conflates availability and pending state: {n!r}"
s = json.loads(pathlib.Path(sys.argv[2]).read_text())
before = json.loads(pathlib.Path(sys.argv[4]).read_text())
assert s["cursor"] == "extstream-fallback@example.org", f"Expected cursor to rotate to the second failed source: {s!r}"
assert before["cursor"] == "extstream-native-fresh@example.org", f"Unexpected baseline cursor: {before!r}"
assert s["shared_health"]["acknowledged"], f"Shared episode was not acknowledged: {s!r}"
by_uuid = {entry["uuid"]: entry for entry in s["checked"]}
before_by_uuid = {entry["uuid"]: entry for entry in before["checked"]}
assert set(by_uuid) == set(before_by_uuid), f"Checked UUID set changed: before={before_by_uuid!r}, after={by_uuid!r}"
for uuid, entry in by_uuid.items():
    old = before_by_uuid[uuid]
    assert entry["baseline"] == old["baseline"], f"Baseline changed for {uuid}: {old!r} -> {entry!r}"
    assert entry["failed"] is True and entry["outcome"] == "SharedFailure", f"Failure/outcome not retained for {uuid}: {entry!r}"
    assert entry["health"]["acknowledged"] is True, f"Health episode was not acknowledged for {uuid}: {entry!r}"
r = json.loads(pathlib.Path(sys.argv[3]).read_text())
assert not r.get("deliveries", []), f"Health checks unexpectedly changed delivery state: {r!r}"
PY
# Retain a baseline of the continuously observed health notification objects.
# The sentinel polls every 100 ms, including while no request is active.
publish_health_ui_request health-count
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
native_fresh = next(entry for entry in d["checked"] if entry["uuid"] == "extstream-native-fresh@example.org")
native_fresh["at"] = 0
p.write_text(json.dumps(d))
PY
rm -f "$HOME/native-ui-result" "$HOME/native-ui-request"
if offline_health > "$health_root/deduplicated.log" 2>&1; then
    echo "Unexpected health fixture network success"
    exit 1
fi
grep -Fx 'extstream-native-fresh@example.org: GitHub request failed (network or HTTP transport error)' "$health_root/deduplicated.log" ||
    grep -Ex 'extstream-native-fresh@example.org: (GitHub request timed out|GitHub hostname could not be resolved \(DNS\)|GitHub TLS connection failed; check the network and certificate trust|Could not connect to GitHub)' "$health_root/deduplicated.log"
if grep -F 'Desktop notification acknowledged persistent update problems.' "$health_root/deduplicated.log"; then
    echo "Duplicate health notification was acknowledged"
    exit 1
fi
publish_health_ui_request health-count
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
    for key in ("cursor", "retry_at", "retry_from", "failures", "shared_health"):
        data.pop(key, None)
    data["checked"] = {entry["uuid"]: entry for entry in data.get("checked", [])}
    for entry in data["checked"].values():
        entry.pop("at", None)
        entry.pop("health", None)
    return data
before = json.loads(pathlib.Path(sys.argv[1]).read_text())
after = json.loads(pathlib.Path(sys.argv[2]).read_text())
assert after["cursor"] == "extstream-native-fresh@example.org", f"Expected post-retry cursor to rotate back to native-fresh: {after!r}"
assert before["cursor"] == "extstream-native-fresh@example.org", f"Unexpected starting cursor: {before!r}"
left, right = stable(sys.argv[1]), stable(sys.argv[2])
assert left == right, f"Unexpected stable health state change: before={left!r}, after={right!r}"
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
wait_service_quiescent
test "$(systemctl --user show extstream-check.service -p Result --value)" = success
test "$(grep -cF 'Desktop notification service acknowledged the candidate summary.' "$root/service.log")" = 1
cmp "$registry" "$root/historical.json"
"$HOME/extstream" remove transcode-appsearch@vyachean.github.io
"$HOME/extstream" remove extstream-candidate-fallback@example.org
"$HOME/extstream" background-check
python3 - "$state" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    data = json.load(f)
assert not data["notified"] and not data["checked"] and data["cursor"] is None
PY
cmp "$source_registry" "$root/registry-before.json"
snapshot | cmp "$root/files-before" -
# Run the independent CLI-authentication timer cases after every original
# notification, health, deduplication and registry-restoration assertion.
run_gh_timer_case authenticated "$gh_test/auth-config" "$gh_test/auth-state" "$gh_test/auth.log" ""
run_gh_timer_case anonymous "$gh_test/anonymous-config" "$gh_test/anonymous-state" "$gh_test/anonymous.log" http://127.0.0.1:1
# Restore the fixture's original scoped explicit-token drop-in before cleanup.
cat > "$units/extstream-check.service.d/test.conf" <<UNIT
[Service]
ExecStart=
ExecStart=$HOME/extstream background-check
Environment=XDG_STATE_HOME=$XDG_STATE_HOME
EnvironmentFile=$root/credential
StandardOutput=append:$root/service.log
StandardError=append:$root/service.log
UNIT
systemctl --user daemon-reload
cmp "$source_registry" "$root/registry-before.json"
snapshot | cmp "$root/files-before" -
echo "Background host timer, offline backoff, real notification, due and dedup checks passed"
