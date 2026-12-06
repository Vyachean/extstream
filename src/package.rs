//! Read-only validation of an extension bundle. No extraction or installation.

use std::collections::BTreeMap;
use std::fmt;
use std::io::{Cursor, Read};

use serde::Deserialize;
use sha2::{Digest, Sha256};
use zip::read::Config;
use zip::unstable::read::ZipIterable;
use zip::{CompressionMethod, ZipArchive};

use crate::source::{ExtensionUuid, Sha256Digest};

pub const MAX_ARCHIVE_BYTES: u64 = 32 * 1024 * 1024;
const MAX_EXPANDED_BYTES: u64 = 128 * 1024 * 1024;
const MAX_ENTRIES: usize = 4096;
const MAX_METADATA_BYTES: u64 = 64 * 1024;

#[derive(Debug)]
pub enum PackageError {
    Invalid(&'static str),
    Zip(zip::result::ZipError),
    Io(std::io::Error),
    Metadata(serde_json::Error),
}

impl fmt::Display for PackageError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Invalid(message) => f.write_str(message),
            Self::Zip(_) => f.write_str("Invalid or unsupported ZIP archive"),
            Self::Io(_) => f.write_str("Failed to read package data"),
            Self::Metadata(_) => f.write_str("Invalid extension metadata JSON"),
        }
    }
}

impl std::error::Error for PackageError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Zip(error) => Some(error),
            Self::Io(error) => Some(error),
            Self::Metadata(error) => Some(error),
            Self::Invalid(_) => None,
        }
    }
}

impl From<zip::result::ZipError> for PackageError {
    fn from(error: zip::result::ZipError) -> Self {
        Self::Zip(error)
    }
}

impl From<std::io::Error> for PackageError {
    fn from(error: std::io::Error) -> Self {
        Self::Io(error)
    }
}

#[derive(Debug)]
pub struct PackageInfo {
    pub uuid: ExtensionUuid,
    pub name: String,
    pub shell_versions: Vec<String>,
    pub entries: usize,
    pub expanded_bytes: u64,
}

#[derive(Deserialize)]
struct Metadata {
    uuid: String,
    name: String,
    description: String,
    #[serde(rename = "shell-version")]
    shell_versions: Vec<String>,
}

/// Validate a package against an explicitly chosen digest, UUID and stable
/// GNOME major version. The digest is an integrity check, not authentication.
/// The byte slice is never written to disk and no package code is executed.
pub fn validate(
    bytes: &[u8],
    expected_digest: Sha256Digest,
    expected_uuid: &ExtensionUuid,
    gnome_major: u32,
) -> Result<PackageInfo, PackageError> {
    inspect(bytes, expected_digest, Some(expected_uuid), gnome_major)
}

