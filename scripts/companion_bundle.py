#!/usr/bin/env python3
"""Deterministic offline companion.zip renderer and strict validator.

The bundle is rendered from a fixed flat allowlist of companion sources plus the
project LICENSE. Cargo.toml is the only version source. Validation re-renders the
canonical archive from the same sources and requires exact byte equality, so no
mutable digest is trusted. This module performs no network access, runs no GNOME
code and does not install anything.
"""
import argparse
import io
import json
import os
import re
import stat
import sys
import tomllib
import zipfile
from pathlib import Path

from versioning import version_number

COMPANION_FILES = ("metadata.json", "extension.js", "prefs.js", "preferences-ui.js", "preferences-ui-composition.js", "preferences-ui-controls.js", "preferences-ui-lifecycle.js", "preferences-window-lifecycle.js", "preferences-refresh.js", "preferences-source-list.js", "preferences-source-flow.js", "preferences-source-review.js", "preferences-operation.js", "preferences-presentation.js", "preferences-overview.js", "preferences-add-view.js", "preferences-install-flow.js", "preferences-source-view.js", "client.js", "client-io.js", "client-flags.js", "client-process.js", "client-trust.js", "client-errors.js", "client-operations.js", "client-sources.js", "client-json.js", "client-views.js", "client-review.js", "poll.js", "config.js", "install-link.js", "install-link-app.js")
BUNDLE_FILES = COMPANION_FILES + ("LICENSE",)
# Exact previously published layout. It is accepted only by identity checks for
# the named releases; candidates always use BUNDLE_FILES byte-for-byte.
LEGACY_BUNDLE_FILES = ("metadata.json", "extension.js", "prefs.js", "client.js", "poll.js", "config.js", "LICENSE")
LEGACY_RELEASES = {"1.4.0", "1.4.1", "1.4.2", "1.4.3"}
CONFIG_PLACEHOLDER = (
    b"// Replaced by setup/package rendering with the trusted canonical executable.\n"
    b"// A source checkout deliberately has no executable configured.\n"
    b"export const executablePath = null;\n"
)
MAX_SOURCE_BYTES = 256 * 1024
MAX_BUNDLE_BYTES = 1024 * 1024
# The DOS epoch is the earliest representable ZIP timestamp; it is fixed for every build.
FIXED_TIME = (1980, 1, 1, 0, 0, 0)
UNIX_CREATE_SYSTEM = 3
REGULAR_FILE_MODE = stat.S_IFREG | 0o644
METADATA_NAME = "metadata.json"
EXTENSION_UUID = "extstream@vyachean.github.io"
# GNOME majors are decimal strings without a leading zero; future majors need no code change.
GNOME_MAJOR = re.compile(r"[1-9][0-9]{1,2}")


class BundleError(ValueError):
    """The companion sources or a candidate bundle are not acceptable."""


def _lstat(path):
    try:
        return path.lstat()
    except OSError as error:
        raise BundleError(f"Missing or unreadable companion source: {path.name}") from error


def _read_regular(path):
    """Read one allowlisted source; never allocate more than the source limit plus one byte."""
    if not stat.S_ISREG(_lstat(path).st_mode):
        raise BundleError(f"Companion source is not a regular file: {path.name}")
    try:
        descriptor = os.open(path, os.O_RDONLY | os.O_NOFOLLOW)
    except OSError as error:
        raise BundleError(f"Missing or unreadable companion source: {path.name}") from error
    with os.fdopen(descriptor, "rb") as handle:
        # Re-check the opened object so a path swapped after lstat cannot be followed.
        if not stat.S_ISREG(os.fstat(handle.fileno()).st_mode):
            raise BundleError(f"Companion source is not a regular file: {path.name}")
        data = handle.read(MAX_SOURCE_BYTES + 1)
    if len(data) > MAX_SOURCE_BYTES:
        raise BundleError(f"Companion source exceeds size limit: {path.name}")
    return data


def numeric_version(value):
    """Return (plain SemVer, GNOME numeric version) within deterministic bounds."""
    try:
        version = version_number(value)
    except (TypeError, ValueError) as error:
        raise BundleError("Expected a plain MAJOR.MINOR.PATCH version") from error
    major, minor, patch = (int(part) for part in version.split("."))
    if major > 999 or minor > 999 or patch > 999:
        raise BundleError("Version exceeds deterministic metadata bounds")
    return version, major * 1000000 + minor * 1000 + patch


def bundle_version(root):
    """Return (SemVer, GNOME numeric version) from Cargo.toml within deterministic bounds."""
    try:
        manifest = tomllib.loads((Path(root) / "Cargo.toml").read_text(encoding="utf-8"))
        value = manifest["package"]["version"]
    except (KeyError, TypeError, ValueError, tomllib.TOMLDecodeError) as error:
        raise BundleError("Cargo.toml has no plain MAJOR.MINOR.PATCH package version") from error
    return numeric_version(value)


def read_sources(root):
    """Read exactly the allowlisted sources, rejecting links, directories and placeholder drift."""
    root = Path(root)
    companion = root / "companion"
    if not stat.S_ISDIR(_lstat(companion).st_mode):
        raise BundleError("companion/ is not a plain directory")
    sources = {name: _read_regular(companion / name) for name in COMPANION_FILES}
    sources["LICENSE"] = _read_regular(root / "LICENSE")
    if sources["config.js"] != CONFIG_PLACEHOLDER:
        raise BundleError("companion/config.js must remain the null placeholder")
    return sources


