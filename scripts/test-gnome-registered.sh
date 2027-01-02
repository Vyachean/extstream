#!/usr/bin/env bash
# CI-only headless Wayland session registered by real PAM/logind. This is
# not a GDM/seat test. The user, XDG paths and normal bus match the tty test.
set -Eeuo pipefail
umask 077
test "$(id -un)" = extstream-ci
test "$HOME" = /home/extstream-ci
phase="$1"
test "$phase" = before || test "$phase" = after || test "$phase" = again
# Journald can drop bursts of output; retain the complete fixture transcript
# and failing command even when the service exits before a success marker.
exec > "$HOME/registered-$phase-test.log" 2>&1
trap 'printf "Graphical fixture failed: status=%s file=%s line=%s command=%s\n" "$?" "${BASH_SOURCE[0]}" "$LINENO" "$BASH_COMMAND" >&2' ERR
loginctl show-session "${XDG_SESSION_ID:?}" -p Type -p Remote -p User
test "$(loginctl show-session "$XDG_SESSION_ID" -p Type --value)" = wayland
test "$(loginctl show-session "$XDG_SESSION_ID" -p Remote --value)" = no
export XDG_DATA_HOME="$HOME/.local/share"
export XDG_STATE_HOME="$HOME/.local/state"
export XDG_CONFIG_HOME="$HOME/.config"
export XDG_DATA_DIRS=/usr/share
# Keep the registered-source assertions bound to this fixture's registry;
# the VM runner may export a generic `registry` variable for other phases.
registry="$XDG_STATE_HOME/extstream/state.json"
test "${XDG_RUNTIME_DIR:?}" = "/run/user/$(id -u)"
export DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus"
unset DBUS_SYSTEM_BUS_ADDRESS DISPLAY
export GNOME_SHELL_SESSION_MODE=user LIBGL_ALWAYS_SOFTWARE=1 GDK_BACKEND=wayland
export WAYLAND_DISPLAY=extstream-registered
mkdir -p "$XDG_DATA_HOME" "$XDG_CONFIG_HOME"
# The headless PAM fixture has no regular GNOME session startup to import
# the desktop activation environment. Update both activation environments,
# explicitly excluding the GitHub credential. Keep production host checks.
dbus-update-activation-environment --systemd HOME XDG_DATA_HOME XDG_STATE_HOME XDG_DATA_DIRS XDG_CONFIG_HOME XDG_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS WAYLAND_DISPLAY XDG_SESSION_TYPE GDK_BACKEND
sentinel=extstream-test@example.org
local_update=transcode-appsearch@vyachean.github.io
native_fresh=extstream-native-fresh@example.org
native_invalid=extstream-native-invalid@example.org
adapter_uuid=extstream-update-adapter@example.org
adapter_probe=extstream-update-probe@example.org
production_uuid=extstream-notification-test@example.org
production_probe=extstream-production-probe@example.org
notification_observer=extstream-notification-observer@example.org
launch_empty_preferences() {
    local uuid="$1" count="$2" status_file="$XDG_CONFIG_HOME/extstream-companion-prefs-command-$2"
    local started="$XDG_CONFIG_HOME/extstream-companion-prefs-started-$2"
    local mapped="$XDG_CONFIG_HOME/extstream-companion-prefs-mapped-$2"
    local visible="$XDG_CONFIG_HOME/extstream-companion-prefs-visible-$2"
    local failed="$XDG_CONFIG_HOME/extstream-companion-prefs-visible.failed"
    local command_log="$HOME/gnome-prefs-command-$count.log" attempt retry=0
    while :; do
        rm -f "$status_file"
        (command_status=0; gnome-extensions prefs "$uuid" >"$command_log" 2>&1 || command_status=$?; printf '%s\n' "$command_status" > "$status_file") &
        for ((attempt=0; attempt<45; attempt++)); do
            if [[ -e "$failed" ]]; then break; fi
            if [[ -e "$started" && -e "$mapped" && -e "$visible" && -e "$status_file" ]]; then break; fi
            if ! kill -0 "$shell_pid" 2>/dev/null; then break; fi
            sleep 1
        done
        if [[ -f "$status_file" && "$(cat "$status_file")" != 0 && "$count" = 2 && "$retry" = 0 ]] &&
            grep -Eiq 'already[[:space:]]+open|preferences.*open' "$command_log"; then
            wait_preferences_closed 1 || return 1
            retry=1
            continue
        fi
        break
    done
    if [[ ! -e "$started" || ! -e "$mapped" || ! -e "$visible" || -e "$failed" || ! -e "$status_file" ]] ||
        [[ "$(cat "$status_file" 2>/dev/null || true)" != 0 ]]; then
        printf 'Preferences launch failed: phase=%s uuid=%s started=%s mapped=%s visible=%s command_status=%s\n' \
            "$phase" "$uuid" "$(test -e "$started" && echo yes || echo no)" \
            "$(test -e "$mapped" && echo yes || echo no)" "$(test -e "$visible" && echo yes || echo no)" \
            "$(cat "$status_file" 2>/dev/null || echo pending)" >&2
        cat "$command_log" >&2 2>/dev/null || true
        journalctl --user -b --since '-3 minutes' -n 120 --no-pager -o cat >&2 || true
        tail -n 120 "$HOME/registered-shell.log" >&2 || true
        test ! -e "$failed" || cat "$failed" >&2
        return 1
    fi
}
launch_populated_preferences() {
    local uuid="$1" started="$XDG_CONFIG_HOME/extstream-companion-populated-started"
    local mapped="$XDG_CONFIG_HOME/extstream-companion-populated-mapped"
    local complete="$XDG_CONFIG_HOME/extstream-companion-populated"
    local closed="$XDG_CONFIG_HOME/extstream-companion-populated-closed"
    local failed="$XDG_CONFIG_HOME/extstream-companion-populated.failed"
    local status_file="$XDG_CONFIG_HOME/extstream-companion-populated-command-status"
    local stdout_file="$HOME/gnome-populated-prefs.stdout.log" stderr_file="$HOME/gnome-populated-prefs.stderr.log"
    local attempt retry=0 command_status
    while :; do
        rm -f "$status_file"
        (command_status=0; gnome-extensions prefs "$uuid" >"$stdout_file" 2>"$stderr_file" || command_status=$?; printf '%s\n' "$command_status" > "$status_file") &
        for ((attempt=0; attempt<90; attempt++)); do
            if [[ -e "$failed" ]]; then break; fi
            if [[ -e "$started" && -e "$mapped" && -e "$closed" && -e "$status_file" ]] &&
                grep -Fxq ui-slow-apply-single-invocation "$complete" 2>/dev/null; then break; fi
            if [[ -s "$status_file" && "$(cat "$status_file" 2>/dev/null || true)" != 0 ]]; then break; fi
            kill -0 "$shell_pid" 2>/dev/null || break
            sleep 1
        done
        command_status="$(cat "$status_file" 2>/dev/null || true)"
        if [[ "$retry" = 0 && -e "$status_file" && "$command_status" != 0 ]] &&
            grep -Eiq 'already[[:space:]]+open|preferences.*open' "$stdout_file" "$stderr_file" &&
            [[ ! -e "$started" && -e "$XDG_CONFIG_HOME/extstream-companion-prefs-closed-2" ]]; then
            wait_preferences_closed 2 || return 1
            retry=1
            continue
        fi
        break
    done
    if [[ ! -e "$started" || ! -e "$mapped" || ! -e "$closed" || ! -e "$status_file" || -e "$failed" || "$command_status" != 0 ]] ||
        ! grep -Fxq ui-slow-apply-single-invocation "$complete" 2>/dev/null; then
        printf 'Populated preferences launch failed: phase=%s uuid=%s started=%s mapped=%s closed=%s final_marker=%s failed=%s command_status=%s retry=%s\n' \
            "$phase" "$uuid" "$(test -e "$started" && echo yes || echo no)" \
            "$(test -e "$mapped" && echo yes || echo no)" "$(test -e "$closed" && echo yes || echo no)" \
            "$(grep -Fxq ui-slow-apply-single-invocation "$complete" 2>/dev/null && echo yes || echo no)" \
            "$(test -e "$failed" && echo yes || echo no)" "$command_status" "$retry" >&2
        printf 'Populated marker contents (partial or final):\n' >&2
        cat "$complete" >&2 2>/dev/null || true
        cat "$stdout_file" "$stderr_file" >&2 2>/dev/null || true
        journalctl --user -b --since '-3 minutes' -n 160 --no-pager -o cat >&2 || true
        tail -n 160 "$HOME/registered-shell.log" >&2 || true
        test ! -e "$failed" || cat "$failed" >&2
        test ! -e "$XDG_CONFIG_HOME/extstream-companion-populated-phase" || cat "$XDG_CONFIG_HOME/extstream-companion-populated-phase" >&2
        if [[ -e "$started" && ! -e "$closed" && -s "$status_file" ]]; then
            printf 'Fixture command exited before actual window unmap; inspect phase marker and GNOME Extensions service journal above.\n' >&2
        fi
        return 1
    fi
}
wait_preferences_closed() {
    local count="$1" marker="$XDG_CONFIG_HOME/extstream-companion-prefs-closed-$1" attempt
    for ((attempt=0; attempt<20; attempt++)); do
        [[ -e "$marker" ]] && return 0
        kill -0 "$shell_pid" 2>/dev/null || break
        sleep 1
    done
    printf 'Preferences close did not complete: phase=%s dialog=%s\n' "$phase" "$count" >&2
    journalctl --user -b --since '-3 minutes' -n 120 --no-pager -o cat >&2 || true
    tail -n 120 "$HOME/registered-shell.log" >&2 || true
    return 1
}
fixture="$XDG_DATA_HOME/gnome-shell/extensions/$sentinel"
native_pending="$XDG_DATA_HOME/gnome-shell/extension-updates/$sentinel"
fresh_tree="$XDG_DATA_HOME/gnome-shell/extensions/$native_fresh"
if [[ "$phase" == before ]]; then
    # Render the development fixture inside the real test user's XDG tree before
    # Shell starts. It uses a distinct test UUID so the canonical companion UUID
    # stays free for the packaged install exercised by explicit setup below.
    # The companion source stays in an absolute readable location;
    # the PAM unit does not inherit RUNNER_TEMP.
    companion_uuid=extstream-dev-companion@example.org
    companion_dir="$XDG_DATA_HOME/gnome-shell/extensions/$companion_uuid"
    seed_dir=/var/tmp/extstream-ci
    test -r "$seed_dir/Cargo.toml" && test -r "$seed_dir/companion/render-dev-fixture.sh"
    test -x "$HOME/extstream" && test "$(realpath -e "$HOME/extstream")" = "$HOME/extstream"
    mkdir -p "$companion_dir"
    rm -f "$XDG_CONFIG_HOME/extstream-companion-prefs-visible" \
        "$XDG_CONFIG_HOME/extstream-companion-prefs-visible-1" \
        "$XDG_CONFIG_HOME/extstream-companion-prefs-visible-2" \
        "$XDG_CONFIG_HOME/extstream-companion-prefs-visible.failed" \
        "$XDG_CONFIG_HOME/extstream-companion-prefs-started-1" \
        "$XDG_CONFIG_HOME/extstream-companion-prefs-started-2" \
        "$XDG_CONFIG_HOME/extstream-companion-prefs-mapped-1" \
        "$XDG_CONFIG_HOME/extstream-companion-prefs-mapped-2" \
        "$XDG_CONFIG_HOME/extstream-companion-prefs-closed-1" \
        "$XDG_CONFIG_HOME/extstream-companion-prefs-closed-2" \
        "$XDG_CONFIG_HOME/extstream-companion-prefs-command-1" \
        "$XDG_CONFIG_HOME/extstream-companion-prefs-command-2"
    bash "$seed_dir/companion/render-dev-fixture.sh" "$HOME/extstream" "$companion_dir"
    # The renderer copies the canonical metadata; rename only this disposable copy.
    python3 -I - "$companion_dir/metadata.json" "$companion_uuid" <<'PY'
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
data = json.loads(path.read_text())
data["uuid"] = sys.argv[2]
path.write_text(json.dumps(data, indent=2) + "\n")
PY
    fixture_uuid=extstream-companion-fixture@example.org
    fixture_dir="$XDG_DATA_HOME/gnome-shell/extensions/$fixture_uuid"
    test_binary="$HOME/extstream-companion-fixture"
    test_state="$HOME/extstream-companion-fixture-state"
    rm -f "$HOME/extstream-companion-ui-argv" "$HOME/extstream-companion-ui-stdin" \
        "$HOME/extstream-companion-apply-count" "$HOME/extstream-companion-fixture-scenario" \
        "$HOME/extstream-companion-slow-preview-reached" \
        "$HOME/extstream-companion-source-calls.jsonl" "$HOME/extstream-companion-source-scenario"
    cat > "$test_binary" <<'SH'
#!/usr/bin/env bash
set -eu
if test "${1:-}" = source-action; then exec python3 "$HOME/gnome-companion-source-fixture.py" "$@"; fi
if test "$#" = 2 && test "$1" = sources && test "$2" = --json; then
  if test -f "$HOME/extstream-companion-source-scenario" && test "$(cat "$HOME/extstream-companion-source-scenario")" = delayed-sources; then
    exec python3 "$HOME/gnome-companion-source-fixture.py" "$@"
  fi
  state=$(cat "$HOME/extstream-companion-fixture-state")
  case "$state" in
    populated) cat "$HOME/extstream-companion-fixture-populated.json" ;;
    failed) printf 'fixture command failed\n' >&2; exit 7 ;;
    changed) cat "$HOME/extstream-companion-fixture-changed.json" ;;
    applied:*) mode=${state#applied:}; python3 - "$HOME/extstream-companion-preview.json" "$mode" <<'PYSOURCES'
import json, pathlib, sys
p=json.loads(pathlib.Path(sys.argv[1]).read_text())
print(json.dumps({"format":"extstream-companion-sources","version":1,"sources":[{"uuid":p["uuid"],"url":p["repository_url"],"mode":sys.argv[2],"installed_version":p["release_tag"],"available_version":None,"state":"installed"}]}))
PYSOURCES
    ;;
    *) exit 9 ;;
  esac
elif test "$#" = 3 && test "$1" = install && test "$3" = --preview-json; then
  printf '%s\n' "$@" > "$HOME/extstream-companion-ui-argv"
  scenario=success; test ! -f "$HOME/extstream-companion-fixture-scenario" || scenario=$(cat "$HOME/extstream-companion-fixture-scenario")
  case "$scenario" in
    preview-refused) printf 'fixture preview refused\n' >&2; exit 7 ;;
    preview-malformed) printf '{not-json}\n'; exit 0 ;;
    slow-preview) : > "$HOME/extstream-companion-slow-preview-reached"; sleep 2 ;;
  esac
  python3 - "$HOME/extstream-companion-preview.json" "$2" <<'PYPREVIEW'
import json, pathlib, sys
path=pathlib.Path(sys.argv[1]); value=json.loads(path.read_text()); value["repository_url"]=sys.argv[2]
path.write_text(json.dumps(value)+"\n")
print(json.dumps(value))
PYPREVIEW
elif test "$#" = 4 && test "$1" = install && test "$3" = --apply-json; then
  printf '%s\n' "$@" > "$HOME/extstream-companion-ui-argv"
  cat > "$HOME/extstream-companion-ui-stdin"
  count=0; test ! -f "$HOME/extstream-companion-apply-count" || count=$(cat "$HOME/extstream-companion-apply-count")
  printf '%s\n' "$((count + 1))" > "$HOME/extstream-companion-apply-count"
  python3 - "$HOME/extstream-companion-preview.json" "$HOME/extstream-companion-ui-stdin" <<'PYAPPLY' || { printf 'fixture apply preview mismatch\n' >&2; exit 8; }
import json, pathlib, sys
preview=json.loads(pathlib.Path(sys.argv[1]).read_text())
expected=json.dumps(preview, separators=(",", ":")) + "\n"
if pathlib.Path(sys.argv[2]).read_text() != expected:
    raise SystemExit(1)
PYAPPLY
  scenario=success; test ! -f "$HOME/extstream-companion-fixture-scenario" || scenario=$(cat "$HOME/extstream-companion-fixture-scenario")
  case "$scenario" in
    identity-refused) printf 'fixture changed identity refusal\n' >&2; exit 8 ;;
    partial-failed) printf 'fixture partial install diagnostic\n' >&2; exit 8 ;;
    mismatch-result) printf '{"format":"extstream-companion-install-result","version":1,"uuid":"other@example.org","installed_tag":"<v1>&","mode":"%s"}' "$4"; exit 0 ;;
    slow-apply) sleep 2 ;;
  esac
  printf 'applied:%s\n' "$4" > "$HOME/extstream-companion-fixture-state"
  python3 - "$HOME/extstream-companion-preview.json" "$4" <<'PYRESULT'
import json, pathlib, sys
p=json.loads(pathlib.Path(sys.argv[1]).read_text())
print(json.dumps({"format":"extstream-companion-install-result","version":1,"uuid":p["uuid"],"installed_tag":p["release_tag"],"mode":sys.argv[2]}))
PYRESULT
else exit 9; fi
SH
    chmod 0755 "$test_binary"
    test "$(realpath -e "$test_binary")" = "$test_binary"
    bash "$seed_dir/companion/render-dev-fixture.sh" "$test_binary" "$fixture_dir"
    # Source-action CLI fixture (records every call) and its shared GTK scenario module
    # are installed in this disposable home by test-gnome-tty.sh from the CI seed.
    test -r "$HOME/gnome-companion-source-fixture.py"
    test -r "$HOME/gnome-companion-source-scenario.js"
    mkdir -p "$fixture_dir/scripts" "$fixture_dir/companion"
    cp "$HOME/gnome-companion-source-scenario.js" "$fixture_dir/scripts/gnome-companion-source-scenario.js"
    cp "$seed_dir/companion/install-link.js" "$seed_dir/companion/preferences-ui.js" "$seed_dir/companion/preferences-ui-composition.js" "$seed_dir/companion/preferences-ui-controls.js" "$seed_dir/companion/preferences-ui-lifecycle.js" "$seed_dir/companion/preferences-window-lifecycle.js" "$seed_dir/companion/preferences-refresh.js" "$seed_dir/companion/preferences-source-list.js" "$seed_dir/companion/preferences-source-flow.js" "$seed_dir/companion/preferences-source-review.js" "$seed_dir/companion/preferences-operation.js" "$seed_dir/companion/preferences-presentation.js" "$seed_dir/companion/preferences-overview.js" "$seed_dir/companion/preferences-add-view.js" "$seed_dir/companion/preferences-install-flow.js" "$seed_dir/companion/preferences-source-view.js" "$seed_dir/companion/client.js" "$seed_dir/companion/client-io.js" "$seed_dir/companion/client-flags.js" "$seed_dir/companion/client-process.js" "$seed_dir/companion/client-trust.js" "$seed_dir/companion/client-errors.js" "$seed_dir/companion/client-operations.js" "$seed_dir/companion/client-sources.js" "$seed_dir/companion/client-json.js" "$seed_dir/companion/client-views.js" "$seed_dir/companion/client-review.js" "$fixture_dir/companion/"
    chmod 0644 "$fixture_dir/scripts/gnome-companion-source-scenario.js" "$fixture_dir/companion/"*.js
    python3 - "$fixture_dir/metadata.json" "$fixture_uuid" <<'PYMETA'
import json, pathlib, sys
p=pathlib.Path(sys.argv[1]); d=json.loads(p.read_text()); d["uuid"]=sys.argv[2]; p.write_text(json.dumps(d)+"\n")
PYMETA
    # Render an independent copy of the real production extension while the
    # fixture executable path is fixed, before GNOME Shell scans extensions.
    production_dir="$XDG_DATA_HOME/gnome-shell/extensions/$production_uuid"
    production_binary="$HOME/extstream-notification-fixture"
    production_state="$HOME/extstream-notification-fixture-state"
    cat > "$production_binary" <<'SH'
#!/usr/bin/env bash
set -eu
test "$#" = 2 && test "$2" = --json
case "$(cat "$HOME/extstream-notification-fixture-state"):$1" in
  pending:sources) cat "$HOME/extstream-notification-sources.json" ;;
  pending:pending) cat "$HOME/extstream-notification-pending.json" ;;
  empty:sources) printf '%s\n' '{"format":"extstream-companion-sources","version":1,"sources":[]}' ;;
  empty:pending) printf '%s\n' '{"format":"extstream-companion-pending","version":1,"pending":[]}' ;;
  *) exit 9 ;;
esac
SH
    chmod 0755 "$production_binary"
    test "$(realpath -e "$production_binary")" = "$production_binary"
    bash "$seed_dir/companion/render-dev-fixture.sh" "$production_binary" "$production_dir"
    python3 - "$production_dir/metadata.json" "$production_uuid" <<'PYMETA'
import json, pathlib, sys
p=pathlib.Path(sys.argv[1]); d=json.loads(p.read_text()); d["uuid"]=sys.argv[2]; p.write_text(json.dumps(d)+"\n")
PYMETA
    printf 'empty\n' > "$production_state"
    probe_dir="$XDG_DATA_HOME/gnome-shell/extensions/$production_probe"
    mkdir -p "$probe_dir"
    printf '{"uuid":"%s","name":"Production notification probe","description":"CI fixture","shell-version":["51"],"version":1}\n' "$production_probe" > "$probe_dir/metadata.json"
    printf '// Inactive update probe; never enabled.\n' > "$probe_dir/extension.js"
    observer_dir="$XDG_DATA_HOME/gnome-shell/extensions/$notification_observer"
    mkdir -p "$observer_dir"
    printf '{"uuid":"%s","name":"Passive notification observer","description":"CI fixture","shell-version":["51"],"version":1}\n' "$notification_observer" > "$observer_dir/metadata.json"
    cat > "$observer_dir/extension.js" <<'JS'
import GLib from 'gi://GLib';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

