#!/usr/bin/env bash
# CI-only packaged companion phase in the PAM-registered Wayland fixture, run
# after the registered before/after/again phases. It uses the real compiled
# $HOME/extstream and the companion.zip staged beside it. The canonical companion
# is installed only by explicit `extstream setup`; the test-only driver extension
# imports the installed canonical prefs.js and drives its real GTK widgets. Shell
# is restarted for ordinary next startup. This phase is not run locally.
set -Eeuo pipefail
umask 077
test "$(id -un)" = extstream-ci
test "$HOME" = /home/extstream-ci
phase="$1"
test "$phase" = packaged
# Keep the transcript and failing command even when the service exits early.
exec > "$HOME/registered-$phase-test.log" 2>&1
python3 "$HOME/test-gnome-browser-link.py" preflight
shell_pid=""
prefs_pid=""
handoff="$HOME/.config/extstream-packaged"
shell_log="$HOME/packaged-shell.log"
visual_dir="$HOME/gnome-visual-artifacts"
toolkit_accessibility_before=""
input_fixture_files_active=0
input_fixture_activation_active=0
browser_session_target_active=0
enabled_before_input_fixture=""
disabled_before_input_fixture=""
stop_shell() {
    if [[ -n "$shell_pid" ]]; then
        kill "$shell_pid" 2>/dev/null || true
        wait "$shell_pid" 2>/dev/null || true
        shell_pid=""
    fi
}
cleanup_input_fixture() {
    local current_enabled current_disabled status=0 attempt settings_safe=1
    if ((input_fixture_activation_active)); then
        current_enabled="$(gsettings get org.gnome.shell enabled-extensions)" || status=1
        current_disabled="$(gsettings get org.gnome.shell disabled-extensions)" || status=1
        if ((status != 0)); then settings_safe=0; fi
        if ((status == 0)) && { ! python3 -I "$verify" fixture-list-change "$enabled_before_input_fixture" "$current_enabled" "$input_fixture_uuid" ||
           ! python3 -I "$verify" fixture-list-change "$disabled_before_input_fixture" "$current_disabled" "$input_fixture_uuid"; }; then
            echo 'Test-only input fixture cleanup refused to hide an unrelated GNOME extension-list mutation' >&2
            status=1
            settings_safe=0
        fi
        gnome-extensions disable "$input_fixture_uuid" >/dev/null 2>&1 || true
        current_enabled="$(gsettings get org.gnome.shell enabled-extensions)" || status=1
        current_disabled="$(gsettings get org.gnome.shell disabled-extensions)" || status=1
        if ((status != 0)); then settings_safe=0; fi
        if ((status == 0)) && { ! python3 -I "$verify" fixture-list-change "$enabled_before_input_fixture" "$current_enabled" "$input_fixture_uuid" ||
           ! python3 -I "$verify" fixture-list-change "$disabled_before_input_fixture" "$current_disabled" "$input_fixture_uuid"; }; then
            echo 'Test-only input fixture cleanup found an unrelated GNOME extension-list mutation after disable' >&2
            status=1
            settings_safe=0
        fi
        if ((settings_safe)); then
            gsettings set org.gnome.shell enabled-extensions "$enabled_before_input_fixture" || status=1
            gsettings set org.gnome.shell disabled-extensions "$disabled_before_input_fixture" || status=1
        fi
        for attempt in {1..50}; do
            if ! gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
                --method org.freedesktop.DBus.GetNameOwner org.vyachean.Extstream.CiInputFixture >/dev/null 2>&1; then
                break
            fi
            sleep 0.1
        done
        if gdbus call --session --dest org.freedesktop.DBus --object-path /org/freedesktop/DBus \
            --method org.freedesktop.DBus.GetNameOwner org.vyachean.Extstream.CiInputFixture >/dev/null 2>&1; then
            echo 'Test-only input fixture D-Bus name remained owned after bounded cleanup settle' >&2
            status=1
        fi
        current_enabled="$(gsettings get org.gnome.shell enabled-extensions 2>/dev/null || true)"
        current_disabled="$(gsettings get org.gnome.shell disabled-extensions 2>/dev/null || true)"
        if ((settings_safe)) && [[ "$current_enabled" != "$enabled_before_input_fixture" ]]; then
            echo 'Test-only input fixture cleanup did not restore the exact GNOME enabled-extension set' >&2
            status=1
        fi
        if ((settings_safe)) && [[ "$current_disabled" != "$disabled_before_input_fixture" ]]; then
            echo 'Test-only input fixture cleanup did not restore the exact GNOME disabled-extension set' >&2
            status=1
        fi
        input_fixture_activation_active=0
    fi
    if ((input_fixture_files_active)); then rm -rf -- "$input_fixture_dir" || status=1; fi
    if [[ -e "$input_fixture_dir" || -L "$input_fixture_dir" ]]; then
        echo 'Test-only input fixture cleanup left a shipped or installed artifact' >&2
        status=1
    fi
    if ((status == 0)); then input_fixture_files_active=0; fi
    return "$status"
}
run_companion_lifecycle() {
    local label="$1" expected="$2" log="$HOME/packaged-$1.log" status=0
    shift 2
    "$@" > "$log" 2>&1 || status=$?
    if ((status == 0)) && ! grep -Fq -- "$expected" "$log"; then
        status=1
        echo "Companion lifecycle command completed without expected output: $label ($expected)" >&2
    fi
    if ((status != 0)); then
        printf 'Companion lifecycle command failed: %s status=%s; bounded output follows:\n' "$label" "$status" >&2
        tail -c 8192 "$log" >&2 || true
        printf '\n' >&2
        # This fixed-name, bounded log is copied out before the disposable account is removed.
        if [[ -f "$log" && ! -L "$log" ]]; then
            tail -c 65536 "$log" > "$visual_dir/$label.log"
        fi
        return "$status"
    fi
}
assert_v143_gio_baseline() {
    local output_file="$1"
    grep -F 'Default application for' "$output_file" | grep -F 'user-owned-link-target.desktop' >/dev/null
    test ! -e "$XDG_DATA_HOME/applications/extstream-install-link.desktop"
    if grep -Eq '(^|[^[:alnum:]_.-])extstream-install-link\.desktop([^[:alnum:]_.-]|$)' "$output_file"; then
        echo 'Pre-migration GIO discovery unexpectedly contains the new Extstream URI handler' >&2
        return 1
    fi
}
assert_migrated_gio_discovery() {
    local output_file="$1"
    grep -F 'Default application for' "$output_file" | grep -F 'user-owned-link-target.desktop' >/dev/null
    grep -Eq '(^|[^[:alnum:]_.-])extstream-install-link\.desktop([^[:alnum:]_.-]|$)' "$output_file"
}
on_exit() {
    status=$?
    trap - EXIT
    if ((status != 0)); then
        printf 'Packaged fixture failed: status=%s\n' "$status" >&2
        test ! -e "$handoff/failed" || { printf 'Driver failure: '; cat "$handoff/failed"; } >&2
        mkdir -p "$visual_dir"
        if [[ -d "$handoff" && -d "$visual_dir" ]]; then
            for file in "$handoff"/capture-*.png "$handoff"/capture-*.png.tmp "$handoff"/capture-*.json "$handoff"/visual-state-*.json "$handoff"/driver-trace.jsonl "$handoff"/shell-trace.log "$handoff"/driver-heartbeat; do
                [[ -f "$file" && ! -L "$file" ]] || continue
                name="$(basename "$file")"
                [[ "$(stat -c '%s' "$file")" -le 1048576 ]] || continue
                case "$name" in
                    capture-*.png) name="${name#capture-}" ;;
                    capture-*.png.tmp) name=partial-capture.png ;;
                    capture-*.json) name="${name#capture-}" ;;
                    visual-state-*) name="state-${name#visual-state-}" ;;
                    driver-trace.jsonl) name=driver-trace.jsonl ;;
                    shell-trace.log) name=shell-trace.log ;;
                    driver-heartbeat) name=driver-heartbeat.txt ;;
                esac
                cp -- "$file" "$visual_dir/$name"
            done
            [[ ! -f "$visual_dir/manifest.json" ]] || cp -- "$visual_dir/manifest.json" "$visual_dir/partial-manifest.json"
        fi
        if [[ -n "$prefs_pid" ]]; then
            if kill -0 "$prefs_pid" 2>/dev/null; then echo 'Preferences launcher: alive at failure' >&2
            else echo 'Preferences launcher: exited before failure' >&2; fi
        else
            echo 'Preferences launcher: not recorded' >&2
        fi
        if [[ -r "$handoff/driver-pid" ]]; then
            driver_pid="$(cat "$handoff/driver-pid")"
            if [[ "$driver_pid" =~ ^[0-9]+$ ]] && kill -0 "$driver_pid" 2>/dev/null; then
                echo "GJS driver: pid=$driver_pid alive at failure" >&2
            else
                echo "GJS driver: pid=$driver_pid exited before failure" >&2
            fi
        else
            echo 'GJS driver: no PID marker' >&2
        fi
        ps -eo pid,ppid,stat,etime,comm | awk '$5 == "extstream" || $5 == "gjs"'
        tail -n 200 "$shell_log" >&2 || true
    fi
    if [[ -n "$toolkit_accessibility_before" ]]; then
        gsettings set org.gnome.desktop.interface toolkit-accessibility "$toolkit_accessibility_before" || true
    fi
    cleanup_input_fixture || status=1
    if ((browser_session_target_active)); then
        systemctl --user stop extstream-browser-session.target || status=1
        rm -f "$HOME/.config/systemd/user/extstream-browser-session.target"
        systemctl --user daemon-reload || status=1
        browser_session_target_active=0
    fi
    stop_shell
    exit "$status"
}
trap on_exit EXIT
trap 'printf "Packaged fixture command failed: line=%s command=%s\n" "$LINENO" "$BASH_COMMAND" >&2' ERR
loginctl show-session "${XDG_SESSION_ID:?}" -p Type -p Remote -p User
test "$(loginctl show-session "$XDG_SESSION_ID" -p Type --value)" = wayland
test "$(loginctl show-session "$XDG_SESSION_ID" -p Remote --value)" = no
export XDG_DATA_HOME="$HOME/.local/share"
export XDG_STATE_HOME="$HOME/.local/state"
export XDG_CONFIG_HOME="$HOME/.config"
input_fixture_uuid=extstream-ci-input-fixture@example.org
input_fixture_dir="$XDG_DATA_HOME/gnome-shell/extensions/$input_fixture_uuid"
export XDG_DATA_DIRS=/usr/share
test "${XDG_RUNTIME_DIR:?}" = "/run/user/$(id -u)"
export DBUS_SESSION_BUS_ADDRESS="unix:path=$XDG_RUNTIME_DIR/bus"
unset DBUS_SYSTEM_BUS_ADDRESS DISPLAY
export GNOME_SHELL_SESSION_MODE=user XDG_CURRENT_DESKTOP=GNOME LIBGL_ALWAYS_SOFTWARE=1 GDK_BACKEND=wayland
export WAYLAND_DISPLAY=extstream-packaged
export GTK_A11Y=atspi
toolkit_accessibility_before="$(gsettings get org.gnome.desktop.interface toolkit-accessibility)"
gsettings set org.gnome.desktop.interface toolkit-accessibility true
mkdir -p "$XDG_DATA_HOME" "$XDG_CONFIG_HOME"
# The CI token is never exported here: it reaches only the driver and its CLI children.
dbus-update-activation-environment --systemd HOME XDG_DATA_HOME XDG_STATE_HOME XDG_DATA_DIRS XDG_CONFIG_HOME XDG_RUNTIME_DIR DBUS_SESSION_BUS_ADDRESS WAYLAND_DISPLAY XDG_SESSION_TYPE XDG_CURRENT_DESKTOP GDK_BACKEND GTK_A11Y
test -S "$XDG_RUNTIME_DIR/bus"
test "$DBUS_SESSION_BUS_ADDRESS" = "unix:path=$XDG_RUNTIME_DIR/bus"
timeout --kill-after=1s 5s python3 "$HOME/test-gnome-production-link.py" gi-preflight

