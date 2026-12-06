//! Read-only GitHub release discovery and verified package retrieval.

use std::collections::HashSet;
use std::fmt;
use std::num::NonZeroU64;
use std::time::Duration;

use serde::Deserialize;
use ureq::http::Uri;
use ureq::tls::{RootCerts, TlsConfig};

use crate::package::{self, MAX_ARCHIVE_BYTES, PackageError, PackageInfo};
use crate::source::{
    AssetIdentity, ExtensionUuid, RepositoryIdentity, RepositoryUrl, Sha256Digest, valid_asset_name,
};

const API: &str = "https://api.github.com";
const MAX_RESPONSE: u64 = 2 * 1024 * 1024;

#[derive(Debug)]
pub enum DiscoveryError {
    Network(Box<ureq::Error>),
    AssetTransport,
    Http(u16),
    RateLimited,
    Json(serde_json::Error),
    Package(PackageError),
    Invalid(&'static str),
}

impl fmt::Display for DiscoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network(_) => f.write_str("GitHub request failed (network or TLS error)"),
            Self::AssetTransport => f.write_str("Asset download failed or exceeded its size limit"),
            Self::Http(404) => f.write_str("GitHub resource not found or not public"),
            Self::RateLimited => f.write_str("GitHub API rate limit reached; stop checking and retry later"),
            Self::Http(403) => f.write_str("GitHub request forbidden (possibly a secondary rate limit)"),
            Self::Http(300..=399) => {
                f.write_str("GitHub redirected the request; check the source URL")
            }
            Self::Http(code) => write!(f, "GitHub returned HTTP {code}"),
            Self::Json(_) => f.write_str("Invalid GitHub API response"),
            Self::Package(error) => write!(f, "{error}"),
            Self::Invalid(reason) => f.write_str(reason),
        }
    }
}

impl std::error::Error for DiscoveryError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Network(error) => Some(error.as_ref()),
            Self::Json(error) => Some(error),
            Self::Package(error) => Some(error),
            _ => None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Release {
    pub id: NonZeroU64,
    pub tag: String,
    pub immutable: bool,
    pub assets: Vec<ZipCandidate>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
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
    if raw.draft || raw.prerelease || raw.tag_name.is_empty() || raw.tag_name.len() > 1024 || raw.tag_name.chars().any(char::is_control) {
        return Err(DiscoveryError::Invalid(
            "Expected a published stable release with a tag",
        ));
    }

    let mut seen = HashSet::new();
    let mut assets = Vec::new();
    let mut names = HashSet::new();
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
        if !valid_asset_name(&asset.name) {
            return Err(DiscoveryError::Invalid("Invalid ZIP asset name"));
        }
        if !names.insert(asset.name.clone()) {
            return Err(DiscoveryError::Invalid("Duplicate ZIP asset name"));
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
    let agent = agent();
    let path = repository_path(source);
    let repository = parse_repository(source, &get(&agent, &path)?)?;
    let release = parse_release(&get(&agent, &format!("{path}/releases/latest"))?)?;
    check_repository(&agent, &path, &repository)?;
    Ok((repository, release))
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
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
        .new_agent()
}

fn repository_path(source: &RepositoryUrl) -> String {
    format!("{API}/repos/{}/{}", source.owner(), source.repository())
}

fn check_repository(
    agent: &ureq::Agent,
    path: &str,
    pinned: &RepositoryIdentity,
) -> Result<(), DiscoveryError> {
    let observed = parse_repository(&pinned.url, &get(agent, path)?)?;
    if pinned != &observed {
        return Err(DiscoveryError::Invalid("Repository identity changed"));
    }
    Ok(())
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
        return Err(api_error(response.status().as_u16(), response.headers()));
    }
    response
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE)
        .read_to_vec()
        .map_err(|error| DiscoveryError::Network(Box::new(error)))
}

fn api_error(code: u16, headers: &ureq::http::HeaderMap) -> DiscoveryError {
    // A successful request with remaining=0 is still a valid response.
    // A caller performing a batch must stop on RateLimited (or 403).
    if code == 429 || (code == 403 && (headers.get("x-ratelimit-remaining").is_some_and(|value| value == "0") || headers.contains_key("retry-after"))) {
        DiscoveryError::RateLimited
    } else {
        DiscoveryError::Http(code)
    }
}

/// Check an explicitly selected release and asset against a fresh API response.
/// Neither a different release nor a changed digest is silently accepted.
fn selected_asset(
    release: &Release,
    expected: AssetIdentity,
) -> Result<&ZipCandidate, DiscoveryError> {
    if release.id != expected.release_id {
        return Err(DiscoveryError::Invalid("Release identity mismatch"));
    }
    let asset = release
        .assets
        .iter()
        .find(|asset| asset.id == expected.asset_id)
        .ok_or(DiscoveryError::Invalid("Selected ZIP asset is unavailable"))?;
    if asset.identity(release.id) != Some(expected) {
        return Err(DiscoveryError::Invalid(
            "Selected asset digest changed or is absent",
        ));
    }
    Ok(asset)
}

