# Sourced only by the registered Wayland fixture, phase before.
# Uses the setup scenario's stable launcher, disposable registry and UI sentinel.
# Restores the original installation and removes only fixture integration files.
    # Both production delivery modes against an actual older verified release.
    # Do not execute downloaded code; all downloaded trees are moved out of
    # GNOME scan roots before this phase exits.
    EXTSTREAM_GITHUB_TOKEN="$(cat "$HOME/.extstream-ci-token")" \
        "$HOME/host-test" --ignored --exact host_seed_historical_delivery --nocapture
    registry="$XDG_STATE_HOME/extstream/state.json"
    queue="$XDG_DATA_HOME/gnome-shell/extension-updates/$local_update"
    background="$XDG_STATE_HOME/extstream/background.json"
    historical_snapshot() {
        find "$installed" -type f -print0 | sort -z | xargs -0 sha256sum
    }
    historical_snapshot > "$HOME/native-history.sha256"
    sha256sum "$registry" > "$HOME/native-repeat-install.sha256"
    live_extstream install "$url" --dry-run > "$HOME/native-repeat-install.log" 2>&1
    grep -F 'Dry run; no files or tracking state changed.' "$HOME/native-repeat-install.log"
    printf 'n\n' | live_extstream install "$url" > "$HOME/native-repeat-install-cancel.log"
    grep -F 'Cancelled; no files or tracking state changed.' "$HOME/native-repeat-install-cancel.log"
    sha256sum -c "$HOME/native-repeat-install.sha256"
    sha256sum -c "$HOME/native-history.sha256"
    test ! -e "$queue"

    # Exercise source-action on the exact registered, verified historical
    # baseline using the compiled CLI and the same disposable live fixture.
    source_action_apply() {
        local uuid="$1" action="$2" input="$3" output="$4"
        live_extstream source-action "$uuid" "$action" --apply-json < "$input" > "$output"
    }
    live_extstream source-action "$local_update" auto --preview-json > "$HOME/native-source-auto-preview.json"
    python3 - "$HOME/native-source-auto-preview.json" "$local_update" <<'PY'
import json, sys
view = json.load(open(sys.argv[1]))
assert view["format"] == "extstream-companion-source-action-preview"
assert view["version"] == 1 and view["uuid"] == sys.argv[2]
assert view["action"] == "auto" and view["verified_baseline"] is True
assert view["pending"] is False and not view["restrictions"]
assert view["current_mode"] == "notify"
PY
    source_action_apply "$local_update" auto "$HOME/native-source-auto-preview.json" "$HOME/native-source-auto-result.json"
    python3 - "$HOME/native-source-auto-result.json" "$local_update" <<'PY'
import json, sys
result = json.load(open(sys.argv[1]))
assert result == {"format":"extstream-companion-source-action-result", "version":1,
                  "uuid":sys.argv[2], "action":"auto"}
PY
    live_extstream source-action "$local_update" notify --preview-json > "$HOME/native-source-notify-preview.json"
    source_action_apply "$local_update" notify "$HOME/native-source-notify-preview.json" "$HOME/native-source-notify-result.json"
    python3 - "$HOME/native-source-notify-result.json" "$local_update" <<'PY'
import json, sys
assert json.load(open(sys.argv[1])) == {"format":"extstream-companion-source-action-result", "version":1,
                                       "uuid":sys.argv[2], "action":"notify"}
PY
    # Actual mode and source changes invalidate a previously reviewed request.
    live_extstream source-action "$local_update" auto --preview-json > "$HOME/native-source-stale-mode.json"
    printf 'y\n' | live_extstream mode "$local_update" auto > /dev/null
    if live_extstream source-action "$local_update" auto --apply-json < "$HOME/native-source-stale-mode.json" > "$HOME/native-source-stale-mode.out" 2> "$HOME/native-source-stale-mode.err"; then
        echo "Unexpected source-action apply after actual mode changed"
        exit 1
    fi
    test ! -s "$HOME/native-source-stale-mode.out"
    live_extstream mode "$local_update" notify > /dev/null
    live_extstream source-action "$local_update" notify --preview-json > "$HOME/native-source-stale-source.json"
    cp "$registry" "$HOME/native-source-before-edit.json"
    python3 - "$registry" <<'PY'
import json, sys
path = sys.argv[1]
state = json.load(open(path))
state["sources"][0]["release_tag"] += ".fixture-stale"
with open(path, "w") as f: json.dump(state, f)
PY
    cp "$registry" "$HOME/native-source-stale-source-actual.json"
    if live_extstream source-action "$local_update" notify --apply-json < "$HOME/native-source-stale-source.json" > "$HOME/native-source-stale-source.out" 2> "$HOME/native-source-stale-source.err"; then
        echo "Unexpected source-action apply after actual source changed"
        exit 1
    fi
    test ! -s "$HOME/native-source-stale-source.out"
    cmp "$registry" "$HOME/native-source-stale-source-actual.json"
    cp "$HOME/native-source-before-edit.json" "$registry"

    # A well-formed unknown UUID must reach the read-only registry lookup.
    unknown_uuid=fixture-unknown@example.org
    sha256sum "$registry" "$background" > "$HOME/native-source-unknown-before.sha256"
    if live_extstream source-action "$unknown_uuid" notify --preview-json > "$HOME/native-source-unknown.out" 2> "$HOME/native-source-unknown.err"; then
        echo "Unexpected source-action preview for unregistered UUID"
        exit 1
    fi
    test ! -s "$HOME/native-source-unknown.out"
    grep -F 'UUID is not registered' "$HOME/native-source-unknown.err"
    sha256sum -c "$HOME/native-source-unknown-before.sha256"
    python3 - "$HOME/native-source-notify-preview.json" "$HOME/native-source-unknown-apply.json" "$unknown_uuid" <<'PY'
