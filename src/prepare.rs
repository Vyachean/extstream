//! Private package preparation. Does not modify the live extension tree.
use std::fs::{self, DirBuilder, File, Metadata, OpenOptions, Permissions};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::package::{
    self, MAX_ENTRIES, MAX_EXPANDED_BYTES, PackageError, PackageInfo, normalized_absolute,
};
use crate::source::{ExtensionUuid, Sha256Digest};

#[derive(Debug)]
pub struct PreparedPackage {
    pub package: PackageInfo,
    pub candidate: PathBuf,
    pub fingerprint: [u8; 32],
}

fn invalid(message: &'static str) -> PackageError {
    PackageError::Invalid(message)
}

fn owned_directory(path: &Path, private: bool) -> Result<Metadata, PackageError> {
    let meta = fs::symlink_metadata(path)?;
    let forbidden = if private { 0o077 } else { 0o022 };
    if !meta.is_dir()
        || meta.uid() != nix::unistd::geteuid().as_raw()
        || meta.mode() & forbidden != 0
    {
        return Err(invalid("Expected a trusted user-owned directory"));
    }
    Ok(meta)
}

/// Allocate or reuse an empty private workspace beneath a trusted parent. The existing
/// destination parent is inspected only; it must be on the same filesystem.
/// The caller must choose paths outside all GNOME scan paths, with trusted
/// ancestors and no concurrent writers. This is not an authorization boundary.
/// On failure a workspace may remain; never infer readiness from its existence.
/// Nonempty workspaces are preserved and require explicit inspection.
pub fn prepare(
    bytes: &[u8],
    digest: Sha256Digest,
    uuid: &ExtensionUuid,
    gnome_major: u32,
    workspace: &Path,
    destination_parent: &Path,
) -> Result<PreparedPackage, PackageError> {
    if nix::unistd::geteuid().is_root() {
        return Err(invalid("Extstream must not run as root"));
    }
    let workspace = normalized_absolute(workspace)?;
    let destination_parent = normalized_absolute(destination_parent)?;
    let parent = workspace
        .parent()
        .ok_or_else(|| invalid("Invalid workspace"))?;
    let name = workspace
        .file_name()
        .ok_or_else(|| invalid("Invalid workspace"))?;
    let parent_meta = owned_directory(parent, true)?;
    let destination_meta = owned_directory(&destination_parent, false)?;
    let workspace = fs::canonicalize(parent)?.join(name);
    let destination = fs::canonicalize(&destination_parent)?;
    if parent_meta.dev() != destination_meta.dev()
        || workspace.starts_with(&destination)
        || destination.starts_with(&workspace)
    {
        return Err(invalid(
            "Workspace must be separate and on the destination filesystem",
        ));
    }
    #[cfg(test)]
    crate::faults::hit("prepare-workspace-create")?;
    match DirBuilder::new().mode(0o700).create(&workspace) {
        Ok(()) => fs::set_permissions(&workspace, Permissions::from_mode(0o700))?,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {
            owned_directory(&workspace, true)?;
            if fs::read_dir(&workspace)?.next().is_some() {
                return Err(invalid(
                    "Staging workspace is not empty; inspect and preserve it before retrying",
                ));
            }
        }
        Err(error) => return Err(error.into()),
    }
    let package = package::stage(bytes, digest, uuid, gnome_major, &workspace)?;
    let candidate = workspace.join("candidate");
    #[cfg(test)]
    crate::faults::hit("prepare-schema")?;
    compile_schemas(&candidate)?;
    #[cfg(test)]
    crate::faults::hit("prepare-fingerprint")?;
    let fingerprint = fingerprint_candidate(&candidate)?;
    File::open(&workspace)?.sync_all()?;
    #[cfg(test)]
    crate::faults::hit("prepare-parent-sync")?;
    File::open(parent)?.sync_all()?;
    Ok(PreparedPackage {
        package,
        candidate,
        fingerprint,
    })
}