/// Retrieve and validate the exact approved package in memory. No local file
/// is created and no extension is executed. The caller must establish trust in
/// the supplied repository and asset identities before calling this function.
pub fn verify_release(
    repository: &RepositoryIdentity,
    asset: AssetIdentity,
    uuid: &ExtensionUuid,
    gnome_major: u32,
) -> Result<PackageInfo, DiscoveryError> {
    Ok(retrieve_release(repository, asset, Some(uuid), gnome_major)?.package)
}

/// Registration may discover a UUID from the verified archive. The user must
/// explicitly confirm the resulting identity before it becomes a local pin.
pub fn inspect_release(
    repository: &RepositoryIdentity,
    asset: AssetIdentity,
    gnome_major: u32,
) -> Result<VerifiedRelease, DiscoveryError> {
    retrieve_release(repository, asset, None, gnome_major)
}

pub struct VerifiedRelease {
    pub package: PackageInfo,
    pub release_tag: String,
    pub asset_name: String,
}

fn retrieve_release(
    repository: &RepositoryIdentity,
    asset: AssetIdentity,
    uuid: Option<&ExtensionUuid>,
    gnome_major: u32,
) -> Result<VerifiedRelease, DiscoveryError> {
    if gnome_major < 45 {
        return Err(DiscoveryError::Invalid("Unsupported GNOME major"));
    }
    let agent = agent();
    let path = repository_path(&repository.url);
    let release_path = format!("{path}/releases/{}", asset.release_id);
    check_repository(&agent, &path, repository)?;
    let before = parse_release(&get(&agent, &release_path)?)?;
    let selected = selected_asset(&before, asset)?;
    let bytes = download(
        &agent,
        &format!("{path}/releases/assets/{}", asset.asset_id),
        selected.size,
    )?;
    let info = package::inspect(&bytes, asset.digest, uuid, gnome_major)
        .map_err(DiscoveryError::Package)?;
    let after = parse_release(&get(&agent, &release_path)?)?;
    if !same_selection(&before, &after, asset)? {
        return Err(DiscoveryError::Invalid(
            "Selected release or asset metadata changed",
        ));
    }
    check_repository(&agent, &path, repository)?;
    Ok(VerifiedRelease {
        package: info,
        asset_name: selected.name.clone(),
        release_tag: before.tag,
    })
}

fn same_selection(
    before: &Release,
    after: &Release,
    asset: AssetIdentity,
) -> Result<bool, DiscoveryError> {
    Ok(before.tag == after.tag && selected_asset(before, asset)? == selected_asset(after, asset)?)
}

/// Allow one explicit redirect to GitHub's known release-asset CDN. Reject
/// userinfo, alternate ports, other hosts, relative URLs and non-HTTPS URLs.
/// Do not include signed redirect URLs in diagnostic messages.
fn asset_redirect(location: &str) -> Result<Uri, DiscoveryError> {
    if location.len() > 16384 || location.contains(['#', '\\']) {
        return Err(DiscoveryError::Invalid("Invalid asset redirect"));
    }
    let uri: Uri = location
        .parse()
        .map_err(|_| DiscoveryError::Invalid("Invalid asset redirect"))?;
    let authority = uri.authority().map(|a| a.as_str());
    if uri.scheme_str() != Some("https")
        || !matches!(
            authority,
            Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
        )
        || uri.path() == "/"
    {
        return Err(DiscoveryError::Invalid(
            "Untrusted asset redirect destination",
        ));
    }
    Ok(uri)
}

