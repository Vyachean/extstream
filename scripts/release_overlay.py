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


PREDECESSOR = (1, 3, 1)
BREW_FIXTURE_VERSION = "1.4.0"
# Companion metadata encodes MAJOR*1000000 + MINOR*1000 + PATCH, so each part stays below 1000.
MAX_PART = 999


def _numeric(version):
    version_number(version)
    return tuple(int(part) for part in version.split("."))


def distinct_gate(version, mode):
    """Select the single distinct-version Homebrew gate for a candidate.

    Returns (kind, version). Kind is one of:
    - "fixture": the candidate is the published 1.3.1 predecessor's successor
      test; the test-only overlay (BREW_FIXTURE_VERSION) is the newer side. Local only.
    - "actual": the candidate is newer than 1.3.1; its own verified archives and
      formula are the newer side, in local or published mode.
    - "none": no distinct-version gate. Published 1.3.1 cannot be its own
      predecessor, and anything older than 1.3.1 has no gate.
    The second element is "-" when the kind is "none".
    """
    if mode not in ("local", "published"):
        raise ValueError("Mode must be local or published")
    current = _numeric(version)
    if current == PREDECESSOR:
        if mode == "local":
            return "fixture", BREW_FIXTURE_VERSION
        return "none", "-"
    if current > PREDECESSOR:
        return "actual", version
    return "none", "-"


def gnome_overlay_version(version):
    """Return the synthetic newer version for the GNOME Cellar refresh gate.

    It is the next patch of the current Cargo version, so the gate keeps working
    for every future release without a hardcoded literal.
    """
    major, minor, patch = _numeric(version)
    if max(major, minor) > MAX_PART or patch + 1 > MAX_PART:
        raise ValueError("Synthetic overlay version exceeds the companion numeric bounds")
    return f"{major}.{minor}.{patch + 1}"


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="command", required=True)
    apply = commands.add_parser("overlay", help="rewrite an isolated copy to the test-only version")
    apply.add_argument("root", type=Path, help="isolated copy of the source tree")
    apply.add_argument("version", type=version_number)
    plan = commands.add_parser("plan", help="print the distinct-version gate: KIND VERSION")
    plan.add_argument("version", type=version_number)
    plan.add_argument("mode", choices=("local", "published"))
    synthetic = commands.add_parser("gnome-version", help="print the next-patch GNOME overlay version")
    synthetic.add_argument("version", type=version_number)
    args = parser.parse_args(argv)
    try:
        if args.command == "overlay":
            old, new = overlay_versions(args.root, args.version)
            print(f"Overlay root version {old} -> {new}")
        elif args.command == "plan":
            kind, value = distinct_gate(args.version, args.mode)
            print(f"{kind} {value}")
        else:
            print(gnome_overlay_version(args.version))
    except ValueError as error:
        print(error, file=sys.stderr)
        raise SystemExit(1)


if __name__ == "__main__":
    main()
