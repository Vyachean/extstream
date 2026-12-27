//! Trusted discovery of the running CLI's companion package.
//!
//! The recognized layout is chosen from the canonical running executable only.
//! There is no PATH search, argv[0] trust, symlink fallback or user-supplied
//! override. Every component of the executable and package paths must be a
//! non-symlink owned by root or the effective user, without group or world
//! write. Any mismatch fails closed with the path and the recovery to try.

use std::ffi::OsStr;
use std::fs::{self, Metadata, OpenOptions};
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

use crate::companion_bundle::{CompanionError, MAX_BUNDLE_BYTES, numeric_version};

const EXECUTABLE: &str = "extstream";
const MANUAL_EXECUTABLE: &str = ".local/bin/extstream";
const MANUAL_PACKAGE_DIR: &str = ".local/share/extstream-package";
const BREW_PACKAGE: &str = "share/extstream/companion.zip";
const UNPACKED_PACKAGE: &str = "companion.zip";

/// The distribution layout that produced the running executable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Distribution {
    /// `$HOME/.local/bin/extstream` from the manual installer.
    Manual,
    /// `Cellar/extstream/<version>/bin/extstream` in a Homebrew keg.
    Homebrew,
    /// Any other canonical path; the package sits beside the executable.
    Unpacked,
}

/// The verified executable and the package path that belongs to it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installation {
    distribution: Distribution,
    executable: PathBuf,
    package: PathBuf,
}

impl Installation {
    pub fn distribution(&self) -> Distribution {
        self.distribution
    }

    /// The canonical absolute executable. Stable launchers are separate.
    pub fn executable(&self) -> &Path {
        &self.executable
    }

    /// The package path to read with [`read_package`].
    pub fn package(&self) -> &Path {
        &self.package
    }
}

/// Resolve the running executable and its package for this build.
pub fn running() -> Result<Installation, CompanionError> {
    let executable = std::env::current_exe()
        .and_then(fs::canonicalize)
        .map_err(|_| CompanionError::new("Cannot determine the running Extstream executable"))?;
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    resolve(&executable, home.as_deref(), env!("CARGO_PKG_VERSION"))
}

/// Resolve the launcher used by the GNOME login hook from the canonical
/// running executable. Homebrew uses one exact prefix-level symlink; manual
/// and unpacked installs launch the verified executable directly. This does
/// not inspect argv, PATH, or require the companion bundle to exist.
pub fn login_launcher(executable: &Path, home: Option<&Path>) -> Result<PathBuf, CompanionError> {
    check_chain(executable, Leaf::Executable)?;
    if executable.file_name() != Some(OsStr::new(EXECUTABLE)) {
        return Err(CompanionError::new(
            "Running executable is not named extstream",
        ));
    }

    if let Some(home) = home.and_then(|path| fs::canonicalize(path).ok())
        && home.join(MANUAL_EXECUTABLE) == executable
    {
        check_chain(&home, Leaf::Directory)?;
        return Ok(executable.to_path_buf());
    }
    if executable.ends_with(MANUAL_EXECUTABLE) {
        return Err(CompanionError::new(
            "Manual executable does not match canonical HOME",
        ));
    }

    let parts: Vec<&OsStr> = executable
        .components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect();
    if parts.contains(&OsStr::new("Cellar")) {
        let tail = [
            "Cellar",
            EXECUTABLE,
            env!("CARGO_PKG_VERSION"),
            "bin",
            EXECUTABLE,
        ];
        if parts.len() < tail.len()
            || !parts[parts.len() - tail.len()..]
                .iter()
                .map(|part| part.to_string_lossy())
                .zip(tail)
                .all(|(actual, expected)| actual == expected)
        {
            return Err(CompanionError::new(
                "Running executable is not in the canonical Homebrew keg layout",
            ));
        }
        let prefix = executable
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .and_then(Path::parent)
            .and_then(Path::parent)
            .ok_or_else(|| CompanionError::new("Homebrew executable has no canonical prefix"))?;
        let launcher = prefix.join("bin").join(EXECUTABLE);
        check_chain(prefix, Leaf::Directory)?;
        let metadata = fs::symlink_metadata(&launcher)
            .map_err(|_| CompanionError::new(format!("{} is missing", launcher.display())))?;
        if !metadata.file_type().is_symlink() || !trusted_owner(&metadata) {
            return Err(CompanionError::new(format!(
                "{} is not a trusted Homebrew launcher symlink",
                launcher.display()
            )));
        }
        check_chain(
            launcher
                .parent()
                .ok_or_else(|| CompanionError::new("Launcher has no parent"))?,
            Leaf::Directory,
        )?;
        let expected_relative = PathBuf::from("..")
            .join("Cellar")
            .join(EXECUTABLE)
            .join(env!("CARGO_PKG_VERSION"))
            .join("bin")
            .join(EXECUTABLE);
        let target = fs::read_link(&launcher)
            .map_err(|_| CompanionError::new("Cannot read Homebrew launcher link"))?;
        if target != expected_relative && target != executable {
            return Err(CompanionError::new(format!(
                "{} has an unexpected target",
                launcher.display()
            )));
        }
        if fs::canonicalize(&launcher).ok().as_deref() != Some(executable) {
            return Err(CompanionError::new(format!(
                "{} does not resolve to the running executable",
                launcher.display()
            )));
        }
        return Ok(launcher);
    }
    Ok(executable.to_path_buf())
}

