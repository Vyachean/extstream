use std::fs;
use std::os::unix::fs::{DirBuilderExt, symlink};
use std::path::PathBuf;

use extstream::gnome::{Presence, installed_metadata, presence};

#[test]
fn disk_diagnostics_distinguish_missing_directory_and_symlink() {
    let root = std::env::temp_dir().join(format!("extstream-gnome-test-{}", std::process::id()));
    fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
    struct Cleanup(PathBuf);
    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    let _cleanup = Cleanup(root.clone());
    let uuid = "test@example.org".parse().unwrap();
    let path = root.join("test@example.org");
    assert_eq!(presence(&path).unwrap(), Presence::Missing);
    symlink(root.join("missing"), &path).unwrap();
    assert_eq!(presence(&path).unwrap(), Presence::Unexpected);
    assert!(installed_metadata(&path, &uuid).is_err());
    fs::remove_file(&path).unwrap();
    fs::create_dir(&path).unwrap();
    assert_eq!(presence(&path).unwrap(), Presence::Directory);
    let metadata = path.join("metadata.json");
    fs::write(
        &metadata,
        br#"{"uuid":"test@example.org","version":3,"version-name":"v0.3","shell-version":["51"]}"#,
    )
    .unwrap();
    let info = installed_metadata(&path, &uuid).unwrap();
    assert_eq!(info.version.unwrap().as_u64(), Some(3));
    assert_eq!(info.version_name.as_deref(), Some("v0.3"));
    fs::write(
        &metadata,
        br#"{"uuid":"other@example.org","shell-version":["51"]}"#,
    )
    .unwrap();
    assert!(installed_metadata(&path, &uuid).is_err());
    fs::write(&metadata, vec![b' '; 64 * 1024 + 1]).unwrap();
    assert!(installed_metadata(&path, &uuid).is_err());
    fs::remove_file(&metadata).unwrap();
    symlink(root.join("missing"), &metadata).unwrap();
    assert!(installed_metadata(&path, &uuid).is_err());
}
