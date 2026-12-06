//! Read-only GitHub release discovery. No package downloads or installation.

use std::collections::HashSet;
use std::fmt;
use std::num::NonZeroU64;
use std::time::Duration;

use serde::Deserialize;
use ureq::tls::{RootCerts, TlsConfig};

use crate::package::MAX_ARCHIVE_BYTES;
use crate::source::{AssetIdentity, RepositoryIdentity, RepositoryUrl, Sha256Digest};

const API: &str = "https://api.github.com";
const MAX_RESPONSE: u64 = 2 * 1024 * 1024;

#[derive(Debug)]
pub enum DiscoveryError {
    Network(Box<ureq::Error>),
    Http(u16),
    Json(serde_json::Error),
    Invalid(&'static str),
}

impl fmt::Display for DiscoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network(_) => f.write_str("GitHub request failed (network or TLS error)"),
            Self::Http(404) => f.write_str("GitHub resource not found or not public"),
            Self::Http(403 | 429) => f.write_str("GitHub request forbidden or rate limited"),
            Self::Http(300..=399) => {
                f.write_str("GitHub redirected the request; check the source URL")
            }
            Self::Http(code) => write!(f, "GitHub returned HTTP {code}"),
            Self::Json(_) => f.write_str("Invalid GitHub API response"),
            Self::Invalid(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for DiscoveryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Network(error) => Some(error.as_ref()),
            Self::Json(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Debug)]
pub struct Release {
    pub id: NonZeroU64,
    pub tag: String,
    pub immutable: bool,
    pub assets: Vec<ZipCandidate>,
}

#[derive(Debug)]
pub struct ZipCandidate {
    pub id: NonZeroU64,
    pub name: String,
    pub size: u64,
    pub digest: Option<Sha256Digest>,
}

impl ZipCandidate {
    /// Missing digest means this candidate cannot be used by the planned
    /// default installation policy. This is not byte verification.
    pub fn identity(&self, release_id: NonZeroU64) -> Option<AssetIdentity> {
        Some(AssetIdentity {
            release_id,
            asset_id: self.id,
            digest: self.digest?,
        })
    }
}

#[derive(Deserialize)]
struct RepositoryResponse {
    id: NonZeroU64,
    full_name: String,
    private: bool,
    owner: OwnerResponse,
}

#[derive(Deserialize)]
struct OwnerResponse {
    id: NonZeroU64,
    login: String,
}

#[derive(Deserialize)]
struct ReleaseResponse {
    id: NonZeroU64,
    tag_name: String,
    draft: bool,
    prerelease: bool,
    #[serde(default)]
    immutable: bool,
    assets: Vec<AssetResponse>,
}

#[derive(Deserialize)]
struct AssetResponse {
    id: NonZeroU64,
    name: String,
    state: String,
    size: u64,
    digest: Option<String>,
}

/// Decode a repository response and require consistency with the requested
/// name. Redirects and renamed sources are not accepted by discovery yet.
pub fn parse_repository(
    requested: &RepositoryUrl,
    data: &[u8],
) -> Result<RepositoryIdentity, DiscoveryError> {
    if data.len() as u64 > MAX_RESPONSE {
        return Err(DiscoveryError::Invalid(
            "GitHub API response exceeds size limit",
        ));
    }
    let raw: RepositoryResponse = serde_json::from_slice(data).map_err(DiscoveryError::Json)?;
    let canonical: RepositoryUrl = format!("https://github.com/{}", raw.full_name)
        .parse()
        .map_err(|_| DiscoveryError::Invalid("Invalid repository identity"))?;

    if raw.private
        || &canonical != requested
        || !canonical.owner().eq_ignore_ascii_case(&raw.owner.login)
    {
        return Err(DiscoveryError::Invalid(
            "Repository identity does not match the requested public source",
        ));
    }

    Ok(RepositoryIdentity {
        repository_id: raw.id,
        owner_id: raw.owner.id,
        url: canonical,
    })
}

/// Decode the latest stable release selected by GitHub, not necessarily the
/// greatest semantic version. Return candidates, never choose an asset.
pub fn parse_release(data: &[u8]) -> Result<Release, DiscoveryError> {
    if data.len() as u64 > MAX_RESPONSE {
        return Err(DiscoveryError::Invalid(
            "GitHub API response exceeds size limit",
        ));
    }
    let raw: ReleaseResponse = serde_json::from_slice(data).map_err(DiscoveryError::Json)?;
    if raw.draft || raw.prerelease || raw.tag_name.is_empty() {
        return Err(DiscoveryError::Invalid(
            "Expected a published stable release with a tag",
        ));
    }

    let mut seen = HashSet::new();
    let mut assets = Vec::new();
    for asset in raw.assets {
        if !seen.insert(asset.id) {
            return Err(DiscoveryError::Invalid("Duplicate release asset ID"));
        }
        if asset.state != "uploaded"
            || !asset.name.to_ascii_lowercase().ends_with(".zip")
            || asset.size == 0
            || asset.size > MAX_ARCHIVE_BYTES
        {
            continue;
        }
        // Display labels are never filesystem paths or URL components.
        if asset.name.contains(['/', '\\']) || asset.name.chars().any(char::is_control) {
            return Err(DiscoveryError::Invalid("Invalid ZIP asset name"));
        }
        let digest = asset
            .digest
            .map(|value| value.parse())
            .transpose()
            .map_err(|_| DiscoveryError::Invalid("Invalid release asset digest"))?;
        assets.push(ZipCandidate {
            id: asset.id,
            name: asset.name,
            size: asset.size,
            digest,
        });
    }

    Ok(Release {
        id: raw.id,
        tag: raw.tag_name,
        immutable: raw.immutable,
        assets,
    })
}

/// Query only fixed GitHub API endpoints, with bounded responses and no
/// automatic redirects. Never trust URLs embedded in API responses.
pub fn discover(source: &RepositoryUrl) -> Result<(RepositoryIdentity, Release), DiscoveryError> {
    let agent = ureq::Agent::config_builder()
        .https_only(true)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(20)))
        .http_status_as_error(false)
        .tls_config(
            TlsConfig::builder()
                .root_certs(RootCerts::PlatformVerifier)
                .build(),
        )
        .build()
        .new_agent();
    let path = format!("{API}/repos/{}/{}", source.owner(), source.repository());
    let repository = parse_repository(source, &get(&agent, &path)?)?;
    let release = parse_release(&get(&agent, &format!("{path}/releases/latest"))?)?;
    // Check for a repository transfer or replacement during the two requests.
    let observed = parse_repository(source, &get(&agent, &path)?)?;
    if repository != observed {
        return Err(DiscoveryError::Invalid(
            "Repository identity changed during discovery",
        ));
    }
    Ok((repository, release))
}

fn get(agent: &ureq::Agent, url: &str) -> Result<Vec<u8>, DiscoveryError> {
    let mut response = agent
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header(
            "User-Agent",
            concat!("extstream/", env!("CARGO_PKG_VERSION")),
        )
        .call()
        .map_err(|error| DiscoveryError::Network(Box::new(error)))?;
    if response.status().as_u16() != 200 {
        return Err(DiscoveryError::Http(response.status().as_u16()));
    }
    response
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE)
        .read_to_vec()
        .map_err(|error| DiscoveryError::Network(Box::new(error)))
}