/// Pure resolution with explicit inputs. Production passes the canonical
/// running executable, `$HOME` and the compiled version; tests pass temporary
/// layouts. No input chooses the package other than the recognized layout.
pub fn resolve(
    executable: &Path,
    home: Option<&Path>,
    version: &str,
) -> Result<Installation, CompanionError> {
    numeric_version(version)?;
    check_chain(executable, Leaf::Executable)?;
    if executable.file_name() != Some(OsStr::new(EXECUTABLE)) {
        return Err(CompanionError::new(format!(
            "Running executable {} is not named extstream",
            executable.display()
        )));
    }

    // HOME may be an alias such as /home -> /var/home; the canonical directory
    // is the only one compared with the canonical executable. Its ancestry is
    // then validated like any other trusted path.
    let manual = match home.and_then(|home| fs::canonicalize(home).ok()) {
        Some(home) if home.join(MANUAL_EXECUTABLE) == executable => {
            check_chain(&home, Leaf::Directory)?;
            Some(
                home.join(MANUAL_PACKAGE_DIR)
                    .join(format!("companion-{version}.zip")),
            )
        }
        _ if executable.ends_with(MANUAL_EXECUTABLE) => {
            return Err(CompanionError::new(format!(
                "{} is at a manual-install location that does not match the canonical HOME; refusing to use an adjacent package",
                executable.display()
            )));
        }
        _ => None,
    };
    let brew = brew_package(executable, version)?;
    let (distribution, package) = match (manual, brew) {
        (Some(_), Some(_)) => {
            return Err(CompanionError::new(
                "Executable matches more than one recognized distribution layout; refusing ambiguous package",
            ));
        }
        (Some(package), None) => (Distribution::Manual, package),
        (None, Some(package)) => (Distribution::Homebrew, package),
        (None, None) => {
            let parent = executable
                .parent()
                .ok_or_else(|| CompanionError::new("Executable has no parent directory"))?;
            (Distribution::Unpacked, parent.join(UNPACKED_PACKAGE))
        }
    };
    check_chain(&package, Leaf::File).map_err(|error| {
        CompanionError::new(format!(
            "{error}. Reinstall the Extstream release matching version {version}, then retry."
        ))
    })?;
    Ok(Installation {
        distribution,
        executable: executable.to_path_buf(),
        package,
    })
}

/// Homebrew kegs are recognized only by the exact `Cellar/extstream/<version>/bin/extstream`
/// tail for this build. Any other Cellar path is refused rather than treated as unpacked.
fn brew_package(executable: &Path, version: &str) -> Result<Option<PathBuf>, CompanionError> {
    let parts: Vec<&OsStr> = executable
        .components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect();
    if !parts.contains(&OsStr::new("Cellar")) {
        return Ok(None);
    }
    let tail = [
        OsStr::new("Cellar"),
        OsStr::new(EXECUTABLE),
        OsStr::new(version),
        OsStr::new("bin"),
        OsStr::new(EXECUTABLE),
    ];
    if parts.len() < tail.len() || parts[parts.len() - tail.len()..] != tail {
        return Err(CompanionError::new(format!(
            "Homebrew layout must be .../Cellar/extstream/{version}/bin/extstream; refusing {}",
            executable.display()
        )));
    }
    let keg = executable
        .parent()
        .and_then(Path::parent)
        .ok_or_else(|| CompanionError::new("Homebrew executable has no keg directory"))?;
    Ok(Some(keg.join(BREW_PACKAGE)))
}

/// Read the package once, after the path and the opened file are both trusted.
/// The file is limited to the bundle maximum and must be a regular file.
pub fn read_package(package: &Path) -> Result<Vec<u8>, CompanionError> {
    check_chain(package, Leaf::File)?;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
        .open(package)
        .map_err(|_| {
            CompanionError::new(format!(
                "Cannot open companion package {}",
                package.display()
            ))
        })?;
    let metadata = file.metadata().map_err(|_| {
        CompanionError::new(format!(
            "Cannot inspect companion package {}",
            package.display()
        ))
    })?;
    if !metadata.is_file() || !trusted_owner_and_mode(&metadata) {
        return Err(CompanionError::new(format!(
            "Companion package {} is not a private regular file owned by root or you",
            package.display()
        )));
    }
    if metadata.len() > MAX_BUNDLE_BYTES as u64 {
        return Err(CompanionError::new(
            "Companion package exceeds the 1 MiB limit",
        ));
    }
    let mut data = Vec::with_capacity(metadata.len() as usize);
    (&file)
        .take(MAX_BUNDLE_BYTES as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| {
            CompanionError::new(format!(
                "Cannot read companion package {}",
                package.display()
            ))
        })?;
    if data.len() > MAX_BUNDLE_BYTES {
        return Err(CompanionError::new(
            "Companion package exceeds the 1 MiB limit",
        ));
    }
    Ok(data)
}