verify="$HOME/gnome-packaged-verify.py"
driver_template="$HOME/gnome-packaged-driver.js"
test -r "$verify" && test -r "$driver_template"
test -x "$HOME/extstream" && test "$(realpath -e "$HOME/extstream")" = "$HOME/extstream"
( cd "$HOME" && sha256sum -c companion.zip.sha256 )
test -s "$HOME/.extstream-ci-token"
( cd "$HOME" && sha256sum -c companion-overlay.zip.sha256 )
canonical_uuid=extstream@vyachean.github.io
driver_uuid=extstream-packaged-driver@example.org
dash_uuid=dash-suggestions@vyachean.github.io
dash_repository=Vyachean/gnome-extension-dash-suggestions
manifest=/var/tmp/extstream-ci/Cargo.toml
extensions="$XDG_DATA_HOME/gnome-shell/extensions"
companion_dir="$extensions/$canonical_uuid"
companion_state="$XDG_DATA_HOME/extstream-companion-install"
driver_dir="$extensions/$driver_uuid"
dash_dir="$extensions/$dash_uuid"
registry_dir="$XDG_STATE_HOME/extstream"
registry="$registry_dir/state.json"
work="$HOME/packaged-work"
# D1b: harmless synthetic sources seeded by the compiled host fixture (never enabled). They are
# excluded from unrelated-state checks and verified individually at each restriction checkpoint.
restriction_pending=extstream-restriction-pending@example.org
restriction_previous=extstream-restriction-previous@example.org
restriction_registered=extstream-restriction-registered@example.org
restriction_conflict=extstream-restriction-conflict@example.org
restriction_manifest="$HOME/packaged-restrictions-manifest.json"

test ! -e "$dash_dir" || { echo "Dash-suggestions tree already exists before the phase" >&2; exit 1; }
rm -rf -- "$handoff" "$work" "$visual_dir"
mkdir -p "$handoff" "$work" "$visual_dir"

capture_window() {
    local name="$1" state="${2:-}" theme="${3:-}" path="$visual_dir/$1.png"
    test "$theme" = prefer-light || test "$theme" = prefer-dark
    printf '%s capture-request %s\n' "$(date +%s%6N)" "$name" >> "$handoff/shell-trace.log"
    printf '{"name":"%s","theme":"%s"}\n' "$name" "$theme" > "$handoff/capture-request.json.tmp"
    mv "$handoff/capture-request.json.tmp" "$handoff/capture-request.json"
    for attempt in {1..2400}; do
        if [[ -e "$handoff/capture-done-$name" ]]; then break; fi
        if [[ -e "$handoff/failed" ]]; then
            printf 'Driver failed during capture %s: ' "$name" >&2
            cat "$handoff/failed" >&2
            return 1
        fi
        sleep 0.1
    done
    test -e "$handoff/capture-done-$name"
    cp -- "$handoff/capture-$name.png" "$path"
    if [[ -n "$state" ]]; then
        python3 -I "$verify" screenshot "$path" "$visual_dir/manifest.json" "$name" "$handoff/capture-$name.json" "$theme"
    else
        python3 -I "$verify" screenshot "$path" "$visual_dir/manifest.json" "$name" "$handoff/capture-$name.json" "$theme"
    fi
    rm -f -- "$handoff/capture-done-$name" "$handoff/capture-$name.png" "$handoff/capture-$name.json"
    printf '%s capture-return %s\n' "$(date +%s%6N)" "$name" >> "$handoff/shell-trace.log"
}
capture_window_theme() {
    local name="$1" theme="$2" state="${3:-}"
    # The driver forces the requested GTK theme for the snapshot and restores its
    # prior StyleManager scheme before acknowledging capture. No recurring theme
    # timer or process-wide gsettings change remains during later CLI mutations.
    capture_window "$name" "$state" "$theme"
}
# Resolve metadata against the exact candidate overlay used by the installed CLI.
candidate_version="$("$HOME/extstream-overlay" --version | sed -n 's/^extstream //p')"
candidate_manifest="$work/overlay-Cargo.toml"
python3 - "$manifest" "$candidate_manifest" "$candidate_version" <<'PYOVERLAY'
import pathlib, re, sys
source, output, candidate = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2]), sys.argv[3]
text = source.read_text()
match = re.search(r'^version = "([0-9]+)\.([0-9]+)\.([0-9]+)"$', text, re.M)
assert match, 'candidate Cargo.toml version is missing'
major, minor, patch = map(int, match.groups())
assert candidate == f'{major}.{minor}.{patch + 1}', 'candidate is not the exact next-patch overlay'
start = text.index('[package]')
end = text.find('\n[', start + 1)
if end < 0: end = len(text)
section = text[start:end]
section, count = re.subn(r'(?m)^version = "[^"]+"$', f'version = "{candidate}"', section, count=1)
assert count == 1, 'could not update candidate package version'
output.write_text(text[:start] + section + text[end:])
PYOVERLAY
# Resolve the observed latest stable release and its unique compatible asset directly from GitHub,
# independently of the CLI under test. The driver and every later check compare against this file.
python3 -I "$verify" expect "$HOME/.extstream-ci-token" "$dash_repository" "$dash_uuid" "$candidate_manifest" "$handoff/expected.json"
# Every installed-version checkpoint below compares against this exact tag, never a fixed release.
expected_tag="$(python3 -I "$verify" expected-tag "$handoff/expected.json")"
test -n "$expected_tag"

# The driver is a separate test UUID. Install it before Shell starts; its prefs
# import the installed canonical prefs.js by absolute file URI and are not copied.
mkdir -p "$driver_dir"
cat > "$driver_dir/metadata.json" <<'JSON'
{"uuid":"extstream-packaged-driver@example.org","name":"Extstream packaged UI driver","description":"CI-only driver for the packaged preferences phase","shell-version":["51"],"version":1}
JSON
cat > "$driver_dir/extension.js" <<'JS'
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';

export default class PackagedDriverExtension extends Extension {
    enable() {}
    disable() {}
}
JS
python3 -I - "$driver_template" "$driver_dir/prefs.js" "$companion_dir/prefs.js" "$companion_dir" "$HOME/.extstream-ci-token" <<'PY'
import json, os, pathlib, sys
template, output, canonical_prefs, canonical_dir, token_path = sys.argv[1:6]
# Plain file URI: the canonical path is a fixed, unencoded directory name.
uri = 'file://' + os.path.realpath(canonical_prefs)
replacements = {
    '__CANONICAL_PREFS_URI__': uri,
    '__CANONICAL_DIR__': json.dumps(os.path.realpath(canonical_dir)),
    '__CI_TOKEN_PATH__': json.dumps(os.path.realpath(token_path)),
}
text = pathlib.Path(template).read_text()
for key, value in replacements.items():
    assert text.count(key) == 1, key
    text = text.replace(key, value)
assert not any(key in text for key in replacements)
pathlib.Path(output).write_text(text)
PY
chmod 0644 "$driver_dir/metadata.json" "$driver_dir/extension.js" "$driver_dir/prefs.js"

