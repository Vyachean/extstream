//! Validation and private staging of extension bundles. No live installation.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{Cursor, Read};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use serde::Deserialize;
use sha2::{Digest, Sha256};
use zip::read::Config;
use zip::unstable::read::ZipIterable;
use zip::{CompressionMethod, ZipArchive};

use crate::source::{ExtensionUuid, Sha256Digest};

pub const MAX_ARCHIVE_BYTES: u64 = 32 * 1024 * 1024;
pub(crate) const MAX_EXPANDED_BYTES: u64 = 128 * 1024 * 1024;
pub(crate) const MAX_ENTRIES: usize = 4096;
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
            Self::Io(error) => write!(f, "Package I/O failed: {error}"),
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
    pub version: Option<serde_json::Number>,
    pub version_name: Option<String>,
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
    // The installed-tree diagnostic also parses these optional fields.
    // Reject incompatible types before a package can create an intent.
    version: Option<serde_json::Number>,
    #[serde(rename = "version-name")]
    version_name: Option<String>,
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
    inspect_with_layout(bytes, expected_digest, expected_uuid, gnome_major).map(|(info, _)| info)
}

fn inspect_with_layout(
    bytes: &[u8],
    expected_digest: Sha256Digest,
    expected_uuid: Option<&ExtensionUuid>,
    gnome_major: u32,
) -> Result<(PackageInfo, BTreeSet<PathBuf>), PackageError> {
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

    // Use the same bounded filesystem layout for validation and staging.
    // Include implicit parents and reject file/directory conflicts.
    let files = paths.values().filter(|directory| !**directory).count();
    let mut directories = BTreeSet::new();
    for (path, is_directory) in &paths {
        let mut directory = if *is_directory {
            Some(path.as_str())
        } else {
            path.rsplit_once('/').map(|(parent, _)| parent)
        };
        while let Some(parent) = directory {
            if paths.get(parent) == Some(&false) {
                return Err(PackageError::Invalid("ZIP file/directory conflict"));
            }
            directories.insert(PathBuf::from(parent));
            if files + directories.len() > MAX_ENTRIES {
                return Err(PackageError::Invalid("Too many staged filesystem entries"));
            }
            directory = parent.rsplit_once('/').map(|(parent, _)| parent);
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

    Ok((
        PackageInfo {
            uuid,
            name: meta.name,
            version: meta.version,
            version_name: meta.version_name,
            shell_versions: meta.shell_versions,
            entries: count,
            expanded_bytes: expanded,
        },
        directories,
    ))
}

// Normalize trailing separators and dot components before lstat; never
// reinterpret a parent component through a potentially linked ancestor.
pub(crate) fn normalized_absolute(path: &Path) -> Result<PathBuf, PackageError> {
    if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return Err(PackageError::Invalid(
            "Expected an absolute path without parent components",
        ));
    }
    Ok(path.components().collect())
}

/// Validate the exact bytes and extract only into a new private candidate.
/// The caller must allocate an owner-only workspace on the intended filesystem,
/// outside all GNOME-scanned directories, with trusted ancestors and no other
/// same-user writers. This is not an installation or an authorization check.
/// An existing candidate is never reused or overwritten. On I/O failure a
/// partial candidate may remain; the caller must not treat it as ready.
pub fn stage(
    bytes: &[u8],
    digest: Sha256Digest,
    uuid: &ExtensionUuid,
    gnome_major: u32,
    workspace: &Path,
) -> Result<PackageInfo, PackageError> {
    if nix::unistd::geteuid().is_root() || !workspace.is_absolute() {
        return Err(PackageError::Invalid(
            "Expected a non-root private staging workspace",
        ));
    }
    let workspace = normalized_absolute(workspace)?;
    let meta = fs::symlink_metadata(&workspace)?;
    if !meta.is_dir() || meta.uid() != nix::unistd::geteuid().as_raw() || meta.mode() & 0o077 != 0 {
        return Err(PackageError::Invalid(
            "Staging workspace must be private and owned by this user",
        ));
    }
    // No filesystem changes until full validation, including the digest,
    // CRCs, header consistency, metadata and all expanded bytes, has passed.
    let (info, directories) = inspect_with_layout(bytes, digest, Some(uuid), gnome_major)?;
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    let candidate = workspace.join("candidate");
    #[cfg(test)]
    crate::faults::hit("prepare-create-candidate")?;
    create_private_directory(&candidate)?;
    for directory in &directories {
        create_private_directory(&candidate.join(directory))?;
    }
    let mut expanded = 0u64;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        if entry.is_dir() {
            continue;
        }
        let name = std::str::from_utf8(entry.name_raw())
            .map_err(|_| PackageError::Invalid("ZIP paths must be UTF-8"))?;
        let path = PathBuf::from(safe_path(name, false)?);
        let size = entry.size();
        let limit = (MAX_EXPANDED_BYTES - expanded).min(size);
        if size > limit {
            return Err(PackageError::Invalid("Staged size limit exceeded"));
        }
        // Owner-only files; preserve whether an ordinary file is executable,
        // never preserve setuid/setgid, ownership or untrusted permissions.
        let mode = if entry.unix_mode().is_some_and(|mode| mode & 0o111 != 0) {
            0o700
        } else {
            0o600
        };
        let mut output = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(candidate.join(path))?;
        #[cfg(test)]
        crate::faults::hit("prepare-entry-write")?;
        let written = std::io::copy(&mut (&mut entry).take(limit + 1), &mut output)?;
        if written != size {
            return Err(PackageError::Invalid("Staged entry size mismatch"));
        }
        expanded += written;
        output.set_permissions(fs::Permissions::from_mode(mode))?;
        #[cfg(test)]
        crate::faults::hit("prepare-entry-sync")?;
        output.sync_all()?;
    }
    if expanded != info.expanded_bytes {
        return Err(PackageError::Invalid("Staged expanded size mismatch"));
    }
    // A descendant sorts after its parent. Flush descendants before parents.
    for directory in directories.iter().rev() {
        File::open(candidate.join(directory))?.sync_all()?;
    }
    #[cfg(test)]
    crate::faults::hit("prepare-candidate-sync")?;
    File::open(&candidate)?.sync_all()?;
    File::open(workspace)?.sync_all()?;
    Ok(info)
}

// New paths only, inside the trusted workspace. Normalize inherited setgid
// and restrictive umasks without ever granting group or other access.
fn create_private_directory(path: &Path) -> Result<(), PackageError> {
    DirBuilder::new().mode(0o700).create(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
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