import json, sys
view=json.load(open(sys.argv[1])); view["uuid"]=sys.argv[3]
with open(sys.argv[2],"w") as f: json.dump(view,f)
PY
    if live_extstream source-action "$unknown_uuid" notify --apply-json < "$HOME/native-source-unknown-apply.json" > "$HOME/native-source-unknown-apply.out" 2> "$HOME/native-source-unknown-apply.err"; then
        echo "Unexpected source-action apply for valid matching unknown UUID"
        exit 1
    fi
    test ! -s "$HOME/native-source-unknown-apply.out"
    grep -F 'UUID is not registered' "$HOME/native-source-unknown-apply.err"
    mv "$registry" "$HOME/native-source-registry-saved.json"
    if live_extstream source-action "$local_update" notify --apply-json < "$HOME/native-source-notify-preview.json" > "$HOME/native-source-absent-registry.out" 2> "$HOME/native-source-absent-registry.err"; then
        echo "Unexpected source-action apply with absent registry"
        exit 1
    fi
    test ! -s "$HOME/native-source-absent-registry.out"
    test ! -e "$registry"
    mv "$HOME/native-source-registry-saved.json" "$registry"
    sha256sum -c "$HOME/native-source-unknown-before.sha256"
    echo "Compiled source-action exact grant/revoke results and stale/unknown refusals passed"
    # Ask the sentinel to drive the actual rendered notification via
    # compositor pointer motion and button press/release in the persistent
    # notification center. A bounded wait fails if the button is unavailable.
    arm_ui() {
        rm -f "$HOME/native-ui-result" "$HOME/native-ui-go"
        printf '%s\n' "$1" > "$HOME/native-ui-request.tmp"
        mv "$HOME/native-ui-request.tmp" "$HOME/native-ui-request"
        for ((attempt=0; attempt<30; attempt++)); do
            if test ! -e "$HOME/native-ui-request"; then
                return 0
            fi
            sleep 0.1
        done
        echo "UI fixture did not acknowledge request"
        return 1
    }
    await_ui() {
        touch "$HOME/native-ui-go"
        for ((attempt=0; attempt<60; attempt++)); do
            if test -f "$HOME/native-ui-result"; then
                cat "$HOME/native-ui-result"
                grep -Fx "$1" "$HOME/native-ui-result"
                return
            fi
            sleep 1
        done
        echo "UI fixture did not report a result"
        return 1
    }
    live_extstream background-reset
    arm_ui dismiss
    live_extstream background-check
    test ! -e "$queue"
    sha256sum "$registry" "$background" > "$HOME/native-dismiss.sha256"
    await_ui 'Notification dismissed by pointer click'
    # Dismissal must not deliver a package, mutate state or start the action.
    sleep 2
    sha256sum -c "$HOME/native-dismiss.sha256"
    sha256sum -c "$HOME/native-history.sha256"
    test ! -e "$queue"
    busctl --user --json=short call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus NameHasOwner s "$app_id" |
        python3 -c 'import json,sys; sys.exit(json.load(sys.stdin)["data"] != [False])'
    echo "Real GNOME notification dismissal preserved registry, background state and installed files"
    read_action_token() {
        python3 - "$background" "$local_update" <<'PY'
import json, sys
data = json.load(open(sys.argv[1]))
assert len(data["actions"]) == 1 and data["actions"][0]["uuid"] == sys.argv[2]
print(data["actions"][0]["token"])
PY
    }
    action_token="$(read_action_token)"
    # A genuine registry-lock refusal after successful candidate discovery
    # must invalidate this action and make a fresh offer due after backoff.
    sha256sum "$registry" > "$HOME/native-action-busy.sha256"
    exec 9>"$XDG_STATE_HOME/extstream/state.lock"
    flock -n 9
    if live_extstream notification-update "$action_token" > "$HOME/native-action-busy.log" 2>&1; then
        echo "Unexpected notification delivery under a busy registry"
        exit 1
    fi
    flock -u 9
    exec 9>&-
    grep -F 'Source registry is busy' "$HOME/native-action-busy.log"
    sha256sum -c "$HOME/native-action-busy.sha256"
    sha256sum -c "$HOME/native-history.sha256"
    test ! -e "$queue"
    python3 - "$background" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    state = json.load(f)
