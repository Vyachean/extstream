#![forbid(unsafe_code)]

use std::ffi::OsStr;
use std::io::Read;
use std::process::ExitCode;

use extstream::source::{
    AssetIdentity, ExtensionUuid, RepositoryIdentity, RepositoryUrl, Sha256Digest,
};
use extstream::{github, package};

const USAGE: &str = "\
Usage:
  extstream inspect-source <GITHUB_URL>
  extstream discover <GITHUB_URL>
  extstream verify-package <ZIP> <sha256:DIGEST> <UUID> <GNOME_MAJOR>
  extstream verify-release <GITHUB_URL> <REPO_ID> <OWNER_ID> <RELEASE_ID> <ASSET_ID> <sha256:DIGEST> <UUID> <GNOME_MAJOR>
  extstream --version

All commands are read-only. GitHub URLs must be HTTPS repository URLs.
verify-package validates a local archive; verify-release downloads the exact selected asset into memory.";

fn main() -> ExitCode {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.as_slice() {
        [arg] if arg == "--version" => {
            println!("extstream {}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        [arg] if arg == "--help" || arg == "-h" => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        [command, url] if command == "inspect-source" || command == "discover" => {
            let Some(source) = url.to_str().and_then(|s| s.parse::<RepositoryUrl>().ok()) else {
                eprintln!("Invalid GitHub repository URL.\n{USAGE}");
                return ExitCode::from(2);
            };
            if command == "inspect-source" {
                println!("{source}");
                return ExitCode::SUCCESS;
            }
            match github::discover(&source) {
                Ok((repository, release)) => {
                    println!(
                        "Source: {} (repository ID {}, owner ID {})",
                        repository.url, repository.repository_id, repository.owner_id
                    );
                    println!(
                        "Release: {:?} (ID {}, immutable: {})",
                        release.tag, release.id, release.immutable
                    );
                    if release.assets.is_empty() {
                        println!("No ZIP candidates within the supported size limit.");
                    }
                    for asset in &release.assets {
                        let verification = asset.digest.map_or_else(
                            || "no published digest".to_owned(),
                            |digest| digest.to_string(),
                        );
                        println!(
                            "  {:?} (ID {}, {} bytes, {})",
                            asset.name, asset.id, asset.size, verification
                        );
                    }
                    println!(
                        "Candidates only: archive contents and integrity have not been verified."
                    );
                    ExitCode::SUCCESS
                }
                Err(error) => {
                    eprintln!("{error}");
                    ExitCode::FAILURE
                }
            }
        }
        [
            command,
            url,
            repo,
            owner,
            release,
            asset,
            digest,
            uuid,
            major,
        ] if command == "verify-release" => {
            let params = (
                parse(url),
                parse(repo),
                parse(owner),
                parse(release),
                parse(asset),
                parse(digest),
                parse(uuid),
                parse(major),
            );
            let (
                Some(url),
                Some(repository_id),
                Some(owner_id),
                Some(release_id),
                Some(asset_id),
                Some(digest),
                Some(uuid),
                Some(major),
            ) = params
            else {
                eprintln!(
                    "Invalid repository, release, asset, digest, UUID or GNOME major.\n{USAGE}"
                );
                return ExitCode::from(2);
            };
            let repository = RepositoryIdentity {
                repository_id,
                owner_id,
                url,
            };
            let asset = AssetIdentity {
                release_id,
                asset_id,
                digest,
            };
            match github::verify_release(&repository, asset, &uuid, major) {
                Ok(info) => report_package(&info),
                Err(error) => {
                    eprintln!("{error}");
                    ExitCode::FAILURE
                }
            }
        }
        [command, path, digest, uuid, major] if command == "verify-package" => {
            let parameters = (
                digest.to_str().and_then(|s| s.parse::<Sha256Digest>().ok()),
                uuid.to_str().and_then(|s| s.parse::<ExtensionUuid>().ok()),
                major.to_str().and_then(|s| s.parse::<u32>().ok()),
            );
            let (Some(digest), Some(uuid), Some(major)) = parameters else {
                eprintln!("Invalid digest, UUID or GNOME major.");
                return ExitCode::from(2);
            };
            let mut bytes = Vec::new();
            let result = std::fs::File::open(path).and_then(|file| {
                file.take(package::MAX_ARCHIVE_BYTES + 1)
                    .read_to_end(&mut bytes)
            });
            if let Err(error) = result {
                eprintln!("Cannot read ZIP: {error}");
                return ExitCode::FAILURE;
            }
            match package::validate(&bytes, digest, &uuid, major) {
                Ok(info) => report_package(&info),
                Err(error) => {
                    eprintln!("{error}");
                    ExitCode::FAILURE
                }
            }
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn parse<T: std::str::FromStr>(value: &OsStr) -> Option<T> {
    value.to_str()?.parse().ok()
}

fn report_package(info: &package::PackageInfo) -> ExitCode {
    println!(
        "Validated package {:?} ({}, {} entries, {} expanded bytes)",
        info.name, info.uuid, info.entries, info.expanded_bytes
    );
    println!(
        "Digest matches; publisher authenticity and extension code safety are not established."
    );
    ExitCode::SUCCESS
}
