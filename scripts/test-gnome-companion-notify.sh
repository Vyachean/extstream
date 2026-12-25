#!/usr/bin/env bash
# CI-only 5c phase in the PAM-registered Wayland fixture, run after the packaged phase. The installed
# canonical companion is enabled explicitly and is the only producer of native notifications: this script
# never calls the Shell notification API, installs a fake CLI or patches an installed file. A passive,
# test-only observer extension (not the companion) records the stock update notifications and the target's
# Shell state. The target is a harmless synthetic extension that is never enabled. This phase is not run locally.
set -Eeuo pipefail
umask 077
test "$(id -un)" = extstream-ci
test "$HOME" = /home/extstream-ci
phase="$1"
test "$phase" = notification
# Keep the transcript and failing command even when the service exits early.
exec > "$HOME/registered-$phase-test.log" 2>&1
shell_pid=""
watch_pid=""
shell_log="$HOME/notification-shell.log"
stop_shell() {
    if [[ -n "$shell_pid" ]]; then
        kill "$shell_pid" 2>/dev/null || true
        wait "$shell_pid" 2>/dev/null || true
        shell_pid=""
    fi
}
stop_watch() {
    if [[ -n "$watch_pid" ]]; then
        kill "$watch_pid" 2>/dev/null || true
        wait "$watch_pid" 2>/dev/null || true
        watch_pid=""
    fi
}
on_exit() {
    status=$?
    trap - EXIT
    stop_watch
    stop_shell
    if ((status != 0)); then
        printf 'Notification fixture failed: status=%s\n' "$status" >&2
        tail -n 200 "$shell_log" >&2 || true
        journalctl --user -b --since '-10 minutes' -n 160 --no-pager -o cat >&2 || true
    fi
    exit "$status"
}
trap on_exit EXIT
trap 'printf "Notification fixture command failed: line=%s command=%s\n" "$LINENO" "$BASH_COMMAND" >&2' ERR
loginctl show-session "${XDG_SESSION_ID:?}" -p Type -p Remote -p User
test "$(loginctl show-session "$XDG_SESSION_ID" -p Type --value)" = wayland
test "$(loginctl show-session "$XDG_SESSION_ID" -p Remote --value)" = no
export XDG_DATA_HOME="$HOME/.local/share"
export XDG_STATE_HOME="$HOME/.local/state"
export XDG_CONFIG_HOME="$HOME/.config"
export XDG_DATA_DIRS=/usr/share
test "${XDG_RUNTIME_DIR:?}" = "/run/user/$(id -u)"
export DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus"
unset DBUS_SYSTEM_BUS_ADDRESS DISPLAY
export GNOME_SHELL_SESSION_MODE=user LIBGL_ALWAYS_SOFTWARE=1 GDK_BACKEND=wayland
export WAYLAND_DISPLAY=extstream-notification
mkdir -p "$XDG_DATA_HOME" "$XDG_CONFIG_HOME"
dbus-update-activation-environment --systemd HOME XDG_DATA_HOME XDG_STATE_HOME XDG_DATA_DIRS XDG_CONFIG_HOME XDG_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS WAYLAND_DISPLAY XDG_SESSION_TYPE GDK_BACKEND

verify="$HOME/gnome-packaged-verify.py"
notify_verify="$HOME/gnome-notification-verify.py"
cargo_manifest=/var/tmp/extstream-ci/Cargo.toml
test -r "$verify" && test -r "$notify_verify"
test -x "$HOME/extstream" && test "$(realpath -e "$HOME/extstream")" = "$HOME/extstream"
test -x "$HOME/host-test"
( cd "$HOME" && sha256sum -c companion.zip.sha256 )
canonical_uuid=extstream@vyachean.github.io
target_uuid=extstream-notification-5c@example.org
observer_uuid=extstream-notification-observer-5c@example.org
extensions="$XDG_DATA_HOME/gnome-shell/extensions"
companion_dir="$extensions/$canonical_uuid"
companion_state="$XDG_DATA_HOME/extstream-companion-install"
target_dir="$extensions/$target_uuid"
observer_dir="$extensions/$observer_uuid"
registry_dir="$XDG_STATE_HOME/extstream"
registry="$registry_dir/state.json"
manifest="$HOME/packaged-notification-manifest.json"
publication="$HOME/packaged-notification-publish.json"
observer_result="$HOME/notification-observer.json"
work="$HOME/notification-work"