start_shell() {
    (umask 022; exec gnome-shell --wayland --headless --virtual-monitor 1024x768 --wayland-display="$WAYLAND_DISPLAY") >> "$shell_log" 2>&1 &
    shell_pid=$!
    local attempt
    for ((attempt=0; attempt<60; attempt++)); do
        kill -0 "$shell_pid"
        # An empty GetExtensionInfo dictionary is not a loaded driver: require its uuid and installed path.
        if shell_info "$driver_uuid" > "$work/shell-info-driver.json" 2>/dev/null &&
            python3 -I "$verify" driver-info "$work/shell-info-driver.json" "$driver_uuid" "$driver_dir" >/dev/null 2>&1; then
            return 0
        fi
        sleep 2
    done
    echo "GNOME Shell did not expose the driver extension" >&2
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

# Snapshot source and delivery data across the legacy reseed lifecycle. The
# recognized companion and its own receipt are intentionally excluded because
# current `unsetup` removes those through the supported lifecycle command.
legacy_reseed_user_data_snapshot() {
    python3 -I "$verify" snapshot "$registry_dir/background.json"
    legacy_reseed_stable_user_data_snapshot
}

legacy_reseed_stable_user_data_snapshot() {
    python3 -I "$verify" snapshot "$registry"
    python3 -I "$verify" snapshot "$XDG_DATA_HOME/gnome-shell/extension-updates"
    python3 -I "$verify" snapshot "$XDG_DATA_HOME/extstream"
    while IFS= read -r tree; do
        [[ "$tree" = "$companion_dir" ]] && continue
        printf '%s\n' "${tree#"$extensions"/}"
        python3 -I "$verify" snapshot "$tree"
    done < <(find "$extensions" -mindepth 1 -maxdepth 1 -type d -print | LC_ALL=C sort)
    settings_snapshot
}

# Remove only the current recognized companion through its normal lifecycle,
# then prove every source/delivery tree and setting survived the boundary.
unsetup_current_for_legacy_reseed() {
    local label="$1"
    test "$("$stable_launcher" --version)" = "extstream $candidate_version"
    systemctl --user stop extstream-check.timer extstream-check.service 2>/dev/null || true
    legacy_reseed_user_data_snapshot > "$work/$label-user-data-before.txt"
    run_companion_lifecycle "$label-current-unsetup" 'Companion removed from' "$stable_launcher" unsetup
    test ! -e "$companion_dir"
    test ! -e "$companion_state/receipt.json"
    test ! -e "$XDG_CONFIG_HOME/autostart/extstream-companion-refresh.desktop"
    test ! -L "$XDG_CONFIG_HOME/autostart/extstream-companion-refresh.desktop"
    test ! -e "$XDG_DATA_HOME/applications/extstream-install-link.desktop"
    legacy_reseed_user_data_snapshot | cmp - "$work/$label-user-data-before.txt"
}

upgrade_state_snapshot() {
    upgrade_data_snapshot
    timer_state
}

upgrade_identity_snapshot() {
    python3 -I "$verify" snapshot "$registry"
    settings_snapshot
}

# Source registrations and Shell settings are stable across an ordinary
# background check even when its unrelated background metadata is refreshed.
upgrade_source_settings_snapshot() {
    "$stable_launcher" sources --json
    settings_snapshot
}

upgrade_data_snapshot() {
    python3 -I "$verify" snapshot "$registry"
    python3 -I "$verify" snapshot "$registry_dir/background.json"
    settings_snapshot
}

# Everything that must survive a source action unchanged: canonical companion bytes and receipt,
# settings, the background timer and every source other than the test sources.
unrelated_snapshot() {
    python3 -I "$verify" snapshot "$companion_dir"
    python3 -I "$verify" snapshot "$companion_state"
    settings_snapshot
    timer_state
    "$HOME/extstream" sources --json | python3 -I "$verify" other-sources - \
        "$dash_uuid" "$restriction_pending" "$restriction_previous" \
        "$restriction_registered" "$restriction_conflict"
}

# D1b state that a denied review must leave untouched: the registry directory (registry and
# background), the installed and native pending trees of the synthetic sources.
restriction_registry_snapshot() {
    python3 -I "$verify" snapshot "$registry_dir"
}

restriction_snapshot() {
    python3 -I "$verify" snapshot "$extensions/$restriction_pending"
    python3 -I "$verify" snapshot "$extensions/$restriction_previous"
    python3 -I "$verify" snapshot "$XDG_DATA_HOME/gnome-shell/extension-updates/$restriction_pending"
    # The real previous backup: the managed workspace's `previous` tree (InstallationLayout::previous).
    python3 -I "$verify" snapshot "$XDG_DATA_HOME/extstream/$restriction_previous/previous"
    python3 -I "$verify" snapshot "$extensions/$restriction_registered"
    python3 -I "$verify" snapshot "$extensions/$restriction_conflict"
}

# Registry background state: the periodic checker's record, which the seed must leave byte for byte unchanged.
restriction_background_snapshot() {
    python3 -I "$verify" snapshot "$registry_dir/background.json"
}

# First Shell: no packaged companion is present yet. Start it so the real CLI
# can run its Shell-aware lifecycle checks, then install through explicit setup.
test ! -e "$input_fixture_dir" || { echo 'CI input fixture UUID already exists' >&2; exit 1; }
input_fixture_files_active=1
install -d -m 0755 "$input_fixture_dir"
install -m 0644 "$HOME/gnome-input-fixture/metadata.json" "$HOME/gnome-input-fixture/extension.js" \
    "$input_fixture_dir/"
test -s "$input_fixture_dir/metadata.json" && test -s "$input_fixture_dir/extension.js"
start_shell
shell_info "$input_fixture_uuid" > "$work/shell-info-input-fixture.json"
python3 -I "$verify" driver-info "$work/shell-info-input-fixture.json" "$input_fixture_uuid" "$input_fixture_dir"
startup_enabled="$(gsettings get org.gnome.shell enabled-extensions)"
startup_disabled="$(gsettings get org.gnome.shell disabled-extensions)"
if grep -Fq "$input_fixture_uuid" <<<"$startup_enabled" ||
   grep -Fq "$input_fixture_uuid" <<<"$startup_disabled"; then
    echo 'CI input fixture was unexpectedly added to GNOME settings during discovery' >&2
    exit 1
fi
if [[ -e "$companion_state/receipt.json" || -e "$companion_dir" ]]; then
    run_companion_lifecycle unsetup-before 'Companion removed from' "$HOME/extstream" unsetup
fi
test ! -e "$companion_dir"
refresh_empty_state="$HOME/refresh-empty-state"
mkdir -m 0700 "$refresh_empty_state"
test ! -e "$XDG_CONFIG_HOME/autostart/extstream-companion-refresh.desktop"
test ! -e "$XDG_DATA_HOME/applications/extstream-install-link.desktop"
(
    original_manager_state_home="$(systemctl --user show-environment | sed -n 's/^XDG_STATE_HOME=//p')"
    restore_manager_state_home() {
        if [[ -n "$original_manager_state_home" ]]; then
            systemctl --user set-environment "XDG_STATE_HOME=$original_manager_state_home"
        else
            systemctl --user unset-environment XDG_STATE_HOME
        fi
    }
    trap restore_manager_state_home EXIT
    systemctl --user set-environment "XDG_STATE_HOME=$refresh_empty_state"
    test "$(systemctl --user show-environment | sed -n 's/^XDG_STATE_HOME=//p')" = "$refresh_empty_state"
    if refresh_empty_output="$(XDG_STATE_HOME="$refresh_empty_state" "$HOME/extstream" refresh-companion)"; then
        refresh_empty_status=0
    else
        refresh_empty_status=$?
    fi
    test "$refresh_empty_status" = 0
    test -z "$refresh_empty_output"
    restore_manager_state_home
    test "$(systemctl --user show-environment | sed -n 's/^XDG_STATE_HOME=//p')" = "$original_manager_state_home"
)
test ! -e "$refresh_empty_state/extstream/state.json"
test -f "$refresh_empty_state/extstream/background.lock"
test "$(find "$refresh_empty_state/extstream" -mindepth 1 -maxdepth 1 -printf '%f\n')" = background.lock
test ! -e "$XDG_CONFIG_HOME/autostart/extstream-companion-refresh.desktop"
test ! -e "$companion_dir"
test ! -e "$companion_state/receipt.json"
# Model an existing user URI-handler choice before the v1.4.3 login migration.
# It is fixture-owned and removed only after the preservation checks and browser
# chooser run later in this disposable account.
mimeapps="$XDG_CONFIG_HOME/mimeapps.list"
owned_association="$XDG_DATA_HOME/applications/user-owned-link-target.desktop"
test ! -e "$owned_association" && test ! -L "$owned_association"
test ! -L "$mimeapps"
mimeapps_existed_before_fixture=0
mimeapps_original_mode=0600
if [[ -f "$mimeapps" && ! -L "$mimeapps" ]]; then
    cp -p -- "$mimeapps" "$work/mimeapps-original.list"
    mimeapps_original_mode="$(stat -c '%a' "$mimeapps")"
    mimeapps_existed_before_fixture=1
fi
install -d -m 0755 "$XDG_DATA_HOME/applications"
cat > "$owned_association" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=User owned URI target
Exec=/usr/bin/true %u
MimeType=x-scheme-handler/extstream;
DESKTOP
cat > "$mimeapps" <<'MIMEAPPS'
[Default Applications]
x-scheme-handler/extstream=user-owned-link-target.desktop;

[Added Associations]
x-scheme-handler/extstream=user-owned-link-target.desktop;org.gnome.Software.desktop;
x-scheme-handler/extstream-fixture=org.gnome.Software.desktop;
MIMEAPPS
# Exercise the authentic predecessor and candidate through the same stable
# launcher while each resolves to a distinct canonical Homebrew Cellar path.
# The predecessor's receipt/tree is checked against its own source manifest.
# This GNOME VM models the canonical Homebrew prefix layout using the exact
# relative stable-link shape. Actual Homebrew installs are exercised separately
# by test-release-install.sh on the native release runners.
# Seed the published stable package independently of the current source tree.
# Its archive and CLI are the actual v1.4.3 release assets; the local receipt
# created below must bind to those exact package bytes and executable.
mkdir -p "$HOME/v143"
arch="$(uname -m)"
release_base=https://github.com/Vyachean/extstream/releases/download/v1.4.3
release_archive="extstream-1.4.3-linux-$arch.tar.gz"
curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
    --max-time 90 --max-filesize 8388608 "$release_base/$release_archive" -o "$HOME/v143/$release_archive"
curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
    --max-time 60 --max-filesize 1048576 "$release_base/SHA256SUMS" -o "$HOME/v143/SHA256SUMS"
(cd "$HOME/v143" && awk -v archive="$release_archive" 'NF == 2 && ($2 == archive || $2 == "*" archive) {n++; line=$0} END {if (n != 1) exit 1; print line}' SHA256SUMS | sha256sum --check --strict)
python3 -I - "$HOME/v143/$release_archive" <<'PYARCHIVE'
import pathlib, sys, tarfile
path = pathlib.Path(sys.argv[1])
with tarfile.open(path, "r:gz") as archive:
    members = archive.getmembers()
    names = [member.name for member in members]
    expected = sorted(["extstream", "LICENSE", "THIRD-PARTY-LICENSES.txt", "BUILD-INFO.txt", "README.md", "companion.zip"])
    assert sorted(names) == expected, names
    assert all(member.isfile() for member in members), "published archive has a non-regular member"
    archive.extractall(path.parent)
info = (path.parent / "BUILD-INFO.txt").read_text().splitlines()
assert info[0] == "Version: 1.4.3"
assert info[2] == f"Architecture: {path.name.removeprefix('extstream-1.4.3-linux-').removesuffix('.tar.gz')}"
assert (path.parent / "extstream").stat().st_mode & 0o111
PYARCHIVE
printf '[package]\nversion = "1.4.3"\n' > "$HOME/v143/Cargo.toml"
test "$("$HOME/v143/extstream" --version)" = 'extstream 1.4.3'
test ! -e "$XDG_DATA_HOME/applications/extstream-install-link.desktop"
test ! -e "$XDG_CONFIG_HOME/autostart/extstream-companion-refresh.desktop"
old_manifest="$HOME/v143/Cargo.toml"
brew_prefix="$HOME/candidate-prefix"
old_keg="$brew_prefix/Cellar/extstream/1.4.3"
stable_launcher="$brew_prefix/bin/extstream"
ordinary_candidate="$HOME/extstream-ordinary"
candidate_keg="$brew_prefix/Cellar/extstream/$candidate_version"
mkdir -p "$brew_prefix/bin"
test "$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$old_manifest" | head -n 1)" = 1.4.3
mkdir -p "$old_keg/bin" "$old_keg/share/extstream" "$candidate_keg/bin" "$candidate_keg/share/extstream"
install -m 0755 "$HOME/v143/extstream" "$old_keg/bin/extstream"
install -m 0644 "$HOME/v143/companion.zip" "$old_keg/share/extstream/companion.zip"
install -m 0755 "$HOME/extstream-overlay" "$candidate_keg/bin/extstream"
install -m 0644 "$HOME/companion-overlay.zip" "$candidate_keg/share/extstream/companion.zip"
test "$(stat -c '%a' "$old_keg/bin/extstream")" = 755
test "$(stat -c '%a' "$old_keg/share/extstream/companion.zip")" = 644
test "$(stat -c '%a' "$candidate_keg/bin/extstream")" = 755
test "$(stat -c '%a' "$candidate_keg/share/extstream/companion.zip")" = 644
install -m 0755 "$HOME/extstream" "$ordinary_candidate"
systemctl --user stop extstream-check.timer extstream-check.service 2>/dev/null || true
ln -s ../Cellar/extstream/1.4.3/bin/extstream "$HOME/extstream-old-link"
mv -fT "$HOME/extstream-old-link" "$stable_launcher"
export PATH="$brew_prefix/bin:$HOME:$PATH"
test "$(readlink "$stable_launcher")" = '../Cellar/extstream/1.4.3/bin/extstream'
test "$(realpath -e "$stable_launcher")" = "$old_keg/bin/extstream"
test "$("$stable_launcher" --version)" = 'extstream 1.4.3'
run_companion_lifecycle v143-setup 'Companion installed at' "$stable_launcher" setup
gio mime x-scheme-handler/extstream | tee "$HOME/v143-gio-mime-after-setup.txt"
assert_v143_gio_baseline "$HOME/v143-gio-mime-after-setup.txt"
python3 -I "$verify" tree legacy "$companion_dir" "$companion_state" "$old_keg/bin/extstream" "$old_keg/share/extstream/companion.zip" "$old_manifest"
stop_shell
start_shell
systemctl --user stop extstream-check.service
upgrade_source_settings_snapshot > "$work/pre-background-sources-settings.txt"
legacy_reseed_stable_user_data_snapshot > "$work/pre-background-user-data.txt"
if [[ -f "$registry_dir/background.json" ]]; then
    cp -p -- "$registry_dir/background.json" "$work/pre-background-journal.json"
