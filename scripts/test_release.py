import hashlib
import tempfile
import unittest
from pathlib import Path

from release import ARCHES, asset_name, prepare, version_number


class ReleaseTest(unittest.TestCase):
    def test_rejects_non_release_versions(self):
        for value in ("v0.1.0", "01.2.3", "0.1.0-rc.1", "1.2", "../1.2.3", "1.2.3\n"):
            with self.assertRaises(ValueError):
                version_number(value)

    def test_formula_and_checksums_match_exact_archives(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory)
            for arch in ARCHES:
                (path / asset_name("0.1.0", arch)).write_bytes(arch.encode())
            prepare("0.1.0", path)
            formula = (path / "extstream.rb").read_text()
            sums = (path / "SHA256SUMS").read_text()
            for arch in ARCHES:
                name = asset_name("0.1.0", arch)
                checksum = hashlib.sha256(arch.encode()).hexdigest()
                self.assertIn(f'{checksum}  {name}\n', sums)
                self.assertIn(f'/v0.1.0/{name}"', formula)
                self.assertIn(f'sha256 "{checksum}"', formula)
            self.assertIn('version "0.1.0"', formula)
            (path / "unexpected.tar.gz").write_bytes(b"bad")
            with self.assertRaises(ValueError):
                prepare("0.1.0", path)


if __name__ == "__main__":
    unittest.main()
