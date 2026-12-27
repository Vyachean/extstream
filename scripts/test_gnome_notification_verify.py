"""Deterministic checks for the CI-only packaged notification phase observations (no network, no GNOME)."""
import contextlib
import importlib.util
import io
import json
import os
import pathlib
import platform
import subprocess
import sys
import tempfile
import time
import unittest

HERE = pathlib.Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("gnome_notification_verify", HERE / "gnome-notification-verify.py")
verify = importlib.util.module_from_spec(spec)
spec.loader.exec_module(verify)

UUID = "extstream-notification-5c@example.org"
SOURCE = {"uuid": UUID, "repository": {"repository_id": 31, "owner_id": 32, "url": "https://github.com/test/x"},
          "asset_name": UUID + ".shell-extension.zip", "release_tag": "v1",
          "accepted_asset": {"release_id": 301, "asset_id": 401, "digest": "sha256:" + "11" * 32},
          "installed": {"path": "/x/extensions/" + UUID, "fingerprint": "sha256:" + "22" * 32, "asset": None},
          "previous": None}
RECORD = {"before": SOURCE, "target": dict(SOURCE, release_tag="v2"), "candidate": "sha256:" + "33" * 32,
          "delivered": "sha256:" + "44" * 32}
OTHER = {"uuid": "other@example.org"}


def write_json(directory, name, value):
    path = pathlib.Path(directory) / name
    path.write_text(json.dumps(value))
    return str(path)


def registry(sources=(), automatic=(), deliveries=(), **extra):
    value = {"sources": list(sources), "automatic": list(automatic), "deliveries": list(deliveries)}
    value.update(extra)
    return value


def run_quietly(function, *args):
    output = io.StringIO()
    with contextlib.redirect_stdout(output):
        function(*args)
    return output.getvalue()


class SeedDeltaTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.dir = self.temp.name
        self.manifest = write_json(self.dir, "manifest.json",
                                   {"format": "extstream-packaged-notification-seed", "version": 1,
                                    "uuid": UUID, "source": SOURCE})

    def tearDown(self):
        self.temp.cleanup()

    def test_accepts_exactly_one_added_row(self):
        pre = write_json(self.dir, "pre.json", registry([OTHER], extra_key=1))
        post = write_json(self.dir, "post.json", registry([OTHER, SOURCE], extra_key=1))
        self.assertIn("seed delta verified", run_quietly(verify.seed_delta, pre, post, self.manifest))

    def test_rejects_recorded_delivery_or_changed_unrelated_row(self):
        pre = write_json(self.dir, "pre.json", registry([OTHER]))
        with_delivery = write_json(self.dir, "delivery.json", registry([OTHER, SOURCE], deliveries=[RECORD]))
        with self.assertRaises(AssertionError):
            run_quietly(verify.seed_delta, pre, with_delivery, self.manifest)
        changed = write_json(self.dir, "changed.json", registry([dict(OTHER, uuid="changed@example.org"), SOURCE]))
        with self.assertRaises(AssertionError):
            run_quietly(verify.seed_delta, pre, changed, self.manifest)

    def test_rejects_automatic_permission_change(self):
        pre = write_json(self.dir, "pre.json", registry([OTHER]))
        post = write_json(self.dir, "post.json", registry([OTHER, SOURCE], automatic=[UUID]))
        with self.assertRaises(AssertionError):
            run_quietly(verify.seed_delta, pre, post, self.manifest)


class PublishDeltaTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.dir = self.temp.name
        self.publication = write_json(self.dir, "publish.json",
                                      {"format": "extstream-packaged-notification-publish", "version": 1,
                                       "uuid": UUID, "pending_delivery": RECORD})

    def tearDown(self):
        self.temp.cleanup()

    def test_accepts_one_pending_record_only(self):
        pre = write_json(self.dir, "pre.json", registry([SOURCE]))
        post = write_json(self.dir, "post.json", registry([SOURCE], deliveries=[RECORD]))
        self.assertIn("publish delta verified", run_quietly(verify.publish_delta, pre, post, self.publication))

    def test_rejects_changed_source_row_or_different_record(self):
        pre = write_json(self.dir, "pre.json", registry([SOURCE]))
        moved = write_json(self.dir, "moved.json",
                           registry([dict(SOURCE, release_tag="v9")], deliveries=[RECORD]))
        with self.assertRaises(AssertionError):
            run_quietly(verify.publish_delta, pre, moved, self.publication)
        other = write_json(self.dir, "other.json",
                           registry([SOURCE], deliveries=[dict(RECORD, candidate="sha256:" + "55" * 32)]))
        with self.assertRaises(AssertionError):
            run_quietly(verify.publish_delta, pre, other, self.publication)


