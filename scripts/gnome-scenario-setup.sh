# Sourced only by the registered Wayland fixture, phase before.
# Uses its authenticated live_extstream helper and already installed URL.
# Shared shell scope is intentional: the following delivery scenario uses
# the registered handler and stable executable. Keep all existing assertions.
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

    live_extstream pause
    test "$(systemctl --user is-enabled extstream-check.timer || true)" = disabled
    test "$(systemctl --user is-active extstream-check.timer || true)" = inactive
    systemctl --user stop extstream-check.service
    live_extstream status | grep -F 'Scheduled updates: paused'
    live_extstream unsetup
    test ! -e "$migration_units/extstream-check.service"
    test ! -e "$migration_units/extstream-check.timer"
    test ! -e "$service_descriptor"
    sha256sum -c "$HOME/native-migration-dropin.sha256"
    sha256sum -c "$HOME/native-migration-registry.sha256"
    live_extstream unsetup
    live_extstream resume
    check_migration_files
    systemctl --user is-enabled extstream-check.timer
    live_extstream pause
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
    printf 'n\n' | EXTSTREAM_GITHUB_TOKEN="$(cat "$HOME/.extstream-ci-token")" \
        env -u XDG_CONFIG_HOME "$HOME/extstream" install "$url" > "$HOME/native-config-default.log" 2>&1
    grep -F "Already managed: $local_update" "$HOME/native-config-default.log"
    grep -F 'Scheduling unchanged; automatic checks are not confirmed enabled.' "$HOME/native-config-default.log"
    env -u XDG_CONFIG_HOME "$HOME/extstream" status > "$HOME/native-config-default-status.log"
    grep -F 'Update timer: disabled; inactive.' "$HOME/native-config-default-status.log"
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
    # Measure the complete no-work scheduled invocation, not just setup.
    # Previous fixture check established the same pin and no delivery.
    (
        TIMEFORMAT='performance setup_noop_background_seconds=%3R'
        time live_extstream background-check > "$HOME/native-migration-repeat.log"
    )
    grep -F 'No background checks due or checks deferred; no network requests.' "$HOME/native-migration-repeat.log"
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
    # Explicit packaged companion lifecycle, after the successful setup above.
    # Scheduling is stopped before each companion step, so no background check
    # races a change. No step enables the extension, changes its settings, or
    # expects Shell to reload it: a new or removed companion takes effect only at
    # the next ordinary Shell restart or login.
    companion_dir="$XDG_DATA_HOME/gnome-shell/extensions/extstream@vyachean.github.io"
    companion_state="$XDG_DATA_HOME/extstream-companion-install"
    companion_snapshot() {
        python3 -I - "$1" <<'PY'
import hashlib, os, pathlib, sys
root = pathlib.Path(sys.argv[1])
if not os.path.lexists(root):
    print("absent")
else:
    for path in sorted(root.rglob("*")):
        rel = path.relative_to(root)
        st = os.lstat(path)
        if path.is_symlink():
            print(rel, "symlink", os.readlink(path))
        elif path.is_dir():
            print(rel, "dir", oct(st.st_mode & 0o777))
        else:
            print(rel, "file", oct(st.st_mode & 0o777), hashlib.sha256(path.read_bytes()).hexdigest())
PY
    }
    # Companion tree, receipt, activation, settings and registry: nothing here may move
    # during pause, resume or any refused change.
    companion_tree_observe() {
        companion_snapshot "$companion_dir"
        companion_snapshot "$companion_state"
        gsettings get org.gnome.shell enabled-extensions
        gsettings get org.gnome.shell disabled-extensions
        gsettings get org.gnome.shell disable-user-extensions
        sha256sum "$migration_registry"
    }
    # Scheduling files and timer state: a refusal must leave both untouched.
    companion_scheduling_observe() {
        companion_snapshot "$migration_units"
        systemctl --user is-enabled extstream-check.timer || true
        systemctl --user is-active extstream-check.timer || true
    }
    # Exact packaged tree: the eight fixed regular files only, the rendered config for
    # this executable, the version from Cargo, and a receipt that names every member.
    companion_expect_packaged() {
        python3 -I - "$companion_dir" "$companion_state" "$HOME/extstream" "$HOME/companion.zip" /var/tmp/extstream-ci/Cargo.toml <<'PY'
import hashlib, json, os, pathlib, re, stat, sys, zipfile
tree, state, executable, package, manifest = (pathlib.Path(arg) for arg in sys.argv[1:6])
names = ["metadata.json", "extension.js", "prefs.js", "preferences-ui.js", "preferences-ui-composition.js", "preferences-ui-controls.js", "preferences-ui-lifecycle.js", "preferences-window-lifecycle.js", "preferences-refresh.js", "preferences-source-list.js", "preferences-source-flow.js", "preferences-source-review.js", "preferences-operation.js", "preferences-presentation.js", "preferences-overview.js", "preferences-add-view.js", "preferences-install-flow.js", "preferences-source-view.js", "client.js", "client-io.js", "client-flags.js", "client-process.js", "client-trust.js", "client-errors.js", "client-operations.js", "client-sources.js", "client-json.js", "client-views.js", "client-review.js", "poll.js", "config.js", "install-link.js", "install-link-app.js", "LICENSE"]
cargo = re.search(r'^version = "([0-9]+)\.([0-9]+)\.([0-9]+)"$', manifest.read_text(), re.M)
assert cargo, "Cargo version"
version = ".".join(cargo.groups())
numeric = int(cargo.group(1)) * 1000000 + int(cargo.group(2)) * 1000 + int(cargo.group(3))
canonical_exe = os.path.realpath(executable)
with zipfile.ZipFile(package) as archive:
    assert archive.namelist() == names, archive.namelist()
    members = {name: archive.read(name) for name in names}
assert sorted(os.listdir(tree)) == sorted(names), sorted(os.listdir(tree))
assert stat.S_IMODE(os.lstat(tree).st_mode) == 0o755
for name in names:
    path = tree / name
    st = os.lstat(path)
    assert stat.S_ISREG(st.st_mode) and st.st_nlink == 1, name
    assert stat.S_IMODE(st.st_mode) == 0o644, name
    expected = members[name]
    if name == "config.js":
        expected = ('// Rendered by extstream from the verified installation executable.\n'
                    'export const executablePath = ' + json.dumps(canonical_exe) + ';\n').encode()
    assert path.read_bytes() == expected, name
metadata = json.loads(members["metadata.json"])
assert metadata["uuid"] == "extstream@vyachean.github.io"
assert metadata["version-name"] == version and metadata["version"] == numeric
receipt = json.loads((state / "receipt.json").read_bytes())
assert receipt["format"] == "extstream-companion-receipt" and receipt["version"] == 1
assert receipt["uuid"] == "extstream@vyachean.github.io"
assert os.path.realpath(receipt["destination"]) == os.path.realpath(tree)
build = receipt["tree"]["build"]
assert build["package_version"] == version and build["executable"] == canonical_exe
assert [member["name"] for member in build["members"]] == names
for member in build["members"]:
    data = (tree / member["name"]).read_bytes()
    assert member["len"] == len(data), member["name"]
    assert member["sha256"] == "sha256:" + hashlib.sha256(data).hexdigest(), member["name"]
assert sorted(os.listdir(state)) == ["receipt.json"], sorted(os.listdir(state))
print("packaged companion tree verified:", version)
PY
    }
    # A refused setup must fail with the expected reason and no scheduling change.
    companion_refuses() {
        local label="$1" pattern="$2" log="$HOME/native-companion-$1.log"
        if "$HOME/extstream" setup > "$log" 2>&1; then
            echo "Unexpected companion setup with $label"
            exit 1
        fi
        grep -E -- "$pattern" "$log"
    }
    ( cd "$HOME" && sha256sum -c companion.zip.sha256 )
    companion_expect_packaged
    systemctl --user stop extstream-check.service
    # Repeated explicit setup is idempotent: the tree, receipt and settings do not move.
    before=$(companion_tree_observe)
    "$HOME/extstream" setup > "$HOME/native-companion-repeat.log" 2>&1
    grep -F 'Companion already current' "$HOME/native-companion-repeat.log"
    test "$(companion_tree_observe)" = "$before"
    companion_expect_packaged
    # Pause and resume are scheduling-only: neither changes the companion or Shell state.
    systemctl --user stop extstream-check.service
    before=$(companion_tree_observe)
    "$HOME/extstream" pause > "$HOME/native-companion-pause.log" 2>&1
    test "$(companion_tree_observe)" = "$before"
    "$HOME/extstream" resume > "$HOME/native-companion-resume.log" 2>&1
    test "$(companion_tree_observe)" = "$before"
    companion_expect_packaged
    systemctl --user stop extstream-check.service
    # A missing package is refused before any scheduling write.
    scheduling_before=$(companion_scheduling_observe)
    tree_before=$(companion_tree_observe)
    mv "$HOME/companion.zip" "$HOME/companion.zip.aside"
    companion_refuses missing 'missing or inaccessible'
    mv "$HOME/companion.zip.aside" "$HOME/companion.zip"
    test "$(companion_scheduling_observe)" = "$scheduling_before"
    test "$(companion_tree_observe)" = "$tree_before"
    # A tampered package (trailing bytes) is refused by its exact ZIP shape first.
    install -m 0644 "$HOME/companion.zip" "$HOME/companion.zip.good"
    printf 'x' >> "$HOME/companion.zip"
    companion_refuses tampered-package 'ZIP end record'
    install -m 0644 "$HOME/companion.zip.good" "$HOME/companion.zip"
    ( cd "$HOME" && sha256sum -c companion.zip.sha256 )
    test "$(companion_scheduling_observe)" = "$scheduling_before"
    test "$(companion_tree_observe)" = "$tree_before"
    # A tampered installed file is refused and kept byte for byte.
    install -m 0644 "$companion_dir/extension.js" "$HOME/native-companion-extension.good"
    printf '\n// fixture tamper\n' >> "$companion_dir/extension.js"
    tree_tampered=$(companion_tree_observe)
    companion_refuses tampered-tree 'does not match its companion receipt'
    test "$(companion_scheduling_observe)" = "$scheduling_before"
    test "$(companion_tree_observe)" = "$tree_tampered"
    install -m 0644 "$HOME/native-companion-extension.good" "$companion_dir/extension.js"
    companion_expect_packaged
    # An unknown extra member is refused and kept, not removed.
    printf 'unknown\n' > "$companion_dir/unknown.js"
    chmod 0644 "$companion_dir/unknown.js"
    tree_extra=$(companion_tree_observe)
    companion_refuses unknown-tree 'ompanion'
    test "$(companion_scheduling_observe)" = "$scheduling_before"
    test "$(companion_tree_observe)" = "$tree_extra"
    rm -f "$companion_dir/unknown.js"
    companion_expect_packaged
    # Unsetup needs no package: remove the recognized companion and scheduling
    # while the archive is absent, then restore the archive for later setup.
    mv "$HOME/companion.zip" "$HOME/companion.zip.aside"
    "$HOME/extstream" unsetup > "$HOME/native-companion-unsetup.log" 2>&1
    grep -F 'Companion removed from' "$HOME/native-companion-unsetup.log"
    grep -F 'Scheduling integration removed' "$HOME/native-companion-unsetup.log"
    test ! -e "$companion_dir"
    test ! -e "$companion_state/receipt.json"
    test ! -e "$migration_units/extstream-check.service"
    test ! -e "$migration_units/extstream-check.timer"
    mv "$HOME/companion.zip.aside" "$HOME/companion.zip"
    ( cd "$HOME" && sha256sum -c companion.zip.sha256 )
    # Restore the installed companion and scheduling exactly as setup produces them.
    "$HOME/extstream" setup > "$HOME/native-companion-restored.log" 2>&1
    grep -F 'Companion installed at' "$HOME/native-companion-restored.log"
    companion_expect_packaged
    systemctl --user disable --now extstream-check.timer
    systemctl --user stop extstream-check.service
    echo "Packaged companion setup, refusals, pause/resume and unsetup preserved state"
    # Distinct-version Cellar refresh. The predecessor is this candidate's CLI and
    # its exact companion, installed from a canonical Cellar keg; the new version is
    # the test-only overlay. The stable launcher is relinked and the old keg removed
    # (Homebrew's upgrade and cleanup, modelled in the VM; Homebrew itself is not
    # run here). Only the existing explicit setup/unsetup is used. Nothing enables
    # the extension or changes its settings, and no reload is expected.
    predecessor_version=$("$HOME/extstream" --version | awk '{print $2}')
    overlay_version=$("$HOME/extstream-overlay" --version | awk '{print $2}')
    test "$predecessor_version" != "$overlay_version"
    python3 -I -c 'import sys; a, b = (tuple(map(int, v.split("."))) for v in sys.argv[1:3]); sys.exit(0 if b > a else 1)' "$predecessor_version" "$overlay_version"
    cellar="$HOME/Cellar/extstream"
    launcher="$HOME/bin/extstream"
    rm -rf "$cellar" "$launcher"
    mkdir -p "$HOME/bin" "$cellar/$predecessor_version/bin" "$cellar/$predecessor_version/share/extstream" \
        "$cellar/$overlay_version/bin" "$cellar/$overlay_version/share/extstream"
    install -m 0755 "$HOME/extstream" "$cellar/$predecessor_version/bin/extstream"
    install -m 0644 "$HOME/companion.zip" "$cellar/$predecessor_version/share/extstream/companion.zip"
    install -m 0755 "$HOME/extstream-overlay" "$cellar/$overlay_version/bin/extstream"
    install -m 0644 "$HOME/companion-overlay.zip" "$cellar/$overlay_version/share/extstream/companion.zip"
    ln -s "$cellar/$predecessor_version/bin/extstream" "$launcher"
    # setup accepts the stable launcher only when it resolves to the running binary.
    scenario_cli() { env PATH="$HOME/bin:$PATH" "$@"; }
    # Exact tree for one executable and package: eight fixed regular files, config.js
    # rendered for that canonical executable, the given version, and a matching receipt.
    companion_expect_exact() {
        python3 -I - "$companion_dir" "$companion_state" "$1" "$2" "$3" <<'PY'
import hashlib, json, os, pathlib, re, stat, sys, zipfile
tree, state, executable, package, version = (pathlib.Path(arg) for arg in sys.argv[1:6])
version = str(version)
names = ["metadata.json", "extension.js", "prefs.js", "preferences-ui.js", "preferences-ui-composition.js", "preferences-ui-controls.js", "preferences-ui-lifecycle.js", "preferences-window-lifecycle.js", "preferences-refresh.js", "preferences-source-list.js", "preferences-source-flow.js", "preferences-source-review.js", "preferences-operation.js", "preferences-presentation.js", "preferences-overview.js", "preferences-add-view.js", "preferences-install-flow.js", "preferences-source-view.js", "client.js", "client-io.js", "client-flags.js", "client-process.js", "client-trust.js", "client-errors.js", "client-operations.js", "client-sources.js", "client-json.js", "client-views.js", "client-review.js", "poll.js", "config.js", "install-link.js", "install-link-app.js", "LICENSE"]
match = re.fullmatch(r"([0-9]+)\.([0-9]+)\.([0-9]+)", version)
assert match, version
numeric = int(match.group(1)) * 1000000 + int(match.group(2)) * 1000 + int(match.group(3))
canonical_exe = os.path.realpath(executable)
with zipfile.ZipFile(package) as archive:
    assert archive.namelist() == names, archive.namelist()
    members = {name: archive.read(name) for name in names}
assert sorted(os.listdir(tree)) == sorted(names), sorted(os.listdir(tree))
for name in names:
    path = tree / name
    st = os.lstat(path)
    assert stat.S_ISREG(st.st_mode) and st.st_nlink == 1, name
    assert stat.S_IMODE(st.st_mode) == 0o644, name
    expected = members[name]
    if name == "config.js":
        expected = ('// Rendered by extstream from the verified installation executable.\n'
                    'export const executablePath = ' + json.dumps(canonical_exe) + ';\n').encode()
    assert path.read_bytes() == expected, name
metadata = json.loads(members["metadata.json"])
assert metadata["uuid"] == "extstream@vyachean.github.io"
assert metadata["version-name"] == version and metadata["version"] == numeric
receipt = json.loads((state / "receipt.json").read_bytes())
assert receipt["format"] == "extstream-companion-receipt" and receipt["version"] == 1
assert os.path.realpath(receipt["destination"]) == os.path.realpath(tree)
build = receipt["tree"]["build"]
assert build["package_version"] == version and build["executable"] == canonical_exe, build
assert [member["name"] for member in build["members"]] == names
for member in build["members"]:
    data = (tree / member["name"]).read_bytes()
    assert member["len"] == len(data), member["name"]
    assert member["sha256"] == "sha256:" + hashlib.sha256(data).hexdigest(), member["name"]
print("exact companion tree verified:", version, canonical_exe)
PY
    }
    # Everything except the companion tree itself under the GNOME Shell data
    # directory (other extensions, pending and previous trees), the settings and the
    # registry. A refresh must leave all of it. Notification and scheduling
    # integration files are excluded because setup and unsetup own them.
    unrelated_observe() {
        python3 -I - "$XDG_DATA_HOME/gnome-shell" "$companion_dir" <<'PY'
import hashlib, os, sys
root, excluded = sys.argv[1], os.path.realpath(sys.argv[2])
def skipped(path):
    real = os.path.realpath(path)
    return real == excluded or real.startswith(excluded + os.sep)
for dirpath, dirnames, filenames in os.walk(root):
    if skipped(dirpath):
        dirnames[:] = []
        continue
    dirnames[:] = [name for name in dirnames if not skipped(os.path.join(dirpath, name))]
    for name in sorted(dirnames + filenames):
        path = os.path.join(dirpath, name)
        if skipped(path):
            continue
        rel = os.path.relpath(path, root)
        if os.path.islink(path):
            print(rel, "symlink", os.readlink(path))
        elif os.path.isdir(path):
            print(rel, "dir", oct(os.lstat(path).st_mode & 0o777))
        else:
            with open(path, "rb") as handle:
                print(rel, "file", oct(os.lstat(path).st_mode & 0o777), hashlib.sha256(handle.read()).hexdigest())
PY
        gsettings get org.gnome.shell enabled-extensions
        gsettings get org.gnome.shell disabled-extensions
        gsettings get org.gnome.shell disable-user-extensions
        sha256sum "$migration_registry"
    }
    # Every distinct-version refusal must leave the companion tree, its receipt, the
    # unrelated data, the settings, the registry and the scheduling files unchanged.
    distinct_observe() {
        unrelated_observe
        companion_scheduling_observe
        companion_snapshot "$companion_dir"
        companion_snapshot "$companion_state"
    }
    # Installed client: the real client module, imported from the installed config.js
    # and client.js by absolute URI in a bounded gjs process per phase. This is not
    # GTK preferences or Shell notification evidence.
    canonical_path() { python3 -I -c 'import os, sys; print(os.path.realpath(sys.argv[1]))' "$1"; }
    companion_client_driver() {
        python3 -I - "$HOME/gnome-companion-installed-client.js" "$HOME/companion-client-driver.js" "$companion_dir" <<'PY'
import os, pathlib, sys
template, output, canonical_dir = sys.argv[1:4]
replacements = {
    '__CANONICAL_CONFIG_URI__': 'file://' + os.path.realpath(os.path.join(canonical_dir, 'config.js')),
    '__CANONICAL_CLIENT_URI__': 'file://' + os.path.realpath(os.path.join(canonical_dir, 'client.js')),
}
text = pathlib.Path(template).read_text(encoding='utf-8')
for key, value in replacements.items():
    assert text.count(key) == 1, key
    text = text.replace(key, value)
assert not any(key in text for key in replacements)
pathlib.Path(output).write_text(text, encoding='utf-8')
PY
        chmod 0644 "$HOME/companion-client-driver.js"
    }
    companion_client_read() {
        /usr/bin/timeout --kill-after=2s 60s /usr/bin/gjs -m "$HOME/companion-client-driver.js" "$1" "$2"
    }
    # Stage diagnostics: name each D2 step before it runs, and on failure print a
    # bounded tail of the captured output (no xtrace, no secrets in these logs).
    d2_stage() { echo "D2 stage: $*"; }
    d2_dump() {
        local file
        for file in "$@"; do
            echo "--- $(basename "$file") (last 4000 bytes) ---"
            if test -f "$file"; then tail -c 4000 "$file"; echo; else echo "(missing)"; fi
            echo "--- end $(basename "$file") ---"
        done
    }
    # d2_run LABEL LOG COMMAND...: capture stdout and stderr, dump them on failure.
    d2_run() {
        local label="$1" log="$2"
        shift 2
        d2_stage "$label"
        if ! "$@" > "$log" 2>&1; then
            d2_dump "$log"
            echo "D2 stage failed: $label"
            return 1
        fi
    }
    # d2_grep LOG GREP_ARGS...: a failing expectation prints the log it checked.
    d2_grep() {
        local log="$1"
        shift
        if ! grep "$@" "$log"; then
            d2_dump "$log"
            echo "D2 expectation failed: grep $* in $(basename "$log")"
            return 1
        fi
    }
    # d2_client LABEL OUT ERR PHASE EXE: a successful installed-client read.
    d2_client() {
        local label="$1" out="$2" err="$3" phase="$4" exe="$5"
        d2_stage "$label"
        if ! companion_client_read "$phase" "$exe" > "$out" 2> "$err"; then
            d2_dump "$err" "$out"
            echo "D2 stage failed: $label"
            return 1
        fi
    }
    # The installed client's sources and pending views must equal the real CLI's rows.
    # Arguments: client-json cli-sources-json cli-pending-json client-stderr. On any
    # failure (empty, non-JSON, wrong shape or unequal rows) every input is named with
    # its byte size and a bounded repr of its first bytes, and the client's stderr too.
    client_view_matches_cli() {
        python3 -I - "$1" "$2" "$3" "$4" <<'PY'
import json, pathlib, sys
LIMIT = 2000
paths, stderr_path = sys.argv[1:4], sys.argv[4]
def show(path):
    data = pathlib.Path(path).read_bytes()
    print(f"--- {pathlib.Path(path).name}: {len(data)} bytes ---", file=sys.stderr)
    print(repr(data[:LIMIT]), file=sys.stderr)
    if len(data) > LIMIT:
        print(f"... {len(data) - LIMIT} more bytes not shown", file=sys.stderr)
    print("--- end ---", file=sys.stderr)
def fail(message):
    for path in paths:
        show(path)
    show(stderr_path)
    print("installed client view check failed:", message, file=sys.stderr)
    sys.exit(1)
try:
    client, sources, pending = (json.loads(pathlib.Path(path).read_text(encoding='utf-8')) for path in paths)
except (OSError, ValueError) as error:
    fail(f"an input is not exactly one JSON document: {error}")
try:
    client_sources, client_pending = client["sources"], client["pending"]
    cli_sources, cli_pending = sources["sources"], pending["pending"]
except (KeyError, TypeError) as error:
    fail(f"an input lacks its sources or pending rows: {error!r}")
if client_sources != cli_sources:
    fail("installed client sources differ from the CLI")
if client_pending != cli_pending:
    fail("installed client pending differs from the CLI")
print("installed client view matches the CLI:", len(client_sources), "sources,", len(client_pending), "pending")
PY
    }
    systemctl --user disable --now extstream-check.timer || true
    systemctl --user stop extstream-check.service || true
    # Clean integration. Setup refuses a different launcher's recognized scheduling, and
    # the packaged phase above bound it to the ordinary $HOME/extstream. Remove exactly
    # the recognized companion and scheduling through that ordinary CLI while its
    # executable still exists. Unrelated state must stay unchanged.
    # D2-owned comment-only drop-in. The migration fixture above removed its own
    # drop-in, so seed a fresh one and pin its checksum for every later D2 phase.
    # Source never inspects drop-ins, so only preservation is asserted here.
    d2_dropin="$migration_units/extstream-check.service.d/d2-owned.conf"
    mkdir -p "$migration_units/extstream-check.service.d"
    printf '# D2-owned fixture drop-in\n' > "$d2_dropin"
    sha256sum "$d2_dropin" > "$HOME/native-d2-dropin.sha256"
    d2_dropin_check() { d2_stage "drop-in preserved after $1"; sha256sum -c "$HOME/native-d2-dropin.sha256"; }
    d2_stage clean-integration-unsetup
    unrelated_clean=$(unrelated_observe)
    d2_run clean-unsetup "$HOME/native-distinct-clean-unsetup.log" "$HOME/extstream" unsetup
    d2_grep "$HOME/native-distinct-clean-unsetup.log" -F 'Companion removed from'
    d2_grep "$HOME/native-distinct-clean-unsetup.log" -F 'Scheduling integration removed'
    test ! -e "$companion_dir"
    test ! -e "$companion_state/receipt.json"
    test ! -e "$migration_units/extstream-check.service"
    test ! -e "$migration_units/extstream-check.timer"
    test "$(unrelated_observe)" = "$unrelated_clean"
    d2_dropin_check clean-unsetup
    # 1. Predecessor: the candidate CLI at its canonical keg path installs the recognized
    # companion and scheduling under the stable launcher from the clean integration.
    d2_run predecessor-install "$HOME/native-distinct-predecessor.log" scenario_cli "$launcher" setup
    d2_grep "$HOME/native-distinct-predecessor.log" -F 'Companion installed at'
    companion_expect_exact "$cellar/$predecessor_version/bin/extstream" "$cellar/$predecessor_version/share/extstream/companion.zip" "$predecessor_version"
    test "$(unrelated_observe)" = "$unrelated_clean"
    d2_dropin_check predecessor-install
    systemctl --user cat extstream-check.service > "$HOME/native-distinct-unit.txt"
    grep -F "$launcher" "$HOME/native-distinct-unit.txt"
    # Installed client before cleanup: the predecessor config names the keg about to be removed.
    companion_client_driver
    predecessor_exe=$(canonical_path "$cellar/$predecessor_version/bin/extstream")
    d2_client client-before-read "$HOME/native-distinct-client-before.json" "$HOME/native-distinct-client-before.err" before "$predecessor_exe"
    d2_stage cli-views-before
    scenario_cli "$launcher" sources --json > "$HOME/native-distinct-cli-sources-before.json"
    scenario_cli "$launcher" pending --json > "$HOME/native-distinct-cli-pending-before.json"
    d2_stage client-view-before
    client_view_matches_cli "$HOME/native-distinct-client-before.json" "$HOME/native-distinct-cli-sources-before.json" "$HOME/native-distinct-cli-pending-before.json" "$HOME/native-distinct-client-before.err"
    systemctl --user disable --now extstream-check.timer
    systemctl --user stop extstream-check.service
    # 2. Upgrade: relink the launcher to the new keg, then remove the old keg explicitly.
    ln -sfn "$cellar/$overlay_version/bin/extstream" "$launcher"
    rm -rf "$cellar/$predecessor_version"
    test ! -e "$cellar/$predecessor_version/bin/extstream"
    # Installed client after removal: the stale config must refuse by itself, with no
    # fallback to the launcher or PATH. Setup is run again below; nothing else changes.
    # The stale driver prints its refusal on stdout and exits 0; failure to print the
    # expected marker dumps both captured streams.
    d2_stale_expect() {
        d2_grep "$1" -F 'missing or inaccessible' \
            && d2_grep "$1" -F 'refresh-companion' \
            && d2_grep "$1" -F 'sign out and back in normally' \
            && ! grep -Fq 'setup again' "$1" \
            || { d2_dump "$2"; return 1; }
    }
    d2_client client-stale-read "$HOME/native-distinct-client-stale.log" "$HOME/native-distinct-client-stale.err" stale "$predecessor_exe"
    cat "$HOME/native-distinct-client-stale.log"
    d2_stale_expect "$HOME/native-distinct-client-stale.log" "$HOME/native-distinct-client-stale.err"
    # The installed companion still names the removed keg: its client refuses that path.
    grep -F "$cellar/$predecessor_version/bin/extstream" "$companion_dir/config.js"
    # 3. Refusals with the new executable must change nothing (tree, settings, schedule).
    distinct_refuses() {
        local label="$1" pattern="$2" log="$HOME/native-distinct-$1.log"
        d2_stage "refusal-$label"
        if scenario_cli "$launcher" setup > "$log" 2>&1; then
            echo "Unexpected distinct-version setup with $label"
            exit 1
        fi
        if ! grep -E -- "$pattern" "$log"; then
            d2_dump "$log"
            echo "D2 expectation failed: refusal-$label pattern $pattern"
            return 1
        fi
    }
    before=$(distinct_observe)
    mv "$cellar/$overlay_version/share/extstream/companion.zip" "$HOME/distinct-companion.aside"
    distinct_refuses missing-package 'missing or inaccessible'
    test "$(distinct_observe)" = "$before"
    mv "$HOME/distinct-companion.aside" "$cellar/$overlay_version/share/extstream/companion.zip"
    install -m 0644 "$HOME/companion.zip" "$cellar/$overlay_version/share/extstream/companion.zip"
    distinct_refuses mismatched-package "does not match Extstream $overlay_version"
    test "$(distinct_observe)" = "$before"
    install -m 0644 "$HOME/companion-overlay.zip" "$cellar/$overlay_version/share/extstream/companion.zip"
    install -m 0644 "$companion_dir/extension.js" "$HOME/distinct-extension.good"
    printf '\n// fixture tamper\n' >> "$companion_dir/extension.js"
    before=$(distinct_observe)
    distinct_refuses tampered-tree 'does not match its companion receipt'
    test "$(distinct_observe)" = "$before"
    install -m 0644 "$HOME/distinct-extension.good" "$companion_dir/extension.js"
    # Unrecognized predecessor tree: the installed tree with its receipt withheld is
    # refused, never adopted or overwritten. The receipt is restored byte for byte.
    pre_receipt=$(distinct_observe)
    cp -p "$companion_state/receipt.json" "$HOME/distinct-receipt.good"
    mv "$companion_state/receipt.json" "$HOME/distinct-receipt.aside"
    before=$(distinct_observe)
    distinct_refuses no-receipt 'no companion receipt recognizes it'
    test "$(distinct_observe)" = "$before"
    mv "$HOME/distinct-receipt.aside" "$companion_state/receipt.json"
    cmp "$HOME/distinct-receipt.good" "$companion_state/receipt.json"
    test "$(distinct_observe)" = "$pre_receipt"
    d2_dropin_check refusals
    # 4. Explicit refresh from the current version: exact tree, receipt and launcher path.
    unrelated_before=$(unrelated_observe)
    d2_run upgrade-refresh "$HOME/native-distinct-refresh.log" scenario_cli "$launcher" setup
    d2_grep "$HOME/native-distinct-refresh.log" -F 'Companion refreshed at'
    companion_expect_exact "$cellar/$overlay_version/bin/extstream" "$cellar/$overlay_version/share/extstream/companion.zip" "$overlay_version"
    if grep -F "$cellar/$predecessor_version/bin/extstream" "$companion_dir/config.js" > /dev/null; then
        echo "Refreshed companion still names the removed predecessor keg"
        exit 1
    fi
    test "$(unrelated_observe)" = "$unrelated_before"
    d2_dropin_check refresh
    test "$(systemctl --user is-enabled extstream-check.timer)" = enabled
    systemctl --user cat extstream-check.service > "$HOME/native-distinct-unit.txt"
    grep -F "$launcher" "$HOME/native-distinct-unit.txt"
    # Installed client after refresh: the refreshed config names the new keg, and the
    # same real client reads through it. Its views must equal the real CLI's rows.
    companion_client_driver
    overlay_exe=$(canonical_path "$cellar/$overlay_version/bin/extstream")
    d2_client client-fresh-read "$HOME/native-distinct-client-fresh.json" "$HOME/native-distinct-client-fresh.err" fresh "$overlay_exe"
    d2_stage cli-views-fresh
    scenario_cli "$launcher" sources --json > "$HOME/native-distinct-cli-sources-fresh.json"
    scenario_cli "$launcher" pending --json > "$HOME/native-distinct-cli-pending-fresh.json"
    d2_stage client-view-fresh
    client_view_matches_cli "$HOME/native-distinct-client-fresh.json" "$HOME/native-distinct-cli-sources-fresh.json" "$HOME/native-distinct-cli-pending-fresh.json" "$HOME/native-distinct-client-fresh.err"
    # Repeated setup on the new tree is idempotent.
    before=$(companion_tree_observe)
    scenario_cli "$launcher" setup > "$HOME/native-distinct-repeat.log" 2>&1
    grep -F 'Companion already current' "$HOME/native-distinct-repeat.log"
    test "$(companion_tree_observe)" = "$before"
    d2_dropin_check repeat
    # 5. Safe unsetup through the same launcher, then restore the canonical candidate.
    systemctl --user stop extstream-check.service
    scenario_cli "$launcher" unsetup > "$HOME/native-distinct-unsetup.log" 2>&1
    grep -F 'Companion removed from' "$HOME/native-distinct-unsetup.log"
    grep -F 'Scheduling integration removed' "$HOME/native-distinct-unsetup.log"
    test ! -e "$companion_dir"
    test ! -e "$companion_state/receipt.json"
    test ! -e "$migration_units/extstream-check.service"
    test ! -e "$migration_units/extstream-check.timer"
    test "$(unrelated_observe)" = "$unrelated_before"
    d2_dropin_check final-unsetup
    # Baseline cleanup: remove only the D2 fixture's drop-in and the directory this
    # phase created (rmdir refuses anything else), before ordinary restoration.
    rm "$d2_dropin"
    rmdir "$migration_units/extstream-check.service.d"
    rm -rf "$cellar" "$launcher"
    "$HOME/extstream" setup > "$HOME/native-distinct-restored.log" 2>&1
    grep -F 'Companion installed at' "$HOME/native-distinct-restored.log"
    companion_expect_packaged
    systemctl --user disable --now extstream-check.timer
    systemctl --user stop extstream-check.service
    echo "Distinct-version Cellar refresh ($predecessor_version to $overlay_version) refreshed the exact tree, refused stale, mismatched and tampered inputs, and unsetup preserved state"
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
