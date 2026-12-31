//! Explicit companion setup and unsetup, composed with scheduling integration.
//!
//! Every refusal happens before the first mutation, under the existing registry
//! background lock. Only explicit `setup` and `unsetup` change the companion;
//! `resume`, implicit offers, migration and `pause` never do. Nothing here
//! enables the extension, changes its settings or claims hot reload: GNOME Shell
//! applies a changed companion at its next ordinary restart or login.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use extstream::companion_bundle;
use extstream::companion_install::{self, Context, Pending, Plan};
use extstream::companion_location;
use extstream::gnome::{self, ExtensionPaths, RunningExtension};
use extstream::source::ExtensionUuid;
use extstream::state::Registry;

use super::{mutation, setup};

type Failure = Box<dyn Error>;

const APPLIED_LATER: &str = "GNOME Shell applies this change at its next ordinary restart or login; Extstream does not enable the extension or hot-reload it.";

/// Dispatch exactly one raw URI to the receipt-verified standalone GTK app.
pub(super) fn open_install_link(uri: &std::ffi::OsStr) -> Result<(), Failure> {
    let result = open_install_link_inner(uri);
    if let Err(error) = &result
        && gnome::graphical_major().is_ok_and(|major| major == 51)
        && let Err(display_error) = show_link_error(error.as_ref())
    {
        let diagnostic: String = display_error.to_string().chars().take(512).collect();
        eprintln!("Could not display the Extstream link error window: {diagnostic}");
    }
    result
}

fn open_install_link_inner(uri: &std::ffi::OsStr) -> Result<(), Failure> {
    let uri = uri.to_str().ok_or("Install link must be ASCII")?;
    extstream::install_link::parse(uri)?;
    if gnome::graphical_major()? != 51 {
        return Err("Install links require a supported GNOME 51 graphical session".into());
    }
    let installation = companion_location::running()?;
    let package = companion_location::read_package(installation.package())?;
    let bundle = companion_bundle::verify(&package)?;
    let entrypoint = companion_install::recognized_install_link(
        &Context::from_environment()?,
        &bundle,
        installation.executable(),
    )?;
    let gjs = trusted_system_gjs()?;
    let status = Command::new(gjs)
        .arg("-m")
        .arg(entrypoint)
        .arg(uri)
        .stdin(Stdio::null())
        .env_remove("EXTSTREAM_GITHUB_TOKEN")
        .status()?;
    if !status.success() {
        return Err("The Extstream link review could not be opened; check GNOME and GJS, then run extstream setup.".into());
    }
    Ok(())
}

fn trusted_system_gjs() -> Result<PathBuf, Failure> {
    trusted_system_gjs_at(Path::new("/"))
}

fn trusted_system_gjs_at(root: &Path) -> Result<PathBuf, Failure> {
    trusted_system_gjs_at_owner(root, 0)
}

fn trusted_system_gjs_at_owner(root: &Path, expected_owner: u32) -> Result<PathBuf, Failure> {
    use std::os::unix::fs::MetadataExt;
    for directory in ["", "usr", "usr/bin"] {
        let path = root.join(directory);
        let metadata = std::fs::symlink_metadata(&path)
            .map_err(|_| format!("trusted GJS directory is unavailable: {}", path.display()))?;
        if !metadata.is_dir()
            || metadata.file_type().is_symlink()
            || metadata.uid() != expected_owner
            || metadata.mode() & 0o022 != 0
        {
            return Err(format!(
                "trusted GJS directory has unsafe metadata: {}",
                path.display()
            )
            .into());
        }
    }
    let gjs = root.join("usr/bin/gjs");
    let metadata = std::fs::symlink_metadata(&gjs)
        .map_err(|_| "trusted system GJS executable is unavailable at /usr/bin/gjs")?;
    if metadata.file_type().is_symlink() {
        if metadata.uid() != expected_owner {
            return Err("trusted /usr/bin/gjs symlink is not root-owned".into());
        }
        let target = std::fs::read_link(&gjs)?;
        if target != Path::new("gjs-console") && target != Path::new("/usr/bin/gjs-console") {
            return Err("trusted /usr/bin/gjs symlink has an unexpected target".into());
        }
        let console = root.join("usr/bin/gjs-console");
        let target_meta = std::fs::symlink_metadata(&console)
            .map_err(|_| "trusted /usr/bin/gjs-console target is unavailable")?;
        if target_meta.file_type().is_symlink() || !trusted_gjs_file(&target_meta, expected_owner) {
            return Err("trusted /usr/bin/gjs-console target has unsafe metadata".into());
        }
        return Ok(PathBuf::from("/usr/bin/gjs-console"));
    }
    if !trusted_gjs_file(&metadata, expected_owner) {
        return Err("trusted system GJS executable has unsafe metadata at /usr/bin/gjs".into());
    }
    Ok(PathBuf::from("/usr/bin/gjs"))
}

