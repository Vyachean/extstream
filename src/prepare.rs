//! Private package preparation. Does not modify the live extension tree.
use std::fs::{self, DirBuilder, File, Metadata, OpenOptions, Permissions};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

use crate::package::{self, MAX_ENTRIES, MAX_EXPANDED_BYTES, PackageError, PackageInfo};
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

// Normalize trailing separators and dot components before lstat; never
// reinterpret a parent component through a potentially linked ancestor.
fn normalized_absolute(path: &Path) -> Result<PathBuf, PackageError> {
    if !path.is_absolute() || path.components().any(|part| part == Component::ParentDir) {
        return Err(invalid(
            "Expected an absolute path without parent components",
        ));
    }
    Ok(path.components().collect())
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

/// Allocate a fresh workspace beneath a trusted private parent. The existing
/// destination parent is inspected only; it must be on the same filesystem.
/// The caller must choose paths outside all GNOME scan paths, with trusted
/// ancestors and no concurrent writers. This is not an authorization boundary.
/// On failure a workspace may remain; never infer readiness from its existence.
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
    DirBuilder::new().mode(0o700).create(&workspace)?;
    fs::set_permissions(&workspace, Permissions::from_mode(0o700))?;
    let package = package::stage(bytes, digest, uuid, gnome_major, &workspace)?;
    let candidate = workspace.join("candidate");
    compile_schemas(&candidate)?;
    let fingerprint = fingerprint_candidate(&candidate)?;
    File::open(&workspace)?.sync_all()?;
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
    let mut has_override = false;
    for item in fs::read_dir(&schemas)? {
        let item = item?;
        let name = item.file_name();
        let name = name.as_bytes();
        if name.ends_with(b".gschema.xml") || name.ends_with(b".gschema.override") {
            if !item.file_type()?.is_file() {
                return Err(invalid("Schema inputs must be regular files"));
            }
            has_xml |= name.ends_with(b".gschema.xml");
            has_override |= name.ends_with(b".gschema.override");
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
        return if has_override {
            Err(invalid("Schema overrides require source XML"))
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
/// Sync the same tree before returning. Not an installed-tree scanner or a
/// race-free proof against writers with access to the workspace.
pub fn fingerprint_candidate(root: &Path) -> Result<[u8; 32], PackageError> {
    if nix::unistd::geteuid().is_root() {
        return Err(invalid("Extstream must not run as root"));
    }
    let root = normalized_absolute(root)?;
    owned_directory(&root, true)?;
    let mut hash = Sha256::new();
    hash.update(b"extstream-candidate-v1\0");
    let mut budget = Budget {
        entries: 0,
        bytes: 0,
    };
    visit(&root, Path::new(""), &mut budget, &mut hash, 0)?;
    Ok(hash.finalize().into())
}

struct Budget {
    entries: usize,
    bytes: u64,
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
    if meta.uid() != nix::unistd::geteuid().as_raw() {
        return Err(invalid("Unexpected candidate owner"));
    }
    hash.update((name.len() as u64).to_be_bytes());
    hash.update(name);
    hash.update(mode.to_be_bytes());
    if meta.is_dir() && mode == 0o700 {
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
        File::open(path)?.sync_all()?;
    } else if meta.is_file() && matches!(mode, 0o600 | 0o700) && meta.nlink() == 1 {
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
        if read != meta.len() {
            return Err(invalid("Candidate file size changed"));
        }
        budget.bytes += read;
        file.sync_all()?;
    } else {
        return Err(invalid("Unexpected candidate type or permissions"));
    }
    Ok(())
}
