#!/usr/bin/env python3
"""Generate checksums and a Homebrew formula from two CI-built archives."""
import argparse
import hashlib
import re
import tarfile
import time
from pathlib import Path

from companion_bundle import MAX_BUNDLE_BYTES, bundle_version, validate_bundle, validate_bundle_identity
from versioning import version_number

ARCHES = ("x86_64", "aarch64")
REPOSITORY = "https://github.com/Vyachean/extstream"
# Published archives through this exact release predate companion.zip.
LAST_HISTORICAL_VERSION = (1, 3, 1)
NOTICE_MEMBERS = ("extstream", "LICENSE", "THIRD-PARTY-LICENSES.txt", "BUILD-INFO.txt", "README.md")
COMPANION_MEMBER = "companion.zip"


class MissingReleaseRecord(ValueError):
    """A release is not visible yet in the paginated release listing."""


def companion_shape(version):
    """Return whether a published archive for version must contain companion.zip.

    Only historical versions are inferred from the version number. Candidate
    archives are never inferred: callers pass an explicit candidate_root.
    """
    return tuple(map(int, version_number(version).split("."))) > LAST_HISTORICAL_VERSION


def version_status(version, remote_tags):
    """Never republish a tag or create an older release than an existing tag."""
    current = tuple(map(int, version_number(version).split(".")))
    seen = []
    for line in remote_tags.splitlines():
        if not line:
            continue
        sha, separator, ref = line.partition("\t")
        if not separator or not re.fullmatch(r"[0-9a-f]{40}", sha) or not ref.startswith("refs/tags/v"):
            raise ValueError("Unexpected remote tag listing")
        try:
            parsed = tuple(map(int, version_number(ref.removeprefix("refs/tags/v")).split(".")))
        except ValueError:
            continue
        seen.append(parsed)
    if current in seen:
        return "existing"
    if any(tag > current for tag in seen):
        raise ValueError("Release version is older than an existing version tag")
    return "new"


def asset_name(version, arch):
    return f"extstream-{version}-linux-{arch}.tar.gz"


def validate_published_release(version, release):
    """Distinguish a complete published release from a partial or foreign one."""
    version_number(version)
    if release.get("tag_name") != f"v{version}" or release.get("draft") is not False:
        raise ValueError("Expected a published release with the exact tag")
    expected = {asset_name(version, arch) for arch in ARCHES} | {"SHA256SUMS", "extstream.rb"}
    assets = release.get("assets", [])
    names = [asset.get("name") for asset in assets]
    if len(names) != len(expected) or set(names) != expected:
        raise ValueError("Published release has missing or unexpected assets")
    for asset in assets:
        if asset.get("state") != "uploaded" or not isinstance(asset.get("size"), int) or asset["size"] <= 0:
            raise ValueError("Published release has an incomplete asset")
        if not re.fullmatch(r"sha256:[0-9a-f]{64}", asset.get("digest") or ""):
            raise ValueError("Published release asset digest is missing or invalid")


def validate_uploaded_release(version, release, directory, *, draft, expected_id=None):
    """Compare GitHub's uploaded asset metadata with the exact tested files.

    This does not trust a successful upload command alone. Missing digests,
    changed bytes/sizes, duplicate assets or an unexpected draft state fail.
    """
    if release.get("draft") is not draft:
        raise ValueError("Unexpected release publication state")
    if expected_id is not None and release.get("id") != expected_id:
        raise ValueError("Release ID differs from the created release")
    validate_published_release(version, dict(release, draft=False))
    if release.get("prerelease") is not (version.split(".")[0] == "0"):
        raise ValueError("Unexpected prerelease status")
    for asset in release["assets"]:
        local = directory / asset["name"]
        if local.stat().st_size != asset["size"] or asset["digest"] != f"sha256:{digest(local)}":
            raise ValueError(f"Uploaded asset differs from tested file: {asset['name']}")


def release_record(pages, version, *, required):
    version_number(version)
    if not isinstance(pages, list) or any(not isinstance(page, list) for page in pages):
        raise ValueError("Expected paginated release listing")
    matches = [
        release for page in pages for release in page
        if release.get("tag_name") == f"v{version}"
    ]
    if len(matches) > 1:
        raise ValueError("Missing or ambiguous release record")
    if required and not matches:
        raise MissingReleaseRecord("Release record is not visible yet")
    if not required and matches:
        raise ValueError("Release record already exists; inspect partial publication")
    return matches[0] if matches else None