assert not state.get("actions")
assert not state["notified"]
assert state["retry_at"] > state["retry_from"]
# Advance only the disposable scheduler clock, not production deadlines.
state["retry_from"] = state["retry_at"] = 0
with open(sys.argv[1], "w") as f:
    json.dump(state, f)
PY
    busy_token="$action_token"
    live_extstream background-check
    action_token="$(read_action_token)"
    test "$action_token" != "$busy_token"
    if live_extstream notification-update "$busy_token"; then
        echo "Unexpected replay after a transient action failure"
        exit 1
    fi
    test ! -e "$queue"
    echo "Transient action failure re-offered a fresh exact candidate; old token refused"
    # Test-only scoped read credential for the actual installed GJS handler.
    # Do not put the credential into the compositor, manager environment,
    # notification target, service descriptor or diagnostic output.
    cat > "$HOME/extstream-action-ci" <<'SH'
#!/bin/bash
set -euo pipefail
umask 077
# Record the activated child independently of the bus broker's stdio.
# Do not print action arguments, tokens or the full environment.
exec > "$HOME/native-action.log" 2>&1
echo 'Notification action child started'
for key in HOME XDG_DATA_HOME XDG_STATE_HOME XDG_DATA_DIRS XDG_RUNTIME_DIR; do
    printf '%s=%s\n' "$key" "${!key-<unset>}"
done
export EXTSTREAM_GITHUB_TOKEN="$(cat "$HOME/.extstream-ci-token")"
exec "$HOME/extstream" "$@"
SH
    chmod 0700 "$HOME/extstream-action-ci"
    # Preserve the exact Exec argument already registered with D-Bus.
    # No service descriptor rewrite or activation-cache refresh is needed.
    ln -sfn "$HOME/extstream-action-ci" "$action_bin/extstream"
    cmp "$HOME/native-action-service.original" "$service_descriptor"

    # First isolate the GJS action and child launch from D-Bus auto-activation.
    # The real installed handler owns the normal user-bus application name.
    # A syntactically valid but unknown token must reach the unmodified CLI,
    # fail closed without network or mutation, and release the application.
    probe_token="sha256:$(printf '%064d' 0)"
    test "$probe_token" != "$action_token"
    sha256sum "$registry" "$background" > "$HOME/native-probe.sha256"
    /usr/bin/timeout --kill-after=2s 30s /usr/bin/gjs \
        "$XDG_DATA_HOME/extstream-notifications/handler.js" "$action_bin/extstream" \
        > "$HOME/native-gjs-probe.log" 2>&1 &
    probe_pid=$!
    ready=false
    for ((attempt=0; attempt<10; attempt++)); do
        if busctl --user --json=short call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus NameHasOwner s "$app_id" |
            python3 -c 'import json,sys; sys.exit(json.load(sys.stdin)["data"] != [True])'; then
            ready=true
            break
        fi
        kill -0 "$probe_pid" 2>/dev/null || break
        sleep 0.2
    done
    if [[ "$ready" != true ]]; then
        cat "$HOME/native-gjs-probe.log"
        wait "$probe_pid" || true
        exit 1
    fi
    probe_status=0
    gdbus call --session --timeout=10 --dest "$app_id" --object-path /io/github/Vyachean/Extstream \
        --method org.freedesktop.Application.ActivateAction update "[<'$probe_token'>]" "{}" || probe_status=$?
    wait "$probe_pid" || probe_status=$?
    cat "$HOME/native-gjs-probe.log"
    if [[ -f "$HOME/native-action.log" ]]; then
        cat "$HOME/native-action.log"
    fi
    test "$probe_status" = 0
    grep -F 'Extstream: valid notification action received' "$HOME/native-gjs-probe.log"
    grep -F 'Extstream: notification update child started' "$HOME/native-gjs-probe.log"
    grep -F 'Notification action child started' "$HOME/native-action.log"
    grep -F 'Expired notification action' "$HOME/native-action.log"
    sha256sum -c "$HOME/native-probe.sha256"
    test ! -e "$queue"
    mv "$HOME/native-action.log" "$HOME/native-probe-child.log"
    busctl --user --json=short call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus NameHasOwner s "$app_id" |
        python3 -c 'import json,sys; sys.exit(json.load(sys.stdin)["data"] != [False])'
    echo "Direct handler probe refused unknown token and exited; testing real GNOME pointer activation"

    # Re-notify after the dismissed candidate and unknown-token probe. The
    # production checker generates a fresh action; no direct activation
    # call is made for the valid candidate.
    dismissed_token="$action_token"
    ln -sfn "$HOME/extstream" "$action_bin/extstream"
    # The unknown-token probe reports failure via a separate notification.
    # Remove that diagnostic result only, so the user-facing candidate is
    # not hidden in a stack of unrelated fixture messages.
    gdbus call --session --dest org.gtk.Notifications --object-path /org/gtk/Notifications \
        --method org.gtk.Notifications.RemoveNotification "$app_id" delivery-result
    live_extstream background-reset
    arm_ui update
    live_extstream background-check
    action_token="$(read_action_token)"
    test "$action_token" != "$dismissed_token"
    ln -sfn "$HOME/extstream-action-ci" "$action_bin/extstream"
    await_ui 'Update pointer click sent'
    ready=false
    for ((attempt=0; attempt<90; attempt++)); do
        if test -f "$queue/metadata.json" &&
            busctl --user --json=short call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus NameHasOwner s "$app_id" |
                python3 -c 'import json,sys; sys.exit(json.load(sys.stdin)["data"] != [False])'; then
            ready=true
            break
        fi
        sleep 1
    done
    if [[ -f "$HOME/native-action.log" ]]; then
        cat "$HOME/native-action.log"
    else
        echo "Notification action child did not create its diagnostic log"
    fi
    test "$ready" = true
    grep -F 'Notification action child started' "$HOME/native-action.log"
    ln -sfn "$HOME/extstream" "$action_bin/extstream"
    cmp "$HOME/native-action-service.original" "$service_descriptor"
    sha256sum -c "$HOME/native-history.sha256"
    python3 - "$registry" "$background" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