export default class Observer extends Extension {
    enable() {
        const home = GLib.get_home_dir();
        const result = home + '/native-production-notification-observer.json';
        let sequence = 0;
        this._timer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 100, () => {
            const sources = [...Main.messageTray._sources].filter(source =>
                source._app?.get_id() === 'org.gnome.Extensions.desktop' ||
                source._app?.get_id() === 'com.mattjakeman.ExtensionManager.desktop');
            const notifications = sources.flatMap(source => source.notifications.map(notification => ({
                title: notification.title, body: notification.body,
                appId: source._app.get_id(), appName: source.title,
            })));
            const extension = Main.extensionManager.lookup('extstream-production-probe@example.org');
            const value = {sequence: ++sequence, count: notifications.length, notifications,
                version: extension?.metadata?.version ?? null, hasUpdate: extension?.hasUpdate ?? null};
            GLib.file_set_contents(result, JSON.stringify(value) + '\n');
            return GLib.SOURCE_CONTINUE;
        });
    }
    disable() { if (this._timer) GLib.Source.remove(this._timer); this._timer = 0; }
}
JS
    mv "$fixture_dir/prefs.js" "$fixture_dir/prefs-production.js"
    cat > "$HOME/extstream-companion-fixture-populated.json" <<'JSON'
{"format":"extstream-companion-sources","version":1,"sources":[
{"uuid":"registered@example.org","url":"https://github.com/test/registered","mode":"notify","installed_version":null,"available_version":null,"state":"registered"},
{"uuid":"installed@example.org","url":"https://github.com/test/installed","mode":"auto","installed_version":"1.0","available_version":null,"state":"installed"},
{"uuid":"pending@example.org","url":"https://github.com/test/pending","mode":"notify","installed_version":"2.0","available_version":"<b>&opaque</b>","state":"pending"},
{"uuid":"conflict@example.org","url":"https://github.com/test/conflict","mode":"auto","installed_version":null,"available_version":null,"state":"conflict"},
{"uuid":"unknown@example.org","url":"https://github.com/test/unknown","mode":"notify","installed_version":"3.0","available_version":null,"state":"unknown"}]}
JSON
    cat > "$HOME/extstream-companion-fixture-changed.json" <<'JSON'
{"format":"extstream-companion-sources","version":1,"sources":[{"uuid":"replacement@example.org","url":"https://github.com/test/replacement","mode":"auto","installed_version":"4.0","available_version":"4.1","state":"installed"}]}
JSON
    cat > "$HOME/extstream-companion-preview.json" <<'JSON'
{"format":"extstream-companion-install-preview","version":1,"repository_url":"https://github.com/owner/repo","repository_id":"123","owner_id":"456","uuid":"literal@example.org","display_name":"<name>&","release_tag":"<v1>&","release_id":"789","asset_name":"asset.zip","asset_id":"790","digest":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","gnome_major":51,"registered_only":false,"existing_mode":null,"available_modes":["notify","auto"]}
JSON
    printf 'populated\n' > "$test_state"
    python3 - "$fixture_dir/config.js" "$test_binary" <<'PY'
import json, pathlib, sys
pathlib.Path(sys.argv[1]).write_text('export const executablePath = ' + json.dumps(sys.argv[2]) + ';\n')
PY
    rm -f "$XDG_CONFIG_HOME/extstream-companion-populated"{,.failed} \
        "$XDG_CONFIG_HOME/extstream-companion-populated-started" \
        "$XDG_CONFIG_HOME/extstream-companion-populated-mapped" \
        "$XDG_CONFIG_HOME/extstream-companion-populated-closed" \
        "$XDG_CONFIG_HOME/extstream-companion-populated-phase" \
        "$XDG_CONFIG_HOME/extstream-companion-populated-source" \
        "$XDG_CONFIG_HOME/extstream-companion-populated-command-status"
    cat > "$fixture_dir/prefs.js" <<'JS'
import GLib from 'gi://GLib';
import {ExtensionPreferences} from 'resource:///org/gnome/Shell/Extensions/js/extensions/prefs.js';
import ProductionPreferences from './prefs-production.js';
import {runSourceScenario} from './scripts/gnome-companion-source-scenario.js';

const config = GLib.get_user_config_dir();
const marker = GLib.build_filenamev([config, 'extstream-companion-populated']);
const startedMarker = GLib.build_filenamev([config, 'extstream-companion-populated-started']);
const mappedMarker = GLib.build_filenamev([config, 'extstream-companion-populated-mapped']);
const closedMarker = GLib.build_filenamev([config, 'extstream-companion-populated-closed']);
const phaseMarker = GLib.build_filenamev([config, 'extstream-companion-populated-phase']);
const home = GLib.get_home_dir();
const state = GLib.build_filenamev([home, 'extstream-companion-fixture-state']);
function writeState(value) { GLib.file_set_contents(state, value + '\n'); }
function contains(row, text) { return row.get_subtitle().includes(text); }
export default class FixturePreferences extends ExtensionPreferences {
    async fillPreferencesWindow(window) {
        const adapter = new ProductionPreferences(this.metadata);
        await adapter.fillPreferencesWindow(window);
        const production = adapter.ui;
        GLib.file_set_contents(startedMarker, 'populated-fixture-started\n');
        window.connect('map', () => GLib.file_set_contents(mappedMarker, 'populated-fixture-mapped\n'));
        let phase = 'starting';
        const fail = error => {
            GLib.file_set_contents(marker + '.failed', `phase ${phase}: ${String(error)}\n`);
            GLib.file_set_contents(phaseMarker, `failed phase ${phase}\n`);
            if (!production.applying) window.close();
        };
        window.connect('unmap', () => {
            if (GLib.file_test(marker + '.failed', GLib.FileTest.EXISTS)) return;
            if (GLib.file_test(marker, GLib.FileTest.EXISTS) && phase === 'complete')
                GLib.file_set_contents(closedMarker, 'populated-fixture-unmapped-after-completion\n');
            else
                GLib.file_set_contents(marker + '.failed', `phase ${phase}: preferences window unmapped before successful completion\n`);
        });
        const sleep = ms => new Promise(resolve => GLib.timeout_add(GLib.PRIORITY_DEFAULT, ms, () => { resolve(); return GLib.SOURCE_REMOVE; }));
        const until = async (label, predicate, timeout = 25000) => {
            const began = GLib.get_monotonic_time();
            while (!predicate()) {
                if (GLib.get_monotonic_time() - began > timeout * 1000) throw new Error(`timed out waiting for ${label}`);
                await sleep(50);
            }
        };
        const rows = () => production.rowSources.map(source => source.uuid);
        const row = uuid => {
            const index = rows().indexOf(uuid);
            if (index < 0) throw new Error(`missing row ${uuid}; current rows: ${rows().join('|')}`);
            return production.rows[index];
        };
        const root = async () => {
            if (production.activeSubpage !== null) production.popSubpage();
            await until('root page', () => production.activeSubpage === null);
        };
        const beginAdd = async () => {
            await root(); production.overviewView.addButton.emit('clicked');
            await until('add page', () => production.activeSubpage === production.addView.navigationPage);
        };
        const preview = async url => {
            await beginAdd(); production.addView.url.set_text(url); production.addView.previewButton.emit('clicked');
            await until('release preview', () => !production.busy && production.review !== null);
        };
        const count = () => {
            const path = home + '/extstream-companion-apply-count';
            if (!GLib.file_test(path, GLib.FileTest.EXISTS)) return '0';
            const [ok, bytes] = GLib.file_get_contents(path);
            if (!ok) throw new Error('cannot read existing apply counter');
            return new TextDecoder().decode(bytes).trim();
        };
        const apply = async mode => {
            (mode === 'auto' ? production.addView.autoChoice : production.addView.notifyChoice).set_active(true);
            if (!production.addView.applyButton.get_sensitive()) throw new Error(`explicit ${mode} choice did not enable apply`);
            production.addView.applyButton.emit('clicked');
            await until('applied source row', () => !production.busy && rows().includes('literal@example.org'));
        };
        const assertLiteralInstallReview = () => {
            const technical = 'UUID: literal@example.org\nRepository URL: https://github.com/owner/repo\nRepository ID: 123\nOwner ID: 456\nRelease tag: <v1>&\nRelease ID: 789\nAsset: asset.zip\nAsset ID: 790\nPublished digest: sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa\nGNOME major: 51';
            if (production.addView.reviewLabel.get_label() !== '<name>& · <v1>&. New source.' || production.addView.reviewLabel.get_use_markup() ||
                production.addView.reviewTechnicalText.get_label() !== technical || production.addView.reviewTechnicalText.get_use_markup())
                throw new Error('install review summary or literal technical identity mismatch');
        };
        (async () => {
            try {
                phase = 'mapped-populated-list';
                await until('mapped populated preferences', () => window.get_visible() && window.get_mapped());
                await until('populated list', () => !production.busy && rows().length === 5);
                if (rows().join('|') !== 'registered@example.org|installed@example.org|pending@example.org|conflict@example.org|unknown@example.org')
                    throw new Error('populated UUID/order mismatch: ' + rows().join('|'));
                if (!/^5 tracked extensions?$/.test(production.overviewView.status.get_label())) throw new Error('populated status mismatch: ' + production.overviewView.status.get_label());
                if (row('pending@example.org').get_subtitle() !== 'Update ready · <b>&opaque</b> · restart to apply')
                    throw new Error('pending row summary is not concise literal text: ' + row('pending@example.org').get_subtitle());
                await root(); row('pending@example.org').emit('activated');
                await until('pending detail page', () => production.activeSubpage === production.sourceDetailsView.navigationPage && production.selectedSource?.uuid === 'pending@example.org');
                if (production.sourceDetailsView.navigationPage.get_title() !== 'pending' || production.sourceDetailsView.technicalExpander.get_expanded())
                    throw new Error('source detail title or collapsed technical expander mismatch');
                production.sourceDetailsView.technicalExpander.set_expanded(true);
                if (!production.sourceDetailsView.technicalText.get_label().includes('UUID: pending@example.org') || !production.sourceDetailsView.technicalText.get_label().includes('https://github.com/test/pending'))
                    throw new Error('detail technical identity missing from expander');

                phase = 'cancel-edit-no-apply';
                await preview('https://github.com/owner/repo');
                if (production.addView.applyButton.get_sensitive()) throw new Error('review unexpectedly enabled apply before explicit choice');
                production.addView.reviewTechnical.set_expanded(true);
                assertLiteralInstallReview();
                production.addView.notifyChoice.set_active(true); production.addView.cancelReviewButton.emit('clicked'); production.addView.applyButton.emit('clicked');
                if (production.review !== null || production.addView.applyButton.get_sensitive() || count() !== '0') throw new Error('cancelled review invoked apply or retained state');
                await preview('https://github.com/owner/repo'); production.addView.autoChoice.set_active(true);
                production.addView.url.set_text('https://github.com/changed/repository');
                if (production.review !== null || production.addView.applyButton.get_sensitive() || count() !== '0') throw new Error('URL edit retained review or invoked apply');

                phase = 'refresh-error-retains-list';
                writeState('failed'); await root(); production.overviewView.retry.emit('clicked');
                await until('failed refresh', () => !production.busy && production.overviewView.status.get_label().includes('command failed'));
                if (rows().length !== 5 || rows()[0] !== 'registered@example.org') throw new Error('failed refresh did not retain previous snapshot');
                phase = 'refresh-replaces-list';
                writeState('changed'); production.overviewView.retry.emit('clicked');
                await until('replacement list', () => !production.busy && rows().join('|') === 'replacement@example.org');
                if (production.overviewView.status.get_label() !== '1 tracked extension') throw new Error('replacement status mismatch');

                phase = 'canonical-preview-notify';
                await preview(' HTTPS://GITHUB.COM/Owner/Repo/ ');
                if (production.addView.url.get_text() !== 'https://github.com/owner/repo') throw new Error('preview URL was not canonicalized');
                production.addView.reviewTechnical.set_expanded(true);
                assertLiteralInstallReview();
                const [argvOk, argv] = GLib.file_get_contents(home + '/extstream-companion-ui-argv');
                if (!argvOk || new TextDecoder().decode(argv) !== 'install\nhttps://github.com/owner/repo\n--preview-json\n') throw new Error('preview argv mismatch');
                await apply('notify');
                if (!row('literal@example.org').get_subtitle().includes('Notify me')) throw new Error('notify choice was not reflected in the list');
                const assertApply = expected => {
                    const [aOk, a] = GLib.file_get_contents(home + '/extstream-companion-ui-argv');
                    const [iOk, input] = GLib.file_get_contents(home + '/extstream-companion-ui-stdin');
                    const [pOk, output] = GLib.file_get_contents(home + '/extstream-companion-preview.json');
                    if (!aOk || !iOk || !pOk || count() !== String(expected) || new TextDecoder().decode(input) !== JSON.stringify(JSON.parse(new TextDecoder().decode(output))) + '\n')
                        throw new Error(`apply ${expected} argv/stdin/count mismatch`);
                };
                assertApply(1);
                phase = 'automatic-choice';
                await preview('https://github.com/owner/repo'); await apply('auto'); assertApply(2); writeState('applied:auto');

                phase = 'refused-and-malformed-preview';
                for (const [scenario, text] of [['preview-refused', 'fixture preview refused'], ['preview-malformed', 'malformed JSON']]) {
                    GLib.file_set_contents(home + '/extstream-companion-fixture-scenario', scenario);
                    await beginAdd(); production.addView.url.set_text('https://github.com/owner/repo'); production.addView.previewButton.emit('clicked');
                    await until(scenario, () => !production.busy && production.review === null && production.addView.reviewStatus.get_label().includes(text));
                    if (!rows().includes('literal@example.org') || production.addView.applyButton.get_sensitive()) throw new Error(scenario + ' altered rows or retained action');
                }
                phase = 'identity-partial-mismatch-refusals';
                for (const [scenario, text, mode, expected] of [
                    ['identity-refused', 'fixture changed identity refusal', 'notify', 3],
                    ['partial-failed', 'fixture partial install diagnostic', 'auto', 4],
                    ['mismatch-result', 'mismatched install result', 'notify', 5],
                ]) {
                    GLib.file_set_contents(home + '/extstream-companion-fixture-scenario', scenario);
                    await preview('https://github.com/owner/repo');
                    (mode === 'auto' ? production.addView.autoChoice : production.addView.notifyChoice).set_active(true);
                    production.addView.applyButton.emit('clicked');
                    await until(scenario + ' result', () => !production.busy && production.review === null && production.addView.reviewStatus.get_label().includes(text));
                    if (count() !== String(expected) || !rows().includes('literal@example.org') || !production.addView.reviewStatus.get_label().includes('Do not retry automatically'))
                        throw new Error(scenario + ' failed to retain prior row or suppress retry');
                }
                phase = 'slow-preview-cancel';
                GLib.file_set_contents(home + '/extstream-companion-fixture-scenario', 'slow-preview');
                await beginAdd(); production.addView.url.set_text('https://github.com/owner/repo'); production.addView.previewButton.emit('clicked');
                await until('cancellable slow preview', () => production.busy && production.addView.addCancelButton.get_visible() && production.addView.addCancelButton.get_sensitive() && GLib.file_test(home + '/extstream-companion-slow-preview-reached', GLib.FileTest.EXISTS));
                production.addView.addCancelButton.emit('clicked');
                await until('cancelled slow preview', () => !production.busy && production.review === null && production.addView.reviewLabel.get_label().includes('Preview cancelled'));
                if (count() !== '5') throw new Error('cancelled slow preview invoked apply');

                phase = 'slow-apply-single-invocation';
                GLib.file_set_contents(home + '/extstream-companion-fixture-scenario', 'slow-apply');
                await preview('https://github.com/owner/repo'); production.addView.autoChoice.set_active(true); production.addView.applyButton.emit('clicked');
                if (window.get_deletable() !== false || production.overviewView.cancelButton.get_sensitive() || production.addView.addCancelButton.get_visible() || production.addView.addCancelButton.get_sensitive() || production.addView.applyButton.get_sensitive() || production.popSubpage() !== false) throw new Error('slow apply left controls active or navigation unguarded');
                production.addView.applyButton.emit('clicked');
                await until('slow apply completion', () => !production.busy && rows().includes('literal@example.org') && row('literal@example.org').get_subtitle().includes('Automatic updates'));
                if (count() !== '6' || window.get_deletable() !== true) throw new Error('slow apply duplicated or did not restore close');
                GLib.file_set_contents(marker, 'populated-rows\nrefresh-error-retained\nretry-replaced-rows\nui-cancel-edit-no-apply\nui-preview-canonical\nui-notify-exact\nui-auto-exact\nui-preview-refused-retained\nui-preview-malformed-retained\nui-identity-refused-no-retry\nui-partial-failure-no-retry\nui-mismatched-result-no-retry\nui-slow-preview-cancel\nui-slow-apply-single-invocation\n');
                phase = 'source-actions';
                const sourceCalls = await runSourceScenario({production, window, home});
                GLib.file_set_contents(marker + '-source', `ui-source-scenario-complete\nsource-calls-${sourceCalls}\n`);
                GLib.file_set_contents(phaseMarker, 'phase 19\n');
                phase = 'complete'; window.close();
            } catch (error) { fail(error); }
        })();
    }
}
JS
    chmod 0644 "$fixture_dir/prefs.js" "$fixture_dir/config.js"
    chmod 0755 "$test_binary"
    # Keep the production class intact and let the test-only entry point
    # observe its actual GTK window and empty-state label.
    mv "$companion_dir/prefs.js" "$companion_dir/prefs-production.js"
    cat > "$companion_dir/prefs.js" <<'JS'
import GLib from 'gi://GLib';
import {ExtensionPreferences} from 'resource:///org/gnome/Shell/Extensions/js/extensions/prefs.js';
import ProductionPreferences from './prefs-production.js';

const config = GLib.get_user_config_dir();
const marker = GLib.build_filenamev([config, 'extstream-companion-prefs-visible']);
const countPath = GLib.build_filenamev([config, 'extstream-companion-prefs-launch-count']);
const startedBase = GLib.build_filenamev([config, 'extstream-companion-prefs-started-']);
const mappedBase = GLib.build_filenamev([config, 'extstream-companion-prefs-mapped-']);
const closedBase = GLib.build_filenamev([config, 'extstream-companion-prefs-closed-']);

export default class FixturePreferences extends ExtensionPreferences {
    async fillPreferencesWindow(window) {
        let count = 0;
        try { count = Number(new TextDecoder().decode(GLib.file_get_contents(countPath)[1])); } catch (_) {}
        count++;
        GLib.file_set_contents(countPath, String(count));
        GLib.file_set_contents(startedBase + count, 'preferences-entrypoint-started\n');
        window.connect('map', () => GLib.file_set_contents(mappedBase + count, 'mapped\n'));
        window.connect('unmap', () => GLib.file_set_contents(closedBase + count, 'unmapped-after-close\n'));
        const adapter = new ProductionPreferences(this.metadata);
        await adapter.fillPreferencesWindow(window);
        const production = adapter.ui;
        const started = GLib.get_monotonic_time();
        let pollTimer = 0;
        window.connect('close-request', () => {
            if (pollTimer) GLib.Source.remove(pollTimer);
            pollTimer = 0;
            return false;
        });
        const poll = () => {
            const guidance = production.overviewView.emptyGuidance;
            const emptyText = 'No tracked extensions yet. Choose “Add extension…” to review a GitHub release.';
            if (window.get_visible() && window.get_mapped() &&
                production.overviewView.status?.get_label() === '' &&
                production.rows?.length === 0 && production.rowSources?.length === 0 &&
                guidance?.get_visible() && guidance.get_mapped() && guidance.get_label() === emptyText) {
                GLib.file_set_contents(marker + '-' + count, 'visible-empty-state-' + count + '\n');
                pollTimer = 0;
                window.close();
                return GLib.SOURCE_REMOVE;
            }
            if (GLib.get_monotonic_time() - started > 20_000_000) {
                GLib.file_set_contents(marker + '.failed', 'preferences window/status timeout\\n');
                pollTimer = 0;
                window.close();
                return GLib.SOURCE_REMOVE;
            }
            return GLib.SOURCE_CONTINUE;
        };
        pollTimer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 100, poll);
    }
}
JS
    chown -R extstream-ci:extstream-ci "$companion_dir"
    chmod 0755 "$companion_dir"
    chmod 0644 "$companion_dir"/*.js "$companion_dir"/metadata.json
    chmod 0755 "$companion_dir"/config.js
    mkdir -p "$fixture"
    printf '{"uuid":"%s","name":"CI sentinel","description":"Local fixture","shell-version":["51"],"version":1}\n' "$sentinel" > "$fixture/metadata.json"
    probe_dir="$XDG_DATA_HOME/gnome-shell/extensions/$adapter_probe"
    mkdir -p "$probe_dir"
    printf '{"uuid":"%s","name":"Extstream adapter probe","description":"Disposable CI fixture","shell-version":["51"],"version":1}\n' "$adapter_probe" > "$probe_dir/metadata.json"
    printf '// Minimal inactive adapter probe fixture.\n' > "$probe_dir/extension.js"
    # Install the disabled adapter before Shell starts so GNOME discovers it
    # during its normal extension scan; enable it only in the later probe.
    adapter_dir="$XDG_DATA_HOME/gnome-shell/extensions/$adapter_uuid"
    mkdir -p "$adapter_dir"
    printf '{"uuid":"%s","name":"Extstream test adapter","description":"CI-only native update-state probe","shell-version":["51"],"version":1}\n' "$adapter_uuid" > "$adapter_dir/metadata.json"
    cat > "$adapter_dir/extension.js" <<'JS'
import GLib from 'gi://GLib';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

export default class ExtstreamUpdateAdapter extends Extension {
    enable() {
        const home = GLib.get_home_dir();
        const uuid = 'extstream-update-probe@example.org';
        const pending = home + '/.local/share/gnome-shell/extension-updates/' + uuid;
        const metadata = pending + '/metadata.json';
        const marker = pending + '/extstream-verified.sha256';
        if (!GLib.file_test(metadata, GLib.FileTest.IS_REGULAR) ||
            !GLib.file_test(marker, GLib.FileTest.IS_REGULAR))
            throw new Error('No verified Extstream pending entry');
        const [ok, bytes] = GLib.file_get_contents(metadata);
        const [markerOk, markerBytes] = GLib.file_get_contents(marker);
        if (!ok || !markerOk ||
            new TextDecoder().decode(markerBytes).trim() !==
                GLib.compute_checksum_for_data(GLib.ChecksumType.SHA256, bytes))
            throw new Error('Extstream pending entry verification failed');
        const pendingVersion = JSON.parse(new TextDecoder().decode(bytes)).version;
        const sequencePath = home + '/native-adapter-invocation-count';
        let invocation = 0;
        if (GLib.file_test(sequencePath, GLib.FileTest.IS_REGULAR)) {
            const [countOk, countBytes] = GLib.file_get_contents(sequencePath);
            if (!countOk)
                throw new Error('Cannot read adapter invocation count');
            invocation = Number(new TextDecoder().decode(countBytes).trim());
        }
        invocation++;
        GLib.file_set_contents(sequencePath, String(invocation) + '\n');
        const nativeSources = () => [...Main.messageTray._sources]
            .filter(source => source._app?.get_id() === 'org.gnome.Extensions.desktop' ||
                source._app?.get_id() === 'com.mattjakeman.ExtensionManager.desktop');
        const before = nativeSources().reduce((count, source) => count + source.notifications.length, 0);
        Main.extensionManager.notifyExtensionUpdate(uuid);
        Main.extensionManager.notifyExtensionUpdate(uuid);
        const sources = nativeSources();
        const notifications = sources.flatMap(source => source.notifications.map(notification => ({
            title: notification.title,
            body: notification.body,
            appId: source._app.get_id(),
            appName: source.title,
        })));
        GLib.file_set_contents(home + '/native-adapter-result-' + invocation + '.json',
            JSON.stringify({uuid, version: pendingVersion, pending: true, invoked: true,
                invocation, before, sourceCount: sources.length, notifications}) + '\n');
    }
    disable() {}
}
JS
    # Only the disposable in-tree sentinel uses virtual pointer input.
    # The production application never loads this helper or uses Shell APIs.
    touch "$HOME/native-ui-enabled"
    cat > "$fixture/extension.js" <<'JS'
import Clutter from 'gi://Clutter';
import GLib from 'gi://GLib';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
import * as Main from 'resource:///org/gnome/shell/ui/main.js';

const home = GLib.get_home_dir();
const marker = home + '/native-ui-enabled';
const request = home + '/native-ui-request';
const permit = home + '/native-ui-go';
const result = home + '/native-ui-result';
const ready = home + '/native-ui-ready';
const expectedTitle = 'Extension update available';
const candidateUuid = 'transcode-appsearch@vyachean.github.io';
const candidateMetadata = home + '/.local/share/gnome-shell/extensions/' + candidateUuid + '/metadata.json';

export default class Fixture extends Extension {
    enable() {
        if (!GLib.file_test(marker, GLib.FileTest.EXISTS))
            return;
        const seat = global.stage.context.get_backend().get_default_seat();
        this._pointer = seat.create_virtual_device(Clutter.InputDeviceType.POINTER_DEVICE);
        this._operation = null;
        this._pressed = false;
        this._timer = GLib.timeout_add(GLib.PRIORITY_DEFAULT, 100, () => {
            try {
                this._step();
            } catch (error) {
                this._finish('error: ' + error.message);
            }
            return GLib.SOURCE_CONTINUE;
        });
    }

    disable() {
        if (this._timer) {
            GLib.source_remove(this._timer);
            this._timer = 0;
        }
        this._release();
        this._pointer?.run_dispose();
        this._pointer = null;
        this._operation = null;
    }

    _release() {
        if (this._pressed) {
            this._pointer.notify_button(GLib.get_monotonic_time(), 1, Clutter.ButtonState.RELEASED);
            this._pressed = false;
        }
    }

    _finish(message) {
        this._release();
        this._operation = null;
        GLib.file_set_contents(result, message + '\n');
    }

    _move(x, y) {
        this._pointer.notify_absolute_motion(GLib.get_monotonic_time(), x, y);
    }

    _center(actor) {
        if (!actor?.mapped)
            return null;
        const [x, y] = actor.get_transformed_position();
        const [w, h] = actor.get_transformed_size();
        if (w < 2 || h < 2)
            return null;
        return [Math.floor(x + w / 2), Math.floor(y + h / 2)];
    }

    _findMessage(actor, notification) {
        if (actor.notification === notification)
            return actor;
        for (const child of actor.get_children()) {
            const found = this._findMessage(child, notification);
            if (found)
                return found;
        }
        return null;
    }

    _observe(details) {
        const line = JSON.stringify(details);
        if (line !== this._lastObservation) {
            this._lastObservation = line;
            console.log('Extstream CI notification UI: ' + line);
        }
    }

    _click(actor, next, notification = null) {
        const point = this._center(actor);
        if (!point)
            return;
        const [x, y] = point;
        const [px, py] = global.get_pointer();
        if (Math.abs(px - x) > 1 || Math.abs(py - y) > 1) {
            this._move(x, y);
            return;
        }
        let hit = global.stage.get_actor_at_pos(Clutter.PickMode.REACTIVE, x, y);
        while (hit && hit !== actor)
            hit = hit.get_parent();
        if (hit !== actor)
            return;
        if (notification) {
            // Wait until the shell driver captured pre-click state and the
            // checker exited. Only the final action needs this permission.
            if (!GLib.file_test(permit, GLib.FileTest.EXISTS))
                return;
            GLib.unlink(permit);
            if (this._operation === 'dismiss') {
                this._dismissReason = null;
                notification.connect('destroy', (_notification, reason) => {
                    this._dismissReason = reason;
                });
            }
        }
        this._pointer.notify_button(GLib.get_monotonic_time(), 1, Clutter.ButtonState.PRESSED);
        this._pressed = true;
        this._afterRelease = next;
        this._phase = 'release';
    }

    _step() {
        if (!this._operation) {
            this._observeHealthNotifications();
            // This file is a handshake from the running observer, not a
            // Shell startup signal. Host tests wait for it before requesting
            // health so an early request cannot be missed.
            if (!GLib.file_test(ready, GLib.FileTest.EXISTS))
                GLib.file_set_contents(ready, 'ready\n');
            if (!GLib.file_test(request, GLib.FileTest.EXISTS))
                return;
            const [ok, bytes] = GLib.file_get_contents(request);
            GLib.unlink(request);
            const operation = new TextDecoder().decode(bytes).trim();
            if (!ok || !['dismiss', 'update', 'uncertain-result', 'health', 'health-count', 'candidate-summary'].includes(operation))
                throw new Error('Unexpected UI fixture request');
            this._operation = operation;
            this._started = GLib.get_monotonic_time();
            this._phase = 'center';
            this._lastObservation = null;
            // Leave the notification area before the candidate arrives.
            this._move(10, 600);
            return;
        }
        if (GLib.get_monotonic_time() - this._started > 60_000_000)
            throw new Error('Timed out in phase ' + this._phase);

        if (this._phase === 'release') {
            this._release();
            if (this._afterRelease === 'update') {
                this._finish('Update pointer click sent');
            } else if (this._afterRelease === 'dismissed') {
                this._phase = 'dismissed';
            } else {
                this._phase = 'center';
                this._settleUntil = GLib.get_monotonic_time() + 500_000;
            }
            return;
        }
        if (this._phase === 'dismissed') {
            if (this._dismissReason !== null) {
                // GNOME's NotificationDestroyedReason.DISMISSED is 2.
                if (this._dismissReason !== 2)
                    throw new Error('Notification destruction reason ' + this._dismissReason);
                this._finish('Notification dismissed by pointer click');
            }
            return;
        }
        if (GLib.get_monotonic_time() < (this._settleUntil ?? 0))
            return;

        // Use the persistent notification center, not the transient banner.
        // The notification can be present even when banners are suppressed.
        const tray = Main.messageTray;
        const sources = tray.getSources();
        this._observeHealthNotifications();
        if (this._operation === 'candidate-summary') {
            const summarySource = sources.find(s =>
                (s.notifications ?? []).some(n => n.title === 'Extension release candidates'));
            const notice = summarySource?.notifications.find(
                n => n.title === 'Extension release candidates');
            if (notice && summarySource) {
                GLib.file_set_contents(result, JSON.stringify({
                    title: notice.title,
                    body: notice.body ?? '',
                    shell_source: summarySource.title ?? summarySource._appId ?? 'Shell notification source',
                    acknowledged: notice.acknowledged,
                    actions: notice.actions.map(action => action.label),
                }) + '\n');
                this._operation = null;
            }
            return;
        }
        const source = sources.find(s => s._appId === 'io.github.Vyachean.Extstream');
        if (this._operation === 'uncertain-result') {
            const notice = source?.notifications.find(n => n.id === 'delivery-result');
            if (notice && GLib.file_test(permit, GLib.FileTest.EXISTS)) {
                if (notice.title !== 'Extension update needs attention' ||
                    !notice.body?.includes('already queued'))
                    throw new Error('Misleading delivery result: ' + notice.title);
                GLib.unlink(permit);
                this._finish('Uncertain delivery notification correctly reported');
            }
            return;
        }
        if (this._operation === 'health') {
            const healthSource = sources.find(s =>
                (s.notifications ?? []).some(n => n.title === 'Extstream updates need attention'));
            const notice = healthSource?.notifications.find(n =>
                n.title === 'Extstream updates need attention');
            if (notice && healthSource) {
                GLib.file_set_contents(result, JSON.stringify({
                    title: notice.title,
                    body: notice.body ?? '',
                    shell_source: healthSource.title ?? healthSource._appId ?? 'Shell notification source',
                }) + '\n');
                this._operation = null;
            }
            return;
        }
        if (this._operation === 'health-count') {
            this._healthCountUntil ??= GLib.get_monotonic_time() + 5_000_000;
            if (GLib.get_monotonic_time() >= this._healthCountUntil) {
                GLib.file_set_contents(result, String(this._seenHealth.size) + '\n');
                this._healthCountUntil = null;
                this._operation = null;
            }
            return;
        }
        // The historical fixture is a pinned verified package. Require
        // its human-readable name AND exact UUID in the notification;
        // the old UUID-only matcher cannot recognize the new UX.
        const candidate = source?.notifications.find(n =>
            n.id === candidateUuid && n.title === expectedTitle);
        let notification = null;
        if (candidate) {
            const [ok, bytes] = GLib.file_get_contents(candidateMetadata);
            if (!ok)
                throw new Error('Historical fixture metadata unavailable');
            const name = JSON.parse(new TextDecoder().decode(bytes)).name.trim();
            if (!candidate.body?.startsWith(name + ' (' + candidateUuid + '): '))
                throw new Error('Candidate notification missing expected name and UUID');
            notification = candidate;
        }
        const dateMenu = Main.panel.statusArea.dateMenu;
        this._observe({
            source: !!source,
            notifications: source?.notifications.map(n => n.title) ?? [],
            candidate: !!notification,
            banners: source?.policy.showBanners ?? null,
            busy: !!tray._busy,
            bannerState: tray._notificationState,
            menuOpen: !!dateMenu?.menu.isOpen,
        });
        if (!notification || !dateMenu)
            return;
        if (!dateMenu.menu.isOpen) {
            this._click(dateMenu, 'center');
            return;
        }
        const message = this._findMessage(dateMenu._messageList, notification);
        if (!message)
            return;

        // With multiple notices GNOME stacks them behind a reactive cover.
        // Expand via the real cover, not by invoking a group method.
        let group = message.get_parent();
        while (group && !group._notificationToMessage)
            group = group.get_parent();
        if (group && !group.expanded) {
            this._click(group._cover, 'center');
            return;
        }
        if (this._operation === 'update' && !message.expanded) {
            this._click(message._header.expandButton, 'center');
            return;
        }
        const button = this._operation === 'dismiss'
            ? message._header.closeButton
            : message._buttonBox?.get_children().find(actor => actor.label === 'Update');
        this._click(button, this._operation === 'dismiss' ? 'dismissed' : 'update', notification);
    }

    _observeHealthNotifications() {
        this._seenHealth ??= new Set();
        for (const source of Main.messageTray.getSources()) {
            for (const notice of source.notifications ?? []) {
                if (notice.title === 'Extstream updates need attention')
                    this._seenHealth.add(notice);
            }
        }
    }
}
JS
    cat > "$fixture/prefs.js" <<'JS'
import Adw from 'gi://Adw';
import GLib from 'gi://GLib';
import {ExtensionPreferences} from 'resource:///org/gnome/Shell/Extensions/js/extensions/prefs.js';
export default class FixturePreferences extends ExtensionPreferences {
    fillPreferencesWindow(window) {
        window.add(new Adw.PreferencesPage({title: 'Extstream CI'}));
        GLib.file_set_contents(GLib.build_filenamev([GLib.get_user_config_dir(),
            'extstream-prefs-opened']), 'opened');
    }
}
JS
    gsettings set org.gnome.shell disable-user-extensions false
    gsettings set org.gnome.shell enabled-extensions "['$sentinel']"
    gsettings get org.gnome.shell enabled-extensions > "$HOME/enabled-before-tty.txt"
    gsettings get org.gnome.shell disable-user-extensions > "$HOME/disabled-before-tty.txt"
elif [[ "$phase" == after ]]; then
    # Assert unchanged settings across logout, real tty transactions and
    # re-login BEFORE enabling the local synthetic update fixture.
    gsettings get org.gnome.shell enabled-extensions > "$HOME/enabled-after-tty.txt"
    cmp "$HOME/enabled-before-tty.txt" "$HOME/enabled-after-tty.txt"
    gsettings get org.gnome.shell disable-user-extensions > "$HOME/disabled-after-tty.txt"
    cmp "$HOME/disabled-before-tty.txt" "$HOME/disabled-after-tty.txt"
    test "$(cat "$XDG_DATA_HOME/gnome-shell/extensions/$local_update/version.txt" | od -An -tu1 | tr -d ' ')" = 2
    # The real GitHub package resides in HOME/live/share, not this scan
    # path. Only the in-tree synthetic fixture is executed by Shell.
    rm -f "$XDG_DATA_HOME/extstream-ci-active-version"
    gsettings set org.gnome.shell enabled-extensions "['$sentinel', '$local_update']"
else
    gsettings get org.gnome.shell enabled-extensions | cmp "$HOME/native-enabled-after.txt" -
    gsettings get org.gnome.shell disable-user-extensions | cmp "$HOME/disabled-before-tty.txt" -
fi
# Research fixture: GNOME's GTK notification path delegates app.* actions
# to a D-Bus activatable desktop application. This is only a synthetic
# test app, not a production service or a click simulation.
if [[ "$phase" == before ]]; then
    app_id=org.extstream.NotificationFixture
    mkdir -p "$XDG_DATA_HOME/applications" "$XDG_DATA_HOME/dbus-1/services"
    cat > "$HOME/notification-fixture.js" <<'JS'
const Gio = imports.gi.Gio;
const GLib = imports.gi.GLib;
const app = new Gio.Application({
    application_id: 'org.extstream.NotificationFixture',
    flags: Gio.ApplicationFlags.IS_SERVICE,
    inactivity_timeout: 1000,
});
const action = new Gio.SimpleAction({
    name: 'update',
    parameter_type: new GLib.VariantType('s'),
});
action.connect('activate', (_action, parameter) => {
    if (parameter.deep_unpack() !== 'fixture-candidate')
        throw new Error('Unexpected target');
    GLib.file_set_contents(GLib.build_filenamev([GLib.get_home_dir(),
        'notification-action-received']), parameter.deep_unpack());
});
app.add_action(action);
app.run(['notification-fixture']);
JS
    cat > "$XDG_DATA_HOME/applications/$app_id.desktop" <<DESKTOP
[Desktop Entry]
Type=Application
Name=Extstream notification fixture
Exec=/usr/bin/gjs $HOME/notification-fixture.js
DBusActivatable=true
NoDisplay=true
Icon=software-update-available
DESKTOP
    cat > "$XDG_DATA_HOME/dbus-1/services/$app_id.service" <<SERVICE
[D-BUS Service]
Name=$app_id
Exec=/usr/bin/gjs $HOME/notification-fixture.js
SERVICE
    # The session bus may predate the newly created services directory.
    gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
        --method org.freedesktop.DBus.ReloadConfig
    busctl --user --activatable --no-legend list | grep -F "$app_id"
fi
# The delivery-before scenario deliberately disabled the pointer observer.
# Restore it only for the after phase, after proving the existing in-tree
# sentinel is enabled and clearing any stale protocol files.
if [[ "$phase" == after ]]; then
    test -f "$fixture/extension.js"
    test -f "$fixture/metadata.json"
    gsettings get org.gnome.shell enabled-extensions |
        python3 -c 'import ast,sys; enabled=ast.literal_eval(sys.stdin.read()); assert sys.argv[1] in enabled' "$sentinel"
    rm -f "$HOME/native-ui-request" "$HOME/native-ui-request.tmp" \
        "$HOME/native-ui-go" "$HOME/native-ui-result" "$HOME/native-ui-ready"
    touch "$HOME/native-ui-enabled"
fi
# A typical Shell umask differs from Extstream's private preparation umask.
(umask 022; exec gnome-shell --wayland --headless --virtual-monitor 1024x768 --wayland-display="$WAYLAND_DISPLAY") > "$HOME/registered-shell.log" 2>&1 &
shell_pid=$!
cleanup() {
    status=${1:-$?}
    if declare -F restore_link_fixture >/dev/null; then
        restore_link_fixture || true
    fi
    if [[ -n "${link_mime_snapshot_dir:-}" ]]; then
        gapplication action org.vyachean.Extstream.InstallLink test-close-window >/dev/null 2>&1 || true
        rm -f -- "${link_desktop:-}" "${link_launcher:-}"
        rm -rf -- "${link_app_dir:-}"
        for mime_file in "$XDG_CONFIG_HOME/mimeapps.list" "$XDG_DATA_HOME/applications/mimeapps.list"; do
            snapshot="$link_mime_snapshot_dir/$(test "$mime_file" = "$XDG_CONFIG_HOME/mimeapps.list" && echo config || echo data)"
            if [[ -f "$snapshot" ]]; then
                mkdir -p "$(dirname "$mime_file")"
                cp "$snapshot" "$mime_file"
                cmp "$snapshot" "$mime_file"
            else
                rm -f "$mime_file"
                test ! -e "$mime_file"
            fi
        done
        rm -rf -- "$link_mime_snapshot_dir"
    fi
    trap - EXIT
    if [[ -n "${proxy_pid:-}" ]]; then
        kill "$proxy_pid" 2>/dev/null || true
        wait "$proxy_pid" 2>/dev/null || true
    fi
    kill "$shell_pid" 2>/dev/null || true
    wait "$shell_pid" 2>/dev/null || true
    cat "$HOME/registered-shell.log"
    if ((status != 0)); then
        if [[ -f "$HOME/native-ui-result" ]]; then
            printf '\n--- Native notification UI fixture ---\n'
            cat "$HOME/native-ui-result"
        fi
        if [[ -f "$HOME/native-gjs-probe.log" ]]; then
            printf '\n--- Direct GJS probe ---\n'
            cat "$HOME/native-gjs-probe.log"
        fi
        if [[ -f "$HOME/native-action.log" ]]; then
            printf '\n--- Notification action child ---\n'
            cat "$HOME/native-action.log"
        fi
        if [[ -f "$HOME/native-auto.log" ]]; then
            printf '\n--- Automatic delivery child ---\n'
            cat "$HOME/native-auto.log"
        fi
        journalctl --user -b --no-pager -n 100 -u '*io.github.Vyachean.Extstream*' || true
        journalctl --user -b --no-pager -n 80 --grep='(Extstream|extstream-notification|extstream-action-ci|Gjs)' || true
    fi
    exit "$status"
}
trap cleanup EXIT
ready=false
for ((attempt=0; attempt<60; attempt++)); do
    kill -0 "$shell_pid"
    if busctl --user --timeout=3s --auto-start=no --json=short call org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$sentinel" 2>/dev/null |
        python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["state"]["data"] == 1' 2>/dev/null; then
        ready=true
        break
    fi
    sleep 2
done
test "$ready" = true
if [[ "$phase" == after ]]; then
    observer_ready=false
    for ((attempt=0; attempt<60; attempt++)); do
        kill -0 "$shell_pid"
        if test -s "$HOME/native-ui-ready" &&
            busctl --user --timeout=3s --auto-start=no --json=short call org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$sentinel" 2>/dev/null |
                python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["state"]["data"] == 1' 2>/dev/null; then
            observer_ready=true
            break
        fi
        sleep 1
    done
    test "$observer_ready" = true
fi
# Require the full production doctor observation on the normal user bus.
ready=false
for ((attempt=0; attempt<12; attempt++)); do
    "$HOME/extstream" doctor "$sentinel" > "$HOME/registered-doctor.txt" 2>&1 || true
    if grep -qF 'Shell state: active' "$HOME/registered-doctor.txt"; then
        ready=true
        break
    fi
    kill -0 "$shell_pid"
    sleep 2
done
cat "$HOME/registered-doctor.txt"
test "$ready" = true
grep -F 'Offline session candidate: false' "$HOME/registered-doctor.txt"
# Informational network-free timing: doctor without UUID performs only local
# session/process/bus observations. Never substitute timing for safety checks.
(
    TIMEFORMAT='performance graphical_doctor_wall_seconds=%3R'
    time "$HOME/extstream" doctor > "$HOME/registered-local-doctor.txt"
)
refuse_write() {
    local command="$1"
    if "$HOME/extstream" "$command" "$sentinel" > "$HOME/registered-refusal.txt" 2>&1; then
        echo "Unexpected write authorization in registered Wayland session"
        exit 1
    fi
    cat "$HOME/registered-refusal.txt"
    if [[ "$command" == update ]]; then
        grep -F 'UUID is not registered' "$HOME/registered-refusal.txt"
    else
        grep -F 'Log out of GNOME, close preferences and use a local tty session' "$HOME/registered-refusal.txt"
    fi
}
for command in install update rollback; do
    refuse_write "$command"
done
if [[ "$phase" == before ]]; then
    test ! -e "$XDG_STATE_HOME/extstream"
    # Launch the real stage-2 preferences package in this GNOME 51 session.
    # It was staged before Shell startup so the current process can recognize it.
    companion_uuid=extstream-dev-companion@example.org
    companion_dir="$XDG_DATA_HOME/gnome-shell/extensions/$companion_uuid"
    test ! -e "$XDG_STATE_HOME/extstream/state.json"
    test -r "$companion_dir/metadata.json" && test -r "$companion_dir/config.js"
    python3 - "$companion_dir/metadata.json" "$seed_dir/Cargo.toml" <<'PY'
import json, re, sys
metadata = json.load(open(sys.argv[1]))
manifest = open(sys.argv[2]).read()
match = re.search(r'^version = "([0-9]+)\.([0-9]+)\.([0-9]+)"$', manifest, re.M)
assert match
major, minor, patch = map(int, match.groups())
assert metadata["uuid"] == "extstream-dev-companion@example.org"
assert metadata["version-name"] == match.group(0).split('"')[1]
assert metadata["version"] == major * 1_000_000 + minor * 1_000 + patch
PY
    test -x "$HOME/extstream" && test "$(realpath -e "$HOME/extstream")" = "$HOME/extstream"
    "$HOME/extstream" sources --json | python3 -c 'import json,sys; d=json.load(sys.stdin); assert d == {"format":"extstream-companion-sources","version":1,"sources":[]}'
    ready=false
    for ((attempt=0; attempt<30; attempt++)); do
        if busctl --user --timeout=3s --auto-start=no --json=short call org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$companion_uuid" 2>/dev/null |
            python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["uuid"]["data"] == "extstream-dev-companion@example.org" and d["version"]["data"] == int(sys.argv[1]) and d["state"]["data"] in (1,2,3,4,5,6)' "$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["version"])' "$companion_dir/metadata.json")" 2>/dev/null; then
            ready=true
            break
        fi
        sleep 1
    done
    test "$ready" = true
    printf '%s\n' recognized > "$HOME/companion-recognized"
    fixture_ready=false
    for ((attempt=0; attempt<30; attempt++)); do
        if busctl --user --timeout=3s --auto-start=no --json=short call org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$fixture_uuid" 2>/dev/null |
            python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["uuid"]["data"] == "extstream-companion-fixture@example.org" and d["state"]["data"] in (1,2,3,4,5,6)' 2>/dev/null; then fixture_ready=true; break; fi
        sleep 1
    done
    test "$fixture_ready" = true
    gsettings get org.gnome.shell enabled-extensions > "$HOME/enabled-before-companion.txt"
    launch_empty_preferences "$companion_uuid" 1
    ready=false
    for ((attempt=0; attempt<30; attempt++)); do
        if test -f "$XDG_CONFIG_HOME/extstream-companion-prefs-visible-1"; then
            ready=true
            break
        fi
        test ! -e "$XDG_CONFIG_HOME/extstream-companion-prefs-visible.failed"
        kill -0 "$shell_pid"
        sleep 1
    done
    test "$ready" = true
    grep -Fx visible-empty-state-1 "$XDG_CONFIG_HOME/extstream-companion-prefs-visible-1"
    gsettings get org.gnome.shell enabled-extensions | cmp "$HOME/enabled-before-companion.txt" -
    gsettings get org.gnome.shell disable-user-extensions | cmp "$HOME/disabled-before-tty.txt" -
    test ! -e "$XDG_STATE_HOME/extstream/state.json"

    # Exercise the real companion lifecycle through GNOME's CLI and D-Bus
    # state. Preserve and compare both Shell settings arrays around it.
    gsettings get org.gnome.shell enabled-extensions > "$HOME/enabled-before-companion-lifecycle.txt"
    gsettings get org.gnome.shell disabled-extensions > "$HOME/disabled-before-companion-lifecycle.txt"
    gnome-extensions enable "$companion_uuid"
    ready=false
    for ((attempt=0; attempt<30; attempt++)); do
        if busctl --user --timeout=3s --auto-start=no --json=short call org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$companion_uuid" 2>/dev/null |
            python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["uuid"]["data"] == "extstream-dev-companion@example.org" and d["state"]["data"] == 1'; then
            ready=true; break
        fi
        kill -0 "$shell_pid"
        sleep 1
    done
    test "$ready" = true
    gnome-extensions disable "$companion_uuid"
    ready=false
    for ((attempt=0; attempt<30; attempt++)); do
        if busctl --user --timeout=3s --auto-start=no --json=short call org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$companion_uuid" 2>/dev/null |
            python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["uuid"]["data"] == "extstream-dev-companion@example.org" and d["state"]["data"] in (2,6)'; then
            ready=true; break
        fi
        kill -0 "$shell_pid"
        sleep 1
    done
    test "$ready" = true
    gsettings set org.gnome.shell enabled-extensions "$(cat "$HOME/enabled-before-companion-lifecycle.txt")"
    gsettings set org.gnome.shell disabled-extensions "$(cat "$HOME/disabled-before-companion-lifecycle.txt")"
    gsettings get org.gnome.shell enabled-extensions | cmp "$HOME/enabled-before-companion-lifecycle.txt" -
    gsettings get org.gnome.shell disabled-extensions | cmp "$HOME/disabled-before-companion-lifecycle.txt" -
    if grep -Ei '(error|exception|failed).{0,160}extstream(-dev-companion)?@(vyachean\.github\.io|example\.org)|extstream(-dev-companion)?@(vyachean\.github\.io|example\.org).{0,160}(error|exception|failed)' "$HOME/registered-shell.log"; then
        echo 'Shell logged an error attributable to the companion' >&2
        exit 1
    fi
    test ! -e "$XDG_STATE_HOME/extstream" && test ! -e "$XDG_STATE_HOME/extstream/state.json"
    wait_preferences_closed 1
    launch_empty_preferences "$companion_uuid" 2
    ready=false
    for ((attempt=0; attempt<30; attempt++)); do
        if test -f "$XDG_CONFIG_HOME/extstream-companion-prefs-visible-2"; then ready=true; break; fi
        test ! -e "$XDG_CONFIG_HOME/extstream-companion-prefs-visible.failed"
        kill -0 "$shell_pid"
        sleep 1
    done
    test "$ready" = true
    grep -Fx visible-empty-state-2 "$XDG_CONFIG_HOME/extstream-companion-prefs-visible-2"

    wait_preferences_closed 2
    launch_populated_preferences "$fixture_uuid"
    grep -Fx ui-slow-apply-single-invocation "$XDG_CONFIG_HOME/extstream-companion-populated"
    grep -Fx populated-fixture-unmapped-after-completion "$XDG_CONFIG_HOME/extstream-companion-populated-closed"
    grep -Fx ui-source-scenario-complete "$XDG_CONFIG_HOME/extstream-companion-populated-source"
    grep -Fx source-calls-27 "$XDG_CONFIG_HOME/extstream-companion-populated-source"
    grep -Fx 'phase 19' "$XDG_CONFIG_HOME/extstream-companion-populated-phase"

    link_mime_snapshot_dir="$HOME/extstream-link-mime-snapshot"
    mkdir -m 0700 "$link_mime_snapshot_dir"
    for mime_file in "$XDG_CONFIG_HOME/mimeapps.list" "$XDG_DATA_HOME/applications/mimeapps.list"; do
        name=config
        test "$mime_file" = "$XDG_CONFIG_HOME/mimeapps.list" || name=data
        test ! -f "$mime_file" || cp "$mime_file" "$link_mime_snapshot_dir/$name"
    done
    python3 -I - "$XDG_CONFIG_HOME/mimeapps.list" <<'PYMIMESEED'
import pathlib, sys
path = pathlib.Path(sys.argv[1])
text = path.read_text() if path.exists() else ''
key = 'x-scheme-handler/extstream-fixture=org.gnome.Software.desktop;'
assert key not in text
section = '[Added Associations]'
if section not in text:
    text = text.rstrip() + ('\n\n' if text.strip() else '') + section + '\n' + key + '\n'
else:
    start = text.index(section) + len(section)
    end = text.find('\n[', start)
    if end < 0:
        end = len(text)
    text = text[:end].rstrip() + '\n' + key + '\n' + text[end:]
path.write_text(text)
PYMIMESEED
    link_before_state=$(sha256sum "$XDG_STATE_HOME/extstream/state.json" 2>/dev/null || true)
    if timeout --kill-after=1s 10s env DBUS_SYSTEM_BUS_ADDRESS=invalid \
        "$HOME/extstream" open-install-link 'extstream://install/github/example/repo?extra' \
        >"$HOME/extstream-link-invalid.stdout" 2>"$HOME/extstream-link-invalid.stderr"; then
        link_invalid_status=0
    else
        link_invalid_status=$?
    fi
    test "$link_invalid_status" = 1 || {
        echo "Malformed link with invalid system bus exited $link_invalid_status (expected CLI status 1, not timeout)" >&2
        echo 'stdout (first 8192 bytes):' >&2
        head -c 8192 "$HOME/extstream-link-invalid.stdout" >&2 || true
        echo 'stderr (first 8192 bytes):' >&2
        head -c 8192 "$HOME/extstream-link-invalid.stderr" >&2 || true
        exit 1
    }
    if ! grep -Fq 'Open a canonical extstream://install/github/OWNER/REPOSITORY link' "$HOME/extstream-link-invalid.stderr" || \
        grep -Fq 'Could not display the Extstream link error window' "$HOME/extstream-link-invalid.stderr"; then
        echo 'Malformed link did not report the expected parser error cleanly' >&2
        echo 'stdout (first 8192 bytes):' >&2
        head -c 8192 "$HOME/extstream-link-invalid.stdout" >&2 || true
        echo 'stderr (first 8192 bytes):' >&2
        head -c 8192 "$HOME/extstream-link-invalid.stderr" >&2 || true
        exit 1
    fi
    link_app_dir="$HOME/extstream-standalone-link-app"
    link_launcher="$HOME/.local/bin/extstream-link-launcher"
    link_desktop="$XDG_DATA_HOME/applications/org.vyachean.Extstream.InstallLink.desktop"
    test ! -e "$link_desktop" && test ! -e "$link_launcher" && test ! -e "$link_app_dir"
    rm -f "$HOME/extstream-link-launcher-argv.log" "$HOME/extstream-link-app.log"
    test ! -e "$HOME/extstream-link-captures"
    mkdir -p "$link_app_dir" "$(dirname "$link_launcher")" "$XDG_DATA_HOME/applications"
    cp "$seed_dir/companion/install-link-app.js" "$seed_dir/companion/install-link.js" \
        "$seed_dir/companion/preferences-ui.js" "$seed_dir/companion/preferences-ui-composition.js" "$seed_dir/companion/preferences-ui-controls.js" "$seed_dir/companion/preferences-ui-lifecycle.js" "$seed_dir/companion/preferences-window-lifecycle.js" "$seed_dir/companion/preferences-refresh.js" "$seed_dir/companion/preferences-source-list.js" "$seed_dir/companion/preferences-source-flow.js" "$seed_dir/companion/preferences-source-review.js" "$seed_dir/companion/preferences-operation.js" "$seed_dir/companion/preferences-presentation.js" "$seed_dir/companion/preferences-overview.js" "$seed_dir/companion/preferences-add-view.js" "$seed_dir/companion/preferences-install-flow.js" "$seed_dir/companion/preferences-source-view.js" "$seed_dir/companion/client.js" "$seed_dir/companion/client-io.js" "$seed_dir/companion/client-flags.js" "$seed_dir/companion/client-process.js" "$seed_dir/companion/client-trust.js" "$seed_dir/companion/client-errors.js" "$seed_dir/companion/client-operations.js" "$seed_dir/companion/client-sources.js" "$seed_dir/companion/client-json.js" "$seed_dir/companion/client-views.js" "$seed_dir/companion/client-review.js" "$link_app_dir/"
    cp "$seed_dir/scripts/install-link-test-app.js" "$link_app_dir/install-link-test-app.js"
    printf 'export const executablePath = %s;\n' "$(python3 -c 'import json,sys; print(json.dumps(sys.argv[1]))' "$test_binary")" > "$link_app_dir/config.js"
    cat > "$link_launcher" <<'SHLAUNCH'
#!/usr/bin/env bash
set -eu
printf '%s\n' "$#" "$@" >> "$HOME/extstream-link-launcher-argv.log"
if EXTSTREAM_LINK_CAPTURE_DIR="$HOME/extstream-link-captures" \
    gjs -m "$HOME/extstream-standalone-link-app/install-link-test-app.js" "$@" >> "$HOME/extstream-link-app.log" 2>&1; then
    app_status=0
else
    app_status=$?
fi
printf 'EXTSTREAM_INSTALL_LINK_PROCESS_EXIT status=%s\n' "$app_status" >> "$HOME/extstream-link-app.log"
exit "$app_status"
SHLAUNCH
    chmod 0755 "$link_launcher"
    test -f "$link_launcher" && test ! -L "$link_launcher" && test -x "$link_launcher" && test -O "$link_launcher"
    test "$(realpath -e "$link_launcher")" = "$link_launcher"
    gjs -m "$seed_dir/scripts/test-install-link.js" --write-desktop "$link_desktop" "$link_launcher"
    chmod 0644 "$link_desktop"
    invalid_launch_log="$HOME/extstream-link-invalid-launch.log"
    if gjs -m "$link_app_dir/install-link-app.js" \
        'extstream://install/github/%2e%2e/repository' >"$invalid_launch_log" 2>&1; then
        echo 'Standalone entry accepted an invalid raw URI argument' >&2
        exit 1
    else
        invalid_launch_status=$?
    fi
    test "$invalid_launch_status" = 2
    ! grep -Eq 'EXTSTREAM_INSTALL_LINK_WINDOW_MAPPED|EXTSTREAM_INSTALL_LINK_TARGET' "$invalid_launch_log"
    gio mime x-scheme-handler/extstream org.vyachean.Extstream.InstallLink.desktop
    test "$(gio mime x-scheme-handler/extstream | grep -F 'Default application for' | grep -F 'org.vyachean.Extstream.InstallLink.desktop' | wc -l)" -ge 1
    grep -Fx 'x-scheme-handler/extstream-fixture=org.gnome.Software.desktop;' "$XDG_CONFIG_HOME/mimeapps.list"
    link_uri=extstream://install/github/link-prototype/repository
    link_preflight_uri=extstream://install/github/link-prototype/preflight
    # Prove that the exact trusted launcher and app can initialize and map in
    # this session before asking GIO to resolve and dispatch the default URI.
    preflight_state=$(cat "$HOME/extstream-companion-fixture-state")
    preflight_applies=$(cat "$HOME/extstream-companion-apply-count")
    "$link_launcher" "$link_preflight_uri" > "$HOME/extstream-link-preflight-stdout.log" \
        2> "$HOME/extstream-link-preflight-stderr.log" &
    link_preflight_pid=$!
    link_preflight_status=running
    for ((attempt=0; attempt<30; attempt++)); do
        [[ -f "$HOME/extstream-link-app.log" ]] && grep -Fq EXTSTREAM_INSTALL_LINK_WINDOW_MAPPED "$HOME/extstream-link-app.log" && break
        sleep 1
    done
    if [[ ! -f "$HOME/extstream-link-app.log" ]] || ! grep -Fxq EXTSTREAM_INSTALL_LINK_WINDOW_MAPPED "$HOME/extstream-link-app.log" ||
        ! grep -Fxq "EXTSTREAM_INSTALL_LINK_RAW_URI $link_preflight_uri" "$HOME/extstream-link-app.log" ||
        ! grep -Fxq "EXTSTREAM_INSTALL_LINK_TARGET https://github.com/link-prototype/preflight" "$HOME/extstream-link-app.log"; then
        printf 'Standalone direct-launch preflight failed: status=%s\n' "$link_preflight_status" >&2
        cat "$HOME/extstream-link-preflight-stdout.log" "$HOME/extstream-link-preflight-stderr.log" >&2 || true
        cat "$HOME/extstream-link-app.log" >&2 || true
        pkill -TERM -P "$link_preflight_pid" 2>/dev/null || true
        kill "$link_preflight_pid" 2>/dev/null || true
        wait "$link_preflight_pid" 2>/dev/null || true
        exit 1
    fi
    printf '1\n%s\n' "$link_preflight_uri" | cmp - "$HOME/extstream-link-launcher-argv.log"
    gapplication action org.vyachean.Extstream.InstallLink test-close-window
    if wait "$link_preflight_pid"; then
        link_preflight_status=0
    else
        link_preflight_status=$?
    fi
    test "$link_preflight_status" = 0
    for ((attempt=0; attempt<30; attempt++)); do
        grep -Fxq 'EXTSTREAM_INSTALL_LINK_PROCESS_EXIT status=0' "$HOME/extstream-link-app.log" && break
        sleep 1
    done
    grep -Fx 'EXTSTREAM_INSTALL_LINK_PROCESS_EXIT status=0' "$HOME/extstream-link-app.log"
    test "$(cat "$HOME/extstream-companion-fixture-state")" = "$preflight_state"
    test "$(cat "$HOME/extstream-companion-apply-count")" = "$preflight_applies"
    ! pgrep -u "$(id -u)" -f 'extstream-standalone-link-app/install-link-test-app.js'
    rm -f "$HOME/extstream-link-launcher-argv.log" "$HOME/extstream-link-app.log"
    link_fixture_snapshot_dir="$HOME/extstream-link-fixture-snapshot"
    mkdir -m 0700 "$link_fixture_snapshot_dir"
    for fixture_name in state apply-count ui-argv ui-stdin preview.json fixture-scenario; do
        fixture_path="$HOME/extstream-companion-${fixture_name}"
        test "$fixture_name" = preview.json && fixture_path="$HOME/extstream-companion-preview.json"
        if [[ -f "$fixture_path" ]]; then
            cp "$fixture_path" "$link_fixture_snapshot_dir/$fixture_name"
            : > "$link_fixture_snapshot_dir/$fixture_name.present"
        fi
    done
    restore_link_fixture() {
        local fixture_name fixture_path
        for fixture_name in state apply-count ui-argv ui-stdin preview.json fixture-scenario; do
            fixture_path="$HOME/extstream-companion-${fixture_name}"
            test "$fixture_name" = preview.json && fixture_path="$HOME/extstream-companion-preview.json"
            if [[ -f "$link_fixture_snapshot_dir/$fixture_name.present" ]]; then
                cp "$link_fixture_snapshot_dir/$fixture_name" "$fixture_path"
            else
                rm -f "$fixture_path"
            fi
        done
    }
    trap 'link_fixture_status=$?; restore_link_fixture || true; printf "Graphical fixture failed: status=%s file=%s line=%s command=%s\n" "$link_fixture_status" "${BASH_SOURCE[0]}" "$LINENO" "$BASH_COMMAND" >&2' ERR
    python3 - "$HOME/extstream-companion-preview.json" <<'PYLINKSEED'
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
preview = json.loads(path.read_text())
preview["repository_url"] = "https://github.com/link-prototype/repository"
preview["release_tag"] = "<link-v1>&"
path.write_text(json.dumps(preview) + "\n")
PYLINKSEED
    printf 'success\n' > "$HOME/extstream-companion-fixture-scenario"
    before_link_state=$(cat "$HOME/extstream-companion-fixture-state")
    before_link_applies=$(cat "$HOME/extstream-companion-apply-count")
    if gio open "$link_uri" > "$HOME/extstream-link-gio-open.stdout" 2> "$HOME/extstream-link-gio-open.stderr"; then
        link_gio_status=0
    else
        link_gio_status=$?
    fi
    for ((attempt=0; attempt<60; attempt++)); do
        [[ -f "$HOME/extstream-link-app.log" ]] && grep -Fq EXTSTREAM_INSTALL_LINK_WINDOW_MAPPED "$HOME/extstream-link-app.log" && break
        sleep 1
    done
    if [[ ! -f "$HOME/extstream-link-app.log" ]] ||
        ! grep -Fxq EXTSTREAM_INSTALL_LINK_WINDOW_MAPPED "$HOME/extstream-link-app.log" ||
        ! grep -Fxq "EXTSTREAM_INSTALL_LINK_RAW_URI $link_uri" "$HOME/extstream-link-app.log" ||
        [[ "$link_gio_status" != 0 ]]; then
        printf 'GIO standalone dispatch failed: gio-open-status=%s\n' "$link_gio_status" >&2
        printf 'Selected desktop file: %s\n' "$link_desktop" >&2
        cat "$link_desktop" >&2 || true
        printf 'GIO default resolution:\n' >&2
        gio mime x-scheme-handler/extstream >&2 || true
        printf 'GIO stdout:\n' >&2
        cat "$HOME/extstream-link-gio-open.stdout" >&2 || true
        printf 'GIO stderr:\n' >&2
        cat "$HOME/extstream-link-gio-open.stderr" >&2 || true
        printf 'Launcher argv log (%s):\n' "$HOME/extstream-link-launcher-argv.log" >&2
        cat "$HOME/extstream-link-launcher-argv.log" >&2 || true
        printf 'App log (%s):\n' "$HOME/extstream-link-app.log" >&2
        cat "$HOME/extstream-link-app.log" >&2 || true
        printf 'Session environment:\n' >&2
        for env_name in HOME XDG_DATA_HOME XDG_CONFIG_HOME XDG_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS WAYLAND_DISPLAY; do
            printf '%s=%s\n' "$env_name" "${!env_name-<unset>}" >&2
        done
        printf 'App DBus name owner:\n' >&2
        gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
            --method org.freedesktop.DBus.NameHasOwner org.vyachean.Extstream.InstallLink >&2 || true
        printf 'Recent user journal:\n' >&2
        journalctl --user -b --since '-3 minutes' --no-pager -o cat >&2 || true
        exit 1
    fi
    grep -Fx 'EXTSTREAM_INSTALL_LINK_WINDOW_MAPPED' "$HOME/extstream-link-app.log"
    grep -Fx "EXTSTREAM_INSTALL_LINK_RAW_URI $link_uri" "$HOME/extstream-link-app.log"
    gapplication action org.vyachean.Extstream.InstallLink test-capture-review
    link_capture_complete() {
        local capture_dir="$1" app_log="$2" name
        [[ -f "$app_log" ]] && grep -Fq EXTSTREAM_INSTALL_LINK_REVIEW_CAPTURE_COMPLETE "$app_log" || return 1
        for name in standalone-link-compact standalone-link-narrow standalone-link-dark; do
            [[ -f "$capture_dir/$name.png" && -f "$capture_dir/$name.json" ]] || return 1
        done
    }
    link_capture_terminal() {
        local app_log="$1"
        [[ -f "$app_log" ]] || return 1
        grep -Fq EXTSTREAM_INSTALL_LINK_CAPTURE_FAILED "$app_log" ||
            grep -Fq EXTSTREAM_INSTALL_LINK_PROCESS_EXIT "$app_log"
    }
    for ((attempt=0; attempt<90; attempt++)); do
        if link_capture_complete "$HOME/extstream-link-captures" "$HOME/extstream-link-app.log"; then
            break
        fi
        if link_capture_terminal "$HOME/extstream-link-app.log"; then
            break
        fi
        sleep 1
    done
    if ! link_capture_complete "$HOME/extstream-link-captures" "$HOME/extstream-link-app.log"; then
        printf 'Standalone GTK capture did not complete within 90 seconds: marker=%s terminal=%s process_state=%s\n' \
            "$(grep -Fq EXTSTREAM_INSTALL_LINK_REVIEW_CAPTURE_COMPLETE "$HOME/extstream-link-app.log" && echo present || echo missing)" \
            "$(grep -Fq EXTSTREAM_INSTALL_LINK_CAPTURE_FAILED "$HOME/extstream-link-app.log" && echo capture-failed ||
                grep -Fq EXTSTREAM_INSTALL_LINK_PROCESS_EXIT "$HOME/extstream-link-app.log" && echo process-exited || echo none)" \
            "$(pgrep -u "$(id -u)" -af 'extstream-standalone-link-app/install-link-test-app.js' || echo not-running)" >&2
        for capture_name in standalone-link-compact.png standalone-link-compact.json standalone-link-narrow.png \
            standalone-link-narrow.json standalone-link-dark.png standalone-link-dark.json; do
            [[ -f "$HOME/extstream-link-captures/$capture_name" ]] || printf 'Missing capture artifact: %s\n' "$capture_name" >&2
        done
        printf 'Standalone GTK app log:\n' >&2
        cat "$HOME/extstream-link-app.log" >&2 || true
        exit 1
    fi
    python3 -I - "$HOME/extstream-link-captures" <<'PYLINKVISUAL'
from PIL import Image
import hashlib, json, pathlib, sys
root = pathlib.Path(sys.argv[1])
names = ('standalone-link-compact', 'standalone-link-narrow', 'standalone-link-dark')
records = {name: json.loads((root / (name + '.json')).read_text()) for name in names}
for name in names:
    image_path = root / (name + '.png')
    raw = image_path.read_bytes()
    image = Image.open(image_path).convert('RGB')
    assert image.getbbox() is not None, name + ' screenshot is blank'
    record = records[name]
    assert image.size == (record['width'], record['height']) and record['height'] > 0, name + ' screenshot dimensions differ'
    assert hashlib.sha256(raw).hexdigest() == record['sha256'], name + ' screenshot hash differs from manifest'
    assert record['repository_url'] == 'https://github.com/link-prototype/repository'
    assert record['release_tag'] == '<link-v1>&' and record['review_visible'] is True
assert records['standalone-link-compact']['width'] > 450
assert records['standalone-link-narrow']['width'] <= 450
assert records['standalone-link-dark']['dark'] is True
assert len({(root / (name + '.png')).read_bytes() for name in names}) == 3
print('Standalone GTK screenshot evidence: ' + ', '.join(f'{name}={records[name]["width"]}x{records[name]["height"]},dark={records[name]["dark"]}' for name in names))
PYLINKVISUAL
    printf '2\nopen-install-link\n%s\n' "$link_uri" | cmp - "$HOME/extstream-link-launcher-argv.log"
    test "$(cat "$HOME/extstream-companion-fixture-state")" = "$before_link_state"
    test "$(cat "$HOME/extstream-companion-apply-count")" = "$before_link_applies"
    gapplication action org.vyachean.Extstream.InstallLink test-cancel-review
    for ((attempt=0; attempt<20; attempt++)); do
        grep -Fq -- '--preview-json' "$HOME/extstream-companion-ui-argv" && break
        sleep 1
    done
    printf 'install\nhttps://github.com/link-prototype/repository\n--preview-json\n' |
        cmp - "$HOME/extstream-companion-ui-argv"
    for ((attempt=0; attempt<20; attempt++)); do
        grep -Fq EXTSTREAM_INSTALL_LINK_REVIEW_CANCELLED "$HOME/extstream-link-app.log" && break
        sleep 1
    done
    grep -Fx EXTSTREAM_INSTALL_LINK_REVIEW_CANCELLED "$HOME/extstream-link-app.log"
    test "$(cat "$HOME/extstream-companion-fixture-state")" = "$before_link_state"
    test "$(cat "$HOME/extstream-companion-apply-count")" = "$before_link_applies"
    # A second real handler activation must be delivered to the already-running
    # app after cancelling its first release review, and must be refused without
    # changing that target or fixture state.
    gio open extstream://install/github/link-prototype/second
    for ((attempt=0; attempt<20; attempt++)); do
        grep -Fq EXTSTREAM_INSTALL_LINK_SECOND_LINK_REFUSED "$HOME/extstream-link-app.log" && break
        sleep 1
    done
    grep -Fx EXTSTREAM_INSTALL_LINK_SECOND_LINK_REFUSED "$HOME/extstream-link-app.log"
    test "$(grep -Fc 'EXTSTREAM_INSTALL_LINK_TARGET https://github.com/link-prototype/repository' "$HOME/extstream-link-app.log")" = 1
    ! grep -Fq 'EXTSTREAM_INSTALL_LINK_TARGET https://github.com/link-prototype/second' "$HOME/extstream-link-app.log"
    test "$(cat "$HOME/extstream-companion-fixture-state")" = "$before_link_state"
    gapplication action org.vyachean.Extstream.InstallLink test-apply-notify
    for ((attempt=0; attempt<60; attempt++)); do
        grep -Fq EXTSTREAM_INSTALL_LINK_APPLY_COMPLETE "$HOME/extstream-link-app.log" && break
        grep -Fq EXTSTREAM_INSTALL_LINK_APPLY_FAILED "$HOME/extstream-link-app.log" && break
        sleep 1
    done
    test "$(cat "$HOME/extstream-companion-fixture-state")" = applied:notify
    test "$(cat "$HOME/extstream-companion-apply-count")" = "$((before_link_applies + 1))"
    grep -Fx EXTSTREAM_INSTALL_LINK_APPLY_COMPLETE "$HOME/extstream-link-app.log"
    printf 'install\nhttps://github.com/link-prototype/repository\n--apply-json\nnotify\n' |
        cmp - "$HOME/extstream-companion-ui-argv"
    python3 - "$HOME/extstream-companion-preview.json" "$HOME/extstream-companion-ui-stdin" <<'PYLINKAPPLY'
import json, pathlib, sys
preview = json.loads(pathlib.Path(sys.argv[1]).read_text())
stdin = pathlib.Path(sys.argv[2]).read_text()
assert stdin == json.dumps(preview, separators=(",", ":")) + "\n", "apply stdin differs from reviewed preview"
assert preview["repository_url"] == "https://github.com/link-prototype/repository"
assert preview["release_tag"] == "<link-v1>&"
PYLINKAPPLY
    # Canonical Shell preferences remain independently launchable beside the
    # standalone review; closing it is the no-consent/cancel outcome.
    launch_empty_preferences "$companion_uuid" 3
    wait_preferences_closed 3
    test "$(grep -Fc 'EXTSTREAM_INSTALL_LINK_TARGET https://github.com/link-prototype/repository' "$HOME/extstream-link-app.log")" = 1
    gapplication action org.vyachean.Extstream.InstallLink test-close-window
    for ((attempt=0; attempt<20; attempt++)); do
        [[ "$(grep -Fc 'EXTSTREAM_INSTALL_LINK_PROCESS_EXIT status=0' "$HOME/extstream-link-app.log" || true)" -ge 2 ]] && break
        sleep 1
    done
    test "$(grep -Fc 'EXTSTREAM_INSTALL_LINK_PROCESS_EXIT status=0' "$HOME/extstream-link-app.log")" -ge 2
    test "$(cat "$HOME/extstream-companion-fixture-state")" = applied:notify
    test "$(cat "$HOME/extstream-companion-apply-count")" = "$((before_link_applies + 1))"
    restore_link_fixture
    test -s "$HOME/extstream-link-app.log"
    sleep 1
    # Opaque fixture text must stay plain: a markup or Pango warning naming it is a failure.
    journalctl --user -b --no-pager -o cat > "$HOME/registered-$phase-journal.txt"
    test -s "$HOME/registered-$phase-journal.txt"
    if grep -Ei 'opaque.*(markup|pango)|(markup|pango).*opaque' "$HOME/registered-$phase-journal.txt" "$HOME/registered-shell.log"; then
        echo 'Preferences logged an opaque markup warning' >&2
        exit 1
    fi
    printf 'populated-rows\nrefresh-error-retained\nretry-replaced-rows\nui-cancel-edit-no-apply\nui-preview-canonical\nui-notify-exact\nui-auto-exact\nui-preview-refused-retained\nui-preview-malformed-retained\nui-identity-refused-no-retry\nui-partial-failure-no-retry\nui-mismatched-result-no-retry\nui-slow-preview-cancel\nui-slow-apply-single-invocation\n' |
        cmp - "$XDG_CONFIG_HOME/extstream-companion-populated"
    test ! -e "$XDG_CONFIG_HOME/extstream-companion-populated.failed"
    ! pgrep -u "$(id -u)" -f "bash $test_binary"
    gsettings get org.gnome.shell enabled-extensions | cmp "$HOME/enabled-before-companion.txt" -

    # A disabled extension in a running Shell is still not safe to replace.
    gnome-extensions disable "$sentinel"
    ready=false
    for ((attempt=0; attempt<30; attempt++)); do
        if busctl --user --timeout=3s --auto-start=no --json=short call org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$sentinel" 2>/dev/null |
            python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["state"]["data"] in (2,6)' 2>/dev/null; then
            ready=true
            break
        fi
        sleep 2
    done
    test "$ready" = true
    refuse_write update
    gnome-extensions enable "$sentinel"
    gnome-extensions prefs "$sentinel"
    ready=false
    for ((attempt=0; attempt<30; attempt++)); do
        if test -f "$XDG_CONFIG_HOME/extstream-prefs-opened" &&
            busctl --user --json=short call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus NameHasOwner s org.gnome.Shell.Extensions |
            python3 -c 'import json,sys; assert json.load(sys.stdin)["data"] == [True]'; then
            ready=true
            break
        fi
        sleep 2
    done
    test "$ready" = true
    grep -Fx opened "$XDG_CONFIG_HOME/extstream-prefs-opened"
    refuse_write update
    test ! -e "$XDG_STATE_HOME/extstream"
    gsettings get org.gnome.shell enabled-extensions | cmp "$HOME/enabled-before-tty.txt" -
    gsettings get org.gnome.shell disable-user-extensions | cmp "$HOME/disabled-before-tty.txt" -

    # Observe GNOME accepting a real actionable GTK notification, with
    # the target application initially absent from the bus. Then exercise
    # the exact standard application activation endpoint used by Shell.
    # This verifies on-demand activation, not a physical click.
    app_id=org.extstream.NotificationFixture
    app_path=/org/extstream/NotificationFixture
    test ! -e "$HOME/notification-action-received"
    busctl --user --json=short call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus NameHasOwner s "$app_id" |
        python3 -c 'import json,sys; sys.exit(json.load(sys.stdin)["data"] != [False])'
    gdbus call --session --dest org.gtk.Notifications --object-path /org/gtk/Notifications \
        --method org.gtk.Notifications.AddNotification "$app_id" fixture \
        "{'title': <'Extstream fixture update'>, 'body': <'Synthetic candidate'>, 'buttons': <[{'label': <'Update'>, 'action': <'app.update'>, 'target': <'fixture-candidate'>}]>}"
    test ! -e "$HOME/notification-action-received"
    gdbus call --session --dest "$app_id" --object-path "$app_path" \
        --method org.freedesktop.Application.ActivateAction update "[<'fixture-candidate'>]" "{}"
    grep -Fx fixture-candidate "$HOME/notification-action-received"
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
    gdbus call --session --dest org.gtk.Notifications --object-path /org/gtk/Notifications \
        --method org.gtk.Notifications.RemoveNotification "$app_id" fixture
    rm "$XDG_DATA_HOME/applications/$app_id.desktop" "$XDG_DATA_HOME/dbus-1/services/$app_id.service" "$HOME/notification-fixture.js"
    echo "Native notification action endpoint activated on demand and exited"
    # Research only: trusted synthetic ZIPs, actual GNOME tool and real
    # Shell. Do not expose any new production mutation policy yet.
    native_zip="$HOME/native-fresh.zip"
    invalid_zip="$HOME/native-invalid.zip"
    python3 - "$native_zip" "$native_fresh" "$invalid_zip" "$native_invalid" <<'PY'
import json, sys, zipfile
for path, uuid, invalid in ((sys.argv[1], sys.argv[2], False),
                            (sys.argv[3], sys.argv[4], True)):
    with zipfile.ZipFile(path, "w") as archive:
        archive.writestr("metadata.json", json.dumps({
            "uuid": uuid, "name": "Native CI fixture", "description": "Synthetic only",
            "shell-version": ["51"], "version": 1,
        }))
        archive.writestr("extension.js", """import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
export default class Fixture extends Extension { enable() {} disable() {} }
""")
        if invalid:
            archive.writestr("schemas/broken.gschema.xml", "<broken")
PY
    test ! -e "$fresh_tree"
    gnome-extensions install --print-uuid "$native_zip" | grep -Fx "$native_fresh"
    test -f "$fresh_tree/extension.js"
    test -f "$fresh_tree/metadata.json"
    echo "native fresh ZIP installed on disk during Wayland"
    # The CLI may write files without registering them in the running Shell.
    # Observe, rather than assert an unproven recognition capability.
    busctl --user --timeout=3s --auto-start=no --json=short call org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions ListExtensions |
        python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; print("native fresh UUID recognized in same Shell:", sys.argv[1] in d)' "$native_fresh"
    sha256sum "$fresh_tree/metadata.json" "$fresh_tree/extension.js" > "$HOME/native-fresh.sha256"
    if gnome-extensions install "$native_zip"; then
        echo "Unexpected overwrite without --force"
        exit 1
    fi
    sha256sum -c "$HOME/native-fresh.sha256"
    if gnome-extensions install "$invalid_zip"; then
        echo "Unexpected successful installation with invalid schema"
        exit 1
    fi
    invalid_tree="$XDG_DATA_HOME/gnome-shell/extensions/$native_invalid"
    if [[ -d "$invalid_tree" ]]; then
        echo "native failed schema compilation left installed files"
        # Only the known disposable synthetic fixture is removed.
        rm -rf -- "$invalid_tree"
    else
        echo "native failed schema compilation left no installed directory"
    fi

    # Production delivery core, synthetic source/ZIP, isolated registry.
    test "$(gsettings get org.gnome.shell allow-extension-installation)" = true
    test ! -e "$native_pending"
    XDG_STATE_HOME="$HOME/native-delivery-state" EXTSTREAM_NATIVE_DELIVERY_PHASE=before \
        "$HOME/host-test" --ignored --exact host_native_delivery_fingerprint --nocapture
    # Exercise the real background CLI with no network-eligible source.
    # A missing queue with an unchanged old tree must fail the oneshot
    # and notify once; restored exact pending state must succeed.
    native_state="$HOME/native-delivery-state"
    native_registry="$native_state/extstream/state.json"
    sha256sum "$native_registry" > "$HOME/native-conflict-state.sha256"
    mv "$native_pending" "$HOME/native-conflict-queue"
    for attempt in first second; do
        if XDG_STATE_HOME="$native_state" "$HOME/extstream" background-check > "$HOME/native-conflict-$attempt.log" 2>&1; then
            echo "Unexpected successful reconciliation of a missing queue"
            exit 1
        fi
        grep -F 'Native delivery reconciliation incomplete' "$HOME/native-conflict-$attempt.log"
        sha256sum -c "$HOME/native-conflict-state.sha256"
    done
    grep -F 'Desktop notification acknowledged delivery conflicts.' "$HOME/native-conflict-first.log"
    if grep -F 'Desktop notification acknowledged delivery conflicts.' "$HOME/native-conflict-second.log"; then
        echo "Duplicate acknowledged conflict notification"
        exit 1
    fi
    mv "$HOME/native-conflict-queue" "$native_pending"
    XDG_STATE_HOME="$native_state" "$HOME/extstream" background-check
    sha256sum -c "$HOME/native-conflict-state.sha256"
    python3 - "$native_state/extstream/background.json" <<'PY'
import json, sys
assert not json.load(open(sys.argv[1])).get("delivery_warnings")
PY
    echo "Background conflict fails without network, deduplicates warning, and recovers when pending restored"
    python3 - "$fixture/metadata.json" <<'PY'
import json, sys
assert json.load(open(sys.argv[1]))["version"] == 1
PY
    test ! -e "$fixture/native-update-marker"
    busctl --user --timeout=3s --auto-start=no --json=short call org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$sentinel" |
        python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["state"]["data"] == 1 and d["version"]["data"] == 1'
    echo "native pending version 2 prepared while version 1 remained active"
    # Real URL installation in the registered graphical session. Do not
    # execute downloaded extension code: remove the tree from scan paths
    # before the next startup. TTY tests still use their own synthetic tree.
    url=https://github.com/Vyachean/gnome-extension-transcode-searchapp
    # RepositoryUrl normalizes both owner and repository to lowercase.
    normalized_url=https://github.com/vyachean/gnome-extension-transcode-searchapp
    installed="$XDG_DATA_HOME/gnome-shell/extensions/$local_update"
    live_extstream() {
        local token output attempt status
        token=$(cat "$HOME/.extstream-ci-token")
        if [[ ${1:-} != install && ${1:-} != register ]]; then
            EXTSTREAM_GITHUB_TOKEN="$token" "$HOME/extstream" "$@"
            return
        fi
        output=$(mktemp "$HOME/extstream-live.XXXXXX")
        for attempt in 1 2 3; do
            if EXTSTREAM_GITHUB_TOKEN="$token" "$HOME/extstream" "$@" >"$output" 2>&1; then
                cat "$output"
                rm -f -- "$output"
                return 0
            else
                status=$?
            fi
            cat "$output"
            if ! grep -Fq 'GitHub request failed (network or HTTP transport error)' "$output" || (( attempt == 3 )); then
                rm -f -- "$output"
                return "$status"
            fi
            printf 'Live GitHub transport failure; retry attempt %d/2 at %s\n' "$attempt" "$(date -u +'%Y-%m-%dT%H:%M:%SZ')" >&2
            printf 'GitHub diagnostic probe (HTTP status, seconds): ' >&2
            curl -sS -o /dev/null -w '%{http_code} %{time_total}\n' \
                -H "Authorization: Bearer $token" \
                https://api.github.com/rate_limit >&2 || true
            sleep 2
        done
        rm -f -- "$output"
    }
    # Register the production handler with a stable executable symlink, as
    # for a package-manager upgrade. The descriptor will never be edited
    # after registration. Only this disposable fixture's symlink is switched.
    action_bin="$HOME/native-ci-bin"
    mkdir -m 0700 "$action_bin"
    ln -s "$HOME/extstream" "$action_bin/extstream"
    export PATH="$action_bin:$PATH"
    test ! -e "$installed"
    live_extstream install "$url" --dry-run > "$HOME/native-install-preview.log"
    grep -F 'Extension: ' "$HOME/native-install-preview.log"
    grep -Fx "Source: $normalized_url" "$HOME/native-install-preview.log"
    grep -F 'Repository ID: ' "$HOME/native-install-preview.log"
    grep -F 'Release ID: ' "$HOME/native-install-preview.log"
    grep -F 'SHA-256: ' "$HOME/native-install-preview.log"
    if [[ -e "$registry" ]]; then
        preview_registry_before="present:$(sha256sum "$registry")"
    else
        preview_registry_before=absent
    fi
    preview_lock="$XDG_STATE_HOME/extstream/state.lock"
    if [[ -e "$preview_lock" ]]; then
        preview_lock_before="present:$(sha256sum "$preview_lock")"
    else
        preview_lock_before=absent
    fi
    preview_enabled_before=$(gsettings get org.gnome.shell enabled-extensions)
    preview_disabled_before=$(gsettings get org.gnome.shell disabled-extensions)
    preview_staging="$XDG_DATA_HOME/extstream/$local_update/staging"
    preview_staging_state() {
        local path="$1"
        if [[ -e "$path" ]]; then
            test -d "$path" || return 1
            test -z "$(find "$path" -mindepth 1 -maxdepth 1 -print -quit)" || return 1
            printf 'present:%s\n' "$(stat -c '%d:%i:%a' -- "$path")"
        else
            printf 'absent\n'
        fi
    }
    preview_state_snapshot() {
        python3 - "$XDG_STATE_HOME/extstream" <<'PY'
import hashlib, pathlib, sys
root=pathlib.Path(sys.argv[1])
if not root.exists():
    print('absent')
    raise SystemExit
assert root.is_dir(), root
parts=['present']
for path in sorted(root.rglob('*')):
    rel=path.relative_to(root).as_posix()
    if path.is_symlink():
        value='symlink:'+str(path.readlink())
    elif path.is_dir():
        value='dir'
    elif path.is_file():
        value='file:'+hashlib.sha256(path.read_bytes()).hexdigest()
    else:
        value='other'
    parts.append(rel+'='+value)
print('\n'.join(parts))
PY
    }
    preview_staging_before=$(preview_staging_state "$preview_staging")
    preview_token=$(cat "$HOME/.extstream-ci-token")
    if ! EXTSTREAM_GITHUB_TOKEN="$preview_token" "$HOME/extstream" install "$url" --preview-json \
        > "$HOME/native-install-preview.json" 2> "$HOME/native-install-preview.stderr"; then
        echo 'Fresh preview CLI failed; bounded stderr follows:' >&2
        head -c 4096 "$HOME/native-install-preview.stderr" >&2
        exit 1
    fi
    preview_uuid=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1], encoding="utf-8"))["uuid"])' "$HOME/native-install-preview.json")
python3 - "$HOME/native-install-preview.json" "$HOME/native-install-preview.log" "$normalized_url" <<'PY'
import json, re, sys
raw, human, url = sys.argv[1:]
with open(raw, encoding='utf-8') as stream: data=json.load(stream)
assert set(data) == {'format','version','repository_url','repository_id','owner_id','uuid','display_name','release_tag','release_id','asset_name','asset_id','digest','gnome_major','registered_only','existing_mode','available_modes'}
assert data['format'] == 'extstream-companion-install-preview' and data['version'] == 1
assert data['repository_url'] == url and data['gnome_major'] == 51
assert data['registered_only'] is False and data['existing_mode'] is None
assert data['available_modes'] == ['notify','auto']
for key in ('repository_id','owner_id','release_id','asset_id'):
    assert isinstance(data[key], str) and data[key].isdecimal(), (key, data[key])
lines=open(human, encoding='utf-8').read().splitlines()
def one(pattern):
    matches=[m.groups() for line in lines if (m := re.fullmatch(pattern, line))]
    assert len(matches) == 1, (pattern, matches)
    return matches[0]
repo_id, owner_id = one(r'Repository ID: (\d+); owner ID: (\d+)')
release_id, asset_id = one(r'Release ID: (\d+); asset ID: (\d+)')
package_literal, = one(r'Package: ("(?:[^"\\]|\\.)*")')
assert str(data['repository_id']) == repo_id and str(data['owner_id']) == owner_id
assert data['uuid'] == one(r'UUID: (.+)')[0]
assert data['release_tag'] == one(r'Release: (.+)')[0]
assert str(data['release_id']) == release_id and str(data['asset_id']) == asset_id
assert data['asset_name'] == json.loads(package_literal)
assert data['digest'] == one(r'SHA-256: (sha256:[0-9a-f]{64})')[0]
PY
    if [[ -e "$registry" ]]; then preview_registry_after="present:$(sha256sum "$registry")"; else preview_registry_after=absent; fi
    if [[ -e "$preview_lock" ]]; then preview_lock_after="present:$(sha256sum "$preview_lock")"; else preview_lock_after=absent; fi
    test "$preview_registry_after" = "$preview_registry_before"
    test "$preview_lock_after" = "$preview_lock_before"
    test "$(gsettings get org.gnome.shell enabled-extensions)" = "$preview_enabled_before"
    test "$(gsettings get org.gnome.shell disabled-extensions)" = "$preview_disabled_before"
    test ! -e "$XDG_STATE_HOME/extstream/intent.json"
    test "$(preview_staging_state "$preview_staging")" = "$preview_staging_before"
    test ! -e "$XDG_DATA_HOME/gnome-shell/extension-updates/$local_update"
    echo 'native fresh preview JSON assertions passed'
    cp "$HOME/native-install-preview.json" "$HOME/native-install-preview-mutated.json"
    python3 - "$HOME/native-install-preview-mutated.json" <<'PY'
import json, pathlib, sys
p=pathlib.Path(sys.argv[1]); d=json.loads(p.read_text()); d['digest']='sha256:'+'0'*64; p.write_text(json.dumps(d)+'\n')
PY
    if [[ -e "$registry" ]]; then preview_apply_registry_before="present:$(sha256sum "$registry")"; else preview_apply_registry_before=absent; fi
    preview_apply_state_before=$(preview_state_snapshot)
    preview_apply_settings_enabled=$(gsettings get org.gnome.shell enabled-extensions)
    preview_apply_settings_disabled=$(gsettings get org.gnome.shell disabled-extensions)
    preview_apply_timer=$(systemctl --user is-active extstream-check.timer 2>/dev/null || true)
    preview_apply_timer_enabled=$(systemctl --user is-enabled extstream-check.timer 2>/dev/null || true)
    if EXTSTREAM_GITHUB_TOKEN="$preview_token" "$HOME/extstream" install "$url" --apply-json notify \
        < "$HOME/native-install-preview-mutated.json" > "$HOME/native-apply-mutated.stdout" 2> "$HOME/native-apply-mutated.stderr"; then
        echo 'Mutated fresh preview unexpectedly applied' >&2; exit 1
    fi
    test ! -s "$HOME/native-apply-mutated.stdout"
    grep -Fx 'Verified install identity changed; review the preview again' "$HOME/native-apply-mutated.stderr"
    if [[ -e "$registry" ]]; then preview_apply_registry_after="present:$(sha256sum "$registry")"; else preview_apply_registry_after=absent; fi
    test "$preview_apply_registry_after" = "$preview_apply_registry_before"
    test "$(preview_state_snapshot)" = "$preview_apply_state_before"
    test ! -e "$installed"
    test ! -e "$XDG_STATE_HOME/extstream/intent.json"
    test ! -e "$XDG_DATA_HOME/gnome-shell/extension-updates/$local_update"
    test "$(preview_staging_state "$preview_staging")" = "$preview_staging_before"
    test "$(gsettings get org.gnome.shell enabled-extensions)" = "$preview_apply_settings_enabled"
    test "$(gsettings get org.gnome.shell disabled-extensions)" = "$preview_apply_settings_disabled"
    test "$(systemctl --user is-active extstream-check.timer 2>/dev/null || true)" = "$preview_apply_timer"
    test "$(systemctl --user is-enabled extstream-check.timer 2>/dev/null || true)" = "$preview_apply_timer_enabled"
    echo 'native changed-identity refusal assertions passed'
    cp "$registry" "$HOME/native-fresh-before-apply.json" 2>/dev/null || :
    if [[ -e "$XDG_STATE_HOME/extstream/background.json" ]]; then
        cp "$XDG_STATE_HOME/extstream/background.json" "$HOME/native-fresh-background-before-apply.json"
        touch "$HOME/native-fresh-background-was-present"
    else
        rm -f -- "$HOME/native-fresh-background-was-present"
    fi
    if ! EXTSTREAM_GITHUB_TOKEN="$preview_token" "$HOME/extstream" install "$url" --apply-json notify \
        < "$HOME/native-install-preview.json" > "$HOME/native-apply-fresh.stdout" 2> "$HOME/native-apply-fresh.stderr"; then
        echo 'Exact fresh preview apply failed; bounded stderr follows:' >&2
        head -c 4096 "$HOME/native-apply-fresh.stderr" >&2
        exit 1
    fi
    python3 - "$HOME/native-apply-fresh.stdout" "$registry" "$installed" "$local_update" "$HOME/native-install-preview.json" <<'PY'
import json, pathlib, sys
result=json.loads(pathlib.Path(sys.argv[1]).read_text()); state=json.loads(pathlib.Path(sys.argv[2]).read_text()); root=pathlib.Path(sys.argv[3]); uuid=sys.argv[4]; reviewed=json.loads(pathlib.Path(sys.argv[5]).read_text())
assert result == {'format':'extstream-companion-install-result','version':1,'uuid':uuid,'installed_tag':reviewed['release_tag'],'mode':'notify'}
source,=state['sources']; installed=source['installed']; assert installed['asset']==source['accepted_asset']
assert source['release_tag'] == reviewed['release_tag']
assert str(source['accepted_asset']['release_id']) == reviewed['release_id']
assert str(source['accepted_asset']['asset_id']) == reviewed['asset_id']
assert source['accepted_asset']['digest'] == reviewed['digest']
assert installed['path'] == str(root)
assert (root/'metadata.json').is_file() and (root/'extension.js').is_file()
assert not state.get('automatic') and not state.get('deliveries')
PY
    test "$(gsettings get org.gnome.shell enabled-extensions)" = "$preview_apply_settings_enabled"
    test "$(gsettings get org.gnome.shell disabled-extensions)" = "$preview_apply_settings_disabled"
    test "$(systemctl --user is-active extstream-check.timer 2>/dev/null || true)" = "$preview_apply_timer"
    test "$(systemctl --user is-enabled extstream-check.timer 2>/dev/null || true)" = "$preview_apply_timer_enabled"
    live_extstream doctor "$local_update" > "$HOME/native-apply-fresh-doctor.log"
    grep -F 'Installed identity: matches recorded local fingerprint' "$HOME/native-apply-fresh-doctor.log"
    test ! -e "$XDG_DATA_HOME/gnome-shell/extension-updates/$local_update"
    echo 'native fresh notify apply assertions passed'
    cp "$HOME/native-fresh-before-apply.json" "$registry" 2>/dev/null || rm -f -- "$registry"
    if [[ -e "$HOME/native-fresh-background-was-present" ]]; then
        cp "$HOME/native-fresh-background-before-apply.json" "$XDG_STATE_HOME/extstream/background.json"
    else
        rm -f -- "$XDG_STATE_HOME/extstream/background.json"
    fi
    rm -rf -- "$installed" "$XDG_DATA_HOME/extstream/$local_update/staging" "$XDG_STATE_HOME/extstream/intent.json"
    printf 'n\n' | live_extstream install "$url" > "$HOME/native-install-cancel.log"
    grep -F 'Extension: ' "$HOME/native-install-cancel.log"
    grep -Fx "Source: $normalized_url" "$HOME/native-install-cancel.log"
    grep -F 'Release: ' "$HOME/native-install-cancel.log"
    grep -F 'Package: ' "$HOME/native-install-preview.log"
    grep -F 'UUID: ' "$HOME/native-install-preview.log"
    grep -F 'This does not prove the publisher' "$HOME/native-install-cancel.log"
    grep -F 'notify me about updates (recommended)' "$HOME/native-install-cancel.log"
    grep -F 'Cancelled; no source or extension files changed.' "$HOME/native-install-cancel.log"
    if grep -E '^(UUID:|Package:|Repository ID:|Release ID:|SHA-256:)' "$HOME/native-install-cancel.log"; then
        echo "Routine installation exposed technical candidate details"
        exit 1
    fi
    printf '\n' | live_extstream install "$url"
    "$HOME/extstream" list | grep -F 'No registered sources.'
    test ! -e "$installed"
    # A private but non-writable workspace passes host preflight and fails
    # only when preparation creates its staging child, after source trust is
    # durably recorded. Restore permissions even if any assertion fails.
    (
        workspace="$XDG_DATA_HOME/extstream/$local_update"
        registry="$XDG_STATE_HOME/extstream/state.json"
        staging="$workspace/staging"
        previous="$workspace/previous"
        mkdir -p "$workspace"
        restore_workspace_permissions() {
            chmod 0700 "$workspace"
        }
        trap restore_workspace_permissions EXIT
        test ! -e "$staging"
        test ! -e "$previous"
        test ! -e "$installed"
        if test -e "$registry"; then
            python3 - "$registry" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    state = json.load(f)
assert not state.get("sources")
assert not state.get("automatic")
assert not state.get("deliveries")
PY
        fi
        chmod 0500 "$workspace"
        # URL installs may ask for both candidate selection and source trust
        # before reaching filesystem preparation. Supply affirmative answers
        # to each bounded prompt so this fixture exercises the intended
        # permission failure rather than treating prompt exhaustion as it.
        if printf 'y\ny\ny\n' | live_extstream install "$url" > "$HOME/native-partial-registration.log" 2>&1; then
            echo "Expected preparation refusal under the owner-only read/execute workspace"
            cat "$HOME/native-partial-registration.log"
            exit 1
        fi
        if ! grep -Ei 'permission denied.*os error 13|os error 13.*permission denied' "$HOME/native-partial-registration.log"; then
            echo "Install failed before reaching the expected workspace permission denial"
            cat "$HOME/native-partial-registration.log"
            exit 1
        fi
        grep -F 'registration only (local files not verified)' "$HOME/native-partial-registration.log"
        grep -F 'Inspect extstream doctor' "$HOME/native-partial-registration.log"
        if grep -E 'Installed:|Enable periodic update checks|Automatic updates|Scheduled updates:' "$HOME/native-partial-registration.log"; then
            echo "Failed preparation reported installation or scheduling authorization"
            exit 1
        fi
        test -f "$registry"
        test ! -e "$staging"
        test ! -e "$previous"
        test ! -e "$installed"
        test ! -e "$XDG_STATE_HOME/extstream/intent.json"
        test ! -e "$XDG_DATA_HOME/gnome-shell/extension-updates/$local_update"
        cp "$registry" "$HOME/native-partial-registration-state.json"
        python3 - "$HOME/native-install-preview.log" "$registry" "$local_update" <<'PY'
import json, re, sys
preview, registry, expected_uuid = sys.argv[1:]
lines = open(preview).read().splitlines()
def field(pattern):
    values = [m.groups() for line in lines if (m := re.fullmatch(pattern, line))]
    assert len(values) == 1, (pattern, values)
    return values[0]
repo_id, owner_id = field(r"Repository ID: (\d+); owner ID: (\d+)")
release_id, asset_id = field(r"Release ID: (\d+); asset ID: (\d+)")
digest, = field(r"SHA-256: (sha256:[0-9a-f]{64})")
asset_name, = field(r"Package: \"([^\"]+)\"")
source, = json.load(open(registry))["sources"]
assert source["uuid"] == expected_uuid
assert source["repository"] == {
    "repository_id": int(repo_id), "owner_id": int(owner_id),
    "url": "https://github.com/vyachean/gnome-extension-transcode-searchapp",
}
assert source["release_tag"] == field(r"Release: (.*)")[0]
assert source["asset_name"] == asset_name
assert source["accepted_asset"] == {
    "release_id": int(release_id), "asset_id": int(asset_id), "digest": digest
}
assert source.get("installed") is None
state = json.load(open(registry))
assert not state.get("automatic") and not state.get("deliveries")
PY
        sha256sum "$HOME/native-partial-registration-state.json" > "$HOME/native-partial-registration-state.sha256"
        chmod 0700 "$workspace"
    )
    # Keep independent first-install coverage: after retaining and proving
    # partial registration, reset only this disposable registry and run the
    # original successful fresh-install sequence unchanged. Exact-pin retry
    # is exercised later in this fixture.
    rm -f "$XDG_STATE_HOME/extstream/state.json" "$XDG_STATE_HOME/extstream/intent.json"
    printf 'y\ny\n' | live_extstream install "$url" > "$HOME/native-install-guided.log" 2>&1
    grep -F 'Installed: ' "$HOME/native-install-guided.log"
    grep -F 'Log out and back in' "$HOME/native-install-guided.log"
    grep -F 'Scheduled updates: enabled (periodic checks and notifications configured).' "$HOME/native-install-guided.log"
    if grep -E '^(Created symlink|Update timer:|Periodic updates configured\.)' "$HOME/native-install-guided.log"; then
        echo "Guided install exposed redundant setup details"
        exit 1
    fi
    test -f "$installed/extension.js"
    test -f "$installed/metadata.json"
    "$HOME/extstream" list | grep -F "$local_update"
    "$HOME/extstream" list | grep -F 'Update mode: notify'
    app_id=io.github.Vyachean.Extstream
    test -f "$XDG_DATA_HOME/applications/$app_id.desktop"
    service_descriptor="$XDG_DATA_HOME/dbus-1/services/$app_id.service"
    test -f "$service_descriptor"
    grep -Fx "Exec=/usr/bin/gjs $XDG_DATA_HOME/extstream-notifications/handler.js $action_bin/extstream" "$service_descriptor"
    cp "$service_descriptor" "$HOME/native-action-service.original"
    test -f "$XDG_DATA_HOME/extstream-notifications/handler.js"
    systemctl --user is-enabled extstream-check.timer
    systemctl --user is-active extstream-check.timer

    source "$HOME/gnome-scenario-setup.sh"
    source "$HOME/gnome-scenario-delivery.sh"
    echo "Production update setup and on-demand action handler registration passed"
    "$HOME/extstream" mode "$local_update" auto <<< n
    "$HOME/extstream" list | grep -F 'Update mode: notify'
    printf 'y\n' | live_extstream mode "$local_update" auto
    "$HOME/extstream" list | grep -F 'Update mode: auto'
    "$HOME/extstream" mode "$local_update" notify
    "$HOME/extstream" list | grep -F 'Update mode: notify'
    "$HOME/extstream" doctor "$local_update" > "$HOME/native-url-doctor.txt" 2>&1 || true
    cat "$HOME/native-url-doctor.txt"
    grep -F 'Installed identity: matches recorded local fingerprint' "$HOME/native-url-doctor.txt"
    busctl --user --timeout=3s --auto-start=no --json=short call org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions ListExtensions |
        python3 -c 'import json,sys; assert sys.argv[1] not in json.load(sys.stdin)["data"][0]' "$local_update"
    sha256sum "$installed/metadata.json" "$installed/extension.js" > "$HOME/native-url.sha256"
    "$HOME/extstream" remove "$local_update"
    printf 'n\n' | live_extstream install "$url"
    "$HOME/extstream" list | grep -F 'No registered sources.'
    printf 'y\nn\n' | live_extstream install "$url" > "$HOME/native-adoption-guidance.log"
    grep -F 'Automatic delivery is blocked' "$HOME/native-adoption-guidance.log"
    grep -F 'Scheduling unchanged' "$HOME/native-adoption-guidance.log"
    test ! -e "$XDG_CONFIG_HOME/systemd/user/extstream-check.timer"
    "$HOME/extstream" list | grep -F 'Recorded installation: adopted fingerprint'
    sha256sum "$registry" > "$HOME/native-adoption-mode.sha256"
    if live_extstream mode "$local_update" auto </dev/null > "$HOME/native-adoption-mode.log" 2>&1; then
        echo "Unexpected automatic permission for an unverified baseline"
        exit 1
    fi
    grep -F 'Automatic updates require a verified installed baseline' "$HOME/native-adoption-mode.log"
    sha256sum -c "$HOME/native-adoption-mode.sha256"
    "$HOME/extstream" list | grep -F 'Update mode: notify'
    sha256sum -c "$HOME/native-url.sha256"
    "$HOME/extstream" remove "$local_update"
    # Verify the replacement option separately, without executing the
    # downloaded code or exposing it at a subsequent Shell startup.
    printf 'r\ny\n' | live_extstream install "$url" > "$HOME/native-adoption-replace.log"
    grep -F 'verified and queued for GNOME' "$HOME/native-adoption-replace.log"
    sha256sum -c "$HOME/native-url.sha256"
    python3 - "$registry" <<'PY'
import json, sys
state = json.load(open(sys.argv[1]))
source, = state["sources"]
delivery, = state["deliveries"]
assert source["installed"].get("asset") is None
assert delivery["before"] == source
assert delivery["target"]["accepted_asset"] == source["accepted_asset"]
assert not state.get("automatic")
PY
    # Move the entire disposable test registry and pending package aside.
    # This is fixture teardown, not a production recovery operation.
    test -d "$queue"
    mv "$queue" "$HOME/native-adoption-replace-queue"
    mv "$XDG_STATE_HOME/extstream" "$HOME/native-adoption-replace-state"
    mv "$installed" "$HOME/native-url-preserved"
    "$HOME/extstream" list | grep -F 'No registered sources.'
    # Fresh installation may explicitly select automatic delivery without
    # enabling the scheduler. Confirm both outcomes independently.
    printf 'a\nn\n' | live_extstream install "$url" > "$HOME/native-fresh-auto.log"
    grep -F 'Update mode: auto.' "$HOME/native-fresh-auto.log"
    grep -F 'Scheduling unchanged' "$HOME/native-fresh-auto.log"
    test -f "$installed/extension.js"
    test ! -e "$XDG_CONFIG_HOME/systemd/user/extstream-check.timer"
    "$HOME/extstream" list | grep -F 'Update mode: auto'
    sha256sum "$registry" > "$HOME/native-fresh-auto.sha256"
    live_extstream status > "$HOME/native-fresh-auto-status.log"
    grep -F 'Scheduled updates: not configured' "$HOME/native-fresh-auto-status.log"
    sha256sum -c "$HOME/native-fresh-auto.sha256"
    mv "$installed" "$HOME/native-fresh-auto-preserved"
    mv "$XDG_STATE_HOME/extstream" "$HOME/native-fresh-auto-state"
    "$HOME/extstream" list | grep -F 'No registered sources.'
    test ! -e "$XDG_STATE_HOME/extstream/intent.json"
    # Hold the background lock across installation to fail only the
    # post-install mode configuration. The verified installed pin must
    # survive, and retry must not silently grant unattended permission.
    live_extstream background-reset
    exec 9>"$XDG_STATE_HOME/extstream/background.lock"
    flock -n 9
    if printf 'a\n' | live_extstream install "$url" > "$HOME/native-partial-mode.log" 2>&1; then
        echo "Unexpected mode configuration under a busy background lock"
        exit 1
    fi
    flock -u 9
    exec 9>&-
    grep -F 'Installation completed, but the requested update mode could not be confirmed' "$HOME/native-partial-mode.log"
    grep -F "extstream mode $local_update auto" "$HOME/native-partial-mode.log"
    grep -F 'Recorded update mode: notify.' "$HOME/native-partial-mode.log"
    test -f "$installed/extension.js"
    test ! -e "$XDG_STATE_HOME/extstream/intent.json"
    test ! -e "$XDG_CONFIG_HOME/systemd/user/extstream-check.timer"
    "$HOME/extstream" list | grep -F 'Update mode: notify'
    sha256sum "$registry" "$installed/metadata.json" "$installed/extension.js" > "$HOME/native-partial-mode.sha256"
    printf 'n\n' | live_extstream install "$url" > "$HOME/native-partial-retry.log"
    grep -F "Already managed: $local_update" "$HOME/native-partial-retry.log"
    grep -F 'Scheduling unchanged' "$HOME/native-partial-retry.log"
    sha256sum -c "$HOME/native-partial-mode.sha256"
    test ! -e "$XDG_CONFIG_HOME/systemd/user/extstream-check.timer"
    mv "$installed" "$HOME/native-partial-mode-preserved"
    mv "$XDG_STATE_HOME/extstream" "$HOME/native-partial-mode-state"
    # A registered-only source is a durable partial outcome. Force a
    # transport refusal on retry, then install the exact recorded pin
    # without using latest or granting unattended permission.
    printf 'y\n' | live_extstream add "$url" 51
    # Exercise the registered UUID's actual guided path against a local tree.
    # These host path and status assertions run in the real GNOME fixture,
    # unlike the host-independent CLI fixture which must report unknown.
    test ! -e "$installed"
    "$HOME/extstream" list | grep -F "No local files observed; install with: extstream install $local_update"
    cp "$registry" "$HOME/native-guided-adoption-source.json"
    python3 - "$registry" <<'PY'
import copy, json, sys
path = sys.argv[1]
with open(path) as stream:
    state = json.load(stream)
source = copy.deepcopy(next(item for item in state["sources"] if item["uuid"] == "transcode-appsearch@vyachean.github.io"))
source["uuid"] = "shared-url-sibling@example.org"
source["installed"] = None
state["sources"].append(source)
with open(path, "w") as stream:
    json.dump(state, stream)
PY
    mkdir -m 0755 "$installed"
    printf '{"uuid":"%s","name":"Local adoption fixture","description":"CI only","shell-version":["51"],"version":1}\n' "$local_update" > "$installed/metadata.json"
    printf '// disposable local adoption fixture\n' > "$installed/extension.js"
    "$HOME/extstream" list | grep -F "Local files are unmanaged; review with: extstream install $local_update"
    # Pause the real registered-UUID CLI at its local adoption consent prompt,
    # change that pin, then grant consent. Adoption must recheck the selected
    # source after the prompt and refuse the stale selection before writing.
    cp "$registry" "$HOME/native-guided-adoption-shared.json"
    sha256sum "$installed/metadata.json" "$installed/extension.js" > "$HOME/native-guided-adoption-pin-change-files.sha256"
    pin_change_input="$HOME/native-guided-adoption-pin-change.input"
    pin_change_log="$HOME/native-guided-adoption-pin-change.log"
    rm -f -- "$pin_change_input"
    mkfifo -m 0600 "$pin_change_input"
    exec 8<>"$pin_change_input"
    "$HOME/extstream" install "$local_update" <&8 > "$pin_change_log" 2>&1 &
    pin_change_pid=$!
    pin_prompt_seen=no
    for _ in {1..100}; do
        if grep -Fq 'Choose [y/r/N]' "$pin_change_log"; then
            pin_prompt_seen=yes
            break
        fi
        if ! kill -0 "$pin_change_pid" 2>/dev/null; then
            break
        fi
        sleep 0.1
    done
    if [[ "$pin_prompt_seen" != yes ]]; then
        echo 'Registered UUID install did not reach its local adoption prompt; bounded CLI output follows:' >&2
        tail -n 40 "$pin_change_log" >&2 || true
        exit 1
    fi
    python3 - "$registry" "$local_update" <<'PY'
import json, sys
path, uuid = sys.argv[1:]
with open(path) as stream:
    state = json.load(stream)
source = next(item for item in state["sources"] if item["uuid"] == uuid)
source["release_tag"] = "changed-while-adoption-awaited-consent"
with open(path, "w") as stream:
    json.dump(state, stream)
PY
    printf 'y\n' >&8
    exec 8>&-
    if wait "$pin_change_pid"; then
        echo "Unexpected install after the selected source pin changed"
        exit 1
    fi
    if ! grep -F 'Source changed; review adoption again' "$pin_change_log"; then
        echo 'Registered UUID adoption did not report the stale pin; bounded CLI output follows:' >&2
        tail -n 40 "$pin_change_log" >&2 || true
        exit 1
    fi
    rm -f -- "$pin_change_input"
    sha256sum -c "$HOME/native-guided-adoption-pin-change-files.sha256"
    cp "$HOME/native-guided-adoption-shared.json" "$registry"
    local_queue="$XDG_DATA_HOME/gnome-shell/extension-updates/$local_update"
    mkdir -p "$local_queue"
    printf 'pending conflict fixture\n' > "$local_queue/marker"
    sha256sum "$registry" "$installed/metadata.json" "$installed/extension.js" \
        "$local_queue/marker" > "$HOME/native-guided-adoption-conflict.sha256"
    if "$HOME/extstream" install "$local_update" > "$HOME/native-guided-adoption-conflict.log" 2>&1; then
        echo "Unexpected adoption with a pending GNOME tree"
        exit 1
    fi
    grep -F 'Official pending update exists' "$HOME/native-guided-adoption-conflict.log"
    sha256sum -c "$HOME/native-guided-adoption-conflict.sha256"
    rm -rf -- "$local_queue"
    # Count proxy requests around the local keep/adopt/cancel choices. This
    # fixture uses a loopback rejecting proxy: local adoption must not reach
    # GitHub, while the positive control below must reach the proxy.
    proxy_log="$HOME/native-guided-adoption-proxy.log"
    proxy_port_file="$HOME/native-guided-adoption-proxy.port"
    proxy_error_log="$HOME/native-guided-adoption-proxy.stderr.log"
    cat > "$HOME/native-guided-adoption-proxy.py" <<'PY'
import socketserver, sys

class Handler(socketserver.StreamRequestHandler):
    def handle(self):
        line = self.rfile.readline().decode("ascii", "replace").rstrip()
        with open(sys.argv[1], "a") as log:
            log.write(line + "\n")
        while self.rfile.readline() not in (b"\r\n", b"\n", b""):
            pass
        self.wfile.write(b"HTTP/1.1 502 Denied\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")

class Server(socketserver.ThreadingTCPServer):
    allow_reuse_address = True

with Server(("127.0.0.1", 0), Handler) as server:
    with open(sys.argv[2], "w") as port_file:
        port_file.write(str(server.server_address[1]))
    server.serve_forever()
PY
    : > "$proxy_log"
    python3 "$HOME/native-guided-adoption-proxy.py" "$proxy_log" "$proxy_port_file" 2>"$proxy_error_log" &
    proxy_pid=$!
    for _ in {1..100}; do
        test -s "$proxy_port_file" && break
        sleep 0.05
    done
    if [[ ! -s "$proxy_port_file" ]]; then
        echo 'Rejecting proxy did not publish its listening port; bounded startup diagnostics follow:' >&2
        tail -n 20 "$proxy_error_log" >&2 || true
        if kill -0 "$proxy_pid" 2>/dev/null; then
            echo 'Proxy process is still running but has not published a port.' >&2
        else
            echo 'Proxy process exited before publishing a port.' >&2
        fi
        exit 1
    fi
    adoption_proxy="http://127.0.0.1:$(cat "$proxy_port_file")"
    guided_install() {
        HTTPS_PROXY="$adoption_proxy" https_proxy="$adoption_proxy" \
            ALL_PROXY= all_proxy= NO_PROXY=extensions.gnome.org no_proxy=extensions.gnome.org \
            "$HOME/extstream" install "$@"
    }
    assert_no_adoption_proxy_requests() {
        if [[ -s "$proxy_log" ]]; then
            echo "Local keep/adopt unexpectedly reached the proxy; bounded request log follows:" >&2
            tail -n 20 "$proxy_log" >&2
            return 1
        fi
    }
    # URL installation must identify one registered UUID before it can offer
    # the local keep/adopt/cancel choice. The two-source fixture above is
    # intentionally ambiguous by URL, so exercise URL cancellation against
    # the single-source registry first, then restore the shared-URL case for
    # the UUID-specific cancellation and adoption checks below.
    cp "$HOME/native-guided-adoption-source.json" "$registry"
    sha256sum "$registry" "$installed/metadata.json" "$installed/extension.js" > "$HOME/native-guided-adoption-before.sha256"
    gsettings get org.gnome.shell enabled-extensions > "$HOME/native-guided-adoption-cancel-enabled.txt"
    gsettings get org.gnome.shell disable-user-extensions > "$HOME/native-guided-adoption-cancel-disabled.txt"
    if printf 'n\n' | guided_install "$normalized_url" > "$HOME/native-guided-adoption-url-cancel.log" 2>&1; then
        url_cancel_status=0
    else
        url_cancel_status=$?
    fi
    if [[ "$url_cancel_status" -ne 0 ]]; then
        echo "URL cancellation returned unexpected status $url_cancel_status; bounded CLI output follows:" >&2
        tail -n 40 "$HOME/native-guided-adoption-url-cancel.log" >&2 || true
        exit 1
    fi
    grep -F 'Choose [y/r/N]' "$HOME/native-guided-adoption-url-cancel.log"
    grep -F 'Cancelled; no source or extension files changed.' "$HOME/native-guided-adoption-url-cancel.log"
    sha256sum -c "$HOME/native-guided-adoption-before.sha256"
    gsettings get org.gnome.shell enabled-extensions | cmp "$HOME/native-guided-adoption-cancel-enabled.txt" -
    gsettings get org.gnome.shell disable-user-extensions | cmp "$HOME/native-guided-adoption-cancel-disabled.txt" -
    assert_no_adoption_proxy_requests
    cp "$HOME/native-guided-adoption-shared.json" "$registry"
    sha256sum "$registry" "$installed/metadata.json" "$installed/extension.js" > "$HOME/native-guided-adoption-before.sha256"
    printf 'n\n' | guided_install "$local_update" > "$HOME/native-guided-adoption-cancel.log"
    grep -F 'Cancelled; no source or extension files changed.' "$HOME/native-guided-adoption-cancel.log"
    sha256sum -c "$HOME/native-guided-adoption-before.sha256"
    assert_no_adoption_proxy_requests
    # Capture state before the successful consent and compare both state and
    # all shared-URL sibling registrations afterward.
    sha256sum "$installed/metadata.json" "$installed/extension.js" > "$HOME/native-guided-adoption-before-success.sha256"
    gsettings get org.gnome.shell enabled-extensions > "$HOME/native-guided-adoption-enabled-before.txt"
    gsettings get org.gnome.shell disable-user-extensions > "$HOME/native-guided-adoption-disabled-before.txt"
    cp "$registry" "$HOME/native-guided-adoption-before-success.json"
    printf 'y\n' | guided_install "$local_update" > "$HOME/native-guided-adoption.log"
    grep -F 'Existing files adopted; release provenance remains unverified.' "$HOME/native-guided-adoption.log"
    grep -F 'Scheduling unchanged; no timer was enabled.' "$HOME/native-guided-adoption.log"
    grep -F "Next: extstream update $local_update --dry-run" "$HOME/native-guided-adoption.log"
    "$HOME/extstream" list | grep -F 'Recorded installation: adopted fingerprint'
    "$HOME/extstream" list | grep -F 'Observed local files: matches recorded local fingerprint.'
    cp "$installed/extension.js" "$HOME/native-guided-adoption-extension.js"
    printf '// changed after recorded adoption\n' >> "$installed/extension.js"
    "$HOME/extstream" list | grep -F 'Observed local files: conflict: installed files changed.'
    mv "$HOME/native-guided-adoption-extension.js" "$installed/extension.js"
    mv "$installed" "$HOME/native-guided-adoption-managed-tree"
    "$HOME/extstream" list | grep -F 'Observed local files: conflict: recorded installation missing.'
    mv "$HOME/native-guided-adoption-managed-tree" "$installed"
    sha256sum -c "$HOME/native-guided-adoption-before-success.sha256"
    gsettings get org.gnome.shell enabled-extensions | cmp "$HOME/native-guided-adoption-enabled-before.txt" -
    gsettings get org.gnome.shell disable-user-extensions | cmp "$HOME/native-guided-adoption-disabled-before.txt" -
    assert_no_adoption_proxy_requests
    python3 - "$HOME/native-guided-adoption-before-success.json" "$registry" "$local_update" <<'PY'
import json, sys
before, after = (json.load(open(p)) for p in sys.argv[1:3])
uuid = sys.argv[3]
def by_uuid(state):
    return {source["uuid"]: source for source in state["sources"]}

old_sources, new_sources = by_uuid(before), by_uuid(after)
old, new = old_sources[uuid], new_sources[uuid]
assert new["installed"]["asset"] is None
assert {k: v for k, v in new.items() if k != "installed"} == {k: v for k, v in old.items() if k != "installed"}
assert len(after["sources"]) == len(before["sources"])
assert old_sources.keys() == new_sources.keys(), (
    f"registry UUID set changed: before={sorted(old_sources)} after={sorted(new_sources)}"
)

def persisted_form(source):
    # serde skips only absent Option fields. A fixture's explicit JSON null
    # becomes absent after Registry::save; no populated value is normalized.
    return {key: value for key, value in source.items()
            if not (key in ("installed", "previous") and value is None)}

for sibling_uuid in sorted(old_sources.keys() - {uuid}):
    sibling_before, sibling_after = old_sources[sibling_uuid], new_sources[sibling_uuid]
    if sibling_before != sibling_after:
        print(f"Sibling registry diff for {sibling_uuid}:")
        for field in sorted(sibling_before.keys() | sibling_after.keys()):
            before_value = sibling_before.get(field, "<absent>")
            after_value = sibling_after.get(field, "<absent>")
            if before_value != after_value:
                print(f"  {field}: before={before_value!r} after={after_value!r}")
    assert persisted_form(sibling_before) == persisted_form(sibling_after), (
        f"sibling {sibling_uuid} changed beyond omitted null Option fields"
    )
    for protected in ("repository", "asset_name", "release_tag", "accepted_asset"):
        assert sibling_before[protected] == sibling_after[protected], (
            f"sibling {sibling_uuid} {protected} changed"
        )
    assert sibling_after.get("installed") == sibling_before.get("installed")
    assert sibling_after.get("previous") == sibling_before.get("previous")
assert before.get("automatic", []) == after.get("automatic", [])

# Regression fixture: explicit null Option values are omitted on serialization,
# while changes to pins or any populated optional identity remain detectable.
fixture = {"uuid": "sibling", "release_tag": "v1", "installed": None, "previous": None}
round_trip = {"uuid": "sibling", "release_tag": "v1"}
assert persisted_form(fixture) == persisted_form(round_trip)
for changed in (
    {"uuid": "sibling", "release_tag": "v2"},
    {"uuid": "sibling", "release_tag": "v1", "installed": {"fingerprint": "changed"}},
    {"uuid": "sibling", "release_tag": "v1", "previous": {"fingerprint": "changed"}},
):
    assert persisted_form(fixture) != persisted_form(changed)
PY
    test ! -e "$XDG_CONFIG_HOME/systemd/user/extstream-check.timer"
    # Positive control: discovery of this registered source must make a
    # counted HTTPS proxy request, which the fixture rejects deterministically.
    proxy_control_log="$HOME/native-guided-adoption-proxy-control.log"
    if HTTPS_PROXY="$adoption_proxy" https_proxy="$adoption_proxy" ALL_PROXY= all_proxy= \
        NO_PROXY=extensions.gnome.org no_proxy=extensions.gnome.org \
        "$HOME/extstream" discover "$normalized_url" > "$proxy_control_log" 2>&1; then
        echo "Unexpected discovery success through rejecting proxy"
        tail -n 20 "$proxy_control_log" >&2 || true
        tail -n 20 "$proxy_log" >&2 || true
        exit 1
    fi
    if ! grep -F 'CONNECT api.github.com:443' "$proxy_log"; then
        echo 'Positive control did not send HTTPS CONNECT to the rejecting proxy; bounded diagnostics follow:' >&2
        tail -n 20 "$proxy_control_log" >&2 || true
        tail -n 20 "$proxy_log" >&2 || true
        exit 1
    fi
    request_count=$(wc -l < "$proxy_log")
    test "$request_count" -eq 1
    kill "$proxy_pid"
    wait "$proxy_pid" 2>/dev/null || true
    cp "$HOME/native-guided-adoption-source.json" "$registry"
    sha256sum "$registry" "$installed/metadata.json" "$installed/extension.js" > "$HOME/native-guided-replacement-cancel.sha256"
    gsettings get org.gnome.shell enabled-extensions > "$HOME/native-guided-replacement-cancel-enabled.txt"
    gsettings get org.gnome.shell disable-user-extensions > "$HOME/native-guided-replacement-cancel-disabled.txt"
    printf 'r\nn\n' | live_extstream install "$local_update" > "$HOME/native-guided-replacement-cancel.log"
    grep -F 'Adopt this local snapshot and deliver the verified replacement? [y/N]' "$HOME/native-guided-replacement-cancel.log"
    grep -F 'Cancelled; registry, update queue, installed files and settings are unchanged.' "$HOME/native-guided-replacement-cancel.log"
    sha256sum -c "$HOME/native-guided-replacement-cancel.sha256"
    gsettings get org.gnome.shell enabled-extensions | cmp "$HOME/native-guided-replacement-cancel-enabled.txt" -
    gsettings get org.gnome.shell disable-user-extensions | cmp "$HOME/native-guided-replacement-cancel-disabled.txt" -
    test ! -e "$XDG_DATA_HOME/gnome-shell/extension-updates/$local_update"
    if printf 'r\n' | live_extstream install "$local_update" > "$HOME/native-guided-replacement-eof.log" 2>&1; then
        echo "Unexpected replacement consent after EOF"
        exit 1
    fi
    grep -F 'Adopt this local snapshot and deliver the verified replacement? [y/N]' "$HOME/native-guided-replacement-eof.log"
    sha256sum -c "$HOME/native-guided-replacement-cancel.sha256"
    gsettings get org.gnome.shell enabled-extensions | cmp "$HOME/native-guided-replacement-cancel-enabled.txt" -
    gsettings get org.gnome.shell disable-user-extensions | cmp "$HOME/native-guided-replacement-cancel-disabled.txt" -
    test ! -e "$XDG_DATA_HOME/gnome-shell/extension-updates/$local_update"
    # The registered UUID path offers replacement once, then requires a
    # separate informed confirmation after fresh pin/package verification.
    printf 'r\ny\n' | live_extstream install "$local_update" > "$HOME/native-guided-replacement.log"
    grep -F 'Adopt this local snapshot and deliver the verified replacement? [y/N]' "$HOME/native-guided-replacement.log"
    grep -F 'verified and queued for GNOME' "$HOME/native-guided-replacement.log"
    test -d "$XDG_DATA_HOME/gnome-shell/extension-updates/$local_update"
    python3 - "$registry" <<'PY'
import json, sys
with open(sys.argv[1]) as stream:
    state = json.load(stream)
source, = state["sources"]
delivery, = state["deliveries"]
assert source["installed"].get("asset") is None
assert delivery["before"] == source
assert delivery["target"]["accepted_asset"] == source["accepted_asset"]
assert not state.get("automatic")
PY
    mv "$XDG_DATA_HOME/gnome-shell/extension-updates/$local_update" "$HOME/native-guided-replacement-queue"
    cp "$HOME/native-guided-adoption-source.json" "$registry"
    rm -rf -- "$installed"
    sha256sum "$registry" > "$HOME/native-registered-only.sha256"
    registered_preview_registry_before=$(sha256sum "$registry")
    registered_preview_lock="$XDG_STATE_HOME/extstream/state.lock"
    if [[ -e "$registered_preview_lock" ]]; then
        registered_preview_lock_before="present:$(sha256sum "$registered_preview_lock")"
    else
        registered_preview_lock_before=absent
    fi
    registered_preview_enabled_before=$(gsettings get org.gnome.shell enabled-extensions)
    registered_preview_disabled_before=$(gsettings get org.gnome.shell disabled-extensions)
    registered_preview_staging="$XDG_DATA_HOME/extstream/$local_update/staging"
    registered_preview_staging_before=$(preview_staging_state "$registered_preview_staging")
    registered_preview_token=$(cat "$HOME/.extstream-ci-token")
    if ! EXTSTREAM_GITHUB_TOKEN="$registered_preview_token" "$HOME/extstream" install "$url" --preview-json \
        > "$HOME/native-registered-preview.json" 2> "$HOME/native-registered-preview.stderr"; then
        echo 'Registered-only preview CLI failed; bounded stderr follows:' >&2
        head -c 4096 "$HOME/native-registered-preview.stderr" >&2
        exit 1
    fi
    python3 - "$HOME/native-registered-preview.json" "$registry" "$local_update" <<'PY'
import json, sys
d=json.load(open(sys.argv[1], encoding='utf-8'))
state=json.load(open(sys.argv[2], encoding='utf-8'))
expected_uuid=sys.argv[3]
source, = state['sources']
assert d['format'] == 'extstream-companion-install-preview' and d['version'] == 1
assert d['repository_url'] == source['repository']['url']
assert d['repository_id'] == str(source['repository']['repository_id'])
assert d['owner_id'] == str(source['repository']['owner_id'])
assert d['uuid'] == expected_uuid == source['uuid']
assert d['registered_only'] is True and d['existing_mode'] == 'notify'
assert d['gnome_major'] == 51 and d['available_modes'] == ['notify','auto']
accepted=source['accepted_asset']
assert d['release_tag'] == source['release_tag']
assert d['release_id'] == str(accepted['release_id'])
assert d['asset_name'] == source['asset_name']
assert d['asset_id'] == str(accepted['asset_id'])
assert d['digest'] == accepted['digest']
assert source.get('installed') is None
PY
    test "$(sha256sum "$registry")" = "$registered_preview_registry_before"
    if [[ -e "$registered_preview_lock" ]]; then registered_preview_lock_after="present:$(sha256sum "$registered_preview_lock")"; else registered_preview_lock_after=absent; fi
    test "$registered_preview_lock_after" = "$registered_preview_lock_before"
    test "$(gsettings get org.gnome.shell enabled-extensions)" = "$registered_preview_enabled_before"
    test "$(gsettings get org.gnome.shell disabled-extensions)" = "$registered_preview_disabled_before"
    test ! -e "$installed"
    test ! -e "$XDG_STATE_HOME/extstream/intent.json"
    test "$(preview_staging_state "$registered_preview_staging")" = "$registered_preview_staging_before"
    test ! -e "$XDG_DATA_HOME/gnome-shell/extension-updates/$local_update"
    echo 'native registered-only preview JSON assertions passed'
    cp "$registry" "$HOME/native-registered-before-apply.json"
    if [[ -e "$XDG_STATE_HOME/extstream/background.json" ]]; then
        cp "$XDG_STATE_HOME/extstream/background.json" "$HOME/native-registered-background-before-apply.json"
        touch "$HOME/native-registered-background-was-present"
    else
        rm -f -- "$HOME/native-registered-background-was-present"
    fi
    registered_apply_enabled=$(gsettings get org.gnome.shell enabled-extensions)
    registered_apply_disabled=$(gsettings get org.gnome.shell disabled-extensions)
    registered_apply_timer=$(systemctl --user is-active extstream-check.timer 2>/dev/null || true)
    registered_apply_timer_enabled=$(systemctl --user is-enabled extstream-check.timer 2>/dev/null || true)
    if ! EXTSTREAM_GITHUB_TOKEN="$registered_preview_token" "$HOME/extstream" install "$url" --apply-json auto \
        < "$HOME/native-registered-preview.json" > "$HOME/native-apply-registered.stdout" 2> "$HOME/native-apply-registered.stderr"; then
        echo 'Exact registered-only preview apply failed; bounded stderr follows:' >&2
        head -c 4096 "$HOME/native-apply-registered.stderr" >&2
        exit 1
    fi
    python3 - "$HOME/native-apply-registered.stdout" "$registry" "$installed" "$local_update" "$HOME/native-registered-preview.json" <<'PY'
import json, pathlib, sys
result=json.loads(pathlib.Path(sys.argv[1]).read_text()); state=json.loads(pathlib.Path(sys.argv[2]).read_text()); root=pathlib.Path(sys.argv[3]); uuid=sys.argv[4]; reviewed=json.loads(pathlib.Path(sys.argv[5]).read_text())
source,=state['sources']; assert result == {'format':'extstream-companion-install-result','version':1,'uuid':uuid,'installed_tag':reviewed['release_tag'],'mode':'auto'}
assert source['release_tag'] == reviewed['release_tag']
assert str(source['accepted_asset']['release_id']) == reviewed['release_id']
assert str(source['accepted_asset']['asset_id']) == reviewed['asset_id']
assert source['accepted_asset']['digest'] == reviewed['digest']
assert source['asset_name'] == reviewed['asset_name'] and source['accepted_asset']['digest'] == reviewed['digest']
assert state.get('automatic') == [uuid]
assert source['installed']['asset'] == source['accepted_asset']
assert source['installed']['path'] == str(root)
metadata=json.loads((root/'metadata.json').read_text()); assert metadata['uuid']==uuid
assert (root/'extension.js').is_file()
PY
    test "$(gsettings get org.gnome.shell enabled-extensions)" = "$registered_apply_enabled"
    test "$(gsettings get org.gnome.shell disabled-extensions)" = "$registered_apply_disabled"
    test "$(systemctl --user is-active extstream-check.timer 2>/dev/null || true)" = "$registered_apply_timer"
    test "$(systemctl --user is-enabled extstream-check.timer 2>/dev/null || true)" = "$registered_apply_timer_enabled"
    live_extstream doctor "$local_update" > "$HOME/native-apply-registered-doctor.log"
    grep -F 'Installed identity: matches recorded local fingerprint' "$HOME/native-apply-registered-doctor.log"
    test ! -e "$XDG_DATA_HOME/gnome-shell/extension-updates/$local_update"
    echo 'native registered-only auto apply assertions passed'
    cp "$HOME/native-registered-before-apply.json" "$registry"
    if [[ -e "$HOME/native-registered-background-was-present" ]]; then
        cp "$HOME/native-registered-background-before-apply.json" "$XDG_STATE_HOME/extstream/background.json"
    else
        rm -f -- "$XDG_STATE_HOME/extstream/background.json"
    fi
    rm -rf -- "$installed" "$XDG_DATA_HOME/extstream/$local_update/staging" "$XDG_STATE_HOME/extstream/intent.json"
    preview_log="$HOME/registered-preview.log"
    env -u EXTSTREAM_GITHUB_TOKEN \
        HTTPS_PROXY=http://127.0.0.1:1 https_proxy=http://127.0.0.1:1 \
        ALL_PROXY=http://127.0.0.1:1 all_proxy=http://127.0.0.1:1 \
        NO_PROXY= no_proxy= \
        "$HOME/extstream" update "$local_update" --dry-run > "$preview_log"
    grep -F "Review the accepted pin with: extstream install $local_update --dry-run" "$preview_log"
    grep -F 'This verifies the exact registered pin without installing files or choosing the latest release.' "$preview_log"
    grep -F "After reviewing the preview, retry that same pin with: extstream install $local_update" "$preview_log"
    grep -F "For offline installation of this UUID, use: extstream install $local_update" "$preview_log"
    grep -F "To adopt existing files, use \`extstream adopt $local_update\` after reviewing the local snapshot." "$preview_log"
    sha256sum -c "$HOME/native-registered-only.sha256"
    test ! -e "$installed"
    test ! -e "$XDG_DATA_HOME/gnome-shell/extension-updates/$local_update"
    test ! -e "$XDG_STATE_HOME/extstream/intent.json"
    rm "$preview_log"
    offline_install() {
        env -u EXTSTREAM_GITHUB_TOKEN HTTPS_PROXY=http://127.0.0.1:1 \
            https_proxy=http://127.0.0.1:1 ALL_PROXY=http://127.0.0.1:1 \
            all_proxy=http://127.0.0.1:1 NO_PROXY= no_proxy= "$HOME/extstream" install "$url" "$@"
    }
    if offline_install </dev/null > "$HOME/native-registered-offline.log" 2>&1; then
        echo "Unexpected installation through a failing proxy"
        exit 1
    fi
    grep -F 'Continue registered release' "$HOME/native-registered-offline.log"
    grep -F 'registration only (local files not verified)' "$HOME/native-registered-offline.log"
    grep -F "retry: extstream install $normalized_url" "$HOME/native-registered-offline.log"
    sha256sum -c "$HOME/native-registered-only.sha256"
    test ! -e "$installed"
    test ! -e "$XDG_STATE_HOME/extstream/intent.json"
    cp "$registry" "$HOME/native-registered-only.json"
    # A conflicting integration must not undo a successful installation
    # or be overwritten by guided scheduling. No handler is executed.
    custom_handler="$XDG_DATA_HOME/extstream-notifications/handler.js"
    mkdir -p "$(dirname "$custom_handler")"
    test ! -e "$custom_handler"
    printf '// User-owned conflict fixture\n' > "$custom_handler"
    sha256sum "$custom_handler" > "$HOME/native-install-custom-handler.sha256"
    printf 'y\n' | live_extstream install "$url" > "$HOME/native-registered-retry.log" 2>&1
    grep -F 'Continue registered release' "$HOME/native-registered-retry.log"
    grep -F 'Installed: ' "$HOME/native-registered-retry.log"
    grep -F 'latest release not checked' "$HOME/native-registered-retry.log"
    grep -F 'Log out and back in' "$HOME/native-registered-retry.log"
    grep -F 'Update mode: notify.' "$HOME/native-registered-retry.log"
    grep -F 'Update scheduling could not be confirmed' "$HOME/native-registered-retry.log"
    grep -F 'Inspect extstream status; use extstream setup' "$HOME/native-registered-retry.log"
    if grep -E 'Periodic updates configured\.|Scheduled updates: enabled' "$HOME/native-registered-retry.log"; then
        echo "Unexpected scheduling success with a custom handler"
        exit 1
    fi
    sha256sum -c "$HOME/native-install-custom-handler.sha256"
    test ! -e "$XDG_CONFIG_HOME/systemd/user/extstream-check.timer"
    test ! -e "$XDG_STATE_HOME/extstream/intent.json"
    test -f "$installed/extension.js"
    python3 - "$HOME/native-registered-only.json" "$registry" <<'PY'
import json, sys
before, after = (json.load(open(p)) for p in sys.argv[1:])
old, = before["sources"]
new, = after["sources"]
assert old.get("installed") is None
assert new["installed"]["asset"] == old["accepted_asset"]
assert {k: v for k, v in new.items() if k != "installed"} == {k: v for k, v in old.items() if k != "installed"}
assert not after.get("automatic") and not after.get("deliveries")
PY
    sha256sum "$registry" "$installed/metadata.json" "$installed/extension.js" > "$HOME/native-registered-installed.sha256"
    if offline_install </dev/null > "$HOME/native-managed-offline.log" 2>&1; then
        echo "Unexpected successful remote freshness check through failing proxy"
        exit 1
    fi
    grep -F 'recorded installation' "$HOME/native-managed-offline.log"
    grep -F 'Remote status not yet checked.' "$HOME/native-managed-offline.log"
    grep -F 'installation recorded (not a live verification)' "$HOME/native-managed-offline.log"
    sha256sum -c "$HOME/native-registered-installed.sha256"
    sha256sum -c "$HOME/native-install-custom-handler.sha256"
    rm "$custom_handler"
    printf 'n\n' | live_extstream install "$url" > "$HOME/native-registered-healthy.log"
    grep -F "Already managed: $local_update" "$HOME/native-registered-healthy.log"
    grep -F 'Scheduling unchanged' "$HOME/native-registered-healthy.log"
    sha256sum -c "$HOME/native-registered-installed.sha256"
    test ! -e "$XDG_CONFIG_HOME/systemd/user/extstream-check.timer"
    mv "$installed" "$HOME/native-registered-retry-preserved"
    mv "$XDG_STATE_HOME/extstream" "$HOME/native-registered-retry-state"
    # Restore the exact original registered-only fixture, with no handler
    # or timer. Exercise cancellation and separate first-time scheduling
    # consent in the registered Wayland session, not the offline TTY test.
    mkdir -m 0700 "$XDG_STATE_HOME/extstream"
    cp "$HOME/native-registered-only.json" "$registry"
    sha256sum -c "$HOME/native-registered-only.sha256"
    test ! -e "$installed"
    test ! -e "$XDG_CONFIG_HOME/systemd/user/extstream-check.timer"
    printf 'n\n' | live_extstream install "$url" > "$HOME/native-registered-cancel.log"
    grep -F 'latest release not checked' "$HOME/native-registered-cancel.log"
    grep -F 'Cancelled; no source or extension files changed.' "$HOME/native-registered-cancel.log"
    sha256sum -c "$HOME/native-registered-only.sha256"
    test ! -e "$installed"
    test ! -e "$XDG_CONFIG_HOME/systemd/user/extstream-check.timer"
    printf 'y\ny\n' | live_extstream install "$url" > "$HOME/native-registered-first-schedule.log" 2>&1
    grep -F 'Continue registered release' "$HOME/native-registered-first-schedule.log"
    grep -F 'latest release not checked' "$HOME/native-registered-first-schedule.log"
    grep -F 'Installed: ' "$HOME/native-registered-first-schedule.log"
    grep -F 'Update mode: notify.' "$HOME/native-registered-first-schedule.log"
    grep -F 'Enable periodic update checks and notifications for tracked extensions? [y/N]' "$HOME/native-registered-first-schedule.log"
    grep -F 'Scheduled updates: enabled (periodic checks and notifications configured).' "$HOME/native-registered-first-schedule.log"
    if grep -F 'Checking the latest published release...' "$HOME/native-registered-first-schedule.log"; then
        echo "Unexpected latest-release discovery during exact-pin retry"
        exit 1
    fi
    test -f "$installed/extension.js"
    test ! -e "$XDG_STATE_HOME/extstream/intent.json"
    python3 - "$HOME/native-registered-only.json" "$registry" <<'PY'
import json, sys
before, after = (json.load(open(p)) for p in sys.argv[1:])
old, = before["sources"]
new, = after["sources"]
assert old.get("installed") is None
assert new["installed"]["asset"] == old["accepted_asset"]
assert {k: v for k, v in new.items() if k != "installed"} == {k: v for k, v in old.items() if k != "installed"}
assert not after.get("automatic") and not after.get("deliveries")
PY
    systemctl --user is-enabled extstream-check.timer
    systemctl --user is-active extstream-check.timer
    # Keep the real enabled/active assertions above. Stop future timer
    # activations at this boundary, then let any initial OnStartupSec check
    # finish before pause takes the registry lock. The service has a
    # 25-minute systemd timeout; fail clearly if it does not quiesce.
    systemctl --user stop extstream-check.timer
    service_quiet=false
    for ((attempt=0; attempt<1500; attempt++)); do
        if ! systemctl --user is-active --quiet extstream-check.service; then
            service_quiet=true
            break
        fi
        sleep 1
    done
    test "$service_quiet" = true
    live_extstream pause
    if systemctl --user is-enabled --quiet extstream-check.timer; then
        echo "Pause left the scheduled timer enabled"
        exit 1
    fi
    if systemctl --user is-active --quiet extstream-check.timer; then
        echo "Pause left the scheduled timer active"
        exit 1
    fi
    systemctl --user stop extstream-check.service
    live_extstream unsetup
    test ! -e "$XDG_CONFIG_HOME/systemd/user/extstream-check.timer"
    mv "$installed" "$HOME/native-registered-first-schedule-preserved"
    mv "$XDG_STATE_HOME/extstream" "$HOME/native-registered-first-schedule-state"
    echo "Registered-pin retry and first-time scheduling passed"
    echo "Registered-pin retry, offline local status and independent scheduling conflict passed"
    echo "one-command graphical URL install and adoption passed"
    gsettings get org.gnome.shell enabled-extensions | cmp "$HOME/enabled-before-tty.txt" -
    gsettings get org.gnome.shell disable-user-extensions | cmp "$HOME/disabled-before-tty.txt" -
    # Exercise the real production companion in a separate fixture. Its
    # executable path was rendered before Shell startup; only its controlled
    # response files and the verified pending package are staged now.
    production_probe_dir="$XDG_DATA_HOME/gnome-shell/extensions/$production_probe"
    production_target="$XDG_DATA_HOME/gnome-shell/extension-updates/$production_probe"
    observer_result="$HOME/native-production-notification-observer.json"
    test ! -e "$production_target"
    probe_state=$(busctl --user --timeout=3s --auto-start=no --json=short call \
        org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$production_probe")
    printf '%s\n' "$probe_state" | python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["version"]["data"] == 1 and d["hasUpdate"]["data"] is False; print("Production probe baseline: version=1 hasUpdate=False")'
    python3 - "$production_probe_dir/metadata.json" "$production_target" "$production_probe" <<'PY'
import hashlib, json, pathlib, sys
installed = pathlib.Path(sys.argv[1])
metadata = json.loads(installed.read_text())
assert metadata['uuid'] == sys.argv[3] and metadata['version'] == 1
metadata['version'] = 2
target = pathlib.Path(sys.argv[2])
target.mkdir(parents=True, exist_ok=False)
metadata_path = target / 'metadata.json'
metadata_path.write_text(json.dumps(metadata) + '\n')
(target / 'extension.js').write_text('// Verified pending v2; Shell consumes it at next startup.\n')
(target / 'extstream-verified.sha256').write_text(hashlib.sha256(metadata_path.read_bytes()).hexdigest() + '\n')
assert metadata['uuid'] == sys.argv[3]
PY
    cat > "$HOME/extstream-notification-sources.json" <<JSON
{"format":"extstream-companion-sources","version":1,"sources":[{"uuid":"$production_probe","url":"https://github.com/test/production-probe","mode":"notify","installed_version":"1","available_version":"2","state":"pending"}]}
JSON
    cat > "$HOME/extstream-notification-pending.json" <<JSON
{"format":"extstream-companion-pending","version":1,"pending":[{"uuid":"$production_probe","version":"2"}]}
JSON
    printf 'pending\n' > "$HOME/extstream-notification-fixture-state"
    "$production_binary" sources --json > "$HOME/extstream-notification-sources-readback.json"
    "$production_binary" pending --json > "$HOME/extstream-notification-pending-readback.json"
    python3 - "$HOME/extstream-notification-sources-readback.json" "$HOME/extstream-notification-pending-readback.json" "$production_probe" <<'PY'
import json, pathlib, sys
sources = json.loads(pathlib.Path(sys.argv[1]).read_text())
pending = json.loads(pathlib.Path(sys.argv[2]).read_text())
assert sources == {'format': 'extstream-companion-sources', 'version': 1, 'sources': [
    {'uuid': sys.argv[3], 'url': 'https://github.com/test/production-probe', 'mode': 'notify',
     'installed_version': '1', 'available_version': '2', 'state': 'pending'}]}
assert pending == {'format': 'extstream-companion-pending', 'version': 1,
                    'pending': [{'uuid': sys.argv[3], 'version': '2'}]}
PY
    gsettings get org.gnome.shell enabled-extensions > "$HOME/native-production-enabled-before.txt"
    python3 - "$HOME/native-production-enabled-before.txt" "$production_uuid" "$notification_observer" > "$HOME/native-production-enabled-with.txt" <<'PY'
import ast, sys
enabled = ast.literal_eval(open(sys.argv[1]).read())
for uuid in sys.argv[2:]:
    if uuid not in enabled:
        enabled.append(uuid)
print(repr(enabled))
PY
    python3 - "$HOME/native-production-enabled-before.txt" "$notification_observer" > "$HOME/native-production-observer-enabled.txt" <<'PY'
import ast, sys
enabled = ast.literal_eval(open(sys.argv[1]).read())
if sys.argv[2] not in enabled:
    enabled.append(sys.argv[2])
print(repr(enabled))
PY
    trap 'production_status=$?; trap - EXIT; if test -s "$HOME/native-production-enabled-before.txt"; then gsettings set org.gnome.shell enabled-extensions "$(cat "$HOME/native-production-enabled-before.txt")" || true; fi; gsettings set org.gnome.shell disable-user-extensions "$(cat "$HOME/disabled-before-tty.txt")" || true; cleanup "$production_status"' EXIT
    rm -f -- "$observer_result"
    gsettings set org.gnome.shell enabled-extensions "$(cat "$HOME/native-production-observer-enabled.txt")"
    observer_ready=false
    for ((attempt=0; attempt<15; attempt++)); do
        if test -s "$observer_result"; then observer_ready=true; break; fi
        sleep 1
    done
    test "$observer_ready" = true
    baseline_snapshot=$(python3 - "$observer_result" <<'PY'
import json, pathlib, sys
d=json.loads(pathlib.Path(sys.argv[1]).read_text())
assert d['version'] == 1 and d['hasUpdate'] is False
assert d['count'] == 0
print(f"{d['count']}:{d['sequence']}")
PY
)
    baseline_count=${baseline_snapshot%%:*}
    baseline_sequence=${baseline_snapshot#*:}
    gsettings set org.gnome.shell enabled-extensions "$(cat "$HOME/native-production-enabled-with.txt")"
    production_notified=false
    for ((attempt=0; attempt<20; attempt++)); do
        state_json=$(busctl --user --timeout=3s --auto-start=no --json=short call \
            org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$production_probe" 2>/dev/null) || state_json='{}'
        if printf '%s\n' "$state_json" | python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["version"]["data"] == 1 and d["hasUpdate"]["data"] is True' 2>/dev/null && test -s "$observer_result" && python3 - "$observer_result" "$baseline_count" "$baseline_sequence" <<'PY'
import json, pathlib, sys
d=json.loads(pathlib.Path(sys.argv[1]).read_text())
baseline=int(sys.argv[2])
assert d['sequence'] > int(sys.argv[3])
assert d['version'] == 1 and d['hasUpdate'] is True
assert d['count'] == baseline + 1 and len(d['notifications']) == baseline + 1
assert any(n['title'] == 'Extension Updates Available' and
           n['body'] == 'Extension updates are ready to be installed' and
           n['appId'] in ('org.gnome.Extensions.desktop', 'com.mattjakeman.ExtensionManager.desktop') and n['appName']
           for n in d['notifications'])
PY
        then
            production_notified=true
            break
        fi
        sleep 1
    done
    test "$production_notified" = true
    python3 - "$observer_result" "$baseline_count" "$baseline_sequence" <<'PY'
import json, pathlib, sys
d=json.loads(pathlib.Path(sys.argv[1]).read_text())
assert d['sequence'] > int(sys.argv[3])
assert d['count'] == int(sys.argv[2]) + 1 and d['hasUpdate'] is True
PY
    # Re-enabling the actual production test companion must leave the native
    # notification count unchanged because Shell now reports hasUpdate=true.
    sequence_before_disable=$(python3 - "$observer_result" <<'PY'
import json, pathlib, sys
print(json.loads(pathlib.Path(sys.argv[1]).read_text())['sequence'])
PY
)
    gsettings set org.gnome.shell enabled-extensions "$(cat "$HOME/native-production-observer-enabled.txt")"
    observer_only_states=$(busctl --user --timeout=3s --auto-start=no --json=short call \
        org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$production_uuid")
    printf '%s\n' "$observer_only_states" | python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["state"]["data"] != 1'
    observer_only_states=$(busctl --user --timeout=3s --auto-start=no --json=short call \
        org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$notification_observer")
    printf '%s\n' "$observer_only_states" | python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["state"]["data"] == 1'
    sleep 1
    rm -f -- "$observer_result"
    gsettings set org.gnome.shell enabled-extensions "$(cat "$HOME/native-production-enabled-with.txt")"
    sleep 2
    rm -f -- "$observer_result"
    reenabled_ready=false
    for ((attempt=0; attempt<15; attempt++)); do
        if test -s "$observer_result"; then reenabled_ready=true; break; fi
        sleep 1
    done
    test "$reenabled_ready" = true
    python3 - "$observer_result" "$baseline_count" "$sequence_before_disable" <<'PY'
import json, pathlib, sys
d=json.loads(pathlib.Path(sys.argv[1]).read_text())
assert d['sequence'] > int(sys.argv[3])
assert d['version'] == 1 and d['hasUpdate'] is True
assert d['count'] == int(sys.argv[2]) + 1 and len(d['notifications']) == int(sys.argv[2]) + 1
PY
    state_json=$(busctl --user --timeout=3s --auto-start=no --json=short call \
        org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$production_probe")
    printf '%s\n' "$state_json" | python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["version"]["data"] == 1 and d["hasUpdate"]["data"] is True'
    production_state_json=$(busctl --user --timeout=3s --auto-start=no --json=short call \
        org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$production_uuid")
    printf '%s\n' "$production_state_json" | python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["state"]["data"] == 1'
    gsettings set org.gnome.shell enabled-extensions "$(cat "$HOME/native-production-enabled-before.txt")"
    gsettings set org.gnome.shell disable-user-extensions "$(cat "$HOME/disabled-before-tty.txt")"
    gsettings get org.gnome.shell enabled-extensions | cmp "$HOME/native-production-enabled-before.txt" -
    gsettings get org.gnome.shell disable-user-extensions | cmp "$HOME/disabled-before-tty.txt" -
    echo "Production notification fixture emitted one native notification; verified v2 remains pending for next Shell startup"
fi
if [[ "$phase" == after ]]; then
    # The pre-existing TTY tests never touch these native fixtures.
    sha256sum -c "$HOME/native-fresh.sha256"
    busctl --user --timeout=3s --auto-start=no --json=short call org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions ListExtensions |
        python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert sys.argv[1] in d; print("native fresh UUID recognized after next Shell startup")' "$native_fresh"
    test ! -e "$native_pending"
    grep -Fx 'prepared version 2' "$fixture/native-update-marker"
    python3 - "$fixture/metadata.json" <<'PY'
import json, sys
assert json.load(open(sys.argv[1]))["version"] == 2
PY
    busctl --user --timeout=3s --auto-start=no --json=short call org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$sentinel" |
        python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["state"]["data"] == 1 and d["version"]["data"] == 2'
    echo "native pending update applied at next Shell startup"
    test "$(stat -c %a "$fixture/assets/data")" = 600
    test "$(stat -c %a "$fixture/assets/executable")" = 700
    test -d "$fixture/assets/empty"
    XDG_STATE_HOME="$HOME/native-delivery-state" EXTSTREAM_NATIVE_DELIVERY_PHASE=after \
        "$HOME/host-test" --ignored --exact host_native_delivery_fingerprint --nocapture
    gsettings get org.gnome.shell enabled-extensions > "$HOME/native-enabled-after.txt"
    gsettings get org.gnome.shell disable-user-extensions | cmp "$HOME/disabled-before-tty.txt" -
    ready=false
    for ((attempt=0; attempt<30; attempt++)); do
        kill -0 "$shell_pid"
        if test -f "$XDG_DATA_HOME/extstream-ci-active-version" &&
            test "$(cat "$XDG_DATA_HOME/extstream-ci-active-version")" = 2; then
            ready=true
            break
        fi
        sleep 2
    done
    test "$ready" = true
    # Exercise real CLI adoption and forgetting a recorded backup after
    # re-login, without ever activating the downloaded GitHub package.
    gsettings get org.gnome.shell enabled-extensions > "$HOME/adopt-enabled-before.txt"
    if "$HOME/extstream" remove "$local_update" > "$HOME/remove-refusal.txt" 2>&1; then
        echo "Unexpected removal while a backup is recorded"
        exit 1
    fi
    cat "$HOME/remove-refusal.txt"
    grep -F 'Previous tree is recorded' "$HOME/remove-refusal.txt"
    mv "$XDG_DATA_HOME/extstream/$local_update/previous" "$HOME/retained-ci-backup"
    # Forgetting tracking does not touch a competing official update.
    pending="$XDG_DATA_HOME/gnome-shell/extension-updates/$local_update"
    mkdir -p "$pending"
    printf '%s\n' 'preserve pending fixture' > "$pending/marker"
    "$HOME/extstream" remove "$local_update" --backup-moved
    grep -Fx 'preserve pending fixture' "$pending/marker"
    rm "$pending/marker"
    rmdir "$pending"
    # Scope the credential to the API calls, not the compositor or user bus.
    test -s "$HOME/.extstream-ci-token"
    live_extstream() {
        EXTSTREAM_GITHUB_TOKEN="$(cat "$HOME/.extstream-ci-token")" "$HOME/extstream" "$@"
    }
    printf 'y\n' | live_extstream add https://github.com/Vyachean/gnome-extension-transcode-searchapp 51
    "$HOME/extstream" list > "$HOME/before-adoption.txt"
    grep -F "$local_update" "$HOME/before-adoption.txt"
    printf 'n\n' | live_extstream adopt "$local_update"
    "$HOME/extstream" list > "$HOME/cancelled-adoption.txt"
    cmp "$HOME/before-adoption.txt" "$HOME/cancelled-adoption.txt"
    printf 'y\n' | live_extstream adopt "$local_update"
    "$HOME/extstream" list | grep -F 'Recorded installation: adopted fingerprint'
    "$HOME/extstream" doctor "$local_update" > "$HOME/adoption-doctor.txt" 2>&1 || true
    cat "$HOME/adoption-doctor.txt"
    grep -F 'Installed identity: matches recorded local fingerprint' "$HOME/adoption-doctor.txt"
    grep -F 'Shell state: active' "$HOME/adoption-doctor.txt"
    bash "$HOME/background-host-test"
    rm -f "$HOME/native-ui-enabled" "$HOME/native-ui-request" \
        "$HOME/native-ui-request.tmp" "$HOME/native-ui-go" \
        "$HOME/native-ui-result" "$HOME/native-ui-ready"
    gsettings get org.gnome.shell enabled-extensions | cmp "$HOME/adopt-enabled-before.txt" -
    test -f "$HOME/retained-ci-backup/version.txt"
    "$HOME/extstream" remove "$local_update"
    "$HOME/extstream" list | grep -F 'No registered sources.'
    test -f "$XDG_DATA_HOME/gnome-shell/extensions/$local_update/version.txt"
    test -f "$HOME/retained-ci-backup/version.txt"
    # Independent inactive synthetic UUID and isolated registry. The next
    # real startup must encounter an actual permission-induced move failure.
    XDG_STATE_HOME="$HOME/native-mover-failure-state" EXTSTREAM_NATIVE_DELIVERY_PHASE=before \
        "$HOME/host-test" --ignored --exact host_native_mover_failure --nocapture
fi
if [[ "$phase" == again ]]; then
    test ! -e "$native_pending"
    grep -Fx 'prepared version 3' "$fixture/native-update-marker"
    python3 - "$fixture/metadata.json" <<'PY'
import json, sys
assert json.load(open(sys.argv[1]))["version"] == 3
PY
    busctl --user --timeout=3s --auto-start=no --json=short call org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$sentinel" |
        python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["state"]["data"] == 1 and d["version"]["data"] == 3'
    adapter_probe_dir="$XDG_DATA_HOME/gnome-shell/extensions/$adapter_probe"
    test -f "$adapter_probe_dir/metadata.json"
    test ! -e "$XDG_DATA_HOME/gnome-shell/extension-updates/$adapter_probe"
    python3 - "$adapter_probe_dir/metadata.json" "$adapter_probe" <<'PY'
import json, sys
metadata = json.load(open(sys.argv[1]))
assert metadata['uuid'] == sys.argv[2] and metadata['version'] == 2
PY
    busctl --user --timeout=3s --auto-start=no --json=short call org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$adapter_probe" |
        python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["version"]["data"] == 2 and d["hasUpdate"]["data"] is False'
    echo "Adapter probe after next Shell startup: uuid=$adapter_probe installed-version=2 pending-absent hasUpdate=False"
    XDG_STATE_HOME="$HOME/native-delivery-state" EXTSTREAM_NATIVE_DELIVERY_PHASE=again \
        "$HOME/host-test" --ignored --exact host_native_delivery_fingerprint --nocapture
    gsettings get org.gnome.shell enabled-extensions | cmp "$HOME/native-enabled-after.txt" -
    gsettings get org.gnome.shell disable-user-extensions | cmp "$HOME/disabled-before-tty.txt" -
    echo "Second pending update applied and reconciled at ordinary Shell startup"
    grep -F 'Failed to install extension updates for extstream-mover-failure@example.org' "$HOME/registered-shell.log"
    XDG_STATE_HOME="$HOME/native-mover-failure-state" EXTSTREAM_NATIVE_DELIVERY_PHASE=after \
        "$HOME/host-test" --ignored --exact host_native_mover_failure --nocapture
fi
if [[ "$phase" == after ]]; then
    production_probe_dir="$XDG_DATA_HOME/gnome-shell/extensions/$production_probe"
    test ! -e "$XDG_DATA_HOME/gnome-shell/extension-updates/$production_probe"
    python3 - "$production_probe_dir/metadata.json" "$production_probe" <<'PY'
import json, pathlib, sys
d=json.loads(pathlib.Path(sys.argv[1]).read_text())
assert d['uuid'] == sys.argv[2] and d['version'] == 2
PY
    busctl --user --timeout=3s --auto-start=no --json=short call org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$production_probe" |
        python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["version"]["data"] == 2 and d["hasUpdate"]["data"] is False'
    echo "Production probe after ordinary Shell startup: uuid=$production_probe installed-version=2 pending-absent hasUpdate=False"
    # Isolated prototype: the temporary Shell extension marks a synthetic,
    # locally validated pending tree as ready through GNOME's native API.
    adapter_dir="$XDG_DATA_HOME/gnome-shell/extensions/$adapter_uuid"
    adapter_target="$XDG_DATA_HOME/gnome-shell/extension-updates/$adapter_probe"
    adapter_first_result="$HOME/native-adapter-result-1.json"
    adapter_second_result="$HOME/native-adapter-result-2.json"
    python3 - "$native_pending" > "$HOME/native-pending-before.sha256" <<'PY'
import hashlib, pathlib, sys
root = pathlib.Path(sys.argv[1])
assert root.is_dir(), f'real native pending tree missing: {root}'
items = [(p.relative_to(root).as_posix(), p.stat().st_mode & 0o777, hashlib.sha256(p.read_bytes()).hexdigest()) for p in sorted(x for x in root.rglob('*') if x.is_file())]
print(hashlib.sha256(repr(items).encode()).hexdigest())
PY
    rm -f -- "$adapter_first_result" "$adapter_second_result" "$HOME/native-adapter-invocation-count"
    test ! -e "$adapter_target" || { echo "Adapter probe pending path already exists: $adapter_target" >&2; exit 1; }
    probe_installed="$XDG_DATA_HOME/gnome-shell/extensions/$adapter_probe"
    probe_state=$(busctl --user --timeout=3s --auto-start=no --json=short call org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$adapter_probe")
    printf '%s\n' "$probe_state" | python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["version"]["data"] == 1 and d["hasUpdate"]["data"] is False; print("Adapter probe before notify: uuid=extstream-update-probe@example.org version=1 hasUpdate=False")' || { echo 'Adapter probe must be installed, recognized, and have no update before experiment' >&2; exit 1; }
    python3 - "$probe_installed/metadata.json" "$adapter_target" "$adapter_probe" <<'PY'
import json, pathlib, sys
metadata = json.loads(pathlib.Path(sys.argv[1]).read_text())
metadata['version'] += 1
target = pathlib.Path(sys.argv[2])
target.mkdir(parents=True, exist_ok=False)
(target / 'metadata.json').write_text(json.dumps(metadata) + '\n')
(target / 'extension.js').write_text('// Synthetic pending update; never executed in this session.\n')
assert metadata['uuid'] == sys.argv[3]
PY
    trap 'adapter_status=$?; if test -s "$HOME/native-adapter-enabled-before.txt"; then gsettings set org.gnome.shell enabled-extensions "$(cat "$HOME/native-adapter-enabled-before.txt")" || true; fi; if (( adapter_status != 0 )); then (exit "$adapter_status"); fi; cleanup' EXIT
    # Bind this test entry to the current fixture identity and exact pending
    # metadata before the adapter is enabled or run.
    python3 - "$probe_installed/metadata.json" "$adapter_target/metadata.json" "$adapter_probe" <<'PY'
import hashlib, json, pathlib, sys
installed, pending = (json.loads(pathlib.Path(p).read_text()) for p in sys.argv[1:3])
assert installed['uuid'] == pending['uuid'] == sys.argv[3]
assert int(pending['version']) == int(installed['version']) + 1
digest = hashlib.sha256(pathlib.Path(sys.argv[2]).read_bytes()).hexdigest()
pathlib.Path(sys.argv[2]).with_name('extstream-verified.sha256').write_text(digest + '\n')
PY
    gsettings get org.gnome.shell enabled-extensions > "$HOME/native-adapter-enabled-before.txt"
    python3 - "$HOME/native-adapter-enabled-before.txt" "$adapter_uuid" > "$HOME/native-adapter-enabled-with.txt" <<'PY'
import ast, sys
enabled = ast.literal_eval(open(sys.argv[1]).read())
if sys.argv[2] not in enabled:
    enabled.append(sys.argv[2])
print(repr(enabled))
PY
    gsettings set org.gnome.shell enabled-extensions "$(cat "$HOME/native-adapter-enabled-with.txt")"
    adapter_loaded=false
    for ((attempt=0; attempt<15; attempt++)); do
        if test -s "$adapter_first_result"; then
            adapter_loaded=true
            break
        fi
        sleep 1
    done
    test "$adapter_loaded" = true
    python3 - "$adapter_first_result" "$adapter_probe" <<'PY'
import json, pathlib, sys
d = json.loads(pathlib.Path(sys.argv[1]).read_text())
assert d['uuid'] == sys.argv[2] and d['version'] == 2 and d['invocation'] == 1
assert d['pending'] is True and d['invoked'] is True
assert d['before'] == 0 and d['sourceCount'] == 1
assert len(d['notifications']) == 1
n = d['notifications'][0]
assert n['title'] == 'Extension Updates Available'
assert n['body'] == 'Extension updates are ready to be installed'
assert n['appId'] in ('org.gnome.Extensions.desktop', 'com.mattjakeman.ExtensionManager.desktop')
assert n['appName']
PY
    state_json=$(busctl --user --timeout=3s --auto-start=no --json=short call \
        org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$adapter_probe")
    printf '%s\n' "$state_json" | python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["version"]["data"] == 1 and d["hasUpdate"]["data"] is True'
    state_ready=false
    for ((attempt=0; attempt<15; attempt++)); do
        state_json=$(busctl --user --timeout=3s --auto-start=no --json=short call \
            org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$adapter_probe" 2>/dev/null) || state_json='{}'
        if printf '%s\n' "$state_json" | python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["version"]["data"] == 1 and d["hasUpdate"]["data"] is True' 2>/dev/null; then
            state_ready=true
        fi
        printf 'Adapter observed Shell extension state: state=%s hasUpdate=%s\n' \
            "$(printf '%s\n' "$state_json" | python3 -c 'import json,sys; d=json.load(sys.stdin).get("data", [{}])[0]; print(d.get("state", {}).get("data", "unavailable"))')" \
            "$(printf '%s\n' "$state_json" | python3 -c 'import json,sys; d=json.load(sys.stdin).get("data", [{}])[0]; print(d.get("hasUpdate", {}).get("data", "unavailable"))')"
        test "$state_ready" != true || break
        sleep 1
    done
    test "$state_ready" = true
    # Disable and re-enable the adapter in this Shell session. The native
    # update source is session-deduplicated by GNOME and must remain singular.
    gsettings set org.gnome.shell enabled-extensions "$(cat "$HOME/native-adapter-enabled-before.txt")"
    sleep 1
    rm -f -- "$adapter_second_result"
    gsettings set org.gnome.shell enabled-extensions "$(cat "$HOME/native-adapter-enabled-with.txt")"
    for ((attempt=0; attempt<15; attempt++)); do
        if test -s "$adapter_second_result"; then
            break
        fi
        sleep 1
    done
    python3 - "$adapter_second_result" "$adapter_probe" <<'PY'
import json, pathlib, sys
d = json.loads(pathlib.Path(sys.argv[1]).read_text())
assert d['uuid'] == sys.argv[2] and d['version'] == 2 and d['invocation'] == 2
assert d['pending'] is True and d['invoked'] is True
assert d['before'] == 1 and d['sourceCount'] == 1
assert len(d['notifications']) == 1
n = d['notifications'][0]
assert n['title'] == 'Extension Updates Available'
assert n['body'] == 'Extension updates are ready to be installed'
assert n['appId'] in ('org.gnome.Extensions.desktop', 'com.mattjakeman.ExtensionManager.desktop')
assert n['appName']
PY
    state_json=$(busctl --user --timeout=3s --auto-start=no --json=short call \
        org.gnome.Shell /org/gnome/Shell org.gnome.Shell.Extensions GetExtensionInfo s "$adapter_probe")
    printf '%s\n' "$state_json" | python3 -c 'import json,sys; d=json.load(sys.stdin)["data"][0]; assert d["version"]["data"] == 1 and d["hasUpdate"]["data"] is True'
    echo "Adapter probe after notify: uuid=$adapter_probe installed-version=1 pending-version=2 hasUpdate=True"
    python3 - "$native_pending" "$HOME/native-pending-before.sha256" <<'PY'
import hashlib, pathlib, sys
root = pathlib.Path(sys.argv[1])
items = [(p.relative_to(root).as_posix(), p.stat().st_mode & 0o777, hashlib.sha256(p.read_bytes()).hexdigest()) for p in sorted(x for x in root.rglob('*') if x.is_file())]
actual = hashlib.sha256(repr(items).encode()).hexdigest()
assert actual == pathlib.Path(sys.argv[2]).read_text().strip(), 'real native pending tree changed during adapter probe'
PY
    gsettings set org.gnome.shell enabled-extensions "$(cat "$HOME/native-adapter-enabled-before.txt")"
    rm -rf -- "$adapter_dir"
    echo "Test-only native notification evidence recorded; pending probe version 2 retained for next Shell startup"
fi
touch "$HOME/registered-$phase-passed"
echo "Registered Wayland phase $phase passed"
