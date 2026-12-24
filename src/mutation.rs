//! Explicit offline extension mutation and recovery coordination.

use std::ffi::OsStr;
use std::io::IsTerminal;
use std::path::Path;

use extstream::source::{ExtensionUuid, RepositoryUrl};
use extstream::state::{Registry, RegistryTransaction, Source};
use extstream::transaction::{self, Intent, Recovery};
use extstream::{github, gnome};

use super::{format_installed_identity, parse, prompt, report_package};

// A nonempty staging directory without a journal is not safe to reuse.
pub(super) fn require_empty_staging(path: &Path) -> Result<(), Box<dyn std::error::Error>> {
    if super::staging_nonempty(path)? {
        return Err(format!(
            "Unfinished staging at {path:?}; no journal was found. Stop other Extstream operations, inspect and preserve it, then move the intact directory outside all GNOME scan roots and managed workspace before retrying. Do not delete unknown files."
        )
        .into());
    }
    Ok(())
}

pub(super) fn install_source(
    uuid: &OsStr,
    update: bool,
    dry_run: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let uuid: ExtensionUuid = parse(uuid).ok_or("Invalid extension UUID")?;
    let major = operation_major(dry_run)?;
    let registry = if dry_run {
        Registry::open_default()?
    } else {
        Registry::open_default_write()?
    };
    if registry.pending_delivery(&uuid)?.is_some() {
        return Err("Native delivery pending; reconcile with update first".into());
    }
    if registry.pending_intent()?.is_some() {
        return Err("Pending transaction; inspect doctor before proceeding".into());
    }
    let source = registry
        .list()?
        .into_iter()
        .find(|source| source.uuid == uuid)
        .ok_or("UUID is not registered; add its upstream source first")?;
    let paths = gnome::ExtensionPaths::resolve(&uuid)?;
    let layout = paths.installation_layout(&uuid)?;
    layout.check_workspace(&uuid)?;
    require_empty_staging(&layout.staging(&uuid))?;
    let status = gnome::installed_status(&layout.destination, &uuid, source.installed.as_ref())?;
    println!("Installed identity: {status}");
    println!(
        "Recorded installation: {}",
        format_installed_identity(source.installed.as_ref())
    );
    println!("Previous tree location: {:?}", layout.previous(&uuid));
    let expected = if update {
        gnome::InstalledStatus::Matches
    } else {
        gnome::InstalledStatus::Absent
    };
    if status != expected {
        return Err("Installed files conflict with requested operation; inspect doctor".into());
    }
    check_operation_ownership(&paths, &uuid, dry_run, false)?;
    let mut checker = github::Checker::new();
    let target = if update {
        checker.recheck_pin(&source)?;
        let (repository, release) = checker.discover(&source.repository.url)?;
        github::update_target(&source, &repository, &release)?
    } else {
        source.clone()
    };
    checker.require_requests(if dry_run {
        5
    } else if source == target {
        8
    } else {
        11
    })?;
    let (verified, bytes) = checker.download_pin(&target, major)?;
    println!("Source: {}", target.repository.url);
    println!("Accepted baseline: {:?}", source.release_tag);
    println!("Verified candidate: {:?}", verified.release_tag);
    println!(
        "Asset: {:?}; release ID {}; asset ID {}; SHA-256: {}",
        verified.asset_name,
        target.accepted_asset.release_id,
        target.accepted_asset.asset_id,
        target.accepted_asset.digest
    );
    println!(
        "GNOME major: {major}; destination: {:?}",
        layout.destination
    );
    let _ = report_package(&verified.package);
    print_release_notes(verified.notes.as_deref(), &target.repository.url);
    if dry_run {
        println!("Dry run only; no extension files or tracking state changed.");
        println!("Session safety and transaction authorization are not established.");
        return Ok(());
    }
    println!("Extension code runs with your user privileges. Keep GNOME logged out.");
    if !prompt("Apply this verified release? [y/N] ")?.eq_ignore_ascii_case("y") {
        println!("Cancelled; no extension files changed.");
        return Ok(());
    }
    apply_verified(
        &registry,
        (&source, &target),
        (&verified, &bytes),
        &layout,
        ApplyContext {
            major,
            graphical: false,
            register: false,
            machine: false,
            reviewed_registered_only: false,
            reviewed_mode: None,
        },
        &mut checker,
    )
}

pub(super) struct ApplyContext {
    pub(super) major: u32,
    pub(super) graphical: bool,
    pub(super) register: bool,
    pub(super) machine: bool,
    pub(super) reviewed_registered_only: bool,
    pub(super) reviewed_mode: Option<bool>,
}

pub(super) enum FreshInstallModeError {
    Verification(Box<dyn std::error::Error>),
    Mode(Box<dyn std::error::Error>),
}

/// Finalize a newly installed source after verified package placement. The
/// installed identity is re-read before automatic permission can be granted.
pub(super) fn finalize_fresh_install_mode(
    registry: &Registry,
    source: &Source,
    layout: &gnome::InstallationLayout,
    automatic: bool,
) -> Result<(), FreshInstallModeError> {
    let installed = registry
        .list()
        .map_err(|error| FreshInstallModeError::Verification(Box::new(error)))?
        .into_iter()
        .find(|entry| entry.uuid == source.uuid)
        .ok_or_else(|| {
            FreshInstallModeError::Verification(
                "Installed source disappeared; review permission".into(),
            )
        })?;
    if installed.repository != source.repository
        || installed.asset_name != source.asset_name
        || installed.release_tag != source.release_tag
        || installed.accepted_asset != source.accepted_asset
        || installed.installed.as_ref().is_none_or(|entry| {
            entry.path != layout.destination || entry.asset != Some(source.accepted_asset)
        })
    {
        return Err(FreshInstallModeError::Verification(
            "Installed source changed; review automatic permission".into(),
        ));
    }

    // Match explicit mode changes: invalidate stale actions before writing
    // the per-source authorization.
    registry
        .recheck_tracking_directory()
        .map_err(|error| FreshInstallModeError::Mode(Box::new(error)))?;
    let session = registry
        .background()
        .map_err(|error| FreshInstallModeError::Mode(Box::new(error)))?;
    session
        .set_automatic_updates(&installed, automatic)
        .map_err(|error| FreshInstallModeError::Mode(Box::new(error)))
}