# Preconditions: the packaged phase left the canonical companion installed and not enabled, and the target
# and observer absent. The D1b synthetic pending delivery must already have been ingested (checked below).
test ! -e "$target_dir"
test ! -e "$XDG_DATA_HOME/gnome-shell/extension-updates/$target_uuid"
test ! -e "$observer_dir"
test -d "$companion_dir"
test -e "$companion_state/receipt.json"
if gsettings get org.gnome.shell enabled-extensions | grep -F -q "$canonical_uuid"; then
    echo "The canonical companion must be disabled after the packaged phase"
    exit 1
fi
rm -rf -- "$work"
mkdir -p "$work"

# Passive observer: a test-only extension that records Shell's notification list and the target's version and
# hasUpdate. It never calls notifyExtensionUpdate and never changes an extension or setting.
mkdir -p "$observer_dir"
printf '{"uuid":"%s","name":"Passive notification observer 5c","description":"CI-only observer","shell-version":["51"],"version":1}\n' "$observer_uuid" > "$observer_dir/metadata.json"
cat > "$observer_dir/extension.js" <<'JS'
import GLib from 'gi://GLib';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

const TARGET_UUID = 'extstream-notification-5c@example.org';

export default class NotificationObserver5c extends Extension {
    enable() {
        const result = GLib.get_home_dir() + '/notification-observer.json';
        const temporary = result + '.tmp';
        let sequence = 0;
        this._timer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 100, () => {
            const notifications = [...Main.messageTray._sources].flatMap(source => (source.notifications ?? []).map(notification => ({
                title: notification.title, body: notification.body,
                appId: source._app?.get_id() ?? null, appName: source.title ?? null,
            })));
            const extension = Main.extensionManager.lookup(TARGET_UUID);
            const value = {sequence: ++sequence, count: notifications.length, notifications,
                version: extension?.metadata?.version ?? null, hasUpdate: extension?.hasUpdate ?? null};
            GLib.file_set_contents(temporary, JSON.stringify(value) + '\n');
            GLib.rename(temporary, result);
            return GLib.SOURCE_CONTINUE;
        });
    }
    disable() {
        if (this._timer)
            GLib.Source.remove(this._timer);
        this._timer = 0;
    }
}
JS
chmod 0644 "$observer_dir/metadata.json" "$observer_dir/extension.js"

# The target's exact start is the ordinary next Shell startup: install v1 before the first Shell.
cp -- "$registry" "$work/registry-pre-seed.json"
"$HOME/host-test" --ignored --exact host_packaged_notification_seed --nocapture > "$HOME/packaged-notification-seed.log" 2>&1
grep -F 'Packaged notification target seeded without enabling it' "$HOME/packaged-notification-seed.log"
python3 -I "$notify_verify" seed-delta "$work/registry-pre-seed.json" "$registry" "$manifest"

gsettings get org.gnome.shell enabled-extensions > "$work/enabled-baseline.txt"
gsettings get org.gnome.shell disabled-extensions > "$work/disabled-baseline.txt"
gsettings get org.gnome.shell disable-user-extensions > "$work/disable-user-baseline.txt"

start_shell() {
    (umask 022; exec gnome-shell --wayland --headless --virtual-monitor 1024x768 --wayland-display="$WAYLAND_DISPLAY") >> "$shell_log" 2>&1 &
    shell_pid=$!
    local attempt
    for ((attempt=0; attempt<60; attempt++)); do
        kill -0 "$shell_pid"
        # Readiness: GNOME Shell reports the installed canonical companion (disabled) with its uuid.
        if shell_info "$canonical_uuid" > "$work/shell-info-ready.json" 2>/dev/null &&
            grep -F -q "$canonical_uuid" "$work/shell-info-ready.json"; then
            return 0
        fi
        sleep 2
    done
    echo "GNOME Shell did not expose the installed canonical companion" >&2
    return 1
}

