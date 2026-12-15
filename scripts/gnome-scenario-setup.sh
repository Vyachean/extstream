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
