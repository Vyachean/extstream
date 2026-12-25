#!/usr/bin/env python3
"""Test-only version overlay for a distinct-version Homebrew and GNOME fixture.

The overlay edits exactly the two root-package version fields (the [package]
version in Cargo.toml and the extstream entry in Cargo.lock) of an isolated
copy of the checked-out source. It never edits the repository, and its output
must never be published or used as an official release artifact.
"""

import argparse
import re
import sys
from pathlib import Path

from versioning import version_number


CARGO_VERSION = re.compile(r'^version = "([^"]+)"\s*$')
LOCK_ROOT = re.compile(r'(\[\[package\]\]\nname = "extstream"\nversion = ")([^"]+)(")')


def _package_version(manifest):
    """Return (index, value) of the version line inside the [package] table only."""
    lines = manifest.splitlines(keepends=True)
    try:
        start = lines.index("[package]\n")
    except ValueError:
        raise ValueError("Cargo.toml has no [package] table") from None
    for index in range(start + 1, len(lines)):
        if lines[index].startswith("["):
            break
        match = CARGO_VERSION.match(lines[index])
        if match:
            return index, match.group(1)
    raise ValueError("[package] has no version field")


def overlay_versions(root, new_version):
    """Rewrite the root version to new_version, leaving every other byte intact."""
    new_version = version_number(new_version)
    manifest_path = root / "Cargo.toml"
    lock_path = root / "Cargo.lock"
    manifest = manifest_path.read_text(encoding="utf-8")
    index, old_version = _package_version(manifest)
    version_number(old_version)
    if old_version == new_version:
        raise ValueError("Overlay version must differ from the source version")
    if tuple(map(int, new_version.split("."))) <= tuple(map(int, old_version.split("."))):
        raise ValueError("Overlay version must be newer than the source version")
    lines = manifest.splitlines(keepends=True)
    lines[index] = f'version = "{new_version}"\n'
    lock = lock_path.read_text(encoding="utf-8")
    matches = LOCK_ROOT.findall(lock)
    if len(matches) != 1 or matches[0][1] != old_version:
        raise ValueError("Cargo.lock does not pin exactly one matching root package")
    lock = LOCK_ROOT.sub(lambda match: match.group(1) + new_version + match.group(3), lock, count=1)
    # Write the lock first: a partially rewritten overlay is rejected by the
    # exact root-version checks above on any later use.
    lock_path.write_text(lock, encoding="utf-8")
    manifest_path.write_text("".join(lines), encoding="utf-8")
    return old_version, new_version


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("root", type=Path, help="isolated copy of the source tree")
    parser.add_argument("version", type=version_number)
    args = parser.parse_args()
    try:
        old, new = overlay_versions(args.root, args.version)
    except ValueError as error:
        print(error, file=sys.stderr)
        raise SystemExit(1)
    print(f"Overlay root version {old} -> {new}")
