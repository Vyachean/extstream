import hashlib
import io
import tarfile
import tempfile
import unittest
from pathlib import Path

from release import (
    ARCHES, REPOSITORY, REQUIRED_README_PATHS, asset_name, prepare,
    render_release_readme, validate_archive, validate_published_release,
    version_number, version_status, release_record, validate_uploaded_release,
    created_release_record, MissingReleaseRecord, companion_shape, formula, published_index,
)
from companion_bundle import render_bundle, validate_bundle_identity
from test_companion_bundle import make_root

COMMIT = "a" * 40
VERSION = "0.1.0"
CANDIDATE = "1.3.1"
REPO = Path(__file__).resolve().parents[1]


def make_archive(path, arch, commit=COMMIT, machine=None, extra=None,
                 version=VERSION, readme=b"Preview", companion=None):
    if machine is None:
        machine = {"x86_64": 62, "aarch64": 183}[arch]
    binary = b"\x7fELF\x02\x01" + bytes(12) + machine.to_bytes(2, "little")
    contents = {
        "extstream": binary,
        "LICENSE": b"MIT",
        "THIRD-PARTY-LICENSES.txt": b"Notices",
        "README.md": readme,
        "BUILD-INFO.txt": f"Version: {version}\nCommit: {commit}\nArchitecture: {arch}\nRust: 1.89.0\n".encode(),
    }
    if companion is not None:
        contents["companion.zip"] = companion
    with tarfile.open(path, "w:gz") as archive:
        for name, data in contents.items():
            member = tarfile.TarInfo(name)
            member.mode = 0o755 if name == "extstream" else 0o644
            member.size = len(data)
            archive.addfile(member, io.BytesIO(data))
        if extra:
            member = tarfile.TarInfo(extra)
            member.type = tarfile.SYMTYPE
            member.linkname = "/etc/passwd"
            archive.addfile(member)


class ReleaseTest(unittest.TestCase):
    def test_rejects_non_release_versions(self):
        for value in ("v0.1.0", "01.2.3", "0.1.0-rc.1", "1.2", "../1.2.3", "1.2.3\n"):
            with self.assertRaises(ValueError):
                version_number(value)

    def test_release_decision(self):
        tags = f"{COMMIT}\trefs/tags/v0.1.0\n{COMMIT}\trefs/tags/v0.9.0\n"
        self.assertEqual(version_status("0.1.0", ""), "new")
        self.assertEqual(version_status("0.9.0", tags), "existing")
        self.assertEqual(version_status("0.10.0", tags), "new")
        with self.assertRaises(ValueError):
            version_status("0.8.0", tags)
        with self.assertRaises(ValueError):
            version_status("0.10.0", "malformed")
        self.assertEqual(version_status("0.1.0", f"{COMMIT}\trefs/tags/v0.1.0-rc.1\n"), "new")

    def test_published_release_must_be_complete(self):
        names = [asset_name(VERSION, arch) for arch in ARCHES] + ["SHA256SUMS", "extstream.rb"]
        assets = [{"name": name, "state": "uploaded", "size": 1, "digest": "sha256:" + "a" * 64} for name in names]
        release = {"tag_name": f"v{VERSION}", "draft": False, "assets": assets}
        validate_published_release(VERSION, release)
        for invalid in (
            dict(release, draft=True),
            dict(release, tag_name="v0.2.0"),
            dict(release, assets=assets[:-1]),
            dict(release, assets=assets + [assets[0]]),
            dict(release, assets=[dict(assets[0], digest=None)] + assets[1:]),
            dict(release, assets=[dict(assets[0], state="starter")] + assets[1:]),
        ):
            with self.assertRaises(ValueError):
                validate_published_release(VERSION, invalid)

    def test_formula_and_checksums_match_exact_archives(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory)
            for arch in ARCHES:
                make_archive(path / asset_name(VERSION, arch), arch)
            prepare(VERSION, path, COMMIT)
            formula = (path / "extstream.rb").read_text()
            sums = (path / "SHA256SUMS").read_text()
            for arch in ARCHES:
                name = asset_name(VERSION, arch)
                checksum = hashlib.sha256((path / name).read_bytes()).hexdigest()
                self.assertIn(f'{checksum}  {name}\n', sums)
                self.assertIn(f'/v0.1.0/{name}"', formula)
                self.assertIn(f'sha256 "{checksum}"', formula)
            self.assertIn('version "0.1.0"', formula)
            (path / "unexpected.tar.gz").write_bytes(b"bad")
            with self.assertRaises(ValueError):
                prepare(VERSION, path, COMMIT)

    def test_stable_archive_requires_pinned_documentation(self):
        source = Path(__file__).resolve().parent.parent / "README.md"
        readme = render_release_readme(source, COMMIT)
        prefix = f"{REPOSITORY}/blob/{COMMIT}/"
        for path in REQUIRED_README_PATHS:
            self.assertIn(f"]({prefix}{path})", readme)
            self.assertNotIn(f"]({path})", readme)
        # The current README must lead to the user guide without changing
        # validation of already published stable archives.
        self.assertIn(f"]({prefix}docs/user-guide.md)", readme)
        with tempfile.TemporaryDirectory() as directory:
            archive = Path(directory) / "stable.tar.gz"
            make_archive(archive, "x86_64", version="1.0.0", readme=readme.encode())
            validate_archive(archive, "1.0.0", "x86_64", COMMIT)
            for broken in (
                readme.replace(prefix + "docs/cli-contract.md", "docs/cli-contract.md"),
                readme.replace(prefix, f"{REPOSITORY}/blob/main/"),
                "No documentation",
            ):
                make_archive(archive, "x86_64", version="1.0.0", readme=broken.encode())
                with self.assertRaises(ValueError):
                    validate_archive(archive, "1.0.0", "x86_64", COMMIT)
            # The already published preview has no pinned links.
            make_archive(archive, "x86_64")
            validate_archive(archive, VERSION, "x86_64", COMMIT)

    def test_readme_rejects_missing_relative_target(self):
        with tempfile.TemporaryDirectory() as directory:
            source = Path(directory) / "README.md"
            source.write_text("[missing](docs/missing.md)", encoding="utf-8")
            with self.assertRaisesRegex(ValueError, "Invalid repository-relative"):
                render_release_readme(source, COMMIT)

    def test_rejects_wrong_commit_machine_and_extra_member(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory)
            make_archive(path / asset_name(VERSION, "x86_64"), "x86_64")
            arm = path / asset_name(VERSION, "aarch64")
            for kwargs in ({"commit": "b" * 40}, {"machine": 62}, {"extra": "../escape"}):
                make_archive(arm, "aarch64", **kwargs)
                with self.assertRaises(ValueError):
                    prepare(VERSION, path, COMMIT)
                self.assertFalse((path / "extstream.rb").exists())