else
    printf 'null\n' > "$work/pre-background-journal.json"
fi
cp -p -- "$mimeapps" "$work/pre-background-mimeapps.list"
timer_state > "$work/pre-background-timer.txt"
ln -s "../Cellar/extstream/$candidate_version/bin/extstream" "$HOME/extstream-candidate-link"
mv -fT "$HOME/extstream-candidate-link" "$stable_launcher"
test "$(readlink "$stable_launcher")" = "../Cellar/extstream/$candidate_version/bin/extstream"
test "$(realpath -e "$stable_launcher")" = "$candidate_keg/bin/extstream"
test "$("$stable_launcher" --version)" = "extstream $(sed -n 's/^version = "\([^"]*\)"/\1/p' "$candidate_manifest" | head -n 1)"
rm -rf -- "$old_keg"
test ! -e "$old_keg"
# The installed managed service uses the stable launcher, so this is the actual
# background-check dispatch path after the predecessor keg has disappeared.
# Its local companion refresh must succeed before the normal due-source work.
service_log="$HOME/packaged-background-migration.log"
gio mime x-scheme-handler/extstream | tee "$HOME/v143-gio-mime-before-refresh.txt"
assert_v143_gio_baseline "$HOME/v143-gio-mime-before-refresh.txt"
# Observe this invocation itself. A prior successful Result is not evidence
# that systemd accepted and ran this service start.
systemctl --user reset-failed extstream-check.service 2>/dev/null || true
prior_service_invocation="$(systemctl --user show extstream-check.service -p InvocationID --value)"
systemctl --user start --no-block extstream-check.service
service_invocation=""
for attempt in $(seq 1 60); do
    service_invocation="$(systemctl --user show extstream-check.service -p InvocationID --value)"
    service_pid="$(systemctl --user show extstream-check.service -p MainPID --value)"
    service_active="$(systemctl --user show extstream-check.service -p ActiveState --value)"
    if [[ "$service_invocation" =~ ^[0-9a-f]{32}$ && "$service_invocation" != "$prior_service_invocation" && "$service_active" == inactive && "$service_pid" == 0 ]]; then break; fi
    sleep 1
done
test "$service_invocation" != ""
systemctl --user show extstream-check.service -p Result --value | grep -Fx success
journalctl --user -b -u extstream-check.service --no-pager -o cat > "$service_log"
journalctl --user -b -u extstream-check.service "_SYSTEMD_INVOCATION_ID=$service_invocation" --no-pager -o cat > "$HOME/packaged-background-migration.journal"
grep -F 'Recognized GNOME companion refreshed from verified local package.' "$HOME/packaged-background-migration.journal"
test -f "$XDG_DATA_HOME/applications/extstream-install-link.desktop"
test ! -L "$XDG_DATA_HOME/applications/extstream-install-link.desktop"
grep -Fx "Exec=$stable_launcher open-install-link %u" "$XDG_DATA_HOME/applications/extstream-install-link.desktop"
grep -Fx 'MimeType=x-scheme-handler/extstream;' "$XDG_DATA_HOME/applications/extstream-install-link.desktop"
gio mime x-scheme-handler/extstream | tee "$HOME/v143-gio-mime.txt"
assert_migrated_gio_discovery "$HOME/v143-gio-mime.txt"
cmp "$mimeapps" "$work/pre-background-mimeapps.list"
if grep -Fq 'extstream-install-link.desktop' "$mimeapps"; then
    echo 'Automatic v1.4.3 migration replaced the existing user URI-handler choice' >&2
    exit 1
fi
refresh_line="$(grep -nF 'Recognized GNOME companion refreshed from verified local package.' "$HOME/packaged-background-migration.journal" | head -n1 | cut -d: -f1)"
# Depending on the fixture's source due timestamps, the normal source phase
# either reports authentication before checking or reports that no source is
# due. Both prove that the service continued after the local refresh.
source_phase_line="$(grep -nE 'GitHub API authentication:|No background checks due or checks deferred; no network requests\.' "$HOME/packaged-background-migration.journal" | head -n1 | cut -d: -f1)"
test -n "$source_phase_line"
test "$refresh_line" -lt "$source_phase_line"
python3 -I "$verify" tree current "$companion_dir" "$companion_state" "$candidate_keg/bin/extstream" "$candidate_keg/share/extstream/companion.zip" "$candidate_manifest"
upgrade_identity_snapshot > "$work/post-background-identity.txt"
upgrade_source_settings_snapshot | cmp - "$work/pre-background-sources-settings.txt"
legacy_reseed_stable_user_data_snapshot > "$work/post-background-user-data.txt"
if [[ -f "$registry_dir/background.json" ]]; then
    cp -p -- "$registry_dir/background.json" "$work/post-background-journal.json"
else
    printf 'null\n' > "$work/post-background-journal.json"
fi
python3 -I "$verify" background-check-boundary "$work/pre-background-user-data.txt" \
    "$work/post-background-user-data.txt" "$work/pre-background-journal.json" \
    "$work/post-background-journal.json" > "$work/background-journal-diff.txt"
cat "$work/background-journal-diff.txt"
timer_state | cmp - "$work/pre-background-timer.txt"
# A current package is a no-op and cannot move receipt/config, settings,
# registry, or timer state. This is a separate local fast-path assertion; the
# login refresh below is still dispatched through the generated session unit.
python3 -I "$verify" snapshot "$companion_dir" > "$work/noop-tree.txt"
python3 -I "$verify" snapshot "$companion_state" > "$work/noop-receipt.txt"
"$stable_launcher" refresh-companion | grep -F 'Recognized GNOME companion is current.'
python3 -I "$verify" snapshot "$companion_dir" | cmp - "$work/noop-tree.txt"
python3 -I "$verify" snapshot "$companion_state" | cmp - "$work/noop-receipt.txt"
upgrade_identity_snapshot | cmp - "$work/post-background-identity.txt"
timer_state | cmp - "$work/pre-background-timer.txt"
# Companion-local refusal must not abort the independent ordinary background
# source phase. Damage one recognized file, observe the refusal and the normal
# check outcome, then restore the exact package bytes for later login coverage.
refusal_file="$companion_dir/metadata.json"
cp -p -- "$refusal_file" "$work/metadata-before-refusal.json"
printf '\nfixture tamper\n' >> "$refusal_file"
refusal_log="$HOME/packaged-background-local-refusal.log"
"$stable_launcher" background-check > "$refusal_log" 2>&1
grep -F 'Automatic companion refresh deferred:' "$refusal_log"
grep -E 'No background checks due or checks deferred; no network requests\.|^GitHub API authentication:|^Background check:' "$refusal_log"
mv -f -- "$work/metadata-before-refusal.json" "$refusal_file"
python3 -I "$verify" tree current "$companion_dir" "$companion_state" "$candidate_keg/bin/extstream" "$candidate_keg/share/extstream/companion.zip" "$candidate_manifest"

# Keep the dormant legacy migration proof separate from the generated login
# unit proof below. Seed an old recognized receipt with no hook, remove its keg,
# and let refresh-only bootstrap the hook while scheduling stays paused.
dormant_keg="$brew_prefix/Cellar/extstream/1.4.0"
unsetup_current_for_legacy_reseed dormant-reseed
mkdir -p "$dormant_keg/bin" "$dormant_keg/share/extstream"
install -m 0755 "$HOME/extstream-v140" "$dormant_keg/bin/extstream"
install -m 0644 "$HOME/companion-v140.zip" "$dormant_keg/share/extstream/companion.zip"
ln -s ../Cellar/extstream/1.4.0/bin/extstream "$HOME/extstream-dormant-link"
mv -fT "$HOME/extstream-dormant-link" "$stable_launcher"
test "$(realpath -e "$stable_launcher")" = "$dormant_keg/bin/extstream"
run_companion_lifecycle dormant-reseed 'Companion installed at' "$stable_launcher" setup
legacy_reseed_user_data_snapshot | cmp - "$work/dormant-reseed-user-data-before.txt"
"$stable_launcher" pause | grep -Fx 'Scheduled checks paused; existing deliveries and permissions preserved.'
systemctl --user disable --now extstream-check.timer
systemctl --user stop extstream-check.service
test "$(systemctl --user is-enabled extstream-check.timer || true)" = disabled
test "$(systemctl --user is-active extstream-check.timer || true)" = inactive
test ! -e "$XDG_CONFIG_HOME/autostart/extstream-companion-refresh.desktop"
test ! -L "$XDG_CONFIG_HOME/autostart/extstream-companion-refresh.desktop"
test ! -e "$XDG_DATA_HOME/applications/extstream-install-link.desktop"
python3 -I "$verify" tree legacy "$companion_dir" "$companion_state" "$dormant_keg/bin/extstream" "$dormant_keg/share/extstream/companion.zip" "$HOME/v140/Cargo.toml"
python3 -I "$verify" snapshot "$companion_dir" > "$work/pre-dormant-tree.txt"
python3 -I "$verify" snapshot "$companion_state" > "$work/pre-dormant-receipt.txt"
upgrade_identity_snapshot > "$work/pre-dormant-identity.txt"
upgrade_source_settings_snapshot > "$work/pre-dormant-source-settings.txt"
timer_state > "$work/pre-dormant-timer.txt"
ln -s "../Cellar/extstream/$candidate_version/bin/extstream" "$HOME/extstream-dormant-candidate-link"
mv -fT "$HOME/extstream-dormant-candidate-link" "$stable_launcher"
rm -rf -- "$dormant_keg"
test ! -e "$dormant_keg"
test "$(realpath -e "$stable_launcher")" = "$candidate_keg/bin/extstream"
"$stable_launcher" refresh-companion | grep -F 'Recognized GNOME companion refreshed from verified local package.'
test -f "$XDG_CONFIG_HOME/autostart/extstream-companion-refresh.desktop"
test ! -L "$XDG_CONFIG_HOME/autostart/extstream-companion-refresh.desktop"
python3 -I "$verify" tree current "$companion_dir" "$companion_state" "$candidate_keg/bin/extstream" "$candidate_keg/share/extstream/companion.zip" "$candidate_manifest"
test "$(systemctl --user is-enabled extstream-check.timer || true)" = disabled
test "$(systemctl --user is-active extstream-check.timer || true)" = inactive
timer_state | cmp - "$work/pre-dormant-timer.txt"
upgrade_identity_snapshot | cmp - "$work/pre-dormant-identity.txt"
upgrade_source_settings_snapshot | cmp - "$work/pre-dormant-source-settings.txt"
python3 -I "$verify" snapshot "$companion_dir" > "$work/post-dormant-tree.txt"
python3 -I "$verify" snapshot "$companion_state" > "$work/post-dormant-receipt.txt"
"$stable_launcher" refresh-companion | grep -F 'Recognized GNOME companion is current.'
python3 -I "$verify" snapshot "$companion_dir" | cmp - "$work/post-dormant-tree.txt"
python3 -I "$verify" snapshot "$companion_state" | cmp - "$work/post-dormant-receipt.txt"
timer_state | cmp - "$work/pre-dormant-timer.txt"
upgrade_identity_snapshot | cmp - "$work/pre-dormant-identity.txt"
upgrade_source_settings_snapshot | cmp - "$work/pre-dormant-source-settings.txt"

# Exercise the installed desktop hook through systemd's XDG autostart
# generator and graphical-session.target. Save the exact generated current hook,
# cleanly remove the current companion, then independently seed v1.4.0 and
# restore that genuine hook fixture before snapshotting and migrating it.
# Pause and disable scheduling before the generated login invocation,
# replace the stable launcher, and remove the old keg before generated login.
legacy_keg="$brew_prefix/Cellar/extstream/1.4.0"
login_hook="$XDG_CONFIG_HOME/autostart/extstream-companion-refresh.desktop"
saved_login_hook="$work/current-generated-login-hook.desktop"
test -f "$login_hook" && test ! -L "$login_hook"
grep -Fx "Exec=/usr/bin/timeout --kill-after=2s 30s $stable_launcher refresh-companion" "$login_hook"
cp -p -- "$login_hook" "$saved_login_hook"
saved_login_hook_mode="$(stat -c '%a' "$saved_login_hook")"
saved_login_hook_sha="$(sha256sum "$saved_login_hook" | cut -d' ' -f1)"
printf 'sha256=%s\nmode=%s\n' "$saved_login_hook_sha" "$saved_login_hook_mode" > "$work/current-generated-login-hook.evidence"
unsetup_current_for_legacy_reseed v140-reseed
test ! -e "$login_hook"
test ! -L "$login_hook"
mkdir -p "$legacy_keg/bin" "$legacy_keg/share/extstream"
install -m 0755 "$HOME/extstream-v140" "$legacy_keg/bin/extstream"
install -m 0644 "$HOME/companion-v140.zip" "$legacy_keg/share/extstream/companion.zip"
ln -s ../Cellar/extstream/1.4.0/bin/extstream "$HOME/extstream-old-link"
mv -fT "$HOME/extstream-old-link" "$stable_launcher"
test "$(realpath -e "$stable_launcher")" = "$legacy_keg/bin/extstream"
run_companion_lifecycle v140-reseed 'Companion installed at' "$stable_launcher" setup
legacy_reseed_user_data_snapshot | cmp - "$work/v140-reseed-user-data-before.txt"
install -D -m "$saved_login_hook_mode" "$saved_login_hook" "$login_hook"
test -f "$login_hook" && test ! -L "$login_hook"
test "$(sha256sum "$login_hook" | cut -d' ' -f1)" = "$saved_login_hook_sha"
test "$(stat -c '%a' "$login_hook")" = "$saved_login_hook_mode"
cmp -- "$saved_login_hook" "$login_hook"
"$stable_launcher" pause
test -f "$XDG_CONFIG_HOME/autostart/extstream-companion-refresh.desktop"
test ! -L "$XDG_CONFIG_HOME/autostart/extstream-companion-refresh.desktop"
systemctl --user disable --now extstream-check.timer
systemctl --user stop extstream-check.service
gnome-extensions disable "$canonical_uuid"
test "$(systemctl --user is-enabled extstream-check.timer || true)" = disabled
test "$(systemctl --user is-active extstream-check.timer || true)" = inactive
python3 -I "$verify" tree legacy "$companion_dir" "$companion_state" "$legacy_keg/bin/extstream" "$legacy_keg/share/extstream/companion.zip" "$HOME/v140/Cargo.toml"
# Ensure the GUI extension stays disabled through package refresh; login refresh
# must not enable or otherwise change Shell extension settings.
gnome-extensions disable "$canonical_uuid"
if gsettings get org.gnome.shell enabled-extensions | grep -Fq "$canonical_uuid"; then
    echo 'Canonical companion remained enabled before login refresh' >&2
    exit 1
fi
settings_before="$(gsettings get org.gnome.shell enabled-extensions)|$(gsettings get org.gnome.shell disabled-extensions)|$(gsettings get org.gnome.shell disable-user-extensions)"
python3 -I "$verify" snapshot "$companion_dir" > "$work/pre-login-old-tree.txt"
python3 -I "$verify" snapshot "$companion_state" > "$work/pre-login-old-receipt.txt"
upgrade_identity_snapshot > "$work/pre-login-identity.txt"
upgrade_source_settings_snapshot > "$work/pre-login-source-settings.txt"
timer_state > "$work/paused-timer-state.txt"
ln -s "../Cellar/extstream/$candidate_version/bin/extstream" "$HOME/extstream-candidate-link"
mv -fT "$HOME/extstream-candidate-link" "$stable_launcher"
rm -rf -- "$legacy_keg"
test ! -e "$legacy_keg"
test "$(realpath -e "$stable_launcher")" = "$candidate_keg/bin/extstream"
# A user-manager daemon reload runs systemd-xdg-autostart-generator. Locate
# the generated app unit by its desktop-file stem, then pull it in through the
# real XDG autostart target used by a graphical session.
systemctl --user daemon-reload
login_desktop="$XDG_CONFIG_HOME/autostart/extstream-companion-refresh.desktop"
login_unit=
while read -r generated_unit; do
    source_path="$(systemctl --user show "$generated_unit" -p SourcePath --value)"
    if [[ "$source_path" = "$login_desktop" ]]; then
        test -z "$login_unit"
        login_unit="$generated_unit"
    fi
done < <(systemctl --user list-unit-files --type=service --no-legend | awk '{print $1}' | grep '^app-.*@autostart\.service$')
test -n "$login_unit"
systemctl --user show "$login_unit" >/dev/null
systemctl --user stop graphical-session.target xdg-desktop-autostart.target >/dev/null 2>&1 || true
cat > "$HOME/.config/systemd/user/extstream-fixture-graphical-session.target" <<'EOF'
[Unit]
Description=Fixture graphical session dependency for actual XDG autostart
Wants=graphical-session.target xdg-desktop-autostart.target
After=graphical-session.target
EOF
systemctl --user daemon-reload
prior_login_invocation="$(systemctl --user show "$login_unit" -p InvocationID --value)"
systemctl --user start extstream-fixture-graphical-session.target
login_invocation=""
for attempt in $(seq 1 60); do
    login_invocation="$(systemctl --user show "$login_unit" -p InvocationID --value)"
    login_pid="$(systemctl --user show "$login_unit" -p ExecMainPID --value)"
    login_exit="$(systemctl --user show "$login_unit" -p ExecMainStatus --value)"
    login_active="$(systemctl --user show "$login_unit" -p ActiveState --value)"
    if [[ "$login_invocation" =~ ^[0-9a-f]{32}$ && "$login_invocation" != "$prior_login_invocation" && "$login_active" == inactive && "$login_exit" == 0 && "$login_pid" != 0 ]]; then break; fi
    sleep 1
done
test "$login_invocation" != ""
systemctl --user show "$login_unit" -p Result --value | grep -Fx success
systemctl --user show "$login_unit" -p InvocationID -p ExecMainPID -p ExecMainCode -p ExecMainStatus \
    -p ExecMainStartTimestamp -p ExecMainExitTimestamp -p TimeoutStartUSec -p ExecStart \
    | tee "$HOME/packaged-login-autostart-unit.log"
grep -F '30s' "$HOME/packaged-login-autostart-unit.log"
journalctl --user -b -u "$login_unit" "_SYSTEMD_INVOCATION_ID=$login_invocation" --no-pager -o verbose > "$HOME/packaged-login-autostart-journal.log"
grep -E '^    _PID=[1-9][0-9]*$' "$HOME/packaged-login-autostart-journal.log"
grep -F 'Recognized GNOME companion refreshed from verified local package.' "$HOME/packaged-login-autostart-journal.log"
settings_after="$(gsettings get org.gnome.shell enabled-extensions)|$(gsettings get org.gnome.shell disabled-extensions)|$(gsettings get org.gnome.shell disable-user-extensions)"
test "$settings_after" = "$settings_before"
timer_state | cmp - "$work/paused-timer-state.txt"
python3 -I "$verify" tree current "$companion_dir" "$companion_state" "$candidate_keg/bin/extstream" "$candidate_keg/share/extstream/companion.zip" "$candidate_manifest"
upgrade_identity_snapshot | cmp - "$work/pre-login-identity.txt"
upgrade_source_settings_snapshot | cmp - "$work/pre-login-source-settings.txt"
stop_shell
systemctl --user stop xdg-desktop-autostart.target graphical-session.target
systemctl --user disable --now extstream-check.timer
systemctl --user stop extstream-check.service
stop_shell

# Ordinary next startup: GNOME discovers the canonical companion during its normal scan.
start_shell
shell_info "$canonical_uuid" > "$work/shell-info-opened.json"
python3 -I "$verify" info "$work/shell-info-opened.json" "$canonical_uuid" "$companion_dir" "$candidate_manifest"
test ! -e "$XDG_DATA_HOME/gnome-shell/extension-updates/$canonical_uuid"
python3 -I "$verify" snapshot "$companion_dir" > "$work/companion-baseline.txt"
python3 -I "$verify" snapshot "$companion_state" > "$work/companion-state-baseline.txt"
python3 -I "$verify" snapshot "$registry" > "$work/registry-baseline.txt"
unrelated_snapshot > "$work/unrelated-baseline.txt"

prefs_status="$work/prefs-status"
launch_driver_preferences() {
    rm -f "$prefs_status"
    (command_status=0; gnome-extensions prefs "$driver_uuid" >"$HOME/packaged-prefs.stdout.log" 2>"$HOME/packaged-prefs.stderr.log" || command_status=$?; printf '%s\n' "$command_status" > "$prefs_status") &
    prefs_pid=$!
}
launch_driver_preferences

wait_checkpoint() {
    local name="$1" attempt
    printf '%s checkpoint-wait-start %s\n' "$(date +%s%6N)" "$name" >> "$handoff/shell-trace.log"
    for ((attempt=0; attempt<300; attempt++)); do
        if [[ -s "$prefs_status" ]]; then
            local command_status
            command_status="$(cat "$prefs_status")"
            if [[ "$command_status" != 0 ]]; then
                printf 'Preferences launcher failed before checkpoint %s: status=' "$name" >&2
                printf '%s\n' "$command_status" >&2
                return 1
            fi
        fi
        if [[ -e "$handoff/checkpoint-$name" ]]; then
            printf '%s checkpoint-wait-return %s\n' "$(date +%s%6N)" "$name" >> "$handoff/shell-trace.log"
            return 0
        fi
        if [[ -e "$handoff/failed" ]]; then
            printf 'Driver failed before checkpoint %s: ' "$name" >&2
            cat "$handoff/failed" >&2
            return 1
        fi
        if [[ -s "$handoff/driver-pid" ]]; then
            local driver_pid
            driver_pid="$(cat "$handoff/driver-pid")"
            if [[ "$driver_pid" =~ ^[0-9]+$ ]] && ! kill -0 "$driver_pid" 2>/dev/null; then
                echo "GJS driver exited before checkpoint $name (pid=$driver_pid)" >&2
                [[ ! -s "$prefs_status" ]] || { printf 'Preferences command exit status: '; cat "$prefs_status"; } >&2
                return 1
            fi
        fi
        if [[ -s "$handoff/driver-heartbeat" ]]; then
            local heartbeat now_us
            heartbeat="$(cat "$handoff/driver-heartbeat")"
            now_us="$(date +%s%6N)"
            if [[ "$heartbeat" =~ ^[0-9]+$ && "$now_us" =~ ^[0-9]+$ ]] && (( now_us - heartbeat > 30000000 )); then
                echo "GJS driver heartbeat stale before checkpoint $name; age=$(( (now_us - heartbeat) / 1000000 ))s" >&2
                return 1
            fi
        fi
        kill -0 "$shell_pid" 2>/dev/null || { echo "Shell exited before checkpoint $name" >&2; return 1; }
        sleep 1
    done
    echo "Timed out waiting for checkpoint $name" >&2
    return 1
}

ack() {
    printf '%s shell-ack-before %s\n' "$(date +%s%6N)" "$1" >> "$handoff/shell-trace.log"
    printf '%s\n' "$1" > "$handoff/ack-$1"
    printf '%s shell-ack-after %s\n' "$(date +%s%6N)" "$1" >> "$handoff/shell-trace.log"
}

check_sources() {
    printf '%s cli-sources-start %s\n' "$(date +%s%6N)" "$1" >> "$handoff/shell-trace.log"
    "$HOME/extstream" sources --json > "$work/sources-$1.json"
    local result
    result="$(python3 -I "$verify" sources "$work/sources-$1.json" "$dash_uuid")"
    printf '%s cli-sources-return %s\n' "$(date +%s%6N)" "$1" >> "$handoff/shell-trace.log"
    printf '%s\n' "$result"
}

check_unrelated_state() {
    unrelated_snapshot | cmp - "$work/unrelated-baseline.txt"
}

# Exact D1b observations for the synthetic sources: mode, pending/previous state, accepted and installed
# fingerprints in the registry, native pending queue entry, and unchanged trees, registry and unrelated state.
check_restrictions() {
    local name="$1"
    "$HOME/extstream" sources --json > "$work/restriction-sources-$name.json"
    test "$(python3 -I "$verify" sources "$work/restriction-sources-$name.json" "$restriction_pending")" = \
        "mode=notify state=pending installed=v1 available=v2"
    test "$(python3 -I "$verify" sources "$work/restriction-sources-$name.json" "$restriction_previous")" = \
        "mode=notify state=installed installed=v1 available=None"
    "$HOME/extstream" pending --json > "$work/restriction-pending-$name.json"
    python3 -I "$verify" pending-entry "$work/restriction-pending-$name.json" "$restriction_pending" v2
    python3 -I "$verify" pending-absent "$work/restriction-pending-$name.json" "$restriction_previous"
    python3 -I "$verify" restriction-registry "$registry" "$restriction_manifest"
    restriction_registry_snapshot | cmp - "$work/restriction-registry-baseline.txt"
    restriction_snapshot | cmp - "$work/restriction-trees-baseline.txt"
    # The previous backup and the installed trees must still fingerprint to the seeded identities.
    if ! "$HOME/host-test" --ignored --exact host_packaged_restriction_check --nocapture > "$work/restriction-trees-$name.log" 2>&1; then
        echo "Packaged restriction tree check failed at checkpoint $name; bounded host-test output follows:" >&2
        tail -c 8192 "$work/restriction-trees-$name.log" >&2
        return 1
    fi
    grep -F 'Packaged restriction trees match the seeded identities' "$work/restriction-trees-$name.log"
    check_unrelated_state
}

check_pending() {
    "$HOME/extstream" pending --json > "$work/pending-$1.json"
    if ! python3 -I "$verify" pending-absent "$work/pending-$1.json" "$dash_uuid"; then
        echo "Pending verification failed at checkpoint $1; bounded pending output follows:" >&2
        head -c 4096 "$work/pending-$1.json" >&2
        return 1
    fi
}

# Doctor's own exit status is recorded, not gated: only the exact identity line for this UUID is asserted.
check_doctor_identity() {
    "$HOME/extstream" doctor "$dash_uuid" > "$work/doctor-$1.txt" 2>&1 || true
    grep -Fx 'Installed identity: matches recorded local fingerprint' "$work/doctor-$1.txt"
}

check_registry() {
    if ! python3 -I "$verify" registry "$registry" "$dash_uuid" "$handoff/expected.json" "$dash_dir" "$2"; then
        echo "Registry verification failed at checkpoint $1; bounded registry state follows (first 4096 bytes):" >&2
        head -c 4096 "$registry" >&2 2>/dev/null || echo "registry file is absent" >&2
        return 1
    fi
}

handle_checkpoint() {
    case "$1" in
        opened)
            test "$(check_sources opened)" = absent
            check_unrelated_state
            test ! -e "$dash_dir"
            check_registry opened absent
            check_pending opened
            ;;
        url-invalid)
            test "$(check_sources url-invalid)" = absent
            check_unrelated_state
            ;;
        previewed)
            # Preview must not change the source list, the registry or the installed tree.
            python3 -I "$verify" snapshot "$registry" | cmp - "$work/registry-baseline.txt"
            test "$(check_sources previewed)" = absent
            test ! -e "$dash_dir"
            check_unrelated_state
            capture_window_theme add-review prefer-light "$handoff/visual-state-previewed.json"
            capture_window_theme add-review-dark prefer-dark "$handoff/visual-state-previewed.json"
            ;;
        added-notify)
            test "$(check_sources added-notify)" = "mode=notify state=installed installed=$expected_tag available=None"
            test -d "$dash_dir"
            python3 -I "$verify" snapshot "$dash_dir" > "$work/dash-after-add.txt"
            check_doctor_identity added-notify
            check_registry added-notify notify
            check_pending added-notify
            test ! -e "$XDG_DATA_HOME/gnome-shell/extension-updates/$dash_uuid"
            check_unrelated_state
            ;;
        auto)
            test "$(check_sources auto)" = "mode=auto state=installed installed=$expected_tag available=None"
            python3 -I "$verify" snapshot "$dash_dir" | cmp - "$work/dash-after-add.txt"
            check_registry auto auto
            check_pending auto
            check_unrelated_state
            ;;
        stale-ready)
            # Capture the retained real review before changing the backend state. The packaged driver
            # has settled and paused only this window's periodic refresh for the handoff.
            capture_window_theme source-review prefer-dark "$handoff/visual-state-stale-ready.json"
            capture_window_theme source-review-light prefer-light "$handoff/visual-state-stale-ready.json"
            # Real CLI change while the UI review holds the previous (auto) state.
            "$HOME/extstream" source-action "$dash_uuid" notify --preview-json > "$work/flip-preview.json"
            "$HOME/extstream" source-action "$dash_uuid" notify --apply-json < "$work/flip-preview.json" > "$work/flip-result.json"
            python3 -I "$verify" source-result "$work/flip-result.json" "$dash_uuid" notify
            test "$(check_sources stale-ready)" = "mode=notify state=installed installed=$expected_tag available=None"
            check_registry stale-ready notify
            # The state the refused stale apply must leave untouched: registry directory, installed tree and unrelated state.
            python3 -I "$verify" snapshot "$registry_dir" > "$work/stale-registry-dir.txt"
            python3 -I "$verify" snapshot "$dash_dir" > "$work/stale-dash.txt"
            unrelated_snapshot > "$work/stale-unrelated.txt"
            check_unrelated_state
            ;;
        stale-refused)
            # The stale UI apply must be refused: the resulting state is the CLI's, with no second mutation.
            test "$(check_sources stale-refused)" = "mode=notify state=installed installed=$expected_tag available=None"
            python3 -I "$verify" snapshot "$registry_dir" | cmp - "$work/stale-registry-dir.txt"
            python3 -I "$verify" snapshot "$dash_dir" | cmp - "$work/stale-dash.txt"
            unrelated_snapshot | cmp - "$work/stale-unrelated.txt"
            check_registry stale-refused notify
            check_doctor_identity stale-refused
            check_unrelated_state
            ;;
        auto-again)
            test "$(check_sources auto-again)" = "mode=auto state=installed installed=$expected_tag available=None"
            python3 -I "$verify" snapshot "$dash_dir" | cmp - "$work/dash-after-add.txt"
            check_registry auto-again auto
            check_pending auto-again
            check_unrelated_state
            ;;
        notify-revoked)
            test "$(check_sources notify-revoked)" = "mode=notify state=installed installed=$expected_tag available=None"
            python3 -I "$verify" snapshot "$dash_dir" | cmp - "$work/dash-after-add.txt"
            check_registry notify-revoked notify
            check_doctor_identity notify-revoked
            check_pending notify-revoked
            check_unrelated_state
            ;;
        removed)
            # Stop tracking removes the registry row only; installed files and settings stay byte for byte.
            test "$(check_sources removed)" = absent
            python3 -I "$verify" snapshot "$dash_dir" | cmp - "$work/dash-after-add.txt"
            check_registry removed absent
            check_pending removed
            check_unrelated_state
            capture_window_theme empty prefer-light "$handoff/visual-state-removed.json"
            python3 -I "$verify" tree current "$companion_dir" "$companion_state" "$candidate_keg/bin/extstream" "$candidate_keg/share/extstream/companion.zip" "$candidate_manifest"
            ;;
        restrictions-seeded)
            # Before the seed: the synthetic trees are absent, and the registry and background state are recorded.
            test "$(restriction_snapshot)" = "$(printf 'absent\nabsent\nabsent\nabsent\nabsent\nabsent')"
            cp -- "$registry" "$work/restriction-state-pre-seed.json"
            restriction_background_snapshot > "$work/restriction-background-pre-seed.txt"
            # The compiled host fixture creates the synthetic states through the production prepare,
            # publish and reconcile helpers; the driver only observes them through the real GTK controls.
            "$HOME/host-test" --ignored --exact host_packaged_restriction_seed --nocapture > "$HOME/packaged-restriction-seed.log" 2>&1
            grep -F 'Packaged overview fixture seeded with pending, installed, registered and conflict rows; none enabled' "$HOME/packaged-restriction-seed.log"
            # The seed adds four synthetic rows and one pending record; background state is unchanged.
            python3 -I "$verify" restriction-seed-delta "$work/restriction-state-pre-seed.json" "$registry" "$restriction_manifest"
            restriction_background_snapshot | cmp - "$work/restriction-background-pre-seed.txt"
            restriction_registry_snapshot > "$work/restriction-registry-baseline.txt"
            restriction_snapshot > "$work/restriction-trees-baseline.txt"
            check_restrictions restrictions-seeded
            ;;
        restrictions-overview)
            "$HOME/extstream" sources --json > "$work/restrictions-sources.json"
            python3 -I "$verify" source-state "$work/restrictions-sources.json" "$restriction_conflict" conflict
            capture_window_theme overview prefer-light "$handoff/visual-state-restrictions-overview.json"
            ;;
        restrictions-pending-remove)
            # Preview, refused confirm and cancellation must leave every recorded state exactly as seeded.
            check_restrictions "$1"
            capture_window_theme restricted-remove prefer-dark "$handoff/visual-state-restrictions-pending-remove.json"
            ;;
        restrictions-pending-auto|restrictions-pending-notify|restrictions-previous-remove)
            check_restrictions "$1"
            ;;
        *)
            echo "Unknown checkpoint: $1" >&2
            return 1
            ;;
    esac
}

