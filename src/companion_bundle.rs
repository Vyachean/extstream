//! Verification of the offline companion package against compiled source.
//!
//! Trust is anchored in the companion sources compiled into this binary, not in
//! a checksum or copy beside the archive. A candidate must have the fixed
//! thirty-four-member canonical layout written by `scripts/companion_bundle.py`, and
//! every member must equal the compiled bytes. `metadata.json` is compared as
//! strict typed JSON with only the version fields taken from this crate's
//! version. Nothing here writes files, runs GNOME code or touches the network.

use std::borrow::Cow;
use std::fmt;
use std::io::{Cursor, Read};
use std::path::Path;

use serde::{Deserialize, Serialize};
use zip::ZipArchive;

/// Largest accepted package, matching the renderer's limit.
pub const MAX_BUNDLE_BYTES: usize = 1024 * 1024;
/// Largest accepted member, matching the renderer's per-source limit.
pub const MAX_FILE_BYTES: u64 = 256 * 1024;
/// The exact member names, in the order the renderer writes them.
pub const FILES: [&str; 34] = [
    "metadata.json",
    "extension.js",
    "prefs.js",
    "preferences-ui.js",
    "preferences-ui-composition.js",
    "preferences-ui-controls.js",
    "preferences-ui-lifecycle.js",
    "preferences-window-lifecycle.js",
    "preferences-refresh.js",
    "preferences-source-list.js",
    "preferences-source-flow.js",
    "preferences-source-review.js",
    "preferences-operation.js",
    "preferences-presentation.js",
    "preferences-overview.js",
    "preferences-add-view.js",
    "preferences-install-flow.js",
    "preferences-source-view.js",
    "client.js",
    "client-io.js",
    "client-flags.js",
    "client-process.js",
    "client-trust.js",
    "client-errors.js",
    "client-operations.js",
    "client-sources.js",
    "client-json.js",
    "client-views.js",
    "client-review.js",
    "poll.js",
    "config.js",
    "install-link.js",
    "install-link-app.js",
    "LICENSE",
];

const METADATA: &str = "metadata.json";
const EXTENSION_JS: &[u8] = include_bytes!("../companion/extension.js");
const PREFS_JS: &[u8] = include_bytes!("../companion/prefs.js");
const PREFERENCES_UI_JS: &[u8] = include_bytes!("../companion/preferences-ui.js");
const PREFERENCES_UI_COMPOSITION_JS: &[u8] =
    include_bytes!("../companion/preferences-ui-composition.js");
const PREFERENCES_UI_CONTROLS_JS: &[u8] = include_bytes!("../companion/preferences-ui-controls.js");
const PREFERENCES_UI_LIFECYCLE_JS: &[u8] =
    include_bytes!("../companion/preferences-ui-lifecycle.js");
const PREFERENCES_WINDOW_LIFECYCLE_JS: &[u8] =
    include_bytes!("../companion/preferences-window-lifecycle.js");
const PREFERENCES_REFRESH_JS: &[u8] = include_bytes!("../companion/preferences-refresh.js");
const PREFERENCES_SOURCE_LIST_JS: &[u8] = include_bytes!("../companion/preferences-source-list.js");
const PREFERENCES_SOURCE_FLOW_JS: &[u8] = include_bytes!("../companion/preferences-source-flow.js");
const PREFERENCES_SOURCE_REVIEW_JS: &[u8] =
    include_bytes!("../companion/preferences-source-review.js");
const PREFERENCES_OPERATION_JS: &[u8] = include_bytes!("../companion/preferences-operation.js");
const PREFERENCES_PRESENTATION_JS: &[u8] =
    include_bytes!("../companion/preferences-presentation.js");
const PREFERENCES_OVERVIEW_JS: &[u8] = include_bytes!("../companion/preferences-overview.js");
const PREFERENCES_INSTALL_FLOW_JS: &[u8] =
    include_bytes!("../companion/preferences-install-flow.js");
