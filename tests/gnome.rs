use std::fs;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
use std::path::PathBuf;

use extstream::gnome::{
    CatalogError, CatalogStatus, ExtensionPaths, InstalledStatus, Presence, RunningExtension,
    check_ownership, installed_metadata, installed_status, presence,
};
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
    let paths = ExtensionPaths {
        user: path.clone(),
        system: vec![root.join("system")],
        pending: vec![root.join("pending")],
    };
    let absent = Ok(CatalogStatus::NotFound);
    assert!(check_ownership(&paths, absent, Ok(None), false).is_ok());
    assert!(check_ownership(&paths, Ok(CatalogStatus::Listed), Ok(None), false).is_err());
    assert!(check_ownership(&paths, Err(CatalogError), Ok(None), false).is_err());
    assert!(check_ownership(&paths, Err(CatalogError), Ok(None), true).is_ok());
    assert!(check_ownership(&paths, Ok(CatalogStatus::Listed), Ok(None), true).is_err());
    symlink(root.join("missing"), &paths.pending[0]).unwrap();
    assert!(check_ownership(&paths, Ok(CatalogStatus::NotFound), Ok(None), false).is_err());
    assert!(check_ownership(&paths, Err(CatalogError), Ok(None), true).is_err());
    fs::remove_file(&paths.pending[0]).unwrap();
    fs::create_dir(&paths.system[0]).unwrap();
    assert!(check_ownership(&paths, Ok(CatalogStatus::NotFound), Ok(None), false).is_err());
    assert!(check_ownership(&paths, Err(CatalogError), Ok(None), true).is_err());
    fs::remove_dir(&paths.system[0]).unwrap();
    let info = RunningExtension {
        path: path.clone(),
        system: false,
        state: "active",
        enabled: Some(true),
        pending_update: None,
        version: None,
        version_name: None,
    };
    assert!(check_ownership(&paths, Ok(CatalogStatus::NotFound), Ok(Some(info)), false).is_err());
    for (system, pending_update, path_matches, allowed) in [
        (false, Some(false), true, true),
        (true, Some(false), true, false),
        (false, Some(true), true, false),
        (false, Some(false), false, false),
    ] {
        let info = RunningExtension {
            path: if path_matches {
                path.clone()
            } else {
                root.join("different")
            },
            system,
            state: "active",
            enabled: Some(true),
            pending_update,
            version: None,
            version_name: None,
        };
        assert_eq!(
            check_ownership(&paths, Ok(CatalogStatus::NotFound), Ok(Some(info)), false).is_ok(),
            allowed
        );
    }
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