for name in opened url-invalid previewed added-notify auto stale-ready stale-refused auto-again notify-revoked removed \
    restrictions-seeded restrictions-overview restrictions-pending-auto restrictions-pending-remove restrictions-pending-notify restrictions-previous-remove; do
    wait_checkpoint "$name"
    handle_checkpoint "$name"
    ack "$name"
    echo "Packaged checkpoint passed: $name"
done

for ((attempt=0; attempt<300; attempt++)); do
    if [[ -e "$handoff/done" ]]; then
        break
    fi
    if [[ -e "$handoff/failed" ]]; then
        printf 'Driver failed after checkpoints: ' >&2
        cat "$handoff/failed" >&2
        exit 1
    fi
    sleep 1
done
test -e "$handoff/done"
for ((attempt=0; attempt<60; attempt++)); do
    if [[ -s "$prefs_status" ]]; then
        break
    fi
    sleep 1
done
test "$(cat "$prefs_status")" = 0
# After the last cancelled review and the driver's done marker, D1b remains exactly as seeded.
check_restrictions final
# The driver's dash row is removed; the canonical companion and settings must be unchanged after the whole UI sequence.
check_unrelated_state
test ! -e "$XDG_DATA_HOME/gnome-shell/extension-updates/$canonical_uuid"
python3 -I "$verify" visual-manifest "$visual_dir/manifest.json" "$visual_dir"
# Keep the authentic Shell session available for both lifecycle operations below.
upgrade_state_snapshot > "$work/post-D1-state.txt"
upgrade_data_snapshot > "$work/post-D1-data.txt"
upgrade_source_settings_snapshot > "$work/post-D1-source-settings.txt"
cat > "$owned_association" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=User owned URI target
Exec=/usr/bin/true %u
MimeType=x-scheme-handler/extstream;
DESKTOP
python3 - "$mimeapps" <<'PYMIME'
import pathlib, sys
path = pathlib.Path(sys.argv[1])
path.parent.mkdir(parents=True, exist_ok=True)
path.write_text('[Default Applications]\nx-scheme-handler/extstream=user-owned-link-target.desktop;\n\n'
                '[Added Associations]\nx-scheme-handler/extstream=user-owned-link-target.desktop;org.gnome.Software.desktop;\n'
                'x-scheme-handler/extstream-fixture=org.gnome.Software.desktop;\n')
