use std::process::Command;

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
