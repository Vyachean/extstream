//! Opt-in measurements on disposable synthetic fixtures; not a CLI entrypoint.
#![forbid(unsafe_code)]

use std::fs;
use std::path::Path;
use std::time::Instant;

use extstream::prepare::{fingerprint_installed, prepare};
use extstream::source::{AssetIdentity, RepositoryIdentity, Sha256Digest};
use extstream::state::{InstalledIdentity, PortableConfig, Registry, Source};
use extstream::transaction::{Intent, Operation, Recovery, advance, begin};
use sha2::{Digest, Sha256};

fn source(index: usize, tag: String, digest: Sha256Digest) -> Source {
    Source {
        uuid: format!("benchmark-{index}@example.org").parse().unwrap(),
        repository: RepositoryIdentity {
            repository_id: 1.try_into().unwrap(),
            owner_id: 2.try_into().unwrap(),
            url: "https://github.com/example/benchmark".parse().unwrap(),
        },
        asset_name: "extension.zip".into(),
        release_tag: tag,
        accepted_asset: AssetIdentity {
            release_id: 1.try_into().unwrap(),
            asset_id: 1.try_into().unwrap(),
            digest,
        },
        installed: None,
        previous: None,
    }
}

fn elapsed(label: &str, start: Instant) {
    println!("{label}_ms={:.3}", start.elapsed().as_secs_f64() * 1000.0);
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    assert!(!nix::unistd::geteuid().is_root());
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    let [mode, directory] = args.as_slice() else {
        return Err("Expected MODE FIXTURE_DIRECTORY".into());
    };
    let root = Path::new(directory);
    let archive = root.join("fixture.zip");
    let workspace = root.join("work/staging");
    let candidate = workspace.join("candidate");
    let destination = root.join("extensions/benchmark-0@example.org");
    let previous = root.join("work/previous");
    let registry = Registry::new(root.join("state"))?;
    let uuid = "benchmark-0@example.org".parse()?;
    let start = Instant::now();
    match mode.to_str() {
        Some("validate") => {
            let bytes = fs::read(archive)?;
            let digest = Sha256Digest::from_bytes(Sha256::digest(&bytes).into());
            let info = extstream::package::validate(&bytes, digest, &uuid, 51)?;
            println!(
                "entries={} expanded_bytes={}",
                info.entries, info.expanded_bytes
            );
        }
        Some("prepare") => {
            let bytes = fs::read(archive)?;
            let digest = Sha256Digest::from_bytes(Sha256::digest(&bytes).into());
            let result = prepare(
                &bytes,
                digest,
                &uuid,
                51,
                &workspace,
                destination.parent().unwrap(),
            )?;
            assert_eq!(result.candidate, candidate);
        }
        Some("fingerprint") => {
            std::hint::black_box(fingerprint_installed(&candidate)?);
        }
        Some("transaction") => {
            // Synthetic installed tree differs from the candidate. Use only
            // the isolated registry API; no real GNOME or upstream access.
            let bytes = fs::read(archive)?;
            let digest = Sha256Digest::from_bytes(Sha256::digest(&bytes).into());
            drop(bytes);
            let mut before = source(0, "v1".into(), digest);
            registry.add(before.clone())?;
            let installed = InstalledIdentity {
                path: destination.clone(),
                fingerprint: Sha256Digest::from_bytes(fingerprint_installed(&destination)?),
                asset: None,
            };
            registry.adopt(&before, installed.clone())?;
            before.installed = Some(installed);
            let mut after = before.clone();
            after.previous = before.installed.clone();
            after.release_tag = "v2".into();
            after.accepted_asset.release_id = 2.try_into().unwrap();
            after.accepted_asset.asset_id = 2.try_into().unwrap();
            after.installed = Some(InstalledIdentity {
                path: destination,
                fingerprint: Sha256Digest::from_bytes(fingerprint_installed(&candidate)?),
                asset: Some(after.accepted_asset),
            });
            let intent = Intent {
                operation: Operation::Replace,
                before,
                after,
                candidate,
                previous,
            };
            let guard = registry.transaction()?;
            let transaction_start = Instant::now();
            let steps = [
                Recovery::NotApplied,
                Recovery::CommitRegistry,
                Recovery::RotateBackup,
                Recovery::Finish,
            ];
            begin(&guard, &intent)?;
            for expected in steps {
                assert_eq!(advance(&guard, true)?, expected);
            }
            assert!(guard.pending()?.is_none());
            assert_eq!(registry.list()?, vec![intent.after]);
            elapsed("transaction", transaction_start);
        }
        Some("registry-small" | "registry-large") => {
            let large = mode == "registry-large";
            let count = if large { 256 } else { 4 };
            let tag = if large {
                format!("v1-{}", "x".repeat(460))
            } else {
                "v1".into()
            };
            let sources: Vec<_> = (0..count)
                .map(|index| source(index, tag.clone(), Sha256Digest::from_bytes([0; 32])))
                .collect();
            let write_start = Instant::now();
            registry.import_verified(&[], &sources)?;
            elapsed("registry_write", write_start);
            let read_start = Instant::now();
            for _ in 0..10 {
                let current = registry.list()?;
                assert_eq!(current.len(), count);
                std::hint::black_box(PortableConfig::from_sources(&current).encode()?);
            }
            elapsed("registry_read_export_10", read_start);
            println!(
                "sources={count} registry_bytes={}",
                fs::metadata(root.join("state/state.json"))?.len()
            );
        }
        _ => return Err("Unknown measurement mode".into()),
    }
    elapsed("operation", start);
    Ok(())
}