fn compile_schemas(candidate: &Path) -> Result<(), PackageError> {
    let schemas = candidate.join("schemas");
    match fs::symlink_metadata(&schemas) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error.into()),
        Ok(meta) if !meta.is_dir() => return Err(invalid("schemas must be a directory")),
        Ok(_) => {}
    }
    let mut has_xml = false;
    let mut has_auxiliary = false;
    for item in fs::read_dir(&schemas)? {
        let item = item?;
        let name = item.file_name();
        let name = name.as_bytes();
        let is_schema = name.ends_with(b".gschema.xml");
        let is_auxiliary = name.ends_with(b".gschema.override") || name.ends_with(b".enums.xml");
        if is_schema || is_auxiliary {
            if !item.file_type()?.is_file() {
                return Err(invalid("Schema inputs must be regular files"));
            }
            has_xml |= is_schema;
            has_auxiliary |= is_auxiliary;
        }
    }
    let compiled = schemas.join("gschemas.compiled");
    match fs::symlink_metadata(&compiled) {
        Ok(meta) if has_xml && meta.is_file() => fs::remove_file(&compiled)?,
        Ok(_) => return Err(invalid("Compiled schemas require source XML")),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    if !has_xml {
        return if has_auxiliary {
            Err(invalid("Schema auxiliary inputs require source XML"))
        } else {
            Ok(())
        };
    }

    // Fixed host executables, no shell, inherited environment or package code.
    // prlimit applies bounds before exec; the parent also enforces wall time.
    let mut child = Command::new("/usr/bin/prlimit")
        .args([
            "--as=536870912",
            "--fsize=134217728",
            "--cpu=10",
            "--core=0",
            "--",
        ])
        .arg("/usr/bin/glib-compile-schemas")
        .arg("--strict")
        .arg(&schemas)
        .current_dir(&schemas)
        .env_clear()
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => break,
            Ok(Some(_)) => return Err(invalid("Schema compilation failed")),
            Ok(None) if start.elapsed() < Duration::from_secs(15) => {
                std::thread::sleep(Duration::from_millis(20));
            }
            result => {
                let _ = child.kill();
                let _ = child.wait();
                return match result {
                    Err(error) => Err(error.into()),
                    _ => Err(invalid("Schema compilation timed out")),
                };
            }
        }
    }
    let meta = fs::symlink_metadata(&compiled)?;
    if !meta.is_file() || meta.len() == 0 || meta.len() > MAX_EXPANDED_BYTES {
        return Err(invalid("Invalid compiled schema output"));
    }
    fs::set_permissions(compiled, Permissions::from_mode(0o600))?;
    Ok(())
}

/// Hash a private candidate's relative paths, file types, normalized modes,
/// sizes and contents in deterministic order, including empty directories.
/// Sync the same tree before returning. Not a race-free proof against writers.
pub fn fingerprint_candidate(root: &Path) -> Result<[u8; 32], PackageError> {
    fingerprint(root, true, true, false)
}

/// Read-only fingerprint for user-owned installed files. Accept ordinary
/// non-writable-by-others modes; hash exact modes so permission edits differ.
/// The same digest format is used for candidates and installed trees. This
/// snapshot is not permission to replace files or proof of source provenance.
pub fn fingerprint_installed(root: &Path) -> Result<[u8; 32], PackageError> {
    fingerprint(root, false, false, false)
}

/// Flush a validated installed tree before recording a durable intent.
pub(crate) fn sync_installed(root: &Path) -> Result<[u8; 32], PackageError> {
    fingerprint(root, false, true, false)
}

/// Compare a verified pending package with the tree delivered by GNOME.
/// Shell recreates directories with its own umask rather than renaming the
/// complete tree. Ignore only directory mode differences which independently
/// pass the installed-tree safety checks; file modes, types, names, bytes,
/// ownership, device, entry/size limits and empty directories still matter.
/// This is not a replacement for the exact installed fingerprint.
pub fn fingerprint_delivery(root: &Path) -> Result<[u8; 32], PackageError> {
    fingerprint(root, false, false, true)
}

fn fingerprint(
    root: &Path,
    candidate: bool,
    sync: bool,
    delivery: bool,
) -> Result<[u8; 32], PackageError> {
    if nix::unistd::geteuid().is_root() {
        return Err(invalid("Extstream must not run as root"));
    }
    let root = normalized_absolute(root)?;
    let meta = owned_directory(&root, candidate)?;
    let mut hash = Sha256::new();
    if delivery {
        hash.update(b"extstream-native-delivery-v1\0");
    } else {
        hash.update(b"extstream-candidate-v1\0");
    }
    let mut budget = Budget {
        entries: 0,
        bytes: 0,
        device: meta.dev(),
        candidate,
        sync,
        delivery,
    };
    visit(&root, Path::new(""), &mut budget, &mut hash, 0)?;
    Ok(hash.finalize().into())
}

struct Budget {
    entries: usize,
    bytes: u64,
    device: u64,
    candidate: bool,
    sync: bool,
    delivery: bool,
}