const PREFERENCES_ADD_VIEW_JS: &[u8] = include_bytes!("../companion/preferences-add-view.js");
const PREFERENCES_SOURCE_VIEW_JS: &[u8] = include_bytes!("../companion/preferences-source-view.js");
const CLIENT_JS: &[u8] = include_bytes!("../companion/client.js");
const CLIENT_IO_JS: &[u8] = include_bytes!("../companion/client-io.js");
const CLIENT_FLAGS_JS: &[u8] = include_bytes!("../companion/client-flags.js");
const CLIENT_PROCESS_JS: &[u8] = include_bytes!("../companion/client-process.js");
const CLIENT_TRUST_JS: &[u8] = include_bytes!("../companion/client-trust.js");
const CLIENT_ERRORS_JS: &[u8] = include_bytes!("../companion/client-errors.js");
const CLIENT_OPERATIONS_JS: &[u8] = include_bytes!("../companion/client-operations.js");
const CLIENT_SOURCES_JS: &[u8] = include_bytes!("../companion/client-sources.js");
const CLIENT_JSON_JS: &[u8] = include_bytes!("../companion/client-json.js");
const CLIENT_VIEWS_JS: &[u8] = include_bytes!("../companion/client-views.js");
const CLIENT_REVIEW_JS: &[u8] = include_bytes!("../companion/client-review.js");
const POLL_JS: &[u8] = include_bytes!("../companion/poll.js");
const CONFIG_JS: &[u8] = include_bytes!("../companion/config.js");
const INSTALL_LINK_JS: &[u8] = include_bytes!("../companion/install-link.js");
const INSTALL_LINK_APP_JS: &[u8] = include_bytes!("../companion/install-link-app.js");
const LICENSE: &[u8] = include_bytes!("../LICENSE");
const METADATA_TEMPLATE: &[u8] = include_bytes!("../companion/metadata.json");

const LOCAL_SIGNATURE: &[u8] = b"PK\x03\x04";
const CENTRAL_SIGNATURE: &[u8] = b"PK\x01\x02";
const END_SIGNATURE: &[u8] = b"PK\x05\x06";
const END_LEN: usize = 22;
const LOCAL_LEN: usize = 30;
const CENTRAL_LEN: usize = 46;
/// DOS date for 1980-01-01, the fixed timestamp of every canonical member.
const FIXED_DOS_DATE: u16 = 0x21;
/// Host system in the high byte of "version made by" (Unix).
const UNIX_HOST: u16 = 3;
/// Regular file, mode 0644, in the high 16 bits of the external attributes.
const REGULAR_EXTERNAL: u32 = 0o100644 << 16;

/// A refusal with a plain-text reason. It never contains untrusted markup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanionError(String);

impl CompanionError {
    pub(crate) fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    pub fn message(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for CompanionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CompanionError {}

/// Package contents that match the compiled source identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedBundle {
    version: String,
    files: Vec<(&'static str, Cow<'static, [u8]>)>,
}

impl VerifiedBundle {
    /// The plain MAJOR.MINOR.PATCH version this bundle was verified for.
    pub fn version(&self) -> &str {
        &self.version
    }

