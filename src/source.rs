//! Validated source identifiers and explicit source-change decisions.
//!
//! These types do not authenticate a GitHub response or verify downloaded bytes.

use std::fmt;
use std::num::NonZeroU64;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputError {
    RepositoryUrl,
    ExtensionUuid,
    Digest,
}

impl fmt::Display for InputError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::RepositoryUrl => "expected https://github.com/OWNER/REPOSITORY",
            Self::ExtensionUuid => "invalid or unsupported extension UUID",
            Self::Digest => "expected sha256: followed by 64 hexadecimal characters",
        })
    }
}

impl std::error::Error for InputError {}

/// A deliberately restricted GitHub repository URL, not a general URL parser.
/// Only a canonical HTTPS origin and two plain path components are accepted.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct RepositoryUrl {
    owner: String,
    repository: String,
}

impl RepositoryUrl {
    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub fn repository(&self) -> &str {
        &self.repository
    }
}

impl FromStr for RepositoryUrl {
    type Err = InputError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let path = value
            .strip_prefix("https://github.com/")
            .ok_or(InputError::RepositoryUrl)?;
        let path = path.strip_suffix('/').unwrap_or(path);
        let (owner, repository) = path.split_once('/').ok_or(InputError::RepositoryUrl)?;

        let valid_owner = !owner.is_empty()
            && owner.len() <= 39
            && !owner.starts_with('-')
            && !owner.ends_with('-')
            && !owner.contains("--")
            && owner
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-');
        let valid_repository = !repository.is_empty()
            && repository.len() <= 100
            && repository != "."
            && repository != ".."
            && !repository.to_ascii_lowercase().ends_with(".git")
            && repository
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'));

        if !valid_owner || !valid_repository {
            return Err(InputError::RepositoryUrl);
        }

        Ok(Self {
            owner: owner.to_ascii_lowercase(),
            repository: repository.to_ascii_lowercase(),
        })
    }
}

impl fmt::Display for RepositoryUrl {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "https://github.com/{}/{}", self.owner, self.repository)
    }
}

/// Conservative initial UUID policy: one @, ASCII, no path separators.
/// Preserve case because GNOME extension directory names are case-sensitive.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ExtensionUuid(String);

impl ExtensionUuid {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl FromStr for ExtensionUuid {
    type Err = InputError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (name, domain) = value.split_once('@').ok_or(InputError::ExtensionUuid)?;
        let valid_part = |part: &str| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        };
        if value.len() > 255 || !valid_part(name) || !valid_part(domain) {
            return Err(InputError::ExtensionUuid);
        }
        Ok(Self(value.to_owned()))
    }
}

impl fmt::Display for ExtensionUuid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Numeric IDs returned by GitHub, not names or mutable URLs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RepositoryIdentity {
    pub repository_id: NonZeroU64,
    pub owner_id: NonZeroU64,
    pub url: RepositoryUrl,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RepositoryChange {
    Unchanged,
    Renamed,
    OwnershipChanged,
    DifferentRepository,
}

impl RepositoryIdentity {
    /// A rename can be presented to the user; ownership changes require new
    /// consent, and a different repository must never silently replace the pin.
    pub fn compare(&self, observed: &Self) -> RepositoryChange {
        if self.repository_id != observed.repository_id {
            RepositoryChange::DifferentRepository
        } else if self.owner_id != observed.owner_id {
            RepositoryChange::OwnershipChanged
        } else if self.url != observed.url {
            RepositoryChange::Renamed
        } else {
            RepositoryChange::Unchanged
        }
    }
}

/// A parsed SHA-256 claim. Parsing a claim does not verify the archive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct Sha256Digest([u8; 32]);

impl Sha256Digest {
    pub fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl FromStr for Sha256Digest {
    type Err = InputError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let hex = value.strip_prefix("sha256:").ok_or(InputError::Digest)?;
        if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(InputError::Digest);
        }
        let mut bytes = [0; 32];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte =
                u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).map_err(|_| InputError::Digest)?;
        }
        Ok(Self(bytes))
    }
}

impl fmt::Display for Sha256Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("sha256:")?;
        for byte in self.0 {
            write!(f, "{byte:02x}")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetIdentity {
    pub release_id: NonZeroU64,
    pub asset_id: NonZeroU64,
    pub digest: Sha256Digest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetChange {
    Unchanged,
    ChangedWithinRelease,
    DifferentRelease,
}

impl AssetIdentity {
    /// A different release is not necessarily newer; version policy is separate.
    pub fn compare(&self, observed: &Self) -> AssetChange {
        if self.release_id != observed.release_id {
            AssetChange::DifferentRelease
        } else if self != observed {
            AssetChange::ChangedWithinRelease
        } else {
            AssetChange::Unchanged
        }
    }
}

impl TryFrom<String> for RepositoryUrl {
    type Error = InputError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl From<RepositoryUrl> for String {
    fn from(value: RepositoryUrl) -> Self {
        value.to_string()
    }
}

impl TryFrom<String> for ExtensionUuid {
    type Error = InputError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl From<ExtensionUuid> for String {
    fn from(value: ExtensionUuid) -> Self {
        value.to_string()
    }
}

impl TryFrom<String> for Sha256Digest {
    type Error = InputError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl From<Sha256Digest> for String {
    fn from(value: Sha256Digest) -> Self {
        value.to_string()
    }
}

pub(crate) fn valid_asset_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && name.to_ascii_lowercase().ends_with(".zip")
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}