class CompanionReleaseTest(unittest.TestCase):
    """Candidate and published companion shapes are distinct and exact."""

    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.tmp = Path(self._tmp.name)
        self.source = make_root(self.tmp / "source", CANDIDATE)
        self.bundle = render_bundle(self.source)
        self.readme = render_release_readme(REPO / "README.md", COMMIT).encode()
        self.path = self.tmp / "archives"
        self.path.mkdir()

    def tearDown(self):
        self._tmp.cleanup()

    def write_candidate(self, bundles=None, version=CANDIDATE, readme=None):
        bundles = bundles or {}
        for arch in ARCHES:
            make_archive(self.path / asset_name(version, arch), arch, version=version,
                         readme=readme or self.readme, companion=bundles.get(arch, self.bundle))

    def test_candidate_formula_installs_companion_beside_notices(self):
        self.write_candidate()
        prepare(CANDIDATE, self.path, COMMIT, candidate_root=self.source)
        text = (self.path / "extstream.rb").read_text()
        self.assertIn('pkgshare.install "LICENSE", "THIRD-PARTY-LICENSES.txt", "BUILD-INFO.txt", '
                      '"README.md", "companion.zip"', text)
        sums = (self.path / "SHA256SUMS").read_text()
        for arch in ARCHES:
            name = asset_name(CANDIDATE, arch)
            self.assertIn(f"{hashlib.sha256((self.path / name).read_bytes()).hexdigest()}  {name}\n", sums)

    def test_candidate_requires_companion_and_rejects_historical_shape(self):
        make_archive(self.path / asset_name(CANDIDATE, "x86_64"), "x86_64", version=CANDIDATE, readme=self.readme)
        archive = self.path / asset_name(CANDIDATE, "x86_64")
        with self.assertRaises(ValueError):
            validate_archive(archive, CANDIDATE, "x86_64", COMMIT, candidate_root=self.source)
        # The same 1.3.1 archive without an explicit candidate remains a valid historical archive.
        validate_archive(archive, CANDIDATE, "x86_64", COMMIT)
        self.write_candidate()
        with self.assertRaises(ValueError):
            validate_archive(self.path / asset_name(CANDIDATE, "x86_64"), CANDIDATE, "x86_64", COMMIT)

    def test_candidate_rejects_tampered_and_identity_mismatched_bundles(self):
        tampered = bytearray(self.bundle)
        tampered[100] ^= 0x01
        self.write_candidate(bundles={"aarch64": bytes(tampered)})
        with self.assertRaises(ValueError):
            prepare(CANDIDATE, self.path, COMMIT, candidate_root=self.source)
        self.assertFalse((self.path / "extstream.rb").exists())
        # A checkout with a different Cargo version cannot validate this release's archives.
        other = make_root(self.tmp / "other", "1.3.2")
        self.write_candidate()
        with self.assertRaises(ValueError):
            prepare(CANDIDATE, self.path, COMMIT, candidate_root=other)
        # Archives carrying a bundle rendered for another version must fail too.
        self.write_candidate(bundles={arch: render_bundle(other) for arch in ARCHES})
        with self.assertRaises(ValueError):
            prepare(CANDIDATE, self.path, COMMIT, candidate_root=self.source)

    def test_architectures_must_not_disagree_on_bundle_bytes(self):
        # A second, separately valid source revision produces a different canonical bundle.
        changed = make_root(self.tmp / "changed", CANDIDATE)
        (changed / "LICENSE").write_text("Different license text\n")
        self.write_candidate(bundles={"aarch64": render_bundle(changed)})
        with self.assertRaises(ValueError):
            prepare(CANDIDATE, self.path, COMMIT, candidate_root=self.source)

    def test_published_companion_shape_validates_identity_without_source(self):
        next_version = "1.4.0"
        next_root = make_root(self.tmp / "next", next_version)
        next_bundle = render_bundle(next_root)
        self.write_candidate(bundles={arch: next_bundle for arch in ARCHES}, version=next_version)
        prepare(next_version, self.path, COMMIT)
        self.assertIn("companion.zip", (self.path / "extstream.rb").read_text())
        validate_bundle_identity(next_bundle, next_version)
        with self.assertRaises(ValueError):
            validate_bundle_identity(self.bundle, next_version)
        self.write_candidate(bundles={arch: self.bundle for arch in ARCHES}, version=next_version)
        with self.assertRaises(ValueError):
            prepare(next_version, self.path, COMMIT)

    def test_formula_and_published_index_select_shape_by_historical_boundary(self):
        hashes = {"x86_64": "a" * 64, "aarch64": "b" * 64}
        self.assertFalse(companion_shape("1.3.1"))
        self.assertTrue(companion_shape("1.3.2"))
        self.assertNotIn("companion.zip", formula(CANDIDATE, hashes))
        self.assertIn('"README.md", "companion.zip"', formula(CANDIDATE, hashes, companion=True))
        for version, companion in ((CANDIDATE, False), ("1.4.0", True)):
            expected = formula(version, hashes, companion=companion)
            sums = "".join(f"{hashes[arch]}  {asset_name(version, arch)}\n" for arch in ARCHES)
            digests = {asset_name(version, arch): "sha256:" + hashes[arch] for arch in ARCHES}
            digests["SHA256SUMS"] = "sha256:" + hashlib.sha256(sums.encode("ascii")).hexdigest()
            digests["extstream.rb"] = "sha256:" + hashlib.sha256(expected.encode("ascii")).hexdigest()
            assets = [{"name": name, "state": "uploaded", "size": 1, "digest": digest}
                      for name, digest in digests.items()]
            release = {"tag_name": f"v{version}", "draft": False, "assets": assets}
            self.assertEqual(published_index(version, release), (expected, sums))
        # A historical formula must not validate a companion-shape published release.
        stale = formula("1.4.0", hashes)
        sums = "".join(f"{hashes[arch]}  {asset_name('1.4.0', arch)}\n" for arch in ARCHES)
        digests = {asset_name("1.4.0", arch): "sha256:" + hashes[arch] for arch in ARCHES}
        digests["SHA256SUMS"] = "sha256:" + hashlib.sha256(sums.encode("ascii")).hexdigest()
        digests["extstream.rb"] = "sha256:" + hashlib.sha256(stale.encode("ascii")).hexdigest()
        release = {"tag_name": "v1.4.0", "draft": False, "assets": [
            {"name": name, "state": "uploaded", "size": 1, "digest": digest} for name, digest in digests.items()]}
        with self.assertRaises(ValueError):
            published_index("1.4.0", release)

    def test_release_workflow_triggers_on_companion_sources(self):
        text = (REPO / ".github" / "workflows" / "release.yml").read_text()
        self.assertIn("      - 'companion/**'\n", text)
        self.assertIn("--candidate-root", text)