#[derive(Debug, Clone, Copy)]
enum Leaf {
    Directory,
    Executable,
    File,
}

fn trusted_owner_and_mode(metadata: &Metadata) -> bool {
    trusted_owner(metadata) && metadata.mode() & 0o022 == 0
}

fn trusted_owner(metadata: &Metadata) -> bool {
    let uid = nix::unistd::geteuid().as_raw();
    metadata.uid() == 0 || metadata.uid() == uid
}

/// Walk every component from `/`, refusing symlinks, untrusted owners and
/// group/world-writable entries, then require the leaf kind. The final
/// canonical comparison catches any other resolution difference.
fn check_chain(path: &Path, leaf: Leaf) -> Result<(), CompanionError> {
    if !path.is_absolute()
        || path
            .components()
            .any(|part| !matches!(part, Component::RootDir | Component::Normal(_)))
    {
        return Err(CompanionError::new(format!(
            "{} is not an absolute canonical path",
            path.display()
        )));
    }
    let names: Vec<&OsStr> = path
        .components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect();
    let mut current = PathBuf::from("/");
    for (index, name) in names.iter().enumerate() {
        current.push(name);
        let last = index + 1 == names.len();
        let metadata = fs::symlink_metadata(&current).map_err(|_| {
            CompanionError::new(format!("{} is missing or inaccessible", current.display()))
        })?;
        if metadata.file_type().is_symlink() {
            return Err(CompanionError::new(format!(
                "{} is a symbolic link",
                current.display()
            )));
        }
        if !trusted_owner_and_mode(&metadata) {
            return Err(CompanionError::new(format!(
                "{} has an untrusted owner or is group/world writable",
                current.display()
            )));
        }
        let kind = match (leaf, last) {
            (_, false) | (Leaf::Directory, true) => metadata.is_dir(),
            (Leaf::File, true) => metadata.is_file(),
            (Leaf::Executable, true) => metadata.is_file() && metadata.mode() & 0o111 != 0,
        };
        if !kind {
            return Err(CompanionError::new(format!(
                "{} is not the expected {}",
                current.display(),
                match leaf {
                    Leaf::Directory => "directory",
                    Leaf::Executable => "regular executable",
                    Leaf::File => "regular file",
                }
            )));
        }
    }
    if fs::canonicalize(path).ok().as_deref() != Some(path) {
        return Err(CompanionError::new(format!(
            "{} is not canonical",
            path.display()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn group_writable_keg_and_launcher_parent_refuse_real_resolvers() {
        // Keep this fixture below the private checkout, not /tmp: the trust
        // resolver correctly rejects /tmp's shared writable ancestry first.
        let root = std::env::current_dir()
            .unwrap()
            .join("target")
            .join(format!(
                "extstream-companion-trust-{}-{}",
                std::process::id(),
                std::thread::current().name().unwrap_or("test")
            ));
        let version = env!("CARGO_PKG_VERSION");
        let prefix = root.join("brew");
        let keg = prefix.join("Cellar/extstream").join(version);
        let launcher_parent = prefix.join("bin");
        let launcher = launcher_parent.join(EXECUTABLE);
        fs::create_dir_all(&keg).unwrap();
        fs::create_dir_all(&launcher_parent).unwrap();
        let executable = keg.join("bin/extstream");
        fs::create_dir_all(executable.parent().unwrap()).unwrap();
        fs::write(&executable, b"fixture").unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
        fs::create_dir_all(keg.join("share/extstream")).unwrap();
        fs::write(keg.join("share/extstream/companion.zip"), b"fixture").unwrap();
        std::os::unix::fs::symlink(
            PathBuf::from("..")
                .join("Cellar/extstream")
                .join(version)
                .join("bin/extstream"),
            &launcher,
        )
        .unwrap();

        fs::set_permissions(&root, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&prefix, fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&keg, fs::Permissions::from_mode(0o775)).unwrap();
        assert!(resolve(&executable, None, version).is_err());

        fs::set_permissions(&keg, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&launcher_parent, fs::Permissions::from_mode(0o775)).unwrap();
        assert!(login_launcher(&executable, None).is_err());

        fs::set_permissions(&launcher_parent, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(login_launcher(&executable, None).unwrap(), launcher);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn trusted_owner_and_mode_rejects_group_writable_metadata() {
        let root = std::env::current_dir()
            .unwrap()
            .join("target")
            .join(format!(
                "extstream-companion-mode-{}-{}",
                std::process::id(),
                std::thread::current().name().unwrap_or("test")
            ));
        fs::create_dir_all(&root).unwrap();
        fs::set_permissions(&root, fs::Permissions::from_mode(0o775)).unwrap();
        assert!(!trusted_owner_and_mode(
            &fs::symlink_metadata(&root).unwrap()
        ));
        fs::remove_dir_all(root).unwrap();
    }
}
