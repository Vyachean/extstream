#![forbid(unsafe_code)]

use std::process::ExitCode;

use extstream::github;
use extstream::source::RepositoryUrl;

const USAGE: &str = "Usage: extstream <inspect-source|discover> <https://github.com/OWNER/REPOSITORY>\n\
                    inspect-source: validate URL locally\n\
                    discover: inspect the latest stable GitHub release; no installation";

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
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}