assert state["sources"][0]["release_tag"] == "v0.1.0"
assert len(state["deliveries"]) == 1
assert state["deliveries"][0]["target"]["release_tag"] != "v0.1.0"
assert not json.load(open(sys.argv[2])).get("actions")
PY
    if live_extstream notification-update "$action_token"; then
        echo "Unexpected replay of consumed notification action"
        exit 1
    fi
    pending_snapshot() {
        sha256sum "$registry" "$background"
        find "$queue" "$installed" -type f -print0 | sort -z | xargs -0 sha256sum
    }
    pending_snapshot > "$HOME/native-pending-before-update.sha256"
    live_extstream update "$local_update" --dry-run </dev/null > "$HOME/native-pending-update-preview.log" 2>&1
    grep -F 'queued' "$HOME/native-pending-update-preview.log"
    python3 - "$registry" "$local_update" "$HOME/native-pending-update-preview.log" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
record = next(item for item in state["deliveries"] if item["before"]["uuid"] == sys.argv[2])
assert record["target"]["release_tag"]
assert f'{sys.argv[2]}: "{record["target"]["release_tag"]}" queued for GNOME' in open(sys.argv[3]).read()
PY
    if grep -Ei 'continue\?|proceed\?|\[y/n\]' "$HOME/native-pending-update-preview.log"; then
        echo "Unexpected prompt while checking a pending delivery preview"
        exit 1
    fi
    pending_snapshot > "$HOME/native-pending-preview-after.sha256"
    cmp "$HOME/native-pending-before-update.sha256" "$HOME/native-pending-preview-after.sha256"
    live_extstream update "$local_update" </dev/null > "$HOME/native-pending-update.log" 2>&1
    grep -F 'queued' "$HOME/native-pending-update.log"
    python3 - "$registry" "$local_update" "$HOME/native-pending-update.log" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
record = next(item for item in state["deliveries"] if item["before"]["uuid"] == sys.argv[2])
assert f'{sys.argv[2]}: "{record["target"]["release_tag"]}" queued for GNOME' in open(sys.argv[3]).read()
PY
    if grep -Ei 'continue\?|proceed\?|\[y/n\]' "$HOME/native-pending-update.log"; then
        echo "Unexpected prompt while checking a pending delivery"
        exit 1
    fi
    pending_snapshot > "$HOME/native-pending-real-after.sha256"
    cmp "$HOME/native-pending-before-update.sha256" "$HOME/native-pending-real-after.sha256"
    # Repeat URL installation while the verified update is already queued
    # and the timer is paused. Offer scheduling without another delivery.
    sha256sum "$registry" > "$HOME/native-pending-repeat.sha256"
    find "$queue" -type f -print0 | sort -z | xargs -0 sha256sum >> "$HOME/native-pending-repeat.sha256"
    live_extstream install "$url" --dry-run </dev/null > "$HOME/native-pending-preview.log" 2>&1
    grep -F 'queued for GNOME' "$HOME/native-pending-preview.log"
    if grep -F 'Enable or resume scheduled updates?' "$HOME/native-pending-preview.log"; then
        echo "Unexpected scheduling prompt in pending install preview"
        exit 1
    fi
    printf 'n\n' | live_extstream install "$url" > "$HOME/native-pending-repeat.log" 2>&1
    grep -F 'queued for GNOME' "$HOME/native-pending-repeat.log"
    grep -F 'Enable or resume scheduled updates?' "$HOME/native-pending-repeat.log"
    grep -F 'Scheduling unchanged' "$HOME/native-pending-repeat.log"
    test "$(systemctl --user is-enabled extstream-check.timer || true)" = disabled
    test "$(systemctl --user is-active extstream-check.timer || true)" = inactive
    sha256sum -c "$HOME/native-pending-repeat.sha256"
    sha256sum -c "$HOME/native-history.sha256"
    echo "Real GNOME Update pointer click delivered exact release; replay refused"
    mv "$queue" "$HOME/native-notify-delivered"

    # Model a nonzero child exit after successful durable delivery, without
    # injecting faults into production code. The real handler must not claim
    # the already queued update was not delivered.
    cp "$HOME/native-historical-registry.json" "$registry"
    live_extstream background-reset
    live_extstream background-check
    action_token="$(read_action_token)"
    gdbus call --session --dest org.gtk.Notifications --object-path /org/gtk/Notifications \
        --method org.gtk.Notifications.RemoveNotification "$app_id" delivery-result
    cat > "$HOME/extstream-uncertain-ci" <<'SH'
