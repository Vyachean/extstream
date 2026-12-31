"""Deterministic checks for the CI-only packaged phase observations (no network, no GNOME)."""
import contextlib
import hashlib
import importlib.util
import io
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile
import unittest
import zipfile
from unittest import mock

HERE = pathlib.Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("gnome_packaged_verify", HERE / "gnome-packaged-verify.py")
verify = importlib.util.module_from_spec(spec)
spec.loader.exec_module(verify)

UUID = "dash-suggestions@vyachean.github.io"
DIGEST = "sha256:" + "5b" * 32
EXPECTED = {
    "uuid": UUID,
    "repository_url": "https://github.com/vyachean/gnome-extension-dash-suggestions",
    "repository_id": "1001",
    "owner_id": "2002",
    "release_tag": "v9.9.9",
    "release_id": "3003",
    "asset_name": UUID + ".shell-extension.zip",
    "asset_id": "4004",
    "digest": DIGEST,
    "canonical_version_name": "0.1.7",
    "canonical_version": 1007,
}


def source_row(accepted=None):
    accepted = accepted or {"release_id": 3003, "asset_id": 4004, "digest": DIGEST}
    return {
        "uuid": UUID,
        "repository": {"repository_id": 1001, "owner_id": 2002,
                       "url": EXPECTED["repository_url"]},
        "asset_name": EXPECTED["asset_name"],
        "release_tag": EXPECTED["release_tag"],
        "accepted_asset": accepted,
        "installed": {"path": "/unused", "fingerprint": DIGEST, "asset": accepted},
    }


class Fixture(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self._tmp.name)
        self.dash_dir = self.root / "dash"
        self.dash_dir.mkdir()
        self.expected_path = self.root / "expected.json"
        self.expected_path.write_text(json.dumps(EXPECTED))

    def tearDown(self):
        self._tmp.cleanup()

    def write_state(self, data):
        path = self.root / "state.json"
        path.write_text(json.dumps(data))
        return path

    def registry(self, data, expectation):
        for row in data["sources"]:
            if row.get("installed"):
                row["installed"]["path"] = str(self.dash_dir)
        state = self.write_state(data)
        verify.registry(str(state), UUID, str(self.expected_path), str(self.dash_dir), expectation)


class RegistryTest(Fixture):
    def test_exact_notify_row_passes(self):
        data = {"version": 1, "sources": [source_row()], "automatic": []}
        with contextlib.redirect_stdout(io.StringIO()):
            self.registry(data, "notify")

    def test_exact_auto_row_passes(self):
        data = {"version": 1, "sources": [source_row()], "automatic": [UUID]}
        with contextlib.redirect_stdout(io.StringIO()):
            self.registry(data, "auto")

    def test_absent_expectation_rejects_remaining_row(self):
        data = {"version": 1, "sources": [source_row()], "automatic": []}
        with self.assertRaises(AssertionError):
            self.registry(data, "absent")

    def test_wrong_accepted_digest_is_rejected(self):
        other = "sha256:" + "00" * 32
        data = {"version": 1, "sources": [source_row({"release_id": 3003, "asset_id": 4004, "digest": other})],
                "automatic": []}
        with self.assertRaises(AssertionError):
            self.registry(data, "notify")

    def test_installed_asset_must_equal_accepted_asset(self):
        row = source_row()
        row["installed"]["asset"] = {"release_id": 3003, "asset_id": 9999, "digest": DIGEST}
        with self.assertRaises(AssertionError):
            self.registry({"version": 1, "sources": [row], "automatic": []}, "notify")

    def test_automatic_permission_must_match_checkpoint(self):
        data = {"version": 1, "sources": [source_row()], "automatic": [UUID]}
        with self.assertRaises(AssertionError):
            self.registry(data, "notify")

    def test_pending_delivery_for_dash_is_rejected(self):
        delivery = {"before": source_row(), "target": source_row(), "candidate": DIGEST, "delivered": DIGEST}
        data = {"version": 1, "sources": [source_row()], "automatic": [], "deliveries": [delivery]}
        with self.assertRaises(AssertionError):
            self.registry(data, "notify")

    def test_absent_source_passes_when_no_row(self):
        with contextlib.redirect_stdout(io.StringIO()):
            self.registry({"version": 1, "sources": [], "automatic": []}, "absent")

    def test_never_written_registry_counts_as_absent(self):
        with contextlib.redirect_stdout(io.StringIO()):
            verify.registry(str(self.root / "missing-state.json"), UUID, str(self.expected_path),
                            str(self.dash_dir), "absent")
        with self.assertRaises(AssertionError):
            verify.registry(str(self.root / "missing-state.json"), UUID, str(self.expected_path),
                            str(self.dash_dir), "notify")