/// Shared verified preparation and durable placement. The graphical path is
/// deliberately restricted to an absent UUID, never a replacement.
pub(super) fn apply_verified(
    registry: &Registry,
    pins: (&Source, &Source),
    package: (&github::VerifiedRelease, &[u8]),
    layout: &gnome::InstallationLayout,
    context: ApplyContext,
    checker: &mut github::Checker,
) -> Result<(), Box<dyn std::error::Error>> {
    let ApplyContext {
        major,
        graphical,
        register,
        machine,
        reviewed_registered_only,
        reviewed_mode,
    } = context;
    let (source, target) = pins;
    let (verified, bytes) = package;
    let uuid = &source.uuid;
    registry.check_mutation_layout(layout)?;
    let guard = registry.transaction()?;
    guard.check_layout(layout)?;
    if machine {
        if guard.pending()?.is_some() {
            return Err("Pending transaction appeared; inspect extstream recover --dry-run".into());
        }
        let snapshot = registry.snapshot()?;
        let current = snapshot.sources().iter().find(|entry| entry.uuid == *uuid);
        let current_mode = current.map(|_| snapshot.automatic_updates(uuid));
        let repository_matches =
            reviewed_repository_matches(snapshot.sources(), source, reviewed_registered_only);
        if !repository_matches
            || current.is_some() != reviewed_registered_only
            || current_mode != reviewed_mode
        {
            return Err("Registered state or update mode changed; review the preview again".into());
        }
    }
    if register {
        if source != target
            || guard.pending()?.is_some()
            || registry.pending_delivery(uuid)?.is_some()
            || registry.list()?.iter().any(|current| &current.uuid == uuid)
        {
            return Err("Source or transaction changed; review installation again".into());
        }
    } else {
        ensure_current(registry, &guard, source)?;
        if registry.pending_delivery(uuid)?.is_some() {
            return Err("Native delivery pending; resolve it before installation".into());
        }
    }
    layout.check_workspace(uuid)?;
    require_empty_staging(&layout.staging(uuid))?;
    checker.require_requests(if source == target { 3 } else { 6 })?;
    if source != target {
        checker.recheck_pin(source)?;
    }
    checker.recheck_registered(target, verified.notes.as_deref())?;
    if graphical {
        authorize_fresh(uuid, layout, major)?;
    } else {
        authorize_layout(uuid, layout, major, false)?;
    }
    if register {
        // The fresh post-consent pin and host checks above protect both
        // registration and application while the same state lock is held.
        guard.check_layout(layout)?;
        guard.register(source.clone())?;
        // Partial registration is reported by the failure handler if needed.
    }
    layout.allocate(uuid)?;
    if graphical {
        authorize_fresh(uuid, layout, major)?;
    } else {
        authorize_layout(uuid, layout, major, false)?;
    }
    let intent = transaction::prepare_replacement(
        source,
        target,
        bytes,
        major,
        &layout.destination,
        &layout.staging(uuid),
        &layout.previous(uuid),
    )?;
    check_compatible_tree(&intent.candidate, uuid, major)?;
    if graphical {
        authorize_fresh(uuid, layout, major)?;
    } else {
        authorize_layout(uuid, layout, major, false)?;
    }
    transaction::begin(&guard, &intent)?;
    if graphical {
        // Fresh install uses RENAME_NOREPLACE in the existing transaction.
        // Once applied, only exact journal/registry bookkeeping is allowed;
        // do not attempt replacement or activation in a running Shell.
        authorize_fresh(uuid, layout, major)?;
        guard.check_layout(layout)?;
        if transaction::advance(&guard, true)? != Recovery::NotApplied {
            return Err("Unexpected fresh-install state; inspect recover --dry-run".into());
        }
        for _ in 0..3 {
            guard.check_layout(layout)?;
            if guard.pending()?.as_ref() != Some(&intent) {
                return Err("Pending transaction changed; inspect recovery".into());
            }
            match transaction::advance(&guard, false)? {
                Recovery::CommitRegistry => {}
                Recovery::Finish => {
                    if !machine {
                        println!(
                            "Installed: {} {}. Settings unchanged.",
                            super::tracking::terminal_text(&verified.package.name),
                            super::tracking::terminal_text(&source.release_tag)
                        );
                        println!(
                            "Log out and back in, then enable the extension in GNOME Extensions."
                        );
                    }
                    return Ok(());
                }
                _ => {
                    return Err(
                        "Fresh installation needs recovery; inspect recover --dry-run".into(),
                    );
                }
            }
        }
        return Err("Installation incomplete; inspect recover --dry-run".into());
    }
    complete_transaction(&guard, &intent, layout, major)
}

fn reviewed_repository_matches(
    sources: &[Source],
    reviewed: &Source,
    registered_only: bool,
) -> bool {
    let matching: Vec<_> = sources
        .iter()
        .filter(|entry| entry.repository.url == reviewed.repository.url)
        .collect();
    if registered_only {
        matching.len() == 1 && matching[0] == reviewed
    } else {
        matching.is_empty()
    }
}

pub(super) fn authorize_fresh(
    uuid: &ExtensionUuid,
    layout: &gnome::InstallationLayout,
    major: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    if gnome::graphical_major()? != major {
        return Err("GNOME major changed".into());
    }
    let paths = gnome::ExtensionPaths::resolve(uuid)?;
    if paths.installation_layout(uuid)? != *layout {
        return Err("Installation layout changed".into());
    }
    layout.check_workspace(uuid)?;
    let running = gnome::running_extension(uuid)?;
    if running.is_some()
        || gnome::installed_status(&layout.destination, uuid, None)?
            != gnome::InstalledStatus::Absent
    {
        return Err(
            "Extension already exists or is known to Shell; refusing a fresh install".into(),
        );
    }
    gnome::check_ownership(&paths, gnome::catalog_status(uuid), Ok(running), false)?;
    if gnome::graphical_major()? != major || gnome::running_extension(uuid)?.is_some() {
        return Err("GNOME session or extension state changed".into());
    }
    Ok(())
}

/// One URL, one explicit approval. New local files can be placed safely
/// during Wayland without forcing a logout; Shell owns later recognition.
pub(super) fn install_url(url: &OsStr, dry_run: bool) -> Result<(), Box<dyn std::error::Error>> {
    let requested: RepositoryUrl = parse(url).ok_or("Invalid GitHub repository URL")?;
    println!("Install from {requested}");
    let result = install_requested(url, &requested, dry_run, None, None);
    if let Err(error) = &result {
        eprintln!("Installation from {requested} did not complete.");
        report_install_failure(&requested, None, dry_run, error.as_ref());
    }
    result
}

/// A UUID selects one registered source even when several extensions share a
/// repository. In a graphical session this reuses the URL guided workflow;
/// outside it the legacy offline UUID path remains available.
pub(super) fn install_registered_uuid(
    uuid: &OsStr,
    dry_run: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let uuid: extstream::source::ExtensionUuid =
        super::parse(uuid).ok_or("Invalid extension UUID")?;
    let registry = Registry::open_default()?;
    let source = registry
        .list()?
        .into_iter()
        .find(|source| source.uuid == uuid)
        .ok_or("UUID is not registered; use install with its upstream URL first")?;
    let url = source.repository.url.to_string();
    let result = install_requested(
        OsStr::new(&url),
        &source.repository.url,
        dry_run,
        Some(&uuid),
        Some(&source),
    );
    if let Err(error) = &result {
        eprintln!("Installation for {uuid} did not complete.");
        report_install_failure(
            &source.repository.url,
            Some(&source),
            dry_run,
            error.as_ref(),
        );
    }
    result
}