def check_identity(metadata):
    """Require the fixed extension UUID and a nonempty, unique list of GNOME major strings."""
    if metadata.get("uuid") != EXTENSION_UUID:
        raise BundleError("Companion metadata UUID is not the fixed extstream UUID")
    shells = metadata.get("shell-version")
    if (not isinstance(shells, list) or not shells
            or not all(isinstance(major, str) and GNOME_MAJOR.fullmatch(major) for major in shells)
            or len(set(shells)) != len(shells)):
        raise BundleError("Companion metadata shell-version must be a nonempty unique list of GNOME major strings")


def render_metadata(source, version, numeric):
    data = json.loads(source.decode("utf-8"))
    if not isinstance(data, dict):
        raise BundleError("companion/metadata.json must be a JSON object")
    check_identity(data)
    data["version-name"] = version
    data["version"] = numeric
    return (json.dumps(data, indent=2) + "\n").encode("utf-8")


def render_bundle(root):
    """Return the canonical companion.zip bytes for the sources under root."""
    version, numeric = bundle_version(root)
    sources = read_sources(root)
    sources[METADATA_NAME] = render_metadata(sources[METADATA_NAME], version, numeric)
    buffer = io.BytesIO()
    with zipfile.ZipFile(buffer, "w", compression=zipfile.ZIP_STORED) as archive:
        for name in BUNDLE_FILES:
            info = zipfile.ZipInfo(name, date_time=FIXED_TIME)
            info.compress_type = zipfile.ZIP_STORED
            info.create_system = UNIX_CREATE_SYSTEM
            info.external_attr = REGULAR_FILE_MODE << 16
            archive.writestr(info, sources[name])
    data = buffer.getvalue()
    if len(data) > MAX_BUNDLE_BYTES:
        raise BundleError("Rendered companion bundle exceeds size limit")
    return data


def _read_entries(data, allowed_layouts=(BUNDLE_FILES,)):
    """Return (name, bytes) pairs after container, allowlist and stored-only checks."""
    if not isinstance(data, bytes):
        raise BundleError("Companion bundle must be bytes")
    if len(data) > MAX_BUNDLE_BYTES:
        raise BundleError("Companion bundle exceeds size limit")
    try:
        archive = zipfile.ZipFile(io.BytesIO(data))
    except zipfile.BadZipFile as error:
        raise BundleError("Companion bundle is not a valid ZIP archive") from error
    with archive:
        infos = archive.infolist()
        names = [info.filename for info in infos]
        if len(set(names)) != len(names):
            raise BundleError("Companion bundle contains duplicate entries")
        for info in infos:
            mode = info.external_attr >> 16
            if info.filename.endswith("/") or not stat.S_ISREG(mode):
                raise BundleError(f"Companion bundle entry is not a regular file: {info.filename!r}")
            if not any(info.filename in layout for layout in allowed_layouts):
                raise BundleError(f"Unexpected companion bundle entry: {info.filename!r}")
            # Canonical entries are stored; this also bounds every read below.
            if info.compress_type != zipfile.ZIP_STORED or info.file_size > MAX_SOURCE_BYTES:
                raise BundleError(f"Companion bundle entry is not canonical stored data: {info.filename!r}")
        if not any(names == list(layout) for layout in allowed_layouts):
            raise BundleError("Companion bundle entries differ from the fixed allowlist")
        try:
            return [(info.filename, archive.read(info)) for info in infos]
        except (zipfile.BadZipFile, RuntimeError, EOFError, OSError) as error:
            raise BundleError("Companion bundle entry is corrupt") from error


def validate_bundle(data, root):
    """Raise BundleError unless data is exactly the canonical bundle for root's sources."""
    _read_entries(data)
    if data != render_bundle(root):
        raise BundleError("Companion bundle bytes differ from canonical rendering")


def validate_bundle_identity(data, version):
    """Structurally check a published bundle whose sources are not available.

    Published archives cannot be re-rendered without a checkout, so this checks the
    fixed allowlist, null executable placeholder, extension UUID, GNOME majors and
    exact release version only. Candidate archives must instead use validate_bundle
    against checked-out sources.
    """
    _, numeric = numeric_version(version)
    legacy = version in LEGACY_RELEASES
    entries_list = _read_entries(data, (BUNDLE_FILES, LEGACY_BUNDLE_FILES) if legacy else (BUNDLE_FILES,))
    entries = dict(entries_list)
    if entries["config.js"] != CONFIG_PLACEHOLDER:
        raise BundleError("Published companion bundle has a configured executable path")
    try:
        metadata = json.loads(entries[METADATA_NAME].decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise BundleError("Published companion metadata is not JSON") from error
    if not isinstance(metadata, dict):
        raise BundleError("Published companion metadata must be a JSON object")
    check_identity(metadata)
    if metadata.get("version-name") != version or metadata.get("version") != numeric:
        raise BundleError("Published companion bundle version differs from the release version")


def main(argv=None):
    default_root = Path(__file__).resolve().parents[1]
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, default=default_root, help="repository root")
    commands = parser.add_subparsers(dest="command", required=True)
    render = commands.add_parser("render", help="write the canonical bundle")
    render.add_argument("output", type=Path)
    validate = commands.add_parser("validate", help="check a bundle byte-for-byte")
    validate.add_argument("bundle", type=Path)
    args = parser.parse_args(argv)
    try:
        if args.command == "render":
            args.output.write_bytes(render_bundle(args.root))
        else:
            with args.bundle.open("rb") as handle:
                validate_bundle(handle.read(MAX_BUNDLE_BYTES + 1), args.root)
    except (BundleError, OSError) as error:
        print(error, file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