class DriverInfoTest(Fixture):
    def write_busctl(self, entries):
        path = self.root / "info.json"
        path.write_text(json.dumps({"type": "a{sv}", "data": entries}))
        return str(path)

    def test_empty_dictionary_is_not_a_driver(self):
        with self.assertRaises(AssertionError):
            verify.driver_info(self.write_busctl([{}]), UUID, str(self.dash_dir))

    def test_wrong_uuid_is_rejected(self):
        entry = {"uuid": {"type": "s", "data": "other@example.org"},
                 "path": {"type": "s", "data": str(self.dash_dir)}}
        with self.assertRaises(AssertionError):
            verify.driver_info(self.write_busctl([entry]), UUID, str(self.dash_dir))

    def test_matching_uuid_and_path_pass(self):
        entry = {"uuid": {"type": "s", "data": UUID}, "path": {"type": "s", "data": str(self.dash_dir)}}
        with contextlib.redirect_stdout(io.StringIO()):
            verify.driver_info(self.write_busctl([entry]), UUID, str(self.dash_dir))


class ExpectedTagTest(Fixture):
    def test_tag_comes_from_resolved_file_not_a_fixed_release(self):
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            verify.expected_tag(str(self.expected_path))
        self.assertEqual(out.getvalue(), "v9.9.9\n")
        self.assertNotIn("v0.1.7", out.getvalue())

    def test_malformed_tag_is_refused(self):
        bad = dict(EXPECTED, release_tag="v9 bad")
        self.expected_path.write_text(json.dumps(bad))
        with self.assertRaises(AssertionError):
            verify.expected_tag(str(self.expected_path))


class OtherSourcesTest(Fixture):
    def test_only_other_rows_are_printed(self):
        other = {"uuid": "other@example.org", "url": "https://github.com/a/b", "mode": "notify",
                 "installed_version": "1", "available_version": None, "state": "installed"}
        mine = dict(other, uuid=UUID)
        path = self.root / "sources.json"
        path.write_text(json.dumps({"format": "extstream-companion-sources", "version": 1,
                                    "sources": [other, mine]}))
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            verify.other_sources(str(path), UUID)
        self.assertEqual(json.loads(out.getvalue()), [other])


class SourceStateTest(Fixture):
    def test_requires_one_exact_cli_state(self):
        path = self.root / "sources.json"
        row = {"uuid": "conflict@example.org", "state": "conflict"}
        path.write_text(json.dumps({"format": "extstream-companion-sources", "version": 1, "sources": [row]}))
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            verify.source_state(str(path), row["uuid"], "conflict")
        self.assertIn("state=conflict", out.getvalue())
        with self.assertRaises(AssertionError):
            verify.source_state(str(path), row["uuid"], "registered")
        with self.assertRaises(AssertionError):
            verify.source_state(str(path), "missing@example.org", "conflict")


class FixtureListChangeTest(unittest.TestCase):
    FIXTURE = "extstream-ci-input-fixture@example.org"

    def test_gsettings_empty_array_before_and_after_fixture_addition(self):
        # These are the literal outputs from gsettings get for the actual
        # empty-array baseline and the fixture's disabled-extensions entry.
        verify.fixture_membership_change_allowed("@as []", "['extstream-ci-input-fixture@example.org']", self.FIXTURE)
        verify.fixture_membership_change_allowed("@as []", "@as []", self.FIXTURE)

    def test_typed_nonempty_array_preserves_order(self):
        verify.fixture_membership_change_allowed(
            "['existing@example.org']",
            "@as ['existing@example.org', 'extstream-ci-input-fixture@example.org']",
            self.FIXTURE,
        )

    def test_malformed_nonstring_duplicate_unrelated_and_reordered_values_rejected(self):
        invalid = (
            ("@as", "@as []"),
            ("@as [", "@as []"),
            ("[1]", "[]"),
            ("['existing@example.org', 'existing@example.org']", "[]"),
            ("[]", "['unrelated@example.org']"),
            ("['first@example.org', 'second@example.org']",
             "['second@example.org', 'first@example.org', 'extstream-ci-input-fixture@example.org']"),
        )
        for before, current in invalid:
            with self.subTest(before=before, current=current), self.assertRaises((AssertionError, SyntaxError, ValueError)):
                verify.fixture_membership_change_allowed(before, current, self.FIXTURE)

    def test_actual_cli_accepts_gsettings_literal_arguments(self):
        result = subprocess.run(
            [sys.executable, "-I", str(HERE / "gnome-packaged-verify.py"), "fixture-list-change",
             "@as []", "['extstream-ci-input-fixture@example.org']", self.FIXTURE],
            text=True, capture_output=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)

    def test_actual_cli_rejects_unrelated_uuid(self):
        result = subprocess.run(
            [sys.executable, "-I", str(HERE / "gnome-packaged-verify.py"), "fixture-list-change",
             "@as []", "['unrelated@example.org']", self.FIXTURE],
            text=True, capture_output=True,
        )
        self.assertNotEqual(result.returncode, 0)


