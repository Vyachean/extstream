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