#!/bin/bash
set -euo pipefail
umask 077
export EXTSTREAM_GITHUB_TOKEN="$(cat "$HOME/.extstream-ci-token")"
"$HOME/extstream" "$@"
echo 'Simulated failure after successful delivery' > "$HOME/native-uncertain-child"
exit 1
SH
    chmod 0700 "$HOME/extstream-uncertain-ci"
    ln -sfn "$HOME/extstream-uncertain-ci" "$action_bin/extstream"
    arm_ui uncertain-result
    gdbus call --session --timeout=10 --dest "$app_id" --object-path /io/github/Vyachean/Extstream \
        --method org.freedesktop.Application.ActivateAction update "[<'$action_token'>]" "{}"
    await_ui 'Uncertain delivery notification correctly reported'
    test -f "$HOME/native-uncertain-child"
    diff -r "$HOME/native-notify-delivered" "$queue"
    sha256sum -c "$HOME/native-history.sha256"
    python3 - "$registry" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
assert len(state["deliveries"]) == 1
assert state["sources"][0]["release_tag"] == "v0.1.0"
PY
    # Wait for the on-demand application to release its name before
    # resetting the fixture, exactly as for the ordinary pointer test.
    ready=false
    for ((attempt=0; attempt<15; attempt++)); do
        if busctl --user --json=short call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus NameHasOwner s "$app_id" |
            python3 -c 'import json,sys; sys.exit(json.load(sys.stdin)["data"] != [False])'; then
            ready=true
            break
        fi
        sleep 1
    done
    test "$ready" = true
    ln -sfn "$HOME/extstream" "$action_bin/extstream"
    mv "$queue" "$HOME/native-uncertain-delivered"
    rm "$HOME/extstream-uncertain-ci" "$HOME/native-ui-enabled" "$HOME/native-ui-result"
    test ! -e "$HOME/native-ui-go"

    # Reset only the disposable registry to the same verified old baseline.
    # The timer, generated unit and production CLI now exercise auto mode.
    cp "$HOME/native-historical-registry.json" "$registry"
    live_extstream background-reset
    printf 'y\n' | live_extstream mode "$local_update" auto
    units="$XDG_CONFIG_HOME/systemd/user"
    mkdir "$units/extstream-check.service.d" "$units/extstream-check.timer.d"
    printf 'EXTSTREAM_GITHUB_TOKEN=%s\n' "$(cat "$HOME/.extstream-ci-token")" > "$HOME/native-auto-credential"
    chmod 0600 "$HOME/native-auto-credential"
    cat > "$units/extstream-check.service.d/ci.conf" <<UNIT
[Service]
EnvironmentFile=$HOME/native-auto-credential
Environment=PATH=/usr/bin:/bin
StandardOutput=append:$HOME/native-auto.log
StandardError=append:$HOME/native-auto.log
UNIT
    cat > "$units/extstream-check.timer.d/ci.conf" <<'UNIT'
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
    for ((attempt=0; attempt<90; attempt++)); do
        if test -f "$queue/metadata.json" &&
            test "$(systemctl --user show extstream-check.service -p ActiveState --value)" = inactive; then
            ready=true
            break
        fi
        sleep 1
    done
    systemctl --user stop extstream-check.timer
    cat "$HOME/native-auto.log"
    if grep -F 'Existing update integration not migrated' "$HOME/native-auto.log"; then
        echo "Unexpected setup conflict under systemd user-manager PATH"
        exit 1
    fi
    test "$ready" = true
    test "$(systemctl --user show extstream-check.service -p Result --value)" = success
    sha256sum -c "$HOME/native-history.sha256"
    python3 - "$registry" "$background" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
assert state["sources"][0]["release_tag"] == "v0.1.0"
assert len(state["deliveries"]) == 1
assert state["deliveries"][0]["target"]["release_tag"] != "v0.1.0"
assert not json.load(open(sys.argv[2])).get("actions")
PY
    diff -r "$HOME/native-notify-delivered" "$queue"
    echo "Timer automatically delivered same verified package without notification approval"

    # Pending state blocks new automatic grants and source removal, while
    # revoking auto remains allowed and must preserve the exact delivery.
    live_extstream source-action "$local_update" auto --preview-json > "$HOME/native-pending-auto-preview.json"
    python3 - "$HOME/native-pending-auto-preview.json" <<'PY'
import json, sys
view = json.load(open(sys.argv[1]))
assert view["pending"] is True
assert "pending delivery blocks automatic mode" in view["restrictions"]
PY
    live_extstream source-action "$local_update" remove --preview-json > "$HOME/native-pending-remove-preview.json"
    python3 - "$HOME/native-pending-remove-preview.json" <<'PY'
