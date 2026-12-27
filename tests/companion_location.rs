//! Local layout tests for trusted companion discovery. They use only temporary
//! directories under Cargo's target tmp directory, not GNOME, Homebrew or the
//! user's real home, and they inject explicit paths rather than process state.
//!
//! `/tmp` is deliberately not used: it is world-writable and must be refused by
//! the ancestor trust walk.

use std::fs::{self, DirBuilder, Permissions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use extstream::companion_bundle::{self, MAX_BUNDLE_BYTES};
use extstream::companion_location::{self, Distribution};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const FIXTURE: &[u8] = include_bytes!("fixtures/companion-1.3.1.zip");

struct Scratch(PathBuf);

impl Scratch {
    fn new(name: &str) -> Self {
        let root = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
            .join(format!("companion-location-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        DirBuilder::new()
            .recursive(true)
            .mode(0o755)
            .create(&root)
            .unwrap();
        Self(root)
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.0.join(relative)
    }

    fn dir(&self, relative: &str) -> PathBuf {
        let path = self.path(relative);
        DirBuilder::new()
            .recursive(true)
            .mode(0o755)
            .create(&path)
            .unwrap();
        path
    }

    fn file(&self, relative: &str, data: &[u8], mode: u32) -> PathBuf {
        let path = self.path(relative);
        if let Some(parent) = path.parent() {
            DirBuilder::new()
                .recursive(true)
                .mode(0o755)
                .create(parent)
                .unwrap();
        }
        let mut file = fs::File::create(&path).unwrap();
        file.write_all(data).unwrap();
        fs::set_permissions(&path, Permissions::from_mode(mode)).unwrap();
        path
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Every path below root, so tests can prove nothing was created or changed.
fn tree(root: &Path) -> Vec<PathBuf> {
    let mut entries = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        for entry in fs::read_dir(&directory).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() && !path.is_symlink() {
                pending.push(path.clone());
            }
            entries.push(path);
        }
    }
    entries.sort();
    entries
}

fn manual_layout(scratch: &Scratch) -> (PathBuf, PathBuf) {
    scratch.dir("home");
    let executable = scratch.file("home/.local/bin/extstream", b"#!/bin/sh\n", 0o755);
    let package = scratch.file(
        &format!("home/.local/share/extstream-package/companion-{VERSION}.zip"),
        FIXTURE,
        0o644,
    );
    (executable, package)
}

fn brew_layout(scratch: &Scratch, version: &str) -> (PathBuf, PathBuf) {
    let keg = scratch.dir(&format!("linuxbrew/Cellar/extstream/{version}"));
    let executable = scratch.file(
        &format!("linuxbrew/Cellar/extstream/{version}/bin/extstream"),
        b"#!/bin/sh\n",
        0o755,
    );
    let package = scratch.file(
        &format!("linuxbrew/Cellar/extstream/{version}/share/extstream/companion.zip"),
        FIXTURE,
        0o644,
    );
    assert!(keg.is_dir());
    (executable, package)
}

#[test]
fn manual_layout_resolves_the_versioned_package_under_the_same_home() {
    let scratch = Scratch::new("manual");
    let (executable, package) = manual_layout(&scratch);
    let home = scratch.path("home");

    let installation = companion_location::resolve(&executable, Some(&home), VERSION).unwrap();

    assert_eq!(installation.distribution(), Distribution::Manual);
    assert_eq!(installation.executable(), executable);
    assert_eq!(installation.package(), package);
    let data = companion_location::read_package(installation.package()).unwrap();
    assert_eq!(data, FIXTURE);
}

#[test]
fn manual_layout_refuses_missing_wrong_version_and_unsafe_packages() {
    let scratch = Scratch::new("manual-refuse");
    let (executable, package) = manual_layout(&scratch);
    let home = scratch.path("home");

    fs::remove_file(&package).unwrap();
    let error = companion_location::resolve(&executable, Some(&home), VERSION).unwrap_err();
    assert!(error.message().contains("missing"), "{error}");

    scratch.file(
        "home/.local/share/extstream-package/companion-1.3.0.zip",
        FIXTURE,
        0o644,
    );
    assert!(companion_location::resolve(&executable, Some(&home), VERSION).is_err());

    let package_path = scratch.file(
        &format!("home/.local/share/extstream-package/companion-{VERSION}.zip"),
        FIXTURE,
        0o664,
    );
    assert!(companion_location::resolve(&executable, Some(&home), VERSION).is_err());
    fs::remove_file(&package_path).unwrap();

    let real = scratch.file("elsewhere.zip", FIXTURE, 0o644);
    symlink(&real, &package_path).unwrap();
    assert!(companion_location::resolve(&executable, Some(&home), VERSION).is_err());
}

#[test]
fn homebrew_keg_resolves_its_sibling_share_package() {
    let scratch = Scratch::new("brew");
    let (executable, package) = brew_layout(&scratch, VERSION);

    let installation = companion_location::resolve(&executable, None, VERSION).unwrap();

    assert_eq!(installation.distribution(), Distribution::Homebrew);
    assert_eq!(installation.package(), package);
    assert_eq!(installation.executable(), executable);
}

#[test]
fn login_launcher_accepts_only_the_trusted_homebrew_prefix_link() {
    let scratch = Scratch::new("launcher-good");
    let (executable, _) = brew_layout(&scratch, VERSION);
    let prefix = scratch.path("linuxbrew");
    let bin = scratch.dir("linuxbrew/bin");
    let launcher = bin.join("extstream");
    symlink(
        Path::new("../Cellar/extstream")
            .join(VERSION)
            .join("bin/extstream"),
        &launcher,
    )
    .unwrap();
    assert_eq!(
        companion_location::login_launcher(&executable, None).unwrap(),
        launcher
    );
    assert_eq!(prefix.join("bin/extstream"), launcher);
    fs::remove_file(&launcher).unwrap();
    symlink(&executable, &launcher).unwrap();
    assert_eq!(
        companion_location::login_launcher(&executable, None).unwrap(),
        launcher
    );
}

#[test]
fn login_launcher_refuses_writable_aliases_bad_links_and_missing_launcher() {
    let scratch = Scratch::new("launcher-refuse");
    let (executable, _) = brew_layout(&scratch, VERSION);
    let bin = scratch.dir("linuxbrew/bin");
    let launcher = bin.join("extstream");
    let unrelated_alias = scratch.path("unexpected/extstream");
    scratch.dir("unexpected");
    symlink(&executable, &unrelated_alias).unwrap();
    assert!(companion_location::login_launcher(&executable, None).is_err());

    // The exact expected path is mandatory, and its parent chain is checked.
    symlink(
        Path::new("../Cellar/extstream")
            .join(VERSION)
            .join("bin/extstream"),
        &launcher,
    )
    .unwrap();
    fs::set_permissions(scratch.path("linuxbrew"), Permissions::from_mode(0o777)).unwrap();
    assert!(companion_location::login_launcher(&executable, None).is_err());
    fs::set_permissions(scratch.path("linuxbrew"), Permissions::from_mode(0o755)).unwrap();
    fs::remove_file(&launcher).unwrap();
    symlink(
        Path::new("../Cellar/extstream/other/bin/extstream"),
        &launcher,
    )
    .unwrap();
    assert!(companion_location::login_launcher(&executable, None).is_err());
    fs::remove_file(&launcher).unwrap();
    assert!(companion_location::login_launcher(&executable, None).is_err());
}

#[test]
fn login_launcher_uses_manual_canonical_executable_without_bundle() {
    let scratch = Scratch::new("launcher-manual");
    let (executable, package) = manual_layout(&scratch);
    fs::remove_file(package).unwrap();
    assert_eq!(
        companion_location::login_launcher(&executable, Some(&scratch.path("home"))).unwrap(),
        executable
    );
}

#[test]
fn homebrew_refuses_old_kegs_revisions_and_missing_keg_packages() {
    let scratch = Scratch::new("brew-refuse");
    let (executable, _) = brew_layout(&scratch, VERSION);

    // A previous keg is refused for this build even when it has a complete package.
    let (old, _) = brew_layout(&scratch, "1.3.0");
    let error = companion_location::resolve(&old, None, VERSION).unwrap_err();
    assert!(error.message().contains("Homebrew layout"), "{error}");

    // After an upgrade the old keg path is absent, and nothing falls back to it.
    fs::remove_dir_all(scratch.path("linuxbrew/Cellar/extstream/1.3.0")).unwrap();
    assert!(companion_location::resolve(&old, None, VERSION).is_err());

    // A revision directory is not the exact version that this build recognizes.
    let (revision, _) = brew_layout(&scratch, "1.3.1_1");
    assert!(companion_location::resolve(&revision, None, VERSION).is_err());

    fs::remove_file(scratch.path(&format!(
        "linuxbrew/Cellar/extstream/{VERSION}/share/extstream/companion.zip"
    )))
    .unwrap();
    assert!(companion_location::resolve(&executable, None, VERSION).is_err());
}

#[test]
fn unpacked_layout_uses_the_adjacent_package() {
    let scratch = Scratch::new("unpacked");
    let executable = scratch.file("dist/bin/extstream", b"#!/bin/sh\n", 0o755);
    let package = scratch.file("dist/bin/companion.zip", FIXTURE, 0o644);

    let installation = companion_location::resolve(&executable, None, VERSION).unwrap();
    assert_eq!(installation.distribution(), Distribution::Unpacked);
    assert_eq!(installation.package(), package);

    fs::remove_file(&package).unwrap();
    assert!(companion_location::resolve(&executable, None, VERSION).is_err());
}

#[test]
fn running_executable_must_be_a_trusted_canonical_regular_executable() {
    let scratch = Scratch::new("exe");
    let (executable, _) = brew_layout(&scratch, VERSION);

    // Relative, non-canonical and wrongly named executables are refused.
    assert!(companion_location::resolve(Path::new("bin/extstream"), None, VERSION).is_err());
    assert!(
        companion_location::resolve(&executable.join("..").join("extstream"), None, VERSION)
            .is_err()
    );
    let renamed = scratch.file("dist/bin/tool", b"#!/bin/sh\n", 0o755);
    scratch.file("dist/companion.zip", FIXTURE, 0o644);
    assert!(companion_location::resolve(&renamed, None, VERSION).is_err());

    // Non-executable is refused even though it is a regular file.
    let plain = scratch.file("plain/bin/extstream", b"data\n", 0o644);
    scratch.file("plain/bin/companion.zip", FIXTURE, 0o644);
    assert!(companion_location::resolve(&plain, None, VERSION).is_err());

    // A symlinked component is refused even if the target looks correct.
    let real = scratch.dir("real/bin");
    fs::copy(&executable, real.join("extstream")).unwrap();
    fs::set_permissions(real.join("extstream"), Permissions::from_mode(0o755)).unwrap();
    symlink(scratch.path("real"), scratch.path("link")).unwrap();
    assert!(
        companion_location::resolve(&scratch.path("link/bin/extstream"), None, VERSION).is_err()
    );

    // A group-writable ancestor is refused for the executable and its package.
    let writable = scratch.dir("writable/bin");
    fs::copy(&executable, writable.join("extstream")).unwrap();
    fs::set_permissions(writable.join("extstream"), Permissions::from_mode(0o755)).unwrap();
    scratch.file("writable/bin/companion.zip", FIXTURE, 0o644);
    fs::set_permissions(scratch.path("writable"), Permissions::from_mode(0o775)).unwrap();
    assert!(companion_location::resolve(&writable.join("extstream"), None, VERSION).is_err());
    fs::set_permissions(scratch.path("writable"), Permissions::from_mode(0o755)).unwrap();
    assert!(companion_location::resolve(&writable.join("extstream"), None, VERSION).is_ok());
}

#[test]
fn package_read_refuses_links_nonregular_writable_and_oversized_files() {
    let scratch = Scratch::new("read");
    let (executable, package) = brew_layout(&scratch, VERSION);
    let good = companion_location::resolve(&executable, None, VERSION).unwrap();
    assert_eq!(good.package(), package);

    // A symlink or directory at the package path is not a regular file.
    let link = scratch.path("link.zip");
    symlink(&package, &link).unwrap();
    assert!(companion_location::read_package(&link).is_err());
    let directory = scratch.dir("as-directory.zip");
    assert!(companion_location::read_package(&directory).is_err());

    // A FIFO is refused before any blocking open can succeed.
    let fifo = scratch.path("fifo.zip");
    nix::unistd::mkfifo(&fifo, nix::sys::stat::Mode::from_bits_truncate(0o600)).unwrap();
    assert!(companion_location::read_package(&fifo).is_err());

    // Group-writable and oversized packages are refused.
    fs::set_permissions(&package, Permissions::from_mode(0o664)).unwrap();
    assert!(companion_location::read_package(&package).is_err());
    fs::set_permissions(&package, Permissions::from_mode(0o644)).unwrap();
    let oversized = scratch.file("oversized.zip", &vec![0u8; MAX_BUNDLE_BYTES + 1], 0o644);
    assert!(companion_location::read_package(&oversized).is_err());
}

#[test]
fn verified_installation_renders_config_for_the_exact_executable() {
    let scratch = Scratch::new("config");
    let (executable, _) = manual_layout(&scratch);
    let home = scratch.path("home");
    let installation = companion_location::resolve(&executable, Some(&home), VERSION).unwrap();
    let data = companion_location::read_package(installation.package()).unwrap();
    assert_eq!(data, FIXTURE);

    let config = companion_bundle::render_config(installation.executable()).unwrap();
    let literal = config.lines().last().unwrap();
    let value: String = serde_json::from_str(
        literal
            .strip_prefix("export const executablePath = ")
            .and_then(|rest| rest.strip_suffix(';'))
            .unwrap(),
    )
    .unwrap();
    assert_eq!(Path::new(&value), installation.executable());
}

#[test]
fn resolution_and_reads_create_or_change_nothing() {
    let scratch = Scratch::new("inert");
    let (executable, _) = manual_layout(&scratch);
    let home = scratch.path("home");
    let before = tree(&scratch.0);

    let installation = companion_location::resolve(&executable, Some(&home), VERSION).unwrap();
    companion_location::read_package(installation.package()).unwrap();
    companion_bundle::render_config(installation.executable()).unwrap();

    assert_eq!(tree(&scratch.0), before);
}

#[test]
fn root_equivalent_home_alias_resolves_the_canonical_manual_package() {
    // `alias` stands for /home -> /var/home: a lexical HOME that differs from the
    // canonical executable path but names the same trusted real home.
    let scratch = Scratch::new("alias");
    let (executable, package) = manual_layout(&scratch);
    symlink(scratch.path("home"), scratch.path("alias")).unwrap();
    let alias = scratch.path("alias");

    let installation = companion_location::resolve(&executable, Some(&alias), VERSION).unwrap();
    assert_eq!(installation.distribution(), Distribution::Manual);
    assert_eq!(installation.executable(), executable);
    assert_eq!(installation.package(), package);
    let data = companion_location::read_package(installation.package()).unwrap();
    assert_eq!(data, FIXTURE);
}

#[test]
fn root_equivalent_home_alias_never_falls_back_to_an_adjacent_package() {
    let scratch = Scratch::new("alias-refuse");
    let (executable, package) = manual_layout(&scratch);
    scratch.file("home/.local/bin/companion.zip", FIXTURE, 0o644);
    symlink(scratch.path("home"), scratch.path("alias")).unwrap();
    let alias = scratch.path("alias");
    let versioned = format!("home/.local/share/extstream-package/companion-{VERSION}.zip");

    // Missing versioned package: the adjacent ZIP must not be used.
    fs::remove_file(&package).unwrap();
    let error = companion_location::resolve(&executable, Some(&alias), VERSION).unwrap_err();
    assert!(error.message().contains("missing"), "{error}");

    // Group-writable versioned package is refused.
    scratch.file(&versioned, FIXTURE, 0o664);
    assert!(companion_location::resolve(&executable, Some(&alias), VERSION).is_err());

    // Symlinked versioned package is refused even when its target is valid.
    fs::remove_file(&package).unwrap();
    let real = scratch.file("elsewhere.zip", FIXTURE, 0o644);
    symlink(&real, &package).unwrap();
    assert!(companion_location::resolve(&executable, Some(&alias), VERSION).is_err());
    fs::remove_file(&package).unwrap();

    // Without a matching canonical HOME, an executable at .local/bin never
    // silently becomes an unpacked install beside a ZIP.
    assert!(companion_location::resolve(&executable, None, VERSION).is_err());
    let other = scratch.dir("other-home");
    assert!(companion_location::resolve(&executable, Some(&other), VERSION).is_err());

    // Executable paths spelled through the alias, or via a symlinked leaf, are refused.
    assert!(
        companion_location::resolve(&alias.join(".local/bin/extstream"), Some(&alias), VERSION)
            .is_err()
    );
    let linked = scratch.path("linked/.local/bin/extstream");
    scratch.dir("linked/.local/bin");
    symlink(&executable, &linked).unwrap();
    assert!(companion_location::resolve(&linked, Some(&scratch.path("home")), VERSION).is_err());
}