// Re-observe the registry after an error rather than assuming that all
// previously completed steps were rolled back. Never reconcile here.
fn report_install_failure(
    requested: &RepositoryUrl,
    selected: Option<&Source>,
    dry_run: bool,
    error: &(dyn std::error::Error + 'static),
) {
    if let Some(source) = selected {
        eprintln!(
            "Selected UUID {} accepted pin {:?} / {:?} (release {}, asset {}).",
            source.uuid,
            source.release_tag,
            source.asset_name,
            source.accepted_asset.release_id,
            source.accepted_asset.asset_id
        );
    }
    let observed = (|| -> Result<_, Box<dyn std::error::Error>> {
        let registry = Registry::open_default()?;
        Ok((registry.snapshot()?, registry.pending_intent()?))
    })();
    let Ok((snapshot, intent)) = observed else {
        eprintln!(
            "Local outcome could not be established; inspect extstream doctor before retrying."
        );
        return;
    };
    if intent.is_some() {
        eprintln!(
            "A transaction is recorded. Inspect extstream recover --dry-run; preserve all files."
        );
        return;
    }
    let mut matching = snapshot
        .sources()
        .iter()
        .filter(|source| &source.repository.url == requested)
        .peekable();
    if matching.peek().is_none() {
        eprintln!(
            "No matching source is recorded. This does not establish the state of untracked files."
        );
    }
    let mut pending = false;
    let mut uuid = None;
    let mut count = 0;
    for source in matching {
        count += 1;
        uuid = Some(&source.uuid);
        eprintln!(
            "{}: tracking recorded at {:?}; {}.",
            source.uuid,
            source.release_tag,
            if source.installed.is_some() {
                "installation recorded (not a live verification)"
            } else {
                "registration only (local files not verified)"
            }
        );
        eprintln!(
            "  Recorded update mode: {}.",
            if snapshot.automatic_updates(&source.uuid) {
                "auto"
            } else {
                "notify"
            }
        );
        if let Some(record) = snapshot.pending_delivery(&source.uuid) {
            pending = true;
            eprintln!(
                "  Delivery {:?} recorded; not confirmed installed.",
                record.target.release_tag
            );
        }
    }
    if pending {
        eprintln!("Inspect extstream doctor before attempting another delivery.");
        return;
    }
    if let Some(cause) = error.downcast_ref::<github::DiscoveryError>() {
        match cause {
            github::DiscoveryError::RateLimited { .. }
            | github::DiscoveryError::InsufficientQuota { .. }
            | github::DiscoveryError::BudgetExhausted
            | github::DiscoveryError::Network(_)
            | github::DiscoveryError::AssetTransport
            | github::DiscoveryError::Http(408 | 500..=599) => {
                let command = selected.map_or_else(
                    || format!("extstream install {requested}"),
                    |source| format!("extstream install {}", source.uuid),
                );
                let preview = if dry_run { " --dry-run" } else { "" };
                eprintln!("After the reported problem clears, retry: {command}{preview}");
                return;
            }
            github::DiscoveryError::Http(401) => {
                eprintln!("Check the optional EXTSTREAM_GITHUB_TOKEN configuration.");
                return;
            }
            github::DiscoveryError::Http(403) => {
                eprintln!("Check repository access and GitHub restrictions before retrying.");
                return;
            }
            github::DiscoveryError::Http(404) => {
                eprintln!(
                    "Check whether the repository or requested resource is still public: {requested}"
                );
                return;
            }
            github::DiscoveryError::LatestReleaseUnavailable => {
                eprintln!(
                    "Check whether the publisher provides a public stable release: {requested}/releases"
                );
                return;
            }
            github::DiscoveryError::Package(_) => {
                eprintln!(
                    "Review the compatible published ZIP and SHA-256 at {requested}/releases."
                );
                return;
            }
            _ => {}
        }
    }
    if count == 1
        && let Some(uuid) = uuid
    {
        eprintln!("Inspect extstream doctor {uuid} before retrying.");
    } else {
        eprintln!(
            "Review the reported problem; inspect extstream doctor if local files may be involved."
        );
    }
}

fn install_requested(
    url: &OsStr,
    requested: &RepositoryUrl,
    dry_run: bool,
    selected_uuid: Option<&extstream::source::ExtensionUuid>,
    expected_source: Option<&Source>,
) -> Result<(), Box<dyn std::error::Error>> {
    let registry = if dry_run {
        Registry::open_default()?
    } else {
        Registry::open_default_write()?
    };
    let snapshot = registry.snapshot()?;
    let matching: Vec<_> = snapshot
        .sources()
        .iter()
        .filter(|source| &source.repository.url == requested)
        .filter(|source| selected_uuid.is_none_or(|uuid| &source.uuid == uuid))
        .collect();
    if let Some(expected) = expected_source {
        match matching.as_slice() {
            [current] if *current == expected => {}
            _ => {
                return Err(
                    "Selected UUID source or accepted pin changed; review the registered source again"
                        .into(),
                );
            }
        }
    }
    for source in &matching {
        // A single registered-only source gets a more useful resume message
        // below, rather than repeating internal registry status and UUID.
        if matching.len() == 1
            && source.installed.is_none()
            && snapshot.pending_delivery(&source.uuid).is_none()
            && !dry_run
        {
            continue;
        }
        println!(
            "{}: {}; accepted release {:?}; update mode: {}. Remote status not yet checked.",
            source.uuid,
            if source.installed.is_some() {
                "recorded installation"
            } else {
                "registered only"
            },
            source.release_tag,
            if snapshot.automatic_updates(&source.uuid) {
                "auto"
            } else {
                "notify"
            }
        );
        if let Some(record) = snapshot.pending_delivery(&source.uuid) {
            println!(
                "  Recorded delivery: {:?}; installation not yet confirmed.",
                record.target.release_tag
            );
        }
    }
    if registry.pending_intent()?.is_some() {
        return Err("Pending transaction; inspect recover --dry-run".into());
    }
    // A URL may track more than one distinct extension. Never choose one
    // of several recorded UUIDs implicitly.
    if let [source] = matching.as_slice()
        && let Some(record) = registry.pending_delivery(&source.uuid)?
    {
        super::update::report_pending(&registry, &record, dry_run)?;
        if !dry_run {
            if gnome::shell_version().is_ok() {
                super::setup::offer_updates();
            } else {
                println!("Scheduled updates not checked here; use the normal GNOME session.");
            }
        }
        return Ok(());
    }
    // A registered source plus a trusted, unmanaged local tree can be adopted
    // without contacting GitHub. Keep this local choice ahead of discovery.
    let graphical = gnome::shell_version().is_ok();
    let major = if graphical {
        gnome::graphical_major()?
    } else {
        gnome::offline_major()?
    };
    let mut checker = github::Checker::new();
    let mut replace_after_verification = false;
    if let [source] = matching.as_slice()
        && source.installed.is_none()
        && graphical
    {
        let uuid = &source.uuid;
        let paths = gnome::ExtensionPaths::resolve(uuid)?;
        let layout = paths.installation_layout(uuid)?;
        layout.check_workspace(uuid)?;
        if gnome::installed_status(&layout.destination, uuid, None)?
            == gnome::InstalledStatus::Unmanaged
        {
            let identity = gnome::adoption_snapshot(uuid)?;
            if dry_run {
                println!(
                    "Existing files can be adopted locally; provenance will remain unverified."
                );
                println!("Dry run only; no GitHub request or local change.");
                return Ok(());
            }
            println!(
                "Registered source: {}; accepted pin: {:?}",
                source.repository.url, source.release_tag
            );
            println!("Local files are NOT verified to originate from this release.");
            println!("  y: keep existing files and adopt for tracking (no GitHub request)");
            println!("  r: verify and offer eligible replacement");
            println!("  n or Enter: cancel");
            match prompt("Choose [y/r/N] ")?.to_ascii_lowercase().as_str() {
                "y" => {
                    if gnome::graphical_major()? != major
                        || gnome::adoption_snapshot(uuid)? != identity
                    {
                        return Err(
                            "GNOME session or installed snapshot changed; review again".into()
                        );
                    }
                    if registry.pending_delivery(uuid)?.is_some()
                        || registry.pending_intent()?.is_some()
                    {
                        return Err(
                            "Pending transaction or delivery; inspect doctor before adoption"
                                .into(),
                        );
                    }
                    registry.recheck_tracking_directory()?;
                    registry.adopt(source, identity)?;
                    println!(
                        "Existing files adopted; release provenance remains unverified. No files/settings changed; automatic updates remain disabled."
                    );
                    println!(
                        "Next: extstream update {uuid} --dry-run, then extstream update {uuid} to approve a verified release."
                    );
                    println!("Scheduling unchanged; no timer was enabled.");
                    return Ok(());
                }
                "r" => replace_after_verification = true,
                _ => {
                    println!("Cancelled; no source or extension files changed.");
                    return Ok(());
                }
            }
        }
    }
    if let [source] = matching.as_slice()
        && source.installed.is_some()
    {
        let uuid = &source.uuid;
        let paths = gnome::ExtensionPaths::resolve(uuid)?;
        let layout = paths.installation_layout(uuid)?;
        layout.check_workspace(uuid)?;
        if gnome::installed_status(&layout.destination, uuid, source.installed.as_ref())?
            != gnome::InstalledStatus::Matches
        {
            return Err("Installed files differ from the record; inspect extstream doctor".into());
        }
        // Discover metadata only. For an unchanged verified installation,
        // the recorded fingerprint and exact release identity suffice to
        // report status; a fresh archive is not needed for a no-op.
        println!("Checking the latest published release...");
        let (repository, release) = checker.discover(requested)?;
        let status = github::classify_check(source, &repository, &release);
        if status == github::CheckStatus::Unchanged && source.has_verified_baseline() {
            if gnome::catalog_status(uuid)? == gnome::CatalogStatus::Listed {
                return Err("UUID is listed in the official GNOME catalog; use the official update mechanism".into());
            }
            println!("Already managed: {uuid}. Recorded verified release is current.");
            if !dry_run {
                if graphical {
                    super::setup::offer_updates();
                } else {
                    println!("Scheduled updates not checked here; use the normal GNOME session.");
                }
            }
            return Ok(());
        }
        if graphical {
            let target = github::update_target(source, &repository, &release).map_err(|error| {
                format!("{uuid}: {status}; {error}. Inspect extstream check {uuid}.")
            })?;
            return super::update::guided_candidate(
                &registry,
                source,
                target,
                major,
                dry_run,
                &mut checker,
            );
        }
        return Err(format!(
            "{uuid}: {status}; review extstream update {uuid} --dry-run in the supported GNOME session."
        )
        .into());
    }
    let (proposed, verified, bytes) = if let [source] = matching.as_slice()
        && source.installed.is_none()
    {
        // Resume only the recorded pin, not a potentially changed latest
        // release. The package and subsequent consent are freshly verified.
        println!(
            "Continue registered release {} (not yet installed; latest release not checked).",
            super::tracking::terminal_text(&source.release_tag)
        );
        println!("Downloading and verifying the approved package...");
        checker.require_requests(if dry_run { 5 } else { 8 })?;
        let (verified, bytes) = checker.download_pin(source, major)?;
        super::tracking::report_candidate(
            &source.repository,
            &verified,
            &source.accepted_asset,
            dry_run,
        );
        ((*source).clone(), verified, bytes)
    } else {
        let Some(discovered) = super::tracking::discover_source(url, major, &mut checker, dry_run)?
        else {
            return Ok(());
        };
        discovered
    };
    let current = registry
        .list()?
        .into_iter()
        .find(|source| source.uuid == proposed.uuid);
    if current.as_ref().is_some_and(|source| {
        source.repository != proposed.repository
            || source.asset_name != proposed.asset_name
            || source.release_tag != proposed.release_tag
            || source.accepted_asset != proposed.accepted_asset
    }) {
        if let Some(existing) = &current
            && existing.repository == proposed.repository
            && existing.asset_name == proposed.asset_name
        {
            let uuid = &existing.uuid;
            if existing.installed.is_some() {
                return Err(format!(
                    "{uuid} is already managed with a different release or asset identity. Review with extstream check {uuid}; use extstream update {uuid} --dry-run, then extstream update {uuid} if appropriate."
                )
                .into());
            }
            return Err(format!(
                "{uuid} is registered but not installed, and the selected release identity differs from its accepted pin. No source changed; inspect extstream list before retrying."
            )
            .into());
        }
        return Err("UUID already registered with a different source or ZIP name; inspect extstream list. No source changed.".into());
    }
    let source = current.as_ref().unwrap_or(&proposed);
    let uuid = &source.uuid;
    let paths = gnome::ExtensionPaths::resolve(uuid)?;
    let layout = paths.installation_layout(uuid)?;
    layout.check_workspace(uuid)?;
    let status = gnome::installed_status(&layout.destination, uuid, source.installed.as_ref())?;
    match status {
        gnome::InstalledStatus::Matches => {
            println!("Already managed: {uuid}. Review extstream update {uuid} --dry-run.");
            if !dry_run {
                if graphical {
                    super::setup::offer_updates();
                } else {
                    println!("Scheduled updates not checked here; use the normal GNOME session.");
                }
            }
            return Ok(());
        }
        gnome::InstalledStatus::Unmanaged if graphical => {
            let identity = gnome::adoption_snapshot(uuid)?;
            println!("Already installed: {:?} ({uuid})", verified.package.name);
            println!("Local files are NOT verified to originate from this release.");
            let downgrade =
                replacement_downgrade(&identity.path, uuid, &verified, &source.release_tag)?;
            if dry_run {
                println!(
                    "Dry run: existing files can be adopted or, if eligible, replaced by native delivery; no changes."
                );
                return Ok(());
            }
            let replace = if replace_after_verification {
                if downgrade {
                    return Err(
                        "Replacement is no longer eligible; review the current release and local files again"
                            .into(),
                    );
                }
                true
            } else {
                println!("  y: keep existing files and start tracking");
                if !downgrade {
                    println!(
                        "  r: start tracking and queue the verified release for the next GNOME login"
                    );
                    println!(
                        "     GNOME replaces the existing files without creating a rollback backup."
                    );
                }
                println!("  n or Enter: cancel");
                match prompt("Choose [y/r/N] ")?.to_ascii_lowercase().as_str() {
                    "y" => false,
                    "r" if !downgrade => true,
                    _ => {
                        println!("Cancelled; no source or extension files changed.");
                        return Ok(());
                    }
                }
            };
            if replace {
                let mut adopted = source.clone();
                adopted.installed = Some(identity.clone());
                super::update::authorize(&adopted, &layout, major)?;
            }
            checker.require_requests(if replace { 6 } else { 3 })?;
            checker.recheck_registered(source, verified.notes.as_deref())?;
            if gnome::graphical_major()? != major || gnome::adoption_snapshot(uuid)? != identity {
                return Err("GNOME session or installed snapshot changed; review again".into());
            }
            registry.recheck_tracking_directory()?;
            if replace {
                println!(
                    "This queues a verified package for GNOME to ingest at a later Shell startup. GNOME ingestion is not transactional and creates no rollback backup; the local snapshot will be replaced, and Extstream cannot restore it after ingestion."
                );
                println!(
                    "Target: {} {:?}; source: {}",
                    uuid, verified.release_tag, source.repository.url
                );
                println!(
                    "Current local snapshot: {}; its release provenance remains unverified.",
                    identity.fingerprint
                );
                if !prompt(
                    "Adopt this local snapshot and deliver the verified replacement? [y/N] ",
                )?
                .eq_ignore_ascii_case("y")
                {
                    println!(
                        "Cancelled; registry, update queue, installed files and settings are unchanged."
                    );
                    return Ok(());
                }
                // Consent is followed by a fresh local/host check here; publish_verified
                // repeats pin and authorization checks immediately before queueing.
                if gnome::graphical_major()? != major || gnome::adoption_snapshot(uuid)? != identity
                {
                    return Err(
                        "GNOME session or installed snapshot changed after consent; review again"
                            .into(),
                    );
                }
            }
            if current.is_some() {
                registry.adopt(source, identity.clone())?;
            } else {
                registry.register_adopted(source.clone(), identity.clone())?;
            }
            println!(
                "Existing files adopted for tracking; no extension files or settings changed."
            );
            if replace {
                let mut adopted = source.clone();
                adopted.installed = Some(identity);
                println!(
                    "Update mode: notify; automatic delivery remains blocked until verified application."
                );
                return super::update::deliver_adopted(
                    &registry,
                    &adopted,
                    (&verified, &bytes),
                    (&layout, major),
                    &mut checker,
                );
            }
            println!(
                "Update mode: notify. Automatic delivery is blocked until the installed files have a verified release identity."
            );
            super::setup::offer_updates();
            return Ok(());
        }
        gnome::InstalledStatus::Absent => {}
        _ => return Err("Installed files conflict with installation; inspect doctor".into()),
    }
    require_empty_staging(&layout.staging(uuid))?;
    if graphical {
        authorize_fresh(uuid, &layout, major)?;
    } else {
        authorize_layout(uuid, &layout, major, false)?;
    }
    if dry_run {
        print_release_notes(verified.notes.as_deref(), &source.repository.url);
        println!("Dry run: verified source and fresh installation candidate; no changes.");
        return Ok(());
    }
    if let Some(notes) = verified
        .notes
        .as_deref()
        .filter(|notes| !notes.trim().is_empty())
    {
        let (lines, truncated) = install_notes_excerpt(notes);
        println!("Release notes (untrusted upstream text):");
        for line in lines {
            println!("  | {line}");
        }
        if truncated {
            println!("  [Excerpt truncated]");
        }
        println!("Full notes: {}/releases", source.repository.url);
    }
    println!();
    println!("Only install extensions from sources you trust; they run with your privileges.");
    println!("GNOME-managed updates create no new Extstream rollback backup.");
    println!("  y: install; notify me about updates (recommended)");
    println!(
        "  a: install; automatic compatible stable updates from this exact source, no further prompts"
    );
    println!("  n or Enter: cancel");
    println!("Details and checksum: install --dry-run.");
    let automatic = match prompt("Trust this source and install? [y/a/N] ")?
        .to_ascii_lowercase()
        .as_str()
    {
        "y" => false,
        "a" => true,
        _ => {
            println!("Cancelled; no source or extension files changed.");
            return Ok(());
        }
    };
    // Registration is now inside the same state lock and after the final
    // fresh pin check. No duplicate remote check or avoidable quota failure
    // after registration. A subsequent local failure may retain the pin.
    println!(
        "Installing {} {}...",
        super::tracking::terminal_text(&verified.package.name),
        super::tracking::terminal_text(&source.release_tag)
    );
    checker.require_requests(3)?;
    apply_verified(
        &registry,
        (source, source),
        (&verified, &bytes),
        &layout,
        ApplyContext {
            major,
            graphical,
            register: current.is_none(),
            machine: false,
            reviewed_registered_only: false,
            reviewed_mode: None,
        },
        &mut checker,
    )?;
    if let Err(error) = finalize_fresh_install_mode(&registry, source, &layout, automatic) {
        match error {
            FreshInstallModeError::Verification(error) => return Err(error),
            FreshInstallModeError::Mode(error) => {
                eprintln!(
                    "Installation completed, but the requested update mode could not be confirmed: {error}"
                );
                eprintln!(
                    "Inspect extstream list before setting the desired mode with extstream mode {uuid} {}.",
                    if automatic { "auto" } else { "notify" }
                );
                return Err(error);
            }
        }
    }
    println!(
        "Update mode: {}.",
        if automatic { "auto" } else { "notify" }
    );
    if graphical {
        super::setup::offer_updates();
    } else {
        println!("Scheduled updates not configured here; use the normal GNOME session.");
    }
    Ok(())
}

pub(super) fn replacement_downgrade(
    path: &Path,
    uuid: &ExtensionUuid,
    verified: &github::VerifiedRelease,
    tag: &str,
) -> Result<bool, Box<dyn std::error::Error>> {
    let metadata = gnome::installed_metadata(path, uuid)?;
    let local = metadata
        .version
        .as_ref()
        .and_then(serde_json::Number::as_u64);
    let candidate = verified
        .package
        .version
        .as_ref()
        .and_then(serde_json::Number::as_u64);
    let label =
        |value: Option<&str>| value.map(|value| value.chars().take(160).collect::<String>());
    println!(
        "Local metadata version: {:?} ({:?}); proposed release: {:?}, metadata version: {:?} ({:?}).",
        label(metadata.version_name.as_deref()),
        metadata.version,
        tag,
        label(verified.package.version_name.as_deref()),
        verified.package.version
    );
    let downgrade = matches!((local, candidate), (Some(old), Some(new)) if new < old);
    if downgrade {
        println!("Replacement refused: the package declares an older numeric extension version.");
    } else {
        println!(
            "Local provenance is unknown; replacement may change or downgrade the installed code."
        );
    }
    Ok(downgrade)
}

// A small literal excerpt for routine installation. Never allow upstream
// text to emit terminal controls or masquerade as an Extstream prompt.
fn install_notes_excerpt(notes: &str) -> (Vec<String>, bool) {
    const MAX_LINES: usize = 6;
    const MAX_CHARS: usize = 160;
    let mut result = Vec::new();
    let mut truncated = false;
    for line in notes.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if result.len() == MAX_LINES {
            truncated = true;
            break;
        }
        // Common Markdown headings and bullets only. All other text is literal.
        let line = line.strip_prefix("## ").unwrap_or(line);
        let (prefix, line) = match line.strip_prefix("* ") {
            Some(item) => ("- ", item),
            None => ("", line),
        };
        let mut chars = line.chars();
        let excerpt: String = chars.by_ref().take(MAX_CHARS).collect();
        let shortened = chars.next().is_some();
        truncated |= shortened;
        let mut safe = format!("{prefix}{}", super::tracking::terminal_text(&excerpt));
        if shortened {
            safe.push('…');
        }
        result.push(safe);
    }
    (result, truncated)
}

