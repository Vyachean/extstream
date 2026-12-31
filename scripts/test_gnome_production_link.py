"""Local regressions for the packaged production apply driver (no GNOME required)."""
import importlib.util
import copy
import json
import pathlib
import sys
import tempfile
import types
import unittest

HERE = pathlib.Path(__file__).resolve().parent
pyatspi = types.ModuleType("pyatspi")
pyatspi.ROLE_CHECK_BOX = 7
pyatspi.ROLE_PUSH_BUTTON = 8
pyatspi.STATE_CHECKED = 1
pyatspi.STATE_SHOWING = 2
pyatspi.STATE_VISIBLE = 3
pyatspi.Registry = types.SimpleNamespace(getDesktop=lambda _index: None)
sys.modules.setdefault("pyatspi", pyatspi)
spec = importlib.util.spec_from_file_location("production_link_driver", HERE / "test-gnome-production-link.py")
driver = importlib.util.module_from_spec(spec)
spec.loader.exec_module(driver)


class Node:
    def __init__(self, role, name="", children=(), visible=True, checked=False):
        self.role = role
        self.name = name
        self.children = list(children)
        self.visible = visible
        self.checked = checked
        for child in self.children:
            child.parent = self

    def getRole(self):
        return self.role

    def childCount(self):
        return len(self.children)

    def getChildAtIndex(self, index):
        return self.children[index]

    def getState(self):
        return types.SimpleNamespace(contains=lambda flag: (
            self.checked if flag == pyatspi.STATE_CHECKED else self.visible
        ))

    def get_state(self):
        return types.SimpleNamespace(contains=lambda _flag: self.visible)