class TreeCliTest(unittest.TestCase):
    """Exercise the same isolated CLI command used by test-gnome-packaged.sh."""

    def test_shell_fixture_tree_calls_select_a_profile(self):
        calls = []
        for script in sorted(HERE.glob("*.sh")):
            for line_number, line in enumerate(script.read_text().splitlines(), start=1):
                marker = '"$verify" tree'
                if marker not in line:
                    continue
                remainder = line.split(marker, 1)[1].strip()
                profile = remainder.split(maxsplit=1)[0] if remainder else ""
                self.assertIn(profile, ("current", "legacy"),
                              f"verifier tree call must select current or legacy at {script}:{line_number}")
                calls.append((script.name, line_number, profile))

        self.assertTrue(calls, "no shell fixture verifier tree calls were found")
        profiles_by_script = {}
        for script_name, _line_number, profile in calls:
            profiles_by_script.setdefault(script_name, set()).add(profile)
        self.assertIn("test-gnome-packaged.sh", profiles_by_script)
        self.assertEqual(profiles_by_script.get("test-gnome-companion-notify.sh"), {"current"})

    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.root = pathlib.Path(self.temp.name)
        self.exe = self.root / "extstream"
        self.exe.write_text("fixture executable\n")
        self.exe.chmod(0o755)

    def tearDown(self):
        self.temp.cleanup()

    def make_tree(self, profile, version, *, archive_order=None, archive_members=None):
        names = verify.CURRENT_MEMBERS if profile == "current" else verify.LEGACY_MEMBERS
        names = list(archive_order or names)
        archive_names = list(archive_members or names)
        payloads = {name: (f"fixture {name} {version}\n").encode()
                    for name in set(names) | set(archive_names)}
        numeric_parts = tuple(int(part) for part in version.split("."))
        payloads["metadata.json"] = (json.dumps({
            "uuid": verify.CANONICAL_UUID, "version-name": version,
            "version": numeric_parts[0] * 1000000 + numeric_parts[1] * 1000 + numeric_parts[2],
        }) + "\n").encode()
        package = self.root / f"{profile}-{version}.zip"
        with zipfile.ZipFile(package, "w", compression=zipfile.ZIP_STORED) as archive:
            for name in archive_names:
                archive.writestr(name, payloads[name])
        tree = self.root / f"tree-{profile}-{version}"
        tree.mkdir(mode=0o755)
        canonical_exe = os.path.realpath(self.exe)
        for name in verify.CURRENT_MEMBERS if profile == "current" else verify.LEGACY_MEMBERS:
            data = payloads[name]
            if name == "config.js":
                data = ('// Rendered by extstream from the verified installation executable.\n'
                        'export const executablePath = ' + json.dumps(canonical_exe) + ';\n').encode()
            (tree / name).write_bytes(data)
            (tree / name).chmod(0o644)
        state = self.root / f"state-{profile}-{version}"
        state.mkdir(mode=0o755)
        names_expected = verify.CURRENT_MEMBERS if profile == "current" else verify.LEGACY_MEMBERS
        record = [{"name": name, "len": len((tree / name).read_bytes()),
                   "sha256": "sha256:" + hashlib.sha256((tree / name).read_bytes()).hexdigest()}
                  for name in names_expected]
        receipt = {"format": "extstream-companion-receipt", "version": 1,
                   "uuid": verify.CANONICAL_UUID, "destination": str(tree),
                   "tree": {"build": {"package_version": version, "executable": canonical_exe,
                                      "members": record}}}
        (state / "receipt.json").write_text(json.dumps(receipt))
        manifest = self.root / f"Cargo-{version}.toml"
        manifest.write_text(f'[package]\nversion = "{version}"\n')
        return tree, state, package, manifest, receipt

    def run_tree(self, profile, paths):
        tree, state, package, manifest = paths[:4]
        return subprocess.run([sys.executable, "-I", str(HERE / "gnome-packaged-verify.py"), "tree",
                               profile, str(tree), str(state), str(self.exe), str(package), str(manifest)],
                              text=True, capture_output=True)

    def make_rendered_candidate(self, version):
        """Render through companion_bundle, then model setup's executable-bound config and receipt."""
        if str(HERE) not in sys.path:
            sys.path.insert(0, str(HERE))
        import companion_bundle
        source_root = self.root / f"source-{version}"
        (source_root / "companion").mkdir(parents=True)
        for name in companion_bundle.COMPANION_FILES:
            shutil.copyfile(HERE.parent / "companion" / name, source_root / "companion" / name)
        shutil.copyfile(HERE.parent / "LICENSE", source_root / "LICENSE")
        manifest = source_root / "Cargo.toml"
        manifest.write_text(f'[package]\nversion = "{version}"\n')
        package = self.root / f"rendered-{version}.zip"
        package.write_bytes(companion_bundle.render_bundle(source_root))
        tree = self.root / f"rendered-tree-{version}"
        tree.mkdir(mode=0o755)
        canonical_exe = os.path.realpath(self.exe)
        with zipfile.ZipFile(package) as archive:
            members = {name: archive.read(name) for name in archive.namelist()}
        for name, data in members.items():
            if name == "config.js":
                data = ('// Rendered by extstream from the verified installation executable.\n'
                        'export const executablePath = ' + json.dumps(canonical_exe) + ';\n').encode()
            (tree / name).write_bytes(data)
            (tree / name).chmod(0o644)
        state = self.root / f"rendered-state-{version}"
        state.mkdir(mode=0o755)
        records = [{"name": name, "len": len((tree / name).read_bytes()),
                    "sha256": "sha256:" + hashlib.sha256((tree / name).read_bytes()).hexdigest()}
                   for name in companion_bundle.BUNDLE_FILES]
        (state / "receipt.json").write_text(json.dumps({
            "format": "extstream-companion-receipt", "version": 1,
            "uuid": verify.CANONICAL_UUID, "destination": str(tree),
            "tree": {"build": {"package_version": version, "executable": canonical_exe,
                               "members": records}},
        }))
        return tree, state, package, manifest

    def test_current_and_next_patch_candidate_cli_pass(self):
        for version in ("1.4.3", "1.4.4"):
            with self.subTest(version=version):
                result = self.run_tree("current", self.make_rendered_candidate(version))
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn(f"profile=current version={version}", result.stdout)

    def test_pinned_historical_shapes_pass_as_legacy_even_at_current_version(self):
        for version in ("1.4.0", "1.4.1", "1.4.2", "1.4.3"):
            with self.subTest(version=version):
                result = self.run_tree("legacy", self.make_tree("legacy", version))
                self.assertEqual(result.returncode, 0, result.stderr)

    def test_wrong_profile_is_rejected_in_actual_cli(self):
        result = self.run_tree("legacy", self.make_tree("current", "1.4.3"))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("AssertionError", result.stderr)

    def test_wrong_order_missing_extra_and_receipt_digest_are_rejected(self):
        normal = list(verify.CURRENT_MEMBERS)
        reordered = [normal[0], normal[1], normal[3], normal[2], *normal[4:]]
        result = self.run_tree("current", self.make_tree("current", "1.4.3", archive_order=reordered))
        self.assertNotEqual(result.returncode, 0)

        missing_archive = self.make_tree("current", "1.4.7",
                                         archive_members=normal[:-1])
        result = self.run_tree("current", missing_archive)
        self.assertNotEqual(result.returncode, 0)

        extra_archive = self.make_tree("current", "1.4.8",
                                       archive_members=[*normal, "unexpected.js"])
        result = self.run_tree("current", extra_archive)
        self.assertNotEqual(result.returncode, 0)

        missing = self.make_tree("current", "1.4.4")
        (missing[0] / "preferences-ui.js").unlink()
        result = self.run_tree("current", missing)
        self.assertNotEqual(result.returncode, 0)

        extra = self.make_tree("current", "1.4.5")
        (extra[0] / "unexpected.js").write_text("extra")
        result = self.run_tree("current", extra)
        self.assertNotEqual(result.returncode, 0)

        altered = self.make_tree("current", "1.4.6")
        receipt = altered[4]
        receipt["tree"]["build"]["members"][2]["sha256"] = "sha256:" + "00" * 32
        (altered[1] / "receipt.json").write_text(json.dumps(receipt))
        result = self.run_tree("current", altered)
        self.assertNotEqual(result.returncode, 0)


