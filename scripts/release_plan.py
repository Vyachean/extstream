#!/usr/bin/env python3
"""Read-only release planning and deterministic version-bump validation.

The caller must supply a fresh remote snapshot, current main SHA and the
published release metadata. This module never pushes, tags or publishes.
"""
import argparse
import hashlib
import json
import re
import tomllib
from pathlib import Path

from release import ARCHES, asset_name, formula, validate_published_release, version_number


def version_tuple(version):
    return tuple(map(int, version_number(version).split(".")))


def next_version(version, bump):
    major, minor, patch = version_tuple(version)
    if bump == "major":
        return f"{major + 1}.0.0"
    if bump == "minor":
        return f"{major}.{minor + 1}.0"
    if bump == "patch":
        return f"{major}.{minor}.{patch + 1}"
    raise ValueError("Choose patch, minor or major")


def parse_tags(listing):
    tags = {}
    for line in listing.splitlines():
        sha, sep, ref = line.partition("\t")
        if not sep or not re.fullmatch(r"[0-9a-f]{40}", sha) or not ref.startswith("refs/tags/v"):
            raise ValueError("Unexpected remote tag listing")
        tag = ref.removeprefix("refs/tags/")
        try:
            version_number(tag[1:])
        except ValueError:
            # Non-release tags are not plain stable versions.
            continue
        if tag in tags:
            raise ValueError("Duplicate remote version tag")
        tags[tag] = sha
    return tags


def project_version(manifest, lock):
    package = tomllib.loads(manifest)["package"]
    if package["name"] != "extstream":
        raise ValueError("Unexpected project")
    version = version_number(package["version"])
    matches = [p for p in tomllib.loads(lock)["package"] if p["name"] == "extstream"]
    if len(matches) != 1 or matches[0].get("version") != version or "source" in matches[0]:
        raise ValueError("Cargo.toml and Cargo.lock project versions disagree")
    return version


def plan_release(manifest, lock, tap, tags, releases, source, main, bump):
    if not re.fullmatch(r"[0-9a-f]{40}", source) or main != source:
        raise ValueError("Dispatch revision is not exact current main")
    version = project_version(manifest, lock)
    current = f"v{version}"
    if version_tuple(version)[0] == 0:
        raise ValueError("Stable automation requires a published stable baseline")
    tags = parse_tags(tags)
    if not tags or current not in tags:
        raise ValueError("Current Cargo version has no remote release tag")
    records = {}
    for release in releases:
        tag = release.get("tag_name")
        if not isinstance(tag, str) or not tag.startswith("v"):
            continue
        try:
            version_number(tag[1:])
        except ValueError:
            continue
        if tag in records:
            raise ValueError("Ambiguous release metadata")
        records[tag] = release
    # A draft or orphan tag is a recovery problem, not a new bump.
    if set(tags) != set(records):
        raise ValueError("Version tags and release records disagree; inspect partial publication")
    for tag, release in records.items():
        if release.get("draft") is not False:
            raise ValueError("Unfinished draft release; recover it first")
        if release.get("prerelease") is not (version_tuple(tag[1:])[0] == 0):
            raise ValueError("Unexpected prerelease status for version tag")
    highest = max(tags, key=lambda tag: version_tuple(tag[1:]))
    if highest != current:
        raise ValueError("Current Cargo version is not the highest published release")
    release = records[current]
    validate_published_release(version, release)
    assets = {asset["name"]: asset["digest"][7:] for asset in release["assets"]}
    expected = formula(version, {arch: assets[asset_name(version, arch)] for arch in ARCHES})
    if tap != expected or assets["extstream.rb"] != hashlib.sha256(expected.encode()).hexdigest():
        raise ValueError("Previous Homebrew delivery is incomplete or differs from published formula")
    candidate = next_version(version, bump)
    if f"v{candidate}" in tags or f"v{candidate}" in records:
        raise ValueError("Candidate already exists")
    return {
        "source": source,
        "previous_version": version,
        "previous_commit": tags[current],
        "version": candidate,
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bump", required=True, choices=("patch", "minor", "major"))
    parser.add_argument("--source", required=True)
    parser.add_argument("--main", required=True)
    parser.add_argument("--tags", required=True, type=Path)
    parser.add_argument("--release-pages", required=True, type=Path)
    args = parser.parse_args()
    pages = json.loads(args.release_pages.read_text(encoding="utf-8"))
    if not isinstance(pages, list) or any(not isinstance(page, list) for page in pages):
        raise ValueError("Expected paginated release API results")
    result = plan_release(
        Path("Cargo.toml").read_text(encoding="utf-8"),
        Path("Cargo.lock").read_text(encoding="utf-8"),
        Path("Formula/extstream.rb").read_text(encoding="utf-8"),
        args.tags.read_text(encoding="utf-8"),
        [release for page in pages for release in page],
        args.source, args.main, args.bump,
    )
    print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
