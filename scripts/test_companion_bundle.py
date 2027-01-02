import hashlib
import io
import json
import os
import shutil
import stat
import tempfile
import unittest
import warnings
import zipfile
from pathlib import Path

from companion_bundle import (
    BUNDLE_FILES, CONFIG_PLACEHOLDER, FIXED_TIME, MAX_BUNDLE_BYTES, BundleError,
    LEGACY_BUNDLE_FILES,
    bundle_version, main, render_bundle, validate_bundle, validate_bundle_identity,
)
from release import ARCHES

REPO = Path(__file__).resolve().parents[1]
SOURCE_FILES = ("metadata.json", "extension.js", "prefs.js", "preferences-ui.js", "preferences-ui-composition.js", "preferences-ui-controls.js", "preferences-ui-lifecycle.js", "preferences-window-lifecycle.js", "preferences-refresh.js", "preferences-source-list.js", "preferences-source-flow.js", "preferences-source-review.js", "preferences-operation.js", "preferences-presentation.js", "preferences-overview.js", "preferences-add-view.js", "preferences-install-flow.js", "preferences-source-view.js", "client.js", "client-io.js", "client-flags.js", "client-process.js", "client-trust.js", "client-errors.js", "client-operations.js", "client-sources.js", "client-json.js", "client-views.js", "client-review.js", "poll.js", "config.js", "install-link.js", "install-link-app.js")


def make_root(directory, version="1.3.1"):
    root = Path(directory)
    (root / "companion").mkdir(parents=True, exist_ok=True)
    (root / "Cargo.toml").write_text(f'[package]\nname = "extstream"\nversion = "{version}"\n')
    shutil.copyfile(REPO / "LICENSE", root / "LICENSE")
    for name in SOURCE_FILES:
        shutil.copyfile(REPO / "companion" / name, root / "companion" / name)
    return root


def rebuild(entries):
    """Build a ZIP from (ZipInfo-or-name, bytes) pairs; duplicates are allowed for tests.

    Names become canonical regular stored entries, so a rejection can only come from
    the content or identity being tested, never from a zero external_attr container.
    """
    buffer = io.BytesIO()
    with warnings.catch_warnings():
        warnings.simplefilter("ignore", UserWarning)
        with zipfile.ZipFile(buffer, "w", compression=zipfile.ZIP_STORED) as archive:
            for target, data in entries:
                info = canonical_info(target) if isinstance(target, str) else target
                archive.writestr(info, data)
    return buffer.getvalue()


def entries_of(data):
    with zipfile.ZipFile(io.BytesIO(data)) as archive:
        return [(info.filename, archive.read(info.filename)) for info in archive.infolist()]


def with_metadata(bundle, mutate):
    """Rebuild a bundle after mutating its metadata.json object in place."""
    entries = []
    for name, data in entries_of(bundle):
        if name == "metadata.json":
            metadata = json.loads(data)
            mutate(metadata)
            data = (json.dumps(metadata, indent=2) + "\n").encode()
        entries.append((name, data))
    return rebuild(entries)


def canonical_info(name, mode=stat.S_IFREG | 0o644):
    info = zipfile.ZipInfo(name, date_time=FIXED_TIME)
    info.compress_type = zipfile.ZIP_STORED
    info.create_system = 3
    info.external_attr = mode << 16
    return info


# Identity drift that a published or source-side check must reject, with the message fragment
# that proves the identity rule (not the container rule) caused the rejection.
IDENTITY_DRIFT = (
    ("wrong uuid", lambda m: m.update(uuid="other@example.org"), "UUID"),
    ("missing uuid", lambda m: m.pop("uuid"), "UUID"),
    ("empty shell list", lambda m: m.update({"shell-version": []}), "shell-version"),
    ("string shell", lambda m: m.update({"shell-version": "51"}), "shell-version"),
    ("integer shell", lambda m: m.update({"shell-version": [51]}), "shell-version"),
    ("duplicate shell", lambda m: m.update({"shell-version": ["51", "51"]}), "shell-version"),
    ("dotted shell", lambda m: m.update({"shell-version": ["3.38"]}), "shell-version"),
    ("leading zero shell", lambda m: m.update({"shell-version": ["051"]}), "shell-version"),
    ("mixed invalid shell", lambda m: m.update({"shell-version": ["51", "x"]}), "shell-version"),
    ("nested shell", lambda m: m.update({"shell-version": [["51"]]}), "shell-version"),
)


