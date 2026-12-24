//! Read-only GitHub release discovery and verified package retrieval.

use std::cmp::Ordering;
use std::collections::HashSet;
use std::fmt;
use std::num::NonZeroU64;

use serde::{Deserialize, Serialize};
use ureq::http::{HeaderValue, Uri};

use crate::package::{self, MAX_ARCHIVE_BYTES, PackageError, PackageInfo};
use crate::source::{
    AssetChange, AssetIdentity, ExtensionUuid, RepositoryChange, RepositoryIdentity, RepositoryUrl,
    Sha256Digest, valid_asset_name,
};

use crate::state::Source;

const API: &str = "https://api.github.com";
const MAX_RESPONSE: u64 = 2 * 1024 * 1024;

#[derive(Debug)]
pub enum DiscoveryError {
    Network(Box<ureq::Error>),
    AssetTransport,
    Http(u16),
    LatestReleaseUnavailable,
    RateLimited {
        retry_at: Option<u64>,
    },
    SecondaryThrottle {
        retry_at: Option<u64>,
    },
    InsufficientQuota {
        remaining: u32,
        required: u32,
        retry_at: Option<u64>,
    },
    BudgetExhausted,
    Json(serde_json::Error),
    Package(PackageError),
    Invalid(&'static str),
}

impl fmt::Display for DiscoveryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Network(error) => match error.as_ref() {
                ureq::Error::Timeout(_) => f.write_str("GitHub request timed out"),
                ureq::Error::HostNotFound => {
                    f.write_str("GitHub hostname could not be resolved (DNS)")
                }
                ureq::Error::Tls(_) | ureq::Error::Rustls(_) => f.write_str(
                    "GitHub TLS connection failed; check the network and certificate trust",
                ),
                ureq::Error::ConnectionFailed => f.write_str("Could not connect to GitHub"),
                _ => f.write_str("GitHub request failed (network or HTTP transport error)"),
            },
            Self::AssetTransport => f.write_str("Asset download failed or exceeded its size limit"),
            Self::Http(404) => f.write_str("GitHub resource not found or not public"),
            Self::LatestReleaseUnavailable => f.write_str(
                "No accessible stable release found (GitHub latest-release endpoint returned 404)",
            ),
            Self::RateLimited { retry_at } => {
                f.write_str("GitHub API primary quota exhausted. Anonymous quota is shared by IP address. If this process is anonymous, optional recovery is to install GitHub CLI, run `gh auth login --hostname github.com`, then retry this safe operation. If already authenticated, wait for the reported reset. Login does not resolve secondary throttling.")?;
                write_retry(f, *retry_at)
            }
            Self::InsufficientQuota {
                remaining,
                required,
                retry_at,
            } => {
                write!(
                    f,
                    "Insufficient GitHub API quota: {remaining} remaining, {required} required (including any reserve). Anonymous quota is shared by IP address; if anonymous, optional recovery is `gh auth login --hostname github.com`, then retry this operation. If already authenticated, wait for the reported reset. Login does not resolve secondary throttling"
                )?;
                write_retry(f, *retry_at)
            }
            Self::SecondaryThrottle { retry_at } => {
                f.write_str("GitHub secondary throttling detected. Wait before retrying; authentication does not bypass secondary limits")?;
                write_retry(f, *retry_at)
            }
            Self::BudgetExhausted => {
                f.write_str("Local request budget exhausted; retry this operation separately")
            }
            Self::Http(401) => {
                f.write_str("GitHub rejected authentication; check the optional token")
            }
            Self::Http(403) => {
                f.write_str("GitHub request forbidden (possibly a secondary rate limit). Authentication does not necessarily resolve secondary throttling; wait before retrying")
            }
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

impl DiscoveryError {
    /// Validated remote deadline, if supplied by quota accounting.
    pub fn retry_deadline(&self) -> Option<u64> {
        match self {
            Self::RateLimited { retry_at }
            | Self::SecondaryThrottle { retry_at }
            | Self::InsufficientQuota { retry_at, .. } => *retry_at,
            _ => None,
        }
    }

    /// Known transient failures before publication. Do not use this to
    /// infer that an arbitrary I/O or transaction failure is safe to retry.
    pub fn retryable(&self) -> bool {
        matches!(
            self,
            Self::Network(_)
                | Self::RateLimited { .. }
                | Self::SecondaryThrottle { .. }
                | Self::InsufficientQuota { .. }
                | Self::BudgetExhausted
                | Self::Http(403 | 408 | 429 | 500..=599)
        )
    }

    /// Shared stopping rule for interactive and scheduled check batches.
    pub fn stops_batch(&self) -> bool {
        matches!(
            self,
            Self::RateLimited { .. }
                | Self::SecondaryThrottle { .. }
                | Self::InsufficientQuota { .. }
                | Self::BudgetExhausted
                | Self::Http(401 | 403 | 500..=599)
                | Self::Network(_)
        )
    }
}

const MAX_QUOTA_DELAY: u64 = 7 * 24 * 60 * 60;

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs())
}

fn write_retry(f: &mut fmt::Formatter<'_>, retry_at: Option<u64>) -> fmt::Result {
    let now = unix_now();
    if let Some(at) = retry_at.filter(|at| *at > now) {
        let minutes = (at - now).div_ceil(60);
        write!(f, "; retry in about {minutes} minute(s) or later")
    } else {
        f.write_str("; retry later (reset time unknown or elapsed)")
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
    if raw.draft
        || raw.prerelease
        || raw.tag_name.is_empty()
        || raw.tag_name.len() > 1024
        || raw.tag_name.chars().any(char::is_control)
    {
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
    Checker::new().discover(source)
}

const CHECK_REQUEST_BUDGET: u32 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CheckStatus {
    Unchanged,
    NewerTag,
    OlderTag,
    ReviewVersion,
    ReleaseChanged,
    RepositoryChanged(RepositoryChange),
    AssetUnavailable,
    AssetAmbiguous,
    DigestUnavailable,
}

impl CheckStatus {
    pub fn requires_review(self) -> bool {
        !matches!(self, Self::Unchanged | Self::NewerTag)
    }
}

impl fmt::Display for CheckStatus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unchanged => f.write_str("No release metadata changes"),
            Self::NewerTag => f.write_str("Candidate: newer numeric tag (package not verified)"),
            Self::OlderTag => f.write_str("Blocked: older numeric tag"),
            Self::ReviewVersion => {
                f.write_str("Review required: version order is unknown or equal")
            }
            Self::ReleaseChanged => {
                f.write_str("Review required: accepted release metadata changed")
            }
            Self::RepositoryChanged(change) => match change {
                RepositoryChange::Renamed => f.write_str("Blocked: repository renamed"),
                RepositoryChange::OwnershipChanged => {
                    f.write_str("Blocked: repository owner changed")
                }
                RepositoryChange::DifferentRepository => {
                    f.write_str("Blocked: different repository")
                }
                RepositoryChange::Unchanged => f.write_str("Unexpected repository status"),
            },
            Self::AssetUnavailable => f.write_str("Blocked: tracked ZIP name is unavailable"),
            Self::AssetAmbiguous => f.write_str("Blocked: tracked ZIP name is ambiguous"),
            Self::DigestUnavailable => f.write_str("Blocked: published SHA-256 is unavailable"),
        }
    }
}

/// Compare only plain numeric tags with the same prefix and component count:
/// 1, 1.2, 1.2.3, v1, v1.2, v1.2.3. No prerelease/build metadata, leading
/// zeros, arbitrary prefixes or mixed tag conventions. No version inference
/// from GitHub release IDs or publication dates.
fn compare_tags(current: &str, candidate: &str) -> Option<Ordering> {
    fn parse(tag: &str) -> Option<(bool, Vec<u64>)> {
        let (prefix, version) = tag.strip_prefix('v').map_or((false, tag), |v| (true, v));
        let parts: Vec<_> = version.split('.').collect();
        if !(1..=3).contains(&parts.len()) {
            return None;
        }
        let numbers = parts
            .into_iter()
            .map(|part| {
                if part.is_empty()
                    || !part.bytes().all(|byte| byte.is_ascii_digit())
                    || (part.len() > 1 && part.starts_with('0'))
                {
                    return None;
                }
                part.parse::<u64>().ok()
            })
            .collect::<Option<Vec<_>>>()?;
        Some((prefix, numbers))
    }
    let (current_prefix, current) = parse(current)?;
    let (candidate_prefix, candidate) = parse(candidate)?;
    if current_prefix != candidate_prefix || current.len() != candidate.len() {
        return None;
    }
    Some(candidate.cmp(&current))
}

/// Compare the latest observed release to the accepted source baseline,
/// never to an inferred installed version. Identity and tampering checks
/// take precedence over tag ordering.
pub fn classify_check(
    source: &Source,
    observed: &RepositoryIdentity,
    release: &Release,
) -> CheckStatus {
    let change = source.repository.compare(observed);
    if change != RepositoryChange::Unchanged {
        return CheckStatus::RepositoryChanged(change);
    }
    let mut matches = release
        .assets
        .iter()
        .filter(|asset| asset.name == source.asset_name);
    let Some(asset) = matches.next() else {
        return CheckStatus::AssetUnavailable;
    };
    if matches.next().is_some() {
        return CheckStatus::AssetAmbiguous;
    }
    let Some(identity) = asset.identity(release.id) else {
        return CheckStatus::DigestUnavailable;
    };
    match source.accepted_asset.compare(&identity) {
        AssetChange::Unchanged if release.tag == source.release_tag => CheckStatus::Unchanged,
        AssetChange::Unchanged | AssetChange::ChangedWithinRelease => CheckStatus::ReleaseChanged,
        AssetChange::DifferentRelease if identity.asset_id == source.accepted_asset.asset_id => {
            CheckStatus::ReleaseChanged
        }
        AssetChange::DifferentRelease => match compare_tags(&source.release_tag, &release.tag) {
            Some(Ordering::Greater) => CheckStatus::NewerTag,
            Some(Ordering::Less) => CheckStatus::OlderTag,
            _ => CheckStatus::ReviewVersion,
        },
    }
}

#[derive(Debug)]
pub struct CheckResult {
    pub status: CheckStatus,
    pub latest_tag: Option<String>,
    /// Exact published identity for a newer-tag candidate only; not a
    /// verified package or authorization to install.
    pub candidate_asset: Option<AssetIdentity>,
}

/// A single bounded read-only check run. Reuses one HTTPS connection pool.
/// Do not cache or mutate source pins. Successful quota headers can stop the
/// next request before it would exceed the observed remaining quota.
pub struct Checker {
    agent: ureq::Agent,
    budget: u32,
    quota: Quota,
    reserve: u32,
    authorization: Option<HeaderValue>,
    auth_mode: AuthMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthMode {
    Anonymous,
    EnvironmentToken,
    InvalidEnvironmentToken,
    GitHubCli,
}

impl fmt::Display for AuthMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Anonymous => "anonymous",
            Self::EnvironmentToken => "environment token",
            Self::InvalidEnvironmentToken => "invalid environment token",
            Self::GitHubCli => "GitHub CLI",
        })
    }
}

/// In-memory observations for one credential and operation. Never persist
/// tokens or mix API and CDN headers. Missing headers cannot replenish quota.
#[derive(Default)]
struct Quota {
    remaining: Option<u32>,
    reset_at: Option<u64>,
    retry_at: Option<u64>,
    retry_code: Option<u16>,
    insufficient: bool,
}

impl Quota {
    fn expire(&mut self, now: u64) {
        if self.reset_at.is_some_and(|at| at <= now) {
            self.remaining = None;
            self.reset_at = None;
            self.insufficient = false;
        }
        if self.retry_at.is_some_and(|at| at <= now) {
            self.retry_at = None;
            self.retry_code = None;
        }
    }

    fn observe(&mut self, headers: &ureq::http::HeaderMap, code: u16, now: u64) {
        self.expire(now);
        if let Some(left) =
            number(headers, "x-ratelimit-remaining").and_then(|left| u32::try_from(left).ok())
        {
            self.remaining = Some(left);
        }
        if let Some(reset) = valid_deadline(number(headers, "x-ratelimit-reset"), now) {
            self.reset_at = Some(reset);
        }
        if matches!(code, 403 | 429 | 500..=599)
            && let Some(at) = retry_after(headers, now)
            && self.retry_at.is_none_or(|old| at >= old)
        {
            self.retry_at = Some(at);
            self.retry_code = Some(code);
        }
    }