const MAX_RELEASE_NOTE_LINES: usize = 100;
const MAX_RELEASE_NOTE_LINE_CHARS: usize = 300;
const MAX_RELEASE_NOTE_INPUT_BYTES: usize = 30_000;
const MAX_RENDERED_RELEASE_NOTES_BYTES: usize = 128 * 1024;
const RELEASE_NOTE_PREFIX: &str = "  │ ";
const TINY_RELEASE_NOTE_PREFIX: &str = " ";
const MIN_MARKDOWN_WIDTH: usize = 24;

fn render_release_notes(notes: &str, color: bool, width: Option<usize>) -> (String, bool) {
    let mut sanitized = String::new();
    let mut truncated = false;
    for (index, line) in notes.lines().enumerate() {
        if index == MAX_RELEASE_NOTE_LINES {
            truncated = true;
            break;
        }
        let mut chars = line.chars();
        let excerpt: String = chars.by_ref().take(MAX_RELEASE_NOTE_LINE_CHARS).collect();
        truncated |= chars.next().is_some();
        let safe = super::tracking::terminal_text(&excerpt);
        let remaining = MAX_RELEASE_NOTE_INPUT_BYTES.saturating_sub(sanitized.len());
        if safe.len() > remaining {
            let mut end = remaining.min(safe.len());
            while !safe.is_char_boundary(end) {
                end -= 1;
            }
            sanitized.push_str(&safe[..end]);
            truncated = true;
            break;
        }
        sanitized.push_str(&safe);
        sanitized.push('\n');
        if sanitized.len() >= MAX_RELEASE_NOTE_INPUT_BYTES {
            truncated = true;
            break;
        }
    }

    let Some(width) = width.filter(|width| *width >= MIN_MARKDOWN_WIDTH) else {
        let (rendered, overflow) = plain_release_note_wrap(&sanitized, width.unwrap_or(80));
        return (rendered, truncated || overflow);
    };
    let content_width =
        width.saturating_sub(unicode_width::UnicodeWidthStr::width(RELEASE_NOTE_PREFIX));
    if content_width < MIN_MARKDOWN_WIDTH {
        let (rendered, overflow) = plain_release_note_wrap(&sanitized, width);
        return (rendered, truncated || overflow);
    }
    let skin = if color {
        termimad::MadSkin::default()
    } else {
        termimad::MadSkin::no_style()
    };
    let rendered = skin
        .text(&sanitized, Some(content_width.min(100)))
        .to_string();
    if rendered.len() <= MAX_RENDERED_RELEASE_NOTES_BYTES {
        return (rendered, truncated);
    }

    // A pathological table or formatting pattern can expand substantially.
    // Fall back to the already bounded and sanitized source in that case.
    let (rendered, _) = plain_release_note_wrap(&sanitized, width);
    (rendered, true)
}