import json, sys
view = json.load(open(sys.argv[1]))
assert view["pending"] is True
assert "pending delivery blocks source removal" in view["restrictions"]
PY
    pending_snapshot > "$HOME/native-source-pending-before.sha256"
    for action in auto remove; do
        if live_extstream source-action "$local_update" "$action" --apply-json < "$HOME/native-pending-$action-preview.json" > "$HOME/native-pending-$action.out" 2> "$HOME/native-pending-$action.err"; then
            echo "Unexpected pending source-action $action"
            exit 1
        fi
        test ! -s "$HOME/native-pending-$action.out"
    done
    grep -F 'Pending delivery prevents automatic updates' "$HOME/native-pending-auto.err"
    grep -F 'Pending delivery or recorded previous tree prevents source removal' "$HOME/native-pending-remove.err"
    pending_snapshot > "$HOME/native-source-pending-after-refusals.sha256"
    cmp "$HOME/native-source-pending-before.sha256" "$HOME/native-source-pending-after-refusals.sha256"
    cp "$registry" "$HOME/native-source-pending-before-revoke.json"
    cp "$background" "$HOME/native-source-pending-background-before-revoke.json"
    find "$queue" -type f -print0 | sort -z | xargs -0 sha256sum > "$HOME/native-source-pending-queue-before-revoke.sha256"
    live_extstream source-action "$local_update" notify --preview-json > "$HOME/native-pending-notify-preview.json"
    python3 - "$HOME/native-pending-notify-preview.json" <<'PY'
import json, sys
assert json.load(open(sys.argv[1]))["current_mode"] == "auto"
PY
    live_extstream source-action "$local_update" notify --apply-json < "$HOME/native-pending-notify-preview.json" > "$HOME/native-pending-notify-result.json"
    python3 - "$HOME/native-pending-notify-result.json" "$local_update" <<'PY'
import json, sys
assert json.load(open(sys.argv[1])) == {"format":"extstream-companion-source-action-result", "version":1,
                                       "uuid":sys.argv[2], "action":"notify"}
PY
    find "$queue" -type f -print0 | sort -z | xargs -0 sha256sum > "$HOME/native-source-pending-queue-after-revoke.sha256"
    cmp "$HOME/native-source-pending-queue-before-revoke.sha256" "$HOME/native-source-pending-queue-after-revoke.sha256"
    python3 - "$HOME/native-source-pending-background-before-revoke.json" "$background" "$local_update" <<'PY'
import json, sys
before, after = (json.load(open(path)) for path in sys.argv[1:3])
uuid = sys.argv[3]
expected = before.copy()
for collection in ("actions", "notified", "checked"):
    if collection in expected:
        expected[collection] = [entry for entry in expected[collection]
                                if entry.get("uuid") != uuid]
assert after == expected
PY
    python3 - "$HOME/native-source-pending-before-revoke.json" "$registry" "$local_update" <<'PY'
import json, sys
before, after = (json.load(open(path)) for path in sys.argv[1:3])
uuid = sys.argv[3]
old = next(d for d in before["deliveries"] if d["before"]["uuid"] == uuid)
new = next(d for d in after["deliveries"] if d["before"]["uuid"] == uuid)
assert old == new
assert uuid not in after.get("automatic", [])
assert ("auto" if uuid in after.get("automatic", []) else "notify") == "notify"
PY
    cp "$registry" "$HOME/native-source-pending-after-revoke.json"
    if live_extstream source-action "$local_update" notify --apply-json < "$HOME/native-pending-notify-preview.json" > "$HOME/native-pending-notify-stale.out" 2> "$HOME/native-pending-notify-stale.err"; then
        echo "Unexpected replay of stale auto-mode notify preview"
        exit 1
    fi
    test ! -s "$HOME/native-pending-notify-stale.out"
    cmp "$registry" "$HOME/native-source-pending-after-revoke.json"
    python3 - "$registry" "$local_update" <<'PY'
import json, sys
state=json.load(open(sys.argv[1])); uuid=sys.argv[2]
assert uuid not in state.get("automatic", [])
assert ("auto" if uuid in state.get("automatic", []) else "notify") == "notify"
PY

    # Replay reviewed pending→absent and absent→pending requests. Each stale
    # apply must have empty stdout and leave the deliberately seeded state
    # byte-for-byte unchanged.
    cp "$registry" "$HOME/native-source-pending-registry.json"
    live_extstream source-action "$local_update" notify --preview-json > "$HOME/native-source-reviewed-pending.json"
    mv "$queue" "$HOME/native-source-pending-queue"
    python3 - "$registry" <<'PY'