PENDING_UUID = "extstream-restriction-pending@example.org"
PREVIOUS_UUID = "extstream-restriction-previous@example.org"


def restriction_row(uuid, asset_id):
    accepted = {"release_id": asset_id * 10, "asset_id": asset_id, "digest": DIGEST}
    return {
        "uuid": uuid,
        "repository": {"repository_id": asset_id, "owner_id": asset_id + 1,
                       "url": "https://github.com/test/" + uuid.split("@")[0]},
        "asset_name": uuid + ".shell-extension.zip",
        "release_tag": "v1",
        "accepted_asset": accepted,
        "installed": {"path": "/unused", "fingerprint": DIGEST, "asset": accepted},
    }


class RestrictionFixtureTest(Fixture):
    def setUp(self):
        super().setUp()
        self.pending = restriction_row(PENDING_UUID, 11)
        self.previous = restriction_row(PREVIOUS_UUID, 21)
        self.record = {"before": self.pending, "target": dict(self.pending, release_tag="v2"),
                       "candidate": DIGEST, "delivered": DIGEST}
        self.manifest = self.root / "manifest.json"
        self.manifest.write_text(json.dumps({
            "format": "extstream-packaged-restriction-seed", "version": 1,
            "pending_uuid": PENDING_UUID, "previous_uuid": PREVIOUS_UUID,
            "sources": {"pending": self.pending, "previous": self.previous},
            "pending_delivery": self.record}))

    def state(self, **changes):
        data = {"version": 1, "sources": [self.pending, self.previous], "automatic": [],
                "deliveries": [self.record]}
        data.update(changes)
        path = self.root / "state.json"
        path.write_text(json.dumps(data))
        return str(path)

    def test_seeded_registry_passes(self):
        with contextlib.redirect_stdout(io.StringIO()):
            verify.restriction_registry(self.state(), str(self.manifest))

    def test_altered_previous_fingerprint_is_rejected(self):
        previous = json.loads(json.dumps(self.previous))
        previous["installed"]["fingerprint"] = "sha256:" + "00" * 32
        with self.assertRaises(AssertionError):
            verify.restriction_registry(self.state(sources=[self.pending, previous]), str(self.manifest))

    def test_automatic_pending_source_is_rejected(self):
        with self.assertRaises(AssertionError):
            verify.restriction_registry(self.state(automatic=[PENDING_UUID]), str(self.manifest))

    def test_missing_pending_record_is_rejected(self):
        with self.assertRaises(AssertionError):
            verify.restriction_registry(self.state(deliveries=[]), str(self.manifest))

    def test_previous_source_with_delivery_is_rejected(self):
        extra = dict(self.record, before=self.previous)
        with self.assertRaises(AssertionError):
            verify.restriction_registry(self.state(deliveries=[self.record, extra]), str(self.manifest))

    def test_pending_entry_requires_exact_version(self):
        path = self.root / "pending.json"
        entry = {"uuid": PENDING_UUID, "version": "v2"}
        path.write_text(json.dumps({"format": "extstream-companion-pending", "version": 1, "pending": [entry]}))
        with contextlib.redirect_stdout(io.StringIO()):
            verify.pending_entry(str(path), PENDING_UUID, "v2")
        with self.assertRaises(AssertionError):
            verify.pending_entry(str(path), PENDING_UUID, "v3")
        with self.assertRaises(AssertionError):
            verify.pending_entry(str(path), PREVIOUS_UUID, "v2")

    def test_other_sources_excludes_every_fixture_uuid(self):
        other = {"uuid": "other@example.org", "url": "https://github.com/a/b", "mode": "notify",
                 "installed_version": "1", "available_version": None, "state": "installed"}
        rows = [other] + [dict(other, uuid=uuid) for uuid in (UUID, PENDING_UUID, PREVIOUS_UUID)]
        path = self.root / "sources.json"
        path.write_text(json.dumps({"format": "extstream-companion-sources", "version": 1, "sources": rows}))
        out = io.StringIO()
        with contextlib.redirect_stdout(out):
            verify.other_sources(str(path), UUID, PENDING_UUID, PREVIOUS_UUID)
        self.assertEqual(json.loads(out.getvalue()), [other])