shell_info() {
    busctl --user --timeout=3s --auto-start=no --json=short call org.gnome.Shell /org/gnome/Shell \
        org.gnome.Shell.Extensions GetExtensionInfo s "$1"
}

settings_snapshot() {
    gsettings get org.gnome.shell enabled-extensions
    gsettings get org.gnome.shell disabled-extensions
    gsettings get org.gnome.shell disable-user-extensions
}

timer_state() {
    systemctl --user show extstream-check.timer -p ActiveState -p UnitFileState
}

# Everything that must survive the notification sequence: canonical companion bytes and receipt, settings,
# the background timer and every source other than the target.
unrelated_snapshot() {
    python3 -I "$verify" snapshot "$companion_dir"
    python3 -I "$verify" snapshot "$companion_state"
    settings_snapshot
    timer_state
    "$HOME/extstream" sources --json | python3 -I "$verify" other-sources - "$target_uuid"
}

# Enable exactly the listed additions (+uuid) and removals (-uuid) on top of the recorded baseline.
set_enabled() {
    gsettings set org.gnome.shell enabled-extensions "$(python3 -I "$notify_verify" enabled-list "$work/enabled-baseline.txt" "$@")"
}

# Count of CLI invocations that read the registry, from the independent inotify watcher (see below).
opens() {
    cat "$work/opens-count"
}

# Observer state: `matching sequence has_update version`. Matching counts only the stock update notification.
observer_state() {
    python3 -I "$notify_verify" observer-count "$observer_result"
}

# True only when GNOME Shell reports the target at exactly this version and hasUpdate, and never enabled.
target_is() {
    shell_info "$target_uuid" > "$work/target-info-poll.json" 2>/dev/null &&
        python3 -I "$notify_verify" target-info "$work/target-info-poll.json" "$target_uuid" "$target_dir" "$1" "$2" > /dev/null 2>&1
}

start_watch() {
    python3 -I "$notify_verify" watch-opens "$registry_dir" "$work/opens-count" &
    watch_pid=$!
    local attempt
    for ((attempt=0; attempt<20; attempt++)); do
        if [[ -s "$work/opens-count" ]]; then
            return 0
        fi
        kill -0 "$watch_pid"
        sleep 0.5
    done
    echo "Registry open watcher did not start" >&2
    return 1
}

# First ordinary Shell startup: the target is recognized at v1 with no update and nothing pending.
start_shell
shell_info "$canonical_uuid" > "$work/shell-info-canonical-start.json"
python3 -I "$verify" info "$work/shell-info-canonical-start.json" "$canonical_uuid" "$companion_dir" "$cargo_manifest"
python3 -I "$verify" tree "$companion_dir" "$companion_state" "$HOME/extstream" "$HOME/companion.zip" "$cargo_manifest"
"$HOME/extstream" pending --json > "$work/pending-start.json"
python3 -I "$notify_verify" pending-none "$work/pending-start.json"
target_is 1 false
python3 -I "$notify_verify" target-info "$work/target-info-poll.json" "$target_uuid" "$target_dir" 1 false

# Baselines are taken before the observer is enabled, so the observer's own setting change is not part of
# the unrelated comparison. The companion stays disabled throughout the baseline.
unrelated_snapshot > "$work/unrelated-baseline.txt"
python3 -I "$verify" snapshot "$companion_dir" > "$work/companion-baseline.txt"
python3 -I "$verify" snapshot "$companion_state" > "$work/companion-state-baseline.txt"
python3 -I "$verify" snapshot "$target_dir" > "$work/target-baseline.txt"
cp -- "$registry" "$work/registry-baseline.json"
python3 -I "$verify" snapshot "$registry_dir" > "$work/registry-dir-baseline.txt"

start_watch
set_enabled "+$observer_uuid"
observer_ready=false
for ((attempt=0; attempt<30; attempt++)); do
    if [[ -s "$observer_result" ]]; then
        observer_ready=true
        break
    fi
    sleep 1
