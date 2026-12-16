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
    created_release_record, MissingReleaseRecord,
)

COMMIT = "a" * 40
VERSION = "0.1.0"


def make_archive(path, arch, commit=COMMIT, machine=None, extra=None,
                 version=VERSION, readme=b"Preview"):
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
