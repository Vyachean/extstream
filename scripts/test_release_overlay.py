import tempfile
import unittest
from pathlib import Path

import subprocess
import sys

from release_overlay import distinct_gate, gnome_overlay_version, overlay_versions

MANIFEST = """[package]
name = "extstream"
version = "1.3.1"
edition = "2024"

[dependencies]
serde = { version = "1.0", features = ["derive"] }
"""

LOCK = """version = 4

[[package]]
name = "extstream"
version = "1.3.1"
dependencies = [
 "serde",
]

[[package]]
name = "serde"
version = "1.0.0"
"""


class OverlayVersionTests(unittest.TestCase):
    def make_root(self, manifest=MANIFEST, lock=LOCK):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        root = Path(directory.name)
        (root / "Cargo.toml").write_text(manifest, encoding="utf-8")
        (root / "Cargo.lock").write_text(lock, encoding="utf-8")
        return root

    def test_rewrites_only_the_two_root_version_fields(self):
        root = self.make_root()
        self.assertEqual(overlay_versions(root, "1.4.0"), ("1.3.1", "1.4.0"))
        self.assertEqual((root / "Cargo.toml").read_text(encoding="utf-8"), MANIFEST.replace('version = "1.3.1"', 'version = "1.4.0"'))
        self.assertEqual((root / "Cargo.lock").read_text(encoding="utf-8"), LOCK.replace('name = "extstream"\nversion = "1.3.1"', 'name = "extstream"\nversion = "1.4.0"'))

    def test_refuses_same_or_older_versions_without_writing(self):
        root = self.make_root()
        for version in ("1.3.1", "1.3.0", "0.9.9"):
            with self.subTest(version=version), self.assertRaises(ValueError):
                overlay_versions(root, version)
        self.assertEqual((root / "Cargo.toml").read_text(encoding="utf-8"), MANIFEST)
        self.assertEqual((root / "Cargo.lock").read_text(encoding="utf-8"), LOCK)

    def test_never_rewrites_dependency_versions(self):
        manifest = MANIFEST.replace('[dependencies]\n', '[dependencies]\nversion = "9.9.9"\n')
        root = self.make_root(manifest=manifest)
        self.assertEqual(overlay_versions(root, "1.4.0"), ("1.3.1", "1.4.0"))
        rewritten = (root / "Cargo.toml").read_text(encoding="utf-8")
        self.assertIn('version = "9.9.9"\n', rewritten)
        self.assertEqual(rewritten.count('version = "1.4.0"'), 1)

    def test_refuses_missing_or_duplicate_lock_root(self):
        for lock in (LOCK.replace('name = "extstream"\nversion = "1.3.1"', 'name = "other"\nversion = "1.3.1"'),
                     LOCK + '\n[[package]]\nname = "extstream"\nversion = "1.3.1"\n'):
            root = self.make_root(lock=lock)
            with self.subTest(lock=lock), self.assertRaises(ValueError):
                overlay_versions(root, "1.4.0")
            self.assertEqual((root / "Cargo.lock").read_text(encoding="utf-8"), lock)

    def test_refuses_a_manifest_without_package_version(self):
        root = self.make_root(manifest='[package]\nname = "extstream"\n')
        with self.assertRaises(ValueError):
            overlay_versions(root, "1.4.0")


class DistinctGateSelectionTests(unittest.TestCase):
    def test_1_4_1_local_uses_the_fixture_overlay(self):
        self.assertEqual(distinct_gate("1.4.1", "local"), ("fixture", "1.4.2"))

    def test_1_4_1_published_has_no_gate(self):
        # The published 1.4.1 is its own predecessor; no fixture is allowed in published mode.
        self.assertEqual(distinct_gate("1.4.1", "published"), ("none", "-"))

    def test_newer_official_candidate_uses_actual_archive_in_both_modes(self):
        self.assertEqual(distinct_gate("1.4.2", "local"), ("actual", "1.4.2"))
        self.assertEqual(distinct_gate("1.4.2", "published"), ("actual", "1.4.2"))

    def test_newer_releases_compare_numerically_not_as_text(self):
        self.assertEqual(distinct_gate("1.4.10", "local"), ("actual", "1.4.10"))
        self.assertEqual(distinct_gate("1.10.0", "local"), ("actual", "1.10.0"))
        self.assertEqual(distinct_gate("2.0.0", "published"), ("actual", "2.0.0"))

    def test_older_or_preview_versions_have_no_gate(self):
        for version in ("1.3.0", "1.2.9", "0.1.0", "0.9.9"):
            with self.subTest(version=version):
                self.assertEqual(distinct_gate(version, "local"), ("none", "-"))

    def test_rejects_unknown_modes_and_malformed_versions(self):
        with self.assertRaises(ValueError):
            distinct_gate("1.4.1", "preview")
        for version in ("1.4", "v1.4.0", "01.4.0", "1.4.0-rc1"):
            with self.subTest(version=version), self.assertRaises(ValueError):
                distinct_gate(version, "local")


class GnomeOverlayVersionTests(unittest.TestCase):
    def test_next_patch_follows_the_current_version(self):
        self.assertEqual(gnome_overlay_version("1.3.1"), "1.3.2")
        self.assertEqual(gnome_overlay_version("1.3.9"), "1.3.10")
        self.assertEqual(gnome_overlay_version("1.4.0"), "1.4.1")
        self.assertEqual(gnome_overlay_version("0.1.0"), "0.1.1")

    def test_derived_version_is_accepted_as_a_newer_overlay(self):
        root_manifest = MANIFEST.replace('version = "1.3.1"', 'version = "1.4.0"')
        root_lock = LOCK.replace('version = "1.3.1"', 'version = "1.4.0"')
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        root = Path(directory.name)
        (root / "Cargo.toml").write_text(root_manifest, encoding="utf-8")
        (root / "Cargo.lock").write_text(root_lock, encoding="utf-8")
        target = gnome_overlay_version("1.4.0")
        self.assertEqual(overlay_versions(root, target), ("1.4.0", target))

    def test_refuses_numeric_bounds_that_companion_metadata_cannot_encode(self):
        for version in ("1.3.999", "1000.0.0", "1.1000.0"):
            with self.subTest(version=version), self.assertRaises(ValueError):
                gnome_overlay_version(version)


class OverlayCommandLineTests(unittest.TestCase):
    SCRIPT = Path(__file__).resolve().parent / "release_overlay.py"

    def run_cli(self, *args):
        return subprocess.run([sys.executable, str(self.SCRIPT), *args],
                              capture_output=True, text=True, check=False)

    def test_plan_output_is_the_workflow_contract(self):
        cases = (
            (("plan", "1.4.1", "local"), "fixture 1.4.2"),
            (("plan", "1.4.1", "published"), "none -"),
            (("plan", "1.4.2", "local"), "actual 1.4.2"),
            (("plan", "1.4.2", "published"), "actual 1.4.2"),
        )
        for args, expected in cases:
            with self.subTest(args=args):
                result = self.run_cli(*args)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(result.stdout, expected + "\n")

    def test_gnome_version_output_and_rejections(self):
        result = self.run_cli("gnome-version", "1.3.1")
        self.assertEqual((result.returncode, result.stdout), (0, "1.3.2\n"))
        self.assertNotEqual(self.run_cli("gnome-version", "1.3.999").returncode, 0)
        self.assertNotEqual(self.run_cli("plan", "1.4.1", "preview").returncode, 0)


if __name__ == "__main__":
    unittest.main()