fn download(agent: &ureq::Agent, url: &str, size: u64) -> Result<Vec<u8>, DiscoveryError> {
    if size == 0 || size > MAX_ARCHIVE_BYTES {
        return Err(DiscoveryError::Invalid("Invalid asset size"));
    }
    let mut response = agent
        .get(url)
        .header("Accept", "application/octet-stream")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header(
            "User-Agent",
            concat!("extstream/", env!("CARGO_PKG_VERSION")),
        )
        .call()
        .map_err(|error| DiscoveryError::Network(Box::new(error)))?;
    if response.status().as_u16() == 302 {
        let mut locations = response.headers().get_all("location").iter();
        let location = locations
            .next()
            .and_then(|value| value.to_str().ok())
            .ok_or(DiscoveryError::Invalid("Missing asset redirect location"))?;
        if locations.next().is_some() {
            return Err(DiscoveryError::Invalid("Ambiguous asset redirect location"));
        }
        let uri = asset_redirect(location)?;
        // New request: no API-specific headers or credentials are forwarded.
        response = agent
            .get(uri)
            .call()
            .map_err(|_| DiscoveryError::AssetTransport)?;
    }
    if response.status().as_u16() != 200 {
        return Err(DiscoveryError::Http(response.status().as_u16()));
    }
    // The stream limit is authoritative even if Content-Length is missing or wrong.
    let bytes = response
        .body_mut()
        .with_config()
        .limit(size + 1)
        .read_to_vec()
        .map_err(|_| DiscoveryError::AssetTransport)?;
    if bytes.len() as u64 != size {
        return Err(DiscoveryError::Invalid("Downloaded asset size mismatch"));
    }
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_limit_is_distinguished_from_forbidden() {
        let mut headers = ureq::http::HeaderMap::new();
        assert!(matches!(api_error(403, &headers), DiscoveryError::Http(403)));
        assert!(matches!(api_error(429, &headers), DiscoveryError::RateLimited));
        headers.insert("x-ratelimit-remaining", "0".parse().unwrap());
        assert!(matches!(api_error(403, &headers), DiscoveryError::RateLimited));
        headers.clear();
        headers.insert("retry-after", "60".parse().unwrap());
        assert!(matches!(api_error(403, &headers), DiscoveryError::RateLimited));
    }

    #[test]
    fn redirects_are_exact_https_cdn_authorities_only() {
        assert!(asset_redirect("https://release-assets.githubusercontent.com/path?sig=x").is_ok());
        assert!(asset_redirect("https://objects.githubusercontent.com/path").is_ok());
        for url in [
            "http://release-assets.githubusercontent.com/path",
            "https://release-assets.githubusercontent.com.evil.test/path",
            "https://release-assets.githubusercontent.com@evil.test/path",
            "https://evil@release-assets.githubusercontent.com/path",
            "https://release-assets.githubusercontent.com:443/path",
            "https://127.0.0.1/path",
            "https://github.com/path",
            "/path",
            "https://release-assets.githubusercontent.com/",
            "https://release-assets.githubusercontent.com/path#fragment",
            "https://release-assets.githubusercontent.com/path\\other",
        ] {
            assert!(asset_redirect(url).is_err(), "{url}");
        }
    }

    #[test]
    fn selection_checks_release_asset_and_digest() {
        let id = |value| NonZeroU64::new(value).unwrap();
        let digest = format!("sha256:{}", "ab".repeat(32)).parse().unwrap();
        let expected = AssetIdentity {
            release_id: id(1),
            asset_id: id(2),
            digest,
        };
        let mut release = Release {
            id: id(1),
            tag: "v1".into(),
            immutable: false,
            assets: vec![ZipCandidate {
                id: id(2),
                name: "a.zip".into(),
                size: 100,
                digest: Some(digest),
            }],
        };
        assert_eq!(selected_asset(&release, expected).unwrap().size, 100);
        let mut renamed = release.clone();
        renamed.assets[0].name = "renamed.zip".into();
        assert!(!same_selection(&release, &renamed, expected).unwrap());
        renamed = release.clone();
        renamed.tag = "v2".into();
        assert!(!same_selection(&release, &renamed, expected).unwrap());
        release.assets[0].digest = None;
        assert!(selected_asset(&release, expected).is_err());
        release.assets[0].digest = Some(format!("sha256:{}", "cd".repeat(32)).parse().unwrap());
        assert!(selected_asset(&release, expected).is_err());
        release.assets[0].digest = Some(digest);
        release.assets[0].id = id(3);
        assert!(selected_asset(&release, expected).is_err());
        release.assets[0].id = id(2);
        release.id = id(4);
        assert!(selected_asset(&release, expected).is_err());
    }

    // Only this test agent permits cleartext loopback. Production calls use
    // the HTTPS-only agent and fixed GitHub API URLs.
    fn mock_download(response: &'static str, size: u64) -> Result<Vec<u8>, DiscoveryError> {
        use std::io::{BufRead, BufReader, Write};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(&mut stream);
            loop {
                let mut line = String::new();
                if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                    break;
                }
            }
            stream.write_all(response.as_bytes()).unwrap();
        });
        let agent = ureq::Agent::config_builder()
            .proxy(None)
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(2)))
            .build()
            .new_agent();
        let result = download(&agent, &format!("http://{address}/asset"), size);
        server.join().unwrap();
        result
    }

    #[test]
    fn download_accepts_exact_body_and_rejects_short_or_long_body() {
        let response = "HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nzip";
        assert_eq!(mock_download(response, 3).unwrap(), b"zip");
        assert!(mock_download(response, 4).is_err());
        assert!(mock_download(response, 1).is_err());
    }

    #[test]
    fn download_rejects_untrusted_redirect_and_http_failure() {
        let response = "HTTP/1.1 302 Found\r\nLocation: https://example.org/asset\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        assert!(matches!(
            mock_download(response, 3),
            Err(DiscoveryError::Invalid(
                "Untrusted asset redirect destination"
            ))
        ));
        let response = "HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        assert!(matches!(
            mock_download(response, 3),
            Err(DiscoveryError::Http(403))
        ));
    }
}
