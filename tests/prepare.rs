use std::fs::{self, DirBuilder, Permissions};
use std::io::{Cursor, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use extstream::prepare::{
    fingerprint_candidate, fingerprint_delivery, fingerprint_installed, prepare,
};
use extstream::source::{ExtensionUuid, Sha256Digest};
use sha2::{Digest, Sha256};
use zip::{ZipWriter, write::SimpleFileOptions};

const META: &str =
    r#"{"uuid":"test@example.org","name":"Test","description":"Test","shell-version":["51"]}"#;
const XML: &str = r#"<schemalist><schema id="org.example.test" path="/org/example/test/"><key name="enabled" type="b"><default>true</default></key></schema></schemalist>"#;

struct Temp(PathBuf);

impl Temp {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        loop {
            let path = std::env::temp_dir().join(format!(
                "extstream-prepare-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            match DirBuilder::new().mode(0o700).create(&path) {
                Ok(()) => return Self(path),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("{error}"),
            }
        }
    }

    fn destination(&self) -> PathBuf {
        let path = self.0.join("extensions");
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        path
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn bundle(extra: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in [
        ("metadata.json", META.as_bytes()),
        ("extension.js", b"x".as_slice()),
    ]
    .into_iter()
    .chain(extra.iter().copied())
    {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn digest(bytes: &[u8]) -> Sha256Digest {
    let hex: String = Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("sha256:{hex}").parse().unwrap()
}

fn uuid() -> ExtensionUuid {
    "test@example.org".parse().unwrap()
}

#[test]
fn prepares_without_touching_destination_and_detects_changes() {
    let temp = Temp::new();
    let destination = temp.destination();
    let bytes = bundle(&[("assets/data", b"resource")]);
    let first = prepare(
        &bytes,
        digest(&bytes),
        &uuid(),
        51,
        &temp.0.join("first"),
        &destination,
    )
    .unwrap();
    let second = prepare(
        &bytes,
        digest(&bytes),
        &uuid(),
        51,
        &temp.0.join("second"),
        &destination,
    )
    .unwrap();
    assert_eq!(first.fingerprint, second.fingerprint);
    assert_eq!(
        first.fingerprint,
        fingerprint_installed(&first.candidate).unwrap()
    );
    assert_eq!(
        first.fingerprint,
        fingerprint_candidate(&first.candidate).unwrap()
    );
    fs::write(first.candidate.join("assets/data"), b"modified").unwrap();
    assert_ne!(
        first.fingerprint,
        fingerprint_candidate(&first.candidate).unwrap()
    );
    fs::write(first.candidate.join("assets/data"), b"resource").unwrap();
    assert_eq!(
        first.fingerprint,
        fingerprint_installed(&first.candidate).unwrap()
    );
    fs::set_permissions(
        first.candidate.join("assets/data"),
        Permissions::from_mode(0o644),
    )
    .unwrap();
    assert!(fingerprint_candidate(&first.candidate).is_err());
    assert_ne!(
        first.fingerprint,
        fingerprint_installed(&first.candidate).unwrap()
    );
    fs::set_permissions(
        first.candidate.join("assets/data"),
        Permissions::from_mode(0o666),
    )
    .unwrap();
    assert!(fingerprint_installed(&first.candidate).is_err());
    symlink(&destination, second.candidate.join("link")).unwrap();
    assert!(fingerprint_candidate(&second.candidate).is_err());
    assert_eq!(fs::read_dir(destination).unwrap().count(), 0);
}

#[test]
fn native_delivery_accepts_only_safe_directory_mode_changes() {
    let temp = Temp::new();
    let destination = temp.destination();
    let bytes = bundle(&[("assets/data", b"resource")]);
    let candidate = prepare(
        &bytes,
        digest(&bytes),
        &uuid(),
        51,
        &temp.0.join("delivery"),
        &destination,
    )
    .unwrap();
    let tree = candidate.candidate;
    let exact = fingerprint_installed(&tree).unwrap();
    let delivered = fingerprint_delivery(&tree).unwrap();
    assert_ne!(exact, delivered);
    fs::set_permissions(&tree, Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(tree.join("assets"), Permissions::from_mode(0o755)).unwrap();
    assert_ne!(fingerprint_installed(&tree).unwrap(), exact);
    assert_eq!(fingerprint_delivery(&tree).unwrap(), delivered);
    fs::set_permissions(tree.join("assets"), Permissions::from_mode(0o777)).unwrap();
    assert!(fingerprint_delivery(&tree).is_err());
    fs::set_permissions(tree.join("assets"), Permissions::from_mode(0o755)).unwrap();
    let data = tree.join("assets/data");
    fs::set_permissions(&data, Permissions::from_mode(0o644)).unwrap();
    assert_ne!(fingerprint_delivery(&tree).unwrap(), delivered);
    fs::set_permissions(&data, Permissions::from_mode(0o600)).unwrap();
    fs::write(&data, b"changed!").unwrap();
    assert_ne!(fingerprint_delivery(&tree).unwrap(), delivered);
    fs::write(&data, b"resource").unwrap();
    assert_eq!(fingerprint_delivery(&tree).unwrap(), delivered);
    fs::remove_file(&data).unwrap();
    assert_ne!(fingerprint_delivery(&tree).unwrap(), delivered);
    symlink(&destination, &data).unwrap();
    assert!(fingerprint_delivery(&tree).is_err());
}

// Seed an actual historical verified package for the graphical delivery
// regression. Only this disposable CI fixture writes the historical record;
// production mode checks and package delivery still run via the normal CLI.
#[test]
#[ignore = "registered GNOME live delivery fixture only"]
fn host_seed_historical_delivery() {
    use extstream::source::AssetIdentity;
    use extstream::state::{InstalledIdentity, Registry};
    use extstream::{github, gnome};

    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    assert_eq!(home, PathBuf::from("/home/extstream-ci"));
    assert_eq!(gnome::graphical_major().unwrap(), 51);
    let registry = Registry::open_default().unwrap();
    let sources = registry.list().unwrap();
    assert_eq!(sources.len(), 1);
    let mut historical = sources[0].clone();
    assert_eq!(
        historical.uuid.as_str(),
        "transcode-appsearch@vyachean.github.io"
    );
    assert_eq!(historical.repository.repository_id.get(), 1238782084);
    assert_eq!(historical.repository.owner_id.get(), 66068072);
    assert_eq!(
        historical.asset_name,
        "transcode-appsearch.shell-extension.zip"
    );
    historical.release_tag = "v0.1.0".into();
    historical.accepted_asset = AssetIdentity {
        release_id: 470984917.try_into().unwrap(),
        asset_id: 839934070.try_into().unwrap(),
        digest: "sha256:ab8bbb50e2e256ee96773eb594c6c88f577b22cc08ea99ab2f3e882c5f89cf19"
            .parse()
            .unwrap(),
    };
    assert_ne!(historical.accepted_asset, sources[0].accepted_asset);
    let layout = gnome::ExtensionPaths::resolve(&historical.uuid)
        .unwrap()
        .installation_layout(&historical.uuid)
        .unwrap();
    assert!(
        gnome::running_extension(&historical.uuid)
            .unwrap()
            .is_none()
    );
    let (_, bytes) = github::download_registered(&historical, 51).unwrap();
    let package = prepare(
        &bytes,
        historical.accepted_asset.digest,
        &historical.uuid,
        51,
        &home.join("native-history-seed"),
        layout.destination.parent().unwrap(),
    )
    .unwrap();
    let state_file =
        PathBuf::from(std::env::var_os("XDG_STATE_HOME").unwrap()).join("extstream/state.json");
    fs::copy(&state_file, home.join("native-original-registry.json")).unwrap();
    fs::rename(&layout.destination, home.join("native-latest-saved")).unwrap();
    fs::rename(&package.candidate, &layout.destination).unwrap();
    historical.installed = Some(InstalledIdentity {
        path: layout.destination.clone(),
        fingerprint: Sha256Digest::from_bytes(fingerprint_installed(&layout.destination).unwrap()),
        asset: Some(historical.accepted_asset),
    });
    historical.previous = None;
    let data = serde_json::to_vec_pretty(&serde_json::json!({
        "version": 1, "sources": [historical]
    }))
    .unwrap();
    fs::write(&state_file, &data).unwrap();
    fs::write(home.join("native-historical-registry.json"), data).unwrap();
    assert_eq!(registry.list().unwrap()[0].release_tag, "v0.1.0");
    println!("Verified historical package seeded without activating downloaded code");
}

#[test]
#[ignore = "registered GNOME native pending delivery fixture only"]
fn host_native_delivery_fingerprint() {
    use extstream::delivery::{self, DeliveryStatus};
    use extstream::gnome;
    use extstream::source::{AssetIdentity, RepositoryIdentity};
    use extstream::state::{InstalledIdentity, PendingDelivery, Registry, Source};

    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    assert_eq!(home, PathBuf::from("/home/extstream-ci"));
    let uuid: ExtensionUuid = "extstream-test@example.org".parse().unwrap();
    let paths = gnome::ExtensionPaths::resolve(&uuid).unwrap();
    let registry = Registry::open_default_write().unwrap();
    let record_file = home.join("native-delivery-fingerprint.txt");
    match std::env::var("EXTSTREAM_NATIVE_DELIVERY_PHASE")
        .unwrap()
        .as_str()
    {
        "before" => {
            let layout = paths.installation_layout(&uuid).unwrap();
            let old = Sha256Digest::from_bytes(fingerprint_installed(&layout.destination).unwrap());
            let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
            let metadata = format!(
                r#"{{"uuid":"{uuid}","name":"CI sentinel","description":"Local fixture","shell-version":["51"],"version":2}}"#
            );
            for (name, bytes) in [
                ("metadata.json", metadata.into_bytes()),
                (
                    "extension.js",
                    fs::read(layout.destination.join("extension.js")).unwrap(),
                ),
                (
                    "prefs.js",
                    fs::read(layout.destination.join("prefs.js")).unwrap(),
                ),
                ("native-update-marker", b"prepared version 2\n".to_vec()),
                ("assets/data", b"native nested asset\n".to_vec()),
            ] {
                zip.start_file(name, SimpleFileOptions::default()).unwrap();
                zip.write_all(&bytes).unwrap();
            }
            zip.add_directory("assets/empty/", SimpleFileOptions::default())
                .unwrap();
            zip.start_file(
                "assets/executable",
                SimpleFileOptions::default().unix_permissions(0o755),
            )
            .unwrap();
            zip.write_all(b"#!/bin/sh\n").unwrap();
            let bytes = zip.finish().unwrap().into_inner();
            let source = Source {
                uuid: uuid.clone(),
                repository: RepositoryIdentity {
                    repository_id: 1.try_into().unwrap(),
                    owner_id: 2.try_into().unwrap(),
                    url: "https://github.com/test/fixture".parse().unwrap(),
                },
                asset_name: "fixture.zip".into(),
                release_tag: "v1".into(),
                accepted_asset: AssetIdentity {
                    release_id: 1.try_into().unwrap(),
                    asset_id: 1.try_into().unwrap(),
                    digest: Sha256Digest::from_bytes([0; 32]),
                },
                installed: None,
                previous: None,
            };
            registry
                .register_adopted(
                    source,
                    InstalledIdentity {
                        path: layout.destination.clone(),
                        fingerprint: old,
                        asset: None,
                    },
                )
                .unwrap();
            let mut source = registry.list().unwrap().pop().unwrap();
            assert!(registry.set_automatic_updates(&source, true).is_err());
            // Emulate an older development registry which allowed this
            // permission. Abandonment must still revoke it without deleting
            // or changing the original installed tree.
            let state_file = PathBuf::from(std::env::var_os("XDG_STATE_HOME").unwrap())
                .join("extstream/state.json");
            fs::write(
                &state_file,
                serde_json::to_vec(&serde_json::json!({
                    "version": 1, "sources": [&source], "automatic": [&uuid]
                }))
                .unwrap(),
            )
            .unwrap();
            assert!(registry.automatic_updates(&uuid).unwrap());
            let mut target = source.clone();
            target.release_tag = "v2".into();
            target.accepted_asset = AssetIdentity {
                release_id: 2.try_into().unwrap(),
                asset_id: 2.try_into().unwrap(),
                digest: digest(&bytes),
            };
            let background = registry.background().unwrap();
            let guard = registry.transaction().unwrap();
            layout.allocate(&uuid).unwrap();
            let pending = layout.allocate_pending(&uuid).unwrap();
            let package = prepare(
                &bytes,
                digest(&bytes),
                &uuid,
                51,
                &layout.staging(&uuid),
                pending.parent().unwrap(),
            )
            .unwrap();
            // Model a retained legacy backup whose bytes match v2 but
            // whose safe directory modes differ from the prepared tree.
            // Shell's actual modes are observed, not assumed to be 0755.
            let backup = layout.previous(&uuid);
            assert!(
                std::process::Command::new("/usr/bin/cp")
                    .arg("-a")
                    .arg(&package.candidate)
                    .arg(&backup)
                    .status()
                    .unwrap()
                    .success()
            );
            assert!(
                std::process::Command::new("/usr/bin/find")
                    .arg(&backup)
                    .args(["-type", "d", "-exec", "/usr/bin/chmod", "0755", "{}", "+"])
                    .status()
                    .unwrap()
                    .success()
            );
            let backup_hash = Sha256Digest::from_bytes(fingerprint_installed(&backup).unwrap());
            assert_ne!(backup_hash, Sha256Digest::from_bytes(package.fingerprint));
            assert_ne!(backup_hash, old);
            source.previous = Some(InstalledIdentity {
                path: layout.destination.clone(),
                fingerprint: backup_hash,
                asset: Some(target.accepted_asset),
            });
            target.previous = source.previous.clone();
            // Disposable test state only; no production raw state writes.
            fs::write(
                &state_file,
                serde_json::to_vec(&serde_json::json!({
                    "version": 1, "sources": [&source], "automatic": [&uuid]
                }))
                .unwrap(),
            )
            .unwrap();
            let record = PendingDelivery {
                before: source.clone(),
                target,
                candidate: Sha256Digest::from_bytes(package.fingerprint),
                delivered: Sha256Digest::from_bytes(
                    fingerprint_delivery(&package.candidate).unwrap(),
                ),
            };
            assert_eq!(
                delivery::status(&layout, &record).unwrap(),
                DeliveryStatus::Prepared
            );
            // Competing pending directory must not be overwritten.
            fs::create_dir(&pending).unwrap();
            fs::write(pending.join("external"), b"preserve").unwrap();
            assert!(delivery::publish(&guard, &layout, &record).is_err());
            assert_eq!(fs::read(pending.join("external")).unwrap(), b"preserve");
            assert!(registry.pending_delivery(&uuid).unwrap().is_none());
            fs::remove_file(pending.join("external")).unwrap();
            fs::remove_dir(&pending).unwrap();
            delivery::publish(&guard, &layout, &record).unwrap();
            // Simulate a stale action from a formerly verified baseline;
            // keep the original fixture's adopted files and legacy permission.
            // Refused abandonment must not alter even stale saved history.
            let mut history = extstream::background::BackgroundState::default();
            let mut verified_source = source.clone();
            verified_source.installed.as_mut().unwrap().asset = Some(source.accepted_asset);
            let sources = [verified_source.clone()];
            let batch = extstream::background::check_batch(&sources, None, |_| {
                Ok(extstream::github::CheckResult {
                    status: extstream::github::CheckStatus::NewerTag,
                    latest_tag: Some(record.target.release_tag.clone()),
                    candidate_asset: Some(record.target.accepted_asset),
                })
            });
            let notices = history.observe(&sources, &batch).unwrap();
            let action = history
                .prepare_action(&verified_source, &notices[0])
                .unwrap();
            history.acknowledge(&notices);
            background.save(&history).unwrap();
            assert!(!delivery::can_abandon(&layout, &record).unwrap());
            assert!(delivery::abandon(&guard, &background, &layout, &record).is_err());
            assert_eq!(background.load().unwrap(), history);
            let staged = layout.staging(&uuid).join("candidate");
            fs::rename(&pending, &staged).unwrap();
            assert!(delivery::can_abandon(&layout, &record).unwrap());
            delivery::abandon(&guard, &background, &layout, &record).unwrap();
            assert!(background.load().unwrap().action(action.token).is_none());
            assert!(registry.pending_delivery(&uuid).unwrap().is_none());
            assert!(!registry.automatic_updates(&uuid).unwrap());
            assert_eq!(registry.list().unwrap(), vec![source.clone()]);
            assert_eq!(
                Sha256Digest::from_bytes(fingerprint_installed(&staged).unwrap()),
                record.candidate
            );
            delivery::publish(&guard, &layout, &record).unwrap();

            // Model observable failed-ingestion states on the disposable
            // GNOME host. Keep complete trees outside all scan roots and
            // restore them before letting the real Shell ingest version 2.
            let saved_old = home.join("native-failure-old");
            let saved_pending = home.join("native-failure-pending");
            let assert_conflict = || {
                assert_eq!(
                    delivery::status(&layout, &record).unwrap(),
                    DeliveryStatus::Conflict
                );
                assert_eq!(
                    delivery::reconcile(&guard, &layout, &record).unwrap(),
                    DeliveryStatus::Conflict
                );
                assert_eq!(
                    registry.pending_delivery(&uuid).unwrap(),
                    Some(record.clone())
                );
                assert_eq!(registry.list().unwrap(), vec![source.clone()]);
            };
            fs::rename(&pending, &saved_pending).unwrap();
            // Queue disappears without applying; the exact old tree
            // remains. This is the only missing-queue case that can be
            // explicitly abandoned (in an authorized offline session).
            assert_conflict();
            assert!(delivery::can_abandon(&layout, &record).unwrap());

            fs::rename(&layout.destination, &saved_old).unwrap();
            // GNOME may have deleted the old tree before failing to move
            // the candidate. Neither absent nor partial trees are applied.
            assert_conflict();
            assert!(!delivery::can_abandon(&layout, &record).unwrap());
            assert!(delivery::abandon(&guard, &background, &layout, &record).is_err());
            assert!(!layout.destination.exists());
            assert!(!pending.exists());

            fs::create_dir(&layout.destination).unwrap();
            fs::copy(
                saved_pending.join("metadata.json"),
                layout.destination.join("metadata.json"),
            )
            .unwrap();
            fs::copy(
                saved_pending.join("native-update-marker"),
                layout.destination.join("native-update-marker"),
            )
            .unwrap();
            let partial =
                Sha256Digest::from_bytes(fingerprint_installed(&layout.destination).unwrap());
            assert_conflict();
            assert!(!delivery::can_abandon(&layout, &record).unwrap());
            assert!(delivery::abandon(&guard, &background, &layout, &record).is_err());
            assert_eq!(
                Sha256Digest::from_bytes(fingerprint_installed(&layout.destination).unwrap()),
                partial
            );

            // Also simulate partial transfer with files still in the queue.
            fs::create_dir(&pending).unwrap();
            fs::copy(
                saved_pending.join("extension.js"),
                pending.join("extension.js"),
            )
            .unwrap();
            let remainder = Sha256Digest::from_bytes(fingerprint_installed(&pending).unwrap());
            assert_conflict();
            assert!(delivery::abandon(&guard, &background, &layout, &record).is_err());
            assert_eq!(
                Sha256Digest::from_bytes(fingerprint_installed(&pending).unwrap()),
                remainder
            );
            assert_eq!(
                Sha256Digest::from_bytes(fingerprint_installed(&layout.destination).unwrap()),
                partial
            );

            // Remove only the fixture-created partial copies, not any
            // original or approved candidate bytes.
            fs::remove_dir_all(&layout.destination).unwrap();
            fs::remove_dir_all(&pending).unwrap();
            fs::rename(&saved_old, &layout.destination).unwrap();
            fs::rename(&saved_pending, &pending).unwrap();
            println!("Missing and partial ingestion refused; original identities preserved");
            assert_eq!(
                delivery::reconcile(&guard, &layout, &record).unwrap(),
                DeliveryStatus::Pending
            );
            assert_eq!(registry.list().unwrap(), vec![source]);
            assert_eq!(
                registry.pending_delivery(&uuid).unwrap(),
                Some(record.clone())
            );
            assert_eq!(
                Sha256Digest::from_bytes(fingerprint_installed(&layout.destination).unwrap()),
                old
            );
            fs::write(
                record_file,
                format!("{}\n{}\n", record.candidate, record.delivered),
            )
            .unwrap();
            println!("Native package published without touching installed files");
        }
        phase @ ("after" | "again") => {
            let layout = paths.bookkeeping_layout(&uuid).unwrap();
            let record = registry.pending_delivery(&uuid).unwrap().unwrap();
            let expected_tag = if phase == "after" { "v2" } else { "v3" };
            assert_eq!(record.target.release_tag, expected_tag);
            let exact =
                Sha256Digest::from_bytes(fingerprint_installed(&layout.destination).unwrap());
            let delivered =
                Sha256Digest::from_bytes(fingerprint_delivery(&layout.destination).unwrap());
            assert_ne!(exact, record.candidate);
            assert_eq!(delivered, record.delivered);
            let guard = registry.transaction().unwrap();
            let (status, captured) =
                delivery::reconcile_and_capture(&registry, &guard, &layout, &record).unwrap();
            assert_eq!(status, DeliveryStatus::Applied);
            let installed = captured.expect("Applied reconciliation captures its source");
            assert!(registry.pending_delivery(&uuid).unwrap().is_none());
            assert_eq!(installed.release_tag, expected_tag);
            let identity = installed.installed.as_ref().unwrap();
            assert_eq!(identity.fingerprint, exact);
            assert_eq!(identity.asset, Some(record.target.accepted_asset));
            assert_eq!(installed.previous, record.before.previous);
            let backup = layout.previous(&uuid);
            let backup_hash = Sha256Digest::from_bytes(fingerprint_installed(&backup).unwrap());
            assert_eq!(
                installed.previous.as_ref().unwrap().fingerprint,
                backup_hash
            );
            assert!(installed.has_verified_baseline());
            assert!(!registry.automatic_updates(&uuid).unwrap());
            drop(guard);
            assert!(registry.remove(&uuid).is_err());
            if phase == "after" {
                assert_eq!(
                    Sha256Digest::from_bytes(fingerprint_delivery(&backup).unwrap()),
                    delivered
                );
                // Publish another complete synthetic package using the actual
                // reconciled v2 source and fingerprint, not a reset registry.
                let layout = paths.installation_layout(&uuid).unwrap();
                let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
                let metadata = format!(
                    r#"{{"uuid":"{uuid}","name":"CI sentinel","description":"Local fixture","shell-version":["51"],"version":3}}"#
                );
                for (name, bytes) in [
                    ("metadata.json", metadata.into_bytes()),
                    (
                        "extension.js",
                        fs::read(layout.destination.join("extension.js")).unwrap(),
                    ),
                    (
                        "prefs.js",
                        fs::read(layout.destination.join("prefs.js")).unwrap(),
                    ),
                    ("native-update-marker", b"prepared version 3\n".to_vec()),
                    ("assets/data", b"native nested asset v3\n".to_vec()),
                ] {
                    zip.start_file(name, SimpleFileOptions::default()).unwrap();
                    zip.write_all(&bytes).unwrap();
                }
                let bytes = zip.finish().unwrap().into_inner();
                let mut target = installed.clone();
                target.release_tag = "v3".into();
                target.accepted_asset = AssetIdentity {
                    release_id: 3.try_into().unwrap(),
                    asset_id: 3.try_into().unwrap(),
                    digest: digest(&bytes),
                };
                let guard = registry.transaction().unwrap();
                layout.allocate(&uuid).unwrap();
                let pending = layout.allocate_pending(&uuid).unwrap();
                let package = prepare(
                    &bytes,
                    digest(&bytes),
                    &uuid,
                    51,
                    &layout.staging(&uuid),
                    pending.parent().unwrap(),
                )
                .unwrap();
                let second = PendingDelivery {
                    before: installed.clone(),
                    target,
                    candidate: Sha256Digest::from_bytes(package.fingerprint),
                    delivered: Sha256Digest::from_bytes(
                        fingerprint_delivery(&package.candidate).unwrap(),
                    ),
                };
                delivery::publish(&guard, &layout, &second).unwrap();
                assert_eq!(
                    delivery::reconcile(&guard, &layout, &second).unwrap(),
                    DeliveryStatus::Pending
                );
                assert_eq!(registry.list().unwrap(), vec![installed]);
                assert_eq!(registry.pending_delivery(&uuid).unwrap(), Some(second));
                assert_eq!(
                    Sha256Digest::from_bytes(fingerprint_installed(&layout.destination).unwrap()),
                    exact
                );
                assert_eq!(
                    Sha256Digest::from_bytes(fingerprint_installed(&backup).unwrap()),
                    backup_hash
                );
                println!("Second native package published from reconciled v2 baseline");
            } else {
                fs::rename(&backup, home.join("native-legacy-backup-preserved")).unwrap();
                registry.remove_after_backup_moved(&uuid).unwrap();
                println!("Two successive native ingestions preserved the legacy backup identity");
            }
            println!("Native delivery verified despite recreated directory modes");
        }
        phase => panic!("Unexpected native delivery fixture phase {phase}"),
    }
}

const RESTRICTION_PENDING_UUID: &str = "extstream-restriction-pending@example.org";
const RESTRICTION_PREVIOUS_UUID: &str = "extstream-restriction-previous@example.org";
const RESTRICTION_REGISTERED_UUID: &str = "extstream-restriction-registered@example.org";
const RESTRICTION_CONFLICT_UUID: &str = "extstream-restriction-conflict@example.org";

// Harmless synthetic package for the packaged restriction fixture. Its code is an empty class and
// the fixture never enables it; only metadata and one data file differ between versions.
fn restriction_package(uuid: &ExtensionUuid, version: u32) -> Vec<u8> {
    let metadata = format!(
        r#"{{"uuid":"{uuid}","name":"CI restriction fixture","description":"Local fixture, never enabled","shell-version":["51"],"version":{version}}}"#
    );
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in [
        ("metadata.json", metadata.into_bytes()),
        (
            "extension.js",
            b"export default class RestrictionFixture {}\n".to_vec(),
        ),
        (
            "prefs.js",
            b"export default class RestrictionFixturePrefs {}\n".to_vec(),
        ),
        (
            "assets/data",
            format!("restriction fixture {version}\n").into_bytes(),
        ),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(&bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

// Prepare through the production path and move the verified candidate to the fixed target.
fn restriction_place(
    uuid: &ExtensionUuid,
    bytes: &[u8],
    workspace: PathBuf,
    target: &std::path::Path,
) -> Sha256Digest {
    use extstream::prepare::fingerprint_installed;
    assert!(!target.exists());
    let package = prepare(
        bytes,
        digest(bytes),
        uuid,
        51,
        &workspace,
        target.parent().unwrap(),
    )
    .unwrap();
    fs::rename(&package.candidate, target).unwrap();
    Sha256Digest::from_bytes(fingerprint_installed(target).unwrap())
}

fn restriction_source(
    uuid: &ExtensionUuid,
    repository_id: u64,
    release_tag: &str,
    accepted_asset: extstream::source::AssetIdentity,
    installed: Option<extstream::state::InstalledIdentity>,
    previous: Option<extstream::state::InstalledIdentity>,
) -> extstream::state::Source {
    use extstream::source::RepositoryIdentity;
    use extstream::state::Source;
    let owner = uuid.as_str().split('@').next().unwrap();
    Source {
        uuid: uuid.clone(),
        repository: RepositoryIdentity {
            repository_id: repository_id.try_into().unwrap(),
            owner_id: (repository_id + 1).try_into().unwrap(),
            url: format!("https://github.com/test/{owner}").parse().unwrap(),
        },
        asset_name: format!("{uuid}.shell-extension.zip"),
        release_tag: release_tag.into(),
        accepted_asset,
        installed,
        previous,
    }
}

// Replace one registry record atomically in its own directory, as production writers do. The caller
// holds the registry lock. The temporary file is created in the same directory, synced, renamed over
// the record and the directory is synced, so a concurrent reader sees either the old or the new record.
fn replace_registry_record(path: &std::path::Path, bytes: &[u8]) {
    use std::os::unix::fs::OpenOptionsExt;
    let directory = path.parent().unwrap();
    let temp = directory.join("state.json.tmp");
    if temp.exists() {
        fs::remove_file(&temp).unwrap();
    }
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&temp)
        .unwrap();
    file.write_all(bytes).unwrap();
    file.write_all(b"\n").unwrap();
    file.sync_all().unwrap();
    drop(file);
    fs::rename(&temp, path).unwrap();
    fs::File::open(directory).unwrap().sync_all().unwrap();
}

// Read-only check run at every D1b checkpoint: the installed trees and the real previous backup must
// still fingerprint exactly to the identities recorded in the seed manifest (which mirror the registry).
#[test]
#[ignore = "disposable packaged GNOME restriction fixture only"]
fn host_packaged_restriction_check() {
    use extstream::gnome;
    use extstream::state::Source;

    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    assert_eq!(home, PathBuf::from("/home/extstream-ci"));
    let manifest: serde_json::Value = serde_json::from_slice(
        &fs::read(home.join("packaged-restrictions-manifest.json")).unwrap(),
    )
    .unwrap();
    assert_eq!(manifest["format"], "extstream-packaged-restriction-seed");
    assert_eq!(manifest["version"], 1);
    let pending: Source = serde_json::from_value(manifest["sources"]["pending"].clone()).unwrap();
    let previous: Source = serde_json::from_value(manifest["sources"]["previous"].clone()).unwrap();
    let conflict: Source = serde_json::from_value(manifest["sources"]["conflict"].clone()).unwrap();

    let pending_installed = pending.installed.as_ref().unwrap();
    // Read-only inspection after the pending candidate is published: the clear-gate layout refuses
    // official pending, so use the bookkeeping layout (same canonical paths, no clear requirement).
    let pending_layout = gnome::ExtensionPaths::resolve(&pending.uuid)
        .unwrap()
        .bookkeeping_layout(&pending.uuid)
        .unwrap();
    assert_eq!(pending_installed.path, pending_layout.destination);
    assert_eq!(
        Sha256Digest::from_bytes(fingerprint_installed(&pending_installed.path).unwrap()),
        pending_installed.fingerprint
    );

    let previous_installed = previous.installed.as_ref().unwrap();
    let previous_layout = gnome::ExtensionPaths::resolve(&previous.uuid)
        .unwrap()
        .bookkeeping_layout(&previous.uuid)
        .unwrap();
    assert_eq!(previous_installed.path, previous_layout.destination);
    assert_eq!(
        Sha256Digest::from_bytes(fingerprint_installed(&previous_installed.path).unwrap()),
        previous_installed.fingerprint
    );

    // The real previous backup is the managed workspace's `previous` tree; it must exist as a directory
    // and fingerprint exactly to the seeded previous identity.
    let backup = previous.previous.as_ref().unwrap();
    let backup_path = previous_layout.previous(&previous.uuid);
    assert!(fs::symlink_metadata(&backup_path).unwrap().is_dir());
    assert_eq!(
        Sha256Digest::from_bytes(fingerprint_installed(&backup_path).unwrap()),
        backup.fingerprint
    );

    let conflict_identity = conflict.installed.as_ref().unwrap();
    let conflict_layout = gnome::ExtensionPaths::resolve(&conflict.uuid)
        .unwrap()
        .bookkeeping_layout(&conflict.uuid)
        .unwrap();
    assert_eq!(conflict_identity.path, conflict_layout.destination);
    assert_ne!(
        Sha256Digest::from_bytes(fingerprint_installed(&conflict_identity.path).unwrap()),
        conflict_identity.fingerprint,
        "conflict fixture tree unexpectedly matches its verified installed identity"
    );
    assert_eq!(
        fs::read(conflict_identity.path.join("unmanaged-marker")).unwrap(),
        b"fixture conflict\n"
    );
    println!("Packaged restriction trees match the seeded identities");
}

// Seed the packaged D1b restriction states through the compiled prepare, publish and reconcile
// helpers. Only the two synthetic source rows are added to existing registry state; unrelated rows
// are preserved. Nothing is enabled, and the manifest records the exact rows and pending record.
#[test]
#[ignore = "disposable packaged GNOME restriction fixture only"]
fn host_packaged_restriction_seed() {
    use extstream::delivery::{self, DeliveryStatus};
    use extstream::gnome;
    use extstream::source::AssetIdentity;
    use extstream::state::{InstalledIdentity, PendingDelivery, Registry};

    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    assert_eq!(home, PathBuf::from("/home/extstream-ci"));
    let state_file =
        PathBuf::from(std::env::var_os("XDG_STATE_HOME").unwrap()).join("extstream/state.json");
    let pending_uuid: ExtensionUuid = RESTRICTION_PENDING_UUID.parse().unwrap();
    let previous_uuid: ExtensionUuid = RESTRICTION_PREVIOUS_UUID.parse().unwrap();
    let registered_uuid: ExtensionUuid = RESTRICTION_REGISTERED_UUID.parse().unwrap();
    let conflict_uuid: ExtensionUuid = RESTRICTION_CONFLICT_UUID.parse().unwrap();
    let registry = Registry::open_default_write().unwrap();
    // Hold the existing registry lock from the first read through the merge, publish and reconcile.
    let guard = registry.transaction().unwrap();
    assert!(registry.pending_intent().unwrap().is_none());
    assert!(
        registry
            .list()
            .unwrap()
            .iter()
            .all(|source| source.uuid != pending_uuid
                && source.uuid != previous_uuid
                && source.uuid != registered_uuid
                && source.uuid != conflict_uuid),
        "restriction fixture UUIDs already exist"
    );

    // Pending source: installed v1, with a verified v2 candidate published through the real queue.
    let pending_paths = gnome::ExtensionPaths::resolve(&pending_uuid).unwrap();
    let pending_layout = pending_paths.installation_layout(&pending_uuid).unwrap();
    pending_layout.allocate(&pending_uuid).unwrap();
    let pending_v1 = restriction_package(&pending_uuid, 1);
    let pending_v2 = restriction_package(&pending_uuid, 2);
    let accepted_pending_v1 = AssetIdentity {
        release_id: 101.try_into().unwrap(),
        asset_id: 201.try_into().unwrap(),
        digest: digest(&pending_v1),
    };
    let accepted_pending_v2 = AssetIdentity {
        release_id: 102.try_into().unwrap(),
        asset_id: 202.try_into().unwrap(),
        digest: digest(&pending_v2),
    };
    let installed_pending = restriction_place(
        &pending_uuid,
        &pending_v1,
        home.join("packaged-restriction-pending-v1"),
        &pending_layout.destination,
    );
    let pending_source = restriction_source(
        &pending_uuid,
        11,
        "v1",
        accepted_pending_v1,
        Some(InstalledIdentity {
            path: pending_layout.destination.clone(),
            fingerprint: installed_pending,
            asset: Some(accepted_pending_v1),
        }),
        None,
    );

    // Previous source: installed v1, with the exact v0 tree recorded as its previous backup.
    let previous_paths = gnome::ExtensionPaths::resolve(&previous_uuid).unwrap();
    let previous_layout = previous_paths.installation_layout(&previous_uuid).unwrap();
    previous_layout.allocate(&previous_uuid).unwrap();
    let previous_v0 = restriction_package(&previous_uuid, 0);
    let previous_v1 = restriction_package(&previous_uuid, 1);
    let accepted_previous_v0 = AssetIdentity {
        release_id: 110.try_into().unwrap(),
        asset_id: 210.try_into().unwrap(),
        digest: digest(&previous_v0),
    };
    let accepted_previous_v1 = AssetIdentity {
        release_id: 111.try_into().unwrap(),
        asset_id: 211.try_into().unwrap(),
        digest: digest(&previous_v1),
    };
    let installed_previous = restriction_place(
        &previous_uuid,
        &previous_v1,
        home.join("packaged-restriction-previous-v1"),
        &previous_layout.destination,
    );
    let backup_previous = restriction_place(
        &previous_uuid,
        &previous_v0,
        home.join("packaged-restriction-previous-v0"),
        &previous_layout.previous(&previous_uuid),
    );
    let previous_source = restriction_source(
        &previous_uuid,
        21,
        "v1",
        accepted_previous_v1,
        Some(InstalledIdentity {
            path: previous_layout.destination.clone(),
            fingerprint: installed_previous,
            asset: Some(accepted_previous_v1),
        }),
        Some(InstalledIdentity {
            path: previous_layout.destination.clone(),
            fingerprint: backup_previous,
            asset: Some(accepted_previous_v0),
        }),
    );

    // Read-only overview representatives: registered has no local tree; conflict
    // has an unmanaged directory with no receipt or valid extension metadata.
    let registered_source = restriction_source(
        &registered_uuid,
        31,
        "v1",
        AssetIdentity {
            release_id: 120.try_into().unwrap(),
            asset_id: 220.try_into().unwrap(),
            digest: Sha256Digest::from_bytes([0x22; 32]),
        },
        None,
        None,
    );
    let conflict_package = restriction_package(&conflict_uuid, 1);
    let accepted_conflict = AssetIdentity {
        release_id: 130.try_into().unwrap(),
        asset_id: 230.try_into().unwrap(),
        digest: digest(&conflict_package),
    };
    let conflict_paths = gnome::ExtensionPaths::resolve(&conflict_uuid).unwrap();
    let conflict_layout = conflict_paths.installation_layout(&conflict_uuid).unwrap();
    conflict_layout.allocate(&conflict_uuid).unwrap();
    let verified_conflict_fingerprint = restriction_place(
        &conflict_uuid,
        &conflict_package,
        home.join("packaged-restriction-conflict-v1"),
        &conflict_layout.destination,
    );
    // This is a genuinely recorded verified install whose local tree is subsequently changed.
    // Keep it disabled; the source view should report conflict because the fingerprint no longer matches.
    let conflict_source = restriction_source(
        &conflict_uuid,
        41,
        "v1",
        accepted_conflict,
        Some(InstalledIdentity {
            path: conflict_layout.destination.clone(),
            fingerprint: verified_conflict_fingerprint,
            asset: Some(accepted_conflict),
        }),
        None,
    );
    fs::create_dir_all(conflict_layout.destination.parent().unwrap()).unwrap();
    fs::write(
        conflict_layout.destination.join("unmanaged-marker"),
        b"fixture conflict\n",
    )
    .unwrap();
    assert_ne!(
        Sha256Digest::from_bytes(fingerprint_installed(&conflict_layout.destination).unwrap()),
        verified_conflict_fingerprint,
        "conflict fixture must differ from its recorded verified installation"
    );

    // The pending candidate is prepared under the pending queue exactly as the native fixture does.
    let pending_dir = pending_layout.allocate_pending(&pending_uuid).unwrap();
    let staged = prepare(
        &pending_v2,
        digest(&pending_v2),
        &pending_uuid,
        51,
        &pending_layout.staging(&pending_uuid),
        pending_dir.parent().unwrap(),
    )
    .unwrap();
    let mut target = pending_source.clone();
    target.release_tag = "v2".into();
    target.accepted_asset = accepted_pending_v2;
    let record = PendingDelivery {
        before: pending_source.clone(),
        target,
        candidate: Sha256Digest::from_bytes(staged.fingerprint),
        delivered: Sha256Digest::from_bytes(fingerprint_delivery(&staged.candidate).unwrap()),
    };

    // Add only four synthetic rows under the held lock; every unrelated row and key is kept as stored.
    let mut state: serde_json::Value =
        serde_json::from_slice(&fs::read(&state_file).unwrap()).unwrap();
    let object = state.as_object_mut().unwrap();
    for key in ["sources", "automatic", "deliveries"] {
        object.entry(key).or_insert_with(|| serde_json::json!([]));
    }
    let sources = object.get_mut("sources").unwrap().as_array_mut().unwrap();
    sources.push(serde_json::to_value(&pending_source).unwrap());
    sources.push(serde_json::to_value(&previous_source).unwrap());
    sources.push(serde_json::to_value(&registered_source).unwrap());
    sources.push(serde_json::to_value(&conflict_source).unwrap());
    replace_registry_record(&state_file, &serde_json::to_vec_pretty(&state).unwrap());

    assert_eq!(
        delivery::status(&pending_layout, &record).unwrap(),
        DeliveryStatus::Prepared
    );
    delivery::publish(&guard, &pending_layout, &record).unwrap();
    assert_eq!(
        delivery::reconcile(&guard, &pending_layout, &record).unwrap(),
        DeliveryStatus::Pending
    );
    assert_eq!(
        registry.pending_delivery(&pending_uuid).unwrap(),
        Some(record.clone())
    );
    drop(guard);
    let rows = registry.list().unwrap();
    assert!(
        rows.contains(&pending_source)
            && rows.contains(&previous_source)
            && rows.contains(&registered_source)
            && rows.contains(&conflict_source)
    );

    let manifest = serde_json::json!({
        "format": "extstream-packaged-restriction-seed",
        "version": 1,
        "pending_uuid": RESTRICTION_PENDING_UUID,
        "previous_uuid": RESTRICTION_PREVIOUS_UUID,
        "sources": {"pending": pending_source, "previous": previous_source,
            "registered": registered_source, "conflict": conflict_source},
        "pending_delivery": record,
    });
    fs::write(
        home.join("packaged-restrictions-manifest.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
    println!(
        "Packaged overview fixture seeded with pending, installed, registered and conflict rows; none enabled"
    );
}

// Packaged 5c notification target: a harmless, never-enabled synthetic extension. The version 1 tree is
// installed through the production prepare path while GNOME Shell is stopped; the v2 candidate is
// published later, while a Shell session is live, through the same publish helper the CLI uses.
const NOTIFICATION_UUID: &str = "extstream-notification-5c@example.org";

fn notification_package(uuid: &ExtensionUuid, version: u32) -> Vec<u8> {
    let metadata = format!(
        r#"{{"uuid":"{uuid}","name":"CI notification fixture","description":"Local fixture, never enabled","shell-version":["51"],"version":{version}}}"#
    );
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, bytes) in [
        ("metadata.json", metadata.into_bytes()),
        (
            "extension.js",
            b"export default class NotificationFixture {}\n".to_vec(),
        ),
        (
            "assets/data",
            format!("notification fixture {version}\n").into_bytes(),
        ),
    ] {
        zip.start_file(name, SimpleFileOptions::default()).unwrap();
        zip.write_all(&bytes).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn read_notification_json(home: &std::path::Path, name: &str) -> serde_json::Value {
    serde_json::from_slice(&fs::read(home.join(name)).unwrap()).unwrap()
}

// Seed the installed v1 target while Shell is stopped. Only one synthetic row is merged under the held
// registry lock; nothing is enabled and no delivery is recorded.
#[test]
#[ignore = "disposable packaged GNOME notification fixture only"]
fn host_packaged_notification_seed() {
    use extstream::gnome;
    use extstream::source::AssetIdentity;
    use extstream::state::{InstalledIdentity, Registry};

    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    assert_eq!(home, PathBuf::from("/home/extstream-ci"));
    let state_file =
        PathBuf::from(std::env::var_os("XDG_STATE_HOME").unwrap()).join("extstream/state.json");
    let uuid: ExtensionUuid = NOTIFICATION_UUID.parse().unwrap();
    let registry = Registry::open_default_write().unwrap();
    let guard = registry.transaction().unwrap();
    assert!(registry.pending_intent().unwrap().is_none());
    assert!(
        registry
            .list()
            .unwrap()
            .iter()
            .all(|source| source.uuid != uuid),
        "notification fixture UUID already exists"
    );
    assert!(registry.pending_delivery(&uuid).unwrap().is_none());

    let paths = gnome::ExtensionPaths::resolve(&uuid).unwrap();
    let layout = paths.installation_layout(&uuid).unwrap();
    layout.allocate(&uuid).unwrap();
    let v1 = notification_package(&uuid, 1);
    let accepted_v1 = AssetIdentity {
        release_id: 301.try_into().unwrap(),
        asset_id: 401.try_into().unwrap(),
        digest: digest(&v1),
    };
    let installed = restriction_place(
        &uuid,
        &v1,
        home.join("packaged-notification-v1"),
        &layout.destination,
    );
    let source = restriction_source(
        &uuid,
        31,
        "v1",
        accepted_v1,
        Some(InstalledIdentity {
            path: layout.destination.clone(),
            fingerprint: installed,
            asset: Some(accepted_v1),
        }),
        None,
    );

    let mut state: serde_json::Value =
        serde_json::from_slice(&fs::read(&state_file).unwrap()).unwrap();
    let object = state.as_object_mut().unwrap();
    for key in ["sources", "automatic", "deliveries"] {
        object.entry(key).or_insert_with(|| serde_json::json!([]));
    }
    object
        .get_mut("sources")
        .unwrap()
        .as_array_mut()
        .unwrap()
        .push(serde_json::to_value(&source).unwrap());
    replace_registry_record(&state_file, &serde_json::to_vec_pretty(&state).unwrap());
    drop(guard);
    assert!(registry.list().unwrap().contains(&source));
    assert!(registry.pending_delivery(&uuid).unwrap().is_none());

    let manifest = serde_json::json!({
        "format": "extstream-packaged-notification-seed",
        "version": 1,
        "uuid": NOTIFICATION_UUID,
        "source": source,
    });
    fs::write(
        home.join("packaged-notification-manifest.json"),
        serde_json::to_vec_pretty(&manifest).unwrap(),
    )
    .unwrap();
    println!("Packaged notification target seeded without enabling it");
}

// Publish the verified v2 candidate through the production prepare, publish and reconcile helpers under
// the registry lock. The target must still be the exact seeded v1 row; Shell may be running.
#[test]
#[ignore = "disposable packaged GNOME notification fixture only"]
fn host_packaged_notification_publish() {
    use extstream::delivery::{self, DeliveryStatus};
    use extstream::gnome;
    use extstream::source::AssetIdentity;
    use extstream::state::{PendingDelivery, Registry, Source};

    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    assert_eq!(home, PathBuf::from("/home/extstream-ci"));
    let manifest = read_notification_json(&home, "packaged-notification-manifest.json");
    assert_eq!(manifest["format"], "extstream-packaged-notification-seed");
    assert_eq!(manifest["version"], 1);
    let source: Source = serde_json::from_value(manifest["source"].clone()).unwrap();
    let uuid = source.uuid.clone();
    assert_eq!(uuid.as_str(), NOTIFICATION_UUID);

    let registry = Registry::open_default_write().unwrap();
    let guard = registry.transaction().unwrap();
    assert!(registry.pending_intent().unwrap().is_none());
    assert!(registry.pending_delivery(&uuid).unwrap().is_none());
    assert!(
        registry.list().unwrap().contains(&source),
        "seeded notification row differs"
    );

    let layout = gnome::ExtensionPaths::resolve(&uuid)
        .unwrap()
        .bookkeeping_layout(&uuid)
        .unwrap();
    let pending_dir = layout.allocate_pending(&uuid).unwrap();
    let v2 = notification_package(&uuid, 2);
    let accepted_v2 = AssetIdentity {
        release_id: 302.try_into().unwrap(),
        asset_id: 402.try_into().unwrap(),
        digest: digest(&v2),
    };
    let staged = prepare(
        &v2,
        digest(&v2),
        &uuid,
        51,
        &layout.staging(&uuid),
        pending_dir.parent().unwrap(),
    )
    .unwrap();
    let mut target = source.clone();
    target.release_tag = "v2".into();
    target.accepted_asset = accepted_v2;
    let record = PendingDelivery {
        before: source.clone(),
        target,
        candidate: Sha256Digest::from_bytes(staged.fingerprint),
        delivered: Sha256Digest::from_bytes(fingerprint_delivery(&staged.candidate).unwrap()),
    };
    assert_eq!(
        delivery::status(&layout, &record).unwrap(),
        DeliveryStatus::Prepared
    );
    delivery::publish(&guard, &layout, &record).unwrap();
    assert_eq!(
        delivery::reconcile(&guard, &layout, &record).unwrap(),
        DeliveryStatus::Pending
    );
    assert_eq!(
        registry.pending_delivery(&uuid).unwrap(),
        Some(record.clone())
    );
    drop(guard);

    let publication = serde_json::json!({
        "format": "extstream-packaged-notification-publish",
        "version": 1,
        "uuid": NOTIFICATION_UUID,
        "pending_delivery": record,
    });
    fs::write(
        home.join("packaged-notification-publish.json"),
        serde_json::to_vec_pretty(&publication).unwrap(),
    )
    .unwrap();
    println!("Packaged notification candidate published to the native queue");
}

// Read-only observation of the installed tree and the native queue at each phase. The phase is taken from
// EXTSTREAM_NOTIFICATION_PHASE: `published` (v1 installed, v2 pending) or `applied` (GNOME applied v2).
#[test]
#[ignore = "disposable packaged GNOME notification fixture only"]
fn host_packaged_notification_check() {
    use extstream::delivery::{self, DeliveryStatus};
    use extstream::gnome;
    use extstream::state::{PendingDelivery, Source};

    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    assert_eq!(home, PathBuf::from("/home/extstream-ci"));
    let phase = std::env::var("EXTSTREAM_NOTIFICATION_PHASE").unwrap();
    let manifest = read_notification_json(&home, "packaged-notification-manifest.json");
    let publication = read_notification_json(&home, "packaged-notification-publish.json");
    assert_eq!(
        publication["format"],
        "extstream-packaged-notification-publish"
    );
    let source: Source = serde_json::from_value(manifest["source"].clone()).unwrap();
    let record: PendingDelivery =
        serde_json::from_value(publication["pending_delivery"].clone()).unwrap();
    let uuid = source.uuid.clone();
    let layout = gnome::ExtensionPaths::resolve(&uuid)
        .unwrap()
        .bookkeeping_layout(&uuid)
        .unwrap();
    let installed = source.installed.as_ref().unwrap();
    assert_eq!(installed.path, layout.destination);
    match phase.as_str() {
        "published" => {
            assert_eq!(
                delivery::status(&layout, &record).unwrap(),
                DeliveryStatus::Pending
            );
            assert_eq!(
                Sha256Digest::from_bytes(fingerprint_installed(&layout.destination).unwrap()),
                installed.fingerprint
            );
            println!("Packaged notification trees match the published phase");
        }
        "applied" => {
            assert_eq!(
                delivery::status(&layout, &record).unwrap(),
                DeliveryStatus::Applied
            );
            assert_eq!(
                Sha256Digest::from_bytes(fingerprint_delivery(&layout.destination).unwrap()),
                record.delivered
            );
            assert_ne!(
                Sha256Digest::from_bytes(fingerprint_installed(&layout.destination).unwrap()),
                installed.fingerprint
            );
            println!("Packaged notification trees match the applied phase");
        }
        other => panic!("unknown notification phase: {other}"),
    }
}

// Lock-held production reconciliation after the ordinary Shell restart. Records the exact applied
// installed identity and clears the durable pending record; it never mutates extension files.
#[test]
#[ignore = "disposable packaged GNOME notification fixture only"]
fn host_packaged_notification_reconcile() {
    use extstream::delivery::{self, DeliveryStatus};
    use extstream::gnome;
    use extstream::state::{PendingDelivery, Registry};

    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    assert_eq!(home, PathBuf::from("/home/extstream-ci"));
    let publication = read_notification_json(&home, "packaged-notification-publish.json");
    let record: PendingDelivery =
        serde_json::from_value(publication["pending_delivery"].clone()).unwrap();
    let uuid = record.before.uuid.clone();
    let layout = gnome::ExtensionPaths::resolve(&uuid)
        .unwrap()
        .bookkeeping_layout(&uuid)
        .unwrap();
    let registry = Registry::open_default_write().unwrap();
    let guard = registry.transaction().unwrap();
    assert_eq!(
        delivery::reconcile(&guard, &layout, &record).unwrap(),
        DeliveryStatus::Applied
    );
    assert!(registry.pending_delivery(&uuid).unwrap().is_none());
    let row = registry
        .list()
        .unwrap()
        .into_iter()
        .find(|source| source.uuid == uuid)
        .unwrap();
    assert_eq!(row.release_tag, "v2");
    assert_eq!(
        row.installed.as_ref().unwrap().fingerprint,
        Sha256Digest::from_bytes(fingerprint_installed(&layout.destination).unwrap())
    );
    drop(guard);
    println!("Packaged notification delivery reconciled to installed v2");
}

#[test]
#[ignore = "disposable registered GNOME mover failure fixture only"]
fn host_native_mover_failure() {
    use extstream::delivery::{self, DeliveryStatus};
    use extstream::gnome;
    use extstream::source::{AssetIdentity, RepositoryIdentity};
    use extstream::state::{InstalledIdentity, PendingDelivery, Registry, Source};

    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    assert_eq!(home, PathBuf::from("/home/extstream-ci"));
    let uuid: ExtensionUuid = "extstream-mover-failure@example.org".parse().unwrap();
    let paths = gnome::ExtensionPaths::resolve(&uuid).unwrap();
    let registry = Registry::open_default_write().unwrap();
    match std::env::var("EXTSTREAM_NATIVE_DELIVERY_PHASE")
        .unwrap()
        .as_str()
    {
        "before" => {
            let layout = paths.installation_layout(&uuid).unwrap();
            let metadata = |version| {
                format!(
                    r#"{{"uuid":"{uuid}","name":"CI mover failure","description":"Local fixture","shell-version":["51"],"version":{version}}}"#
                )
            };
            let code = b"import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';\nexport default class Fixture extends Extension { enable() {} disable() {} }\n";
            fs::create_dir(&layout.destination).unwrap();
            fs::write(layout.destination.join("metadata.json"), metadata(1)).unwrap();
            fs::write(layout.destination.join("extension.js"), code).unwrap();
            let old = Sha256Digest::from_bytes(fingerprint_installed(&layout.destination).unwrap());
            let source = Source {
                uuid: uuid.clone(),
                repository: RepositoryIdentity {
                    repository_id: 1.try_into().unwrap(),
                    owner_id: 2.try_into().unwrap(),
                    url: "https://github.com/test/fixture".parse().unwrap(),
                },
                asset_name: "fixture.zip".into(),
                release_tag: "v1".into(),
                accepted_asset: AssetIdentity {
                    release_id: 1.try_into().unwrap(),
                    asset_id: 1.try_into().unwrap(),
                    digest: Sha256Digest::from_bytes([0; 32]),
                },
                installed: None,
                previous: None,
            };
            registry
                .register_adopted(
                    source,
                    InstalledIdentity {
                        path: layout.destination.clone(),
                        fingerprint: old,
                        asset: None,
                    },
                )
                .unwrap();
            let source = registry.list().unwrap().pop().unwrap();
            let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
            for (name, bytes) in [
                ("metadata.json", metadata(2).into_bytes()),
                ("extension.js", code.to_vec()),
                ("marker", b"candidate version 2".to_vec()),
            ] {
                zip.start_file(name, SimpleFileOptions::default()).unwrap();
                zip.write_all(&bytes).unwrap();
            }
            let bytes = zip.finish().unwrap().into_inner();
            let mut target = source.clone();
            target.release_tag = "v2".into();
            target.accepted_asset = AssetIdentity {
                release_id: 2.try_into().unwrap(),
                asset_id: 2.try_into().unwrap(),
                digest: digest(&bytes),
            };
            let guard = registry.transaction().unwrap();
            layout.allocate(&uuid).unwrap();
            let pending = layout.allocate_pending(&uuid).unwrap();
            let package = prepare(
                &bytes,
                digest(&bytes),
                &uuid,
                51,
                &layout.staging(&uuid),
                pending.parent().unwrap(),
            )
            .unwrap();
            let record = PendingDelivery {
                before: source,
                target,
                candidate: Sha256Digest::from_bytes(package.fingerprint),
                delivered: Sha256Digest::from_bytes(
                    fingerprint_delivery(&package.candidate).unwrap(),
                ),
            };
            delivery::publish(&guard, &layout, &record).unwrap();
            assert_eq!(
                delivery::status(&layout, &record).unwrap(),
                DeliveryStatus::Pending
            );
            // After valid publication, make only the disposable source
            // directory read-only. Shell can enumerate it but cannot move
            // or delete its entries as this unprivileged user.
            fs::set_permissions(&pending, Permissions::from_mode(0o500)).unwrap();
            println!("Published disposable read-only queue for actual GNOME mover failure");
        }
        "after" => {
            let layout = paths.bookkeeping_layout(&uuid).unwrap();
            let record = registry.pending_delivery(&uuid).unwrap().unwrap();
            let pending = layout.pending_path(&uuid).unwrap();
            assert!(pending.is_dir());
            // Restore only the injected directory mode before observation.
            fs::set_permissions(&pending, Permissions::from_mode(0o700)).unwrap();
            assert_eq!(
                Sha256Digest::from_bytes(fingerprint_installed(&pending).unwrap()),
                record.candidate
            );
            let observed = fingerprint_installed(&layout.destination).unwrap();
            assert_ne!(
                Sha256Digest::from_bytes(observed),
                record.before.installed.as_ref().unwrap().fingerprint
            );
            let background = registry.background().unwrap();
            let guard = registry.transaction().unwrap();
            assert_eq!(
                delivery::reconcile(&guard, &layout, &record).unwrap(),
                DeliveryStatus::Conflict
            );
            assert!(!delivery::can_abandon(&layout, &record).unwrap());
            assert!(delivery::abandon(&guard, &background, &layout, &record).is_err());
            assert_eq!(registry.list().unwrap(), vec![record.before.clone()]);
            assert_eq!(
                registry.pending_delivery(&uuid).unwrap(),
                Some(record.clone())
            );
            assert_eq!(
                fingerprint_installed(&layout.destination).unwrap(),
                observed
            );
            assert_eq!(
                Sha256Digest::from_bytes(fingerprint_installed(&pending).unwrap()),
                record.candidate
            );
            println!(
                "Actual failed GNOME move: conflict retained without modifying surviving trees"
            );
        }
        phase => panic!("Unexpected native mover fixture phase {phase}"),
    }
}

#[test]
fn refuses_existing_workspace_and_compiled_only_schemas() {
    let temp = Temp::new();
    let destination = temp.destination();
    let bytes = bundle(&[]);
    assert!(prepare(&bytes, digest(&bytes), &uuid(), 51, &temp.0, &destination).is_err());
    assert!(
        prepare(
            &bytes,
            digest(&bytes),
            &uuid(),
            51,
            &destination.join("inside"),
            &destination
        )
        .is_err()
    );
    let bytes = bundle(&[("schemas/gschemas.compiled", b"untrusted")]);
    assert!(
        prepare(
            &bytes,
            digest(&bytes),
            &uuid(),
            51,
            &temp.0.join("compiled"),
            &destination
        )
        .is_err()
    );
    assert_eq!(fs::read_dir(destination).unwrap().count(), 0);
}

#[test]
#[ignore = "requires host glib-compile-schemas and prlimit; exercised in integration CI"]
fn real_schema_compilation_replaces_precompiled_data_and_rejects_invalid_xml() {
    let temp = Temp::new();
    let destination = temp.destination();
    let bytes = bundle(&[
        ("schemas/org.example.test.gschema.xml", XML.as_bytes()),
        ("schemas/gschemas.compiled", b"untrusted"),
    ]);
    let result = prepare(
        &bytes,
        digest(&bytes),
        &uuid(),
        51,
        &temp.0.join("valid"),
        &destination,
    )
    .unwrap();
    let compiled = fs::read(result.candidate.join("schemas/gschemas.compiled")).unwrap();
    assert!(!compiled.is_empty());
    assert_ne!(compiled, b"untrusted");
    assert_eq!(
        result.fingerprint,
        fingerprint_candidate(&result.candidate).unwrap()
    );
    let bytes = bundle(&[("schemas/broken.gschema.xml", b"<broken")]);
    assert!(
        prepare(
            &bytes,
            digest(&bytes),
            &uuid(),
            51,
            &temp.0.join("invalid"),
            &destination
        )
        .is_err()
    );
    assert_eq!(fs::read_dir(destination).unwrap().count(), 0);
}

#[test]
fn fingerprint_rejects_file_and_symlink_roots_and_hardlinks() {
    let temp = Temp::new();
    let root = temp.destination();
    let path = root.join("file");
    fs::write(&path, b"data").unwrap();
    fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
    assert!(fingerprint_candidate(&path).is_err());
    let link = temp.0.join("link");
    symlink(&root, &link).unwrap();
    assert!(fingerprint_candidate(&link).is_err());
    assert!(fingerprint_candidate(&link.join("")).is_err());
    assert!(fingerprint_candidate(&root).is_ok());
    fs::hard_link(&path, root.join("second")).unwrap();
    assert!(fingerprint_candidate(&root).is_err());
}

#[test]
fn rejects_linked_destination_and_parent_components_before_creating_workspace() {
    let temp = Temp::new();
    let destination = temp.destination();
    let link = temp.0.join("linked-destination");
    symlink(&destination, &link).unwrap();
    let bytes = bundle(&[]);
    let workspace = temp.0.join("fresh");
    for invalid_destination in [
        link.join(""),
        link.join("."),
        destination.join("../extensions"),
    ] {
        assert!(
            prepare(
                &bytes,
                digest(&bytes),
                &uuid(),
                51,
                &workspace,
                &invalid_destination,
            )
            .is_err()
        );
        assert!(!workspace.exists());
    }
    let linked_parent = temp.0.join("linked-parent");
    let parent = temp.0.join("private");
    DirBuilder::new().mode(0o700).create(&parent).unwrap();
    symlink(&parent, &linked_parent).unwrap();
    assert!(
        prepare(
            &bytes,
            digest(&bytes),
            &uuid(),
            51,
            &linked_parent.join("fresh"),
            &destination,
        )
        .is_err()
    );
    assert_eq!(fs::read_dir(&parent).unwrap().count(), 0);
    assert!(fingerprint_candidate(&destination.join("../extensions")).is_err());
}

#[test]
fn rejects_auxiliary_only_schema_inputs_without_invoking_compiler() {
    let temp = Temp::new();
    let destination = temp.destination();
    for (index, name) in ["schemas/test.enums.xml", "schemas/10-test.gschema.override"]
        .into_iter()
        .enumerate()
    {
        let bytes = bundle(&[(name, b"invalid")]);
        let error = prepare(
            &bytes,
            digest(&bytes),
            &uuid(),
            51,
            &temp.0.join(format!("aux-{index}")),
            &destination,
        )
        .unwrap_err();
        assert_eq!(
            error.to_string(),
            "Schema auxiliary inputs require source XML"
        );
    }
    let bytes = bundle(&[("schemas/test.enums.xml/data", b"x")]);
    let error = prepare(
        &bytes,
        digest(&bytes),
        &uuid(),
        51,
        &temp.0.join("directory-input"),
        &destination,
    )
    .unwrap_err();
    assert_eq!(error.to_string(), "Schema inputs must be regular files");
    assert_eq!(fs::read_dir(destination).unwrap().count(), 0);
}

#[test]
fn fingerprint_rejects_oversized_candidate_without_reading_payload() {
    let temp = Temp::new();
    let root = temp.destination();
    let path = root.join("oversized");
    let file = fs::File::create(&path).unwrap();
    file.set_permissions(Permissions::from_mode(0o600)).unwrap();
    file.set_len(128 * 1024 * 1024 + 1).unwrap();
    assert_eq!(
        fingerprint_candidate(&root).unwrap_err().to_string(),
        "Candidate byte limit exceeded"
    );
}

#[test]
fn prepared_zip_becomes_installed_only_through_transaction() {
    use extstream::source::{AssetIdentity, RepositoryIdentity};
    use extstream::state::{Registry, Source};
    use extstream::transaction::{Recovery, advance, begin, prepare_replacement, rollback_intent};

    let temp = Temp::new();
    let destination = temp.destination().join(uuid().as_str());
    let bytes = bundle(&[]);
    let source = Source {
        uuid: uuid(),
        repository: RepositoryIdentity {
            repository_id: 1.try_into().unwrap(),
            owner_id: 2.try_into().unwrap(),
            url: "https://github.com/test/example".parse().unwrap(),
        },
        asset_name: "extension.zip".into(),
        release_tag: "v1".into(),
        accepted_asset: AssetIdentity {
            release_id: 3.try_into().unwrap(),
            asset_id: 4.try_into().unwrap(),
            digest: digest(&bytes),
        },
        installed: None,
        previous: None,
    };
    let registry = Registry::new(temp.0.join("state")).unwrap();
    registry.add(source.clone()).unwrap();
    let staging = temp.0.join("staging");
    let previous = temp.0.join("previous");
    let candidate = staging.join("candidate");
    let mut current = source;
    for version in 1..=3_u8 {
        let bytes = bundle(&[("release.txt", &[version])]);
        let mut target = current.clone();
        target.release_tag = format!("v{version}");
        target.accepted_asset = AssetIdentity {
            release_id: u64::from(version).try_into().unwrap(),
            asset_id: u64::from(version).try_into().unwrap(),
            digest: digest(&bytes),
        };
        // Keep the registered first pin; subsequent targets represent upgrades.
        if version == 1 {
            target = current.clone();
        }
        let bytes = if version == 1 { bundle(&[]) } else { bytes };
        let guard = registry.transaction().unwrap();
        let intent = prepare_replacement(
            &current,
            &target,
            &bytes,
            51,
            &destination,
            &staging,
            &previous,
        )
        .unwrap();
        assert_eq!(destination.exists(), version != 1);
        assert!(guard.pending().unwrap().is_none());
        begin(&guard, &intent).unwrap();
        let mut steps = vec![Recovery::NotApplied, Recovery::CommitRegistry];
        if version > 1 {
            steps.push(Recovery::RotateBackup);
        }
        if version > 2 {
            steps.push(Recovery::DiscardSuperseded);
        }
        steps.push(Recovery::Finish);
        for expected in steps {
            assert_eq!(advance(&guard, true).unwrap(), expected);
        }
        assert!(guard.pending().unwrap().is_none());
        assert!(!candidate.exists());
        assert!(staging.is_dir());
        assert_eq!(fs::read_dir(&staging).unwrap().count(), 0);
        current = intent.after;
        assert_eq!(registry.list().unwrap(), vec![current.clone()]);
    }
    assert_eq!(fs::read(destination.join("release.txt")).unwrap(), [3]);
    assert_eq!(fs::read(previous.join("release.txt")).unwrap(), [2]);

    // A different verified release with byte-identical extracted files must
    // change only the registry; do not rotate the useful previous tree.
    use std::os::unix::fs::MetadataExt;
    let before_inode = fs::metadata(&destination).unwrap().ino();
    let backup_inode = fs::metadata(&previous).unwrap().ino();
    let bytes = bundle(&[("release.txt", &[3])]);
    let mut target = current.clone();
    target.release_tag = "v4".into();
    target.accepted_asset = AssetIdentity {
        release_id: 4.try_into().unwrap(),
        asset_id: 4.try_into().unwrap(),
        digest: digest(&bytes),
    };
    let guard = registry.transaction().unwrap();
    let intent = prepare_replacement(
        &current,
        &target,
        &bytes,
        51,
        &destination,
        &staging,
        &previous,
    )
    .unwrap();
    assert_eq!(intent.operation, extstream::transaction::Operation::Refresh);
    assert_eq!(intent.after.previous, current.previous);
    begin(&guard, &intent).unwrap();
    assert_eq!(advance(&guard, false).unwrap(), Recovery::NotApplied);
    assert_eq!(registry.list().unwrap(), vec![current.clone()]);
    drop(guard);
    for expected in [
        Recovery::NotApplied,
        Recovery::DiscardSuperseded,
        Recovery::Finish,
    ] {
        let guard = registry.transaction().unwrap();
        assert_eq!(advance(&guard, true).unwrap(), expected);
    }
    assert_eq!(fs::metadata(&destination).unwrap().ino(), before_inode);
    assert_eq!(fs::metadata(&previous).unwrap().ino(), backup_inode);
    assert!(!candidate.exists());
    current = intent.after;
    assert_eq!(registry.list().unwrap(), vec![current.clone()]);

    let intent = rollback_intent(&current, &candidate, &previous).unwrap();
    let guard = registry.transaction().unwrap();
    begin(&guard, &intent).unwrap();
    for expected in [
        Recovery::NotApplied,
        Recovery::CommitRegistry,
        Recovery::Finish,
    ] {
        assert_eq!(advance(&guard, true).unwrap(), expected);
    }
    assert!(guard.pending().unwrap().is_none());
    assert_eq!(registry.list().unwrap(), vec![intent.after.clone()]);
    assert_eq!(fs::read(destination.join("release.txt")).unwrap(), [2]);
    assert_eq!(fs::read(previous.join("release.txt")).unwrap(), [3]);
    drop(guard);
    assert!(registry.remove(&current.uuid).is_err());
    assert_eq!(registry.list().unwrap(), vec![intent.after]);
    assert!(previous.is_dir());
}

#[test]
fn preparation_preserves_nonempty_staging_without_an_intent() {
    let temp = Temp::new();
    let destination = temp.destination();
    let staging = temp.0.join("staging");
    DirBuilder::new().mode(0o700).create(&staging).unwrap();
    fs::write(staging.join("unrecognized"), b"preserve").unwrap();
    let bytes = bundle(&[]);
    assert!(prepare(&bytes, digest(&bytes), &uuid(), 51, &staging, &destination).is_err());
    assert_eq!(fs::read(staging.join("unrecognized")).unwrap(), b"preserve");
    assert!(!staging.join("candidate").exists());
}

// This runs only in a disposable, real PAM/logind login created by CI.
// The helper seeds local verified fixture identities; actual rollback and
// recovery must use the unmodified production CLI and its normal host gate.
#[test]
#[ignore = "requires a disposable real host tty; exercised by GNOME CI"]
fn host_tty_rollback_and_recover() {
    use extstream::gnome;
    use extstream::source::{AssetIdentity, RepositoryIdentity};
    use extstream::state::{Registry, Source};
    use extstream::transaction::{Recovery, advance, begin, prepare_replacement, rollback_intent};
    use std::process::{Command, Stdio};

    let binary = std::env::var_os("EXTSTREAM_HOST_TEST_BINARY").expect("CI host binary");
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    assert_eq!(home, PathBuf::from("/home/extstream-ci"));
    let started = std::time::Instant::now();
    let major = gnome::offline_major().expect("actual local tty must be authorized");
    println!(
        "performance offline_major_ms={:.3}",
        started.elapsed().as_secs_f64() * 1000.0
    );
    let uuid: ExtensionUuid = "transcode-appsearch@vyachean.github.io".parse().unwrap();
    fs::create_dir_all(home.join(".local/share")).unwrap();
    let layout = gnome::ExtensionPaths::resolve(&uuid)
        .unwrap()
        .installation_layout(&uuid)
        .unwrap();
    layout.allocate(&uuid).unwrap();
    let staging = layout.staging(&uuid);
    let previous = layout.previous(&uuid);
    let candidate = staging.join("candidate");
    let mut source = Source {
        uuid: uuid.clone(),
        repository: RepositoryIdentity {
            repository_id: 1.try_into().unwrap(),
            owner_id: 2.try_into().unwrap(),
            url: "https://github.com/test/fixture".parse().unwrap(),
        },
        asset_name: "fixture.zip".into(),
        release_tag: "v1".into(),
        accepted_asset: AssetIdentity {
            release_id: 1.try_into().unwrap(),
            asset_id: 1.try_into().unwrap(),
            digest: Sha256Digest::from_bytes([0; 32]),
        },
        installed: None,
        previous: None,
    };
    let make_zip = |version: u8| {
        let metadata = format!(
            r#"{{"uuid":"{uuid}","name":"Fixture","description":"Fixture","shell-version":["{major}"],"version":{version}}}"#
        );
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in [
            ("metadata.json", metadata.as_bytes()),
            (
                "extension.js",
                br#"import GLib from 'gi://GLib';
import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';
export default class Fixture extends Extension {
    enable() {
        GLib.file_set_contents(GLib.build_filenamev([GLib.get_user_data_dir(),
            'extstream-ci-active-version']), String(this.metadata.version));
    }
    disable() {}
}
"#
                .as_slice(),
            ),
            ("version.txt", &[version]),
        ] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    };
    let first = make_zip(1);
    source.accepted_asset.digest = digest(&first);
    let registry = Registry::open_default().unwrap();
    assert!(registry.list().unwrap().is_empty());
    registry.add(source.clone()).unwrap();
    for version in 1..=2 {
        let bytes = make_zip(version);
        let mut target = source.clone();
        target.release_tag = format!("v{version}");
        target.accepted_asset = AssetIdentity {
            release_id: u64::from(version).try_into().unwrap(),
            asset_id: u64::from(version).try_into().unwrap(),
            digest: digest(&bytes),
        };
        let guard = registry.transaction().unwrap();
        let intent = prepare_replacement(
            &source,
            &target,
            &bytes,
            major,
            &layout.destination,
            &staging,
            &previous,
        )
        .unwrap();
        begin(&guard, &intent).unwrap();
        for _ in 0..6 {
            if advance(&guard, true).unwrap() == Recovery::Finish {
                break;
            }
        }
        assert!(guard.pending().unwrap().is_none());
        source = intent.after;
    }
    let enabled = || {
        let result = Command::new("/usr/bin/gsettings")
            .args(["get", "org.gnome.shell", "enabled-extensions"])
            .output()
            .unwrap();
        assert!(result.status.success());
        result.stdout
    };
    let before_settings = enabled();
    let run = |args: &[&str], answer: &[u8], success: bool, offline: bool| {
        let mut command = Command::new(&binary);
        command.args(args);
        if offline {
            // Fail the remote lookup without altering host logind, buses or
            // authorization. Assert the real CLI observes the failure below.
            for key in ["HTTPS_PROXY", "https_proxy", "ALL_PROXY", "all_proxy"] {
                command.env(key, "http://127.0.0.1:1");
            }
            command.env_remove("NO_PROXY").env_remove("no_proxy");
        }
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(answer).unwrap();
        let output = child.wait_with_output().unwrap();
        println!("{}", String::from_utf8_lossy(&output.stdout));
        eprintln!("{}", String::from_utf8_lossy(&output.stderr));
        assert_eq!(output.status.success(), success);
        output
    };
    run(&["rollback", uuid.as_str()], b"n\n", true, false);
    assert_eq!(registry.list().unwrap(), vec![source.clone()]);
    // The catalog probe must really fail; otherwise the offline path is
    // not exercised. All existing normal-host authorization remains active.
    run(&["catalog-status", uuid.as_str()], b"", false, true);
    let paths = gnome::ExtensionPaths::resolve(&uuid).unwrap();
    let pending = &paths.pending[0];
    fs::create_dir_all(pending).unwrap();
    run(&["rollback", uuid.as_str()], b"y\n", false, true);
    assert_eq!(registry.list().unwrap(), vec![source.clone()]);
    fs::remove_dir(pending).unwrap();
    let output = run(&["rollback", uuid.as_str()], b"y\n", true, true);
    assert!(String::from_utf8_lossy(&output.stderr).contains("Official catalog status unknown"));
    assert_eq!(
        fs::read(layout.destination.join("version.txt")).unwrap(),
        [1]
    );
    assert_eq!(fs::read(previous.join("version.txt")).unwrap(), [2]);
    let rolled_back = registry.list().unwrap().pop().unwrap();
    // Exercise the actual CLI on a not-applied replacement with a deliberately
    // nonworking upstream. Cancellation must not query that remote.
    let bytes = make_zip(3);
    let mut target = rolled_back.clone();
    target.accepted_asset.digest = digest(&bytes);
    target.accepted_asset.release_id = 3.try_into().unwrap();
    target.accepted_asset.asset_id = 3.try_into().unwrap();
    target.release_tag = "v3".into();
    let replacement = {
        let guard = registry.transaction().unwrap();
        let intent = prepare_replacement(
            &rolled_back,
            &target,
            &bytes,
            major,
            &layout.destination,
            &staging,
            &previous,
        )
        .unwrap();
        begin(&guard, &intent).unwrap();
        intent
    };
    let before_state = registry.list().unwrap();
    let before_candidate = fingerprint_candidate(&candidate).unwrap();
    // A pending official update can appear after journal publication.
    // Inspection and abandonment must work, but resume must still refuse.
    fs::create_dir(pending).unwrap();
    fs::write(pending.join("marker"), b"official pending fixture").unwrap();
    let output = run(&["recover", "--dry-run"], b"", true, true);
    let diagnostic = String::from_utf8_lossy(&output.stdout);
    assert!(diagnostic.contains("NotApplied"));
    assert!(diagnostic.contains("Installation or resume currently blocked"));
    run(&["recover"], b"y\n", false, true);
    run(&["recover", "--abort"], b"n\n", true, true);
    assert_eq!(registry.pending_intent().unwrap(), Some(replacement));
    run(&["recover", "--abort"], b"y\n", true, true);
    assert!(registry.pending_intent().unwrap().is_none());
    assert_eq!(
        fs::read(pending.join("marker")).unwrap(),
        b"official pending fixture"
    );
    // No journal means ordinary tracking mutations are possible again.
    let mut unrelated = rolled_back.clone();
    unrelated.uuid = "unrelated@example.org".parse().unwrap();
    unrelated.installed = None;
    unrelated.previous = None;
    registry.add(unrelated.clone()).unwrap();
    registry.remove(&unrelated.uuid).unwrap();
    fs::remove_file(pending.join("marker")).unwrap();
    fs::remove_dir(pending).unwrap();
    assert_eq!(registry.list().unwrap(), before_state);
    assert_eq!(fingerprint_candidate(&candidate).unwrap(), before_candidate);
    assert_eq!(
        fs::read(layout.destination.join("version.txt")).unwrap(),
        [1]
    );
    assert_eq!(fs::read(previous.join("version.txt")).unwrap(), [2]);
    // Fixture only: preserve the abandoned candidate outside the workspace,
    // matching the documented manual recovery instructions.
    let preserved = home.join("extstream-abandoned-fixture");
    fs::rename(&candidate, &preserved).unwrap();
    assert_eq!(fingerprint_candidate(&preserved).unwrap(), before_candidate);

    let intent = rollback_intent(&rolled_back, &candidate, &previous).unwrap();
    {
        let guard = registry.transaction().unwrap();
        begin(&guard, &intent).unwrap();
    }
    run(&["recover", "--abort"], b"y\n", true, true);
    assert!(registry.pending_intent().unwrap().is_none());
    assert_eq!(registry.list().unwrap(), before_state);
    {
        let guard = registry.transaction().unwrap();
        begin(&guard, &intent).unwrap();
        assert_eq!(advance(&guard, true).unwrap(), Recovery::NotApplied);
    }
    // Stop after the actual exchange, before registry commit.
    fs::create_dir(pending).unwrap();
    run(&["recover", "--abort"], b"y\n", false, true);
    run(&["recover"], b"y\n", false, true);
    assert!(registry.pending_intent().unwrap().is_some());
    fs::remove_dir(pending).unwrap();
    run(&["recover", "--dry-run"], b"", true, true);
    run(&["recover"], b"n\n", true, true);
    assert!(registry.pending_intent().unwrap().is_some());
    run(&["recover"], b"y\n", true, true);
    assert!(registry.pending_intent().unwrap().is_none());
    assert_eq!(registry.list().unwrap(), vec![intent.after]);
    assert_eq!(
        fs::read(layout.destination.join("version.txt")).unwrap(),
        [2]
    );
    assert_eq!(fs::read(previous.join("version.txt")).unwrap(), [1]);
    assert_eq!(enabled(), before_settings);
}

#[test]
#[ignore = "requires GNOME 51 in disposable real host tty; exercised by Fedora CI"]
fn host_tty_live_github() {
    use extstream::gnome;
    use extstream::source::AssetIdentity;
    use extstream::state::Registry;
    use std::process::{Command, Stdio};

    let binary = std::env::var_os("EXTSTREAM_HOST_TEST_BINARY").expect("CI host binary");
    let home = PathBuf::from(std::env::var_os("HOME").unwrap());
    assert_eq!(home, PathBuf::from("/home/extstream-ci"));
    assert_eq!(gnome::offline_major().unwrap(), 51);
    assert_eq!(
        PathBuf::from(std::env::var_os("XDG_DATA_HOME").unwrap()),
        home.join("live/share")
    );
    let uuid: ExtensionUuid = "transcode-appsearch@vyachean.github.io".parse().unwrap();
    let url = "https://github.com/Vyachean/gnome-extension-transcode-searchapp";
    let run = |args: &[&str], answer: &[u8]| {
        let mut child = Command::new(&binary)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(answer).unwrap();
        let output = child.wait_with_output().unwrap();
        println!("{}", String::from_utf8_lossy(&output.stdout));
        eprintln!("{}", String::from_utf8_lossy(&output.stderr));
        assert!(output.status.success(), "{args:?}");
        output
    };
    let registry = Registry::open_default().unwrap();
    assert!(registry.list().unwrap().is_empty());
    run(&["add", url, "51"], b"y\n");
    let latest = registry.list().unwrap().pop().unwrap();
    assert_eq!(latest.uuid, uuid);
    assert_eq!(latest.repository.repository_id.get(), 1238782084);
    assert_eq!(latest.repository.owner_id.get(), 66068072);
    assert_eq!(latest.asset_name, "transcode-appsearch.shell-extension.zip");
    // Simulate a registry created when v0.1.0 was the current stable
    // release. The actual CLI still verifies its exact public GitHub pin,
    // archive, catalog absence and normal host gates before installation.
    // Transcode AppSearch v0.1.0 and v0.2.1 both declare GNOME 51.
    registry.remove(&uuid).unwrap();
    let mut historical = latest.clone();
    historical.release_tag = "v0.1.0".into();
    historical.accepted_asset = AssetIdentity {
        release_id: 470984917.try_into().unwrap(),
        asset_id: 839934070.try_into().unwrap(),
        digest: "sha256:ab8bbb50e2e256ee96773eb594c6c88f577b22cc08ea99ab2f3e882c5f89cf19"
            .parse()
            .unwrap(),
    };
    assert_ne!(latest.accepted_asset, historical.accepted_asset);
    registry.add(historical.clone()).unwrap();
    let layout = gnome::ExtensionPaths::resolve(&uuid)
        .unwrap()
        .installation_layout(&uuid)
        .unwrap();
    let declined = run(&["install", uuid.as_str()], b"n\n");
    let declined_text = String::from_utf8_lossy(&declined.stdout);
    let declined_heading = declined_text
        .find("Release notes (upstream, untrusted Markdown):")
        .unwrap();
    let declined_prompt = declined_text
        .find("Apply this verified release? [y/N]")
        .unwrap();
    assert!(declined_heading < declined_prompt);
    assert!(!layout.destination.exists());
    assert_eq!(registry.list().unwrap(), vec![historical.clone()]);
    let approved = run(&["install", uuid.as_str()], b"y\n");
    let approved_text = String::from_utf8_lossy(&approved.stdout);
    let approved_heading = approved_text
        .find("Release notes (upstream, untrusted Markdown):")
        .unwrap();
    let approved_prompt = approved_text
        .find("Apply this verified release? [y/N]")
        .unwrap();
    assert!(approved_heading < approved_prompt);
    let installed = registry.list().unwrap().pop().unwrap();
    assert_eq!(installed.accepted_asset, historical.accepted_asset);
    let old = installed.installed.as_ref().unwrap();
    assert_eq!(old.asset, Some(historical.accepted_asset));
    let verified = fingerprint_installed(&layout.destination).unwrap();
    assert_eq!(old.fingerprint, Sha256Digest::from_bytes(verified));

    run(&["update", uuid.as_str()], b"y\n");
    let updated = registry.list().unwrap().pop().unwrap();
    assert_eq!(updated.release_tag, latest.release_tag);
    assert_eq!(updated.accepted_asset, latest.accepted_asset);
    assert_eq!(updated.previous.as_ref(), Some(old));
    let new = updated.installed.as_ref().unwrap();
    assert_eq!(new.asset, Some(latest.accepted_asset));
    assert_ne!(new.fingerprint, old.fingerprint);
    assert_eq!(
        Sha256Digest::from_bytes(fingerprint_installed(&layout.destination).unwrap()),
        new.fingerprint
    );

    run(&["rollback", uuid.as_str()], b"y\n");
    let restored = registry.list().unwrap().pop().unwrap();
    assert_eq!(restored.accepted_asset, latest.accepted_asset);
    assert_eq!(restored.installed.as_ref(), Some(old));
    assert_eq!(restored.previous.as_ref(), Some(new));
    assert_eq!(
        fingerprint_installed(&layout.destination).unwrap(),
        verified
    );
    assert_eq!(
        Sha256Digest::from_bytes(fingerprint_installed(&layout.previous(&uuid)).unwrap()),
        new.fingerprint
    );
    assert!(registry.pending_intent().unwrap().is_none());
}
