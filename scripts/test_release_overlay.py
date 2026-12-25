import tempfile
import unittest
from pathlib import Path

from release_overlay import overlay_versions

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


if __name__ == "__main__":
    unittest.main()
