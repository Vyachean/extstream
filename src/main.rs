#![forbid(unsafe_code)]

use std::process::ExitCode;

use extstream::source::RepositoryUrl;

const USAGE: &str = "Usage: extstream inspect-source <https://github.com/OWNER/REPOSITORY>\n\
                    Validates the URL locally; does not contact GitHub or install anything.";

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
        [command, url] if command == "inspect-source" => {
            match url.to_str().and_then(|s| s.parse::<RepositoryUrl>().ok()) {
                Some(source) => {
                    println!("{source}");
                    ExitCode::SUCCESS
                }
                None => {
                    eprintln!("Invalid GitHub repository URL.\n{USAGE}");
                    ExitCode::from(2)
                }
            }
        }
        _ => {
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}
