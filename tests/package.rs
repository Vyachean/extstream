use std::io::{Cursor, Write};

use extstream::package::validate;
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