done
test "$observer_ready" = true
read -r baseline_matching baseline_sequence baseline_has_update baseline_version <<< "$(observer_state)"
test "$baseline_has_update" = 0
test "$baseline_version" = 1
echo "Notification baseline: matching=$baseline_matching sequence=$baseline_sequence target=v1 hasUpdate=False"

# Publish v2 while this Shell session is live. The companion is still disabled, so nothing can notify yet.
"$HOME/host-test" --ignored --exact host_packaged_notification_publish --nocapture > "$HOME/packaged-notification-publish.log" 2>&1
grep -F 'Packaged notification candidate published to the native queue' "$HOME/packaged-notification-publish.log"
python3 -I "$notify_verify" publish-delta "$work/registry-baseline.json" "$registry" "$publication"
"$HOME/extstream" pending --json > "$work/pending-published.json"
python3 -I "$verify" pending-entry "$work/pending-published.json" "$target_uuid" v2
"$HOME/extstream" sources --json > "$work/sources-published.json"
test "$(python3 -I "$verify" sources "$work/sources-published.json" "$target_uuid")" = \
    "mode=notify state=pending installed=v1 available=v2"
EXTSTREAM_NOTIFICATION_PHASE=published "$HOME/host-test" --ignored --exact host_packaged_notification_check --nocapture \
    > "$work/check-published.log" 2>&1
grep -F 'Packaged notification trees match the published phase' "$work/check-published.log"
python3 -I "$verify" snapshot "$registry_dir" > "$work/registry-dir-published.txt"
test "$(observer_state | cut -d ' ' -f 1)" = "$baseline_matching"
target_is 1 false
echo "Notification published: target=v1 installed, v2 pending, companion disabled"

# Explicit companion enable: its immediate poll must read the registry without waiting for the 60-second timer.
opens_before_enable=$(opens)
set_enabled "+$observer_uuid" "+$canonical_uuid"
immediate_poll=false
for ((attempt=0; attempt<15; attempt++)); do
    if (($(opens) > opens_before_enable)); then
        immediate_poll=true
        break
    fi
    sleep 1
done
test "$immediate_poll" = true
echo "Companion enabled: immediate registry read observed"

# Wait for the production companion's notification, bounded to several poll intervals.
notified=false
for ((attempt=0; attempt<150; attempt++)); do
    read -r matching _ has_update _ <<< "$(observer_state)"
    if ((matching > baseline_matching + 1)); then
        echo "Duplicate native update notification observed: matching=$matching" >&2
        exit 1
    fi
    if ((matching == baseline_matching + 1)) && ((has_update == 1)) && target_is 1 true; then
        notified=true
        break
    fi
    sleep 1
done
test "$notified" = true
read -r notified_matching notified_sequence _ _ <<< "$(observer_state)"
echo "Native notification observed once: matching=$notified_matching target=v1 hasUpdate=True"

# Stable window: at least two further 60-second poll intervals with the target already flagged. Count the
# companion's registry reads, the observer's own progress and the unchanged notification count.
stable_start=$(opens)
sleep 130
stable_end=$(opens)
if ((stable_end - stable_start < 2)); then
    echo "Companion poll evidence insufficient in stable window: reads=$((stable_end - stable_start))" >&2
    exit 1
fi
read -r stable_matching stable_sequence stable_has_update _ <<< "$(observer_state)"
test "$stable_matching" = "$((baseline_matching + 1))"
test "$stable_has_update" = 1
test "$stable_sequence" -gt "$notified_sequence"
target_is 1 true
python3 -I "$verify" snapshot "$registry_dir" | cmp - "$work/registry-dir-published.txt"
python3 -I "$verify" snapshot "$target_dir" | cmp - "$work/target-baseline.txt"
echo "Stable window: companion registry reads=$((stable_end - stable_start)); notification count unchanged"