    /// Verified member names and bytes in canonical order. Source bytes are
    /// the compiled copies; metadata is the canonical rendering of the check.
    pub fn files(&self) -> impl Iterator<Item = (&'static str, &[u8])> + '_ {
        self.files.iter().map(|(name, data)| (*name, data.as_ref()))
    }

    pub fn file(&self, name: &str) -> Option<&[u8]> {
        self.files()
            .find(|(member, _)| *member == name)
            .map(|(_, data)| data)
    }
}

/// Verify a candidate package against the compiled sources for this build.
pub fn verify(bytes: &[u8]) -> Result<VerifiedBundle, CompanionError> {
    verify_as(bytes, env!("CARGO_PKG_VERSION"))
}

/// Build the current compiled sources as a test bundle. Test builds only;
/// production reaches packages solely through [`verify`].
#[cfg(test)]
pub(crate) fn verify_fixture_for_tests() -> Result<VerifiedBundle, CompanionError> {
    synthetic_for_tests(env!("CARGO_PKG_VERSION"))
}

/// A predecessor-version bundle built from the compiled sources, for tests
/// that need a real earlier installation. Test builds only; it is never used
/// to validate a package.
#[cfg(test)]
pub(crate) fn synthetic_for_tests(version: &str) -> Result<VerifiedBundle, CompanionError> {
    let metadata = render_metadata(&expected_metadata(version)?)?;
    let mut files = Vec::with_capacity(FILES.len());
    for name in FILES {
        let data = if name == METADATA {
            Cow::Owned(metadata.clone())
        } else {
            Cow::Borrowed(compiled(name).ok_or_else(|| CompanionError::new("Unknown member"))?)
        };
        files.push((name, data));
    }
    Ok(VerifiedBundle {
        version: version.to_owned(),
        files,
    })
}

fn verify_as(bytes: &[u8], version: &str) -> Result<VerifiedBundle, CompanionError> {
    if bytes.len() > MAX_BUNDLE_BYTES {
        return Err(CompanionError::new(
            "Companion package exceeds the 1 MiB limit",
        ));
    }
    check_layout(bytes)?;
    let expected = expected_metadata(version)?;
    let mut archive = ZipArchive::new(Cursor::new(bytes))
        .map_err(|_| CompanionError::new("Companion package is not a valid ZIP archive"))?;
    let mut files = Vec::with_capacity(FILES.len());
    for (index, name) in FILES.iter().copied().enumerate() {
        let data = read_member(&mut archive, index)?;
        if name == METADATA {
            let candidate: Metadata = serde_json::from_slice(&data).map_err(|_| {
                CompanionError::new("Companion metadata is not strict metadata JSON")
            })?;
            if candidate != expected {
                return Err(CompanionError::new(format!(
                    "Companion metadata does not match Extstream {version}; reinstall the matching release package"
                )));
            }
            files.push((name, Cow::Owned(render_metadata(&expected)?)));
        } else {
            let source = compiled(name)
                .ok_or_else(|| CompanionError::new("Unknown companion member in build"))?;
            if data != source {
                return Err(CompanionError::new(format!(
                    "Companion package member {name} differs from the source compiled into this build"
                )));
            }
            files.push((name, Cow::Borrowed(source)));
        }
    }
    Ok(VerifiedBundle {
        version: version.to_owned(),
        files,
    })
}

/// Strict typed view of `companion/metadata.json`. Duplicate and unknown
/// fields are rejected by serde, so the comparison sees exactly these keys.
#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Metadata {
    uuid: String,
    name: String,
    description: String,
    url: String,
    #[serde(rename = "shell-version")]
    shell_version: Vec<String>,
    #[serde(rename = "version-name")]
    version_name: String,
    version: u64,
}

fn expected_metadata(version: &str) -> Result<Metadata, CompanionError> {
    let mut metadata: Metadata = serde_json::from_slice(METADATA_TEMPLATE)
        .map_err(|_| CompanionError::new("Compiled companion metadata template is invalid"))?;
    metadata.version_name = version.to_owned();
    metadata.version = numeric_version(version)?;
    Ok(metadata)
}

fn render_metadata(metadata: &Metadata) -> Result<Vec<u8>, CompanionError> {
    let mut text = serde_json::to_string_pretty(metadata)
        .map_err(|_| CompanionError::new("Could not render companion metadata"))?;
    text.push('\n');
    Ok(text.into_bytes())
}

/// Return the GNOME numeric encoding of a plain MAJOR.MINOR.PATCH version.
/// Each part is a canonical decimal of at most three digits, so the result is
/// bounded by 999999999 and matches the renderer.
pub fn numeric_version(value: &str) -> Result<u64, CompanionError> {
    let refused =
        || CompanionError::new("Expected a plain MAJOR.MINOR.PATCH version within 999.999.999");
    let parts: Vec<&str> = value.split('.').collect();
    if parts.len() != 3 {
        return Err(refused());
    }
    let mut numbers = [0u64; 3];
    for (slot, part) in numbers.iter_mut().zip(parts) {
        let canonical = !part.is_empty()
            && part.len() <= 3
            && part.bytes().all(|byte| byte.is_ascii_digit())
            && (part == "0" || !part.starts_with('0'));
        if !canonical {
            return Err(refused());
        }
        *slot = part.parse().map_err(|_| refused())?;
    }
    Ok(numbers[0] * 1_000_000 + numbers[1] * 1_000 + numbers[2])
}

fn compiled(name: &str) -> Option<&'static [u8]> {
    Some(match name {
        "extension.js" => EXTENSION_JS,
        "prefs.js" => PREFS_JS,
        "preferences-ui.js" => PREFERENCES_UI_JS,
        "preferences-ui-composition.js" => PREFERENCES_UI_COMPOSITION_JS,
        "preferences-ui-controls.js" => PREFERENCES_UI_CONTROLS_JS,
        "preferences-ui-lifecycle.js" => PREFERENCES_UI_LIFECYCLE_JS,
        "preferences-window-lifecycle.js" => PREFERENCES_WINDOW_LIFECYCLE_JS,
        "preferences-refresh.js" => PREFERENCES_REFRESH_JS,
        "preferences-source-list.js" => PREFERENCES_SOURCE_LIST_JS,
        "preferences-source-flow.js" => PREFERENCES_SOURCE_FLOW_JS,
        "preferences-source-review.js" => PREFERENCES_SOURCE_REVIEW_JS,
        "preferences-operation.js" => PREFERENCES_OPERATION_JS,
        "preferences-presentation.js" => PREFERENCES_PRESENTATION_JS,
        "preferences-overview.js" => PREFERENCES_OVERVIEW_JS,
        "preferences-add-view.js" => PREFERENCES_ADD_VIEW_JS,
        "preferences-install-flow.js" => PREFERENCES_INSTALL_FLOW_JS,
        "preferences-source-view.js" => PREFERENCES_SOURCE_VIEW_JS,
        "client.js" => CLIENT_JS,
        "client-io.js" => CLIENT_IO_JS,
        "client-flags.js" => CLIENT_FLAGS_JS,
        "client-process.js" => CLIENT_PROCESS_JS,
        "client-trust.js" => CLIENT_TRUST_JS,
        "client-errors.js" => CLIENT_ERRORS_JS,
        "client-operations.js" => CLIENT_OPERATIONS_JS,
        "client-sources.js" => CLIENT_SOURCES_JS,
        "client-json.js" => CLIENT_JSON_JS,
        "client-views.js" => CLIENT_VIEWS_JS,
        "client-review.js" => CLIENT_REVIEW_JS,
        "poll.js" => POLL_JS,
        "config.js" => CONFIG_JS,
        "install-link.js" => INSTALL_LINK_JS,
        "install-link-app.js" => INSTALL_LINK_APP_JS,
        "LICENSE" => LICENSE,
        _ => return None,
    })
}