import json, sys
path=sys.argv[1]; state=json.load(open(path)); state["deliveries"]=[]
with open(path,"w") as f: json.dump(state,f)
PY
    cp "$registry" "$HOME/native-source-absent-registry.json"
    live_extstream source-action "$local_update" notify --preview-json > "$HOME/native-source-reviewed-absent.json"
    cp "$HOME/native-source-pending-registry.json" "$registry"
    mv "$HOME/native-source-pending-queue" "$queue"
    cp "$registry" "$HOME/native-source-pending-seeded.json"
    find "$queue" "$installed" -type f -print0 | sort -z | xargs -0 sha256sum > "$HOME/native-source-pending-files.sha256"
    sha256sum "$background" > "$HOME/native-source-absent-to-pending-background.sha256"
    if live_extstream source-action "$local_update" notify --apply-json < "$HOME/native-source-reviewed-absent.json" > "$HOME/native-source-absent-stale.out" 2> "$HOME/native-source-absent-stale.err"; then
        echo "Unexpected stale absent-to-pending source-action apply"
        exit 1
    fi
    test ! -s "$HOME/native-source-absent-stale.out"
    cmp "$registry" "$HOME/native-source-pending-seeded.json"
    sha256sum -c "$HOME/native-source-absent-to-pending-background.sha256"
    find "$queue" "$installed" -type f -print0 | sort -z | xargs -0 sha256sum > "$HOME/native-source-pending-files-after.sha256"
    cmp "$HOME/native-source-pending-files.sha256" "$HOME/native-source-pending-files-after.sha256"
    cp "$HOME/native-source-pending-registry.json" "$registry"

    # Make the actual state absent, then replay the request reviewed while it
    # was pending. Compare the seeded absent registry and remaining files.
    mv "$queue" "$HOME/native-source-pending-queue"
    cp "$HOME/native-source-absent-registry.json" "$registry"
    cp "$registry" "$HOME/native-source-absent-seeded.json"
    sha256sum "$background" > "$HOME/native-source-absent-background.sha256"
    find "$installed" -type f -print0 | sort -z | xargs -0 sha256sum > "$HOME/native-source-absent-files-before.sha256"
    if live_extstream source-action "$local_update" notify --apply-json < "$HOME/native-source-reviewed-pending.json" > "$HOME/native-source-pending-stale.out" 2> "$HOME/native-source-pending-stale.err"; then
        echo "Unexpected stale pending-to-absent source-action apply"
        exit 1
    fi
    test ! -s "$HOME/native-source-pending-stale.out"
    cmp "$registry" "$HOME/native-source-absent-seeded.json"
    sha256sum -c "$HOME/native-source-absent-background.sha256"
    find "$installed" -type f -print0 | sort -z | xargs -0 sha256sum > "$HOME/native-source-absent-files-after.sha256"
    cmp "$HOME/native-source-absent-files-before.sha256" "$HOME/native-source-absent-files-after.sha256"
    mv "$HOME/native-source-pending-queue" "$queue"
    cp "$HOME/native-source-pending-registry.json" "$registry"
    echo "Pending restrictions, allowed revoke, and both stale delivery-state replays passed"
    mv "$queue" "$HOME/native-auto-delivered"

    # Restore the verified baseline in notify mode. Explicit manual update
    # must deliver the same package without reading stdin or granting auto.
    cp "$HOME/native-historical-registry.json" "$registry"
    live_extstream background-reset
    sha256sum "$registry" > "$HOME/native-manual-registry.sha256"
    live_extstream update "$local_update" --dry-run </dev/null
    sha256sum -c "$HOME/native-manual-registry.sha256"
    test ! -e "$queue"
    live_extstream update </dev/null
    sha256sum -c "$HOME/native-history.sha256"
    diff -r "$HOME/native-notify-delivered" "$queue"
    python3 - "$registry" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
assert state["sources"][0]["release_tag"] == "v0.1.0"
assert len(state["deliveries"]) == 1
assert state["deliveries"][0]["target"]["release_tag"] != "v0.1.0"
assert not state.get("automatic")
PY
    echo "Manual trusted update delivered identical package without stdin or auto permission"
    mv "$queue" "$HOME/native-manual-delivered"

    # Simulate an explicitly adopted local baseline in the disposable registry.
    # Keep its exact local fingerprint, but remove release provenance.
    cp "$HOME/native-historical-registry.json" "$registry"
    python3 - "$registry" <<'PY'
import json, sys
path = sys.argv[1]
with open(path) as f:
    state = json.load(f)
state["sources"][0]["installed"]["asset"] = None
with open(path, "w") as f:
    json.dump(state, f)
PY
    sha256sum "$registry" > "$HOME/native-adopted-registry.sha256"
    printf 'n\n' | live_extstream update "$local_update" > "$HOME/native-adopted-update.log"
    grep -F 'Cancelled; no files or tracking state changed.' "$HOME/native-adopted-update.log"
    sha256sum -c "$HOME/native-adopted-registry.sha256"
    sha256sum -c "$HOME/native-history.sha256"
    test ! -e "$queue"
    echo "Manual unverified baseline still requires consent"

    # Re-trust is deliberately exceptional. Use the real public repository,
    # but a synthetic historical release ID in this disposable local registry.
    # No upstream release is created, modified or deleted.
    cp "$HOME/native-historical-registry.json" "$registry"
    live_extstream background-reset
    sha256sum "$registry" > "$HOME/native-retrust-present.sha256"
    if live_extstream retrust "$local_update" --dry-run > "$HOME/native-retrust-present.log" 2>&1; then
        echo "Unexpected re-trust with an available historical asset"
        exit 1
    fi
    grep -F 'Historical asset still present or replaced' "$HOME/native-retrust-present.log"
    sha256sum -c "$HOME/native-retrust-present.sha256"
    python3 - "$registry" <<'PY'