fn plain_release_note_wrap(text: &str, terminal_width: usize) -> (String, bool) {
    let prefix_width = unicode_width::UnicodeWidthStr::width(release_note_prefix(terminal_width));
    let content_width = terminal_width.saturating_sub(prefix_width).max(1);
    let mut output = String::new();
    let mut truncated = false;
    let append = |output: &mut String, value: &str, truncated: &mut bool| {
        let remaining = MAX_RENDERED_RELEASE_NOTES_BYTES.saturating_sub(output.len());
        if value.len() <= remaining {
            output.push_str(value);
        } else {
            let mut end = remaining.min(value.len());
            while !value.is_char_boundary(end) {
                end -= 1;
            }
            output.push_str(&value[..end]);
            *truncated = true;
        }
    };
    for source_line in text.lines() {
        if source_line.is_empty() {
            append(&mut output, "\n", &mut truncated);
            if truncated {
                break;
            }
            continue;
        }
        let source_indent: String = source_line
            .chars()
            .take_while(|c| c.is_whitespace())
            .collect();
        let indent_width = unicode_width::UnicodeWidthStr::width(source_indent.as_str())
            .min(content_width.saturating_sub(2));
        // Recreate only the capped display indentation. Retaining the original
        // whitespace here defeats both the terminal width and output bound.
        let indent = " ".repeat(indent_width);
        let mut line = indent.clone();
        let mut line_width = indent_width;
        let mut has_word = false;
        for word in source_line[source_indent.len()..].split_whitespace() {
            let word_width = unicode_width::UnicodeWidthStr::width(word);
            if word_width > content_width.saturating_sub(indent_width) {
                if has_word {
                    append(&mut output, line.trim_end(), &mut truncated);
                    append(&mut output, "\n", &mut truncated);
                    if truncated {
                        break;
                    }
                    line.clone_from(&indent);
                    line_width = indent_width;
                    has_word = false;
                }
                for character in word.chars() {
                    let character_width =
                        unicode_width::UnicodeWidthChar::width(character).unwrap_or(0);
                    if line_width + character_width > content_width && has_word {
                        append(&mut output, line.trim_end(), &mut truncated);
                        append(&mut output, "\n", &mut truncated);
                        if truncated {
                            break;
                        }
                        line.clone_from(&indent);
                        line_width = indent_width;
                    }
                    if character_width > content_width.saturating_sub(indent_width) {
                        line.push('?');
                        line_width += 1;
                        has_word = true;
                        continue;
                    }
                    line.push(character);
                    line_width += character_width;
                    has_word = true;
                }
                if truncated {
                    break;
                }
                continue;
            }
            if has_word && line_width + 1 + word_width > content_width {
                append(&mut output, line.trim_end(), &mut truncated);
                append(&mut output, "\n", &mut truncated);
                if truncated {
                    break;
                }
                line.clone_from(&indent);
                line_width = indent_width;
                has_word = false;
            }
            if has_word {
                line.push(' ');
                line_width += 1;
            }
            line.push_str(word);
            line_width += word_width;
            has_word = true;
        }
        if truncated {
            break;
        }
        append(&mut output, line.trim_end(), &mut truncated);
        append(&mut output, "\n", &mut truncated);
        if truncated {
            break;
        }
    }
    (output, truncated)
}