fn malformed() -> CompanionError {
    CompanionError::new("Companion package is truncated or malformed")
}

fn bytes_at(data: &[u8], at: usize, len: usize) -> Result<&[u8], CompanionError> {
    at.checked_add(len)
        .and_then(|end| data.get(at..end))
        .ok_or_else(malformed)
}

fn u16_at(data: &[u8], at: usize) -> Result<u16, CompanionError> {
    let bytes: [u8; 2] = bytes_at(data, at, 2)?.try_into().map_err(|_| malformed())?;
    Ok(u16::from_le_bytes(bytes))
}

fn u32_at(data: &[u8], at: usize) -> Result<u32, CompanionError> {
    let bytes: [u8; 4] = bytes_at(data, at, 4)?.try_into().map_err(|_| malformed())?;
    Ok(u32::from_le_bytes(bytes))
}

/// Enforce the renderer's exact container shape without reimplementing its
/// encoder: the end record is final with no comment, the central directory is
/// contiguous from offset zero, and each member is a stored, unencrypted,
/// unpadded regular file whose local and central records agree.
fn check_layout(data: &[u8]) -> Result<(), CompanionError> {
    let end = data.len().checked_sub(END_LEN).ok_or_else(malformed)?;
    if bytes_at(data, end, 4)? != END_SIGNATURE
        || u16_at(data, end + 4)? != 0
        || u16_at(data, end + 6)? != 0
        || u16_at(data, end + 8)? != FILES.len() as u16
        || u16_at(data, end + 10)? != FILES.len() as u16
        || u16_at(data, end + 20)? != 0
    {
        return Err(CompanionError::new(
            "Companion package has a missing, commented or trailing ZIP end record",
        ));
    }
    let central_size = u32_at(data, end + 12)? as usize;
    let central_start = u32_at(data, end + 16)? as usize;
    if central_start.checked_add(central_size) != Some(end) {
        return Err(CompanionError::new(
            "Companion package central directory is not contiguous with its end record",
        ));
    }

    let mut local = 0usize;
    let mut central = central_start;
    for name in FILES {
        let c = central;
        let n = name.len();
        if bytes_at(data, c, 4)? != CENTRAL_SIGNATURE
            || u16_at(data, c + 4)? >> 8 != UNIX_HOST
            || u16_at(data, c + 8)? != 0
            || u16_at(data, c + 10)? != 0
            || u16_at(data, c + 12)? != 0
            || u16_at(data, c + 14)? != FIXED_DOS_DATE
            || u16_at(data, c + 28)? as usize != n
            || u16_at(data, c + 30)? != 0
            || u16_at(data, c + 32)? != 0
            || u16_at(data, c + 34)? != 0
            || u32_at(data, c + 38)? != REGULAR_EXTERNAL
            || u32_at(data, c + 42)? as usize != local
            || bytes_at(data, c + CENTRAL_LEN, n)? != name.as_bytes()
        {
            return Err(CompanionError::new(format!(
                "Companion package entry {name} is not the canonical regular stored member"
            )));
        }
        let crc = u32_at(data, c + 16)?;
        let size = u32_at(data, c + 20)?;
        if size != u32_at(data, c + 24)? || u64::from(size) > MAX_FILE_BYTES {
            return Err(CompanionError::new(format!(
                "Companion package entry {name} has a size mismatch or exceeds 256 KiB"
            )));
        }

        let l = local;
        if bytes_at(data, l, 4)? != LOCAL_SIGNATURE
            || u16_at(data, l + 6)? != 0
            || u16_at(data, l + 8)? != 0
            || u16_at(data, l + 10)? != 0
            || u16_at(data, l + 12)? != FIXED_DOS_DATE
            || u32_at(data, l + 14)? != crc
            || u32_at(data, l + 18)? != size
            || u32_at(data, l + 22)? != size
            || u16_at(data, l + 26)? as usize != n
            || u16_at(data, l + 28)? != 0
            || bytes_at(data, l + LOCAL_LEN, n)? != name.as_bytes()
        {
            return Err(CompanionError::new(format!(
                "Companion package entry {name} local header disagrees with its directory record"
            )));
        }
        local = l
            .checked_add(LOCAL_LEN + n + size as usize)
            .ok_or_else(malformed)?;
        central = c + CENTRAL_LEN + n;
    }
    if local != central_start || central != end {
        return Err(CompanionError::new(
            "Companion package has extra, missing or reordered entries",
        ));
    }
    Ok(())
}