    fn require(&mut self, required: u32, now: u64) -> Result<(), DiscoveryError> {
        self.expire(now);
        if self.retry_at.is_some() {
            return Err(match self.retry_code {
                Some(code @ 500..=599) => DiscoveryError::Http(code),
                _ => DiscoveryError::RateLimited {
                    retry_at: self.retry_at,
                },
            });
        }
        if let Some(remaining) = self.remaining.filter(|left| *left < required) {
            self.insufficient = true;
            return Err(DiscoveryError::InsufficientQuota {
                remaining,
                required,
                retry_at: self.reset_at,
            });
        }
        self.insufficient = false;
        Ok(())
    }

    fn deadline(&self, reserve: u32, now: u64) -> Option<u64> {
        let reset = if self.insufficient || self.remaining.is_some_and(|left| left < reserve + 3) {
            self.reset_at
        } else {
            None
        };
        reset.max(self.retry_at).filter(|at| *at > now)
    }
}

impl Checker {
    pub fn new() -> Self {
        static AUTHORIZATION: std::sync::OnceLock<(Option<HeaderValue>, AuthMode)> =
            std::sync::OnceLock::new();
        let (authorization, auth_mode) = AUTHORIZATION.get_or_init(resolve_authorization).clone();
        Self {
            agent: crate::https_agent(),
            budget: CHECK_REQUEST_BUDGET,
            quota: Quota::default(),
            reserve: 0,
            authorization,
            auth_mode,
        }
    }

    pub fn auth_mode(&self) -> AuthMode {
        self.auth_mode
    }

    /// Bound a manual batch by the maximum successful per-source cost
    /// and the registry's size limit, while sharing the observed quota.
    pub fn manual_updates(source_count: usize) -> Self {
        let count = source_count.min(crate::state::MAX_SOURCES) as u32;
        Self {
            budget: count * 17,
            ..Self::new()
        }
    }

    pub fn background() -> Self {
        Self {
            reserve: 6,
            budget: 30,
            ..Self::new()
        }
    }

    pub fn retry_at(&self) -> Option<u64> {
        self.quota.deadline(self.reserve, unix_now())
    }

    pub fn check(&mut self, source: &Source) -> Result<CheckResult, DiscoveryError> {
        // Do not start another three-request identity check if the observed
        // shared quota or local budget cannot cover it.
        self.require_requests(3)?;
        let path = repository_path(&source.repository.url);
        let before = parse_repository(&source.repository.url, &self.get(&path)?)?;
        let change = source.repository.compare(&before);
        if change != RepositoryChange::Unchanged {
            return Ok(CheckResult {
                status: CheckStatus::RepositoryChanged(change),
                latest_tag: None,
                candidate_asset: None,
            });
        }
        self.require_requests(2)?;
        let release = self.latest_release(&path)?;
        let after = parse_repository(&source.repository.url, &self.get(&path)?)?;
        let status = classify_check(source, &after, &release);
        let candidate_asset = if status == CheckStatus::NewerTag {
            release
                .assets
                .iter()
                .find(|asset| asset.name == source.asset_name)
                .and_then(|asset| asset.identity(release.id))
        } else {
            None
        };
        let latest_tag = if matches!(status, CheckStatus::RepositoryChanged(_)) {
            None
        } else {
            Some(release.tag)
        };
        Ok(CheckResult {
            status,
            latest_tag,
            candidate_asset,
        })
    }

    fn charge(&mut self) -> Result<(), DiscoveryError> {
        self.require_requests(1)?;
        self.budget -= 1;
        if let Some(left) = &mut self.quota.remaining {
            *left = left.saturating_sub(1);
        }
        Ok(())
    }

    fn latest_release(&mut self, repository_path: &str) -> Result<Release, DiscoveryError> {
        let result = self.get(&format!("{repository_path}/releases/latest"));
        parse_release(&result.map_err(latest_release_error)?)
    }

    fn get(&mut self, url: &str) -> Result<Vec<u8>, DiscoveryError> {
        if matches!(
            self.auth_mode,
            AuthMode::EnvironmentToken | AuthMode::InvalidEnvironmentToken
        ) && self.authorization.is_none()
        {
            return Err(DiscoveryError::Invalid("Invalid EXTSTREAM_GITHUB_TOKEN"));
        }
        self.charge()?;
        get_with_authorization(
            &self.agent,
            url,
            Some(&mut self.quota),
            self.authorization.as_ref(),
        )
    }
}

impl Checker {
    pub fn discover(
        &mut self,
        source: &RepositoryUrl,
    ) -> Result<(RepositoryIdentity, Release), DiscoveryError> {
        self.require_requests(3)?;
        let path = repository_path(source);
        let repository = parse_repository(source, &self.get(&path)?)?;
        self.require_requests(2)?;
        let release = self.latest_release(&path)?;
        self.check_repository(&path, &repository)?;
        Ok((repository, release))
    }

    fn check_repository(
        &mut self,
        path: &str,
        pinned: &RepositoryIdentity,
    ) -> Result<(), DiscoveryError> {
        let observed = parse_repository(&pinned.url, &self.get(path)?)?;
        if pinned != &observed {
            return Err(DiscoveryError::Invalid("Repository identity changed"));
        }
        Ok(())
    }

    pub fn recheck_pin(&mut self, source: &Source) -> Result<Option<String>, DiscoveryError> {
        self.require_requests(3)?;
        let path = repository_path(&source.repository.url);
        self.check_repository(&path, &source.repository)?;
        self.require_requests(2)?;
        let response = self.get(&format!(
            "{path}/releases/{}",
            source.accepted_asset.release_id
        ))?;
        let release = parse_release(&response)?;
        let selected = selected_asset(&release, source.accepted_asset)?;
        if release.tag != source.release_tag || selected.name != source.asset_name {
            return Err(DiscoveryError::Invalid("Approved release identity changed"));
        }
        self.check_repository(&path, &source.repository)?;
        release_notes(&response)
    }

    /// Require an unchanged public repository on both sides of the precise
    /// historical release lookup. A repository 404, quota, malformed response,
    /// transient transport error or changed asset is never absence evidence.
    pub fn missing_pin(&mut self, source: &Source) -> Result<MissingPin, DiscoveryError> {
        self.require_requests(3)?;
        let path = repository_path(&source.repository.url);
        self.check_repository(&path, &source.repository)?;
        self.require_requests(2)?;
        let evidence = match self.get(&format!(
            "{path}/releases/{}",
            source.accepted_asset.release_id
        )) {
            Err(DiscoveryError::Http(404)) => MissingPin::ReleaseUnavailable,
            Err(error) => return Err(error),
            Ok(data) => {
                missing_historical_asset(source, &data)?;
                MissingPin::AssetUnavailable
            }
        };
        self.check_repository(&path, &source.repository)?;
        Ok(evidence)
    }

    pub fn download_pin(
        &mut self,
        source: &Source,
        major: u32,
    ) -> Result<(VerifiedRelease, Vec<u8>), DiscoveryError> {
        let (verified, bytes) = retrieve_with_checker(
            self,
            &source.repository,
            source.accepted_asset,
            Some(&source.uuid),
            major,
        )?;
        if verified.release_tag != source.release_tag || verified.asset_name != source.asset_name {
            return Err(DiscoveryError::Invalid(
                "Registered release identity changed",
            ));
        }
        Ok((verified, bytes))
    }

    /// Check a known remaining request cost before expensive or durable
    /// phases. The per-request guard remains authoritative as responses arrive.
    pub fn require_requests(&mut self, required: u32) -> Result<(), DiscoveryError> {
        self.require_requests_at(required, unix_now())
    }

    fn require_requests_at(&mut self, required: u32, now: u64) -> Result<(), DiscoveryError> {
        if self.budget < required {
            return Err(DiscoveryError::BudgetExhausted);
        }
        self.quota
            .require(self.reserve.saturating_add(required), now)
    }

    /// Old pin 3 + verified download 5 + old and target pin rechecks 6.
    pub fn require_delivery_budget(&mut self) -> Result<(), DiscoveryError> {
        self.require_requests(14)
    }

    /// Verify a selected asset and discover its UUID without registering it.
    pub fn download_release(
        &mut self,
        repository: &RepositoryIdentity,
        asset: AssetIdentity,
        major: u32,
    ) -> Result<(VerifiedRelease, Vec<u8>), DiscoveryError> {
        retrieve_with_checker(self, repository, asset, None, major)
    }

    /// Recheck exactly the approved pin and displayed notes after consent.
    pub fn recheck_registered(
        &mut self,
        source: &Source,
        approved_notes: Option<&str>,
    ) -> Result<(), DiscoveryError> {
        if self.recheck_pin(source)?.as_deref() != approved_notes {
            return Err(DiscoveryError::Invalid("Approved release notes changed"));
        }
        Ok(())
    }

    fn download_asset(&mut self, url: &str, size: u64) -> Result<Vec<u8>, DiscoveryError> {
        if matches!(
            self.auth_mode,
            AuthMode::EnvironmentToken | AuthMode::InvalidEnvironmentToken
        ) && self.authorization.is_none()
        {
            return Err(DiscoveryError::Invalid("Invalid EXTSTREAM_GITHUB_TOKEN"));
        }
        // The initial asset request is an API REST dispatch, even when GitHub
        // redirects the body to its separately metered CDN.
        self.charge()?;
        download_with_authorization(
            &self.agent,
            url,
            size,
            Some(&mut self.quota),
            self.authorization.clone(),
        )
    }
}

/// Absence evidence is deliberately separate from ordinary pin validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingPin {
    ReleaseUnavailable,
    AssetUnavailable,
}

/// Inspect the complete historical release response, not only ZIP candidates.
/// A renamed, changed, unfinished, oversized or digest-less old asset is
/// not proof that the approved asset disappeared.
pub fn missing_historical_asset(source: &Source, data: &[u8]) -> Result<(), DiscoveryError> {
    let release = parse_release(data)?;
    if release.id != source.accepted_asset.release_id || release.tag != source.release_tag {
        return Err(DiscoveryError::Invalid("Approved release identity changed"));
    }
    let raw: ReleaseResponse = serde_json::from_slice(data).map_err(DiscoveryError::Json)?;
    if raw
        .assets
        .iter()
        .any(|asset| asset.id == source.accepted_asset.asset_id || asset.name == source.asset_name)
    {
        return Err(DiscoveryError::Invalid(
            "Historical asset still present or replaced; re-trust refused",
        ));
    }
    Ok(())
}

impl Default for Checker {
    fn default() -> Self {
        Self::new()
    }
}

fn repository_path(source: &RepositoryUrl) -> String {
    format!("{API}/repos/{}/{}", source.owner(), source.repository())
}

// Only an explicitly supplied token may be used, and only for the fixed API
// origin. No GitHub CLI credentials, config files, or generic token variables.
fn api_authorization(
    url: &str,
    token: Option<&str>,
) -> Result<Option<HeaderValue>, DiscoveryError> {
    let uri: Uri = url
        .parse()
        .map_err(|_| DiscoveryError::Invalid("Invalid API URL"))?;
    if uri.scheme_str() != Some("https")
        || uri.authority().map(|authority| authority.as_str()) != Some("api.github.com")
    {
        return Ok(None);
    }
    let Some(token) = token.filter(|token| !token.is_empty()) else {
        return Ok(None);
    };
    if token.len() > 4096 || !token.bytes().all(|byte| byte.is_ascii_graphic()) {
        return Err(DiscoveryError::Invalid("Invalid EXTSTREAM_GITHUB_TOKEN"));
    }
    let mut value = HeaderValue::from_str(&format!("Bearer {token}"))
        .map_err(|_| DiscoveryError::Invalid("Invalid EXTSTREAM_GITHUB_TOKEN"))?;
    value.set_sensitive(true);
    Ok(Some(value))
}