fn release_note_prefix(width: usize) -> &'static str {
    if width <= 1 {
        ""
    } else if width <= 4 {
        TINY_RELEASE_NOTE_PREFIX
    } else {
        RELEASE_NOTE_PREFIX
    }
}

fn release_notes_color(is_terminal: bool, no_color: bool) -> bool {
    is_terminal && !no_color
}

fn release_notes_width(is_terminal: bool, detected_width: usize) -> Option<usize> {
    (is_terminal && detected_width > 0).then_some(detected_width)
}

pub(super) fn print_release_notes(notes: Option<&str>, repository_url: &RepositoryUrl) {
    let Some(notes) = notes.filter(|notes| !notes.trim().is_empty()) else {
        println!("No release notes supplied.");
        println!("Full release notes: {repository_url}/releases");
        return;
    };
    let color = release_notes_color(
        std::io::stdout().is_terminal(),
        std::env::var_os("NO_COLOR").is_some(),
    );
    let width = release_notes_width(
        std::io::stdout().is_terminal(),
        termimad::terminal_size().0 as usize,
    );
    let (rendered, truncated) = render_release_notes(notes, color, width);
    println!("Release notes (upstream, untrusted Markdown):");
    for line in rendered.lines() {
        println!("{}{line}", release_note_prefix(width.unwrap_or(80)));
    }
    if truncated {
        println!("Notes truncated; review the full upstream release before approving.");
    }
    println!("Full release notes: {repository_url}/releases");
}