class ExpectTest(Fixture):
    def manifest(self):
        path = self.root / "Cargo.toml"
        path.write_text('[package]\nversion = "0.1.7"\n')
        return str(path)

    def token(self):
        path = self.root / "token"
        path.write_text("ghs_fixture_value\n")
        return str(path)

    def fake_github(self, release_overrides=None, assets=None, asset_name=None):
        archive = io.BytesIO()
        with zipfile.ZipFile(archive, "w") as package:
            package.writestr("metadata.json", json.dumps({"uuid": UUID, "shell-version": ["51"]}))
        self.archive = archive.getvalue()
        asset = {"id": 4004, "name": asset_name or UUID + ".shell-extension.zip", "state": "uploaded",
                 "digest": "sha256:" + hashlib.sha256(self.archive).hexdigest(),
                 "browser_download_url": "https://fixture.invalid/asset.zip"}
        release = {"id": 3003, "tag_name": "v9.9.9", "draft": False, "prerelease": False,
                   "assets": assets if assets is not None else [asset]}
        release.update(release_overrides or {})
        repo = {"id": 1001, "full_name": "Vyachean/gnome-extension-dash-suggestions", "private": False,
                "owner": {"id": 2002}}

        def get(api_path, token):
            self.assertEqual(token, "ghs_fixture_value")
            return repo if api_path.endswith("gnome-extension-dash-suggestions") else release
        return get

    def run_expect(self, get, asset_name=None):
        out = self.root / "out.json"
        with mock.patch.object(verify, "github_json", side_effect=get):
            response = mock.MagicMock()
            response.__enter__.return_value.read.return_value = getattr(self, "archive", b"")
            with mock.patch.object(verify.urllib.request, "urlopen", return_value=response):
                args = (self.token(), "Vyachean/gnome-extension-dash-suggestions", UUID,
                        self.manifest(), str(out))
                if asset_name is None:
                    verify.expect(*args)
                else:
                    verify.expect(*args, asset_name=asset_name)
        return json.loads(out.read_text())

    def test_resolves_exact_identities_as_strings(self):
        resolved = self.run_expect(self.fake_github())
        self.assertEqual(resolved["release_id"], "3003")
        self.assertEqual(resolved["asset_id"], "4004")
        self.assertEqual(resolved["repository_id"], "1001")
        self.assertEqual(resolved["owner_id"], "2002")
        self.assertEqual(resolved["digest"], "sha256:" + hashlib.sha256(self.archive).hexdigest())
        self.assertEqual(resolved["gnome_major"], "51")
        self.assertEqual(resolved["repository_url"], EXPECTED["repository_url"])
        self.assertEqual(resolved["canonical_version"], 1007)

    def test_resolves_uuid_named_asset_by_default(self):
        resolved = self.run_expect(self.fake_github())
        self.assertEqual(resolved["asset_name"], UUID + ".shell-extension.zip")

    def test_resolves_explicit_non_uuid_asset_name(self):
        name = "publisher-named-extension.shell-extension.zip"
        resolved = self.run_expect(self.fake_github(asset_name=name), asset_name=name)
        self.assertEqual(resolved["asset_name"], name)

    def test_explicit_wrong_asset_name_is_refused(self):
        actual = "publisher-named-extension.shell-extension.zip"
        with self.assertRaises(AssertionError):
            self.run_expect(self.fake_github(asset_name=actual), asset_name="wrong.shell-extension.zip")

    def test_prerelease_is_refused(self):
        with self.assertRaises(AssertionError):
            self.run_expect(self.fake_github({"prerelease": True}))

    def test_draft_is_refused(self):
        with self.assertRaises(AssertionError):
            self.run_expect(self.fake_github({"draft": True}))

    def test_duplicate_compatible_asset_is_refused(self):
        asset = {"id": 4004, "name": UUID + ".shell-extension.zip", "state": "uploaded", "digest": DIGEST}
        with self.assertRaises(AssertionError):
            self.run_expect(self.fake_github(assets=[asset, dict(asset, id=4005)]))

    def test_duplicate_non_uuid_named_asset_is_refused(self):
        name = "publisher-named-extension.shell-extension.zip"
        asset = {"id": 4004, "name": name, "state": "uploaded", "digest": DIGEST}
        with self.assertRaises(AssertionError):
            self.run_expect(self.fake_github(assets=[asset, dict(asset, id=4005)]), asset_name=name)

    def test_missing_digest_is_refused(self):
        asset = {"id": 4004, "name": UUID + ".shell-extension.zip", "state": "uploaded", "digest": None}
        with self.assertRaises(AssertionError):
            self.run_expect(self.fake_github(assets=[asset]))

    def test_download_digest_mismatch_is_refused_for_explicit_asset(self):
        name = "publisher-named-extension.shell-extension.zip"
        asset = {"id": 4004, "name": name, "state": "uploaded", "digest": DIGEST,
                 "browser_download_url": "https://fixture.invalid/asset.zip"}
        with self.assertRaises(AssertionError):
            self.run_expect(self.fake_github(assets=[asset]), asset_name=name)

    def test_token_with_whitespace_is_refused(self):
        path = self.root / "bad-token"
        path.write_text("ghs bad\n")
        with self.assertRaises(AssertionError):
            verify.read_token(str(path))