/// The registration workflow obtains the UUID from the validated archive,
/// then displays it for explicit confirmation. Updates must pin the UUID.
pub(crate) fn inspect(
    bytes: &[u8],
    expected_digest: Sha256Digest,
    expected_uuid: Option<&ExtensionUuid>,
    gnome_major: u32,
) -> Result<PackageInfo, PackageError> {
    if bytes.is_empty() || bytes.len() as u64 > MAX_ARCHIVE_BYTES {
        return Err(PackageError::Invalid(
            "Package exceeds compressed size limit or is empty",
        ));
    }
    if gnome_major < 45 {
        return Err(PackageError::Invalid(
            "Only GNOME 45 and later stable majors are accepted by this validator",
        ));
    }
    let actual: [u8; 32] = Sha256::digest(bytes).into();
    if &actual != expected_digest.as_bytes() {
        return Err(PackageError::Invalid("SHA-256 mismatch"));
    }

    // Both readers search for an end-of-central-directory record within the
    // last 22 + 65536 bytes. Reject multiple signatures conservatively so the
    // indexed reader cannot fall back to a different EOCD after preflight.
    // This can reject otherwise valid archives containing the magic in data.
    let tail = &bytes[bytes.len().saturating_sub(22 + 65536)..];
    if tail
        .windows(4)
        .filter(|window| *window == b"PK\x05\x06")
        .take(2)
        .count()
        != 1
    {
        return Err(PackageError::Invalid("Ambiguous or missing ZIP end record"));
    }
    let preflight = ZipIterable::try_new(Cursor::new(bytes), Config::default())?;
    if preflight.is_empty() || preflight.len() > MAX_ENTRIES {
        return Err(PackageError::Invalid(
            "Invalid ZIP entry count before indexing",
        ));
    }
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    if archive.len() != preflight.len() {
        return Err(PackageError::Invalid("ZIP preflight entry count mismatch"));
    }
    if archive.is_empty() || archive.len() > MAX_ENTRIES {
        return Err(PackageError::Invalid("Invalid ZIP entry count"));
    }
    if archive.offset() != 0
        || archive.has_duplicate_names()
        || archive.has_overlapping_entries()?
    {
        return Err(PackageError::Invalid("Ambiguous ZIP layout"));
    }
    archive.validate_header_consistency()?;

    let count = archive.len();
    let mut paths = BTreeMap::new();
    let mut expanded = 0u64;
    let mut metadata = None;
    let mut has_entrypoint = false;

    for index in 0..count {
        let mut entry = archive.by_index(index)?;
        let directory = entry.is_dir();
        if entry.encrypted()
            || entry.is_symlink()
            || !matches!(
                entry.compression(),
                CompressionMethod::Stored | CompressionMethod::Deflated
            )
        {
            return Err(PackageError::Invalid(
                "Unsupported ZIP entry type or compression",
            ));
        }
        if let Some(mode) = entry.unix_mode() {
            let file_type = mode & 0o170000;
            if mode & 0o7000 != 0
                || (file_type != 0 && file_type != if directory { 0o040000 } else { 0o100000 })
            {
                return Err(PackageError::Invalid(
                    "Special ZIP file type or permissions",
                ));
            }
        }
        let raw_name = std::str::from_utf8(entry.name_raw())
            .map_err(|_| PackageError::Invalid("ZIP paths must be UTF-8"))?;
        let decoded = entry.name()?;
        if raw_name != decoded.as_ref() {
            return Err(PackageError::Invalid("Conflicting ZIP path encodings"));
        }
        let path = safe_path(raw_name, directory)?.to_owned();
        if paths.insert(path.clone(), directory).is_some() {
            return Err(PackageError::Invalid("Duplicate ZIP path"));
        }
        if directory && entry.size() != 0 {
            return Err(PackageError::Invalid("Directory entry contains data"));
        }
        let declared = entry.size();
        let remaining = MAX_EXPANDED_BYTES - expanded;
        let limit = if path == "metadata.json" {
            remaining.min(MAX_METADATA_BYTES)
        } else {
            remaining
        };
        if declared > limit {
            return Err(PackageError::Invalid("ZIP expanded size limit exceeded"));
        }
        let mut reader = (&mut entry).take(limit + 1);
        let read = if path == "metadata.json" {
            if directory {
                return Err(PackageError::Invalid("metadata.json is not a file"));
            }
            let mut data = Vec::new();
            let read = reader.read_to_end(&mut data)? as u64;
            metadata = Some(data);
            read
        } else {
            if path == "extension.js" && !directory && declared > 0 {
                has_entrypoint = true;
            }
            std::io::copy(&mut reader, &mut std::io::sink())?
        };
        if read != declared || read > limit {
            return Err(PackageError::Invalid(
                "ZIP entry size mismatch or limit exceeded",
            ));
        }
        expanded += read;
    }

    // Check every ancestor; a regular file must not also be a directory.
    for path in paths.keys() {
        let mut ancestor = path.as_str();
        while let Some((parent, _)) = ancestor.rsplit_once('/') {
            if paths.get(parent) == Some(&false) {
                return Err(PackageError::Invalid("ZIP file/directory conflict"));
            }
            ancestor = parent;
        }
    }

    if !has_entrypoint {
        return Err(PackageError::Invalid("Missing or empty root extension.js"));
    }
    let metadata = metadata.ok_or(PackageError::Invalid("Missing root metadata.json"))?;
    let meta: Metadata = serde_json::from_slice(&metadata).map_err(PackageError::Metadata)?;
    let uuid: ExtensionUuid = meta
        .uuid
        .parse()
        .map_err(|_| PackageError::Invalid("Invalid extension UUID"))?;
    if expected_uuid.is_some_and(|expected| expected != &uuid) {
        return Err(PackageError::Invalid("Extension UUID mismatch"));
    }
    if meta.name.trim().is_empty()
        || meta.description.trim().is_empty()
        || meta.shell_versions.is_empty()
        || meta.shell_versions.iter().any(|version| version.is_empty())
    {
        return Err(PackageError::Invalid("Missing required extension metadata"));
    }
    // Exact stable major match, not a prefix match or an inference from tags.
    if !meta.shell_versions.contains(&gnome_major.to_string()) {
        return Err(PackageError::Invalid(
            "GNOME version not explicitly supported",
        ));
    }

    Ok(PackageInfo {
        uuid,
        name: meta.name,
        shell_versions: meta.shell_versions,
        entries: count,
        expanded_bytes: expanded,
    })
}

fn safe_path(name: &str, directory: bool) -> Result<&str, PackageError> {
    let path = if directory {
        name.strip_suffix('/').unwrap_or(name)
    } else {
        name
    };
    if path.len() > 1024
        || path.contains(['\\', ':'])
        || path.chars().any(char::is_control)
        || path.split('/').count() > 32
        || path.split('/').any(|component| {
            component.is_empty() || component == "." || component == ".." || component.len() > 255
        })
    {
        return Err(PackageError::Invalid("Unsafe or unsupported ZIP path"));
    }
    Ok(path)
}