pub(super) fn rollback_source(
    uuid: &OsStr,
    dry_run: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let uuid: ExtensionUuid = parse(uuid).ok_or("Invalid extension UUID")?;
    let major = operation_major(dry_run)?;
    let registry = if dry_run {
        Registry::open_default()?
    } else {
        Registry::open_default_write()?
    };
    if registry.pending_delivery(&uuid)?.is_some() {
        return Err("Native delivery pending; reconcile with update first".into());
    }
    if registry.pending_intent()?.is_some() {
        return Err("Pending transaction; inspect recover --dry-run".into());
    }
    let source = registry
        .list()?
        .into_iter()
        .find(|source| source.uuid == uuid)
        .ok_or("UUID is not registered")?;
    let paths = gnome::ExtensionPaths::resolve(&uuid)?;
    let layout = paths.installation_layout(&uuid)?;
    layout.check_workspace(&uuid)?;
    if !source
        .installed
        .as_ref()
        .is_some_and(|installed| installed.path == layout.destination)
    {
        return Err("Recorded destination differs from authorized layout".into());
    }
    check_operation_ownership(&paths, &uuid, dry_run, true)?;
    let previous = layout.previous(&uuid);
    if source.previous.as_ref().is_some_and(|backup| {
        source
            .installed
            .as_ref()
            .is_some_and(|installed| installed.fingerprint == backup.fingerprint)
    }) {
        return Err(
            "Recorded backup has identical installed contents; rollback would not change files. Backup preserved."
                .into(),
        );
    }
    check_compatible_tree(&previous, &uuid, major)?;
    let intent = extstream::transaction::rollback_intent(
        &source,
        &layout.staging(&uuid).join("candidate"),
        &previous,
    )?;
    println!(
        "Current: {}",
        format_installed_identity(intent.before.installed.as_ref())
    );
    println!(
        "Rollback target: {}",
        format_installed_identity(intent.after.installed.as_ref())
    );
    if dry_run {
        println!("Dry run only; no extension files or tracking state changed.");
        return Ok(());
    }
    println!(
        "Rollback may proceed if remote catalog status is unknown; known listings still block it."
    );
    if !prompt("Exchange the installed and previous trees? [y/N] ")?.eq_ignore_ascii_case("y") {
        println!("Cancelled; no extension files changed.");
        return Ok(());
    }
    registry.check_mutation_layout(&layout)?;
    let guard = registry.transaction()?;
    guard.check_layout(&layout)?;
    ensure_current(&registry, &guard, &source)?;
    authorize_layout(&uuid, &layout, major, true)?;
    transaction::begin(&guard, &intent)?;
    complete_transaction(&guard, &intent, &layout, major)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RecoveryMode {
    Inspect,
    Resume,
    Abort,
}

pub(super) fn recover_source(mode: RecoveryMode) -> Result<(), Box<dyn std::error::Error>> {
    let registry = if mode == RecoveryMode::Inspect {
        Registry::open_default()?
    } else {
        Registry::open_default_write()?
    };
    let Some(intent) = registry.pending_intent()? else {
        println!("No pending transaction.");
        return Ok(());
    };
    let uuid = &intent.before.uuid;
    let paths = gnome::ExtensionPaths::resolve(uuid)?;
    let layout = if mode == RecoveryMode::Resume {
        paths.installation_layout(uuid)?
    } else {
        paths.bookkeeping_layout(uuid)?
    };
    layout.check_workspace(uuid)?;
    if intent
        .after
        .installed
        .as_ref()
        .is_none_or(|installed| installed.path != layout.destination)
        || intent.candidate != layout.staging(uuid).join("candidate")
        || intent.previous != layout.previous(uuid)
    {
        return Err("Recorded transaction paths conflict with current layout".into());
    }
    let action = extstream::transaction::inspect_recovery(&registry, &intent)?;
    println!("Pending transaction: {uuid} ({:?})", intent.operation);
    println!("Destination: {:?}", layout.destination);
    println!("Candidate: {:?}", intent.candidate);
    println!("Previous: {:?}", intent.previous);
    println!("Observed recovery state: {action:?}");
    println!("Source: {}", intent.after.repository.url);
    println!(
        "Repository ID: {}; owner ID: {}",
        intent.after.repository.repository_id, intent.after.repository.owner_id
    );
    println!(
        "Before: {}",
        format_installed_identity(intent.before.installed.as_ref())
    );
    println!(
        "Target: {}",
        format_installed_identity(intent.after.installed.as_ref())
    );
    if action == Recovery::Conflict {
        return Err("Transaction identity conflict; preserve all trees".into());
    }
    if action == Recovery::NotApplied {
        if let Err(error) = paths.installation_layout(uuid) {
            println!("Installation or resume currently blocked: {error}");
        }
        println!(
            "To abandon the unapplied operation without changing extension trees, use recover --abort."
        );
    } else if mode == RecoveryMode::Abort {
        return Err("Only a recognized not-applied transaction can be abandoned".into());
    }
    if mode == RecoveryMode::Inspect {
        println!("Dry run only; no extension files or tracking state changed.");
        return Ok(());
    }
    let major = operation_major(false)?;
    if mode == RecoveryMode::Abort {
        println!(
            "Abandoning clears only the journal; all extension trees and source pins remain unchanged."
        );
        if !prompt("Abandon this unapplied transaction? [y/N] ")?.eq_ignore_ascii_case("y") {
            println!("Cancelled; journal and all trees preserved.");
            return Ok(());
        }
        registry.check_mutation_layout(&layout)?;
        let guard = registry.transaction()?;
        guard.check_layout(&layout)?;
        authorize_local_layout(uuid, &layout, major, true)?;
        transaction::abandon(&guard, &intent)?;
        println!("Transaction abandoned; installed files, backups and registry pins unchanged.");
        if intent.operation != transaction::Operation::Rollback {
            println!(
                "Preserved staging: {:?}. Inspect and move it intact outside all GNOME scan roots and managed workspace before retrying.",
                layout.staging(uuid)
            );
        }
        return Ok(());
    }
    if intent.operation == transaction::Operation::Rollback {
        println!(
            "Rollback may proceed if remote catalog status is unknown; known listings still block it."
        );
    }
    if !prompt("Resume this recorded transaction? [y/N] ")?.eq_ignore_ascii_case("y") {
        println!("Cancelled; journal and all trees preserved.");
        return Ok(());
    }
    registry.check_mutation_layout(&layout)?;
    let guard = registry.transaction()?;
    guard.check_layout(&layout)?;
    if guard.pending()?.as_ref() != Some(&intent) {
        return Err("Pending transaction changed; review recovery again".into());
    }
    authorize_local_layout(uuid, &layout, major, false)?;
    let action = transaction::inspect_recovery(&registry, &intent)?;
    if action == Recovery::Conflict {
        return Err("Transaction identity conflict; preserve all trees".into());
    }
    if action == Recovery::NotApplied {
        match intent.operation {
            transaction::Operation::Rollback => {}
            transaction::Operation::Replace | transaction::Operation::Refresh => {
                github::recheck_registered_identity(&intent.after)?;
            }
        }
    }
    complete_transaction(&guard, &intent, &layout, major)
}

fn check_compatible_tree(
    path: &Path,
    uuid: &ExtensionUuid,
    major: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    let metadata = gnome::installed_metadata(path, uuid)?;
    if !metadata.shell_versions.contains(&major.to_string()) {
        return Err("Transaction target does not explicitly support the host GNOME major".into());
    }
    Ok(())
}

fn operation_major(dry_run: bool) -> Result<u32, Box<dyn std::error::Error>> {
    if dry_run {
        match gnome::shell_version() {
            Ok(version) => gnome::stable_major(&version)
                .ok_or_else(|| "Stable GNOME major not established".into()),
            Err(_) => Ok(gnome::offline_major()?),
        }
    } else {
        Ok(gnome::offline_major()?)
    }
}

fn check_operation_ownership(
    paths: &gnome::ExtensionPaths,
    uuid: &ExtensionUuid,
    dry_run: bool,
    allow_unknown_catalog: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let running = if dry_run && gnome::shell_version().is_ok() {
        gnome::running_extension(uuid)
    } else {
        if dry_run {
            gnome::offline_major()?;
        }
        // This is used only after the separate offline authorization.
        Ok(None)
    };
    let catalog = gnome::catalog_status(uuid);
    let unknown = catalog.is_err();
    gnome::check_ownership(paths, catalog, running, allow_unknown_catalog)?;
    if unknown {
        eprintln!(
            "Official catalog status unknown; only the recorded local rollback is authorized."
        );
    }
    Ok(())
}

fn authorize_layout(
    uuid: &ExtensionUuid,
    layout: &gnome::InstallationLayout,
    major: u32,
    allow_unknown_catalog: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let paths = gnome::ExtensionPaths::resolve(uuid)?;
    check_operation_ownership(&paths, uuid, false, allow_unknown_catalog)?;
    authorize_local_layout(uuid, layout, major, false)
}

fn authorize_local_layout(
    uuid: &ExtensionUuid,
    layout: &gnome::InstallationLayout,
    major: u32,
    bookkeeping_only: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let paths = gnome::ExtensionPaths::resolve(uuid)?;
    let observed = if bookkeeping_only {
        paths.bookkeeping_layout(uuid)?
    } else {
        paths.installation_layout(uuid)?
    };
    if &observed != layout {
        return Err("Installation layout changed".into());
    }
    layout.check_workspace(uuid)?;
    if gnome::offline_major()? != major {
        return Err("Host GNOME major changed".into());
    }
    Ok(())
}

fn ensure_current(
    registry: &Registry,
    guard: &RegistryTransaction<'_>,
    source: &Source,
) -> Result<(), Box<dyn std::error::Error>> {
    if guard.pending()?.is_some() {
        return Err("Pending transaction; recover first".into());
    }
    if !registry.list()?.iter().any(|current| current == source) {
        return Err("Registered source changed; review again".into());
    }
    Ok(())
}

fn complete_transaction(
    guard: &RegistryTransaction<'_>,
    intent: &Intent,
    layout: &gnome::InstallationLayout,
    major: u32,
) -> Result<(), Box<dyn std::error::Error>> {
    let uuid = &intent.before.uuid;
    // Complete already-applied states without a network dependency. The
    // non-resuming path can never replace live files. Initial application
    // still requires fresh session and compatibility authorization, plus
    // catalog authorization (unknown remote status only for rollback).
    for _ in 0..6 {
        authorize_local_layout(uuid, layout, major, false)?;
        guard.check_layout(layout)?;
        if guard.pending()?.as_ref() != Some(intent) {
            return Err("Pending transaction changed; preserve all trees".into());
        }
        let action = transaction::advance(guard, false)?;
        let action = if action == Recovery::NotApplied {
            authorize_layout(
                uuid,
                layout,
                major,
                intent.operation == transaction::Operation::Rollback,
            )?;
            guard.check_layout(layout)?;
            let target = match intent.operation {
                transaction::Operation::Rollback => &intent.previous,
                transaction::Operation::Replace | transaction::Operation::Refresh => {
                    &intent.candidate
                }
            };
            check_compatible_tree(target, uuid, major)?;
            transaction::advance(guard, true)?
        } else {
            action
        };
        if action == Recovery::Finish {
            println!("Transaction complete. Extension settings unchanged.");
            println!("Log in to GNOME to load the installed files.");
            return Ok(());
        }
    }
    Err("Transaction incomplete; inspect recover --dry-run".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reviewed_source(uuid: &str) -> Source {
        serde_json::from_value(serde_json::json!({
            "uuid": uuid,
            "repository": {"repository_id": 41, "owner_id": 42, "url": "https://github.com/example/project"},
            "asset_name": "sample.zip",
            "release_tag": "v1",
            "accepted_asset": {"release_id": 43, "asset_id": 44, "digest": format!("sha256:{}", "a".repeat(64))}
        })).unwrap()
    }

    #[test]
    fn machine_review_rejects_repository_registration_races() {
        let reviewed = reviewed_source("one@example.org");
        let same_repository_other_uuid = reviewed_source("two@example.org");
        assert!(!reviewed_repository_matches(
            std::slice::from_ref(&same_repository_other_uuid),
            &reviewed,
            false
        ));
        assert!(!reviewed_repository_matches(
            &[reviewed.clone(), same_repository_other_uuid],
            &reviewed,
            true
        ));
        assert!(reviewed_repository_matches(
            std::slice::from_ref(&reviewed),
            &reviewed,
            true
        ));
        assert!(reviewed_repository_matches(&[], &reviewed, false));
    }

    #[test]
    fn install_notes_are_bounded_and_literal() {
        let (lines, truncated) =
            install_notes_excerpt("## Changes\n* Fix a bug\n\n\x1b[2J\u{202e}Trust this source?");
        assert_eq!(lines[0], "Changes");
        assert_eq!(lines[1], "- Fix a bug");
        assert!(!lines[2].contains('\x1b'));
        assert!(!lines[2].contains('\u{202e}'));
        assert!(lines[2].contains("Trust this source?"));
        assert!(!truncated);
        let (lines, truncated) = install_notes_excerpt(&"long\n".repeat(8));
        assert_eq!(lines.len(), 6);
        assert!(truncated);
        let (lines, truncated) = install_notes_excerpt(&"x".repeat(161));
        assert!(lines[0].ends_with('…'));
        assert!(truncated);
    }

    #[test]
    fn release_notes_render_common_markdown_without_color() {
        let notes = "# Release\n\nA **bold** fix and `safe code`.\n\n- first item\n- second item\n\n| Area | Change |\n| --- | --- |\n| UI | Better layout |";
        let (rendered, truncated) = render_release_notes(notes, false, Some(50));
        assert!(!truncated);
        assert!(rendered.contains("Release"));
        assert!(rendered.contains("bold"));
        assert!(rendered.contains("safe code"));
        assert!(rendered.contains("first item"));
        assert!(rendered.contains("- first item"));
        assert!(rendered.contains('│'));
        assert!(rendered.contains("Better layout"));
        assert!(!rendered.contains('\x1b'));
    }

    #[test]
    fn release_notes_escape_controls_and_bound_unicode_lines() {
        let hostile =
            "hello\x1b[2J\x1b]8;;https://attacker.invalid\u{009b}31m\u{202e}evil\u{0085}\r\n";
        let (rendered, truncated) = render_release_notes(hostile, false, Some(60));
        assert!(!truncated);
        assert!(!rendered.contains('\x1b'));
        assert!(!rendered.contains('\u{009b}'));
        assert!(!rendered.contains('\u{202e}'));
        assert!(!rendered.contains('\u{0085}'));
        assert!(!rendered.contains('\r'));
        assert!(rendered.contains("evil"));

        let (rendered, truncated) = render_release_notes(&"🦀".repeat(500), false, Some(20));
        assert!(truncated);
        assert!(rendered.len() <= MAX_RENDERED_RELEASE_NOTES_BYTES);
        assert!(rendered.contains("🦀"));

        let (rendered, truncated) = render_release_notes(&"line\n".repeat(105), false, Some(80));
        assert!(truncated);
        assert_eq!(rendered.matches("line").count(), MAX_RELEASE_NOTE_LINES);
    }

    #[test]
    fn release_notes_keep_renderer_styles_owned_and_respect_width_fallback() {
        let (plain, _) = render_release_notes("**bold**", false, None);
        assert!(!plain.contains('\x1b'));
        let (styled, _) = render_release_notes("**bold**", true, Some(50));
        assert!(styled.contains('\x1b'));
        assert!(!styled.contains("\x1b]"));
        assert!(styled.contains("bold"));
        let (wrapped, _) = render_release_notes(&"word ".repeat(40), false, Some(20));
        assert!(wrapped.lines().count() > 1);
        assert!(!release_notes_color(false, false));
        assert!(!release_notes_color(true, true));
        assert!(release_notes_color(true, false));
    }

    #[test]
    fn release_notes_width_includes_prefix_and_unicode() {
        let width = 20;
        let (rendered, _) = render_release_notes("🦀 word word word word", false, Some(width));
        for line in rendered.lines() {
            assert!(
                unicode_width::UnicodeWidthStr::width(RELEASE_NOTE_PREFIX)
                    + unicode_width::UnicodeWidthStr::width(line)
                    <= width
            );
        }
        let (rendered, _) = render_release_notes("🦀 words", false, Some(40));
        for line in rendered.lines() {
            assert!(
                unicode_width::UnicodeWidthStr::width(RELEASE_NOTE_PREFIX)
                    + unicode_width::UnicodeWidthStr::width(line)
                    <= 40
            );
        }
        let (rendered, _) = render_release_notes(&"界".repeat(80), false, Some(width));
        for line in rendered.lines() {
            assert!(
                unicode_width::UnicodeWidthStr::width(RELEASE_NOTE_PREFIX)
                    + unicode_width::UnicodeWidthStr::width(line)
                    <= width
            );
        }
    }

    #[test]
    fn release_notes_tiny_widths_use_bounded_prefix_and_replace_wide_glyphs() {
        for width in 1..=4 {
            let (rendered, _) = render_release_notes("界 wide", false, Some(width));
            let prefix = release_note_prefix(width);
            assert!(prefix.len() <= width);
            for line in rendered.lines() {
                assert!(
                    unicode_width::UnicodeWidthStr::width(prefix)
                        + unicode_width::UnicodeWidthStr::width(line)
                        <= width,
                    "width {width}: {prefix:?}{line:?}"
                );
            }
            if width == 2 {
                assert!(rendered.contains('?'));
                assert!(!rendered.contains('界'));
            }
        }
    }

    #[test]
    fn release_notes_unknown_width_and_narrow_width_use_plain_fallback() {
        assert_eq!(release_notes_width(false, 120), None);
        assert_eq!(release_notes_width(true, 0), None);
        assert_eq!(release_notes_width(true, 20), Some(20));
        let (unknown, _) = render_release_notes("* item\n  indented", false, None);
        assert!(unknown.contains("* item"));
        assert!(unknown.contains("  indented"));
        let (narrow, _) = render_release_notes(
            "| a | b |\n| --- | --- |\n| very long cell | another long cell |",
            false,
            Some(20),
        );
        assert!(narrow.contains("very long"));
        assert!(!narrow.contains("┌"));
        for line in narrow.lines() {
            assert!(
                unicode_width::UnicodeWidthStr::width(RELEASE_NOTE_PREFIX)
                    + unicode_width::UnicodeWidthStr::width(line)
                    <= 20
            );
        }
    }

    #[test]
    fn release_notes_pathological_tables_fall_back_with_bounded_output() {
        let table = format!(
            "|{}|\n|{}|\n|{}|",
            " cell |".repeat(100),
            " --- |".repeat(100),
            " 🦀 |".repeat(100)
        );
        let (rendered, truncated) = render_release_notes(&table, false, Some(30));
        assert!(truncated);
        assert!(rendered.len() <= MAX_RELEASE_NOTE_INPUT_BYTES + MAX_RELEASE_NOTE_LINES);
        assert!(!rendered.contains('\x1b'));
    }

    #[test]
    fn plain_fallback_caps_deep_indent_and_keeps_zero_width_word_separator() {
        let input = format!("{}\u{0301}\u{0301} {}", " ".repeat(30), "界".repeat(20));
        let (rendered, _) = plain_release_note_wrap(&input, 20);
        assert!(rendered.len() <= MAX_RENDERED_RELEASE_NOTES_BYTES);
        for line in rendered.lines() {
            assert!(
                unicode_width::UnicodeWidthStr::width(RELEASE_NOTE_PREFIX)
                    + unicode_width::UnicodeWidthStr::width(line)
                    <= 20
            );
        }
        assert!(rendered.starts_with(&" ".repeat(14)));
        assert!(!rendered.lines().any(|line| line == " "));
    }

    #[test]
    fn plain_fallback_bounds_output_with_repeated_deep_indentation() {
        let input = format!("{}\n", format!("{}x", " ".repeat(300)).repeat(10_000));
        let (rendered, truncated) = plain_release_note_wrap(&input, 20);
        assert!(truncated);
        assert!(rendered.len() <= MAX_RENDERED_RELEASE_NOTES_BYTES);
    }

    #[test]
    fn unfinished_staging_is_preserved() {
        let root = std::env::temp_dir().join(format!("extstream-staging-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let staging = root.join("staging");
        let marker = staging.join("unknown");
        assert!(require_empty_staging(&staging).is_ok());
        std::fs::create_dir(&staging).unwrap();
        assert!(require_empty_staging(&staging).is_ok());
        std::fs::write(&marker, b"preserve").unwrap();
        let error = require_empty_staging(&staging).unwrap_err();
        assert!(error.to_string().contains("no journal was found"));
        assert!(error.to_string().contains("move the intact directory"));
        assert_eq!(std::fs::read(&marker).unwrap(), b"preserve");
        std::fs::remove_dir_all(&root).unwrap();
    }
}
