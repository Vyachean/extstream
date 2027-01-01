import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

REPO = Path(__file__).resolve().parents[1]
CHECKER = REPO / "scripts" / "check_companion_typescript.mjs"


class CompanionTypeScriptTest(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = Path(self.temp.name) / "fixture"
        self.root.mkdir()
        shutil.copytree(REPO / "companion", self.root / "companion")
        shutil.copy2(REPO / "tsconfig.json", self.root / "tsconfig.json")
        (self.root / "node_modules").symlink_to(REPO / "node_modules", target_is_directory=True)

    def tearDown(self):
        self.temp.cleanup()

    def run_check(self):
        return subprocess.run(
            [str(REPO / "node_modules" / "node" / "bin" / "node"), str(CHECKER), str(self.root)],
            capture_output=True,
            text=True,
            check=False,
        )

    def test_clean_sources_reproduce_checked_in_outputs(self):
        result = self.run_check()
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_edited_generated_output_is_rejected(self):
        path = self.root / "companion" / "poll.js"
        path.write_bytes(path.read_bytes() + b"\n// stale edit\n")
        result = self.run_check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("companion/poll.js differs", result.stderr)

    def test_missing_generated_output_is_rejected(self):
        (self.root / "companion" / "config.js").unlink()
        result = self.run_check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("missing generated companion/config.js", result.stderr)

    def test_extra_typescript_source_is_rejected(self):
        (self.root / "companion" / "unexpected.ts").write_text("export {}\n")
        result = self.run_check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("TypeScript sources must be exactly", result.stderr)

    def test_extra_generated_javascript_is_rejected(self):
        (self.root / "companion" / "unexpected.js").write_text("export {};\n")
        result = self.run_check()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("companion JavaScript files must be exactly", result.stderr)


if __name__ == "__main__":
    unittest.main()