#[cfg(test)]
fn configured_authorization(url: &str) -> Result<Option<HeaderValue>, DiscoveryError> {
    let token = match std::env::var("EXTSTREAM_GITHUB_TOKEN") {
        Ok(token) => Some(token),
        Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err(DiscoveryError::Invalid("Invalid EXTSTREAM_GITHUB_TOKEN"));
        }
    };
    api_authorization(url, token.as_deref())
}

fn resolve_authorization() -> (Option<HeaderValue>, AuthMode) {
    let explicit = match std::env::var("EXTSTREAM_GITHUB_TOKEN") {
        Ok(value) => Some(Ok(value)),
        Err(std::env::VarError::NotUnicode(_)) => Some(Err(())),
        Err(std::env::VarError::NotPresent) => None,
    };
    resolve_authorization_with(
        explicit,
        std::env::var_os("EXTSTREAM_GITHUB_CLI").is_some_and(|value| value == "0"),
        std::ffi::OsStr::new("gh"),
        std::time::Duration::from_secs(5),
    )
}

fn drain_authorization_stdout(
    stdout: &mut impl std::io::Read,
    bytes: &mut Vec<u8>,
    eof: &mut bool,
    oversized: &mut bool,
) {
    let mut chunk = [0u8; 1024];
    loop {
        match stdout.read(&mut chunk) {
            Ok(0) => {
                *eof = true;
                break;
            }
            Ok(count) => {
                let remaining = 4097usize.saturating_sub(bytes.len());
                bytes.extend_from_slice(&chunk[..count.min(remaining)]);
                if bytes.len() > 4096 || count > remaining {
                    *oversized = true;
                    break;
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(_) => {
                *oversized = true;
                break;
            }
        }
    }
}

fn resolve_authorization_with(
    explicit: Option<Result<String, ()>>,
    cli_disabled: bool,
    gh_path: &std::ffi::OsStr,
    timeout: std::time::Duration,
) -> (Option<HeaderValue>, AuthMode) {
    let (authorization, mode, _) =
        resolve_authorization_with_reason(explicit, cli_disabled, gh_path, timeout);
    (authorization, mode)
}

#[derive(Debug, PartialEq, Eq)]
enum AuthResolutionReason {
    Environment,
    Disabled,
    Spawn(std::io::ErrorKind, Option<i32>),
    MissingStdout,
    NonblockingSetup,
    Timeout,
    OversizedOutput,
    TryWait,
    ChildStatus,
    EmptyOutput,
    MalformedOutput,
    InvalidToken,
    GitHubCli,
}

fn resolve_authorization_with_reason(
    explicit: Option<Result<String, ()>>,
    cli_disabled: bool,
    gh_path: &std::ffi::OsStr,
    timeout: std::time::Duration,
) -> (Option<HeaderValue>, AuthMode, AuthResolutionReason) {
    if let Some(explicit) = explicit {
        return match explicit.and_then(|value| api_authorization(API, Some(&value)).map_err(|_| ()))
        {
            Ok(Some(token)) => (
                Some(token),
                AuthMode::EnvironmentToken,
                AuthResolutionReason::Environment,
            ),
            _ => (
                None,
                AuthMode::InvalidEnvironmentToken,
                AuthResolutionReason::InvalidToken,
            ),
        };
    }
    if cli_disabled {
        return (None, AuthMode::Anonymous, AuthResolutionReason::Disabled);
    }
    use std::process::{Command, Stdio};
    let mut child = match Command::new(gh_path)
        .args(["auth", "token", "--hostname", "github.com", "--no-refresh"])
        .env("GH_PROMPT_DISABLED", "1")
        .env_remove("GH_TOKEN")
        .env_remove("GITHUB_TOKEN")
        .env_remove("GH_ENTERPRISE_TOKEN")
        .env_remove("GITHUB_ENTERPRISE_TOKEN")
        .env_remove("GH_HOST")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(child) => child,
        Err(error) => {
            return (
                None,
                AuthMode::Anonymous,
                AuthResolutionReason::Spawn(error.kind(), error.raw_os_error()),
            );
        }
    };
    let Some(mut stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return (
            None,
            AuthMode::Anonymous,
            AuthResolutionReason::MissingStdout,
        );
    };
    use std::os::fd::AsFd;
    if nix::fcntl::fcntl(
        &stdout,
        nix::fcntl::FcntlArg::F_SETFL(nix::fcntl::OFlag::O_NONBLOCK),
    )
    .is_err()
    {
        let _ = child.kill();
        let _ = child.wait();
        return (
            None,
            AuthMode::Anonymous,
            AuthResolutionReason::NonblockingSetup,
        );
    }
    let deadline = std::time::Instant::now() + timeout;
    let mut bytes = Vec::with_capacity(4097);
    let mut eof = false;
    let mut oversized = false;
    let mut stop_reason = None;
    let status = loop {
        let now = std::time::Instant::now();
        if now >= deadline || oversized {
            let _ = child.kill();
            let _ = child.wait();
            stop_reason = Some(if oversized {
                AuthResolutionReason::OversizedOutput
            } else {
                AuthResolutionReason::Timeout
            });
            break None;
        }
        let mut pollfd = [nix::poll::PollFd::new(
            stdout.as_fd(),
            nix::poll::PollFlags::POLLIN | nix::poll::PollFlags::POLLHUP,
        )];
        let ms = (deadline - now).as_millis().clamp(1, 100) as u16;
        let _ = nix::poll::poll(&mut pollfd, ms);
        drain_authorization_stdout(&mut stdout, &mut bytes, &mut eof, &mut oversized);
        match child.try_wait() {
            Ok(Some(status)) => {
                drain_authorization_stdout(&mut stdout, &mut bytes, &mut eof, &mut oversized);
                // Once the child exits, never wait for a descendant that inherited stdout.
                break Some(status);
            }
            Ok(None) => {}
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                stop_reason = Some(AuthResolutionReason::TryWait);
                break None;
            }
        }
    };
    let Some(status) = status else {
        return (
            None,
            AuthMode::Anonymous,
            stop_reason.unwrap_or(AuthResolutionReason::TryWait),
        );
    };
    if !status.success() {
        return (None, AuthMode::Anonymous, AuthResolutionReason::ChildStatus);
    };
    if oversized || bytes.len() > 4096 {
        return (
            None,
            AuthMode::Anonymous,
            AuthResolutionReason::OversizedOutput,
        );
    }
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return (
            None,
            AuthMode::Anonymous,
            AuthResolutionReason::MalformedOutput,
        );
    };
    let token = text.trim();
    if token.is_empty() || token.lines().count() != 1 {
        return (
            None,
            AuthMode::Anonymous,
            if token.is_empty() {
                AuthResolutionReason::EmptyOutput
            } else {
                AuthResolutionReason::MalformedOutput
            },
        );
    }
    match api_authorization(API, Some(token)).ok().flatten() {
        Some(token) => (
            Some(token),
            AuthMode::GitHubCli,
            AuthResolutionReason::GitHubCli,
        ),
        None => (
            None,
            AuthMode::Anonymous,
            AuthResolutionReason::InvalidToken,
        ),
    }
}

fn get_with_authorization(
    agent: &ureq::Agent,
    url: &str,
    quota: Option<&mut Quota>,
    authorization: Option<&HeaderValue>,
) -> Result<Vec<u8>, DiscoveryError> {
    let mut request = agent
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header(
            "User-Agent",
            concat!("extstream/", env!("CARGO_PKG_VERSION")),
        );
    if let Some(authorization) = authorization
        && api_authorization(url, Some("safe-check"))?.is_some()
    {
        request = request.header("Authorization", authorization.clone());
    }
    let mut response = request
        .call()
        .map_err(|error| DiscoveryError::Network(Box::new(error)))?;
    let code = response.status().as_u16();
    let now = unix_now();
    let reset = observe_quota(response.headers(), code, quota, now);
    if code != 200 {
        return Err(api_error(code, response.headers(), reset, now));
    }
    response
        .body_mut()
        .with_config()
        .limit(MAX_RESPONSE)
        .read_to_vec()
        .map_err(|error| DiscoveryError::Network(Box::new(error)))
}

fn observe_quota(
    headers: &ureq::http::HeaderMap,
    code: u16,
    quota: Option<&mut Quota>,
    now: u64,
) -> Option<u64> {
    quota.and_then(|quota| {
        quota.observe(headers, code, now);
        quota.reset_at
    })
}

fn number(headers: &ureq::http::HeaderMap, name: &str) -> Option<u64> {
    headers.get(name)?.to_str().ok()?.parse().ok()
}

fn valid_deadline(deadline: Option<u64>, now: u64) -> Option<u64> {
    deadline.filter(|at| *at > now && *at - now <= MAX_QUOTA_DELAY)
}

fn retry_after(headers: &ureq::http::HeaderMap, now: u64) -> Option<u64> {
    valid_deadline(
        number(headers, "retry-after").and_then(|delay| now.checked_add(delay)),
        now,
    )
}

// The repository was resolved before requesting its latest release. A
// 404 here does not prove that no release exists: access can change.
fn latest_release_error(error: DiscoveryError) -> DiscoveryError {
    match error {
        DiscoveryError::Http(404) => DiscoveryError::LatestReleaseUnavailable,
        other => other,
    }
}

