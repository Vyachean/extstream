use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
use std::path::PathBuf;

use extstream::gnome::{InstalledStatus, Presence, installed_metadata, installed_status, presence};
use extstream::prepare::fingerprint_installed;
use extstream::source::Sha256Digest;
use extstream::state::InstalledIdentity;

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
    assert_eq!(
        installed_status(&path, &uuid, None).unwrap(),
        InstalledStatus::Absent
    );
    symlink(root.join("missing"), &path).unwrap();
    assert_eq!(presence(&path).unwrap(), Presence::Unexpected);
    assert!(installed_status(&path, &uuid, None).is_err());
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
    fs::remove_file(&metadata).unwrap();
    fs::write(
        &metadata,
        br#"{"uuid":"test@example.org","shell-version":["51"]}"#,
    )
    .unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(&metadata, fs::Permissions::from_mode(0o644)).unwrap();
    assert_eq!(
        installed_status(&path, &uuid, None).unwrap(),
        InstalledStatus::Unmanaged
    );
    let mut record = InstalledIdentity {
        path: path.clone(),
        fingerprint: Sha256Digest::from_bytes(fingerprint_installed(&path).unwrap()),
        asset: None,
    };
    assert_eq!(
        installed_status(&path, &uuid, Some(&record)).unwrap(),
        InstalledStatus::Matches
    );
    fs::write(path.join("external-edit"), b"changed").unwrap();
    assert_eq!(
        installed_status(&path, &uuid, Some(&record)).unwrap(),
        InstalledStatus::Changed
    );
    record.path = root.join("other").join(uuid.as_str());
    assert_eq!(
        installed_status(&path, &uuid, Some(&record)).unwrap(),
        InstalledStatus::PathMismatch
    );
    record.path = path.clone();
    fs::remove_dir_all(&path).unwrap();
    assert_eq!(
        installed_status(&path, &uuid, Some(&record)).unwrap(),
        InstalledStatus::MissingRecorded
    );
}