fn trusted_gjs_file(metadata: &std::fs::Metadata, expected_owner: u32) -> bool {
    use std::os::unix::fs::MetadataExt;
    // A packaged hardlink is safe under this boundary: every alias in the
    // trusted, non-writable /usr/bin directory names the same root-owned inode.
    // This exception applies only to the distro executable, never user files.
    metadata.is_file()
        && metadata.mode() & 0o111 != 0
        && metadata.mode() & 0o022 == 0
        && metadata.uid() == expected_owner
}

/// Show bounded plain text when the normal desktop handler has no terminal.
/// The source is a fixed string in this executable; the error is passed as one
/// argv value and assigned to a Gtk.Label, never evaluated as JavaScript.
fn show_link_error(error: &(dyn Error + 'static)) -> Result<(), Failure> {
    let message: String = error.to_string().chars().take(512).collect();
    let source = r#"
imports.gi.versions.Gtk = '4.0';
const Gtk = imports.gi.Gtk;
const System = imports.system;
const app = new Gtk.Application({application_id: 'org.vyachean.Extstream.LinkError'});
app.connect('activate', application => {
    const window = new Gtk.ApplicationWindow({application, title: 'Extstream link'});
    window.set_default_size(420, 180);
    const label = new Gtk.Label({label: ARGV[0] || 'This Extstream link could not be opened safely.',
        wrap: true, selectable: true, margin_top: 24, margin_bottom: 24, margin_start: 24, margin_end: 24});
    const close = new Gtk.Button({label: 'Close', halign: Gtk.Align.END, margin_bottom: 16, margin_end: 16});
    close.connect('clicked', () => window.close());
    const content = new Gtk.Box({orientation: Gtk.Orientation.VERTICAL, spacing: 8});
    content.append(label);
    content.append(close);
    window.set_child(content);
    window.present();
});
app.run([System.programInvocationName]);
"#;
    let status = Command::new(trusted_system_gjs()?)
        .arg("-c")
        .arg(source)
        .arg(message)
        .stdin(Stdio::null())
        .env_remove("EXTSTREAM_GITHUB_TOKEN")
        .status()?;
    if !status.success() {
        return Err("Could not display the Extstream link error window".into());
    }
    Ok(())
}

/// Install or refresh the companion from the verified bundled package, then
/// configure scheduling as `resume` does. A scheduling failure after a companion
/// change reports that the companion is current and that only scheduling needs a retry.
pub(super) fn explicit_setup() -> Result<(), Failure> {
    let result = install_then_schedule();
    if result.is_err() {
        setup::report_configure_failure();
    }
    result
}

/// Refresh-only explicit bootstrap. It preserves the scheduling state and
/// installs a login hook only when a recognized companion proves prior setup.
pub(super) fn refresh_only() -> Result<(), Failure> {
    if gnome::graphical_major()? != 51 {
        return Err("Companion refresh requires a supported GNOME 51 Wayland session".into());
    }
    let registry = Registry::open_default_write()?;
    let session = registry.background()?;
    refresh_locked(&registry, &session, true)
}

/// Existing stable systemd service fast path. Companion-local refusals are
/// reported but do not prevent the independent source check from continuing.
pub(super) fn background_refresh(session: &extstream::state::BackgroundSession<'_>) {
    match gnome::graphical_major() {
        Ok(51) => {}
        // A timer can run while the user has no supported graphical Shell.
        // Leave all companion and hook state untouched and retry at login.
        Ok(_) | Err(_) => return,
    }
    if let Err(error) = (|| -> Result<(), Failure> {
        let registry = Registry::open_default_write()?;
        refresh_locked(&registry, session, false)
    })() {
        eprintln!("Automatic companion refresh deferred: {error}");
    }
}

fn refresh_locked(
    registry: &Registry,
    _session: &extstream::state::BackgroundSession<'_>,
    explicit: bool,
) -> Result<(), Failure> {
    let uuid = companion_uuid()?;
    let paths = ExtensionPaths::resolve(&uuid)?;
    let destination = paths.installation_layout(&uuid)?.destination;
    refuse_registry_conflicts(registry, &uuid)?;
    refuse_workspace_conflicts(&paths, &uuid)?;
    refuse_shell_conflicts(&uuid, &paths, &destination)?;
    setup::companion_login_hook_preflight()?;
    setup::install_link_handler_preflight()?;
    let installation = companion_location::running()?;
    let package = companion_location::read_package(installation.package())?;
    let bundle = companion_bundle::verify(&package)?;
    let ctx = Context::from_environment()?;
    if companion_install::pending(&ctx)? != Pending::Clear {
        companion_install::recover(&ctx)?;
    }
    let plan = companion_install::refresh_if_newer(&ctx, &bundle, &installation)?;
    match plan {
        Plan::Absent => return Ok(()),
        Plan::Refresh => {
            println!("Recognized GNOME companion refreshed from verified local package.")
        }
        Plan::Unchanged if explicit => println!("Recognized GNOME companion is current."),
        Plan::Unchanged => {}
        Plan::Install | Plan::Remove => {
            return Err("Unexpected automatic companion refresh plan".into());
        }
    }
    // The receipt establishes prior explicit setup consent. This never changes
    // the systemd timer, source registry or enabled GNOME extension state.
    setup::companion_login_hook(true).map_err(|error| {
        Failure::from(format!(
            "The recognized companion is ready, but its login refresh hook was not confirmed: {error}. The install-link handler was not changed. Resolve it, then retry extstream refresh-companion; scheduling was not changed."
        ))
    })?;
    setup::install_link_handler(true).map_err(|error| {
        Failure::from(format!(
            "The recognized companion and login refresh hook are ready, but the install-link handler was not confirmed: {error}. Resolve it, then retry extstream refresh-companion; scheduling was not changed."
        ))
    })?;
    if explicit {
        println!("{APPLIED_LATER}");
    }
    Ok(())
}

fn install_then_schedule() -> Result<(), Failure> {
    setup::scheduling_preflight()?;
    let uuid = companion_uuid()?;
    let paths = ExtensionPaths::resolve(&uuid)?;
    let destination = paths.installation_layout(&uuid)?.destination;
    // The package is verified before any companion or scheduling write.
    let installation = companion_location::running()?;
    let package = companion_location::read_package(installation.package())?;
    let bundle = companion_bundle::verify(&package)?;

    let registry = Registry::open_default_write()?;
    let session = registry.background()?;
    // Scheduling files may change between the first check and the lock. Repeat
    // the read-only check before any companion recovery or installation.
    setup::scheduling_preflight()?;
    refuse_registry_conflicts(&registry, &uuid)?;
    refuse_workspace_conflicts(&paths, &uuid)?;
    refuse_shell_conflicts(&uuid, &paths, &destination)?;
    setup::companion_login_hook_preflight()?;
    setup::install_link_handler_preflight()?;
    let ctx = Context::from_environment()?;
    recover_companion(&ctx)?;
    companion_install::preflight_install(&ctx, &installation)?;
    let plan = companion_install::install_or_refresh(&ctx, &bundle, &installation)?;
    let state = match plan {
        Plan::Install => "installed",
        Plan::Refresh => "refreshed",
        Plan::Unchanged => "already current",
        Plan::Remove | Plan::Absent => return Err("Unexpected companion plan during setup".into()),
    };
    setup::companion_login_hook(true).map_err(|error| {
        Failure::from(format!(
            "Companion {state}, but its login refresh hook was not confirmed: {error}. The install-link handler was not changed. Resolve it, then retry extstream setup."
        ))
    })?;
    setup::install_link_handler(true).map_err(|error| {
        Failure::from(format!(
            "Companion {state} and its login refresh hook is ready, but the install-link handler was not confirmed: {error}. Resolve it, then retry extstream setup."
        ))
    })?;
    println!(
        "Companion {state} at {} (package {}).",
        destination.display(),
        bundle.version()
    );
    println!("{APPLIED_LATER}");
    if let Err(error) = setup::configure_locked(&session, setup::SetupMode::Resume, true) {
        return Err(format!(
            "Companion {state}, but scheduling was not confirmed: {error}. Resolve it, then retry extstream resume; the companion needs no retry."
        )
        .into());
    }
    Ok(())
}

/// Remove scheduling, then the recognized companion. Extension data, settings
/// and the registry stay. The package is not needed for removal.
pub(super) fn explicit_unsetup() -> Result<(), Failure> {
    // Read-only scheduling check first: a competing or customized integration
    // refuses before any companion recovery can mutate anything.
    setup::removal_check()?;
    let uuid = companion_uuid()?;
    let paths = ExtensionPaths::resolve(&uuid)?;
    let destination = paths.installation_layout(&uuid)?.destination;
    let registry = Registry::open_default_write()?;
    let session = registry.background()?;
    // Scheduling files may change between the first check and the lock. Repeat
    // the read-only check before any companion recovery or removal.
    setup::removal_check()?;
    refuse_registry_conflicts(&registry, &uuid)?;
    refuse_workspace_conflicts(&paths, &uuid)?;
    refuse_shell_conflicts(&uuid, &paths, &destination)?;
    setup::companion_login_hook_preflight()?;
    setup::install_link_handler_preflight()?;
    let ctx = Context::from_environment()?;
    refuse_unknown_companion_before_recovery(&ctx)?;
    recover_companion(&ctx)?;
    // Refuse an unknown or tampered companion before pausing any schedule.
    companion_install::preflight_remove(&ctx)?;
    setup::companion_login_hook_preflight()?;
    setup::install_link_handler_preflight()?;
    setup::pause_locked(&session, true)?;
    let plan = companion_install::remove(&ctx).map_err(|error| {
        Failure::from(format!(
            "Scheduling integration was removed, but the companion was not: {error}. Retry extstream unsetup after resolving it; scheduling needs no retry."
        ))
    })?;
    setup::companion_login_hook(false).map_err(|error| {
        Failure::from(format!(
            "The companion was removed, but its login refresh hook was not confirmed removed: {error}. The install-link handler removal was not attempted and it may remain. Resolve it, then retry extstream unsetup."
        ))
    })?;
    setup::install_link_handler(false).map_err(|error| {
        Failure::from(format!(
            "The companion and login refresh hook were removed, but its install-link handler may remain: {error}. Resolve it, then retry extstream unsetup."
        ))
    })?;
    match plan {
        Plan::Remove => println!("Companion removed from {}.", destination.display()),
        Plan::Absent => println!("No recognized companion was installed."),
        Plan::Install | Plan::Refresh | Plan::Unchanged => {
            return Err("Unexpected companion plan during unsetup".into());
        }
    }
    println!("{APPLIED_LATER}");
    Ok(())
}

fn companion_uuid() -> Result<ExtensionUuid, Failure> {
    companion_install::UUID
        .parse()
        .map_err(|_| "The fixed companion UUID is invalid".into())
}

/// Complete recorded companion work under the lock, or refuse with its state.
fn recover_companion(ctx: &Context) -> Result<(), Failure> {
    if companion_install::pending(ctx)? != Pending::Clear {
        companion_install::recover(ctx)?;
    }
    Ok(())
}

/// With no recorded work, an unknown or tampered companion is refused before
/// recovery runs. Recorded work is left to recovery, which checks each step.
fn refuse_unknown_companion_before_recovery(ctx: &Context) -> Result<(), Failure> {
    if companion_install::pending(ctx)? == Pending::Clear {
        companion_install::preflight_remove(ctx)?;
    }
    Ok(())
}

/// The fixed companion UUID must not be a tracked source or have recorded work.
fn refuse_registry_conflicts(registry: &Registry, uuid: &ExtensionUuid) -> Result<(), Failure> {
    if registry.list()?.iter().any(|source| source.uuid == *uuid) {
        return Err("The companion UUID is a registered source; stop tracking it before changing the companion".into());
    }
    if registry.pending_delivery(uuid)?.is_some() {
        return Err("A native delivery for the companion UUID is pending; resolve it first".into());
    }
    if registry.pending_intent()?.is_some() {
        return Err("A pending source transaction must be resolved first; inspect extstream doctor, then recover --dry-run".into());
    }
    Ok(())
}

/// A source workspace, staging slot or previous tree for the companion UUID is
/// recovery ownership of a tracked source, not companion state.
fn refuse_workspace_conflicts(paths: &ExtensionPaths, uuid: &ExtensionUuid) -> Result<(), Failure> {
    let layout = paths.installation_layout(uuid)?;
    layout.check_workspace(uuid)?;
    mutation::require_empty_staging(&layout.staging(uuid))?;
    companion_install::check_previous_absent(paths, uuid)?;
    Ok(())
}

/// Accept only the two paths validated for this fixed UUID: the lexical XDG
/// extension path and the canonical installation destination. GNOME Shell may
/// report either spelling of the same directory.
fn refuse_shell_conflicts(
    uuid: &ExtensionUuid,
    paths: &ExtensionPaths,
    destination: &Path,
) -> Result<(), Failure> {
    check_shell_report(
        gnome::running_extension(uuid)?.as_ref(),
        &[paths.user.as_path(), destination],
    )
}

/// An absent report is clean. A report on any path other than the two accepted
/// spellings, a system copy, or a pending or unknown update state is refused: the
/// change could not be verified by a restart. The path is compared exactly and
/// never canonicalized, so a renamed or symlinked directory is not accepted.
fn check_shell_report(
    running: Option<&RunningExtension>,
    accepted: &[&Path],
) -> Result<(), Failure> {
    let Some(info) = running else {
        return Ok(());
    };
    let accepted_path = accepted.contains(&info.path.as_path());
    // Only a known "no pending update" is accepted; unknown state is refused.
    if info.system || !accepted_path || info.pending_update != Some(false) {
        return Err("GNOME Shell reports the companion UUID on an unexpected path or with a pending update; resolve it at the next Shell restart, then retry".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use extstream::source::{AssetIdentity, RepositoryIdentity, Sha256Digest};
    use extstream::state::{Source, StateError};
    use std::fs::DirBuilder;
    use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
    use std::path::PathBuf;

    fn report(path: &str, system: bool, pending: Option<bool>) -> RunningExtension {
        RunningExtension {
            path: PathBuf::from(path),
            system,
            state: "ENABLED",
            enabled: Some(true),
            pending_update: pending,
            version: None,
            version_name: None,
        }
    }

    /// The lexical XDG path and the canonical destination of one installation,
    /// as the lifecycle derives them when HOME is an alias such as `/home/u`.
    const LEXICAL: &str = "/home/u/.local/share/gnome-shell/extensions/x";
    const CANONICAL: &str = "/var/home/u/.local/share/gnome-shell/extensions/x";

    fn accepted() -> [&'static Path; 2] {
        [Path::new(LEXICAL), Path::new(CANONICAL)]
    }

    fn fake_system(root: &Path, alias: Option<&str>, file_mode: u32) {
        use std::os::unix::fs::{PermissionsExt, symlink};
        std::fs::create_dir_all(root.join("usr/bin")).unwrap();
        for path in [root.to_path_buf(), root.join("usr"), root.join("usr/bin")] {
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let exe = root.join("usr/bin/gjs-console");
        std::fs::write(&exe, b"fixture").unwrap();
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(file_mode)).unwrap();
        let gjs = root.join("usr/bin/gjs");
        if let Some(target) = alias {
            symlink(target, gjs).unwrap();
        } else {
            std::fs::write(gjs, b"fixture").unwrap();
            std::fs::set_permissions(
                root.join("usr/bin/gjs"),
                std::fs::Permissions::from_mode(file_mode),
            )
            .unwrap();
        }
    }

    fn current_uid(path: &Path) -> u32 {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(path).unwrap().uid()
    }

    #[test]
    fn trusted_gjs_accepts_regular_file_and_exact_distro_alias() {
        let base = std::env::temp_dir().join(format!("extstream-gjs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let regular = base.join("regular");
        fake_system(&regular, None, 0o755);
        assert_eq!(
            trusted_system_gjs_at_owner(&regular, current_uid(&regular)).unwrap(),
            Path::new("/usr/bin/gjs")
        );
        let alias = base.join("alias");
        fake_system(&alias, Some("gjs-console"), 0o755);
        assert_eq!(
            trusted_system_gjs_at_owner(&alias, current_uid(&alias)).unwrap(),
            Path::new("/usr/bin/gjs-console")
        );
        let hardlink = base.join("hardlink");
        fake_system(&hardlink, None, 0o755);
        std::fs::remove_file(hardlink.join("usr/bin/gjs")).unwrap();
        std::fs::hard_link(
            hardlink.join("usr/bin/gjs-console"),
            hardlink.join("usr/bin/gjs"),
        )
        .unwrap();
        assert_eq!(
            trusted_system_gjs_at_owner(&hardlink, current_uid(&hardlink)).unwrap(),
            Path::new("/usr/bin/gjs")
        );
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn trusted_gjs_rejects_unexpected_alias_and_unsafe_metadata() {
        let base = std::env::temp_dir().join(format!("extstream-gjs-bad-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let malicious = base.join("malicious");
        fake_system(&malicious, Some("../../tmp/attacker"), 0o755);
        assert!(
            trusted_system_gjs_at_owner(&malicious, current_uid(&malicious))
                .unwrap_err()
                .to_string()
                .contains("unexpected target")
        );
        let mode = base.join("mode");
        fake_system(&mode, None, 0o777);
        assert!(
            trusted_system_gjs_at_owner(&mode, current_uid(&mode))
                .unwrap_err()
                .to_string()
                .contains("unsafe metadata")
        );
        let dirs = base.join("dirs");
        fake_system(&dirs, None, 0o755);
        std::fs::set_permissions(dirs.join("usr/bin"), std::fs::Permissions::from_mode(0o775))
            .unwrap();
        assert!(
            trusted_system_gjs_at_owner(&dirs, current_uid(&dirs))
                .unwrap_err()
                .to_string()
                .contains("directory has unsafe metadata")
        );
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn absent_shell_report_is_clean() {
        assert!(check_shell_report(None, &accepted()).is_ok());
    }

    #[test]
    fn shell_report_at_either_validated_spelling_is_accepted() {
        for path in [LEXICAL, CANONICAL] {
            let info = report(path, false, Some(false));
            assert!(
                check_shell_report(Some(&info), &accepted()).is_ok(),
                "{path}"
            );
        }
    }

    #[test]
    fn shell_report_matches_only_the_validated_spelling_of_the_destination() {
        // A spelling is accepted only while it is in the accepted set, so the
        // comparison is exact rather than a canonicalized match.
        let lexical_only = [Path::new(LEXICAL)];
        let canonical = report(CANONICAL, false, Some(false));
        assert!(check_shell_report(Some(&canonical), &lexical_only).is_err());
        let lexical = report(LEXICAL, false, Some(false));
        assert!(check_shell_report(Some(&lexical), &[Path::new(CANONICAL)]).is_err());
    }

    #[test]
    fn unexpected_path_system_or_pending_shell_reports_are_refused() {
        for path in [LEXICAL, CANONICAL] {
            for info in [
                report("/usr/share/gnome-shell/extensions/x", false, Some(false)),
                report(path, true, Some(false)),
                report(path, false, Some(true)),
                // Unknown pending state at a validated spelling is not clean.
                report(path, false, None),
            ] {
                assert!(
                    check_shell_report(Some(&info), &accepted()).is_err(),
                    "{path} {:?}",
                    info.path
                );
            }
        }
        // Other directories, renamed siblings and prefixes are refused.
        for other in [
            "/home/u/other/x",
            "/var/home/u/other/x",
            "/home/u/.local/share/gnome-shell/extensions/x-renamed",
            "/var/home/u/.local/share/gnome-shell/extensions/x-renamed",
        ] {
            let info = report(other, false, Some(false));
            assert!(
                check_shell_report(Some(&info), &accepted()).is_err(),
                "{other}"
            );
        }
    }

    fn temp_registry(name: &str) -> (Cleanup, Registry) {
        static NEXT_ROOT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let root = loop {
            let nonce = NEXT_ROOT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let candidate = std::env::temp_dir().join(format!(
                "extstream-companion-{name}-{}-{nonce}",
                std::process::id()
            ));
            match DirBuilder::new().mode(0o700).create(&candidate) {
                Ok(()) => break candidate,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("create isolated test root: {error}"),
            }
        };
        let registry = Registry::new(root.join("state/extstream")).unwrap();
        (Cleanup(root), registry)
    }

    fn retry_registry_busy<T>(mut operation: impl FnMut() -> Result<T, StateError>) -> T {
        for attempt in 0..200 {
            match operation() {
                Ok(value) => return value,
                Err(StateError::Busy) if attempt < 199 => {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                Err(error) => panic!("registry test operation failed: {error}"),
            }
        }
        unreachable!("the final registry attempt returns or panics")
    }

    fn refuse_registry_conflicts_with_test_retry(
        registry: &Registry,
        uuid: &ExtensionUuid,
    ) -> Result<(), Failure> {
        for attempt in 0..200 {
            match refuse_registry_conflicts(registry, uuid) {
                Err(error)
                    if error
                        .downcast_ref::<StateError>()
                        .is_some_and(|error| matches!(error, StateError::Busy))
                        && attempt < 199 =>
                {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                result => return result,
            }
        }
        unreachable!("the final refusal attempt returns")
    }

    struct Cleanup(PathBuf);

    impl Drop for Cleanup {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn source(uuid: &str) -> Source {
        Source {
            uuid: uuid.parse().unwrap(),
            repository: RepositoryIdentity {
                repository_id: 3.try_into().unwrap(),
                owner_id: 4.try_into().unwrap(),
                url: "https://github.com/test/example".parse().unwrap(),
            },
            asset_name: "extension.zip".into(),
            release_tag: "v1".into(),
            accepted_asset: AssetIdentity {
                release_id: 1.try_into().unwrap(),
                asset_id: 2.try_into().unwrap(),
                digest: Sha256Digest::from_bytes([1; 32]),
            },
            installed: None,
            previous: None,
        }
    }

    #[test]
    fn registry_refuses_a_tracked_companion_uuid_without_mutation() {
        let (_cleanup, registry) = temp_registry("registry-collision");
        let companion = companion_uuid().unwrap();
        let unrelated = source("other@example.org");
        retry_registry_busy(|| registry.add(unrelated.clone()));
        // An unrelated source is accepted and the registry is left unchanged.
        let before = retry_registry_busy(|| registry.list());
        refuse_registry_conflicts_with_test_retry(&registry, &companion).unwrap();
        assert_eq!(retry_registry_busy(|| registry.list()), before);

        // A tracked source with the fixed companion UUID is refused, and the
        // refusal does not change the registry.
        retry_registry_busy(|| registry.add(source(companion_install::UUID)));
        let before = retry_registry_busy(|| registry.list());
        let error = refuse_registry_conflicts_with_test_retry(&registry, &companion).unwrap_err();
        assert!(error.to_string().contains("registered source"), "{error}");
        assert_eq!(retry_registry_busy(|| registry.list()), before);
    }
}
