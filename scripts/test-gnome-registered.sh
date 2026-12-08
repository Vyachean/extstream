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
trap 'printf "Graphical fixture failed: status=%s line=%s command=%s\n" "$?" "$LINENO" "$BASH_COMMAND" >&2' ERR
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
fixture="$XDG_DATA_HOME/gnome-shell/extensions/$sentinel"
native_pending="$XDG_DATA_HOME/gnome-shell/extension-updates/$sentinel"
fresh_tree="$XDG_DATA_HOME/gnome-shell/extensions/$native_fresh"
if [[ "$phase" == before ]]; then
    mkdir -p "$fixture"
    printf '{"uuid":"%s","name":"CI sentinel","description":"Local fixture","shell-version":["51"],"version":1}\n' "$sentinel" > "$fixture/metadata.json"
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
const expectedTitle = 'Extension update available';
const expectedBody = 'transcode-appsearch@vyachean.github.io: ';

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
            if (!GLib.file_test(request, GLib.FileTest.EXISTS))
                return;
            const [ok, bytes] = GLib.file_get_contents(request);
            GLib.unlink(request);
            const operation = new TextDecoder().decode(bytes).trim();
            if (!ok || !['dismiss', 'update', 'uncertain-result'].includes(operation))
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
        const source = tray.getSources().find(s => s._appId === 'io.github.Vyachean.Extstream');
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
        const notification = source?.notifications.find(n =>
            n.id === 'transcode-appsearch@vyachean.github.io' &&
            n.title === expectedTitle && n.body?.startsWith(expectedBody));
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
# A typical Shell umask differs from Extstream's private preparation umask.
(umask 022; exec gnome-shell --wayland --headless --virtual-monitor 1024x768 --wayland-display="$WAYLAND_DISPLAY") > "$HOME/registered-shell.log" 2>&1 &
shell_pid=$!
cleanup() {
    status=$?
    trap - EXIT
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
    installed="$XDG_DATA_HOME/gnome-shell/extensions/$local_update"
    live_extstream() {
        EXTSTREAM_GITHUB_TOKEN="$(cat "$HOME/.extstream-ci-token")" "$HOME/extstream" "$@"
    }
    # Register the production handler with a stable executable symlink, as
    # for a package-manager upgrade. The descriptor will never be edited
    # after registration. Only this disposable fixture's symlink is switched.
    action_bin="$HOME/native-ci-bin"
    mkdir -m 0700 "$action_bin"
    ln -s "$HOME/extstream" "$action_bin/extstream"
    export PATH="$action_bin:$PATH"
    test ! -e "$installed"
    live_extstream install "$url" --dry-run
    printf 'n\n' | live_extstream install "$url"
    printf '\n' | live_extstream install "$url"
    "$HOME/extstream" list | grep -F 'No registered sources.'
    test ! -e "$installed"
    printf 'y\n' | live_extstream install "$url"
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

    # Simulate the actual v1.0.0 integration files: only the legacy
    # service/timer existed, and the user may have a custom drop-in.
    migration_units="$XDG_CONFIG_HOME/systemd/user"
    migration_registry="$XDG_STATE_HOME/extstream/state.json"
    sha256sum "$migration_registry" > "$HOME/native-migration-registry.sha256"
    cp "$migration_units/extstream-check.service" "$HOME/native-current-service"
    cp "$migration_units/extstream-check.timer" "$HOME/native-current-timer"
    mkdir -p "$migration_units/extstream-check.service.d"
    printf '# User-owned fixture drop-in\n' > "$migration_units/extstream-check.service.d/user.conf"
    sha256sum "$migration_units/extstream-check.service.d/user.conf" > "$HOME/native-migration-dropin.sha256"
    seed_legacy_setup() {
        cat > "$migration_units/extstream-check.service" <<UNIT
[Unit]
Description=Check Extstream sources for release candidates

[Service]
Type=oneshot
ExecStart=$action_bin/extstream background-check
TimeoutStartSec=25min
NoNewPrivileges=yes
UMask=0077
UNIT
        rm "$XDG_DATA_HOME/applications/$app_id.desktop" "$service_descriptor" \
            "$XDG_DATA_HOME/extstream-notifications/handler.js"
        systemctl --user daemon-reload
    }
    check_migration_files() {
        cmp "$HOME/native-current-service" "$migration_units/extstream-check.service"
        cmp "$HOME/native-current-timer" "$migration_units/extstream-check.timer"
        cmp "$HOME/native-action-service.original" "$service_descriptor"
        test -f "$XDG_DATA_HOME/applications/$app_id.desktop"
        test -f "$XDG_DATA_HOME/extstream-notifications/handler.js"
        sha256sum -c "$HOME/native-migration-registry.sha256"
        sha256sum -c "$HOME/native-migration-dropin.sha256"
        "$HOME/extstream" list | grep -F 'Update mode: notify'
    }
    seed_legacy_setup
    # Model the stable absolute ExecStart of a Homebrew user unit, without
    # the interactive shell's bin directory on PATH.
    EXTSTREAM_GITHUB_TOKEN="$(cat "$HOME/.extstream-ci-token")" \
        PATH=/usr/bin:/bin "$action_bin/extstream" background-check
    check_migration_files
    systemctl --user is-enabled extstream-check.timer
    systemctl --user is-active extstream-check.timer
    echo "Legacy setup migration preserved enabled active timer and source permissions"

    systemctl --user disable --now extstream-check.timer
    systemctl --user stop extstream-check.service
    # Refuse mismatched configuration before writing or resuming a timer.
    mismatch_config="$HOME/extstream-mismatched-config"
    mkdir -m 0700 "$mismatch_config"
    if XDG_CONFIG_HOME="$mismatch_config" live_extstream setup > "$HOME/native-config-mismatch.log" 2>&1; then
        echo "Unexpected setup with a mismatched manager configuration"
        exit 1
    fi
    grep -F 'XDG_CONFIG_HOME differ' "$HOME/native-config-mismatch.log"
    test ! -e "$mismatch_config/systemd"
    cmp "$HOME/native-current-service" "$migration_units/extstream-check.service"
    # A competing unit in the runtime search path must also refuse setup.
    competing_units="$XDG_RUNTIME_DIR/systemd/user"
    mkdir -p "$competing_units"
    test ! -e "$competing_units/extstream-check.service"
    printf '[Unit]\nDescription=Competing fixture\n[Service]\nExecStart=/usr/bin/false\n' > "$competing_units/extstream-check.service"
    sha256sum "$competing_units/extstream-check.service" > "$HOME/native-competing-unit.sha256"
    systemctl --user daemon-reload
    if live_extstream setup > "$HOME/native-competing-unit.log" 2>&1; then
        echo "Unexpected setup with a competing unit"
        exit 1
    fi
    grep -F 'Competing systemd unit path' "$HOME/native-competing-unit.log"
    sha256sum -c "$HOME/native-competing-unit.sha256"
    cmp "$HOME/native-current-service" "$migration_units/extstream-check.service"
    test "$(systemctl --user is-enabled extstream-check.timer || true)" = disabled
    test "$(systemctl --user is-active extstream-check.timer || true)" = inactive
    rm "$competing_units/extstream-check.service"
    systemctl --user daemon-reload
    # The normal default root remains usable when the invoking variable is
    # unset; the manager's explicit equivalent value is not a mismatch.
    EXTSTREAM_GITHUB_TOKEN="$(cat "$HOME/.extstream-ci-token")" \
        env -u XDG_CONFIG_HOME "$HOME/extstream" install "$url" > "$HOME/native-config-default.log" 2>&1
    grep -F "Already managed: $local_update" "$HOME/native-config-default.log"
    grep -F 'timer enablement and start state unchanged' "$HOME/native-config-default.log"
    test "$(systemctl --user is-enabled extstream-check.timer || true)" = disabled
    test "$(systemctl --user is-active extstream-check.timer || true)" = inactive
    seed_legacy_setup
    live_extstream update "$local_update" --dry-run </dev/null
    test ! -e "$service_descriptor"
    grep -F 'Description=Check Extstream sources for release candidates' "$migration_units/extstream-check.service"
    live_extstream update "$local_update" </dev/null
    check_migration_files
    test "$(systemctl --user is-enabled extstream-check.timer || true)" = disabled
    test "$(systemctl --user is-active extstream-check.timer || true)" = inactive
    live_extstream background-check > "$HOME/native-migration-repeat.log"
    if grep -F 'Periodic update integration configured' "$HOME/native-migration-repeat.log"; then
        echo "Current integration was unnecessarily reloaded"
        exit 1
    fi
    check_migration_files
    test "$(systemctl --user is-enabled extstream-check.timer || true)" = disabled
    test "$(systemctl --user is-active extstream-check.timer || true)" = inactive

    # Model interruption after only the known D-Bus descriptor was
    # written. Existing exact files must remain byte-identical and retry
    # must recreate only the missing registration and legacy service.
    seed_legacy_setup
    cp "$HOME/native-action-service.original" "$service_descriptor"
    live_extstream background-check
    check_migration_files
    test "$(systemctl --user is-enabled extstream-check.timer || true)" = disabled
    test "$(systemctl --user is-active extstream-check.timer || true)" = inactive
    # Also model a missing service with an existing paused timer and a
    # conflicting custom handler. Preflight must not fill the missing service.
    rm "$migration_units/extstream-check.service"
    cp "$XDG_DATA_HOME/extstream-notifications/handler.js" "$HOME/native-current-handler"
    printf '\n// User modification\n' >> "$XDG_DATA_HOME/extstream-notifications/handler.js"
    sha256sum "$XDG_DATA_HOME/extstream-notifications/handler.js" > "$HOME/native-custom-handler.sha256"
    live_extstream update "$local_update" </dev/null > "$HOME/native-migration-handler.log" 2>&1
    grep -F 'Existing update integration not migrated' "$HOME/native-migration-handler.log"
    test ! -e "$migration_units/extstream-check.service"
    sha256sum -c "$HOME/native-custom-handler.sha256"
    cp "$HOME/native-current-handler" "$XDG_DATA_HOME/extstream-notifications/handler.js"
    live_extstream background-check
    check_migration_files
    test "$(systemctl --user is-active extstream-check.timer || true)" = inactive
    echo "Interrupted setup retry and custom-handler preflight preserved paused timer"

    # An unknown service must block the entire publication preflight,
    # leaving missing integration files missing and custom files intact.
    seed_legacy_setup
    printf '\n# User modification\n' >> "$migration_units/extstream-check.service"
    sha256sum "$migration_units/extstream-check.service" > "$HOME/native-migration-custom.sha256"
    live_extstream update "$local_update" </dev/null > "$HOME/native-migration-custom.log" 2>&1
    grep -F 'Existing update integration not migrated' "$HOME/native-migration-custom.log"
    sha256sum -c "$HOME/native-migration-custom.sha256"
    sha256sum -c "$HOME/native-migration-registry.sha256"
    test ! -e "$service_descriptor"
    test ! -e "$XDG_DATA_HOME/applications/$app_id.desktop"
    test ! -e "$XDG_DATA_HOME/extstream-notifications/handler.js"
    test "$(systemctl --user is-active extstream-check.timer || true)" = inactive
    cp "$HOME/native-current-service" "$migration_units/extstream-check.service"
    live_extstream background-check
    check_migration_files
    rm "$migration_units/extstream-check.service.d/user.conf"
    rmdir "$migration_units/extstream-check.service.d"
    echo "Paused migration is idempotent and customized files are preserved"
    "$HOME/extstream" setup
    systemctl --user is-active extstream-check.timer
    systemctl --user disable --now extstream-check.timer
    systemctl --user stop extstream-check.service
    gdbus call --session --dest "$app_id" --object-path /io/github/Vyachean/Extstream \
        --method org.freedesktop.Application.ActivateAction update "[<'invalid-token'>]" "{}"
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
    if live_extstream install "$url" --dry-run > "$HOME/native-repeat-install.log" 2>&1; then
        echo "Unexpected replacement of an existing historical pin"
        exit 1
    fi
    grep -F "extstream update $local_update --dry-run" "$HOME/native-repeat-install.log"
    sha256sum -c "$HOME/native-repeat-install.sha256"
    sha256sum -c "$HOME/native-history.sha256"
    test ! -e "$queue"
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
    "$HOME/extstream" update "$local_update"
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
    # The installation-scoped Actions token can return 403 for nonexistent
    # release IDs in a different repository. Do not reinterpret that as 404.
    # Check ordinary refusal with the scoped credential first. A forbidden
    # response is not absence evidence; it must also fail closed. Reserve
    # anonymous quota for the actual 404 re-trust review and approval.
    if live_extstream update "$local_update" </dev/null > "$HOME/native-retrust-old-update.log" 2>&1; then
        echo "Unexpected ordinary update with unavailable historical release"
        exit 1
    fi
    cat "$HOME/native-retrust-old-update.log"
    grep -E 'GitHub resource not found or not public|GitHub request forbidden' "$HOME/native-retrust-old-update.log"
    sha256sum -c "$HOME/native-retrust-before.sha256"
    # Exercise the public endpoint anonymously for the bounded scenario.
    # A shared-IP quota error still fails the re-trust acceptance test.
    public_extstream() {
        env -u EXTSTREAM_GITHUB_TOKEN "$HOME/extstream" "$@"
    }
    public_extstream retrust "$local_update" --dry-run > "$HOME/native-retrust-preview.log"
    grep -F 'Historical pin unavailable: ReleaseUnavailable' "$HOME/native-retrust-preview.log"
    sha256sum -c "$HOME/native-retrust-before.sha256"
    printf 'n\n' | public_extstream retrust "$local_update" > "$HOME/native-retrust-cancel.log"
    grep -F 'Cancelled; source unchanged.' "$HOME/native-retrust-cancel.log"
    sha256sum -c "$HOME/native-retrust-before.sha256"
    printf 'y\n' | public_extstream retrust "$local_update"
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
    echo "Real missing-release response: re-trust preview, refusal, cancellation and explicit pin-only approval passed"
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
    printf 'y\n' | live_extstream install "$url" > "$HOME/native-adoption-guidance.log"
    grep -F "extstream update $local_update --dry-run" "$HOME/native-adoption-guidance.log"
    grep -F 'run extstream setup' "$HOME/native-adoption-guidance.log"
    test ! -e "$XDG_CONFIG_HOME/systemd/user/extstream-check.timer"
    "$HOME/extstream" list | grep -F 'adopted local files; release provenance unverified'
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
    mv "$installed" "$HOME/native-url-preserved"
    "$HOME/extstream" list | grep -F 'No registered sources.'
    test ! -e "$XDG_STATE_HOME/extstream/intent.json"
    echo "one-command graphical URL install and adoption passed"
    gsettings get org.gnome.shell enabled-extensions | cmp "$HOME/enabled-before-tty.txt" -
    gsettings get org.gnome.shell disable-user-extensions | cmp "$HOME/disabled-before-tty.txt" -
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
    "$HOME/extstream" list | grep -F 'adopted local files; release provenance unverified'
    "$HOME/extstream" doctor "$local_update" > "$HOME/adoption-doctor.txt" 2>&1 || true
    cat "$HOME/adoption-doctor.txt"
    grep -F 'Installed identity: matches recorded local fingerprint' "$HOME/adoption-doctor.txt"
    grep -F 'Shell state: active' "$HOME/adoption-doctor.txt"
    bash "$HOME/background-host-test"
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
    XDG_STATE_HOME="$HOME/native-delivery-state" EXTSTREAM_NATIVE_DELIVERY_PHASE=again \
        "$HOME/host-test" --ignored --exact host_native_delivery_fingerprint --nocapture
    gsettings get org.gnome.shell enabled-extensions | cmp "$HOME/native-enabled-after.txt" -
    gsettings get org.gnome.shell disable-user-extensions | cmp "$HOME/disabled-before-tty.txt" -
    echo "Second pending update applied and reconciled at ordinary Shell startup"
    grep -F 'Failed to install extension updates for extstream-mover-failure@example.org' "$HOME/registered-shell.log"
    XDG_STATE_HOME="$HOME/native-mover-failure-state" EXTSTREAM_NATIVE_DELIVERY_PHASE=after \
        "$HOME/host-test" --ignored --exact host_native_mover_failure --nocapture
fi
touch "$HOME/registered-$phase-passed"
echo "Registered Wayland phase $phase passed"