class PendingNoneTests(unittest.TestCase):
    def test_accepts_empty_view_and_rejects_any_entry(self):
        with tempfile.TemporaryDirectory() as directory:
            empty = write_json(directory, "empty.json",
                               {"format": "extstream-companion-pending", "version": 1, "pending": []})
            self.assertIn("pending verified: none", run_quietly(verify.pending_none, empty))
            present = write_json(directory, "present.json", {"format": "extstream-companion-pending", "version": 1,
                                                             "pending": [{"uuid": UUID, "version": "v2"}]})
            with self.assertRaises(AssertionError):
                run_quietly(verify.pending_none, present)


def busctl_info(uuid=UUID, path="/x", version=1, has_update=False, state=2):
    return {"data": [{"uuid": {"type": "s", "data": uuid}, "path": {"type": "s", "data": path},
                      "version": {"type": "d", "data": version},
                      "hasUpdate": {"type": "b", "data": has_update},
                      "state": {"type": "d", "data": state}}]}


class TargetInfoTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.dir = self.temp.name
        self.tree = os.path.join(self.dir, "extensions", UUID)
        os.makedirs(self.tree)

    def tearDown(self):
        self.temp.cleanup()

    def test_accepts_recognized_unenabled_target_at_expected_version(self):
        path = write_json(self.dir, "info.json", busctl_info(path=self.tree, version=1, has_update=False))
        self.assertIn("target info verified", run_quietly(verify.target_info, path, UUID, self.tree, "1", "false"))
        path = write_json(self.dir, "updated.json", busctl_info(path=self.tree, version=1, has_update=True))
        self.assertIn("hasUpdate=true", run_quietly(verify.target_info, path, UUID, self.tree, "1", "true"))

    def test_rejects_wrong_version_flag_path_or_enabled_state(self):
        cases = [
            busctl_info(path=self.tree, version=2, has_update=False),
            busctl_info(path=self.tree, version=1, has_update=True),
            busctl_info(path=self.dir, version=1, has_update=False),
            busctl_info(path=self.tree, version=1, has_update=False, state=1),
            busctl_info(uuid="other@example.org", path=self.tree, version=1, has_update=False),
        ]
        for index, case in enumerate(cases):
            path = write_json(self.dir, f"case-{index}.json", case)
            with self.assertRaises(AssertionError):
                run_quietly(verify.target_info, path, UUID, self.tree, "1", "false")


def observer_result(sequence, notifications, has_update=False, version=1, created=None, maximum=None):
    current = sum(1 for item in notifications if item == STOCK)
    return {"sequence": sequence, "count": len(notifications), "notifications": notifications,
            "version": version, "hasUpdate": has_update,
            "created": current if created is None else created,
            "maximum": current if maximum is None else maximum}


STOCK = {"title": verify.NOTIFICATION_TITLE, "body": verify.NOTIFICATION_BODY,
         "appId": "org.gnome.Extensions.desktop", "appName": "Extensions"}


class ObserverCountTests(unittest.TestCase):
    def test_counts_only_the_stock_update_notification(self):
        with tempfile.TemporaryDirectory() as directory:
            other = {"title": "Other", "body": "x", "appId": "org.gnome.Extensions.desktop"}
            path = write_json(directory, "observer.json", observer_result(
                7, [STOCK, other], has_update=True))
            self.assertEqual(run_quietly(verify.observer_count, path), "1 1 1 7 1 1\n")
            path = write_json(directory, "none.json", observer_result(8, [], has_update=None, version=None))
            self.assertEqual(run_quietly(verify.observer_count, path), "0 0 0 8 -1 None\n")

    def test_stock_title_from_unknown_app_is_not_counted(self):
        with tempfile.TemporaryDirectory() as directory:
            foreign = dict(STOCK, appId="example.desktop")
            path = write_json(directory, "observer.json", observer_result(3, [foreign], created=0, maximum=0))
            self.assertEqual(run_quietly(verify.observer_count, path), "0 0 0 3 0 1\n")

    def test_removed_or_replaced_notification_keeps_cumulative_count(self):
        # One stock notification was created, then removed before the checkpoint: the cumulative count keeps it.
        with tempfile.TemporaryDirectory() as directory:
            path = write_json(directory, "observer.json", observer_result(9, [], created=1, maximum=1))
            self.assertEqual(run_quietly(verify.observer_count, path), "0 1 1 9 0 1\n")
            # Replacement: the first object is gone and a second is present; created shows two ever existed.
            path = write_json(directory, "replaced.json", observer_result(10, [STOCK], created=2, maximum=1))
            self.assertEqual(run_quietly(verify.observer_count, path), "1 2 1 10 0 1\n")

    def test_rejects_inconsistent_counts(self):
        with tempfile.TemporaryDirectory() as directory:
            cases = [observer_result(1, [STOCK], created=0, maximum=1),
                     observer_result(2, [], created=1, maximum=2),
                     observer_result(3, [STOCK], created=1, maximum=0)]
            for index, case in enumerate(cases):
                path = write_json(directory, f"bad-{index}.json", case)
                with self.assertRaises(AssertionError):
                    run_quietly(verify.observer_count, path)


class EnabledListTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.baseline = os.path.join(self.temp.name, "baseline.txt")

    def tearDown(self):
        self.temp.cleanup()

    def test_adds_and_removes_without_duplicates_and_reads_empty_gvariant(self):
        pathlib.Path(self.baseline).write_text("@as []\n")
        self.assertEqual(run_quietly(verify.enabled_list, self.baseline, "+observer@x", "+observer@x"),
                         "['observer@x']\n")
        pathlib.Path(self.baseline).write_text("['a@x', 'b@x']\n")
        self.assertEqual(run_quietly(verify.enabled_list, self.baseline, "+c@x", "-a@x"),
                         "['b@x', 'c@x']\n")
        with self.assertRaises(SystemExit):
            run_quietly(verify.enabled_list, self.baseline, "*c@x")

    def test_disabled_list_mirrors_native_enable_and_disable_operations(self):
        pathlib.Path(self.baseline).write_text("['a@x', 'b@x', 'unrelated@x']\n")
        self.assertEqual(run_quietly(verify.disabled_list, self.baseline, "+a@x", "-c@x"),
                         "['b@x', 'unrelated@x', 'c@x']\n")
        self.assertEqual(run_quietly(verify.disabled_list, self.baseline, "+a@x", "+a@x"),
                         "['b@x', 'unrelated@x']\n")


V2_ASSET = {"release_id": 302, "asset_id": 402, "digest": "sha256:" + "66" * 32}
V2_RECORD = dict(RECORD, target=dict(RECORD["target"], accepted_asset=V2_ASSET))
APPLIED = dict(SOURCE, release_tag="v2", accepted_asset=V2_ASSET,
               installed={"path": SOURCE["installed"]["path"], "fingerprint": "sha256:" + "77" * 32,
                          "asset": V2_ASSET})


class TargetIdentityTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.dir = self.temp.name
        self.baseline = write_json(self.dir, "baseline.json", registry([OTHER, SOURCE]))
        self.publication = write_json(self.dir, "publish.json",
                                      {"format": "extstream-packaged-notification-publish", "version": 1,
                                       "uuid": UUID, "pending_delivery": V2_RECORD})

    def tearDown(self):
        self.temp.cleanup()

    def check(self, post_value):
        post = write_json(self.dir, "post.json", post_value)
        return run_quietly(verify.target_identity, self.baseline, post, self.publication, UUID)

    def test_accepts_applied_identity_without_pending(self):
        self.assertIn("target identity verified", self.check(registry([OTHER, APPLIED])))

    def test_rejects_pending_or_identity_mismatch(self):
        cases = [
            registry([OTHER, APPLIED], deliveries=[V2_RECORD]),                      # still pending
            registry([OTHER, dict(APPLIED, release_tag="v1")]),                     # wrong release
            registry([OTHER, dict(APPLIED, accepted_asset=SOURCE["accepted_asset"])]),  # accepted differs
            registry([OTHER, dict(APPLIED, installed=dict(APPLIED["installed"], asset=None))]),
            registry([OTHER, dict(APPLIED, installed=dict(APPLIED["installed"], fingerprint=SOURCE["installed"]["fingerprint"]))]),
            registry([OTHER, dict(APPLIED, installed=None)]),
        ]
        for case in cases:
            with self.assertRaises(AssertionError):
                self.check(case)


class RegistryExceptTargetTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.dir = self.temp.name
        self.baseline = write_json(self.dir, "baseline.json", registry([OTHER, SOURCE], automatic=["kept@x"]))

    def tearDown(self):
        self.temp.cleanup()

    def check(self, post_value):
        post = write_json(self.dir, "post.json", post_value)
        return run_quietly(verify.registry_except_target, self.baseline, post, UUID)

    def test_accepts_only_the_target_row_changing(self):
        self.assertIn("unchanged outside", self.check(registry([OTHER, APPLIED], automatic=["kept@x"])))

    def test_rejects_unrelated_row_permission_delivery_or_key_change(self):
        cases = [
            registry([dict(OTHER, changed=1), APPLIED], automatic=["kept@x"]),
            registry([OTHER, APPLIED], automatic=["kept@x", "new@x"]),
            registry([OTHER, APPLIED], automatic=["kept@x"],
                     deliveries=[dict(RECORD, before=dict(OTHER))]),
            registry([OTHER, APPLIED], automatic=["kept@x"], extra_key=1),
        ]
        for case in cases:
            with self.assertRaises(AssertionError):
                self.check(case)


def without_automatic(value):
    return {key: item for key, item in value.items() if key != "automatic"}


class RegistryExceptTargetDefaultTests(unittest.TestCase):
    """Absent `automatic` and explicit [] are one default; nonempty permission consent is never normalized."""

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.dir = self.temp.name

    def tearDown(self):
        self.temp.cleanup()

    def check(self, baseline_value, post_value):
        baseline = write_json(self.dir, "baseline.json", baseline_value)
        post = write_json(self.dir, "post.json", post_value)
        return run_quietly(verify.registry_except_target, baseline, post, UUID)

    def test_accepts_absent_versus_explicit_empty_automatic_in_either_direction(self):
        present_empty = registry([OTHER, SOURCE])
        absent = without_automatic(registry([OTHER, SOURCE]))
        self.assertIn("unchanged outside", self.check(absent, registry([OTHER, APPLIED])))
        self.assertIn("unchanged outside", self.check(present_empty, without_automatic(registry([OTHER, APPLIED]))))
        self.assertIn("unchanged outside", self.check(absent, without_automatic(registry([OTHER, APPLIED]))))
        self.assertIn("unchanged outside", self.check(present_empty, registry([OTHER, APPLIED])))

    def test_rejects_lost_or_granted_unrelated_permission(self):
        kept = registry([OTHER, SOURCE], automatic=["kept@x"])
        cases = [
            (kept, without_automatic(registry([OTHER, APPLIED]))),                  # lost: key absent
            (kept, registry([OTHER, APPLIED], automatic=[])),                       # lost: explicit empty
            (without_automatic(registry([OTHER, SOURCE])), registry([OTHER, APPLIED], automatic=["kept@x"])),
            (registry([OTHER, SOURCE]), registry([OTHER, APPLIED], automatic=["kept@x"])),  # granted
            (kept, registry([OTHER, APPLIED], automatic=["kept@x", "new@x"])),      # granted in addition
            (registry([OTHER, SOURCE], automatic=["a@x", "b@x"]),
             registry([OTHER, APPLIED], automatic=["a@x"])),                        # partial loss
        ]
        for baseline_value, post_value in cases:
            with self.assertRaises(AssertionError):
                self.check(baseline_value, post_value)


@unittest.skipUnless(platform.system() == "Linux", "inotify is Linux-only")
class WatchOpensTests(unittest.TestCase):
    def test_counts_direct_child_opens_and_ignores_none(self):
        with tempfile.TemporaryDirectory() as directory:
            watched = os.path.join(directory, "registry")
            os.makedirs(watched)
            state = os.path.join(watched, "state.json")
            pathlib.Path(state).write_text("{}\n")
            counter = os.path.join(directory, "count")
            # Run the watcher in-process on a thread would obscure the real CLI path; it is a separate process here.
            watcher = subprocess.Popen(
                [sys.executable, "-I", str(HERE / "gnome-notification-verify.py"), "watch-opens", watched,
                 counter], stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            try:
                deadline = time.monotonic() + 10
                while not os.path.exists(counter) and time.monotonic() < deadline:
                    time.sleep(0.05)
                self.assertEqual(pathlib.Path(counter).read_text().strip(), "0")
                # Each read-only open of a direct child is one observation, as a real CLI invocation reading state.
                # Pause between opens: inotify merges identical unread events, and real polls are 60 seconds apart.
                for _ in range(3):
                    with open(state, "rb"):
                        pass
                    time.sleep(0.3)
                deadline = time.monotonic() + 10
                while time.monotonic() < deadline:
                    if pathlib.Path(counter).read_text().strip() == "3":
                        break
                    time.sleep(0.05)
                self.assertEqual(pathlib.Path(counter).read_text().strip(), "3")
            finally:
                watcher.kill()
                watcher.wait()


if __name__ == "__main__":
    unittest.main()