class ProductionLinkDriverTest(unittest.TestCase):
    def test_disk_fingerprint_tracks_installed_tree_bytes_and_modes(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary) / "tree"
            root.mkdir(mode=0o700)
            root.chmod(0o700)
            first = driver.installed_fingerprint(root)
            file = root / "metadata.json"
            file.write_text("first")
            file.chmod(0o600)
            second = driver.installed_fingerprint(root)
            self.assertNotEqual(first, second)
            file.write_text("other")
            third = driver.installed_fingerprint(root)
            self.assertNotEqual(second, third)
            self.assertEqual(len(third), len("sha256:") + 64)

    def test_snapshot_tracks_mode_only_changes(self):
        with tempfile.TemporaryDirectory() as temporary:
            path = pathlib.Path(temporary) / "tree"
            path.mkdir(mode=0o700)
            child = path / "metadata.json"
            child.write_text("same bytes")
            child.chmod(0o600)
            before = driver.snapshot(path)
            child.chmod(0o640)
            self.assertNotEqual(before, driver.snapshot(path))

    def test_notify_checkbox_is_selected_by_anchored_row_identity(self):
        notify = Node(pyatspi.ROLE_CHECK_BOX, checked=True)
        auto = Node(pyatspi.ROLE_CHECK_BOX)
        root = Node(0, children=[
            Node(0, "Notify me (recommended)", [notify]),
            Node(0, "Apply automatically", [auto]),
        ])
        self.assertIs(driver.mode_checkbox(root, "Notify me (recommended)"), notify)
        self.assertIs(driver.mode_checkbox(root, "Apply automatically"), auto)

    def test_duplicate_checkbox_under_one_mode_is_rejected(self):
        root = Node(0, children=[Node(0, "Notify me (recommended)", [
            Node(pyatspi.ROLE_CHECK_BOX), Node(pyatspi.ROLE_CHECK_BOX),
        ])])
        with self.assertRaisesRegex(RuntimeError, "found 2"):
            driver.mode_checkbox(root, "Notify me (recommended)")

    def test_accessible_completion_requires_exact_uuid_tag_and_notify(self):
        self.assertTrue(driver.apply_completion(
            "Added stocks@infinicode.de at v41 with notify mode.",
            "stocks@infinicode.de", "v41"))
        self.assertFalse(driver.apply_completion(
            "Added stocks@infinicode.de at v40 with notify mode.",
            "stocks@infinicode.de", "v41"))
        self.assertFalse(driver.apply_completion(
            "Added stocks@infinicode.de at v41 with auto mode.",
            "stocks@infinicode.de", "v41"))
        self.assertFalse(driver.apply_completion(
            "NotAdded stocks@infinicode.de at v41 with notify mode.",
            "stocks@infinicode.de", "v41"))

    def test_review_refusal_is_detected_from_visible_status_text(self):
        self.assertEqual(
            driver.apply_refusal("UUID is listed in the official GNOME catalog; use the official update mechanism"),
            "listed in the official gnome catalog",
        )
        self.assertEqual(driver.apply_refusal("Could not verify the release"), "could not ")
        self.assertIsNone(driver.apply_refusal("Technical details Notify me (recommended)"))

    def test_catalog_preflight_requires_exact_absence_result(self):
        uuid = "market-quotes@vyachean.github.io"
        expected = f"{uuid}: not found in official GNOME catalog\n"
        driver.require_catalog_absence_result(
            types.SimpleNamespace(returncode=0, stdout=expected, stderr=""), uuid)
        for result in (
            types.SimpleNamespace(returncode=0, stdout=f"{uuid}: listed in official GNOME catalog\n", stderr=""),
            types.SimpleNamespace(returncode=1, stdout=expected, stderr="catalog unavailable"),
            types.SimpleNamespace(returncode=0, stdout=expected + expected, stderr=""),
        ):
            with self.assertRaisesRegex(RuntimeError, "did not confirm absence"):
                driver.require_catalog_absence_result(result, uuid)

    def test_apply_uri_uses_independently_verified_repository_identity(self):
        self.assertEqual(
            driver.apply_repository_uri({
                "repository_url": "https://github.com/internetstaff/stocks-extension",
            }),
            "extstream://install/github/internetstaff/stocks-extension",
        )
        self.assertEqual(
            driver.apply_repository_uri({
                "repository_url": "https://github.com/Vyachean/gnome-extension-market-quotes",
            }),
            "extstream://install/github/vyachean/gnome-extension-market-quotes",
        )
        with self.assertRaisesRegex(RuntimeError, "canonical GitHub repository"):
            driver.apply_repository_uri({"repository_url": "https://example.org/owner/repo"})

    def test_registry_matching_requires_exact_release_and_schema(self):
        driver.PINNED_RELEASE = {
            "uuid": "stocks@infinicode.de",
            "repository_url": "https://github.com/internetstaff/stocks-extension",
            "repository_id": "1105657034", "owner_id": "1239118", "release_tag": "v41",
            "release_id": "480048792", "asset_name": "stocks-extension.zip",
            "asset_id": "872822441", "digest": "sha256:" + "ab" * 32, "gnome_major": "51",
        }
        accepted = {"release_id": 480048792, "asset_id": 872822441,
                    "digest": "sha256:" + "ab" * 32}
        fingerprint = "sha256:" + "cd" * 32
        source = {
            "uuid": driver.PINNED_RELEASE["uuid"],
            "repository": {"repository_id": 1105657034, "owner_id": 1239118,
                           "url": driver.PINNED_RELEASE["repository_url"]},
            "asset_name": driver.PINNED_RELEASE["asset_name"], "release_tag": "v41",
            "accepted_asset": accepted,
            "installed": {"path": "/fixture/gnome-shell/extensions/stocks@infinicode.de",
                          "fingerprint": fingerprint, "asset": accepted},
        }
        after = {"version": 1, "sources": [source], "automatic": []}
        row = driver.require_single_registered_source(b"", json.dumps(after).encode())
        self.assertEqual(row, source)
        wrong = {**after, "version": 2}
        with self.assertRaisesRegex(RuntimeError, "unexpected registry schema"):
            driver.require_single_registered_source(b"", json.dumps(wrong).encode())
        wrong = copy.deepcopy(after)
        wrong["sources"][0]["accepted_asset"]["asset_id"] = 1
        with self.assertRaisesRegex(RuntimeError, "pinned reviewed identity"):
            driver.require_single_registered_source(b"", json.dumps(wrong).encode())
        wrong = copy.deepcopy(after)
        wrong["sources"][0]["unexpected"] = True
        with self.assertRaisesRegex(RuntimeError, "serialized Rust state schema"):
            driver.require_single_registered_source(b"", json.dumps(wrong).encode())

    def test_apply_fixture_fails_closed_without_deleting_seeded_target(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            data = root / "data"
            state = root / "state" / "extstream"
            target = data / "gnome-shell/extensions/stocks@infinicode.de"
            target.mkdir(parents=True)
            (target / "metadata.json").write_text("seeded")
            companion = data / "gnome-shell/extensions/extstream@vyachean.github.io"
            companion.mkdir()
            receipt = data / "extstream-companion-install/receipt.json"
            receipt.parent.mkdir()
            receipt.write_text("{}")
            with self.assertRaisesRegex(RuntimeError, "already contains target tree"):
                driver.verify_apply_fixture(data, state, "stocks@infinicode.de")
            self.assertEqual((target / "metadata.json").read_text(), "seeded")

    def test_apply_fixture_requires_copied_companion_receipt(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            with self.assertRaisesRegex(RuntimeError, "lacks its recognized companion and receipt"):
                driver.verify_apply_fixture(root / "data", root / "state", "new@example.org")

    def test_same_session_fixture_accepts_absent_target_and_preserves_existing_sources(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            data = root / "original-data"
            state = root / "original-state" / "extstream"
            companion = data / "gnome-shell/extensions/extstream@vyachean.github.io"
            companion.mkdir(parents=True)
            receipt = data / "extstream-companion-install/receipt.json"
            receipt.parent.mkdir(parents=True)
            receipt.write_text("recognized fixture receipt")
            registry = state / "state.json"
            registry.parent.mkdir(parents=True)
            prior_source = {"uuid": "existing@example.org", "installed": {"fingerprint": "sha256:prior"}}
            registry.write_text(json.dumps({"version": 1, "sources": [prior_source]}))

            driver.verify_apply_fixture(data, state, "stocks@infinicode.de")

            self.assertFalse((data / "gnome-shell/extensions/stocks@infinicode.de").exists())
            self.assertEqual(json.loads(registry.read_text())["sources"], [prior_source])


if __name__ == "__main__":
    unittest.main()