PYMIME
cp "$mimeapps" "$work/mimeapps-before-unsetup.list"
run_companion_lifecycle candidate-unsetup 'Companion removed from' "$stable_launcher" unsetup
systemctl --user stop extstream-check.timer extstream-check.service 2>/dev/null || true
systemctl --user daemon-reload
upgrade_data_snapshot | cmp - "$work/post-D1-data.txt"
upgrade_source_settings_snapshot | cmp - "$work/post-D1-source-settings.txt"
test ! -e "$companion_dir"
test ! -e "$companion_state/receipt.json"
test ! -e "$XDG_CONFIG_HOME/autostart/extstream-companion-refresh.desktop"
test ! -L "$XDG_CONFIG_HOME/autostart/extstream-companion-refresh.desktop"
test ! -e "$XDG_CONFIG_HOME/systemd/user/extstream-check.service"
test ! -e "$XDG_CONFIG_HOME/systemd/user/extstream-check.timer"
test ! -e "$XDG_CONFIG_HOME/systemd/user/timers.target.wants/extstream-check.timer"
cmp "$mimeapps" "$work/mimeapps-before-unsetup.list"
gio mime x-scheme-handler/extstream | tee "$HOME/gio-mime-after-unsetup.txt"
grep -F 'Default application for' "$HOME/gio-mime-after-unsetup.txt" | grep -F 'user-owned-link-target.desktop'
if grep -Fq 'extstream-install-link.desktop' "$HOME/gio-mime-after-unsetup.txt"; then
    echo 'GIO retained the exact-removed Extstream handler in its per-user MIME cache' >&2
    exit 1