def created_release_record(fetch_pages, version, *, timeout=60, interval=2,
                           monotonic=time.monotonic, sleep=time.sleep):
    """Wait briefly for a just-created release to appear in the listing.

    Only an absent record is retryable. API errors, duplicate tags, malformed
    listings, and invalid release identities fail immediately.
    """
    if timeout <= 0 or interval <= 0:
        raise ValueError("Release visibility timeout and interval must be positive")
    deadline = monotonic() + timeout
    while True:
        remaining = deadline - monotonic()
        if remaining <= 0:
            raise MissingReleaseRecord("Release record did not become visible within the deadline")
        try:
            record = release_record(fetch_pages(timeout=remaining), version, required=True)
        except MissingReleaseRecord:
            remaining = deadline - monotonic()
            if remaining <= 0:
                raise
            sleep(min(interval, remaining))
            continue
        if monotonic() >= deadline:
            raise MissingReleaseRecord("Release record became visible outside the deadline")
        release_id = record.get("id")
        if type(release_id) is not int or release_id <= 0:
            raise ValueError("Created release has no valid numeric ID")
        if record.get("tag_name") != f"v{version}":
            raise ValueError("Created release has the wrong tag")
        return record


def digest(path):
    hasher = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            hasher.update(chunk)
    return hasher.hexdigest()


def formula(version, hashes, *, companion=False):
    version_number(version)
    if set(hashes) != set(ARCHES) or any(
        not re.fullmatch(r"[0-9a-f]{64}", value) for value in hashes.values()
    ):
        raise ValueError("Expected two SHA-256 values")
    base = f"{REPOSITORY}/releases/download/v{version}"
    notices = '"LICENSE", "THIRD-PARTY-LICENSES.txt", "BUILD-INFO.txt", "README.md"'
    if companion:
        notices += f', "{COMPANION_MEMBER}"'
    return f'''# Generated by scripts/release.py from release archives; do not edit hashes.
class Extstream < Formula
  desc "Independent extension updater for GNOME"
  homepage "{REPOSITORY}"
  version "{version}"
  license "MIT"
  depends_on :linux

  on_intel do
    url "{base}/{asset_name(version, "x86_64")}"
    sha256 "{hashes["x86_64"]}"
  end

  on_arm do
    url "{base}/{asset_name(version, "aarch64")}"
    sha256 "{hashes["aarch64"]}"
  end

  def install
    bin.install "extstream"
    pkgshare.install {notices}
  end

  test do
    assert_equal "extstream #{{version}}", shell_output("#{{bin}}/extstream --version").strip
  end
end
'''


def published_index(version, release):
    """Derive both published index files from the release archive digests."""
    validate_published_release(version, release)
    assets = {asset["name"]: asset["digest"][7:] for asset in release["assets"]}
    hashes = {arch: assets[asset_name(version, arch)] for arch in ARCHES}
    expected = formula(version, hashes, companion=companion_shape(version))
    checksums = "".join(f"{hashes[arch]}  {asset_name(version, arch)}\n" for arch in ARCHES)
    for name, content in (("extstream.rb", expected), ("SHA256SUMS", checksums)):
        if assets[name] != hashlib.sha256(content.encode("ascii")).hexdigest():
            raise ValueError(f"Published {name} digest differs from archive metadata")
    return expected, checksums


# README uses ordinary inline Markdown links, not reference-style links.
# Convert its repository-relative file links at packaging time; keep the
# source README navigable locally and pin the installed copy to BUILD-INFO.
README_LINK = re.compile(r"\]\(([^)\n]+)\)")
REQUIRED_README_PATHS = {
    "docs/changes-1.0.md",
    "docs/cli-contract.md",
    "docs/compatibility.md",
    "docs/background-checks.md",
    "SECURITY.md",
    "contrib/systemd/extstream-check.service",
    "contrib/systemd/extstream-check.timer",
}


def validate_release_readme(text, commit):
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("Expected full README source commit SHA")
    prefix = f"{REPOSITORY}/blob/{commit}/"
    targets = set(README_LINK.findall(text))
    for target in targets:
        if not target.startswith(("https://", "#")):
            raise ValueError(f"Relative or unsupported packaged README link: {target!r}")
        if target.startswith(f"{REPOSITORY}/blob/") and not target.startswith(prefix):
            raise ValueError("Packaged README points to a different source revision")
    if not {prefix + path for path in REQUIRED_README_PATHS} <= targets:
        raise ValueError("Packaged README is missing commit-pinned documentation or units")


def render_release_readme(source, commit):
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("Expected full README source commit SHA")

    def replace(match):
        target = match.group(1)
        if target.startswith(("https://", "#")):
            return match.group(0)
        path, _, _ = target.partition("#")
        if (
            not re.fullmatch(r"[A-Za-z0-9_.-]+(?:/[A-Za-z0-9_.-]+)*", path)
            or any(part in (".", "..") for part in path.split("/"))
            or not (source.parent / path).is_file()
        ):
            raise ValueError(f"Invalid repository-relative README link: {target!r}")
        return f"]({REPOSITORY}/blob/{commit}/{target})"

    text = README_LINK.sub(replace, source.read_text(encoding="utf-8"))
    validate_release_readme(text, commit)
    return text


