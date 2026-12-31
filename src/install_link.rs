//! Closed parser for the one Extstream install-link URI accepted by GIO.
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallLinkError;

impl fmt::Display for InstallLinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("This install link is invalid or incomplete. Reopen a canonical GitHub repository link from the Extstream install page; no source was changed.")
    }
}
impl std::error::Error for InstallLinkError {}

/// Validate raw bytes before any URI parser can normalize escapes or authority syntax.
pub fn parse(value: &str) -> Result<String, InstallLinkError> {
    let fail = || InstallLinkError;
    if value.len() > 512 || !value.is_ascii() || value.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return Err(fail());
    }
    let rest = value
        .strip_prefix("extstream://install/github/")
        .ok_or_else(fail)?;
    let (owner, repository) = rest.split_once('/').ok_or_else(fail)?;
    if repository.contains('/') || owner.is_empty() || repository.is_empty() {
        return Err(fail());
    }
    let owner_ok = owner.len() <= 39
        && owner.as_bytes()[0].is_ascii_alphanumeric()
        && owner
            .as_bytes()
            .last()
            .is_some_and(u8::is_ascii_alphanumeric)
        && owner
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        && !owner.contains("--");
    let repo_ok = repository.len() <= 100
        && repository.as_bytes()[0].is_ascii_alphanumeric()
        && repository
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && !repository.to_ascii_lowercase().ends_with(".git");
    if !owner_ok || !repo_ok || repository == "." || repository == ".." {
        return Err(fail());
    }
    Ok(format!(
        "https://github.com/{}/{}",
        owner.to_ascii_lowercase(),
        repository.to_ascii_lowercase()
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn canonical_and_rejects_hostile_raw_uri_forms() {
        let corpus: serde_json::Value =
            serde_json::from_str(include_str!("../install/repository-corpus.json")).unwrap();
        for item in corpus["valid"].as_array().unwrap() {
            let input = item["input"].as_str().unwrap();
            let expected = format!("https://github.com/{}", item["canonical"].as_str().unwrap());
            let (owner, repository) = input.split_once('/').unwrap();
            assert_eq!(
                parse(&format!("extstream://install/github/{owner}/{repository}")).unwrap(),
                expected
            );
        }
        for item in corpus["invalid"].as_array().unwrap() {
            let input = item.as_str().unwrap();
            assert!(
                parse(&format!("extstream://install/github/{input}")).is_err(),
                "{input}"
            );
        }
        let oversized = format!("extstream://install/github/owner/{}", "r".repeat(500));
        for value in [
            "",
            "extstream://install/github/a/b?x",
            "extstream://install/github/a/b#x",
            "extstream://user@install/github/a/b",
            "extstream://install:4/github/a/b",
            "extstream://install/github/a/b%2f..",
            "extstream://install/github/a//b",
            "extstream://install/github/--a/b",
            "extstream://install/github/a/repo.git",
            "extstream://install/github/K/b",
            oversized.as_str(),
        ] {
            assert!(parse(value).is_err(), "{value}");
        }
        assert!(
            InstallLinkError
                .to_string()
                .contains("no source was changed")
        );
    }
}
