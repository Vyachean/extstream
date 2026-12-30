#!/usr/bin/env python3
"""Copy only validated standalone-link review evidence into root staging."""

import hashlib
import json
import os
import pathlib
import stat
import struct
import sys

NAMES = ("standalone-link-compact", "standalone-link-narrow", "standalone-link-dark")
EXTRA_FILES = ("standalone-link-atspi-failure.png",)
MAX_SIZE = 1_048_576


def export(source: pathlib.Path, destination: pathlib.Path) -> None:
    if source.is_symlink() or not source.is_dir():
        return
    destination.mkdir(mode=0o700, parents=True, exist_ok=True)
    if destination.is_symlink() or not destination.is_dir():
        raise ValueError("visual export path is not a real directory")
    os.chmod(destination, 0o700)
    owner = os.geteuid()
    if os.stat(destination).st_uid != owner:
        raise ValueError("visual export directory is not owned by the orchestrator")
    try:
        source_fd = os.open(source, os.O_RDONLY | getattr(os, "O_DIRECTORY", 0) |
                            getattr(os, "O_NOFOLLOW", 0))
    except OSError:
        return

    copied = set()
    try:
        for name in NAMES:
            for suffix in (".png", ".json"):
                filename = name + suffix
                try:
                    descriptor = os.open(filename, os.O_RDONLY | os.O_NONBLOCK |
                                         getattr(os, "O_NOFOLLOW", 0), dir_fd=source_fd)
                except OSError:
                    continue
                try:
                    info = os.fstat(descriptor)
                    if not stat.S_ISREG(info.st_mode) or info.st_size <= 0 or info.st_size > MAX_SIZE:
                        continue
                    with os.fdopen(descriptor, "rb", closefd=False) as stream:
                        raw = stream.read(MAX_SIZE + 1)
                    if len(raw) != info.st_size:
                        continue
                    outgoing = destination / filename
                    output = os.open(outgoing, os.O_WRONLY | os.O_CREAT | os.O_TRUNC |
                                     getattr(os, "O_NOFOLLOW", 0), 0o600)
                    with os.fdopen(output, "wb") as stream:
                        stream.write(raw)
                    os.chown(outgoing, owner, os.getegid())
                    os.chmod(outgoing, 0o600)
                    copied.add(filename)
                finally:
                    os.close(descriptor)
        for filename in EXTRA_FILES:
            try:
                descriptor = os.open(filename, os.O_RDONLY | os.O_NONBLOCK |
                                     getattr(os, "O_NOFOLLOW", 0), dir_fd=source_fd)
            except OSError:
                continue
            try:
                info = os.fstat(descriptor)
                if not stat.S_ISREG(info.st_mode) or info.st_size <= 0 or info.st_size > MAX_SIZE:
                    continue
                with os.fdopen(descriptor, "rb", closefd=False) as stream:
                    raw = stream.read(MAX_SIZE + 1)
                if len(raw) != info.st_size or raw[:8] != b"\x89PNG\r\n\x1a\n":
                    continue
                output = os.open(destination / filename, os.O_WRONLY | os.O_CREAT | os.O_TRUNC |
                                 getattr(os, "O_NOFOLLOW", 0), 0o600)
                with os.fdopen(output, "wb") as stream:
                    stream.write(raw)
                os.chown(destination / filename, owner, os.getegid())
                os.chmod(destination / filename, 0o600)
            finally:
                os.close(descriptor)
    finally:
        os.close(source_fd)

    # Validate complete pairs after the copy. Incomplete pairs remain available
    # as partial failure evidence and are not required to decode as a pair.
    for name in NAMES:
        png_name, json_name = name + ".png", name + ".json"
        if png_name not in copied or json_name not in copied:
            continue
        raw = (destination / png_name).read_bytes()
        record = json.loads((destination / json_name).read_text(encoding="utf-8"))
        if not isinstance(record, dict) or hashlib.sha256(raw).hexdigest() != record.get("sha256"):
            raise ValueError(f"{name} copied hash differs from capture manifest")
        if raw[:8] != b"\x89PNG\r\n\x1a\n" or raw[12:16] != b"IHDR":
            raise ValueError(f"{name} copied PNG header is invalid")
        dimensions = struct.unpack(">II", raw[16:24])
        if list(dimensions) != [record.get("width"), record.get("height")]:
            raise ValueError(f"{name} copied dimensions differ from capture manifest")


if __name__ == "__main__":
    if len(sys.argv) != 3:
        raise SystemExit("usage: export-gnome-link-captures.py SOURCE EXPORT")
    export(pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2]))