fi
test -f "$owned_association"
test "$(systemctl --user show extstream-check.timer -p LoadState --value)" = not-found
test "$(systemctl --user is-active extstream-check.timer || true)" = inactive
if post_unsetup_output="$("$stable_launcher" refresh-companion)"; then
    post_unsetup_status=0
else
    post_unsetup_status=$?
fi
test "$post_unsetup_status" = 0
test -z "$post_unsetup_output"
test ! -e "$companion_dir"
test ! -e "$companion_state/receipt.json"
test ! -e "$XDG_DATA_HOME/applications/extstream-install-link.desktop"
test ! -e "$XDG_CONFIG_HOME/autostart/extstream-companion-refresh.desktop"
test ! -L "$XDG_CONFIG_HOME/autostart/extstream-companion-refresh.desktop"
test ! -e "$XDG_CONFIG_HOME/systemd/user/extstream-check.service"
test ! -e "$XDG_CONFIG_HOME/systemd/user/extstream-check.timer"
test ! -e "$XDG_CONFIG_HOME/systemd/user/timers.target.wants/extstream-check.timer"
cmp "$mimeapps" "$work/mimeapps-before-unsetup.list"
test "$(systemctl --user show extstream-check.timer -p LoadState --value)" = not-found
test "$(systemctl --user is-active extstream-check.timer || true)" = inactive
upgrade_data_snapshot | cmp - "$work/post-D1-data.txt"
upgrade_source_settings_snapshot | cmp - "$work/post-D1-source-settings.txt"
install -m 0755 "$ordinary_candidate" "$HOME/.extstream-restore"
mv -fT "$HOME/.extstream-restore" "$HOME/extstream"
if [[ -L "$stable_launcher" ]]; then
    test "$(readlink "$stable_launcher")" = "../Cellar/extstream/$candidate_version/bin/extstream"
    test "$(realpath -e "$stable_launcher")" = "$candidate_keg/bin/extstream"
    rm -- "$stable_launcher"