class VisualManifestTest(Fixture):
    def manifest(self, restricted_page="detail", restricted_uuid="extstream-restriction-pending@example.org"):
        import hashlib
        names = ("overview", "add-review", "add-review-dark", "source-review",
                 "source-review-light", "restricted-remove", "empty")
        rows = [
            {"uuid": "extstream-restriction-pending@example.org", "state": "pending"},
            {"uuid": "extstream-restriction-previous@example.org", "state": "installed"},
            {"uuid": "extstream-restriction-registered@example.org", "state": "registered"},
            {"uuid": "extstream-restriction-conflict@example.org", "state": "conflict"},
        ]
        captures = []
        for name in names:
            page = "overview" if name in ("overview", "empty") else "add" if name.startswith("add-") else "detail"
            state = {
                "title": "Extstream", "mapped": True, "visible": True, "active": True,
                "width": 620 if name == "overview" else 420, "height": 680,
                "page": restricted_page if name == "restricted-remove" else page,
                "selected_uuid": restricted_uuid if name == "restricted-remove" else None,
                "rows": 4 if name == "overview" else 0,
                "row_uuids": [row["uuid"] for row in rows] if name == "overview" else [],
                "row_states": rows if name == "overview" else [],
                "root_page": {"mapped": True, "visible": True, "width": 620, "height": 600},
                "root_group": {"mapped": True, "visible": True, "width": 600, "height": 560},
                "empty_message": "No tracked extensions yet. Choose Add extension to review a GitHub release." if name == "empty" else "",
                "operation_feedback": "Tracking stopped; installed files kept for Dash Suggestions." if name == "empty" else
                    "4 tracked extensions" if name == "overview" else "",
                "row_widgets": [{"uuid": row["uuid"], "mapped": True, "visible": True, "width": 580,
                                 "height": 52, "title": row["uuid"].split("@")[0], "subtitle": row["state"]}
                                for row in rows] if name == "overview" else [],
                "root_controls": [{"mapped": True, "visible": True, "width": 120, "height": 32},
                                  {"mapped": True, "visible": True, "width": 36, "height": 32}]
                    if name in ("overview", "empty") else [],
                "native_toolbar": {"mapped": True, "visible": True, "width": 420, "height": 680} if page in ("add", "detail") else None,
                "native_header_bar": {"mapped": True, "visible": True, "width": 420, "height": 48} if page in ("add", "detail") else None,
                "native_back_button": page in ("add", "detail"),
                "native_title_visible": page in ("add", "detail"),
                "navigation_page_title": "Add extension" if page == "add" else "CI source" if page == "detail" else None,
                "page_content": {"mapped": True, "visible": True, "width": 420, "height": 600} if page in ("add", "detail") else None,
                "visible_summary": "Verified release is ready for review." if page == "add" else
                    "Notify mode asks before future deliveries." if page == "detail" else "",
                "technical_details": {"visible": True, "expanded": False} if page in ("add", "detail") else None,
                "review_buttons": {"primary_visible": True, "primary_sensitive": True, "cancel_visible": True}
                    if page in ("add", "detail") else None,
                "detail_actions": {key: {"mapped": True, "visible": True, "width": 400, "height": 48}
                                   for key in ("notify", "automatic", "remove")} if page == "detail" else None,
                "technical_expanded": False,
                "active_toast": False,
                "input_method": "GTK widget signals; GNOME NavigationPage root/detail and Back transitions verified by the native preferences harness",
                "dark": name in ("add-review-dark", "source-review", "restricted-remove"),
                "color_scheme": "prefer-dark" if name in ("add-review-dark", "source-review", "restricted-remove") else "prefer-light",
                "probe": "GTK-rendered mapped window via Gtk.WidgetPaintable in the installed canonical prefs.js driver",
            }
            raw = (name + "-png").encode()
            (self.root / f"{name}.png").write_bytes(raw)
            captures.append({"name": name, "sha256": hashlib.sha256(raw).hexdigest(),
                             "theme": "'prefer-dark'" if state["dark"] else "'prefer-light'",
                             "window_capture": True,
                             "producer": "GTK-rendered mapped window via Gtk.WidgetPaintable in the installed canonical prefs.js driver",
                             "geometry_px": [state["width"], state["height"]],
                             "gtk_window_state": state,
                             "gtk_state_sha256": hashlib.sha256(json.dumps(state, sort_keys=True, separators=(",", ":")).encode()).hexdigest(),
                             "window_title_sha256": hashlib.sha256(state["title"].encode()).hexdigest()})
        path = self.root / "visual.json"
        path.write_text(json.dumps({"captures": captures}))
        return path

    def test_requires_actual_detail_identity_and_all_four_row_states(self):
        path = self.manifest()
        with contextlib.redirect_stdout(io.StringIO()):
            verify.visual_manifest(str(path), str(self.root))

    def test_empty_capture_keeps_guidance_and_immediate_result_together(self):
        path = self.manifest()
        data = json.loads(path.read_text())
        empty = next(item for item in data["captures"] if item["name"] == "empty")["gtk_window_state"]
        self.assertIn("No tracked extensions yet", empty["empty_message"])
        self.assertIn("Tracking stopped; installed files kept", empty["operation_feedback"])

    def test_overview_rejects_stale_removal_feedback_after_repopulation(self):
        path = self.manifest()
        data = json.loads(path.read_text())
        entry = next(item for item in data["captures"] if item["name"] == "overview")
        overview = entry["gtk_window_state"]
        overview["operation_feedback"] = "Tracking stopped; installed files kept for Dash Suggestions."
        entry["gtk_state_sha256"] = __import__("hashlib").sha256(
            json.dumps(overview, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
        path.write_text(json.dumps(data))
        with self.assertRaises(AssertionError):
            verify.visual_manifest(str(path), str(self.root))

    def test_rejects_old_literal_page_title(self):
        path = self.manifest(restricted_page="Extension details")
        with self.assertRaises(AssertionError):
            verify.visual_manifest(str(path), str(self.root))

    def test_rejects_wrong_selected_source_uuid(self):
        path = self.manifest(restricted_uuid="extstream-restriction-conflict@example.org")
        with self.assertRaises(AssertionError):
            verify.visual_manifest(str(path), str(self.root))

    def test_inactive_mapped_window_is_valid_capture_state(self):
        path = self.manifest()
        data = json.loads(path.read_text())
        data["captures"][0]["gtk_window_state"]["active"] = False
        state = data["captures"][0]["gtk_window_state"]
        data["captures"][0]["gtk_state_sha256"] = __import__("hashlib").sha256(
            json.dumps(state, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
        path.write_text(json.dumps(data))
        with contextlib.redirect_stdout(io.StringIO()):
            verify.visual_manifest(str(path), str(self.root))

    def test_manifest_checks_theme_for_every_required_capture_including_empty(self):
        path = self.manifest()
        data = json.loads(path.read_text())
        empty = next(item for item in data["captures"] if item["name"] == "empty")
        empty["theme"] = "'prefer-dark'"
        path.write_text(json.dumps(data))
        with self.assertRaises(AssertionError):
            verify.visual_manifest(str(path), str(self.root))

    def test_overview_requires_actual_mapped_list_rows_and_controls(self):
        path = self.manifest()
        data = json.loads(path.read_text())
        entry = next(item for item in data["captures"] if item["name"] == "overview")
        overview = entry["gtk_window_state"]
        overview["root_group"]["mapped"] = False
        entry["gtk_state_sha256"] = __import__("hashlib").sha256(
            json.dumps(overview, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
        path.write_text(json.dumps(data))
        with self.assertRaises(AssertionError):
            verify.visual_manifest(str(path), str(self.root))

    def test_empty_capture_requires_visible_empty_message(self):
        path = self.manifest()
        data = json.loads(path.read_text())
        entry = next(item for item in data["captures"] if item["name"] == "empty")
        empty = entry["gtk_window_state"]
        empty["empty_message"] = ""
        entry["gtk_state_sha256"] = __import__("hashlib").sha256(
            json.dumps(empty, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
        path.write_text(json.dumps(data))
        with self.assertRaises(AssertionError):
            verify.visual_manifest(str(path), str(self.root))


class ScreenshotThemeTest(Fixture):
    @mock.patch.object(verify.subprocess, "check_output", return_value="'default'")
    def test_dark_capture_passes_while_desktop_scheme_is_unchanged(self, check_output):
        state = {"dark": True, "color_scheme": "prefer-dark"}
        verify.verify_capture_theme("add-review-dark", state, "prefer-dark")
        check_output.assert_not_called()

    def test_mismatched_capture_state_is_rejected(self):
        with self.assertRaises(AssertionError):
            verify.verify_capture_theme("add-review-dark", {"dark": False, "color_scheme": "prefer-dark"}, "prefer-dark")
        with self.assertRaises(AssertionError):
            verify.verify_capture_theme("add-review-dark", {"dark": True, "color_scheme": "prefer-light"}, "prefer-dark")


if __name__ == "__main__":
    unittest.main()