class CompanionBundleTest(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.tmp = Path(self._tmp.name)
        self.root = make_root(self.tmp / "source")
        self.bundle = render_bundle(self.root)

    def tearDown(self):
        self._tmp.cleanup()

    def assertRejected(self, data, root=None):
        with self.assertRaises(BundleError):
            validate_bundle(data, root or self.root)

    def test_render_is_reproducible_across_build_dirs_and_mtimes(self):
        first = render_bundle(self.root)
        for name in BUNDLE_FILES:
            path = self.root / ("LICENSE" if name == "LICENSE" else f"companion/{name}")
            os.utime(path, (1_000_000_000, 1_000_000_000))
        copied = make_root(self.tmp / "other-build")
        second = render_bundle(self.root)
        third = render_bundle(copied)
        self.assertEqual(first, second)
        self.assertEqual(first, third)
        self.assertEqual(hashlib.sha256(first).hexdigest(), hashlib.sha256(third).hexdigest())
        validate_bundle(first, self.root)

    def test_bundle_has_fixed_flat_zip_identity(self):
        with zipfile.ZipFile(io.BytesIO(self.bundle)) as archive:
            self.assertEqual(archive.comment, b"")
            infos = archive.infolist()
        self.assertEqual([info.filename for info in infos], list(BUNDLE_FILES))
        for info in infos:
            self.assertEqual(info.date_time, FIXED_TIME)
            self.assertEqual(info.compress_type, zipfile.ZIP_STORED)
            self.assertEqual(info.external_attr >> 16, stat.S_IFREG | 0o644)
            self.assertEqual(info.extra, b"")
            self.assertEqual(info.comment, b"")

    def test_both_release_architectures_render_identical_bytes(self):
        outputs = []
        for arch in ARCHES:
            build = make_root(self.tmp / f"build-{arch}")
            output = self.tmp / f"{arch}.zip"
            self.assertEqual(main(["--root", str(build), "render", str(output)]), 0)
            outputs.append(output.read_bytes())
        self.assertEqual(outputs[0], outputs[1])
        self.assertEqual(outputs[0], self.bundle)

    def test_cargo_version_drives_metadata_and_overrides_stale_template(self):
        root = make_root(self.tmp / "bumped", version="2.4.7")
        data = render_bundle(root)
        metadata = dict(entries_of(data))["metadata.json"]
        parsed = json.loads(metadata)
        self.assertEqual(parsed["version-name"], "2.4.7")
        self.assertEqual(parsed["version"], 2004007)
        self.assertEqual(parsed["uuid"], "extstream@vyachean.github.io")
        self.assertEqual(parsed["shell-version"], ["51"])
        self.assertEqual(parsed["name"], "Extstream")
        self.assertNotIn(b"1.3.1", metadata)
        validate_bundle(data, root)

    def test_stale_bundle_is_rejected_after_cargo_version_changes(self):
        (self.root / "Cargo.toml").write_text('[package]\nname = "extstream"\nversion = "1.3.2"\n')
        self.assertRejected(self.bundle)
        self.assertEqual(bundle_version(self.root), ("1.3.2", 1003002))

    def test_version_bounds_and_malformed_versions(self):
        self.assertEqual(bundle_version(make_root(self.tmp / "max", "999.999.999")), ("999.999.999", 999999999))
        for version in ("01.2.3", "1.2", "1.2.3.4", "1.2.3-rc.1", "1.2.3+build", "v1.2.3",
                        "1000.0.0", "1.1000.0", "1.0.1000", "1.2.-3", "a.b.c"):
            with self.subTest(version=version):
                root = make_root(self.tmp / f"bad-{version.replace('.', '_').replace('+', 'p')}", version)
                with self.assertRaises(BundleError):
                    render_bundle(root)

    def test_missing_or_non_string_version_is_rejected(self):
        (self.root / "Cargo.toml").write_text('[package]\nname = "extstream"\n')
        with self.assertRaises(BundleError):
            render_bundle(self.root)
        (self.root / "Cargo.toml").write_text('[package]\nname = "extstream"\nversion = 1\n')
        with self.assertRaises(BundleError):
            render_bundle(self.root)

    def test_truncated_appended_empty_and_oversized_bundles_are_rejected(self):
        self.assertRejected(self.bundle[:-1])
        self.assertRejected(self.bundle + b"\0")
        self.assertRejected(b"")
        self.assertRejected(self.bundle + b"\0" * (MAX_BUNDLE_BYTES - len(self.bundle) + 1))

    def test_single_byte_corruption_is_rejected(self):
        for offset in list(range(0, len(self.bundle), 997)) + [len(self.bundle) - 1]:
            with self.subTest(offset=offset):
                altered = bytearray(self.bundle)
                altered[offset] ^= 0x01
                self.assertRejected(bytes(altered))

    def test_metadata_identity_or_version_tampering_is_rejected(self):
        entries = entries_of(self.bundle)
        for old, new in ((b'"version-name": "1.3.1"', b'"version-name": "9.9.9"'),
                         (b"1003001", b"9009001"),
                         (b"extstream@vyachean.github.io", b"other@example.org")):
            with self.subTest(replacement=new):
                tampered = [(name, data.replace(old, new) if name == "metadata.json" else data)
                            for name, data in entries]
                self.assertRejected(rebuild(tampered))

    def test_unexpected_directory_link_duplicate_and_extra_entries_are_rejected(self):
        entries = entries_of(self.bundle)
        self.assertRejected(rebuild(entries + [("extra.js", b"x")]))
        self.assertRejected(rebuild(entries + [("companion/", b"")]))
        self.assertRejected(rebuild([(canonical_info("companion/"), b"")] + entries))
        self.assertRejected(rebuild(entries[:1] + [entries[0]] + entries[1:]))
        self.assertRejected(rebuild([(canonical_info(name, stat.S_IFLNK | 0o777), data)
                                     if name == "poll.js" else (name, data) for name, data in entries]))
        self.assertRejected(rebuild([(name, data) for name, data in entries if name != "poll.js"]))
        self.assertRejected(rebuild([("companion/" + name, data) for name, data in entries]))
        self.assertRejected(rebuild([(name.lower() if name == "LICENSE" else name, data)
                                     for name, data in entries]))

    def test_entries_with_altered_payload_or_non_canonical_container_are_rejected(self):
        entries = entries_of(self.bundle)
        self.assertRejected(rebuild([(name, data + b"\n" if name == "client.js" else data)
                                     for name, data in entries]))
        self.assertRejected(rebuild([(name, data) for name, data in entries[:-1]] + [("LICENSE", b"")]))
        buffer = io.BytesIO()
        with zipfile.ZipFile(buffer, "w", compression=zipfile.ZIP_DEFLATED) as archive:
            for name, data in entries:
                archive.writestr(name, data)
        self.assertRejected(buffer.getvalue())
        commented = io.BytesIO()
        with zipfile.ZipFile(commented, "w", compression=zipfile.ZIP_STORED) as archive:
            archive.comment = b"local build"
            for name, data in entries:
                archive.writestr(name, data)
        self.assertRejected(commented.getvalue())

    def test_config_with_development_path_is_never_rendered(self):
        dev = 'export const executablePath = "/home/node/workspace/target/release/extstream";\n'
        (self.root / "companion" / "config.js").write_text(dev)
        with self.assertRaises(BundleError):
            render_bundle(self.root)
        tampered = rebuild([(name, dev.encode() if name == "config.js" else data)
                            for name, data in entries_of(self.bundle)])
        self.assertRejected(tampered, make_root(self.tmp / "clean"))

    def test_config_placeholder_is_exact_and_retained(self):
        self.assertIn(b"export const executablePath = null;\n", self.bundle)
        self.assertEqual(dict(entries_of(self.bundle))["config.js"], CONFIG_PLACEHOLDER)

    def test_source_allowlist_ignores_unlisted_files(self):
        (self.root / "companion" / "test-client.js").write_text("// test only\n")
        (self.root / "companion" / "evil.js").write_text("// not packaged\n")
        (self.root / "companion" / "nested").mkdir()
        (self.root / "companion" / "nested" / "x.js").write_text("// no recursion\n")
        data = render_bundle(self.root)
        self.assertEqual([name for name, _ in entries_of(data)], list(BUNDLE_FILES))
        self.assertEqual(data, self.bundle)

    def test_source_links_directories_and_missing_files_are_rejected(self):
        secret = self.tmp / "secret.js"
        secret.write_text("// outside\n")
        target = self.root / "companion" / "poll.js"
        target.unlink()
        os.symlink(secret, target)
        with self.assertRaises(BundleError):
            render_bundle(self.root)
        target.unlink()
        shutil.copyfile(REPO / "companion" / "poll.js", target)
        (self.root / "LICENSE").unlink()
        os.symlink(secret, self.root / "LICENSE")
        with self.assertRaises(BundleError):
            render_bundle(self.root)
        (self.root / "LICENSE").unlink()
        (self.root / "LICENSE").mkdir()
        with self.assertRaises(BundleError):
            render_bundle(self.root)
        (self.root / "LICENSE").rmdir()
        (self.root / "companion" / "client.js").unlink()
        with self.assertRaises(BundleError):
            render_bundle(self.root)

    def test_oversized_source_is_rejected(self):
        (self.root / "companion" / "prefs.js").write_bytes(b"x" * (256 * 1024 + 1))
        with self.assertRaises(BundleError):
            render_bundle(self.root)

    def test_published_identity_rejects_wrong_version_config_and_compression(self):
        validate_bundle_identity(self.bundle, "1.3.1")
        for version in ("1.3.2", "1.3", "v1.3.1"):
            with self.subTest(version=version), self.assertRaises(BundleError):
                validate_bundle_identity(self.bundle, version)
        entries = entries_of(self.bundle)
        configured = rebuild([(name, b'export const executablePath = "/x";\n' if name == "config.js" else data)
                              for name, data in entries])
        with self.assertRaises(BundleError):
            validate_bundle_identity(configured, "1.3.1")
        buffer = io.BytesIO()
        with zipfile.ZipFile(buffer, "w", compression=zipfile.ZIP_DEFLATED) as archive:
            for name, data in entries:
                archive.writestr(name, data)
        with self.assertRaises(BundleError):
            validate_bundle_identity(buffer.getvalue(), "1.3.1")
        with self.assertRaises(BundleError):
            validate_bundle_identity(self.bundle[:-1], "1.3.1")

    def test_published_identity_accepts_only_exact_known_legacy_layout(self):
        entries = dict(entries_of(self.bundle))
        metadata = json.loads(entries["metadata.json"])
        for version in ("1.4.0", "1.4.1", "1.4.2", "1.4.3"):
            with self.subTest(version=version):
                metadata["version-name"] = version
                metadata["version"] = 1004000 + int(version[-1])
                legacy = rebuild([(name, json.dumps(metadata, indent=2).encode() + b"\n"
                                   if name == "metadata.json" else entries[name])
                                  for name in LEGACY_BUNDLE_FILES])
                validate_bundle_identity(legacy, version)
        mixed = rebuild([(name, (json.dumps(metadata, indent=2).encode() + b"\n"
                                 if name == "metadata.json" else entries[name]))
                         for name in (*LEGACY_BUNDLE_FILES, "preferences-ui.js", "preferences-source-list.js", "preferences-operation.js")])
        with self.assertRaises(BundleError):
            validate_bundle_identity(mixed, "1.4.3")
        with self.assertRaises(BundleError):
            validate_bundle_identity(legacy, "1.4.4")

    def test_published_identity_rejects_wrong_uuid_and_invalid_gnome_majors(self):
        for label, change, fragment in IDENTITY_DRIFT:
            with self.subTest(change=label), self.assertRaisesRegex(BundleError, fragment):
                validate_bundle_identity(with_metadata(self.bundle, change), "1.3.1")

    def test_published_identity_accepts_any_unique_valid_gnome_major_list(self):
        for shells in (["51"], ["45", "46", "47", "48", "49", "50", "51"], ["52"], ["100"]):
            with self.subTest(shells=shells):
                bundle = with_metadata(self.bundle, lambda m, s=shells: m.update({"shell-version": s}))
                validate_bundle_identity(bundle, "1.3.1")

    def test_published_identity_rejects_tampered_version_and_config(self):
        for label, change in (("version-name", lambda m: m.update({"version-name": "1.3.2"})),
                              ("numeric version", lambda m: m.update({"version": 1003002}))):
            with self.subTest(change=label), self.assertRaisesRegex(BundleError, "version differs"):
                validate_bundle_identity(with_metadata(self.bundle, change), "1.3.1")
        configured = rebuild([(name, b'export const executablePath = "/x";\n' if name == "config.js" else data)
                              for name, data in entries_of(self.bundle)])
        with self.assertRaisesRegex(BundleError, "configured executable path"):
            validate_bundle_identity(configured, "1.3.1")

    def test_source_identity_drift_fails_render_and_candidate_validation(self):
        metadata = self.root / "companion" / "metadata.json"
        original = metadata.read_text(encoding="utf-8")
        for label, change, fragment in IDENTITY_DRIFT:
            with self.subTest(change=label):
                drifted = json.loads(original)
                change(drifted)
                metadata.write_text(json.dumps(drifted, indent=2) + "\n", encoding="utf-8")
                with self.assertRaisesRegex(BundleError, fragment):
                    render_bundle(self.root)
        metadata.write_text(original, encoding="utf-8")
        self.assertEqual(render_bundle(self.root), self.bundle)
        self.assertRejected(with_metadata(self.bundle, lambda m: m.update({"shell-version": ["51", "51"]})))

    def test_bumped_version_and_authorized_source_render_exact_disposable_identity(self):
        root = make_root(self.tmp / "bumped-source", version="2.7.4")
        member = root / "companion" / "client.js"
        member.write_bytes(member.read_bytes() + b"\n// authorized fixture change\n")
        first = render_bundle(root)
        self.assertEqual(first, render_bundle(root))
        validate_bundle(first, root)
        validate_bundle_identity(first, "2.7.4")

        with self.assertRaises(BundleError):
            validate_bundle(first, self.root)
        entries = entries_of(first)
        tampered = rebuild([(name, data + b"x" if name == "client.js" else data)
                            for name, data in entries])
        missing = rebuild([(name, data) for name, data in entries if name != "client.js"])
        extra = rebuild([*entries, ("unexpected.js", b"x")])
        for invalid in (tampered, missing, extra):
            with self.subTest(invalid=invalid[:32]), self.assertRaises(BundleError):
                validate_bundle(invalid, root)

    def test_historical_1_3_1_fixture_is_preserved(self):
        # This historical 1.3.1 fixture predates the current compiled-source test package.
        fixture = REPO / "tests" / "fixtures" / "companion-1.3.1.zip"
        self.assertEqual(
            hashlib.sha256(fixture.read_bytes()).hexdigest(),
            "bd07af760127f4e7070c4d1580dfe6364cf8d2cf46f93412ef84e404b429c6c6",
        )
        with zipfile.ZipFile(fixture) as archive:
            historical_files = ("metadata.json", "extension.js", "prefs.js", "client.js", "poll.js", "config.js", "LICENSE")
            self.assertEqual(archive.namelist(), list(historical_files))
            metadata = json.loads(archive.read("metadata.json"))
            self.assertEqual(metadata["version-name"], "1.3.1")

    def test_cli_validate_reports_failure_without_success(self):
        output = self.tmp / "candidate.zip"
        self.assertEqual(main(["--root", str(self.root), "render", str(output)]), 0)
        self.assertEqual(main(["--root", str(self.root), "validate", str(output)]), 0)
        output.write_bytes(self.bundle[:-1])
        self.assertEqual(main(["--root", str(self.root), "validate", str(output)]), 1)


if __name__ == "__main__":
    unittest.main()
