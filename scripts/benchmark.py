#!/usr/bin/env python3
"""Measure local release-mode costs on disposable deterministic fixtures."""
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import zipfile

MIB = 1024 * 1024
META = b'{"uuid":"benchmark-0@example.org","name":"Benchmark","description":"Synthetic fixture","shell-version":["51"]}'


def create_zip(path, large):
    # Explicit root entries; stored bytes provide compressed-size pressure
    # while the deflated zero payload approaches the expanded-size limit.
    with zipfile.ZipFile(path, "w") as archive:
        archive.writestr("metadata.json", META)
        archive.writestr("extension.js", b"// synthetic fixture; never executed\n")
        archive.writestr("stored.bin", bytes(31 * MIB if large else MIB // 4))
        archive.writestr(
            "deflated.bin", bytes(96 * MIB if large else MIB // 4),
            compress_type=zipfile.ZIP_DEFLATED,
        )
        for index in range(4092 if large else 28):
            archive.writestr(f"file-{index:04}.txt", b"")
    print(f"archive_bytes={path.stat().st_size}", flush=True)


def run(*args):
    subprocess.run(args, check=True)


def measure(binary, mode, root):
    print(f"phase={mode}", flush=True)
    run("/usr/bin/time", "-f", "wall_seconds=%e peak_rss_kib=%M", binary, mode, root)


def main():
    if os.geteuid() == 0:
        raise SystemExit("Run as an ordinary user, never root")
    os.umask(0o077)
    repo = Path(__file__).resolve().parent.parent
    os.chdir(repo)
    run("cargo", "+1.89.0", "build", "--locked", "--release", "--example", "measure")
    # The project has no custom target-dir requirement. Query Cargo's actual
    # target directory rather than assuming target/ or using the user's PATH.
    import json
    metadata = json.loads(subprocess.check_output(
        ["cargo", "+1.89.0", "metadata", "--locked", "--no-deps", "--format-version", "1"]
    ))
    binary = Path(metadata["target_directory"]) / "release/examples/measure"
    run("git", "rev-parse", "HEAD")
    run("uname", "-smr")
    run("rustc", "+1.89.0", "--version")
    run("lscpu")
    # No cache dropping, elevated privileges or performance thresholds.
    # Repeat with fresh directories; OS caches may still be warm.
    for trial in range(1, 3):
        for size in ("small", "large"):
            print(f"trial={trial} size={size}", flush=True)
            with tempfile.TemporaryDirectory(prefix="extstream-bench-") as directory:
                root = Path(directory).resolve()
                run("stat", "-f", "-c", "filesystem=%T", root)
                (root / "work").mkdir()
                (root / "extensions").mkdir()
                create_zip(root / "fixture.zip", size == "large")
                measure(binary, "validate", root)
                measure(binary, "prepare", root)
                measure(binary, "fingerprint", root)
                destination = root / "extensions/benchmark-0@example.org"
                shutil.copytree(root / "work/staging/candidate", destination)
                (destination / "extension.js").write_bytes(b"// older synthetic tree\n")
                measure(binary, "transaction", root)
            with tempfile.TemporaryDirectory(prefix="extstream-registry-bench-") as directory:
                root = Path(directory).resolve()
                measure(binary, f"registry-{size}", root)


if __name__ == "__main__":
    main()
