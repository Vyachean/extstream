use std::fs;
use std::io::{Cursor, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use extstream::package::{stage, validate};
use extstream::source::{ExtensionUuid, Sha256Digest};
use sha2::{Digest, Sha256};
use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

const META: &str = r#"{"uuid":"test@example.org","name":"Test","description":"Test extension","shell-version":["51"]}"#;

fn bundle(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in entries {
        writer
            .start_file(
                *name,
                SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
            )
            .unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

fn basic(meta: &str) -> Vec<u8> {
    bundle(&[
        ("metadata.json", meta.as_bytes()),
        ("extension.js", b"export default class {}"),
    ])
}

fn digest(bytes: &[u8]) -> Sha256Digest {
    let hash = Sha256::digest(bytes);
    let hex: String = hash.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("sha256:{hex}").parse().unwrap()
}

fn uuid() -> ExtensionUuid {
    "test@example.org".parse().unwrap()
}

#[test]
fn accepts_root_bundle_with_matching_digest_uuid_and_major() {
    let bytes = basic(META);
    let info = validate(&bytes, digest(&bytes), &uuid(), 51).unwrap();
    assert_eq!(info.uuid, uuid());
    assert_eq!(info.entries, 2);
    assert_eq!(info.name, "Test");
}

#[test]
fn refuses_wrong_digest_uuid_or_version() {
    let bytes = basic(META);
    assert!(validate(&bytes, digest(b"other"), &uuid(), 51).is_err());
    assert!(
        validate(
            &bytes,
            digest(&bytes),
            &"other@example.org".parse().unwrap(),
            51
        )
        .is_err()
    );
    assert!(validate(&bytes, digest(&bytes), &uuid(), 50).is_err());
    let bytes = basic(&META.replace("51", "510"));
    assert!(validate(&bytes, digest(&bytes), &uuid(), 51).is_err());
}

#[test]
fn rejects_missing_metadata_or_entrypoint_and_invalid_metadata() {
    for bytes in [
        bundle(&[("extension.js", b"x")]),
        bundle(&[("metadata.json", META.as_bytes())]),
        bundle(&[("metadata.json", META.as_bytes()), ("extension.js", b"")]),
        basic("{}"),
        basic(&META.replace("Test extension", "")),
        basic(&META.replace("test@example.org", "../bad")),
    ] {
        assert!(validate(&bytes, digest(&bytes), &uuid(), 51).is_err());
    }
}

#[test]
fn validates_optional_version_fields_before_staging() {
    for (fields, valid) in [
        (r#","version":1,"version-name":"1.2.0""#, true),
        (r#","version":null,"version-name":null"#, true),
        (r#","version":"1.2.0""#, false),
        (r#","version-name":42"#, false),
        (r#","version":1,"version":2"#, false),
    ] {
        let metadata = format!("{}{fields}}}", META.strip_suffix('}').unwrap());
        let bytes = basic(&metadata);
        assert_eq!(validate(&bytes, digest(&bytes), &uuid(), 51).is_ok(), valid);
    }
}

fn replace_name(bytes: &mut [u8], old: &[u8], new: &[u8]) {
    assert_eq!(old.len(), new.len());
    let positions: Vec<_> = bytes
        .windows(old.len())
        .enumerate()
        .filter_map(|(i, part)| (part == old).then_some(i))
        .collect();
    assert_eq!(positions.len(), 2);
    for start in positions {
        bytes[start..start + old.len()].copy_from_slice(new);
    }
}

#[test]
fn refuses_traversal_absolute_path_and_duplicate_name() {
    for name in [b"../bad".as_slice(), b"/abcde", b"a\\bcde"] {
        let mut bytes = bundle(&[
            ("metadata.json", META.as_bytes()),
            ("extension.js", b"x"),
            ("abcdef", b"x"),
        ]);
        replace_name(&mut bytes, b"abcdef", name);
        assert!(validate(&bytes, digest(&bytes), &uuid(), 51).is_err());
    }
    let mut bytes = bundle(&[
        ("metadata.json", META.as_bytes()),
        ("extension.js", b"x"),
        ("aaaaaaaaaaaa", b"x"),
    ]);
    replace_name(&mut bytes, b"aaaaaaaaaaaa", b"extension.js");
    assert!(validate(&bytes, digest(&bytes), &uuid(), 51).is_err());
}

#[test]
fn refuses_symlinks_and_file_directory_conflicts() {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in [
        ("metadata.json", META.as_bytes()),
        ("extension.js", b"x".as_slice()),
    ] {
        writer
            .start_file(name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(data).unwrap();
    }
    writer
        .add_symlink("link", "../outside", SimpleFileOptions::default())
        .unwrap();
    let bytes = writer.finish().unwrap().into_inner();
    assert!(validate(&bytes, digest(&bytes), &uuid(), 51).is_err());

    let bytes = bundle(&[
        ("metadata.json", META.as_bytes()),
        ("extension.js", b"x"),
        ("a", b"x"),
        ("a/b", b"x"),
    ]);
    assert!(validate(&bytes, digest(&bytes), &uuid(), 51).is_err());
}

#[test]
fn rejects_oversized_metadata_and_corrupt_zip() {
    let bytes = basic(&" ".repeat(65537));
    assert!(validate(&bytes, digest(&bytes), &uuid(), 51).is_err());
    let mut bytes = basic(META);
    bytes.truncate(bytes.len() - 12);
    assert!(validate(&bytes, digest(&bytes), &uuid(), 51).is_err());
}

#[test]
fn accepts_deflated_bundle_and_rejects_inconsistent_local_header() {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in [
        ("metadata.json", META.as_bytes()),
        ("extension.js", b"x".as_slice()),
    ] {
        writer
            .start_file(
                name,
                SimpleFileOptions::default().compression_method(CompressionMethod::Deflated),
            )
            .unwrap();
        writer.write_all(data).unwrap();
    }
    let mut bytes = writer.finish().unwrap().into_inner();
    assert!(validate(&bytes, digest(&bytes), &uuid(), 51).is_ok());
    let start = bytes
        .windows(b"extension.js".len())
        .position(|part| part == b"extension.js")
        .unwrap();
    bytes[start] = b'X';
    assert!(validate(&bytes, digest(&bytes), &uuid(), 51).is_err());
}

#[test]
fn rejects_corrupt_entry_data_even_with_matching_archive_digest() {
    let mut bytes = bundle(&[
        ("metadata.json", META.as_bytes()),
        ("extension.js", b"unique-entry-payload"),
    ]);
    let start = bytes
        .windows(b"unique-entry-payload".len())
        .position(|part| part == b"unique-entry-payload")
        .unwrap();
    bytes[start] ^= 1;
    assert!(validate(&bytes, digest(&bytes), &uuid(), 51).is_err());
}

#[test]
fn rejects_duplicate_required_metadata_fields() {
    let meta = META.replace(
        "\"uuid\":\"test@example.org\"",
        "\"uuid\":\"test@example.org\",\"uuid\":\"other@example.org\"",
    );
    let bytes = basic(&meta);
    assert!(validate(&bytes, digest(&bytes), &uuid(), 51).is_err());
}

#[test]
fn rejects_too_many_entries() {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    for index in 0..4097 {
        writer
            .start_file(
                format!("entry-{index}"),
                SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
            )
            .unwrap();
    }
    let bytes = writer.finish().unwrap().into_inner();
    let error = validate(&bytes, digest(&bytes), &uuid(), 51).unwrap_err();
    assert_eq!(error.to_string(), "Invalid ZIP entry count before indexing");
}

#[test]
fn rejects_archive_over_compressed_limit() {
    let bytes = vec![0; extstream::package::MAX_ARCHIVE_BYTES as usize + 1];
    assert!(validate(&bytes, digest(&bytes), &uuid(), 51).is_err());
}

#[test]
fn rejects_expanded_archive_over_limit() {
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
    writer.start_file("metadata.json", options).unwrap();
    writer.write_all(META.as_bytes()).unwrap();
    writer.start_file("extension.js", options).unwrap();
    writer.write_all(b"x").unwrap();
    writer.start_file("large.bin", options).unwrap();
    let chunk = vec![0u8; 1024 * 1024];
    for _ in 0..129 {
        writer.write_all(&chunk).unwrap();
    }
    let bytes = writer.finish().unwrap().into_inner();
    assert!(bytes.len() < 1024 * 1024);
    let error = validate(&bytes, digest(&bytes), &uuid(), 51).unwrap_err();
    assert_eq!(error.to_string(), "ZIP expanded size limit exceeded");
}

#[test]
fn rejects_truncated_archives_without_panicking() {
    let bytes = basic(META);
    for length in 0..bytes.len() {
        let truncated = &bytes[..length];
        assert!(validate(truncated, digest(truncated), &uuid(), 51).is_err());
    }
}

#[test]
fn rejects_ambiguous_end_record_before_indexing() {
    let mut bytes = basic(META);
    bytes.extend_from_slice(b"PK\x05\x06");
    let error = validate(&bytes, digest(&bytes), &uuid(), 51).unwrap_err();
    assert_eq!(error.to_string(), "Ambiguous or missing ZIP end record");
}

struct Workspace(PathBuf);

impl Workspace {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "extstream-stage-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match fs::DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("{error}"),
            }
        }
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn stage_preserves_validated_bytes_and_normalizes_permissions() {
    let workspace = Workspace::new();
    // Linux directories can inherit setgid even when mkdir requests 0700.
    fs::set_permissions(&workspace.0, fs::Permissions::from_mode(0o2700)).unwrap();
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().unix_permissions(0o644);
    writer.start_file("nested/data", options).unwrap();
    writer.write_all(b"resource").unwrap();
    writer.add_directory("nested/", options).unwrap();
    writer.start_file("metadata.json", options).unwrap();
    writer.write_all(META.as_bytes()).unwrap();
    writer.start_file("extension.js", options).unwrap();
    writer.write_all(b"export default class {}").unwrap();
    writer
        .start_file("bin/helper", options.unix_permissions(0o755))
        .unwrap();
    writer.write_all(b"not executed").unwrap();
    let bytes = writer.finish().unwrap().into_inner();
    let info = stage(&bytes, digest(&bytes), &uuid(), 51, &workspace.0).unwrap();
    let root = workspace.0.join("candidate");
    assert_eq!(info.uuid, uuid());
    assert_eq!(
        fs::read(root.join("metadata.json")).unwrap(),
        META.as_bytes()
    );
    assert_eq!(fs::read(root.join("nested/data")).unwrap(), b"resource");
    assert_eq!(fs::read(root.join("bin/helper")).unwrap(), b"not executed");
    for (path, mode) in [
        ("", 0o700),
        ("nested", 0o700),
        ("nested/data", 0o600),
        ("metadata.json", 0o600),
        ("bin/helper", 0o700),
    ] {
        assert_eq!(
            fs::metadata(root.join(path)).unwrap().permissions().mode() & 0o7777,
            mode
        );
    }
    assert!(stage(&bytes, digest(&bytes), &uuid(), 51, &workspace.0).is_err());
    assert_eq!(fs::read(root.join("nested/data")).unwrap(), b"resource");
}

#[test]
fn stage_rejects_invalid_package_before_creating_candidate() {
    let workspace = Workspace::new();
    let bytes = basic(META);
    assert!(stage(&bytes, digest(b"wrong"), &uuid(), 51, &workspace.0).is_err());
    assert!(stage(&bytes, digest(&bytes), &uuid(), 50, &workspace.0).is_err());
    assert!(
        stage(
            &bytes,
            digest(&bytes),
            &"other@example.org".parse().unwrap(),
            51,
            &workspace.0,
        )
        .is_err()
    );
    let mut hostile = bundle(&[
        ("metadata.json", META.as_bytes()),
        ("extension.js", b"x"),
        ("abcdef", b"x"),
    ]);
    replace_name(&mut hostile, b"abcdef", b"../bad");
    assert!(stage(&hostile, digest(&hostile), &uuid(), 51, &workspace.0).is_err());
    assert_eq!(fs::read_dir(&workspace.0).unwrap().count(), 0);
}

#[test]
fn stage_refuses_existing_symlink_and_insecure_workspace() {
    let workspace = Workspace::new();
    let outside = Workspace::new();
    fs::write(outside.0.join("sentinel"), b"unchanged").unwrap();
    symlink(&outside.0, workspace.0.join("candidate")).unwrap();
    let bytes = basic(META);
    assert!(stage(&bytes, digest(&bytes), &uuid(), 51, &workspace.0).is_err());
    assert_eq!(fs::read(outside.0.join("sentinel")).unwrap(), b"unchanged");
    assert_eq!(fs::read_dir(&outside.0).unwrap().count(), 1);
    let link = workspace.0.join("link");
    symlink(&outside.0, &link).unwrap();
    for path in [link.clone(), link.join(""), link.join(".")] {
        assert!(stage(&bytes, digest(&bytes), &uuid(), 51, &path).is_err());
    }
    let parent_component = outside.0.join("..").join(outside.0.file_name().unwrap());
    assert!(stage(&bytes, digest(&bytes), &uuid(), 51, &parent_component).is_err());
    assert_eq!(fs::read_dir(&outside.0).unwrap().count(), 1);
    fs::set_permissions(&outside.0, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(stage(&bytes, digest(&bytes), &uuid(), 51, &outside.0).is_err());
}

#[test]
fn stage_bounds_implicit_directories_before_creating_candidate() {
    let workspace = Workspace::new();
    let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    writer.start_file("metadata.json", options).unwrap();
    writer.write_all(META.as_bytes()).unwrap();
    writer.start_file("extension.js", options).unwrap();
    writer.write_all(b"x").unwrap();
    for index in 0..2048 {
        writer
            .start_file(format!("dir-{index}/data"), options)
            .unwrap();
        writer.write_all(b"x").unwrap();
    }
    let bytes = writer.finish().unwrap().into_inner();
    let error = validate(&bytes, digest(&bytes), &uuid(), 51).unwrap_err();
    assert_eq!(error.to_string(), "Too many staged filesystem entries");
    let error = stage(&bytes, digest(&bytes), &uuid(), 51, &workspace.0).unwrap_err();
    assert_eq!(error.to_string(), "Too many staged filesystem entries");
    assert_eq!(fs::read_dir(&workspace.0).unwrap().count(), 0);
}

#[test]
fn rejects_malformed_zip64_counts_offsets_and_locator_without_staging() {
    let original = basic(META);
    let end = original.len() - 22;
    assert_eq!(&original[end..end + 4], b"PK\x05\x06");
    // Insert a ZIP64 EOCD and locator ahead of the original EOCD. The small
    // ordinary archive lets the malformed 64-bit claims be tested without
    // allocating a huge input. Each claim must fail before candidate creation.
    for (count, size, offset, locator) in [
        (u64::MAX, 0, 0, end as u64),
        (4097, 0, 0, end as u64),
        (2, u64::MAX, 0, end as u64),
        (2, 0, u64::MAX, end as u64),
        (2, 0, 0, u64::MAX),
    ] {
        let mut bytes = original[..end].to_vec();
        bytes.extend_from_slice(b"PK\x06\x06");
        bytes.extend_from_slice(&44_u64.to_le_bytes());
        bytes.extend_from_slice(&45_u16.to_le_bytes());
        bytes.extend_from_slice(&45_u16.to_le_bytes());
        bytes.extend_from_slice(&0_u32.to_le_bytes());
        bytes.extend_from_slice(&0_u32.to_le_bytes());
        bytes.extend_from_slice(&count.to_le_bytes());
        bytes.extend_from_slice(&count.to_le_bytes());
        bytes.extend_from_slice(&size.to_le_bytes());
        bytes.extend_from_slice(&offset.to_le_bytes());
        bytes.extend_from_slice(b"PK\x06\x07");
        bytes.extend_from_slice(&0_u32.to_le_bytes());
        bytes.extend_from_slice(&locator.to_le_bytes());
        bytes.extend_from_slice(&1_u32.to_le_bytes());
        let mut eocd = original[end..].to_vec();
        eocd[8..20].fill(0xff);
        bytes.extend_from_slice(&eocd);
        assert!(validate(&bytes, digest(&bytes), &uuid(), 51).is_err());
        let workspace = Workspace::new();
        assert!(stage(&bytes, digest(&bytes), &uuid(), 51, &workspace.0).is_err());
        assert!(!workspace.0.join("candidate").exists());
    }
}