# Explicit disable: no companion read may occur while disabled (after a short settling period).
set_enabled "+$observer_uuid"
sleep 5
disabled_start=$(opens)
sleep 70
test "$(opens)" = "$disabled_start"
read -r disabled_matching _ disabled_has_update _ <<< "$(observer_state)"
test "$disabled_matching" = "$((baseline_matching + 1))"
test "$disabled_has_update" = 1

# Explicit re-enable: an immediate read, then periodic reads; the existing hasUpdate suppresses any duplicate alert.
reenable_start=$(opens)
set_enabled "+$observer_uuid" "+$canonical_uuid"
reenable_read=false
for ((attempt=0; attempt<15; attempt++)); do
    if (($(opens) > reenable_start)); then
        reenable_read=true
        break
    fi
    sleep 1
done
test "$reenable_read" = true
sleep 120
if (($(opens) - reenable_start < 2)); then
    echo "Companion poll evidence insufficient after re-enable" >&2
    exit 1
fi
read -r final_matching _ final_has_update _ <<< "$(observer_state)"
test "$final_matching" = "$((baseline_matching + 1))"
test "$final_has_update" = 1
target_is 1 true
python3 -I "$verify" snapshot "$registry_dir" | cmp - "$work/registry-dir-published.txt"
python3 -I "$verify" snapshot "$target_dir" | cmp - "$work/target-baseline.txt"
echo "Disable and re-enable: no companion read while disabled; no duplicate native notification after re-enable"

# Restore the recorded settings before the ordinary restart: the companion and observer return to baseline.
set_enabled
gsettings set org.gnome.shell disabled-extensions "$(cat "$work/disabled-baseline.txt")"
gsettings set org.gnome.shell disable-user-extensions "$(cat "$work/disable-user-baseline.txt")"
gsettings get org.gnome.shell enabled-extensions | cmp - "$work/enabled-baseline.txt"
gsettings get org.gnome.shell disabled-extensions | cmp - "$work/disabled-baseline.txt"
gsettings get org.gnome.shell disable-user-extensions | cmp - "$work/disable-user-baseline.txt"
if gsettings get org.gnome.shell enabled-extensions | grep -F -q "$target_uuid"; then
    echo "The target was enabled during the phase" >&2
    exit 1
fi
stop_shell

# Ordinary next Shell startup applies the verified v2 candidate; the companion stays disabled.
start_shell
target_is 2 false
python3 -I "$notify_verify" target-info "$work/target-info-poll.json" "$target_uuid" "$target_dir" 2 false
EXTSTREAM_NOTIFICATION_PHASE=applied "$HOME/host-test" --ignored --exact host_packaged_notification_check --nocapture \
    > "$work/check-applied.log" 2>&1
grep -F 'Packaged notification trees match the applied phase' "$work/check-applied.log"
"$HOME/host-test" --ignored --exact host_packaged_notification_reconcile --nocapture > "$HOME/packaged-notification-reconcile.log" 2>&1
grep -F 'Packaged notification delivery reconciled to installed v2' "$HOME/packaged-notification-reconcile.log"
"$HOME/extstream" pending --json > "$work/pending-applied.json"
python3 -I "$notify_verify" pending-none "$work/pending-applied.json"
"$HOME/extstream" sources --json > "$work/sources-applied.json"
test "$(python3 -I "$verify" sources "$work/sources-applied.json" "$target_uuid")" = \
    "mode=notify state=installed installed=v2 available=None"
python3 -I "$verify" snapshot "$companion_dir" | cmp - "$work/companion-baseline.txt"
python3 -I "$verify" snapshot "$companion_state" | cmp - "$work/companion-state-baseline.txt"
python3 -I "$verify" tree "$companion_dir" "$companion_state" "$HOME/extstream" "$HOME/companion.zip" "$cargo_manifest"
unrelated_snapshot | cmp - "$work/unrelated-baseline.txt"
test ! -e "$XDG_DATA_HOME/gnome-shell/extension-updates/$target_uuid"
stop_watch
stop_shell
touch "$HOME/registered-$phase-passed"
echo "Packaged companion notification phase passed: companion=$canonical_uuid target=$target_uuid observer=$observer_uuid"
