import subprocess
import tempfile
import unittest
from pathlib import Path

from release_bump import FILES, expected_bump, verify_candidate
from release_plan import project_version

ROOT = Path(__file__).resolve().parent.parent


class ReleaseBumpTest(unittest.TestCase):
    def setUp(self):
        self.original = {name: (ROOT / name).read_text(encoding="utf-8") for name in FILES}

    def test_preserve_everything_except_exact_version_markers(self):
        for bump in ("patch", "minor", "major"):
            with self.subTest(bump=bump):
                updated = expected_bump(*(self.original[name] for name in FILES), bump)
                old = project_version(self.original["Cargo.toml"], self.original["Cargo.lock"])
                new = project_version(updated["Cargo.toml"], updated["Cargo.lock"])
                self.assertNotEqual(old, new)
                self.assertEqual(set(updated), set(FILES))
                self.assertEqual(
                    updated["Cargo.toml"].replace(f'version = "{new}"', f'version = "{old}"', 1),
                    self.original["Cargo.toml"],
                )
                self.assertEqual(
                    updated["Cargo.lock"].replace(
                        f'name = "extstream"\nversion = "{new}"',
                        f'name = "extstream"\nversion = "{old}"', 1,
                    ),
                    self.original["Cargo.lock"],
                )
                self.assertIn(f"    version={new}\n", updated["README.md"])
                self.assertIn(f"this documentation describes Extstream {new}.", updated["README.md"])
                again = expected_bump(*(updated[name] for name in FILES), "patch")
                self.assertNotEqual(updated["README.md"], again["README.md"])

    def test_refuse_ambiguous_markers_and_mismatched_lock(self):
        for name, change in (
            ("README.md", lambda text: text + text),
            ("README.md", lambda text: text.replace("    version=", "    release=")),
            ("Cargo.lock", lambda text: text.replace('name = "extstream"', 'name = "foreign"')),
        ):
            original = dict(self.original)
            original[name] = change(original[name])
            with self.subTest(name=name), self.assertRaises(ValueError):
                expected_bump(*(original[path] for path in FILES), "patch")

    def test_verify_candidate_tree_and_parent(self):
        # Use a disposable repository. The production verifier operates on
        # exact local Git objects, not mutable branch names or PR metadata.
        import os
        with tempfile.TemporaryDirectory() as tmp:
            old_cwd = Path.cwd()
            try:
                os.chdir(tmp)

                def git(*args):
                    return subprocess.check_output(["git", *args], stderr=subprocess.DEVNULL).decode().strip()

                git("init", "-q", "-b", "main")
                git("config", "user.name", "Release test")
                git("config", "user.email", "release-test@example.invalid")
                git("config", "commit.gpgsign", "false")
                for name, content in self.original.items():
                    Path(name).write_text(content, encoding="utf-8")
                Path("unchanged.txt").write_text("approved\n", encoding="utf-8")
                git("add", ".")
                git("commit", "-qm", "approved")
                source = git("rev-parse", "HEAD")
                updated = expected_bump(*(self.original[name] for name in FILES), "patch")
                for name, content in updated.items():
                    Path(name).write_text(content, encoding="utf-8")
                git("add", ".")
                git("commit", "-qm", "bump")
                candidate = git("rev-parse", "HEAD")
                self.assertEqual(verify_candidate(source, candidate, "patch"),
                                 project_version(updated["Cargo.toml"], updated["Cargo.lock"]))
                with self.assertRaises(ValueError):
                    verify_candidate(source, candidate, "minor")

                for name, content in (
                    ("unchanged.txt", "unexpected\n"),
                    ("Cargo.lock", updated["Cargo.lock"] + "# unexpected\n"),
                ):
                    git("reset", "--hard", candidate)
                    Path(name).write_text(content, encoding="utf-8")
                    git("add", ".")
                    git("commit", "--amend", "-qm", "tampered")
                    with self.subTest(name=name), self.assertRaises(ValueError):
                        verify_candidate(source, git("rev-parse", "HEAD"), "patch")

                git("reset", "--hard", candidate)
                git("update-index", "--chmod=+x", "README.md")
                git("commit", "--amend", "-qm", "unexpected mode")
                with self.assertRaises(ValueError):
                    verify_candidate(source, git("rev-parse", "HEAD"), "patch")
                git("reset", "--hard", candidate)
                git("commit", "--allow-empty", "-qm", "extra commit")
                with self.assertRaises(ValueError):
                    verify_candidate(source, git("rev-parse", "HEAD"), "patch")
            finally:
                os.chdir(old_cwd)