fn visit(
    root: &Path,
    relative: &Path,
    budget: &mut Budget,
    hash: &mut Sha256,
    depth: usize,
) -> Result<(), PackageError> {
    let path = if relative.as_os_str().is_empty() {
        root.to_path_buf()
    } else {
        root.join(relative)
    };
    let name = relative.as_os_str().as_bytes();
    if depth > 32 || name.len() > 1024 {
        return Err(invalid("Candidate path exceeds limits"));
    }
    let meta = fs::symlink_metadata(&path)?;
    let mode = meta.mode() & 0o7777;
    if meta.uid() != nix::unistd::geteuid().as_raw() || meta.dev() != budget.device {
        return Err(invalid("Unexpected tree owner or filesystem"));
    }
    let directory_mode = if budget.candidate {
        mode == 0o700
    } else {
        mode & 0o7022 == 0 && mode & 0o500 == 0o500
    };
    let file_mode = if budget.candidate {
        matches!(mode, 0o600 | 0o700)
    } else {
        mode & 0o7022 == 0 && mode & 0o400 != 0
    };
    hash.update((name.len() as u64).to_be_bytes());
    hash.update(name);
    let hashed_mode = if budget.delivery && meta.is_dir() {
        0o700u32
    } else {
        mode
    };
    hash.update(hashed_mode.to_be_bytes());
    if meta.is_dir() && directory_mode {
        hash.update(b"D");
        let mut children = Vec::new();
        for item in fs::read_dir(&path)? {
            budget.entries += 1;
            if budget.entries > MAX_ENTRIES {
                return Err(invalid("Candidate entry limit exceeded"));
            }
            children.push(item?.file_name());
        }
        children.sort();
        for child in children {
            visit(root, &relative.join(child), budget, hash, depth + 1)?;
        }
        if budget.sync {
            File::open(path)?.sync_all()?;
        }
    } else if meta.is_file() && file_mode && meta.nlink() == 1 {
        let remaining = MAX_EXPANDED_BYTES - budget.bytes;
        if meta.len() > remaining {
            return Err(invalid("Candidate byte limit exceeded"));
        }
        let mut file = OpenOptions::new()
            .read(true)
            .custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK)
            .open(path)?;
        let opened = file.metadata()?;
        if !opened.is_file()
            || opened.dev() != meta.dev()
            || opened.ino() != meta.ino()
            || opened.len() != meta.len()
            || opened.mode() != meta.mode()
            || opened.uid() != meta.uid()
            || opened.nlink() != 1
        {
            return Err(invalid("Candidate file changed"));
        }
        hash.update(b"F");
        hash.update(meta.len().to_be_bytes());
        let mut buf = [0u8; 8192];
        let mut read = 0u64;
        loop {
            let count = file.read(&mut buf)?;
            if count == 0 {
                break;
            }
            read += count as u64;
            if read > meta.len() {
                return Err(invalid("Candidate file size changed"));
            }
            hash.update(&buf[..count]);
        }
        let after = file.metadata()?;
        if read != meta.len()
            || after.len() != opened.len()
            || after.mode() != opened.mode()
            || after.nlink() != opened.nlink()
            || after.uid() != opened.uid()
            || after.mtime() != opened.mtime()
            || after.mtime_nsec() != opened.mtime_nsec()
            || after.ctime() != opened.ctime()
            || after.ctime_nsec() != opened.ctime_nsec()
        {
            return Err(invalid("Tree file changed during fingerprint"));
        }
        budget.bytes += read;
        if budget.sync {
            file.sync_all()?;
        }
    } else {
        return Err(invalid("Unexpected candidate type or permissions"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Cursor, Write};
    use zip::{ZipWriter, write::SimpleFileOptions};

    #[test]
    fn preparation_errors_preserve_live_tree_and_unknown_remnants() {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data) in [
            (
                "metadata.json",
                r#"{"uuid":"test@example.org","name":"Fixture","description":"Test","shell-version":["51"]}"#.as_bytes(),
            ),
            ("extension.js", b"new".as_slice()),
        ] {
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(data).unwrap();
        }
        let bytes = zip.finish().unwrap().into_inner();
        let digest = Sha256Digest::from_bytes(Sha256::digest(&bytes).into());
        let uuid = "test@example.org".parse().unwrap();
        for point in [
            "prepare-workspace-create",
            "prepare-create-candidate",
            "prepare-entry-write",
            "prepare-entry-sync",
            "prepare-candidate-sync",
            "prepare-schema",
            "prepare-fingerprint",
            "prepare-parent-sync",
        ] {
            let root = std::env::temp_dir().join(format!(
                "extstream-preparation-{}-{point}",
                std::process::id()
            ));
            DirBuilder::new().mode(0o700).create(&root).unwrap();
            struct Cleanup(PathBuf);
            impl Drop for Cleanup {
                fn drop(&mut self) {
                    let _ = fs::remove_dir_all(&self.0);
                }
            }
            let _cleanup = Cleanup(root.clone());
            let destination = root.join("extensions");
            let live = destination.join("test@example.org");
            DirBuilder::new().mode(0o700).create(&destination).unwrap();
            DirBuilder::new().mode(0o700).create(&live).unwrap();
            fs::write(live.join("extension.js"), b"old").unwrap();
            let original = fingerprint_installed(&live).unwrap();
            let workspace = root.join("staging");
            crate::faults::arm(point);
            assert!(prepare(&bytes, digest, &uuid, 51, &workspace, &destination).is_err());
            assert!(crate::faults::consumed(), "{point}");
            assert_eq!(fingerprint_installed(&live).unwrap(), original);
            if workspace.join("candidate").exists() {
                let marker = workspace.join("candidate/unknown");
                fs::write(&marker, b"preserve").unwrap();
                assert!(prepare(&bytes, digest, &uuid, 51, &workspace, &destination).is_err());
                assert_eq!(fs::read(marker).unwrap(), b"preserve");
            } else {
                assert!(prepare(&bytes, digest, &uuid, 51, &workspace, &destination).is_ok());
            }
            assert_eq!(fingerprint_installed(&live).unwrap(), original);
        }
    }
}
