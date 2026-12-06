use std::num::NonZeroU64;

use extstream::source::{
    AssetChange, AssetIdentity, ExtensionUuid, RepositoryChange, RepositoryIdentity, RepositoryUrl,
    Sha256Digest,
};

fn id(value: u64) -> NonZeroU64 {
    NonZeroU64::new(value).unwrap()
}

fn url(value: &str) -> RepositoryUrl {
    value.parse().unwrap()
}

fn digest(byte: &str) -> Sha256Digest {
    format!("sha256:{}", byte.repeat(32)).parse().unwrap()
}

#[test]
fn canonical_repository_url() {
    let source = url("https://github.com/Example/Extension.Name/");
    assert_eq!(source.owner(), "example");
    assert_eq!(source.repository(), "extension.name");
    assert_eq!(source.to_string(), "https://github.com/example/extension.name");
}

#[test]
fn rejects_ambiguous_or_non_github_urls() {
    for value in [
        "http://github.com/a/b",
        "https://github.com.evil.test/a/b",
        "https://github.com@evil.test/a/b",
        "https://github.com:443/a/b",
        "https://github.com/a/b?x=1",
        "https://github.com/a/b#main",
        "https://github.com/a/b/releases",
        "https://github.com/a/b.git",
        "https://github.com/a/%2e%2e",
        "https://github.com/a/../",
        "https://github.com/a/b//",
        "https://github.com/a/b\\c",
        "https://github.com//b",
        "https://github.com/a/",
        "https://github.com/-a/b",
        "https://github.com/a/b\n",
    ] {
        assert!(value.parse::<RepositoryUrl>().is_err(), "{value:?}");
    }
}

#[test]
fn uuid_is_case_sensitive_and_path_safe() {
    let uuid: ExtensionUuid = "Example@owner.example".parse().unwrap();
    assert_eq!(uuid.as_str(), "Example@owner.example");
    assert_ne!(uuid, "example@owner.example".parse().unwrap());
    for value in [
        "",
        "no-at",
        "@owner",
        "name@",
        "a@b@c",
        "../x@y",
        "/x@y",
        "x@a/b",
        "x@a\\b",
        "x@..",
        "x@y\0",
        "x@é",
    ] {
        assert!(value.parse::<ExtensionUuid>().is_err(), "{value:?}");
    }
}

#[test]
fn repository_pin_distinguishes_rename_transfer_and_replacement() {
    let pinned = RepositoryIdentity {
        repository_id: id(1),
        owner_id: id(2),
        url: url("https://github.com/a/b"),
    };
    assert_eq!(pinned.compare(&pinned), RepositoryChange::Unchanged);

    let mut observed = pinned.clone();
    observed.url = url("https://github.com/a/c");
    assert_eq!(pinned.compare(&observed), RepositoryChange::Renamed);

    observed.owner_id = id(3);
    assert_eq!(pinned.compare(&observed), RepositoryChange::OwnershipChanged);

    observed.repository_id = id(4);
    assert_eq!(
        pinned.compare(&observed),
        RepositoryChange::DifferentRepository
    );
}

#[test]
fn digest_claim_is_validated_and_normalized() {
    let claim = digest("AB");
    assert_eq!(claim.as_bytes(), &[0xab; 32]);
    assert_eq!(claim.to_string(), format!("sha256:{}", "ab".repeat(32)));
    for value in [
        "sha256:",
        "sha512:abcd",
        "sha256:xyz",
        "sha256:éé",
        "sha256:00 ",
    ] {
        assert!(value.parse::<Sha256Digest>().is_err());
    }
    assert!(
        format!("sha256:{}", "gg".repeat(32))
            .parse::<Sha256Digest>()
            .is_err()
    );
}

#[test]
fn changed_asset_requires_review_even_with_same_release_id() {
    let pinned = AssetIdentity {
        release_id: id(1),
        asset_id: id(2),
        digest: digest("ab"),
    };
    assert_eq!(pinned.compare(&pinned), AssetChange::Unchanged);
    let mut observed = pinned;
    observed.digest = digest("cd");
    assert_eq!(pinned.compare(&observed), AssetChange::ChangedWithinRelease);

    observed = pinned;
    observed.asset_id = id(3);
    assert_eq!(pinned.compare(&observed), AssetChange::ChangedWithinRelease);

    observed.release_id = id(4);
    assert_eq!(pinned.compare(&observed), AssetChange::DifferentRelease);
}
