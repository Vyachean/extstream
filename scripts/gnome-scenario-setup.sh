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
    # Exact packaged tree: the seven fixed regular files only, the rendered config for
    # this executable, the version from Cargo, and a receipt that names every member.
    companion_expect_packaged() {
        python3 -I - "$companion_dir" "$companion_state" "$HOME/extstream" "$HOME/companion.zip" /var/tmp/extstream-ci/Cargo.toml <<'PY'
import hashlib, json, os, pathlib, re, stat, sys, zipfile
tree, state, executable, package, manifest = (pathlib.Path(arg) for arg in sys.argv[1:6])
names = ["metadata.json", "extension.js", "prefs.js", "client.js", "poll.js", "config.js", "LICENSE"]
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
