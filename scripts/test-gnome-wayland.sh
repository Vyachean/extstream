#!/usr/bin/env bash
# CI only. Run a real compositor on its own bus and private XDG directories.
# No writes to the runner's real GNOME settings or extension directories.
set -euo pipefail
binary="$(realpath "$1")"
logs="${RUNNER_TEMP:?CI runner required}/extstream-gnome-logs"
mkdir -p "$logs"
root="$(mktemp -d "$HOME/.extstream-gnome-ci.XXXXXX")"
# Session services may still be closing their private caches after the bus
# exits. Do not turn cleanup races into a successful functional test failure.
trap 'status=$?; rm -rf -- "$root" || echo "Private CI cache cleanup deferred"; exit "$status"' EXIT
export HOME="$root/home"
export XDG_DATA_HOME="$HOME/.local/share"
export XDG_CONFIG_HOME="$HOME/.config"
export XDG_STATE_HOME="$HOME/.local/state"
export XDG_CACHE_HOME="$HOME/.cache"
export XDG_RUNTIME_DIR="$root/run"
export XDG_DATA_DIRS=/usr/local/share:/usr/share
export XDG_SESSION_TYPE=wayland
export GNOME_SHELL_SESSION_MODE=user
export LIBGL_ALWAYS_SOFTWARE=1
export GDK_BACKEND=wayland
export WAYLAND_DISPLAY=extstream-ci
unset DISPLAY DBUS_SESSION_BUS_ADDRESS
mkdir -p "$HOME" "$XDG_DATA_HOME" "$XDG_CONFIG_HOME" "$XDG_STATE_HOME" "$XDG_CACHE_HOME" "$XDG_RUNTIME_DIR"
chmod 700 "$XDG_RUNTIME_DIR"
uuid=extstream-test@example.org
major="$(gnome-shell --version | awk '{print $3}' | cut -d. -f1)"
[[ "$major" =~ ^[0-9]+$ ]]
(( major >= 45 ))
gnome-shell --version | tee "$logs/version.txt"
findmnt -T "$XDG_DATA_HOME" -no FSTYPE | tee "$logs/filesystem.txt"
fixture="$XDG_DATA_HOME/gnome-shell/extensions/$uuid"
mkdir -p "$fixture"
printf '{"uuid":"%s","name":"Extstream CI fixture","description":"Local test only","shell-version":["%s"],"version":1}\n' "$uuid" "$major" > "$fixture/metadata.json"
cat > "$fixture/extension.js" <<'JS'
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
export default class Fixture extends Extension {
    enable() {}
    disable() {}
}
JS
cat > "$fixture/prefs.js" <<'JS'
import Adw from 'gi://Adw';
import GLib from 'gi://GLib';
import {ExtensionPreferences} from 'resource:///org/gnome/Shell/Extensions/js/extensions/prefs.js';
export default class FixturePreferences extends ExtensionPreferences {
    fillPreferencesWindow(window) {
        window.add(new Adw.PreferencesPage({title: 'Extstream CI'}));
        GLib.file_set_contents(GLib.build_filenamev([GLib.get_user_config_dir(), 'extstream-prefs-opened']), 'opened');
    }
}
JS
export binary logs uuid
dbus-run-session -- bash -euo pipefail <<'SESSION'
gsettings set org.gnome.shell disable-user-extensions false
gsettings set org.gnome.shell enabled-extensions "['$uuid']"
before="$(gsettings get org.gnome.shell enabled-extensions)"
printf '%s\n' "$before" > "$logs/enabled-before.txt"
dbus-update-activation-environment HOME XDG_DATA_HOME XDG_CONFIG_HOME XDG_STATE_HOME XDG_CACHE_HOME XDG_RUNTIME_DIR XDG_DATA_DIRS XDG_SESSION_TYPE WAYLAND_DISPLAY GDK_BACKEND
gnome-shell --wayland --headless --virtual-monitor 1024x768 --wayland-display="$WAYLAND_DISPLAY" > "$logs/shell.log" 2>&1 &
shell_pid=$!
cleanup() {
    kill "$shell_pid" 2>/dev/null || true
    wait "$shell_pid" 2>/dev/null || true
}
trap 'status=$?; cleanup; if ((status != 0)); then cat "$logs/shell.log"; fi; exit "$status"' EXIT
# Require the real Shell bus interface and an activated extension.
ready=false
for ((attempt=0; attempt<60; attempt++)); do
    kill -0 "$shell_pid"
    if busctl --user --timeout=2s --auto-start=no --json=short call org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$uuid" 2>/dev/null |
       python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["uuid"]["data"] == sys.argv[1] and d["state"]["data"] == 1' "$uuid" 2>/dev/null; then
        ready=true
        break
    fi
    sleep 1
done
test "$ready" = true
# Initial GetExtensionInfo can succeed before all Shell bus methods are
# responsive under software rendering. Require a complete active observation.
ready=false
for ((attempt=0; attempt<12; attempt++)); do
    "$binary" doctor "$uuid" > "$logs/active.txt" 2>&1 || true
    if grep -qF 'Shell state: active' "$logs/active.txt"; then
        ready=true
        break
    fi
    kill -0 "$shell_pid"
    sleep 2
done
cat "$logs/active.txt"
test "$ready" = true
grep -F 'Shell/preferences bus services present: true' "$logs/active.txt"
grep -F 'Shell/GJS processes present: true' "$logs/active.txt"
grep -F 'Shell state: active' "$logs/active.txt"
grep -F 'Offline session candidate: false' "$logs/active.txt"
for operation in install update rollback; do
    if "$binary" "$operation" "$uuid" > "$logs/refused-$operation.txt" 2>&1; then
        echo "Unexpected write authorization in graphical test"
        exit 1
    fi
    grep -F 'Use the normal host user and system buses' "$logs/refused-$operation.txt"
done
test ! -e "$XDG_STATE_HOME/extstream"
test "$before" = "$(gsettings get org.gnome.shell enabled-extensions)"
# Open real extension preferences on the isolated Wayland compositor.
gnome-extensions prefs "$uuid"
ready=false
for ((attempt=0; attempt<30; attempt++)); do
    if test -f "$XDG_CONFIG_HOME/extstream-prefs-opened" &&
       busctl --user --json=short call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus NameHasOwner s org.gnome.Shell.Extensions |
       python3 -c 'import json,sys; assert json.load(sys.stdin)["data"] == [True]'; then
        ready=true
        break
    fi
    sleep 1
done
test "$ready" = true
"$binary" doctor "$uuid" > "$logs/preferences.txt" 2>&1 || true
grep -F 'Offline session candidate: false' "$logs/preferences.txt"
grep -Fx 'opened' "$XDG_CONFIG_HOME/extstream-prefs-opened"
test "$before" = "$(gsettings get org.gnome.shell enabled-extensions)"
# Shutdown is not a logind logout. This checks actual Shell disappearance only.
cleanup
"$binary" doctor "$uuid" > "$logs/stopped.txt" 2>&1 || true
grep -F 'Running GNOME Shell: unknown' "$logs/stopped.txt"
SESSION
# A Shell shutdown can close or disrupt the private session bus. Check the
# same persisted settings under a fresh bus, with the identical XDG config.
dbus-run-session -- gsettings get org.gnome.shell enabled-extensions > "$logs/enabled-after.txt"
cmp "$logs/enabled-before.txt" "$logs/enabled-after.txt"
echo 'Wayland diagnostics and settings preservation passed'
