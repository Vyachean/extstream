use std::fs::{self, DirBuilder, Permissions};
use std::io::{Cursor, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use extstream::prepare::{fingerprint_candidate, fingerprint_installed, prepare};
use extstream::source::{ExtensionUuid, Sha256Digest};
use sha2::{Digest, Sha256};
use zip::{ZipWriter, write::SimpleFileOptions};

const META: &str =
    r#"{"uuid":"test@example.org","name":"Test","description":"Test","shell-version":["51"]}"#;
const XML: &str = r#"<schemalist><schema id="org.example.test" path="/org/example/test/"><key name="enabled" type="b"><default>true</default></key></schema></schemalist>"#;

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "extstream-prepare-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("{error}"),
            }
        }
    }

    fn destination(&self) -> PathBuf {
        let path = self.0.join("extensions");
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        path
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn bundle(extra: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in [
        ("metadata.json", META.as_bytes()),
        ("extension.js", b"x".as_slice()),
    ]
    .into_iter()
    .chain(extra.iter().copied())
    {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn digest(bytes: &[u8]) -> Sha256Digest {
    let hex: String = Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("sha256:{hex}").parse().unwrap()
}

fn uuid() -> ExtensionUuid {
    "test@example.org".parse().unwrap()
}

#[test]
fn prepares_without_touching_destination_and_detects_changes() {
    let temp = Temp::new();
    let destination = temp.destination();
    let bytes = bundle(&[("assets/data", b"resource")]);
    let first = prepare(
        &bytes,
        digest(&bytes),
        &uuid(),
        51,
        &temp.0.join("first"),
        &destination,
    )
    .unwrap();
    let second = prepare(
        &bytes,
        digest(&bytes),
        &uuid(),
        51,
        &temp.0.join("second"),
        &destination,
    )
    .unwrap();
    assert_eq!(first.fingerprint, second.fingerprint);
    assert_eq!(
        first.fingerprint,
        fingerprint_installed(&first.candidate).unwrap()
    );
    assert_eq!(
        first.fingerprint,
        fingerprint_candidate(&first.candidate).unwrap()
    );
    fs::write(first.candidate.join("assets/data"), b"modified").unwrap();
    assert_ne!(
        first.fingerprint,
        fingerprint_candidate(&first.candidate).unwrap()
    );
    fs::write(first.candidate.join("assets/data"), b"resource").unwrap();
    assert_eq!(
        first.fingerprint,
        fingerprint_installed(&first.candidate).unwrap()
    );
    fs::set_permissions(
        first.candidate.join("assets/data"),
        Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(fingerprint_candidate(&first.candidate).is_err());
    assert_ne!(
        first.fingerprint,
        fingerprint_installed(&first.candidate).unwrap()
    );
    fs::set_permissions(
        first.candidate.join("assets/data"),
        Permissions::from_mode(0o666),
    )
    .unwrap();
    assert!(fingerprint_installed(&first.candidate).is_err());
    symlink(&destination, second.candidate.join("link")).unwrap();
    assert!(fingerprint_candidate(&second.candidate).is_err());
    assert_eq!(fs::read_dir(destination).unwrap().count(), 0);
}

#[test]
fn refuses_existing_workspace_and_compiled_only_schemas() {
    let temp = Temp::new();
    let destination = temp.destination();
    let bytes = bundle(&[]);
    assert!(prepare(&bytes, digest(&bytes), &uuid(), 51, &temp.0, &destination).is_err());
    assert!(
        prepare(
            &bytes,
            digest(&bytes),
            &uuid(),
            51,
            &destination.join("inside"),
            &destination
        )
        .is_err()
    );
    let bytes = bundle(&[("schemas/gschemas.compiled", b"untrusted")]);
    assert!(
        prepare(
            &bytes,
            digest(&bytes),
            &uuid(),
            51,
            &temp.0.join("compiled"),
            &destination
        )
        .is_err()
    );
    assert_eq!(fs::read_dir(destination).unwrap().count(), 0);
}

#[test]
#[ignore = "requires host glib-compile-schemas and prlimit; exercised in integration CI"]
fn real_schema_compilation_replaces_precompiled_data_and_rejects_invalid_xml() {
    let temp = Temp::new();
    let destination = temp.destination();
    let bytes = bundle(&[
        ("schemas/org.example.test.gschema.xml", XML.as_bytes()),
        ("schemas/gschemas.compiled", b"untrusted"),
    ]);
    let result = prepare(
        &bytes,
        digest(&bytes),
        &uuid(),
        51,
        &temp.0.join("valid"),
        &destination,
    )
    .unwrap();
    let compiled = fs::read(result.candidate.join("schemas/gschemas.compiled")).unwrap();
    assert!(!compiled.is_empty());
    assert_ne!(compiled, b"untrusted");
    assert_eq!(
        result.fingerprint,
        fingerprint_candidate(&result.candidate).unwrap()
    );
    let bytes = bundle(&[("schemas/broken.gschema.xml", b"<broken")]);
    assert!(
        prepare(
            &bytes,
            digest(&bytes),
            &uuid(),
            51,
            &temp.0.join("invalid"),
            &destination
        )
        .is_err()
    );
    assert_eq!(fs::read_dir(destination).unwrap().count(), 0);
}

#[test]
fn fingerprint_rejects_file_and_symlink_roots_and_hardlinks() {
    let temp = Temp::new();
    let root = temp.destination();
    let path = root.join("file");
    fs::write(&path, b"data").unwrap();
    fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
    assert!(fingerprint_candidate(&path).is_err());
    let link = temp.0.join("link");
    symlink(&root, &link).unwrap();
    assert!(fingerprint_candidate(&link).is_err());
    assert!(fingerprint_candidate(&link.join("")).is_err());
    assert!(fingerprint_candidate(&root).is_ok());
    fs::hard_link(&path, root.join("second")).unwrap();
    assert!(fingerprint_candidate(&root).is_err());
}

#[test]
fn rejects_linked_destination_and_parent_components_before_creating_workspace() {
    let temp = Temp::new();
    let destination = temp.destination();
    let link = temp.0.join("linked-destination");
    symlink(&destination, &link).unwrap();
    let bytes = bundle(&[]);
    let workspace = temp.0.join("fresh");
    for invalid_destination in [
        link.join(""),
        link.join("."),
        destination.join("../extensions"),
    ] {
        assert!(
            prepare(
                &bytes,
                digest(&bytes),
                &uuid(),
                51,
                &workspace,
                &invalid_destination,
            )
            .is_err()
        );
        assert!(!workspace.exists());
    }
    let linked_parent = temp.0.join("linked-parent");
    let parent = temp.0.join("private");
    DirBuilder::new().mode(0o700).create(&parent).unwrap();
    symlink(&parent, &linked_parent).unwrap();
    assert!(
        prepare(
            &bytes,
            digest(&bytes),
            &uuid(),
            51,
            &linked_parent.join("fresh"),
            &destination,
        )
        .is_err()
    );
    assert_eq!(fs::read_dir(&parent).unwrap().count(), 0);
    assert!(fingerprint_candidate(&destination.join("../extensions")).is_err());
}

#[test]
fn rejects_auxiliary_only_schema_inputs_without_invoking_compiler() {
    let temp = Temp::new();
    let destination = temp.destination();
    for (index, name) in ["schemas/test.enums.xml", "schemas/10-test.gschema.override"]
        .into_iter()
        .enumerate()
    {
        let bytes = bundle(&[(name, b"invalid")]);
        let error = prepare(
            &bytes,
            digest(&bytes),
            &uuid(),
            51,
            &temp.0.join(format!("aux-{index}")),
            &destination,
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Schema auxiliary inputs require source XML"
        );
    }
    let bytes = bundle(&[("schemas/test.enums.xml/data", b"x")]);
    let error = prepare(
        &bytes,
        digest(&bytes),
        &uuid(),
        51,
        &temp.0.join("directory-input"),
        &destination,
    )
    .unwrap_err();
    assert_eq!(error.to_string(), "Schema inputs must be regular files");
    assert_eq!(fs::read_dir(destination).unwrap().count(), 0);
}

#[test]
fn fingerprint_rejects_oversized_candidate_without_reading_payload() {
    let temp = Temp::new();
    let root = temp.destination();
    let path = root.join("oversized");
    let file = fs::File::create(&path).unwrap();
    file.set_permissions(Permissions::from_mode(0o600)).unwrap();
    file.set_len(128 * 1024 * 1024 + 1).unwrap();
    assert_eq!(
        fingerprint_candidate(&root).unwrap_err().to_string(),
        "Candidate byte limit exceeded"
    );
}

#[test]
fn prepared_zip_becomes_installed_only_through_transaction() {
    use extstream::source::{AssetIdentity, RepositoryIdentity};
    use extstream::state::{Registry, Source};
    use extstream::transaction::{Recovery, advance, begin, prepare_replacement, rollback_intent};

    let temp = Temp::new();
    let destination = temp.destination().join(uuid().as_str());
    let bytes = bundle(&[]);
    let source = Source {
        uuid: uuid(),
        repository: RepositoryIdentity {
            repository_id: 1.try_into().unwrap(),
            owner_id: 2.try_into().unwrap(),
            url: "https://github.com/test/example".parse().unwrap(),
        },
        asset_name: "extension.zip".into(),
        release_tag: "v1".into(),
        accepted_asset: AssetIdentity {
            release_id: 3.try_into().unwrap(),
            asset_id: 4.try_into().unwrap(),
            digest: digest(&bytes),
        },
        installed: None,
        previous: None,
    };
    let registry = Registry::new(temp.0.join("state")).unwrap();
    registry.add(source.clone()).unwrap();
    let staging = temp.0.join("staging");
    let previous = temp.0.join("previous");
    let candidate = staging.join("candidate");
    let mut current = source;
    for version in 1..=3_u8 {
        let bytes = bundle(&[("release.txt", &[version])]);
        let mut target = current.clone();
        target.release_tag = format!("v{version}");
        target.accepted_asset = AssetIdentity {
            release_id: u64::from(version).try_into().unwrap(),
            asset_id: u64::from(version).try_into().unwrap(),
            digest: digest(&bytes),
        };
        // Keep the registered first pin; subsequent targets represent upgrades.
        if version == 1 {
            target = current.clone();
        }
        let bytes = if version == 1 { bundle(&[]) } else { bytes };
        let guard = registry.transaction().unwrap();
        let intent = prepare_replacement(
            &current,
            &target,
            &bytes,
            51,
            &destination,
            &staging,
            &previous,
        )
        .unwrap();
        assert_eq!(destination.exists(), version != 1);
        assert!(guard.pending().unwrap().is_none());
        begin(&guard, &intent).unwrap();
        let mut steps = vec![Recovery::NotApplied, Recovery::CommitRegistry];
        if version > 1 {
            steps.push(Recovery::RotateBackup);
        }
        if version > 2 {
            steps.push(Recovery::DiscardSuperseded);
        }
        steps.push(Recovery::Finish);
        for expected in steps {
            assert_eq!(advance(&guard, true).unwrap(), expected);
        }
        assert!(guard.pending().unwrap().is_none());
        assert!(!candidate.exists());
        assert!(staging.is_dir());
        assert_eq!(fs::read_dir(&staging).unwrap().count(), 0);
        current = intent.after;
        assert_eq!(registry.list().unwrap(), vec![current.clone()]);
    }
    assert_eq!(fs::read(destination.join("release.txt")).unwrap(), [3]);
    assert_eq!(fs::read(previous.join("release.txt")).unwrap(), [2]);

    // A different verified release with byte-identical extracted files must
    // change only the registry; do not rotate the useful previous tree.
    use std::os::unix::fs::MetadataExt;
    let before_inode = fs::metadata(&destination).unwrap().ino();
    let backup_inode = fs::metadata(&previous).unwrap().ino();
    let bytes = bundle(&[("release.txt", &[3])]);
    let mut target = current.clone();
    target.release_tag = "v4".into();
    target.accepted_asset = AssetIdentity {
        release_id: 4.try_into().unwrap(),
        asset_id: 4.try_into().unwrap(),
        digest: digest(&bytes),
    };
    let guard = registry.transaction().unwrap();
    let intent = prepare_replacement(
        &current,
        &target,
        &bytes,
        51,
        &destination,
        &staging,
        &previous,
    )
    .unwrap();
    assert_eq!(intent.operation, extstream::transaction::Operation::Refresh);
    assert_eq!(intent.after.previous, current.previous);
    begin(&guard, &intent).unwrap();
    assert_eq!(advance(&guard, false).unwrap(), Recovery::NotApplied);
    assert_eq!(registry.list().unwrap(), vec![current.clone()]);
    drop(guard);
    for expected in [
        Recovery::NotApplied,
        Recovery::DiscardSuperseded,
        Recovery::Finish,
    ] {
        let guard = registry.transaction().unwrap();
        assert_eq!(advance(&guard, true).unwrap(), expected);
    }
    assert_eq!(fs::metadata(&destination).unwrap().ino(), before_inode);
    assert_eq!(fs::metadata(&previous).unwrap().ino(), backup_inode);
    assert!(!candidate.exists());
    current = intent.after;
    assert_eq!(registry.list().unwrap(), vec![current.clone()]);

    let intent = rollback_intent(&current, &candidate, &previous).unwrap();
    let guard = registry.transaction().unwrap();
    begin(&guard, &intent).unwrap();
    for expected in [
        Recovery::NotApplied,
        Recovery::CommitRegistry,
        Recovery::Finish,
    ] {
        assert_eq!(advance(&guard, true).unwrap(), expected);
    }
    assert!(guard.pending().unwrap().is_none());
    assert_eq!(registry.list().unwrap(), vec![intent.after.clone()]);
    assert_eq!(fs::read(destination.join("release.txt")).unwrap(), [2]);
    assert_eq!(fs::read(previous.join("release.txt")).unwrap(), [3]);
    drop(guard);
    assert!(registry.remove(&current.uuid).is_err());
    assert_eq!(registry.list().unwrap(), vec![intent.after]);
    assert!(previous.is_dir());
}

#[test]
fn preparation_preserves_nonempty_staging_without_an_intent() {
    let temp = Temp::new();
    let destination = temp.destination();
    let staging = temp.0.join("staging");
    DirBuilder::new().mode(0o700).create(&staging).unwrap();
    fs::write(staging.join("unrecognized"), b"preserve").unwrap();
    let bytes = bundle(&[]);
    assert!(prepare(&bytes, digest(&bytes), &uuid(), 51, &staging, &destination).is_err());
    assert_eq!(fs::read(staging.join("unrecognized")).unwrap(), b"preserve");
    assert!(!staging.join("candidate").exists());
}