import json, sys
path = sys.argv[1]
with open(path) as f:
    state = json.load(f)
source = state["sources"][0]
# Far outside the observed release ID range; valid JSON integer/u64.
source["accepted_asset"]["release_id"] = 9007199254740991
source["installed"]["asset"] = dict(source["accepted_asset"])
state["automatic"] = [source["uuid"]]
with open(path, "w") as f:
    json.dump(state, f)
PY
    cp "$registry" "$HOME/native-retrust-before.json"
    sha256sum "$registry" > "$HOME/native-retrust-before.sha256"
    # The scoped Actions token can legitimately return 403 instead of 404
    # for a nonexistent historical release in another public repository.
    # Exercise real authenticated refusal in both cases. The deterministic
    # scripted HTTP tests in github.rs independently require the exact 404
    # review/recheck path and prove that forbidden/quota/repository errors
    # are not absence evidence. Never spend a shared anonymous IP quota.
    if live_extstream update "$local_update" </dev/null > "$HOME/native-retrust-old-update.log" 2>&1; then
        echo "Unexpected ordinary update with unavailable historical release"
        exit 1
    fi
    cat "$HOME/native-retrust-old-update.log"
    grep -E 'GitHub resource not found or not public|GitHub request forbidden' "$HOME/native-retrust-old-update.log"
    sha256sum -c "$HOME/native-retrust-before.sha256"
    if grep -Fq 'GitHub resource not found or not public' "$HOME/native-retrust-old-update.log"; then
    live_extstream retrust "$local_update" --dry-run > "$HOME/native-retrust-preview.log"
    grep -F 'Historical pin unavailable: ReleaseUnavailable' "$HOME/native-retrust-preview.log"
    sha256sum -c "$HOME/native-retrust-before.sha256"
    printf 'n\n' | live_extstream retrust "$local_update" > "$HOME/native-retrust-cancel.log"
    grep -F 'Cancelled; source unchanged.' "$HOME/native-retrust-cancel.log"
    sha256sum -c "$HOME/native-retrust-before.sha256"
    printf 'y\n' | live_extstream retrust "$local_update"
    python3 - "$HOME/native-retrust-before.json" "$registry" <<'PY'
import json, sys
before, after = (json.load(open(path)) for path in sys.argv[1:])
old, new = before["sources"][0], after["sources"][0]
for key in ["uuid", "repository", "asset_name", "installed", "previous"]:
    assert old.get(key) == new.get(key), key
assert old["accepted_asset"] != new["accepted_asset"]
assert old["release_tag"] != new["release_tag"]
assert not after.get("automatic")
assert not after.get("deliveries")
PY
    sha256sum -c "$HOME/native-history.sha256"
    test ! -e "$queue"
    sha256sum "$registry" > "$HOME/native-retrust-after.sha256"
    printf 'n\n' | live_extstream update "$local_update" > "$HOME/native-retrust-update.log"
    grep -F 'Cancelled; no files or tracking state changed.' "$HOME/native-retrust-update.log"
    sha256sum -c "$HOME/native-retrust-after.sha256"
    test ! -e "$queue"
    echo "Authenticated missing-release response: re-trust preview, refusal, cancellation and explicit pin-only approval passed"
    else
        # A forbidden response is never sufficient evidence to re-trust.
        if live_extstream retrust "$local_update" --dry-run > "$HOME/native-retrust-forbidden.log" 2>&1; then
            echo "Unexpected re-trust after forbidden historical release lookup"
            exit 1
        fi
        cat "$HOME/native-retrust-forbidden.log"
        grep -F 'GitHub request forbidden' "$HOME/native-retrust-forbidden.log"
        sha256sum -c "$HOME/native-retrust-before.sha256"
        sha256sum -c "$HOME/native-history.sha256"
        test ! -e "$queue"
        echo "Authenticated forbidden historical lookup: re-trust refused; scripted tests cover verified 404 review and approval checks"
    fi
    mv "$installed" "$HOME/native-historical-preserved"
    mv "$HOME/native-latest-saved" "$installed"
    cp "$HOME/native-original-registry.json" "$registry"
    live_extstream background-reset
    rm "$HOME/native-auto-credential" "$units/extstream-check.service.d/ci.conf" \
        "$units/extstream-check.timer.d/ci.conf" "$HOME/extstream-action-ci"
    rmdir "$units/extstream-check.service.d" "$units/extstream-check.timer.d"
    rm "$XDG_CONFIG_HOME/systemd/user/extstream-check.service" "$XDG_CONFIG_HOME/systemd/user/extstream-check.timer" \
        "$XDG_DATA_HOME/applications/$app_id.desktop" "$XDG_DATA_HOME/dbus-1/services/$app_id.service" \
        "$XDG_DATA_HOME/extstream-notifications/handler.js"
    systemctl --user daemon-reload
    gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
        --method org.freedesktop.DBus.ReloadConfig
