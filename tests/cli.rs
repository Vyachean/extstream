use std::process::Command;

#[test]
fn install_link_cli_rejects_malformed_and_extra_arguments_before_side_effects() {
    let root = std::env::temp_dir().join(format!("extstream-link-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    for args in [
        vec!["open-install-link", "extstream://install/github/a/repo?x"],
        vec![
            "open-install-link",
            "extstream://install/github/a/repo",
            "--help",
        ],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_extstream"))
            .args(args)
            .env("HOME", &root)
            .env("XDG_CONFIG_HOME", root.join("config"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_STATE_HOME", root.join("state"))
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(!root.exists(), "refused link must not create user state");
    }
}

#[test]
fn refresh_companion_dispatch_is_refresh_only_and_requires_supported_graphical_session() {
    let root =
        std::env::temp_dir().join(format!("extstream-refresh-dispatch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let output = Command::new(env!("CARGO_BIN_EXE_extstream"))
        .arg("refresh-companion")
        .env("HOME", &root)
        .env("XDG_CONFIG_HOME", root.join("config"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_STATE_HOME", root.join("state"))
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(!output.stderr.is_empty());
    assert!(
        !root.exists(),
        "a refused refresh-only command must be read-only"
    );
}

#[test]
fn source_action_refusals_do_not_create_registry_or_emit_stdout() {
    use std::io::Write;
    use std::process::Stdio;

    let root = std::env::temp_dir().join(format!(
        "extstream-source-action-refusal-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    let valid = serde_json::json!({
        "format":"extstream-companion-source-action-preview", "version":1,
        "uuid":"sample@example.org", "action":"notify",
        "repository_url":"https://github.com/example/project", "repository_id":"41", "owner_id":"42",
        "release_tag":"v1", "release_id":"43", "asset_id":"44",
        "digest":format!("sha256:{}", "a".repeat(64)), "current_mode":"notify",
        "verified_baseline":false, "pending":false, "has_previous":false,
        "restrictions":[], "warning":"", "state_binding":format!("sha256:{}", "b".repeat(64))
    });
    let cases = [
        ("sample@example.org", "notify", b"{".to_vec()),
        (
            "other@example.org",
            "notify",
            serde_json::to_vec(&valid).unwrap(),
        ),
        (
            "sample@example.org",
            "auto",
            serde_json::to_vec(&valid).unwrap(),
        ),
        ("sample@example.org", "notify", vec![b'x'; 256 * 1024 + 1]),
    ];
    for (uuid, action, input) in cases {
        let mut child = Command::new(env!("CARGO_BIN_EXE_extstream"))
            .args(["source-action", uuid, action, "--apply-json"])
            .env("XDG_STATE_HOME", &root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _ = child.stdin.take().unwrap().write_all(&input);
        let output = child.wait_with_output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
        assert!(!root.exists());
    }
}

#[test]
fn source_action_cli_applies_notify_and_remove_without_touching_extension_files() {
    use extstream::state::{Registry, Source};
    use std::io::Write;
    use std::os::unix::fs::DirBuilderExt;
    use std::process::Stdio;

    let root = std::path::PathBuf::from(std::env::var_os("HOME").unwrap()).join(format!(
        "extstream-source-action-success-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&root)
        .unwrap();
    let state = root.join("state");
    let source: Source = serde_json::from_value(serde_json::json!({
        "uuid":"sample@example.org",
        "repository":{"repository_id":41,"owner_id":42,"url":"https://github.com/example/project"},
        "asset_name":"sample.zip", "release_tag":"v1",
        "accepted_asset":{"release_id":43,"asset_id":44,"digest":format!("sha256:{}", "a".repeat(64))}
    })).unwrap();
    Registry::new(state.join("extstream"))
        .unwrap()
        .add(source)
        .unwrap();
    let data = root.join("data");
    let sentinel = data.join("gnome-shell/extensions/sample@example.org/extension.js");
    std::fs::create_dir_all(sentinel.parent().unwrap()).unwrap();
    std::fs::write(&sentinel, b"sentinel").unwrap();
    let run = |action: &str, preview: Option<&[u8]>| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_extstream"));
        command
            .args([
                "source-action",
                "sample@example.org",
                action,
                if preview.is_some() {
                    "--apply-json"
                } else {
                    "--preview-json"
                },
            ])
            .env("XDG_STATE_HOME", &state)
            .env("XDG_DATA_HOME", &data)
            .env("XDG_DATA_DIRS", root.join("system-data"));
        if preview.is_some() {
            command.stdin(Stdio::piped());
        }
        let mut child = command
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        if let Some(input) = preview {
            child.stdin.take().unwrap().write_all(input).unwrap();
        }
        child.wait_with_output().unwrap()
    };
    let preview = run("notify", None);
    assert!(preview.status.success(), "{preview:?}");
    let notified = run("notify", Some(&preview.stdout));
    assert!(notified.status.success(), "{notified:?}");
    let removal = run("remove", None);
    assert!(removal.status.success(), "{removal:?}");
    let removed = run("remove", Some(&removal.stdout));
    assert!(removed.status.success(), "{removed:?}");
    assert_eq!(std::fs::read(&sentinel).unwrap(), b"sentinel");
    assert!(
        Registry::new(state.join("extstream"))
            .unwrap()
            .list()
            .unwrap()
            .is_empty()
    );
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn apply_json_cli_rejects_bad_input_and_mode_before_any_state_change() {
    use std::io::Write;
    use std::process::Stdio;

    let state = std::env::temp_dir().join(format!("extstream-apply-json-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    for (mode, input) in [
        ("notify", b"".to_vec()),
        ("notify", b"{} trailing".to_vec()),
        ("other", b"{}".to_vec()),
        ("notify", vec![b'x'; 256 * 1024 + 1]),
    ] {
        let mut child = Command::new(env!("CARGO_BIN_EXE_extstream"))
            .args([
                "install",
                "https://github.com/example/project",
                "--apply-json",
                mode,
            ])
            .env("XDG_STATE_HOME", &state)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let _ = child.stdin.take().unwrap().write_all(&input);
        let output = child.wait_with_output().unwrap();
        assert!(!output.status.success());
        assert!(output.stdout.is_empty());
    }
    assert!(!state.exists());
}

#[test]
fn apply_json_cli_rejects_reviewed_url_mismatch_without_state_change() {
    use std::io::Write;
    use std::process::Stdio;

    let state =
        std::env::temp_dir().join(format!("extstream-apply-mismatch-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    let reviewed = serde_json::json!({
        "format": "extstream-companion-install-preview",
        "version": 1,
        "repository_url": "https://github.com/example/project",
        "repository_id": "41",
        "owner_id": "42",
        "uuid": "sample@example.org",
        "display_name": "Sample",
        "release_tag": "v1",
        "release_id": "43",
        "asset_name": "sample.zip",
        "asset_id": "44",
        "digest": format!("sha256:{}", "a".repeat(64)),
        "gnome_major": 51,
        "registered_only": false,
        "existing_mode": null,
        "available_modes": ["notify", "auto"]
    });
    let mut child = Command::new(env!("CARGO_BIN_EXE_extstream"))
        .args([
            "install",
            "https://github.com/example/other",
            "--apply-json",
            "notify",
        ])
        .env("XDG_STATE_HOME", &state)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(&serde_json::to_vec(&reviewed).unwrap())
        .unwrap();
    let output = child.wait_with_output().unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(!state.exists());
}

#[test]
fn inspect_source_normalizes_url_without_network() {
    let result = Command::new(env!("CARGO_BIN_EXE_extstream"))
        .args(["inspect-source", "https://github.com/Example/Repo"])
        .output()
        .unwrap();
    assert!(result.status.success());
    assert_eq!(result.stdout, b"https://github.com/example/repo\n");
}

#[test]
fn inspect_source_rejects_untrusted_origin() {
    let result = Command::new(env!("CARGO_BIN_EXE_extstream"))
        .args(["inspect-source", "https://example.com/a/b"])
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(2));
    assert!(result.stdout.is_empty());
}

#[test]
fn preview_json_rejects_malformed_url_without_stdout() {
    let output = Command::new(env!("CARGO_BIN_EXE_extstream"))
        .args(["install", "https://example.com/a/b", "--preview-json"])
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
}

#[test]
fn preview_json_unsupported_session_does_not_create_registry() {
    let state = std::env::temp_dir().join(format!("extstream-preview-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&state);
    let output = Command::new(env!("CARGO_BIN_EXE_extstream"))
        .args([
            "install",
            "https://github.com/example/project",
            "--preview-json",
        ])
        .env("XDG_STATE_HOME", &state)
        .env_remove("DBUS_SESSION_BUS_ADDRESS")
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert!(!state.exists());
}

#[test]
fn preview_json_malformed_registry_fails_without_changing_state() {
    let state = std::env::temp_dir().join(format!(
        "extstream-preview-malformed-{}",
        std::process::id()
    ));
    let registry = state.join("extstream");
    let _ = std::fs::remove_dir_all(&state);
    use std::os::unix::fs::DirBuilderExt;
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&state)
        .unwrap();
    std::fs::DirBuilder::new()
        .mode(0o700)
        .create(&registry)
        .unwrap();
    let contents = b"{ invalid state";
    std::fs::write(registry.join("state.json"), contents).unwrap();
    std::fs::set_permissions(
        registry.join("state.json"),
        std::os::unix::fs::PermissionsExt::from_mode(0o600),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_extstream"))
        .args([
            "install",
            "https://github.com/example/project",
            "--preview-json",
        ])
        .env("XDG_STATE_HOME", &state)
        .output()
        .unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    assert_eq!(
        std::fs::read(registry.join("state.json")).unwrap(),
        contents
    );
    std::fs::remove_dir_all(state).unwrap();
}

#[test]
fn help_groups_common_workflows_and_retains_public_syntax() {
    let output = Command::new(env!("CARGO_BIN_EXE_extstream"))
        .arg("--help-all")
        .output()
        .unwrap();
    assert!(output.status.success());
    let help = String::from_utf8(output.stdout).unwrap();
    let install = help.find("Install and manage extensions:").unwrap();
    let updates = help.find("Check and update:").unwrap();
    let diagnostics = help.find("Diagnostics and recovery:").unwrap();
    let advanced = help
        .find("Advanced verification and portable state:")
        .unwrap();
    assert!(install < updates && updates < diagnostics && diagnostics < advanced);
    for syntax in [
        "extstream install <GITHUB_URL>",
        "extstream install <UUID>",
        "extstream update [UUID] [--dry-run]",
        "extstream update --from UUID",
        "--wait-for-quota",
        "extstream recover [--dry-run | --abort]",
        "resume/abort: offline local tty only",
        "recover --dry-run is a read-only preview",
        "other manual deliveries, including adopted or mismatched baselines and interrupted delivery, require confirmation",
        "extstream verify-release <GITHUB_URL>",
        "extstream import <JSON> [GNOME_MAJOR] [--uuid UUID]",
        "normal local offline tty",
        "Extstream never activates extensions",
    ] {
        assert!(help.contains(syntax), "missing {syntax:?}");
    }
}

#[test]
fn opted_in_check_continuation_still_validates_before_opening_state() {
    let output = Command::new(env!("CARGO_BIN_EXE_extstream"))
        .args(["check", "--from", "invalid", "--wait-for-quota"])
        .env("XDG_STATE_HOME", "/dev/null")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("Invalid check continuation UUID"));
}

#[test]
fn bare_and_short_help_show_everyday_workflows_and_find_full_help() {
    for args in [&[][..], &["--help"][..]] {
        let output = Command::new(env!("CARGO_BIN_EXE_extstream"))
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success());
        let help = String::from_utf8(output.stdout).unwrap();
        assert!(help.contains("Everyday workflows:"));
        assert!(help.contains("extstream install <GITHUB_URL | UUID> [--dry-run]"));
        assert!(help.contains("UUID must be registered"));
        assert!(help.contains("extstream list [--details]"));
        assert!(help.contains("extstream --help-all"));
        assert!(!help.contains("verify-release"));
    }
}

#[test]
fn update_from_continuation_reaches_the_real_cli_dispatch() {
    let output = Command::new(env!("CARGO_BIN_EXE_extstream"))
        .args(["update", "--from", "invalid"])
        // Invalid syntax must win over even an unusable state directory.
        .env("XDG_STATE_HOME", "/dev/null")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("Invalid update continuation UUID"));
}

#[test]
fn compact_list_shows_registered_source_and_accepted_release_without_writing() {
    use extstream::state::Registry;
    use std::fs;
    use std::os::unix::fs::DirBuilderExt;
    use std::path::PathBuf;

    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let root = home.join(format!(".extstream-list-test-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let source: extstream::state::Source = serde_json::from_value(serde_json::json!({
        "uuid": "sample@example.org",
        "repository": {
            "repository_id": 1,
            "owner_id": 2,
            "url": "https://github.com/example/sample"
        },
        "asset_name": "sample.zip",
        "release_tag": "v1.2",
        "accepted_asset": {
            "release_id": 3,
            "asset_id": 4,
            "digest": format!("sha256:{}", "00".repeat(32))
        }
    }))
    .unwrap();
    let state = root.join("state");
    Registry::new(state.join("extstream"))
        .unwrap()
        .add(source)
        .unwrap();
    let registry_file = state.join("extstream/state.json");
    let before = fs::read(&registry_file).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_extstream"))
        .arg("list")
        .env("XDG_STATE_HOME", &state)
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_DATA_DIRS", root.join("system-data"))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("https://github.com/example/sample"));
    assert!(text.contains("Accepted release: \"v1.2\""));
    assert!(
        text.contains(
            "Observed local files: unknown; inspect extstream doctor sample@example.org."
        )
    );
    assert!(text.contains(
        "Recorded installation: none; source pin and provenance remain registered only."
    ));
    assert_eq!(fs::read(registry_file).unwrap(), before);
}

#[test]
fn companion_json_dispatch_is_one_document_read_only_and_fails_without_partial_json() {
    use std::fs;
    use std::os::unix::fs::DirBuilderExt;
    use std::path::PathBuf;

    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let root = home.join(format!(".extstream-companion-test-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let data = root.join("data");
    let state = root.join("state");
    fs::create_dir(&data).unwrap();
    fs::create_dir(root.join("system")).unwrap();
    for base in [&data, &root.join("system")] {
        fs::create_dir_all(base.join("gnome-shell/extensions")).unwrap();
        fs::create_dir_all(base.join("gnome-shell/extension-updates")).unwrap();
    }
    let command = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_extstream"))
            .args(args)
            .env("XDG_STATE_HOME", &state)
            .env("XDG_DATA_HOME", &data)
            .env("XDG_DATA_DIRS", root.join("system"))
            .output()
            .unwrap()
    };

    for (args, format, field) in [
        (
            &["sources", "--json"][..],
            "extstream-companion-sources",
            "sources",
        ),
        (
            &["pending", "--json"][..],
            "extstream-companion-pending",
            "pending",
        ),
    ] {
        let output = command(args);
        assert!(output.status.success(), "{output:?}");
        assert!(output.stderr.is_empty());
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(value["format"], format);
        assert_eq!(value["version"], 1);
        assert_eq!(value[field], serde_json::json!([]));
        assert_eq!(
            output.stdout.iter().filter(|&&byte| byte == b'\n').count(),
            1
        );
    }
    assert!(!state.exists(), "read-only JSON created state directory");

    let source: extstream::state::Source = serde_json::from_value(serde_json::json!({
        "uuid": "source@example.org",
        "repository": {"repository_id": 1, "owner_id": 2, "url": "https://github.com/example/source"},
        "asset_name": "source.zip",
        "release_tag": "opaque-v1",
        "accepted_asset": {"release_id": 3, "asset_id": 4, "digest": format!("sha256:{}", "00".repeat(32))}
    }))
    .unwrap();
    extstream::state::Registry::new(state.join("extstream"))
        .unwrap()
        .add(source)
        .unwrap();
    let before = fs::read(state.join("extstream/state.json")).unwrap();
    let output = command(&["sources", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["sources"][0]["uuid"], "source@example.org");
    assert_eq!(
        value["sources"][0]["url"],
        "https://github.com/example/source"
    );
    assert_eq!(value["sources"][0]["mode"], "notify");
    assert_eq!(
        value["sources"][0]["installed_version"],
        serde_json::Value::Null
    );
    assert_eq!(
        value["sources"][0]["available_version"],
        serde_json::Value::Null
    );
    assert_eq!(value["sources"][0]["state"], "registered");
    assert_eq!(
        fs::read(state.join("extstream/state.json")).unwrap(),
        before
    );

    // An unrecorded user pending tree is a conflict, never a registered or
    // pending success. Both real CLI entry points fail closed and preserve it.
    let pending = data.join("gnome-shell/extension-updates/source@example.org");
    fs::create_dir(&pending).unwrap();
    fs::write(pending.join("external-marker"), b"leave intact").unwrap();
    for args in [&["sources", "--json"][..], &["pending", "--json"][..]] {
        for _ in 0..2 {
            let output = command(args);
            assert_eq!(output.status.code(), Some(1));
            assert!(output.stdout.is_empty(), "unsafe state emitted JSON");
        }
    }
    assert_eq!(
        fs::read(pending.join("external-marker")).unwrap(),
        b"leave intact"
    );
    fs::remove_dir_all(&pending).unwrap();

    fs::write(state.join("extstream/state.json"), b"not-json").unwrap();
    for args in [&["sources", "--json"][..], &["pending", "--json"][..]] {
        let output = command(args);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty(), "failure emitted partial JSON");
        assert!(!output.stderr.is_empty());
    }
}

#[test]
fn companion_pending_and_applied_views_track_exact_native_delivery() {
    use extstream::gnome::ExtensionPaths;
    use extstream::prepare::{fingerprint_delivery, fingerprint_installed};
    use extstream::source::{AssetIdentity, RepositoryIdentity, Sha256Digest};
    use extstream::state::{InstalledIdentity, PendingDelivery, Source};
    use std::fs;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use std::path::PathBuf;

    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let root = home.join(format!(
        ".extstream-companion-delivery-{}",
        std::process::id()
    ));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let data = root.join("data");
    let system = root.join("system");
    fs::create_dir(&data).unwrap();
    fs::create_dir(&system).unwrap();
    let state = root.join("state");
    let uuid: extstream::source::ExtensionUuid =
        format!("fixture-{}@example.org", std::process::id())
            .parse()
            .unwrap();
    let paths = ExtensionPaths {
        user: data.join("gnome-shell/extensions").join(uuid.as_str()),
        system: vec![system.join("gnome-shell/extensions").join(uuid.as_str())],
        pending: vec![
            data.join("gnome-shell/extension-updates")
                .join(uuid.as_str()),
            system
                .join("gnome-shell/extension-updates")
                .join(uuid.as_str()),
        ],
    };
    let command = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_extstream"))
            .args(args)
            .env("HOME", &root)
            .env("XDG_STATE_HOME", &state)
            .env("XDG_DATA_HOME", &data)
            .env("XDG_DATA_DIRS", &system)
            .output()
            .unwrap()
    };
    let layout = paths.bookkeeping_layout(&uuid).unwrap();
    struct TreeCleanup(PathBuf, PathBuf);
    impl Drop for TreeCleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
            let _ = fs::remove_dir_all(&self.1);
        }
    }
    let _tree_cleanup = TreeCleanup(
        layout.destination.clone(),
        layout.pending_path(&uuid).unwrap(),
    );
    let tree = |version: u32| {
        let path = layout.destination.clone();
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("metadata.json"), format!(r#"{{"uuid":"{uuid}","name":"Fixture","description":"Local test","shell-version":["51"],"version":{version}}}"#)).unwrap();
        fs::write(path.join("extension.js"), format!("// fixture {version}\n")).unwrap();
        path
    };
    let old_path = tree(1);
    let old_asset = AssetIdentity {
        release_id: 1u64.try_into().unwrap(),
        asset_id: 2u64.try_into().unwrap(),
        digest: Sha256Digest::from_bytes([1; 32]),
    };
    let before = Source {
        uuid: uuid.clone(),
        repository: RepositoryIdentity {
            repository_id: 3u64.try_into().unwrap(),
            owner_id: 4u64.try_into().unwrap(),
            url: "https://github.com/example/fixture".parse().unwrap(),
        },
        asset_name: "fixture.zip".into(),
        release_tag: "v1".into(),
        accepted_asset: old_asset,
        installed: Some(InstalledIdentity {
            path: old_path.clone(),
            fingerprint: Sha256Digest::from_bytes(fingerprint_installed(&old_path).unwrap()),
            asset: Some(old_asset),
        }),
        previous: None,
    };
    let mut target = before.clone();
    target.release_tag = "v2".into();
    target.accepted_asset = AssetIdentity {
        release_id: 5u64.try_into().unwrap(),
        asset_id: 6u64.try_into().unwrap(),
        digest: Sha256Digest::from_bytes([2; 32]),
    };
    let candidate = layout.staging(&uuid).join("candidate");
    fs::create_dir_all(&candidate).unwrap();
    fs::write(candidate.join("metadata.json"), format!(r#"{{"uuid":"{uuid}","name":"Fixture","description":"Local test","shell-version":["51"],"version":2}}"#)).unwrap();
    fs::write(candidate.join("extension.js"), b"// fixture 2\n").unwrap();
    let record = PendingDelivery {
        before: before.clone(),
        target: target.clone(),
        candidate: Sha256Digest::from_bytes(fingerprint_installed(&candidate).unwrap()),
        delivered: Sha256Digest::from_bytes(fingerprint_delivery(&candidate).unwrap()),
    };
    let registry_dir = state.join("extstream");
    fs::create_dir_all(&registry_dir).unwrap();
    fs::set_permissions(&registry_dir, fs::Permissions::from_mode(0o700)).unwrap();
    let registry_file = registry_dir.join("state.json");
    let write_registry = |source: &Source, deliveries: &[PendingDelivery]| {
        fs::write(&registry_file, serde_json::to_vec(&serde_json::json!({"version":1,"sources":[source],"deliveries":deliveries,"automatic":[]})).unwrap()).unwrap();
        fs::set_permissions(&registry_file, fs::Permissions::from_mode(0o600)).unwrap();
    };
    let read_views = || {
        let sources = command(&["sources", "--json"]);
        let pending = command(&["pending", "--json"]);
        assert!(sources.status.success(), "{sources:?}");
        assert!(pending.status.success(), "{pending:?}");
        (
            serde_json::from_slice::<serde_json::Value>(&sources.stdout).unwrap(),
            serde_json::from_slice::<serde_json::Value>(&pending.stdout).unwrap(),
        )
    };
    write_registry(&before, std::slice::from_ref(&record));
    let record_bytes = fs::read(&registry_file).unwrap();
    let pending_path = layout.pending_path(&uuid).unwrap();
    fs::create_dir_all(pending_path.parent().unwrap()).unwrap();
    fs::rename(&candidate, &pending_path).unwrap();
    let (sources, pending) = read_views();
    assert_eq!(sources["sources"][0]["state"], "pending");
    assert_eq!(sources["sources"][0]["installed_version"], "v1");
    assert_eq!(sources["sources"][0]["available_version"], "v2");
    assert_eq!(
        pending["pending"],
        serde_json::json!([{"uuid":uuid.as_str(),"version":"v2"}])
    );
    assert_eq!(
        Sha256Digest::from_bytes(fingerprint_installed(&layout.destination).unwrap()),
        before.installed.as_ref().unwrap().fingerprint
    );
    assert_eq!(
        Sha256Digest::from_bytes(fingerprint_installed(&pending_path).unwrap()),
        record.candidate
    );
    assert_eq!(fs::read(&registry_file).unwrap(), record_bytes);

    // Model GNOME ingestion: remove the old tree and move the complete pending tree into place.
    fs::remove_dir_all(&layout.destination).unwrap();
    fs::rename(&pending_path, &layout.destination).unwrap();
    let (sources, pending) = read_views();
    assert_eq!(sources["sources"][0]["state"], "installed");
    assert_eq!(sources["sources"][0]["installed_version"], "v2");
    assert_eq!(
        sources["sources"][0]["available_version"],
        serde_json::Value::Null
    );
    assert_eq!(pending["pending"], serde_json::json!([]));
    assert_eq!(
        Sha256Digest::from_bytes(fingerprint_delivery(&layout.destination).unwrap()),
        record.delivered
    );
    assert_eq!(fs::read(&registry_file).unwrap(), record_bytes);

    // A modified user pending tree is a conflict and is never advertised.
    fs::remove_dir_all(&layout.destination).unwrap();
    tree(1);
    fs::create_dir_all(&candidate).unwrap();
    fs::write(candidate.join("metadata.json"), format!(r#"{{"uuid":"{uuid}","name":"Fixture","description":"Local test","shell-version":["51"],"version":2}}"#)).unwrap();
    fs::write(candidate.join("extension.js"), b"// fixture 2\n").unwrap();
    fs::rename(&candidate, &pending_path).unwrap();
    fs::write(pending_path.join("extension.js"), b"// tampered\n").unwrap();
    let (sources, pending) = read_views();
    assert_eq!(sources["sources"][0]["state"], "conflict");
    assert_eq!(pending["pending"], serde_json::json!([]));
    assert_eq!(fs::read(&registry_file).unwrap(), record_bytes);

    // A system pending tree makes both views fail closed without touching it.
    fs::remove_dir_all(&pending_path).unwrap();
    let competing = paths
        .pending
        .iter()
        .find(|path| **path != pending_path)
        .unwrap();
    fs::create_dir_all(competing).unwrap();
    fs::write(competing.join("sentinel"), b"preserve").unwrap();
    for args in [&["sources", "--json"][..], &["pending", "--json"][..]] {
        let output = command(args);
        assert_eq!(output.status.code(), Some(1), "{output:?}");
        assert!(output.stdout.is_empty());
    }
    assert_eq!(fs::read(competing.join("sentinel")).unwrap(), b"preserve");
    fs::remove_dir_all(competing).unwrap();

    // A staged candidate is Prepared and must never be exposed as pending.
    fs::remove_dir_all(&layout.destination).unwrap();
    tree(1);
    fs::create_dir_all(layout.staging(&uuid)).unwrap();
    fs::create_dir_all(&candidate).unwrap();
    fs::write(candidate.join("metadata.json"), format!(r#"{{"uuid":"{uuid}","name":"Fixture","description":"Local test","shell-version":["51"],"version":2}}"#)).unwrap();
    fs::write(candidate.join("extension.js"), b"// fixture 2\n").unwrap();
    let (sources, pending) = read_views();
    assert_eq!(sources["sources"][0]["state"], "conflict");
    assert_eq!(pending["pending"], serde_json::json!([]));
}

#[test]
fn companion_sources_orders_registered_and_adopted_sources_with_modes() {
    use extstream::source::{AssetIdentity, ExtensionUuid, RepositoryIdentity, Sha256Digest};
    use extstream::state::{InstalledIdentity, Source};
    use std::fs;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use std::path::PathBuf;

    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let root = home.join(format!(".extstream-companion-order-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let data = root.join("data");
    let system = root.join("system");
    let state = root.join("state");
    fs::create_dir(&data).unwrap();
    fs::create_dir(&system).unwrap();
    let registry_dir = state.join("extstream");
    fs::create_dir_all(&registry_dir).unwrap();
    fs::set_permissions(&registry_dir, fs::Permissions::from_mode(0o700)).unwrap();
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_extstream"))
            .args(args)
            .env("HOME", &root)
            .env("XDG_STATE_HOME", &state)
            .env("XDG_DATA_HOME", &data)
            .env("XDG_DATA_DIRS", &system)
            .output()
            .unwrap()
    };
    let asset = AssetIdentity {
        release_id: 1u64.try_into().unwrap(),
        asset_id: 2u64.try_into().unwrap(),
        digest: Sha256Digest::from_bytes([1; 32]),
    };
    let source = |name: &str| Source {
        uuid: format!("{name}@example.org")
            .parse::<ExtensionUuid>()
            .unwrap(),
        repository: RepositoryIdentity {
            repository_id: 3u64.try_into().unwrap(),
            owner_id: 4u64.try_into().unwrap(),
            url: "https://github.com/example/fixture".parse().unwrap(),
        },
        asset_name: "fixture.zip".into(),
        release_tag: "v1".into(),
        accepted_asset: asset,
        installed: None,
        previous: None,
    };
    let registered = source("z-registered");
    let mut adopted = source("a-adopted");
    let installed_path = data
        .join("gnome-shell/extensions")
        .join(adopted.uuid.as_str());
    fs::create_dir_all(&installed_path).unwrap();
    fs::write(installed_path.join("metadata.json"), format!(r#"{{"uuid":"{}","name":"Adopted","description":"Fixture","shell-version":["51"],"version":1}}"#, adopted.uuid)).unwrap();
    fs::write(installed_path.join("extension.js"), b"// adopted\n").unwrap();
    adopted.installed = Some(InstalledIdentity {
        path: installed_path.clone(),
        fingerprint: Sha256Digest::from_bytes(
            extstream::prepare::fingerprint_installed(&installed_path).unwrap(),
        ),
        asset: None,
    });
    adopted.previous = Some(adopted.installed.clone().unwrap());
    fs::write(registry_dir.join("state.json"), serde_json::to_vec(&serde_json::json!({"version":1,"sources":[registered, adopted],"deliveries":[],"automatic":["z-registered@example.org"]})).unwrap()).unwrap();
    fs::set_permissions(
        registry_dir.join("state.json"),
        fs::Permissions::from_mode(0o600),
    )
    .unwrap();
    let output = run(&["sources", "--json"]);
    assert!(output.status.success(), "{output:?}");
    let view: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(view["sources"][0]["uuid"], "a-adopted@example.org");
    assert_eq!(view["sources"][0]["state"], "installed");
    assert_eq!(
        view["sources"][0]["installed_version"],
        serde_json::Value::Null
    );
    assert_eq!(view["sources"][0]["mode"], "notify");
    assert_eq!(view["sources"][1]["uuid"], "z-registered@example.org");
    assert_eq!(view["sources"][1]["state"], "registered");
    assert_eq!(view["sources"][1]["mode"], "auto");
}

#[test]
fn list_uses_no_github_http_while_discover_has_a_counted_network_attempt() {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::mpsc;
    use std::time::Duration;

    let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    let root = home.join(format!(".extstream-network-test-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let source: extstream::state::Source = serde_json::from_value(serde_json::json!({
        "uuid": "listed@example.org",
        "repository": {"repository_id": 1, "owner_id": 2, "url": "https://github.com/example/sample"},
        "asset_name": "sample.zip",
        "release_tag": "v1.2",
        "accepted_asset": {"release_id": 3, "asset_id": 4, "digest": format!("sha256:{}", "00".repeat(32))}
    }))
    .unwrap();
    extstream::state::Registry::new(root.join("state/extstream"))
        .unwrap()
        .add(source)
        .unwrap();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let proxy = format!("http://{}", listener.local_addr().unwrap());
    let (send, receive) = mpsc::channel();
    let server = std::thread::spawn(move || {
        let deadline = std::time::Instant::now() + Duration::from_secs(4);
        loop {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream
                        .set_read_timeout(Some(Duration::from_secs(1)))
                        .unwrap();
                    const MAX_REQUEST_LINE_BYTES: usize = 4096;
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut request_line = Vec::new();
                    let size = reader
                        .by_ref()
                        .take(MAX_REQUEST_LINE_BYTES as u64)
                        .read_until(b'\n', &mut request_line)
                        .unwrap_or(0);
                    let complete_request_line = size > 0 && request_line.ends_with(b"\r\n");
                    let request = String::from_utf8_lossy(&request_line).into_owned();
                    let _ = stream.write_all(
                        b"HTTP/1.1 502 Denied\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                    );
                    send.send((request, complete_request_line)).unwrap();
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    if std::time::Instant::now() >= deadline {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(error) => panic!("proxy accept failed: {error}"),
            }
        }
    });
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_extstream"))
            .args(args)
            .env("HTTPS_PROXY", &proxy)
            .env("https_proxy", &proxy)
            .env_remove("ALL_PROXY")
            .env_remove("all_proxy")
            .env_remove("NO_PROXY")
            .env_remove("no_proxy")
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_DATA_DIRS", root.join("system-data"))
            .output()
            .unwrap()
    };

    let list = run(&["list"]);
    assert!(list.status.success(), "{list:?}");
    assert!(receive.try_recv().is_err(), "list attempted proxy traffic");

    let control = run(&["discover", "https://github.com/example/sample"]);
    assert!(!control.status.success());
    let (connect, complete_request_line) = receive.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(
        complete_request_line,
        "incomplete proxy request line: {connect:?}"
    );
    assert!(
        connect.starts_with("CONNECT api.github.com:443 "),
        "{connect:?}"
    );
    assert!(!connect.contains("GET /repos/"));
    assert!(
        receive.try_recv().is_err(),
        "expected exactly one proxy attempt"
    );
    server.join().unwrap();
}

#[test]
fn verify_package_rejects_fifo_without_waiting_for_writer() {
    use std::fs;
    use std::os::unix::fs::DirBuilderExt;
    use std::process::Stdio;
    use std::time::{Duration, Instant};

    let directory =
        std::env::temp_dir().join(format!("extstream-fifo-test-{}", std::process::id()));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&directory)
        .unwrap();
    let path = directory.join("fifo");
    nix::unistd::mkfifo(&path, nix::sys::stat::Mode::S_IRUSR).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_extstream"))
        .arg("verify-package")
        .arg(&path)
        .arg(format!("sha256:{}", "ab".repeat(32)))
        .args(["test@example.org", "51"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let start = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if start.elapsed() > Duration::from_secs(5) {
            child.kill().unwrap();
            child.wait().unwrap();
            break None;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    fs::remove_dir_all(directory).unwrap();
    assert_eq!(status.expect("FIFO open blocked").code(), Some(1));
}

#[test]
fn mutation_refuses_unestablished_host_bus() {
    for command in ["install", "update", "rollback"] {
        let result = Command::new(env!("CARGO_BIN_EXE_extstream"))
            .args([command, "test@example.org"])
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1));
        assert!(
            String::from_utf8_lossy(&result.stderr).contains("normal host user and system buses")
        );
    }
}

#[test]
fn background_check_empty_registry_only_writes_background_state() {
    use std::fs;
    use std::os::unix::fs::DirBuilderExt;

    // HOME is a private real directory; /tmp itself is intentionally not a
    // trusted production registry ancestor, so use the test runner's home.
    let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    let root = home.join(format!(".extstream-background-test-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let run = |state: &std::path::Path| {
        Command::new(env!("CARGO_BIN_EXE_extstream"))
            .arg("background-check")
            .env("XDG_STATE_HOME", state)
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_DATA_DIRS", root.join("system-data"))
            .output()
            .unwrap()
    };
    let output = run(&root.join("state"));
    assert!(output.status.success(), "{output:?}");
    assert!(root.join("state/extstream/background.json").is_file());
    assert!(!root.join("state/extstream/state.json").exists());
    assert!(!root.join("data").exists());

    let reset = Command::new(env!("CARGO_BIN_EXE_extstream"))
        .arg("background-reset")
        .env("XDG_STATE_HOME", root.join("state"))
        .env("XDG_DATA_HOME", root.join("data"))
        .env("XDG_DATA_DIRS", root.join("system-data"))
        .output()
        .unwrap();
    assert!(reset.status.success(), "{reset:?}");
    assert!(!root.join("state/extstream/state.json").exists());

    // Reject state paths inside Shell directories before making any writes.
    let overlapping = root.join("data/gnome-shell/extensions/test@example.org");
    assert!(!run(&overlapping).status.success());
    assert!(!overlapping.exists());
}

#[test]
fn portable_empty_import_and_malformed_file_do_not_write_registry() {
    use std::fs;
    use std::os::unix::fs::DirBuilderExt;

    let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    let root = home.join(format!(".extstream-portable-test-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let command = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_extstream"));
        command
            .env("XDG_STATE_HOME", root.join("state"))
            .env("XDG_DATA_HOME", root.join("data"))
            .env("XDG_DATA_DIRS", root.join("system-data"));
        command
    };
    // Stable exit contract: successful no-op and export, operational errors
    // for recognized commands, usage errors for unsupported command shapes.
    for args in [
        &["--help"][..],
        &["--version"][..],
        &["list"][..],
        &["list", "--details"][..],
        &["check"][..],
        &["check", "--from", "missing@example.org"][..],
    ] {
        assert_eq!(
            command().args(args).output().unwrap().status.code(),
            Some(0)
        );
    }
    for args in [
        &["check", "missing@example.org"][..],
        &["check", "--from", "invalid"][..],
        &["background-check", "--interval-hours", "0"][..],
        &["background-check", "--interval-hours", "invalid"][..],
    ] {
        assert_eq!(
            command().args(args).output().unwrap().status.code(),
            Some(1)
        );
    }
    for args in [
        &["not-a-command"][..],
        &["install"][..],
        &["inspect-source", "https://example.org/owner/repo"][..],
    ] {
        assert_eq!(
            command().args(args).output().unwrap().status.code(),
            Some(2)
        );
    }
    assert!(!root.join("state").exists());
    let output = command().arg("export").output().unwrap();
    assert!(output.status.success());
    let config = root.join("sources.json");
    fs::write(&config, &output.stdout).unwrap();
    let result = command().arg("import").arg(&config).output().unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(!root.join("state").exists());
    let result = command()
        .arg("import")
        .arg(&config)
        .args(["--uuid", "missing@example.org"])
        .output()
        .unwrap();
    assert!(!result.status.success());
    assert!(!root.join("state").exists());
    let sources: Vec<_> = (0..17)
        .map(|index| {
            serde_json::json!({
                "uuid": format!("fixture{index}@example.org"),
                "repository": {
                    "repository_id": 1, "owner_id": 2,
                    "url": "https://github.com/example/extension"
                },
                "asset_name": "extension.zip",
                "release_tag": "v1",
                "accepted_asset": {
                    "release_id": 3, "asset_id": 4,
                    "digest": format!("sha256:{}", "ab".repeat(32))
                }
            })
        })
        .collect();
    fs::write(
        &config,
        serde_json::to_vec(&serde_json::json!({
            "format": "extstream-sources", "version": 1, "sources": sources
        }))
        .unwrap(),
    )
    .unwrap();
    let result = command().arg("import").arg(&config).output().unwrap();
    assert_eq!(result.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&result.stderr).contains("maximum 16"));
    assert!(!root.join("state").exists());

    fs::write(&config, vec![b' '; 256 * 1024 + 1]).unwrap();
    assert!(
        !command()
            .arg("import")
            .arg(&config)
            .output()
            .unwrap()
            .status
            .success()
    );
    fs::write(&config, b"{invalid").unwrap();
    assert!(
        !command()
            .arg("import")
            .arg(&config)
            .output()
            .unwrap()
            .status
            .success()
    );
    let link = root.join("link.json");
    std::os::unix::fs::symlink(&config, &link).unwrap();
    assert!(
        !command()
            .arg("import")
            .arg(&link)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(!root.join("state").exists());
}

#[test]
fn all_tracking_writes_reject_overlapping_state_before_network_or_write() {
    use std::fs;
    use std::os::unix::fs::DirBuilderExt;

    let home = std::path::PathBuf::from(std::env::var_os("HOME").unwrap());
    let root = home.join(format!(".extstream-overlap-test-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    struct Cleanup(std::path::PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let data = root.join("data");
    let system_shell = root.join("system-data/gnome-shell");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&system_shell)
        .unwrap();
    let alias_target = root.join("actual-system-extensions");
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&alias_target)
        .unwrap();
    std::os::unix::fs::symlink(
        "../../actual-system-extensions",
        system_shell.join("extensions"),
    )
    .unwrap();
    for state in [
        data.join("gnome-shell/extensions/test@example.org"),
        data.join("extstream"),
        system_shell.join("extensions/test@example.org"),
        alias_target.join("test@example.org"),
    ] {
        for args in [
            &["add", "https://github.com/example/extension", "51"][..],
            &["adopt", "test@example.org"][..],
            &["remove", "test@example.org"][..],
            &["background-check"][..],
            &["background-reset"][..],
        ] {
            let output = Command::new(env!("CARGO_BIN_EXE_extstream"))
                .args(args)
                .env("XDG_STATE_HOME", &state)
                .env("XDG_DATA_HOME", &data)
                .env("XDG_DATA_DIRS", root.join("system-data"))
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(1), "{output:?}");
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("overlapping state directory"),
                "{output:?}"
            );
            assert!(!state.exists());
        }
    }
}

#[test]
fn abort_without_journal_preserves_orphan_staging() {
    use std::fs;
    use std::os::unix::fs::DirBuilderExt;
    use std::path::PathBuf;

    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    let root = home.join(format!("extstream-orphan-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let data = root.join("data");
    let state = root.join("state");
    let staging = data.join("extstream/test@example.org/staging");
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(&staging)
        .unwrap();
    let marker = staging.join("unknown");
    fs::write(&marker, b"preserve").unwrap();
    let command = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_extstream"));
        command
            .env("XDG_DATA_HOME", &data)
            .env("XDG_STATE_HOME", &state)
            .env("XDG_DATA_DIRS", root.join("system"))
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent");
        command
    };
    let result = command().args(["recover", "--abort"]).output().unwrap();
    assert!(result.status.success());
    assert!(String::from_utf8_lossy(&result.stdout).contains("No pending transaction"));
    assert!(!state.exists());
    assert_eq!(fs::read(marker).unwrap(), b"preserve");
}

#[test]
fn url_install_error_reports_operation_and_preserves_unknown_local_state() {
    let result = Command::new(env!("CARGO_BIN_EXE_extstream"))
        .args(["install", "https://github.com/Example/Repo", "--dry-run"])
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
        .env("XDG_STATE_HOME", "/dev/null/extstream-test")
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&result.stdout);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stdout.contains("Install from https://github.com/example/repo"));
    assert!(stderr.contains("Installation from https://github.com/example/repo did not complete."));
    assert!(stderr.contains("Local outcome could not be established"));
    assert!(!stderr.contains("no files changed"));
}

#[test]
fn registration_failure_reports_unknown_state_without_claiming_rollback() {
    let result = Command::new(env!("CARGO_BIN_EXE_extstream"))
        .args(["add", "https://github.com/Example/Repo", "51"])
        .env("XDG_STATE_HOME", "/dev/null/extstream-test")
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&result.stdout);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stdout.contains("Register source: https://github.com/example/repo"));
    assert!(stderr.contains("Registration from https://github.com/example/repo did not complete."));
    assert!(stderr.contains("This command does not install or replace extension files."));
    assert!(stderr.contains("Local registration state unknown"));
    assert!(!stderr.contains("No matching source is recorded"));
}

#[test]
fn setup_failure_does_not_claim_scheduling_is_active() {
    for command in ["setup", "resume"] {
        let result = Command::new(env!("CARGO_BIN_EXE_extstream"))
            .arg(command)
            .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
            .output()
            .unwrap();
        assert_eq!(result.status.code(), Some(1));
        let stdout = String::from_utf8_lossy(&result.stdout);
        let stderr = String::from_utf8_lossy(&result.stderr);
        assert!(stderr.contains("Update scheduling setup did not complete."));
        assert!(stderr.contains("Scheduled update state could not be established."));
        assert!(stderr.contains("Inspect extstream status"));
        assert!(!stdout.contains("Periodic updates configured."));
    }
}

#[test]
fn unsetup_refuses_outside_a_graphical_session_before_any_change() {
    let result = Command::new(env!("CARGO_BIN_EXE_extstream"))
        .arg("unsetup")
        .env("DBUS_SESSION_BUS_ADDRESS", "unix:path=/nonexistent")
        .output()
        .unwrap();
    assert_eq!(result.status.code(), Some(1));
    let stdout = String::from_utf8_lossy(&result.stdout);
    let stderr = String::from_utf8_lossy(&result.stderr);
    assert!(stdout.is_empty(), "{stdout}");
    assert!(!stderr.contains("Companion removed"));
    assert!(!stderr.contains("Scheduling integration removed"));
}