fi
rm -rf -- "$candidate_keg" "$old_keg" "$ordinary_candidate"
rmdir "$brew_prefix/bin" "$brew_prefix/Cellar/extstream" "$brew_prefix/Cellar" "$brew_prefix"
run_companion_lifecycle restored-setup 'Companion installed at' "$HOME/extstream" setup
test -f "$XDG_DATA_HOME/applications/extstream-install-link.desktop"
grep -Fx "Exec=$HOME/extstream open-install-link %u" "$XDG_DATA_HOME/applications/extstream-install-link.desktop"
grep -Fx 'MimeType=x-scheme-handler/extstream;' "$XDG_DATA_HOME/applications/extstream-install-link.desktop"
cmp "$mimeapps" "$work/mimeapps-before-unsetup.list"
systemctl --user is-enabled --quiet extstream-check.timer
systemctl --user is-active --quiet extstream-check.timer
"$HOME/extstream" pause
systemctl --user stop extstream-check.service 2>/dev/null || true
systemctl --user is-active --quiet extstream-check.service && {
    echo 'Scheduled check service remained active after timer pause' >&2
    exit 1
}
printf '%s\n' 'GJS trusted-path preflight:'
stat -c '%n type=%F mode=%a uid=%u gid=%g links=%h' / /usr /usr/bin /usr/bin/gjs /usr/bin/gjs-console
printf 'gjs link target: '
readlink /usr/bin/gjs || true
printf 'gjs resolved path: '
readlink -e /usr/bin/gjs || true
namei -l /usr/bin/gjs
rpm -qf /usr/bin/gjs /usr/bin/gjs-console || true
timeout --kill-after=2s 70s python3 "$HOME/test-gnome-production-link.py" cancel
test "$(systemctl --user is-enabled extstream-check.timer || true)" = disabled
test "$(systemctl --user is-active extstream-check.timer || true)" = inactive
python3 -I "$verify" tree current "$companion_dir" "$companion_state" "$HOME/extstream" "$HOME/companion.zip" "$manifest"
# Cancellation is still required to leave the original packaged fixture byte-for-byte unchanged.
upgrade_state_snapshot | cmp - "$work/post-D1-state.txt"
# Apply uses the same coherent original XDG/session environment as the cancel-only phase.
# Market Quotes is independently resolved as an exact latest stable compatible asset. The
# production driver rechecks catalog absence and absence from the fixture registry and trees.
apply_expected="$work/apply-expected.json"
python3 -I "$verify" expect "$HOME/.extstream-ci-token" Vyachean/gnome-extension-market-quotes \
    market-quotes@vyachean.github.io "$candidate_manifest" "$apply_expected" 51 market-quotes.shell-extension.zip
# The fixture was discovered, while disabled, during normal Shell startup.
# Enable it only after the exact cancel no-mutation comparison.
test -d "$input_fixture_dir"
shell_info "$input_fixture_uuid" > "$work/shell-info-input-fixture-before-enable.json"
python3 -I "$verify" driver-info "$work/shell-info-input-fixture-before-enable.json" "$input_fixture_uuid" "$input_fixture_dir"
enabled_before_input_fixture="$(gsettings get org.gnome.shell enabled-extensions)"
disabled_before_input_fixture="$(gsettings get org.gnome.shell disabled-extensions)"
if grep -Fq "$input_fixture_uuid" <<<"$enabled_before_input_fixture" ||
   grep -Fq "$input_fixture_uuid" <<<"$disabled_before_input_fixture"; then
    echo 'CI input fixture appeared in GNOME extension settings before intentional activation' >&2
    exit 1
fi
input_fixture_activation_active=1
gnome-extensions enable "$input_fixture_uuid"
for attempt in {1..50}; do
    if gdbus introspect --session --dest org.vyachean.Extstream.CiInputFixture \
        --object-path /org/vyachean/Extstream/CiInputFixture >/dev/null 2>&1; then
        break
    fi
    sleep 0.1
done
gdbus introspect --session --dest org.vyachean.Extstream.CiInputFixture \
    --object-path /org/vyachean/Extstream/CiInputFixture >/dev/null
# Check TLS, the exact staged page/script, native Firefox startup and its
# accessible link before the longer production apply journey starts.
timeout --kill-after=2s 65s python3 "$HOME/test-gnome-browser-link.py" readiness
EXTSTREAM_APPLY_EXPECTED="$apply_expected" \
    timeout --kill-after=2s 165s python3 "$HOME/test-gnome-production-link.py" apply
# The earlier exact mimeapps comparisons proved unsetup/setup preserved the
# deliberate user handler choice. Remove only that known synthetic fixture so
# Firefox must discover the generated handler and present its standard prompt.
test -f "$owned_association" && test ! -L "$owned_association"
rm -- "$owned_association"
if ((mimeapps_existed_before_fixture)); then
    install -m "$mimeapps_original_mode" "$work/mimeapps-original.list" "$mimeapps"
else
    rm -- "$mimeapps"
fi
test -x /usr/bin/update-desktop-database
/usr/bin/update-desktop-database "$XDG_DATA_HOME/applications"
gio mime x-scheme-handler/extstream | tee "$HOME/browser-gio-discovery.txt"
grep -Eq '(^|[^[:alnum:]_.-])extstream-install-link\.desktop([^[:alnum:]_.-]|$)' "$HOME/browser-gio-discovery.txt"
# This PAM Wayland compositor is the real session for this user manager. Import
# its current activation environment, inspect the installed target dependencies,
# then activate a test-scoped graphical target so normal portal dependencies run.
systemctl --user import-environment HOME XDG_RUNTIME_DIR XDG_SESSION_TYPE XDG_CURRENT_DESKTOP \
    WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS GTK_A11Y GDK_BACKEND
dbus-update-activation-environment --systemd HOME XDG_RUNTIME_DIR XDG_SESSION_TYPE \
    XDG_CURRENT_DESKTOP WAYLAND_DISPLAY DBUS_SESSION_BUS_ADDRESS GTK_A11Y GDK_BACKEND
systemctl --user show graphical-session.target -p LoadState -p ActiveState -p BindsTo -p Requires -p Requisite \
    | tee "$HOME/browser-graphical-session-unit.txt"
for unit in xdg-desktop-portal.service xdg-desktop-portal-gnome.service xdg-desktop-portal-gtk.service; do
    systemctl --user show "$unit" -p LoadState -p ActiveState -p BindsTo -p Requires -p Requisite \
        | tee -a "$HOME/browser-portal-unit-dependencies.txt"
    test "$(systemctl --user show "$unit" -p LoadState --value)" = loaded
done
cat > "$HOME/.config/systemd/user/extstream-browser-session.target" <<'EOF'
[Unit]
Description=Extstream disposable browser test inside the verified PAM Wayland session
BindsTo=graphical-session.target
Wants=xdg-desktop-autostart.target
After=graphical-session.target
EOF
systemctl --user daemon-reload
browser_session_target_active=1
systemctl --user start extstream-browser-session.target
systemctl --user show extstream-browser-session.target graphical-session.target \
    xdg-desktop-portal.service xdg-desktop-portal-gnome.service xdg-desktop-portal-gtk.service \
    -p Id -p ActiveState -p SubState -p Result | tee "$HOME/browser-session-units-after-start.txt"
test "$(systemctl --user show graphical-session.target -p ActiveState --value)" = active
gdbus introspect --session --dest org.freedesktop.portal.Desktop \
    --object-path /org/freedesktop/portal/desktop | tee "$HOME/browser-portal-introspection.txt"
grep -F 'org.freedesktop.portal.OpenURI' "$HOME/browser-portal-introspection.txt"
timeout --kill-after=2s 150s python3 "$HOME/test-gnome-browser-link.py"
cleanup_input_fixture
test ! -e "$input_fixture_dir"
test ! -e "$owned_association"
test ! -e "$XDG_DATA_HOME/gnome-shell/extension-updates/market-quotes@vyachean.github.io"
stop_shell
touch "$HOME/registered-$phase-passed"
echo "Packaged companion UI phase passed: uuid=$canonical_uuid driver=$driver_uuid dash=$dash_uuid"