def validate_archive(path, version, arch, commit, *, candidate_root=None):
    """Validate one release archive.

    candidate_root explicitly selects the candidate shape: companion.zip is
    required and must exactly equal the bundle rendered from that checkout.
    Without it, the published shape follows the historical version boundary.
    """
    candidate = candidate_root is not None
    companion = candidate or companion_shape(version)
    expected = set(NOTICE_MEMBERS) | ({COMPANION_MEMBER} if companion else set())
    with tarfile.open(path, "r:gz") as archive:
        members = {}
        total = 0
        for member in archive:
            if member.name not in expected or member.name in members or not member.isfile():
                raise ValueError(f"Unexpected archive member: {member.name!r}")
            total += member.size
            if member.size <= 0 or total > 64 * 1024 * 1024:
                raise ValueError("Invalid archive member size")
            if member.name == COMPANION_MEMBER and member.size > MAX_BUNDLE_BYTES:
                raise ValueError("Companion bundle exceeds size limit")
            members[member.name] = member
        if set(members) != expected:
            raise ValueError("Incomplete release archive")
        if companion:
            data = archive.extractfile(members[COMPANION_MEMBER]).read()
            if candidate:
                if bundle_version(candidate_root)[0] != version:
                    raise ValueError("Candidate source version differs from the release version")
                validate_bundle(data, candidate_root)
            else:
                validate_bundle_identity(data, version)
        if not members["extstream"].mode & 0o111:
            raise ValueError("Release binary is not executable")
        # Published 0.x archives predate the commit-pinned documentation.
        # Preserve the historical preview upgrade path without accepting
        # broken documentation in a stable candidate.
        if version_number(version).split(".")[0] != "0":
            if members["README.md"].size > 256 * 1024:
                raise ValueError("Release README exceeds size limit")
            readme = archive.extractfile(members["README.md"]).read().decode("utf-8")
            validate_release_readme(readme, commit)
        info = archive.extractfile(members["BUILD-INFO.txt"]).read().decode("utf-8")
        fields = info.splitlines()
        if fields[:3] != [f"Version: {version}", f"Commit: {commit}", f"Architecture: {arch}"]:
            raise ValueError("Release build identity mismatch")
        # ELF64 little endian, machine 62 (x86-64) or 183 (AArch64).
        header = archive.extractfile(members["extstream"]).read(20)
        if header[:6] != b"\x7fELF\x02\x01" or len(header) != 20:
            raise ValueError("Expected a Linux ELF64 binary")
        machine = {"x86_64": 62, "aarch64": 183}[arch]
        if int.from_bytes(header[18:20], "little") != machine:
            raise ValueError("Binary architecture mismatch")


def archive_member_bytes(path, name, limit):
    with tarfile.open(path, "r:gz") as archive:
        member = archive.getmember(name)
        if not member.isfile() or not 0 < member.size <= limit:
            raise ValueError(f"Unexpected archive member size or type: {name!r}")
        return archive.extractfile(member).read()


def prepare(version, directory, commit, *, candidate_root=None):
    version_number(version)
    expected = {asset_name(version, arch) for arch in ARCHES}
    if {path.name for path in directory.glob("*.tar.gz")} != expected:
        raise ValueError("Unexpected or missing release archives")
    if not re.fullmatch(r"[0-9a-f]{40}", commit):
        raise ValueError("Expected a full source commit SHA")
    companion = candidate_root is not None or companion_shape(version)
    for arch in ARCHES:
        validate_archive(directory / asset_name(version, arch), version, arch, commit,
                         candidate_root=candidate_root)
    if companion:
        # Each architecture must ship the same bundle bytes, not merely valid ones.
        bundles = {archive_member_bytes(directory / asset_name(version, arch), COMPANION_MEMBER,
                                        MAX_BUNDLE_BYTES) for arch in ARCHES}
        if len(bundles) != 1:
            raise ValueError("Release architectures contain different companion bundles")
    hashes = {arch: digest(directory / asset_name(version, arch)) for arch in ARCHES}
    (directory / "SHA256SUMS").write_text(
        "".join(f"{hashes[arch]}  {asset_name(version, arch)}\n" for arch in ARCHES),
        encoding="ascii",
    )
    (directory / "extstream.rb").write_text(formula(version, hashes, companion=companion), encoding="utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("version", type=version_number)
    parser.add_argument("directory", type=Path)
    parser.add_argument("--commit", required=True)
    parser.add_argument("--candidate-root", type=Path,
                        help="checked-out candidate source; requires exact companion.zip validation")
    args = parser.parse_args()
    prepare(args.version, args.directory, args.commit, candidate_root=args.candidate_root)