if __name__ == "__main__":
    unittest.main()


class UploadedReleaseTest(unittest.TestCase):
    def test_compare_remote_draft_and_published_metadata_to_exact_files(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            names = [asset_name(VERSION, arch) for arch in ARCHES] + ["SHA256SUMS", "extstream.rb"]
            assets = []
            for name in names:
                data = name.encode()
                (root / name).write_bytes(data)
                assets.append({"name": name, "state": "uploaded", "size": len(data),
                               "digest": "sha256:" + hashlib.sha256(data).hexdigest()})
            draft = {"tag_name": f"v{VERSION}", "draft": True, "prerelease": True, "assets": assets}
            validate_uploaded_release(VERSION, draft, root, draft=True)
            validate_uploaded_release(VERSION, dict(draft, draft=False), root, draft=False)
            for change in (
                {"draft": False}, {"prerelease": False},
                {"assets": assets[:-1]}, {"assets": assets + assets[:1]},
                {"assets": [dict(assets[0], digest="sha256:" + "a" * 64)] + assets[1:]},
                {"assets": [dict(assets[0], size=1)] + assets[1:]},
                {"assets": [dict(assets[0], digest=None)] + assets[1:]},
            ):
                with self.subTest(change=change), self.assertRaises(ValueError):
                    validate_uploaded_release(VERSION, dict(draft, **change), root, draft=True)

    def test_release_record_refuses_existing_or_ambiguous_draft(self):
        draft = {"id": 42, "tag_name": f"v{VERSION}", "draft": True}
        self.assertIsNone(release_record([[]], VERSION, required=False))
        self.assertEqual(release_record([[draft]], VERSION, required=True), draft)
        for pages, required in (([[draft]], False), ([[]], True), ([[draft], [draft]], True)):
            with self.assertRaises(ValueError):
                release_record(pages, VERSION, required=required)

    def test_created_release_waits_only_for_missing_record(self):
        record = {"id": 42, "tag_name": f"v{VERSION}", "draft": True}
        responses = iter(([[]], [[record]]))
        now = [0.0]

        def sleep(seconds):
            now[0] += seconds

        self.assertEqual(
            created_release_record(lambda **kwargs: next(responses), VERSION, timeout=5,
                                   interval=1, monotonic=lambda: now[0], sleep=sleep),
            record,
        )
        self.assertEqual(now[0], 1.0)

    def test_created_release_persistent_missing_fails_after_bounded_wait(self):
        now = [0.0]
        calls = []

        def fetch(**kwargs):
            calls.append(None)
            return [[]]

        def sleep(seconds):
            now[0] += seconds

        with self.assertRaises(MissingReleaseRecord):
            created_release_record(fetch, VERSION, timeout=3, interval=2,
                                   monotonic=lambda: now[0], sleep=sleep)
        self.assertEqual(now[0], 3)
        self.assertEqual(len(calls), 2)

    def test_created_release_fails_immediately_for_bad_identity_or_visibility_error(self):
        record = {"id": 42, "tag_name": f"v{VERSION}", "draft": True}
        for bad in (
            {"id": 0, "tag_name": f"v{VERSION}"},
        ):
            with self.subTest(record=bad), self.assertRaises(ValueError):
                created_release_record(lambda **kwargs: [[bad]], VERSION)
        with self.assertRaisesRegex(PermissionError, "forbidden"):
            created_release_record(lambda **kwargs: (_ for _ in ()).throw(PermissionError("forbidden")), VERSION)
        duplicates = [[record], [dict(record, id=43)]]
        with self.assertRaisesRegex(ValueError, "ambiguous"):
            created_release_record(lambda **kwargs: duplicates, VERSION)

    def test_created_release_rejects_slow_success_at_deadline_and_bounds_fetch(self):
        now = [0.0]
        requested_timeouts = []
        record = {"id": 42, "tag_name": f"v{VERSION}", "draft": True}

        def fetch(*, timeout):
            requested_timeouts.append(timeout)
            now[0] += timeout
            return [[record]]

        with self.assertRaisesRegex(MissingReleaseRecord, "outside the deadline"):
            created_release_record(fetch, VERSION, timeout=5, monotonic=lambda: now[0],
                                   sleep=lambda _: None)
        self.assertEqual(requested_timeouts, [5])

    def test_wrong_tag_only_times_out_without_real_sleep(self):
        now = [0.0]
        wrong = {"id": 42, "tag_name": "v9.9.9", "draft": True}

        def fetch(**kwargs):
            return [[wrong]]

        def sleep(seconds):
            now[0] += seconds

        with self.assertRaises(MissingReleaseRecord):
            created_release_record(fetch, VERSION, timeout=3, interval=2,
                                   monotonic=lambda: now[0], sleep=sleep)
        self.assertEqual(now[0], 3)

    def test_uploaded_release_can_be_bound_to_created_id(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            names = [asset_name(VERSION, arch) for arch in ARCHES] + ["SHA256SUMS", "extstream.rb"]
            assets = []
            for name in names:
                data = name.encode()
                (root / name).write_bytes(data)
                assets.append({"name": name, "state": "uploaded", "size": len(data),
                               "digest": "sha256:" + hashlib.sha256(data).hexdigest()})
            draft = {"id": 42, "tag_name": f"v{VERSION}", "draft": True,
                     "prerelease": True, "assets": assets}
            validate_uploaded_release(VERSION, draft, root, draft=True, expected_id=42)
            with self.assertRaisesRegex(ValueError, "Release ID"):
                validate_uploaded_release(VERSION, draft, root, draft=True, expected_id=43)