fn read_member(
    archive: &mut ZipArchive<Cursor<&[u8]>>,
    index: usize,
) -> Result<Vec<u8>, CompanionError> {
    let mut entry = archive
        .by_index(index)
        .map_err(|_| CompanionError::new("Companion package entry is corrupt"))?;
    let declared = entry.size();
    if declared > MAX_FILE_BYTES {
        return Err(CompanionError::new(
            "Companion package entry exceeds 256 KiB",
        ));
    }
    let mut data = Vec::with_capacity(declared as usize);
    // The reader enforces the stored CRC-32 at end of stream.
    (&mut entry)
        .take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|_| {
            CompanionError::new("Companion package entry is corrupt or fails its CRC-32")
        })?;
    if data.len() as u64 != declared {
        return Err(CompanionError::new("Companion package entry size mismatch"));
    }
    Ok(data)
}

/// Render the packaged `config.js` for one verified executable path.
///
/// The constant header is followed by a single JSON string literal, so the
/// path is data, never code. The path must be absolute UTF-8 without control
/// characters; callers pass only a path produced by `companion_location`.
pub fn render_config(executable: &Path) -> Result<String, CompanionError> {
    let text = executable
        .to_str()
        .filter(|value| executable.is_absolute() && !value.chars().any(char::is_control))
        .ok_or_else(|| {
            CompanionError::new(
                "Configured executable must be an absolute UTF-8 path without control characters",
            )
        })?;
    let literal = serde_json::to_string(text)
        .map_err(|_| CompanionError::new("Could not encode the executable path"))?;
    Ok(format!(
        "// Rendered by extstream from the verified installation executable.\nexport const executablePath = {literal};\n"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    const VERSION: &str = env!("CARGO_PKG_VERSION");

    /// Render the current compiled members into the canonical test archive.
    /// This stays coupled to source, not to a checked-in current-version ZIP.
    fn fixture_bytes() -> Vec<u8> {
        let bundle = synthetic_for_tests(VERSION).unwrap();
        let entries = bundle
            .files()
            .map(|(name, data)| Entry::canonical(name, data.to_vec()))
            .collect::<Vec<_>>();
        build(&entries, &[])
    }

    /// Read every member of an archive through the zip crate, for test rebuilds.
    fn members(data: &[u8]) -> Vec<(String, Vec<u8>)> {
        let mut archive = ZipArchive::new(Cursor::new(data)).unwrap();
        (0..archive.len())
            .map(|index| {
                let mut entry = archive.by_index(index).unwrap();
                let name = entry.name().unwrap().into_owned();
                let mut data = Vec::new();
                entry.read_to_end(&mut data).unwrap();
                (name, data)
            })
            .collect()
    }

    fn crc32(data: &[u8]) -> u32 {
        let mut crc = 0xFFFF_FFFFu32;
        for byte in data {
            crc ^= u32::from(*byte);
            for _ in 0..8 {
                let mask = (crc & 1).wrapping_neg();
                crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
        !crc
    }

    /// Raw test encoder for exact negative layouts. Canonical entries match
    /// the renderer; callers override name, method, mode or trailing bytes.
    struct Entry {
        name: String,
        data: Vec<u8>,
        method: u16,
        external: u32,
    }

    impl Entry {
        fn canonical(name: &str, data: Vec<u8>) -> Self {
            Self {
                name: name.to_owned(),
                data,
                method: 0,
                external: REGULAR_EXTERNAL,
            }
        }
    }

    fn push16(out: &mut Vec<u8>, value: u16) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn push32(out: &mut Vec<u8>, value: u32) {
        out.extend_from_slice(&value.to_le_bytes());
    }

    fn build(entries: &[Entry], trailing: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for entry in entries {
            let offset = out.len() as u32;
            let crc = crc32(&entry.data);
            let size = entry.data.len() as u32;
            out.extend_from_slice(LOCAL_SIGNATURE);
            push16(&mut out, 20);
            push16(&mut out, 0);
            push16(&mut out, entry.method);
            push16(&mut out, 0);
            push16(&mut out, FIXED_DOS_DATE);
            push32(&mut out, crc);
            push32(&mut out, size);
            push32(&mut out, size);
            push16(&mut out, entry.name.len() as u16);
            push16(&mut out, 0);
            out.extend_from_slice(entry.name.as_bytes());
            out.extend_from_slice(&entry.data);

            central.extend_from_slice(CENTRAL_SIGNATURE);
            push16(&mut central, (UNIX_HOST << 8) | 20);
            push16(&mut central, 20);
            push16(&mut central, 0);
            push16(&mut central, entry.method);
            push16(&mut central, 0);
            push16(&mut central, FIXED_DOS_DATE);
            push32(&mut central, crc);
            push32(&mut central, size);
            push32(&mut central, size);
            push16(&mut central, entry.name.len() as u16);
            push16(&mut central, 0);
            push16(&mut central, 0);
            push16(&mut central, 0);
            push16(&mut central, 0);
            push32(&mut central, entry.external);
            push32(&mut central, offset);
            central.extend_from_slice(entry.name.as_bytes());
        }
        let central_start = out.len() as u32;
        out.extend_from_slice(&central);
        out.extend_from_slice(END_SIGNATURE);
        push16(&mut out, 0);
        push16(&mut out, 0);
        push16(&mut out, entries.len() as u16);
        push16(&mut out, entries.len() as u16);
        push32(&mut out, central.len() as u32);
        push32(&mut out, central_start);
        push16(&mut out, 0);
        out.extend_from_slice(trailing);
        out
    }

    fn canonical_entries(data: &[(String, Vec<u8>)]) -> Vec<Entry> {
        data.iter()
            .map(|(name, bytes)| Entry::canonical(name, bytes.clone()))
            .collect()
    }

    fn rebuild_with(mutate: impl FnOnce(&mut Vec<(String, Vec<u8>)>)) -> Vec<u8> {
        let mut parts = members(&fixture_bytes());
        mutate(&mut parts);
        build(&canonical_entries(&parts), &[])
    }

    fn member_mut<'a>(parts: &'a mut [(String, Vec<u8>)], name: &str) -> &'a mut Vec<u8> {
        &mut parts
            .iter_mut()
            .find(|(member, _)| member == name)
            .unwrap()
            .1
    }

    #[test]
    fn canonical_test_encoder_reproduces_the_renderer_layout() {
        let fixture = fixture_bytes();
        let rebuilt = build(&canonical_entries(&members(&fixture)), &[]);
        assert_eq!(rebuilt, fixture);
        assert!(verify_as(&rebuilt, VERSION).is_ok());
    }

    #[test]
    fn compiled_test_bundle_verifies_against_source_identity() {
        let fixture = fixture_bytes();
        let bundle = verify_as(&fixture, VERSION).unwrap();
        assert_eq!(bundle.version(), VERSION);
        let names: Vec<&str> = bundle.files().map(|(name, _)| name).collect();
        assert_eq!(names, FILES);
        assert_eq!(bundle.file("extension.js"), Some(EXTENSION_JS));
        assert_eq!(bundle.file("prefs.js"), Some(PREFS_JS));
        assert_eq!(bundle.file("client.js"), Some(CLIENT_JS));
        assert_eq!(bundle.file("poll.js"), Some(POLL_JS));
        assert_eq!(bundle.file("config.js"), Some(CONFIG_JS));
        assert_eq!(bundle.file("LICENSE"), Some(LICENSE));
        let metadata: Metadata = serde_json::from_slice(bundle.file(METADATA).unwrap()).unwrap();
        assert_eq!(metadata.version_name, VERSION);
        assert_eq!(metadata.version, numeric_version(VERSION).unwrap());
        assert_eq!(metadata.uuid, "extstream@vyachean.github.io");
        let template: Metadata = serde_json::from_slice(METADATA_TEMPLATE).unwrap();
        assert_eq!(metadata.shell_version, template.shell_version);
    }

    #[test]
    fn public_entry_point_verifies_compiled_sources_at_this_build_version() {
        let version = env!("CARGO_PKG_VERSION");
        let entries: Vec<Entry> = FILES
            .iter()
            .map(|name| {
                let data = if *name == METADATA {
                    render_metadata(&expected_metadata(version).unwrap()).unwrap()
                } else {
                    compiled(name).unwrap().to_vec()
                };
                Entry::canonical(name, data)
            })
            .collect();
        let bundle = verify(&build(&entries, &[])).unwrap();
        assert_eq!(bundle.version(), version);
        assert_eq!(bundle.file("extension.js"), Some(EXTENSION_JS));
        assert_eq!(bundle.file("LICENSE"), Some(LICENSE));
        assert_eq!(bundle.file("config.js"), Some(CONFIG_JS));
    }

    #[test]
    fn compiled_template_and_placeholder_are_the_expected_identity() {
        let template: Metadata = serde_json::from_slice(METADATA_TEMPLATE).unwrap();
        assert_eq!(template.uuid, "extstream@vyachean.github.io");
        assert_eq!(template.shell_version, ["51"]);
        assert_eq!(template.url, "https://github.com/Vyachean/extstream");
        assert!(template.description.contains("Extstream command line tool"));
        assert_eq!(
            CONFIG_JS,
            b"// Replaced by setup/package rendering with the trusted canonical executable.\n// A source checkout deliberately has no executable configured.\nexport const executablePath = null;\n"
        );
    }

    #[test]
    fn same_version_source_tampering_is_rejected() {
        for (name, change) in [
            ("extension.js", b"// tamper\n".to_vec()),
            ("prefs.js", b"// tamper\n".to_vec()),
            ("client.js", b"// tamper\n".to_vec()),
            ("poll.js", b"// tamper\n".to_vec()),
            ("LICENSE", b"Different license\n".to_vec()),
            (
                "config.js",
                b"export const executablePath = \"/tmp/x\";\n".to_vec(),
            ),
        ] {
            let tampered = rebuild_with(|parts| {
                let data = member_mut(parts, name);
                data.extend_from_slice(&change);
            });
            let error = verify_as(&tampered, VERSION).unwrap_err();
            assert!(error.message().contains(name), "{name}: {error}");
        }
    }

    #[test]
    fn metadata_identity_version_and_shape_tampering_is_rejected() {
        let good = members(&fixture_bytes());
        let original = String::from_utf8(
            good.iter()
                .find(|(member, _)| member == METADATA)
                .unwrap()
                .1
                .clone(),
        )
        .unwrap();
        let numeric = numeric_version(VERSION).unwrap().to_string();
        let cases = [
            (
                "version-name",
                original.replace(&format!("\"{VERSION}\""), "\"0.0.0\""),
            ),
            ("numeric version", original.replace(&numeric, "0")),
            (
                "uuid",
                original.replace("extstream@vyachean.github.io", "other@example.org"),
            ),
            ("name", original.replace("\"Extstream\"", "\"Other\"")),
            (
                "shell string",
                original.replace("[\n    \"51\"\n  ]", "\"51\""),
            ),
            ("shell integer", original.replace("\"51\"", "51")),
            (
                "duplicate uuid",
                original.replacen(
                    "{\n",
                    "{\n  \"uuid\": \"extstream@vyachean.github.io\",\n",
                    1,
                ),
            ),
            (
                "unknown field",
                original.replacen("{\n", "{\n  \"extra\": true,\n", 1),
            ),
            (
                "float version",
                original.replace(&numeric, &format!("{numeric}.0")),
            ),
            ("trailing json", format!("{original}{{}}")),
            ("malformed json", original.replacen("{", "[", 1)),
        ];
        for (label, text) in cases {
            let tampered = rebuild_with(|parts| {
                *member_mut(parts, METADATA) = text.clone().into_bytes();
            });
            assert!(verify_as(&tampered, VERSION).is_err(), "accepted {label}");
        }
        let metadata_missing = rebuild_with(|parts| {
            *member_mut(parts, METADATA) = b"{\"uuid\":\"extstream@vyachean.github.io\"}".to_vec();
        });
        assert!(verify_as(&metadata_missing, VERSION).is_err());
    }

    #[test]
    fn metadata_version_must_match_the_running_version() {
        let fixture = fixture_bytes();
        assert!(verify_as(&fixture, "1.3.2").is_err());
        assert!(verify_as(&fixture, "1.3").is_err());
        assert!(verify_as(&fixture, "v1.3.1").is_err());
    }

    #[test]
    fn numeric_version_bounds_are_exact() {
        assert_eq!(numeric_version("0.0.0").unwrap(), 0);
        assert_eq!(numeric_version("1.3.1").unwrap(), 1_003_001);
        assert_eq!(numeric_version("999.999.999").unwrap(), 999_999_999);
        for value in [
            "01.2.3",
            "1.02.3",
            "1.2.03",
            "1.2",
            "1.2.3.4",
            "1000.0.0",
            "1.1000.0",
            "1.0.1000",
            "1.2.-3",
            "+1.2.3",
            "1.2.3-rc.1",
            "1.2.3+build",
            "v1.2.3",
            "a.b.c",
            "",
            "1..3",
            " 1.2.3",
        ] {
            assert!(numeric_version(value).is_err(), "accepted {value:?}");
        }
    }

    #[test]
    fn container_anomalies_are_rejected() {
        let good = members(&fixture_bytes());
        let mut duplicate = canonical_entries(&good);
        duplicate.insert(1, Entry::canonical(METADATA, good[0].1.clone()));
        let mut extra = canonical_entries(&good);
        extra.push(Entry::canonical("extra.js", b"x".to_vec()));
        let mut missing = canonical_entries(&good);
        missing.remove(4);
        let mut reordered = canonical_entries(&good);
        reordered.swap(1, 2);
        let mut traversal = canonical_entries(&good);
        traversal[1].name = "../extension.js".to_owned();
        let mut absolute = canonical_entries(&good);
        absolute[1].name = "/extension.js".to_owned();
        let mut directory = canonical_entries(&good);
        directory[1].name = "companion/".to_owned();
        directory[1].external = (0o040755) << 16;
        let mut symlink = canonical_entries(&good);
        symlink[4].external = 0o120777 << 16;
        let mut deflated = canonical_entries(&good);
        deflated[1].method = 8;
        let mut oversized = canonical_entries(&good);
        oversized[1].data = vec![b'x'; MAX_FILE_BYTES as usize + 1];
        let mut group_writable = canonical_entries(&good);
        group_writable[2].external = 0o100664 << 16;
        let mut setuid = canonical_entries(&good);
        setuid[2].external = 0o104644 << 16;
        let cases: Vec<(&str, Vec<u8>)> = vec![
            ("duplicate", build(&duplicate, &[])),
            ("extra", build(&extra, &[])),
            ("missing", build(&missing, &[])),
            ("reordered", build(&reordered, &[])),
            ("traversal", build(&traversal, &[])),
            ("absolute", build(&absolute, &[])),
            ("directory", build(&directory, &[])),
            ("symlink", build(&symlink, &[])),
            ("deflated", build(&deflated, &[])),
            ("oversized member", build(&oversized, &[])),
            ("group writable", build(&group_writable, &[])),
            ("setuid", build(&setuid, &[])),
            ("trailing byte", build(&canonical_entries(&good), b"\0")),
            (
                "trailing archive",
                [fixture_bytes(), fixture_bytes()].concat(),
            ),
            ("truncated", {
                let fixture = fixture_bytes();
                fixture[..fixture.len() - 1].to_vec()
            }),
            ("empty", Vec::new()),
            ("oversized package", vec![0u8; MAX_BUNDLE_BYTES + 1]),
        ];
        for (label, bytes) in cases {
            assert!(verify_as(&bytes, VERSION).is_err(), "accepted {label}");
        }
        // Eight entries with a repeated name in place of LICENSE: the fixed
        // allowlist order rejects it even though the count is canonical.
        let mut repeated = canonical_entries(&good);
        repeated[FILES.len() - 1] = Entry::canonical(METADATA, good[0].1.clone());
        let error = verify_as(&build(&repeated, &[]), VERSION).unwrap_err();
        assert!(error.message().contains("LICENSE"), "{error}");
    }

    #[test]
    fn member_corruption_and_commented_container_are_rejected() {
        let fixture = fixture_bytes();
        let mut corrupt = fixture.clone();
        let at = fixture
            .windows(12)
            .position(|window| window == b"executablePa")
            .unwrap();
        corrupt[at] ^= 0x01;
        assert!(verify_as(&corrupt, VERSION).is_err());
        let mut commented = fixture;
        let end = commented.len() - END_LEN;
        commented[end + 20] = 1;
        commented.push(b'x');
        assert!(verify_as(&commented, VERSION).is_err());
    }

    #[test]
    fn config_path_is_encoded_as_one_json_string() {
        let rendered = render_config(Path::new("/home/user/.local/bin/extstream")).unwrap();
        assert_eq!(
            rendered,
            "// Rendered by extstream from the verified installation executable.\nexport const executablePath = \"/home/user/.local/bin/extstream\";\n"
        );
        let literal = rendered.lines().last().unwrap();
        let value = literal
            .strip_prefix("export const executablePath = ")
            .and_then(|rest| rest.strip_suffix(';'))
            .unwrap();
        let decoded: String = serde_json::from_str(value).unwrap();
        assert_eq!(decoded, "/home/user/.local/bin/extstream");
    }

    #[test]
    fn config_escapes_quotes_backslashes_and_line_separators() {
        for path in [
            "/x/\"quoted\"/extstream",
            "/x/back\\slash/extstream",
            "/x/\u{2028}/extstream",
        ] {
            let rendered = render_config(Path::new(path)).unwrap();
            let line = rendered.lines().last().unwrap();
            let value = line
                .strip_prefix("export const executablePath = ")
                .and_then(|rest| rest.strip_suffix(';'))
                .unwrap();
            assert_eq!(serde_json::from_str::<String>(value).unwrap(), path);
            assert_eq!(
                rendered.lines().count(),
                2,
                "one statement per rendered path"
            );
        }
    }

    #[test]
    fn config_refuses_relative_and_control_character_paths() {
        assert!(render_config(&PathBuf::from("relative/extstream")).is_err());
        assert!(render_config(Path::new("/x/bad\nline/extstream")).is_err());
        assert!(render_config(Path::new("/x/bad\0/extstream")).is_err());
    }
}