fn api_error(
    code: u16,
    headers: &ureq::http::HeaderMap,
    observed_reset: Option<u64>,
    now: u64,
) -> DiscoveryError {
    // Only actual API throttling evidence is classified as a remote limit.
    // An ordinary forbidden response or a CDN error is not proof of it.
    let exhausted = number(headers, "x-ratelimit-remaining") == Some(0);
    if code == 429 || (code == 403 && (exhausted || number(headers, "retry-after").is_some())) {
        let reset = if exhausted {
            // The failing response may omit the reset even though this
            // operation observed it earlier. Only current primary-limit
            // evidence allows reuse; an explicit invalid reset stays unknown.
            let reset = if headers.contains_key("x-ratelimit-reset") {
                number(headers, "x-ratelimit-reset")
            } else {
                observed_reset
            };
            valid_deadline(reset, now)
        } else {
            None
        };
        let retry_at = reset.max(retry_after(headers, now));
        if exhausted || code == 429 {
            DiscoveryError::RateLimited { retry_at }
        } else {
            DiscoveryError::SecondaryThrottle { retry_at }
        }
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
    Ok(
        retrieve_release(repository, asset, Some(uuid), gnome_major)?
            .0
            .package,
    )
}

/// Registration may discover a UUID from the verified archive. The user must
/// explicitly confirm the resulting identity before it becomes a local pin.
pub fn inspect_release(
    repository: &RepositoryIdentity,
    asset: AssetIdentity,
    gnome_major: u32,
) -> Result<VerifiedRelease, DiscoveryError> {
    Ok(download_release(repository, asset, gnome_major)?.0)
}

/// Verify an explicitly selected release and retain the bytes for preparation.
pub fn download_release(
    repository: &RepositoryIdentity,
    asset: AssetIdentity,
    gnome_major: u32,
) -> Result<(VerifiedRelease, Vec<u8>), DiscoveryError> {
    Checker::new().download_release(repository, asset, gnome_major)
}

pub struct VerifiedRelease {
    pub package: PackageInfo,
    pub release_tag: String,
    pub asset_name: String,
    pub notes: Option<String>,
}

/// Retrieve exactly the approved pin, retaining the verified bytes for staging.
/// Do not select a different release or asset during download.
pub fn download_registered(
    source: &Source,
    gnome_major: u32,
) -> Result<(VerifiedRelease, Vec<u8>), DiscoveryError> {
    Checker::new().download_pin(source, gnome_major)
}

/// Recheck the exact approved remote identity after interactive consent.
pub fn recheck_registered(
    source: &Source,
    approved_notes: Option<&str>,
) -> Result<(), DiscoveryError> {
    Checker::new().recheck_registered(source, approved_notes)
}

/// Revalidate an already approved journal pin before a not-applied recovery.
/// Release notes were not persisted in the journal; recovery asks for consent
/// to the recorded identity, not a different release or current latest tag.
pub fn recheck_registered_identity(source: &Source) -> Result<Option<String>, DiscoveryError> {
    Checker::new().recheck_pin(source)
}

/// Select a proposed update without changing the registered baseline.
/// The existing version policy also permits restoring the accepted pin after
/// rollback or explicit adoption, but never silently selects an older tag.
pub fn update_target(
    source: &Source,
    repository: &RepositoryIdentity,
    release: &Release,
) -> Result<Source, DiscoveryError> {
    let installed = source.installed.as_ref().ok_or(DiscoveryError::Invalid(
        "No recorded installation; install or adopt first",
    ))?;
    match classify_check(source, repository, release) {
        CheckStatus::Unchanged if installed.asset != Some(source.accepted_asset) => {
            return Ok(source.clone());
        }
        CheckStatus::NewerTag => {}
        CheckStatus::Unchanged => {
            return Err(DiscoveryError::Invalid("No newer release available"));
        }
        _ => {
            return Err(DiscoveryError::Invalid(
                "Update candidate blocked; inspect check",
            ));
        }
    }
    let asset = release
        .assets
        .iter()
        .find(|asset| asset.name == source.asset_name)
        .and_then(|asset| asset.identity(release.id))
        .ok_or(DiscoveryError::Invalid("No verified asset identity"))?;
    let mut target = source.clone();
    target.release_tag = release.tag.clone();
    target.accepted_asset = asset;
    Ok(target)
}

fn retrieve_release(
    repository: &RepositoryIdentity,
    asset: AssetIdentity,
    uuid: Option<&ExtensionUuid>,
    gnome_major: u32,
) -> Result<(VerifiedRelease, Vec<u8>), DiscoveryError> {
    retrieve_with_checker(&mut Checker::new(), repository, asset, uuid, gnome_major)
}

fn retrieve_with_checker(
    checker: &mut Checker,
    repository: &RepositoryIdentity,
    asset: AssetIdentity,
    uuid: Option<&ExtensionUuid>,
    gnome_major: u32,
) -> Result<(VerifiedRelease, Vec<u8>), DiscoveryError> {
    if gnome_major < 45 {
        return Err(DiscoveryError::Invalid("Unsupported GNOME major"));
    }
    checker.require_requests(5)?;
    let path = repository_path(&repository.url);
    let release_path = format!("{path}/releases/{}", asset.release_id);
    checker.check_repository(&path, repository)?;
    checker.require_requests(4)?;
    let response = checker.get(&release_path)?;
    let before = parse_release(&response)?;
    let notes = release_notes(&response)?;
    let selected = selected_asset(&before, asset)?;
    // Avoid an archive transfer when updated quota cannot cover the
    // asset API request and the two mandatory post-download rechecks.
    checker.require_requests(3)?;
    let bytes = checker.download_asset(
        &format!("{path}/releases/assets/{}", asset.asset_id),
        selected.size,
    )?;
    let info = package::inspect(&bytes, asset.digest, uuid, gnome_major)
        .map_err(DiscoveryError::Package)?;
    let response = checker.get(&release_path)?;
    let after = parse_release(&response)?;
    if !same_selection(&before, &after, asset)? || release_notes(&response)? != notes {
        return Err(DiscoveryError::Invalid(
            "Selected release or asset metadata changed",
        ));
    }
    checker.check_repository(&path, repository)?;
    Ok((
        VerifiedRelease {
            package: info,
            asset_name: selected.name.clone(),
            release_tag: before.tag,
            notes,
        },
        bytes,
    ))
}

fn release_notes(data: &[u8]) -> Result<Option<String>, DiscoveryError> {
    if data.len() as u64 > MAX_RESPONSE {
        return Err(DiscoveryError::Invalid(
            "Release notes response exceeds limit",
        ));
    }
    #[derive(Deserialize)]
    struct Notes {
        body: Option<String>,
    }
    let raw: Notes = serde_json::from_slice(data).map_err(DiscoveryError::Json)?;
    Ok(raw.body)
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

#[cfg(test)]
fn download(agent: &ureq::Agent, url: &str, size: u64) -> Result<Vec<u8>, DiscoveryError> {
    download_with_quota(agent, url, size, None)
}

#[cfg(test)]
fn download_with_quota(
    agent: &ureq::Agent,
    url: &str,
    size: u64,
    quota: Option<&mut Quota>,
) -> Result<Vec<u8>, DiscoveryError> {
    if size == 0 || size > MAX_ARCHIVE_BYTES {
        return Err(DiscoveryError::Invalid("Invalid asset size"));
    }
    let authorization = configured_authorization(url)?;
    download_with_authorization(agent, url, size, quota, authorization)
}

fn download_with_authorization(
    agent: &ureq::Agent,
    url: &str,
    size: u64,
    quota: Option<&mut Quota>,
    authorization: Option<HeaderValue>,
) -> Result<Vec<u8>, DiscoveryError> {
    let mut request = agent
        .get(url)
        .header("Accept", "application/octet-stream")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .header(
            "User-Agent",
            concat!("extstream/", env!("CARGO_PKG_VERSION")),
        );
    if let Some(authorization) = authorization
        && api_authorization(url, Some("safe-check"))?.is_some()
    {
        request = request.header("Authorization", authorization);
    }
    let mut response = request
        .call()
        .map_err(|error| DiscoveryError::Network(Box::new(error)))?;
    let code = response.status().as_u16();
    let now = unix_now();
    let reset = observe_quota(response.headers(), code, quota, now);
    if !matches!(code, 200 | 302) {
        return Err(api_error(code, response.headers(), reset, now));
    }
    if code == 302 {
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
    use std::time::Duration;

    #[cfg(unix)]
    fn github_cli_test_guard() -> std::sync::MutexGuard<'static, ()> {
        static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
        LOCK.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    #[cfg(unix)]
    fn publish_executable(path: &std::path::Path, content: &str) {
        let status = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg("set -e\numask 077\nprintf '%s' \"$1\" > \"$2\"\nchmod 700 \"$2\"")
            .arg("extstream-fixture-publisher")
            .arg(content)
            .arg(path)
            .status()
            .expect("start fixture publisher");
        assert!(status.success(), "fixture publisher failed: {status}");
    }

    #[cfg(unix)]
    struct WritableExecutableHolder {
        child: std::process::Child,
        stdin: Option<std::process::ChildStdin>,
    }

    #[cfg(unix)]
    impl WritableExecutableHolder {
        fn start(path: &std::path::Path) -> Self {
            let mut child = std::process::Command::new("/bin/sh")
                .arg("-c")
                .arg("exec 3>>\"$1\"\nprintf 'ready\\n'\ncat >/dev/null")
                .arg("extstream-writable-holder")
                .arg(path)
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("start writable executable holder");
            let stdin = child.stdin.take();
            let stdout = child.stdout.take().expect("holder stdout");
            let (ready_tx, ready_rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                use std::io::BufRead;
                let mut line = String::new();
                let result = std::io::BufReader::new(stdout).read_line(&mut line);
                let _ = ready_tx.send(result.is_ok() && line == "ready\n");
            });
            let holder = Self { child, stdin };
            match ready_rx.recv_timeout(Duration::from_secs(2)) {
                Ok(true) => holder,
                Ok(false) => panic!("writable executable holder exited before readiness"),
                Err(error) => panic!("writable executable holder readiness failed: {error}"),
            }
        }

        fn close_and_wait(&mut self) {
            self.stdin.take();
            let deadline = std::time::Instant::now() + Duration::from_secs(2);
            loop {
                if let Some(status) = self.child.try_wait().expect("wait for holder") {
                    assert!(status.success(), "writable holder failed: {status}");
                    return;
                }
                assert!(
                    std::time::Instant::now() < deadline,
                    "holder did not exit after EOF"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
        }
    }

    #[cfg(unix)]
    impl Drop for WritableExecutableHolder {
        fn drop(&mut self) {
            self.stdin.take();
            if self.child.try_wait().ok().flatten().is_none() {
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
        }
    }

    #[cfg(unix)]
    fn fake_gh(body: &str) -> (std::path::PathBuf, std::path::PathBuf) {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "extstream-fake-gh-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("gh");
        publish_executable(&path, &format!("#!/bin/sh\n{body}\n"));
        (dir, path)
    }

    #[cfg(unix)]
    #[test]
    fn fake_gh_resolution_is_bounded_and_fails_closed() {
        let _guard = github_cli_test_guard();
        let (dir, path) = fake_gh("printf 'gh_fixture_token\\n'");
        let (auth, mode, reason) = resolve_authorization_with_reason(
            None,
            false,
            path.as_os_str(),
            Duration::from_secs(1),
        );
        assert_eq!(
            reason,
            AuthResolutionReason::GitHubCli,
            "fake gh failed: {reason:?}"
        );
        assert_eq!(mode, AuthMode::GitHubCli, "reason: {reason:?}");
        assert!(
            auth.as_ref()
                .is_some_and(|value| value == "Bearer gh_fixture_token"),
            "fake gh failure category: {reason:?}"
        );
        std::fs::remove_dir_all(dir).unwrap();

        let (dir, path) = fake_gh("(sleep 5) & printf 'gh_fixture_token\\n'");
        let start = std::time::Instant::now();
        let (auth, mode, reason) = resolve_authorization_with_reason(
            None,
            false,
            path.as_os_str(),
            Duration::from_secs(5),
        );
        assert_eq!(
            reason,
            AuthResolutionReason::GitHubCli,
            "fake gh failed: {reason:?}"
        );
        assert_eq!(mode, AuthMode::GitHubCli);
        assert!(auth.is_some());
        assert!(start.elapsed() < Duration::from_secs(3));
        std::fs::remove_dir_all(dir).unwrap();

        let (dir, path) = fake_gh("sleep 1");
        let start = std::time::Instant::now();
        let (auth, mode, reason) = resolve_authorization_with_reason(
            None,
            false,
            path.as_os_str(),
            Duration::from_millis(150),
        );
        assert!(auth.is_none());
        assert_eq!(mode, AuthMode::Anonymous, "reason: {reason:?}");
        assert_eq!(reason, AuthResolutionReason::Timeout);
        assert!(start.elapsed() < Duration::from_secs(1));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn parallel_fake_gh_creation_and_spawn_always_succeeds() {
        let _guard = github_cli_test_guard();
        let workers = 12;
        let iterations = 20;
        let threads = (0..workers)
            .map(|_| {
                std::thread::spawn(move || {
                    for _ in 0..iterations {
                        let (dir, path) = fake_gh("printf 'gh_fixture_token\\n'");
                        let (auth, mode, reason) = resolve_authorization_with_reason(
                            None,
                            false,
                            path.as_os_str(),
                            Duration::from_secs(5),
                        );
                        assert_eq!(reason, AuthResolutionReason::GitHubCli, "iteration failed");
                        assert_eq!(mode, AuthMode::GitHubCli, "reason: {reason:?}");
                        assert!(
                            auth.as_ref()
                                .is_some_and(|value| value == "Bearer gh_fixture_token"),
                            "reason: {reason:?}"
                        );
                        std::fs::remove_dir_all(dir).unwrap();
                    }
                })
            })
            .collect::<Vec<_>>();
        for thread in threads {
            thread.join().unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn writable_executable_descriptor_reports_etxtbsy_then_succeeds_after_close() {
        let _guard = github_cli_test_guard();
        let (dir, path) = fake_gh("printf 'gh_fixture_token\\n'");
        let mut writable = WritableExecutableHolder::start(&path);
        let (auth, mode, reason) = resolve_authorization_with_reason(
            None,
            false,
            path.as_os_str(),
            Duration::from_secs(1),
        );
        assert_eq!(mode, AuthMode::Anonymous, "reason: {reason:?}");
        assert!(auth.is_none(), "reason: {reason:?}");
        assert_eq!(
            reason,
            AuthResolutionReason::Spawn(std::io::ErrorKind::ExecutableFileBusy, Some(26))
        );
        writable.close_and_wait();
        let (auth, mode, reason) = resolve_authorization_with_reason(
            None,
            false,
            path.as_os_str(),
            Duration::from_secs(1),
        );
        assert_eq!(
            reason,
            AuthResolutionReason::GitHubCli,
            "reason: {reason:?}"
        );
        assert_eq!(mode, AuthMode::GitHubCli, "reason: {reason:?}");
        assert!(auth.is_some_and(|value| value == "Bearer gh_fixture_token"));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn fake_gh_immediate_exit_token_is_always_drained() {
        let _guard = github_cli_test_guard();
        let (dir, path) = fake_gh("printf 'gh_fixture_token\\n'");
        for iteration in 0..200 {
            let (auth, mode, reason) = resolve_authorization_with_reason(
                None,
                false,
                path.as_os_str(),
                Duration::from_secs(5),
            );
            assert_eq!(mode, AuthMode::GitHubCli, "iteration {iteration}");
            assert!(
                auth.is_some_and(|value| value == "Bearer gh_fixture_token"),
                "fake gh failure category: {reason:?}; iteration {iteration}"
            );
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn fake_gh_missing_executable_and_malformed_output_are_anonymous() {
        let _guard = github_cli_test_guard();
        let missing =
            std::env::temp_dir().join(format!("extstream-missing-gh-{}", std::process::id()));
        let (auth, mode, reason) = resolve_authorization_with_reason(
            None,
            false,
            missing.as_os_str(),
            Duration::from_secs(1),
        );
        assert!(auth.is_none());
        assert_eq!(mode, AuthMode::Anonymous, "reason: {reason:?}");
        assert!(
            matches!(reason, AuthResolutionReason::Spawn(_, _)),
            "reason: {reason:?}"
        );

        for (body, expected) in [
            ("exit 1", AuthResolutionReason::ChildStatus),
            ("", AuthResolutionReason::EmptyOutput),
            (
                "printf 'two\\nlines\\n'",
                AuthResolutionReason::MalformedOutput,
            ),
            ("printf 'bad token\\n'", AuthResolutionReason::InvalidToken),
            (
                "head -c 4097 /dev/zero",
                AuthResolutionReason::OversizedOutput,
            ),
        ] {
            let (dir, path) = fake_gh(body);
            let (auth, mode, reason) = resolve_authorization_with_reason(
                None,
                false,
                path.as_os_str(),
                Duration::from_secs(1),
            );
            assert!(auth.is_none(), "failure category: {reason:?}");
            assert_eq!(mode, AuthMode::Anonymous, "failure category: {reason:?}");
            assert_eq!(reason, expected, "unexpected safe failure category");
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn background_auth_lookup_is_noninteractive_and_falls_back_anonymously() {
        let _guard = github_cli_test_guard();
        let missing =
            std::env::temp_dir().join(format!("extstream-no-gh-on-path-{}", std::process::id()));
        let (auth, mode) =
            resolve_authorization_with(None, false, missing.as_os_str(), Duration::from_secs(1));
        assert!(auth.is_none());
        assert_eq!(mode, AuthMode::Anonymous);

        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "extstream-noninteractive-gh-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("gh");
        let calls = dir.join("calls");
        publish_executable(
            &path,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$*|$GH_PROMPT_DISABLED\" >> '{}'\n\nif read input; then exit 9; fi\nexit 1\n",
                calls.display()
            ).as_str(),
        );
        let (auth, mode) =
            resolve_authorization_with(None, false, path.as_os_str(), Duration::from_secs(1));
        assert!(auth.is_none());
        assert_eq!(mode, AuthMode::Anonymous);
        assert_eq!(
            std::fs::read_to_string(&calls).unwrap(),
            "auth token --hostname github.com --no-refresh|1\n"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn explicit_token_takes_precedence_over_gh_and_invalid_token_fails_closed() {
        let missing =
            std::env::temp_dir().join(format!("extstream-missing-gh-{}", std::process::id()));
        let (auth, mode) = resolve_authorization_with(
            Some(Ok("explicit_fixture_token".into())),
            false,
            missing.as_os_str(),
            Duration::from_secs(1),
        );
        assert_eq!(auth.unwrap(), "Bearer explicit_fixture_token");
        assert_eq!(mode, AuthMode::EnvironmentToken);
        let (auth, mode) = resolve_authorization_with(
            Some(Err(())),
            false,
            missing.as_os_str(),
            Duration::from_secs(1),
        );
        assert!(auth.is_none());
        assert_eq!(mode, AuthMode::InvalidEnvironmentToken);
    }

    // Intercept at the same middleware boundary as live_request_cost.
    // No production URL overrides or real requests; credentials are synthetic.
    struct ScriptedResponse {
        url: String,
        code: u16,
        headers: Vec<(&'static str, String)>,
        bytes: Vec<u8>,
    }

    type ResponseQueue =
        std::sync::Arc<std::sync::Mutex<std::collections::VecDeque<ScriptedResponse>>>;

    struct ScriptedApi(ResponseQueue);

    impl ureq::middleware::Middleware for ScriptedApi {
        fn handle(
            &self,
            request: ureq::http::Request<ureq::SendBody<'_>>,
            _next: ureq::middleware::MiddlewareNext<'_>,
        ) -> Result<ureq::http::Response<ureq::Body>, ureq::Error> {
            let expected = self
                .0
                .lock()
                .unwrap()
                .pop_front()
                .expect("unexpected dispatch");
            assert_eq!(request.method(), ureq::http::Method::GET);
            assert_eq!(request.uri().to_string(), expected.url);
            if request.uri().path() == "/repos/credential-fixture/probe/releases/assets/4" {
                assert_eq!(
                    request.headers().get("authorization").unwrap(),
                    "Bearer synthetic_ci_credential"
                );
                assert_eq!(
                    request.headers().get("accept").unwrap(),
                    "application/octet-stream"
                );
            }
            if request.uri().host() != Some("api.github.com") {
                assert!(!request.headers().contains_key("authorization"));
            }
            if matches!(
                request.uri().host(),
                Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com")
            ) {
                assert!(!request.headers().contains_key("accept"));
                assert!(!request.headers().contains_key("x-github-api-version"));
            }
            let mut response = ureq::http::Response::builder().status(expected.code);
            for (name, value) in expected.headers {
                response = response.header(name, value);
            }
            Ok(response
                .body(ureq::Body::builder().data(expected.bytes))
                .unwrap())
        }
    }

    fn scripted_checker(
        mut checker: Checker,
        steps: Vec<ScriptedResponse>,
    ) -> (Checker, ResponseQueue) {
        let queue = std::sync::Arc::new(std::sync::Mutex::new(steps.into()));
        checker.agent = ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(0)
            .http_status_as_error(false)
            .middleware(ScriptedApi(queue.clone()))
            .build()
            .new_agent();
        (checker, queue)
    }

    fn api_step(path: &str, code: u16, bytes: Vec<u8>) -> ScriptedResponse {
        ScriptedResponse {
            url: format!("https://api.github.com/repos/example/repo{path}"),
            code,
            headers: Vec::new(),
            bytes,
        }
    }

    fn fixture_repo() -> Vec<u8> {
        br#"{"id":1,"full_name":"example/repo","private":false,"owner":{"id":2,"login":"example"}}"#
            .to_vec()
    }

    fn fixture_package() -> (Source, Vec<u8>, Vec<u8>) {
        use sha2::{Digest, Sha256};
        use std::io::{Cursor, Write};
        use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in [
            (
                "metadata.json",
                &br#"{"uuid":"test@example.org","name":"Test","description":"Test extension","shell-version":["51"]}"#[..],
            ),
            ("extension.js", &b"export default class {}"[..]),
        ] {
            writer
                .start_file(
                    name,
                    SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
                )
                .unwrap();
            writer.write_all(data).unwrap();
        }
        let bytes = writer.finish().unwrap().into_inner();
        let digest = Sha256Digest::from_bytes(Sha256::digest(&bytes).into());
        let source = Source {
            uuid: "test@example.org".parse().unwrap(),
            repository: RepositoryIdentity {
                repository_id: 1.try_into().unwrap(),
                owner_id: 2.try_into().unwrap(),
                url: "https://github.com/example/repo".parse().unwrap(),
            },
            release_tag: "v1".into(),
            asset_name: "extension.zip".into(),
            accepted_asset: AssetIdentity {
                release_id: 3.try_into().unwrap(),
                asset_id: 4.try_into().unwrap(),
                digest,
            },
            installed: None,
            previous: None,
        };
        let release = serde_json::to_vec(&serde_json::json!({
            "id": 3, "tag_name": "v1", "draft": false, "prerelease": false,
            "body": "Reviewed notes",
            "assets": [{"id": 4, "name": "extension.zip", "state": "uploaded",
                "size": bytes.len(), "digest": digest.to_string()}]
        }))
        .unwrap();
        (source, release, bytes)
    }

    fn discovery_steps(release: &[u8]) -> Vec<ScriptedResponse> {
        vec![
            api_step("", 200, fixture_repo()),
            api_step("/releases/latest", 200, release.to_vec()),
            api_step("", 200, fixture_repo()),
        ]
    }

    fn pin_steps(release: &[u8]) -> Vec<ScriptedResponse> {
        vec![
            api_step("", 200, fixture_repo()),
            api_step("/releases/3", 200, release.to_vec()),
            api_step("", 200, fixture_repo()),
        ]
    }

    fn retrieval_steps(release: &[u8], bytes: &[u8]) -> Vec<ScriptedResponse> {
        let mut redirect = api_step("/releases/assets/4", 302, Vec::new());
        redirect.headers.push((
            "location",
            "https://release-assets.githubusercontent.com/fixture".into(),
        ));
        vec![
            api_step("", 200, fixture_repo()),
            api_step("/releases/3", 200, release.to_vec()),
            redirect,
            ScriptedResponse {
                url: "https://release-assets.githubusercontent.com/fixture".into(),
                code: 200,
                // CDN headers must not contaminate the API quota.
                headers: vec![("x-ratelimit-remaining", "0".into())],
                bytes: bytes.to_vec(),
            },
            api_step("/releases/3", 200, release.to_vec()),
            api_step("", 200, fixture_repo()),
        ]
    }

    #[test]
    fn deterministic_install_repeat_resume_and_batch_dispatch_counts() {
        let (source, release, bytes) = fixture_package();
        let mut steps = discovery_steps(&release);
        steps.extend(retrieval_steps(&release, &bytes));
        steps.extend(pin_steps(&release));
        steps.extend(discovery_steps(&release));
        steps.extend(retrieval_steps(&release, &bytes));
        steps.extend(pin_steps(&release));
        for _ in 0..4 {
            steps.extend(discovery_steps(&release));
        }
        let (mut checker, queue) = scripted_checker(Checker::new(), steps);
        let (repository, latest) = checker.discover(&source.repository.url).unwrap();
        let asset = latest.assets[0].identity(latest.id).unwrap();
        let (verified, archive) = checker.download_release(&repository, asset, 51).unwrap();
        assert_eq!(verified.package.uuid, source.uuid);
        assert_eq!(archive, bytes);
        checker
            .recheck_registered(&source, verified.notes.as_deref())
            .unwrap();
        assert_eq!(CHECK_REQUEST_BUDGET - checker.budget, 11);
        assert_eq!(
            checker.check(&source).unwrap().status,
            CheckStatus::Unchanged
        );
        assert_eq!(CHECK_REQUEST_BUDGET - checker.budget, 14);
        let (verified, _) = checker.download_pin(&source, 51).unwrap();
        checker
            .recheck_registered(&source, verified.notes.as_deref())
            .unwrap();
        assert_eq!(CHECK_REQUEST_BUDGET - checker.budget, 22);
        for _ in 0..4 {
            assert_eq!(
                checker.check(&source).unwrap().status,
                CheckStatus::Unchanged
            );
        }
        assert_eq!(CHECK_REQUEST_BUDGET - checker.budget, 34);
        assert!(queue.lock().unwrap().is_empty());
    }

    #[test]
    fn deterministic_dispatch_accounting_separates_api_from_asset_downloads() {
        let (source, release, bytes) = fixture_package();

        // An ordinary check uses three API dispatches and no asset request.
        let (mut checker, queue) = scripted_checker(Checker::new(), discovery_steps(&release));
        assert_eq!(
            checker.check(&source).unwrap().status,
            CheckStatus::Unchanged
        );
        assert_eq!(CHECK_REQUEST_BUDGET - checker.budget, 3);
        assert!(queue.lock().unwrap().is_empty());

        // A changed release candidate adds a historical source-pin check,
        // exact target retrieval and post-consent source/target rechecks.
        let mut newer: serde_json::Value = serde_json::from_slice(&release).unwrap();
        newer["tag_name"] = serde_json::json!("v2");
        newer["id"] = serde_json::json!(5);
        newer["assets"][0]["id"] = serde_json::json!(6);
        let newer = serde_json::to_vec(&newer).unwrap();
        let target_asset = AssetIdentity {
            release_id: 5.try_into().unwrap(),
            asset_id: 6.try_into().unwrap(),
            digest: source.accepted_asset.digest,
        };
        let mut steps = discovery_steps(&newer);
        steps.extend(pin_steps(&release));
        let mut retrieval = retrieval_steps(&newer, &bytes);
        // retrieval fixture identifies the historical release/asset IDs;
        // rewrite its exact endpoint paths to the new candidate IDs.
        for step in &mut retrieval {
            step.url = step.url.replace("/releases/3", "/releases/5");
            step.url = step.url.replace("/assets/4", "/assets/6");
        }
        steps.extend(retrieval);
        steps.extend(pin_steps(&release));
        let mut target_pin = pin_steps(&newer);
        target_pin[1].url = target_pin[1].url.replace("/releases/3", "/releases/5");
        steps.extend(target_pin);
        let (mut checker, queue) = scripted_checker(Checker::new(), steps);
        let (repository, latest) = checker.discover(&source.repository.url).unwrap();
        assert_eq!(
            classify_check(&source, &repository, &latest),
            CheckStatus::NewerTag
        );
        let target = Source {
            release_tag: "v2".into(),
            accepted_asset: target_asset,
            ..source.clone()
        };
        checker.recheck_pin(&source).unwrap();
        checker.download_pin(&target, 51).unwrap();
        checker.recheck_pin(&source).unwrap();
        checker
            .recheck_registered(&target, Some("Reviewed notes"))
            .unwrap();
        // Seventeen REST API dispatches and one CDN archive transfer. The
        // local/API budget tracks the former; CDN traffic has size limits.
        assert_eq!(CHECK_REQUEST_BUDGET - checker.budget, 17);
        assert!(queue.lock().unwrap().is_empty());
    }

    #[test]
    fn deterministic_failures_stop_dispatch_at_first_or_mid_operation() {
        let (source, release, bytes) = fixture_package();
        for code in [403, 429, 404] {
            let (mut checker, queue) =
                scripted_checker(Checker::new(), vec![api_step("", code, Vec::new())]);
            let error = checker.discover(&source.repository.url).unwrap_err();
            if code == 429 {
                assert!(matches!(
                    error,
                    DiscoveryError::RateLimited { retry_at: None }
                ));
            } else {
                assert!(matches!(error, DiscoveryError::Http(actual) if actual == code));
            }
            assert_eq!(CHECK_REQUEST_BUDGET - checker.budget, 1);
            assert!(queue.lock().unwrap().is_empty());
        }
        let mut first = api_step("", 200, fixture_repo());
        first.headers.push(("x-ratelimit-remaining", "1".into()));
        let (mut checker, queue) = scripted_checker(Checker::new(), vec![first]);
        assert!(matches!(
            checker.discover(&source.repository.url),
            Err(DiscoveryError::InsufficientQuota {
                remaining: 1,
                required: 2,
                ..
            })
        ));
        assert_eq!(CHECK_REQUEST_BUDGET - checker.budget, 1);
        assert!(queue.lock().unwrap().is_empty());

        for code in [403, 429] {
            let mut steps = discovery_steps(&release);
            steps.extend(retrieval_steps(&release, &bytes));
            let mut limited = api_step("", code, Vec::new());
            limited.headers.push(("x-ratelimit-remaining", "0".into()));
            limited.headers.push(("retry-after", "60".into()));
            steps.push(limited);
            let (mut checker, queue) = scripted_checker(Checker::new(), steps);
            let (repository, latest) = checker.discover(&source.repository.url).unwrap();
            let asset = latest.assets[0].identity(latest.id).unwrap();
            let (verified, _) = checker.download_release(&repository, asset, 51).unwrap();
            let retry_at = match checker
                .recheck_registered(&source, verified.notes.as_deref())
                .unwrap_err()
            {
                DiscoveryError::RateLimited { retry_at: Some(at) } => at,
                other => panic!("expected retry deadline, got {other:?}"),
            };
            assert_eq!(CHECK_REQUEST_BUDGET - checker.budget, 9);
            assert!(matches!(
                checker.recheck_pin(&source),
                Err(DiscoveryError::RateLimited { retry_at: Some(at) }) if at == retry_at
            ));
            assert_eq!(CHECK_REQUEST_BUDGET - checker.budget, 9);
            assert!(queue.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn scripted_install_budget_stops_before_archive_or_preserves_final_recheck() {
        let (source, release, bytes) = fixture_package();
        for remaining in [0, 1, 2, 3, 7, 8, 13, 14] {
            let mut steps = discovery_steps(&release);
            steps[2]
                .headers
                .push(("x-ratelimit-remaining", remaining.to_string()));
            if remaining >= 8 {
                steps.extend(retrieval_steps(&release, &bytes));
                steps.extend(pin_steps(&release));
            }
            let (mut checker, queue) = scripted_checker(Checker::new(), steps);
            let (repository, latest) = checker.discover(&source.repository.url).unwrap();
            if remaining < 8 {
                assert!(matches!(
                    checker.require_requests(8),
                    Err(DiscoveryError::InsufficientQuota {
                        remaining: observed,
                        required: 8,
                        ..
                    }) if observed == remaining
                ));
                assert_eq!(CHECK_REQUEST_BUDGET - checker.budget, 3);
            } else {
                checker.require_requests(8).unwrap();
                let asset = latest.assets[0].identity(latest.id).unwrap();
                let (verified, _) = checker.download_release(&repository, asset, 51).unwrap();
                checker
                    .recheck_registered(&source, verified.notes.as_deref())
                    .unwrap();
                assert_eq!(CHECK_REQUEST_BUDGET - checker.budget, 11);
                assert_eq!(checker.quota.remaining, Some(remaining - 8));
            }
            assert!(queue.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn scripted_cdn_failure_does_not_set_api_quota_deadline() {
        let (source, release, bytes) = fixture_package();
        let mut steps = retrieval_steps(&release, &bytes);
        steps.truncate(4);
        steps[0]
            .headers
            .push(("x-ratelimit-remaining", "20".into()));
        steps[3].code = 429;
        steps[3].headers.push(("retry-after", "60".into()));
        let (mut checker, queue) = scripted_checker(Checker::new(), steps);
        assert!(matches!(
            checker.download_pin(&source, 51),
            Err(DiscoveryError::Http(429))
        ));
        assert_eq!(CHECK_REQUEST_BUDGET - checker.budget, 3);
        assert_eq!(checker.quota.remaining, Some(18));
        assert_eq!(checker.retry_at(), None);
        assert!(queue.lock().unwrap().is_empty());
    }

    #[test]
    fn asset_redirect_observes_api_quota_headers_and_ignores_cdn_headers() {
        let (source, release, bytes) = fixture_package();
        let mut steps = retrieval_steps(&release, &bytes);
        steps[2]
            .headers
            .push(("x-ratelimit-remaining", "15".into()));
        steps[3].headers.push(("retry-after", "60".into()));
        let (mut checker, queue) = scripted_checker(Checker::new(), steps);
        checker.download_pin(&source, 51).unwrap();
        // The API 302 sets 15 remaining; the two later REST rechecks charge
        // that value to 13. The CDN's remaining=0 and retry-after are ignored.
        assert_eq!(checker.quota.remaining, Some(13));
        assert_eq!(checker.retry_at(), None);
        assert_eq!(CHECK_REQUEST_BUDGET - checker.budget, 5);
        assert!(queue.lock().unwrap().is_empty());
    }

    #[test]
    fn direct_asset_200_observes_api_quota_headers() {
        let mut response = api_step("/releases/assets/4", 200, b"zip".to_vec());
        response.headers.push(("x-ratelimit-remaining", "8".into()));
        let (mut checker, queue) = scripted_checker(Checker::new(), vec![response]);
        assert_eq!(
            checker
                .download_asset(
                    "https://api.github.com/repos/example/repo/releases/assets/4",
                    3
                )
                .unwrap(),
            b"zip"
        );
        assert_eq!(CHECK_REQUEST_BUDGET - checker.budget, 1);
        assert_eq!(checker.quota.remaining, Some(8));
        assert!(queue.lock().unwrap().is_empty());
    }

    #[test]
    fn exact_quota_exhaustion_stops_before_asset_request() {
        let (source, release, _) = fixture_package();
        let mut steps = vec![
            api_step("", 200, fixture_repo()),
            api_step("/releases/3", 200, release),
        ];
        // Exhaustion is reported by the historical release response. There
        // are not enough requests left for the asset request and final checks.
        steps[1].headers.push(("x-ratelimit-remaining", "2".into()));
        let (mut checker, queue) = scripted_checker(Checker::new(), steps);
        assert!(matches!(
            checker.download_pin(&source, 51),
            Err(DiscoveryError::InsufficientQuota {
                remaining: 2,
                required: 3,
                ..
            })
        ));
        assert_eq!(CHECK_REQUEST_BUDGET - checker.budget, 2);
        assert!(queue.lock().unwrap().is_empty());
    }

    #[test]
    fn scripted_latest_release_404_is_not_repository_or_pin_absence() {
        let (source, _, _) = fixture_package();
        let steps = vec![
            api_step("", 200, fixture_repo()),
            api_step("/releases/latest", 404, Vec::new()),
        ];
        let (mut checker, queue) = scripted_checker(Checker::new(), steps);
        assert!(matches!(
            checker.discover(&source.repository.url),
            Err(DiscoveryError::LatestReleaseUnavailable)
        ));
        assert_eq!(CHECK_REQUEST_BUDGET - checker.budget, 2);
        assert!(queue.lock().unwrap().is_empty());
    }

    // Missing-release re-trust used to depend on a shared anonymous GitHub
    // IP quota in the GNOME VM. Exercise the precise production HTTP path
    // with scripted responses, including the pre- and post-consent checks.
    fn missing_release_steps() -> Vec<ScriptedResponse> {
        vec![
            api_step("", 200, fixture_repo()),
            api_step("/releases/5", 404, Vec::new()),
            api_step("", 200, fixture_repo()),
        ]
    }

    #[test]
    fn scripted_retrust_review_and_approval_recheck_exact_candidate() {
        let (mut target, release, bytes) = fixture_package();
        target.release_tag = "v2.0.0".into();
        let mut release: serde_json::Value = serde_json::from_slice(&release).unwrap();
        release["tag_name"] = serde_json::json!("v2.0.0");
        let release = serde_json::to_vec(&release).unwrap();
        let mut old = target.clone();
        old.release_tag = "v1.0.0".into();
        old.accepted_asset.release_id = 5.try_into().unwrap();
        old.accepted_asset.asset_id = 6.try_into().unwrap();

        // Preview/cancel terminates after the verified candidate review.
        // Approval requires fresh old-pin, candidate and notes evidence.
        for approve in [false, true] {
            let mut steps = missing_release_steps();
            steps.extend(discovery_steps(&release));
            steps.extend(retrieval_steps(&release, &bytes));
            if approve {
                steps.extend(missing_release_steps());
                steps.extend(discovery_steps(&release));
                steps.extend(pin_steps(&release));
            }
            let (mut checker, queue) = scripted_checker(Checker::new(), steps);
            assert_eq!(
                checker.missing_pin(&old).unwrap(),
                MissingPin::ReleaseUnavailable
            );
            let result = checker.check(&old).unwrap();
            assert_eq!(result.status, CheckStatus::NewerTag);
            assert_eq!(
                result.latest_tag.as_deref(),
                Some(target.release_tag.as_str())
            );
            assert_eq!(result.candidate_asset, Some(target.accepted_asset));
            let (verified, archive) = checker.download_pin(&target, 51).unwrap();
            assert_eq!(archive, bytes);
            assert_eq!(verified.package.uuid, old.uuid);
            assert_eq!(verified.notes.as_deref(), Some("Reviewed notes"));
            if approve {
                assert_eq!(
                    checker.missing_pin(&old).unwrap(),
                    MissingPin::ReleaseUnavailable
                );
                let result = checker.check(&old).unwrap();
                assert_eq!(result.status, CheckStatus::NewerTag);
                assert_eq!(
                    result.latest_tag.as_deref(),
                    Some(target.release_tag.as_str())
                );
                assert_eq!(result.candidate_asset, Some(target.accepted_asset));
                checker
                    .recheck_registered(&target, verified.notes.as_deref())
                    .unwrap();
            }
            assert!(queue.lock().unwrap().is_empty());
        }
    }

    #[test]
    fn scripted_retrust_absence_is_not_forbidden_quota_or_repository_404() {
        let (source, release, _) = fixture_package();
        for code in [403, 429, 500] {
            let steps = vec![
                api_step("", 200, fixture_repo()),
                api_step("/releases/3", code, Vec::new()),
            ];
            let (mut checker, queue) = scripted_checker(Checker::new(), steps);
            let error = checker.missing_pin(&source).unwrap_err();
            if code == 429 {
                assert!(matches!(error, DiscoveryError::RateLimited { .. }));
            } else {
                assert!(matches!(error, DiscoveryError::Http(actual) if actual == code));
            }
            assert!(queue.lock().unwrap().is_empty());
        }
        let mut limited = api_step("/releases/3", 403, Vec::new());
        limited.headers.push(("x-ratelimit-remaining", "0".into()));
        limited.headers.push(("retry-after", "60".into()));
        let steps = vec![api_step("", 200, fixture_repo()), limited];
        let (mut checker, queue) = scripted_checker(Checker::new(), steps);
        assert!(matches!(
            checker.missing_pin(&source),
            Err(DiscoveryError::RateLimited { .. })
        ));
        assert!(queue.lock().unwrap().is_empty());

        for steps in [
            vec![api_step("", 404, Vec::new())],
            vec![
                api_step("", 200, fixture_repo()),
                api_step("/releases/3", 404, Vec::new()),
                api_step("", 404, Vec::new()),
            ],
        ] {
            let (mut checker, queue) = scripted_checker(Checker::new(), steps);
            assert!(matches!(
                checker.missing_pin(&source),
                Err(DiscoveryError::Http(404))
            ));
            assert!(queue.lock().unwrap().is_empty());
        }

        let steps = vec![
            api_step("", 200, fixture_repo()),
            api_step("/releases/3", 200, release),
        ];
        let (mut checker, queue) = scripted_checker(Checker::new(), steps);
        assert!(matches!(
            checker.missing_pin(&source),
            Err(DiscoveryError::Invalid(
                "Historical asset still present or replaced; re-trust refused"
            ))
        ));
        assert!(queue.lock().unwrap().is_empty());
    }

    #[test]
    fn install_preflight_checks_remaining_phase_cost_without_dispatch() {
        let mut checker = Checker::new();
        for remaining in 0..=14 {
            checker.quota.remaining = Some(remaining);
            for required in [3, 5, 6, 14] {
                assert_eq!(
                    checker.require_requests(required).is_ok(),
                    remaining >= required
                );
            }
        }
        assert_eq!(checker.budget, CHECK_REQUEST_BUDGET);
        checker.quota.remaining = None;
        checker.budget = 4;
        assert!(checker.require_requests(3).is_ok());
        assert!(matches!(
            checker.require_requests(5),
            Err(DiscoveryError::BudgetExhausted)
        ));
        assert_eq!(checker.budget, 4);
    }

    #[test]
    fn known_insufficient_quota_stops_complete_phases_before_dispatch() {
        let source = Source {
            uuid: "test@example.org".parse().unwrap(),
            repository: RepositoryIdentity {
                repository_id: 1.try_into().unwrap(),
                owner_id: 2.try_into().unwrap(),
                url: "https://github.com/example/extension".parse().unwrap(),
            },
            asset_name: "extension.zip".into(),
            release_tag: "v1".into(),
            accepted_asset: AssetIdentity {
                release_id: 3.try_into().unwrap(),
                asset_id: 4.try_into().unwrap(),
                digest: Sha256Digest::from_bytes([0; 32]),
            },
            installed: None,
            previous: None,
        };
        let mut checker = Checker::new();
        checker.quota.remaining = Some(2);
        assert!(matches!(
            checker.discover(&source.repository.url),
            Err(DiscoveryError::InsufficientQuota { required: 3, .. })
        ));
        assert!(matches!(
            checker.check(&source),
            Err(DiscoveryError::InsufficientQuota { required: 3, .. })
        ));
        assert!(matches!(
            checker.recheck_pin(&source),
            Err(DiscoveryError::InsufficientQuota { required: 3, .. })
        ));
        assert!(matches!(
            checker.missing_pin(&source),
            Err(DiscoveryError::InsufficientQuota { required: 3, .. })
        ));
        checker.quota.remaining = Some(4);
        assert!(matches!(
            checker.download_pin(&source, 51),
            Err(DiscoveryError::InsufficientQuota { required: 5, .. })
        ));
        assert!(matches!(
            checker.download_release(&source.repository, source.accepted_asset, 51),
            Err(DiscoveryError::InsufficientQuota { required: 5, .. })
        ));
        assert_eq!(checker.budget, CHECK_REQUEST_BUDGET);
        checker.quota.remaining = None;
        checker.budget = 2;
        assert!(matches!(
            checker.check(&source),
            Err(DiscoveryError::BudgetExhausted)
        ));
        assert_eq!(checker.budget, 2);
    }

    #[test]
    fn checker_expiry_clears_observed_quota_and_local_budget_still_bounds_work() {
        let mut checker = Checker::manual_updates(1);
        checker.quota.remaining = Some(1);
        checker.quota.reset_at = Some(5_000);
        checker.quota.retry_at = Some(5_000);
        checker.quota.retry_code = Some(429);
        assert!(matches!(
            checker.require_requests_at(3, 4_999),
            Err(DiscoveryError::RateLimited {
                retry_at: Some(5_000)
            })
        ));
        assert!(checker.require_requests_at(3, 5_000).is_ok());
        assert_eq!(checker.quota.remaining, None);
        assert_eq!(checker.quota.retry_at, None);

        checker.budget = 2;
        checker.quota.remaining = None;
        assert!(matches!(
            checker.require_requests_at(3, 5_000),
            Err(DiscoveryError::BudgetExhausted)
        ));
        assert_eq!(checker.budget, 2);
    }

    #[test]
    fn delivery_budget_keeps_shared_quota_reserve() {
        let mut checker = Checker::background();
        checker.quota.remaining = Some(19);
        assert!(matches!(
            checker.require_delivery_budget(),
            Err(DiscoveryError::InsufficientQuota { .. })
        ));
        checker.quota.remaining = Some(20);
        assert!(checker.require_delivery_budget().is_ok());
        checker.budget = 13;
        assert!(matches!(
            checker.require_delivery_budget(),
            Err(DiscoveryError::BudgetExhausted)
        ));
    }

    #[test]
    fn shared_manual_budget_covers_discovery_and_delivery() {
        let mut checker = Checker::manual_updates(4);
        // Simulate the charged API requests in the successful paths:
        // three for discovery, fourteen for delivery, no CDN charge.
        for _ in 0..4 {
            for _ in 0..3 {
                checker.charge().unwrap();
            }
            checker.require_delivery_budget().unwrap();
            for _ in 0..14 {
                checker.charge().unwrap();
            }
        }
        assert_eq!(checker.budget, 0);
        assert!(matches!(
            checker.charge(),
            Err(DiscoveryError::BudgetExhausted)
        ));
        let mut checker = Checker::manual_updates(25);
        for _ in 0..25 * 3 {
            checker.charge().unwrap();
        }
        assert_eq!(checker.budget, 25 * 14);
        assert_eq!(
            Checker::manual_updates(usize::MAX).budget,
            crate::state::MAX_SOURCES as u32 * 17
        );
        checker.quota.remaining = Some(13);
        assert!(matches!(
            checker.require_delivery_budget(),
            Err(DiscoveryError::InsufficientQuota { .. })
        ));
    }

    #[test]
    #[ignore = "live read-only API measurement; requires the pinned public fixture and network"]
    fn live_request_cost() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Instant;
        use ureq::http::{Request, Response};
        use ureq::middleware::MiddlewareNext;
        use ureq::{Body, SendBody};

        static API_CALLS: AtomicUsize = AtomicUsize::new(0);
        static CDN_CALLS: AtomicUsize = AtomicUsize::new(0);
        fn count(
            request: Request<SendBody<'_>>,
            next: MiddlewareNext<'_>,
        ) -> Result<Response<Body>, ureq::Error> {
            match request.uri().host() {
                Some("api.github.com") => {
                    API_CALLS.fetch_add(1, Ordering::Relaxed);
                }
                Some("release-assets.githubusercontent.com" | "objects.githubusercontent.com") => {
                    assert!(!request.headers().contains_key("authorization"));
                    CDN_CALLS.fetch_add(1, Ordering::Relaxed);
                }
                _ => panic!("Unexpected request origin"),
            }
            next.handle(request)
        }

        let mut checker = Checker::manual_updates(3);
        checker.agent = ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(20)))
            .http_status_as_error(false)
            .tls_config(
                ureq::tls::TlsConfig::builder()
                    .root_certs(ureq::tls::RootCerts::PlatformVerifier)
                    .build(),
            )
            .middleware(count)
            .build()
            .new_agent();
        let source = Source {
            uuid: "transcode-appsearch@vyachean.github.io".parse().unwrap(),
            repository: RepositoryIdentity {
                repository_id: 1238782084.try_into().unwrap(),
                owner_id: 66068072.try_into().unwrap(),
                url: "https://github.com/Vyachean/gnome-extension-transcode-searchapp"
                    .parse()
                    .unwrap(),
            },
            asset_name: "transcode-appsearch.shell-extension.zip".into(),
            release_tag: "v0.1.0".into(),
            accepted_asset: AssetIdentity {
                release_id: 470984917.try_into().unwrap(),
                asset_id: 839934070.try_into().unwrap(),
                digest: "sha256:ab8bbb50e2e256ee96773eb594c6c88f577b22cc08ea99ab2f3e882c5f89cf19"
                    .parse()
                    .unwrap(),
            },
            installed: None,
            previous: None,
        };
        let calls = || API_CALLS.load(Ordering::Relaxed);
        let started = Instant::now();
        let (repository, release) = checker.discover(&source.repository.url).unwrap();
        assert_eq!(calls(), 3);
        assert_eq!(
            classify_check(&source, &repository, &release),
            CheckStatus::NewerTag
        );
        let mut target = source.clone();
        target.release_tag = release.tag.clone();
        target.accepted_asset = release
            .assets
            .iter()
            .find(|asset| asset.name == source.asset_name)
            .unwrap()
            .identity(release.id)
            .unwrap();

        // Simulate exhausted observed quota at the real delivery boundary:
        // the guard must not issue a request. Restore only the test value.
        let observed = checker.quota.remaining;
        checker.quota.remaining = Some(13);
        assert!(matches!(
            checker.require_delivery_budget(),
            Err(DiscoveryError::InsufficientQuota { .. })
        ));
        assert_eq!(calls(), 3);
        checker.quota.remaining = observed;
        checker.require_delivery_budget().unwrap();
        checker.recheck_pin(&source).unwrap();
        let (verified, _) = checker.download_pin(&target, 51).unwrap();
        checker.recheck_pin(&source).unwrap();
        assert_eq!(checker.recheck_pin(&target).unwrap(), verified.notes);
        assert_eq!(calls(), 17);
        let delivery_ms = started.elapsed().as_millis();

        // Two more checks in the same connection pool, including a
        // different real repository and the newly accepted baseline.
        let started = Instant::now();
        let other = "https://github.com/ubuntu/gnome-shell-extension-appindicator"
            .parse()
            .unwrap();
        checker.discover(&other).unwrap();
        assert_eq!(calls(), 20);
        assert_eq!(
            checker.check(&target).unwrap().status,
            CheckStatus::Unchanged
        );
        assert_eq!(calls(), 23);
        assert_eq!(checker.budget, 51 - 23);
        let cdn = CDN_CALLS.load(Ordering::Relaxed);
        assert!(cdn <= 1);
        // Exercise the production fresh URL retrieval and final consent
        // recheck sequence, separately from native update measurement.
        let before = calls();
        let before_cdn = cdn;
        checker.budget = CHECK_REQUEST_BUDGET;
        let additional_ms = started.elapsed().as_millis();
        let started_install = Instant::now();
        let (repository, release) = checker.discover(&source.repository.url).unwrap();
        let asset = release
            .assets
            .iter()
            .find(|asset| asset.name == source.asset_name)
            .unwrap()
            .identity(release.id)
            .unwrap();
        let (verified, _) = checker.download_release(&repository, asset, 51).unwrap();
        let mut fresh = target.clone();
        fresh.repository = repository;
        fresh.release_tag = release.tag;
        fresh.accepted_asset = asset;
        checker
            .recheck_registered(&fresh, verified.notes.as_deref())
            .unwrap();
        assert_eq!(calls() - before, 11);
        let install_ms = started_install.elapsed().as_millis();
        let before = calls();
        let started_repeat = Instant::now();
        assert_eq!(
            checker.check(&fresh).unwrap().status,
            CheckStatus::Unchanged
        );
        assert_eq!(calls() - before, 3);
        let repeat_ms = started_repeat.elapsed().as_millis();
        let before = calls();
        let started_resume = Instant::now();
        let (verified, _) = checker.download_pin(&fresh, 51).unwrap();
        checker
            .recheck_registered(&fresh, verified.notes.as_deref())
            .unwrap();
        assert_eq!(calls() - before, 8);
        println!(
            "live install request cost: fresh_api=11 fresh_ms={install_ms} repeat_api=3 repeat_ms={repeat_ms} resume_api=8 resume_ms={} additional_cdn={}",
            started_resume.elapsed().as_millis(),
            CDN_CALLS.load(Ordering::Relaxed) - before_cdn
        );
        println!(
            "live request cost: delivery_api=17 delivery_ms={delivery_ms} \
             additional_api=6 additional_ms={} cdn={cdn}",
            additional_ms
        );
    }

    #[test]
    fn exhausted_check_budget_stops_before_network_request() {
        let mut checker = Checker::new();
        checker.quota.remaining = Some(0);
        assert!(matches!(
            checker.get("https://invalid.invalid/"),
            Err(DiscoveryError::InsufficientQuota { .. })
        ));
        assert_eq!(checker.budget, CHECK_REQUEST_BUDGET);
        checker.quota.remaining = None;
        checker.budget = 0;
        assert!(matches!(
            checker.get("https://invalid.invalid/"),
            Err(DiscoveryError::BudgetExhausted)
        ));
    }

    #[test]
    fn background_quota_reserve_and_retry_headers() {
        let mut checker = Checker::background();
        checker.quota.remaining = Some(6);
        assert!(matches!(
            checker.get("https://invalid.invalid/"),
            Err(DiscoveryError::InsufficientQuota { .. })
        ));
        assert_eq!(checker.budget, 30);

        let mut headers = ureq::http::HeaderMap::new();
        headers.insert("x-ratelimit-reset", "5000".parse().unwrap());
        headers.insert("x-ratelimit-remaining", "19".parse().unwrap());
        let mut quota = Quota::default();
        quota.observe(&headers, 200, 2000);
        assert_eq!(quota.deadline(6, 2000), None);
        assert!(matches!(
            quota.require(20, 2000),
            Err(DiscoveryError::InsufficientQuota {
                remaining: 19,
                required: 20,
                retry_at: Some(5000),
            })
        ));
        assert_eq!(quota.deadline(6, 2000), Some(5000));
        // Missing headers do not erase a known reset or replenish quota.
        quota.observe(&ureq::http::HeaderMap::new(), 200, 2001);
        assert_eq!(quota.deadline(6, 2001), Some(5000));
        assert!(quota.require(20, 5000).is_ok());
        assert_eq!(quota.remaining, None);
        assert_eq!(quota.deadline(6, 5000), None);

        headers.clear();
        headers.insert("retry-after", "4000".parse().unwrap());
        quota.observe(&headers, 429, 2000);
        assert_eq!(quota.deadline(6, 2000), Some(6000));
        assert!(matches!(
            quota.require(1, 2000),
            Err(DiscoveryError::RateLimited {
                retry_at: Some(6000)
            })
        ));
        assert!(quota.require(1, 6000).is_ok());
        quota.observe(&headers, 503, 6000);
        assert!(matches!(
            quota.require(1, 6000),
            Err(DiscoveryError::Http(503))
        ));
        assert_eq!(quota.deadline(6, 6000), Some(10000));
        assert!(quota.require(1, 10000).is_ok());
        for invalid in ["invalid", "0", "9999999999999999999"] {
            headers.insert("retry-after", invalid.parse().unwrap());
            quota.observe(&headers, 429, 10000);
            assert_eq!(quota.deadline(6, 10000), None);
        }
    }

    #[test]
    fn latest_release_absence_does_not_reclassify_other_failures() {
        assert!(matches!(
            latest_release_error(DiscoveryError::Http(404)),
            DiscoveryError::LatestReleaseUnavailable
        ));
        assert!(matches!(
            latest_release_error(DiscoveryError::Http(403)),
            DiscoveryError::Http(403)
        ));
        assert!(matches!(
            latest_release_error(DiscoveryError::RateLimited { retry_at: None }),
            DiscoveryError::RateLimited { .. }
        ));
        assert!(!DiscoveryError::LatestReleaseUnavailable.stops_batch());
        assert!(!DiscoveryError::LatestReleaseUnavailable.retryable());
    }

    #[test]
    fn network_diagnostics_do_not_include_raw_error_details() {
        for (error, expected) in [
            (ureq::Error::HostNotFound, "DNS"),
            (ureq::Error::Timeout(ureq::Timeout::Global), "timed out"),
            (
                ureq::Error::Tls("secret diagnostic"),
                "TLS connection failed",
            ),
            (ureq::Error::ConnectionFailed, "Could not connect"),
        ] {
            let message = DiscoveryError::Network(Box::new(error)).to_string();
            assert!(message.contains(expected));
            assert!(!message.contains("secret diagnostic"));
        }
    }

    #[test]
    fn rate_limit_is_distinguished_from_forbidden() {
        let mut headers = ureq::http::HeaderMap::new();
        assert!(matches!(
            api_error(403, &headers, None, 2000),
            DiscoveryError::Http(403)
        ));
        assert!(matches!(
            api_error(429, &headers, None, 2000),
            DiscoveryError::RateLimited { .. }
        ));
        headers.insert("x-ratelimit-remaining", "0".parse().unwrap());
        assert!(matches!(
            api_error(403, &headers, None, 2000),
            DiscoveryError::RateLimited { .. }
        ));
        headers.clear();
        headers.insert("retry-after", "invalid".parse().unwrap());
        assert!(matches!(
            api_error(403, &headers, None, 2000),
            DiscoveryError::Http(403)
        ));
        headers.insert("retry-after", "60".parse().unwrap());
        assert!(matches!(
            api_error(403, &headers, None, 2000),
            DiscoveryError::SecondaryThrottle { retry_at: Some(_) }
        ));
    }

    #[test]
    fn quota_recovery_text_distinguishes_primary_from_secondary_and_local_budget() {
        let primary = DiscoveryError::RateLimited {
            retry_at: Some(2_000),
        }
        .to_string();
        assert!(primary.contains("shared by IP address"));
        assert!(primary.contains("gh auth login --hostname github.com"));
        assert!(primary.contains("does not resolve secondary throttling"));
        assert!(
            DiscoveryError::Http(403)
                .to_string()
                .contains("secondary rate limit")
        );
        assert!(
            DiscoveryError::BudgetExhausted
                .to_string()
                .contains("Local request budget")
        );
    }

    #[test]
    fn primary_limit_preserves_observed_reset_only_when_currently_exhausted() {
        let mut quota = Quota::default();
        let mut headers = ureq::http::HeaderMap::new();
        headers.insert("x-ratelimit-reset", "5000".parse().unwrap());
        headers.insert("x-ratelimit-remaining", "8".parse().unwrap());
        assert_eq!(
            observe_quota(&headers, 200, Some(&mut quota), 2000),
            Some(5000)
        );

        headers.clear();
        headers.insert("x-ratelimit-remaining", "0".parse().unwrap());
        let reset = observe_quota(&headers, 403, Some(&mut quota), 2001);
        assert!(matches!(
            api_error(403, &headers, reset, 2001),
            DiscoveryError::RateLimited {
                retry_at: Some(5000)
            }
        ));
        assert!(matches!(
            api_error(429, &headers, reset, 2001),
            DiscoveryError::RateLimited {
                retry_at: Some(5000)
            }
        ));
        headers.insert("retry-after", "4000".parse().unwrap());
        assert!(matches!(
            api_error(403, &headers, reset, 2001),
            DiscoveryError::RateLimited {
                retry_at: Some(6001)
            }
        ));

        headers.clear();
        assert!(matches!(
            api_error(403, &headers, reset, 2001),
            DiscoveryError::Http(403)
        ));
        assert!(matches!(
            api_error(429, &headers, reset, 2001),
            DiscoveryError::RateLimited { retry_at: None }
        ));
        headers.insert("x-ratelimit-remaining", "0".parse().unwrap());
        headers.insert("x-ratelimit-reset", "invalid".parse().unwrap());
        assert!(matches!(
            api_error(403, &headers, reset, 2001),
            DiscoveryError::RateLimited { retry_at: None }
        ));
        headers.remove("x-ratelimit-reset");
        assert!(matches!(
            api_error(403, &headers, reset, 5000),
            DiscoveryError::RateLimited { retry_at: None }
        ));
    }

    #[test]
    fn authorization_is_explicit_and_restricted_to_exact_api_origin() {
        let url = "https://api.github.com/repos/owner/repo";
        assert!(api_authorization(url, None).unwrap().is_none());
        assert!(api_authorization(url, Some("")).unwrap().is_none());
        let header = api_authorization(url, Some("test_token_123"))
            .unwrap()
            .unwrap();
        assert_eq!(header.to_str().unwrap(), "Bearer test_token_123");
        assert!(header.is_sensitive());
        for other in [
            "https://release-assets.githubusercontent.com/path",
            "https://objects.githubusercontent.com/path",
            "https://api.github.com.evil.test/path",
            "https://api.github.com@evil.test/path",
            "https://evil@api.github.com/path",
            "https://api.github.com:443/path",
            "http://api.github.com/path",
            "http://127.0.0.1:1234/path",
            "https://extensions.gnome.org/path",
        ] {
            assert!(
                api_authorization(other, Some("test_token"))
                    .unwrap()
                    .is_none()
            );
        }
        for bad in ["token with space", "token\n", "токен"] {
            assert!(api_authorization(url, Some(bad)).is_err());
        }
        assert!(api_authorization(url, Some(&"x".repeat(4097))).is_err());
    }

    #[test]
    fn synthetic_api_credential_is_not_forwarded_on_asset_redirect() {
        let api = "https://api.github.com/repos/credential-fixture/probe/releases/assets/4";
        let credential = api_authorization(api, Some("synthetic_ci_credential"))
            .unwrap()
            .unwrap();
        for host in [
            "release-assets.githubusercontent.com",
            "objects.githubusercontent.com",
        ] {
            let cdn = format!("https://{host}/fixture");
            let steps = vec![
                ScriptedResponse {
                    url: api.into(),
                    code: 302,
                    headers: vec![("location", cdn.clone())],
                    bytes: vec![],
                },
                ScriptedResponse {
                    url: cdn,
                    code: 200,
                    headers: vec![],
                    bytes: b"zip".to_vec(),
                },
            ];
            let queue = std::sync::Arc::new(std::sync::Mutex::new(steps.into()));
            let agent = ureq::Agent::config_builder()
                .https_only(true)
                .max_redirects(0)
                .http_status_as_error(false)
                .middleware(ScriptedApi(queue.clone()))
                .build()
                .new_agent();
            assert_eq!(
                download_with_authorization(&agent, api, 3, None, Some(credential.clone()))
                    .unwrap(),
                b"zip"
            );
            assert!(queue.lock().unwrap().is_empty());
        }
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
        let response =
            "HTTP/1.1 429 Too Many Requests\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
        assert!(matches!(
            mock_download(response, 3),
            Err(DiscoveryError::RateLimited { .. })
        ));
    }
}
