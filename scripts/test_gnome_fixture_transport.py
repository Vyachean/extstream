import ast
import base64
import hashlib
import io
import importlib.util
import json
import os
import pathlib
import runpy
import re
import shutil
import struct
import sys
import types
import subprocess
import tempfile
import time
import unittest
import urllib.parse
import xml.etree.ElementTree as ET
from unittest.mock import patch
import zipfile
import zlib

from companion_bundle import render_bundle


ROOT = pathlib.Path(__file__).resolve().parents[1]
LINK_ARTIFACTS = {
    f"standalone-link-{variant}.{suffix}"
    for variant in ("compact", "narrow", "dark")
    for suffix in ("png", "json")
}


class GnomeFixtureTransportTests(unittest.TestCase):
    def test_companion_render_and_guest_staging_match_runtime_inventories(self):
        companion = ROOT / "companion"
        authorities = {path.stem for path in companion.glob("*.ts")}
        self.assertEqual(len(authorities), 32)
        generated = {f"{name}.js" for name in authorities}
        self.assertEqual(
            {path.name for path in companion.glob("*.js")} - {"test-client.js"},
            generated,
            "checked-in JavaScript must match the 32 TypeScript runtime authorities",
        )

        bundle = importlib.import_module("companion_bundle")
        package_files = set(bundle.COMPANION_FILES)
        self.assertEqual(package_files, generated | {"metadata.json"})
        self.assertEqual(len(bundle.BUNDLE_FILES), 34)

        renderer = (companion / "render-dev-fixture.sh").read_text()
        render_loop = re.search(r"for file in (.*?); do", renderer, re.DOTALL)
        self.assertIsNotNone(render_loop, "render-dev fixture source inventory was not found")
        render_sources = set(render_loop.group(1).split())
        self.assertIn("preferences-ui-composition.js", render_sources)
        self.assertIn("preferences-ui-controls.js", render_sources)
        self.assertIn("preferences-ui-lifecycle.js", render_sources)
        # Development fixtures generate config.js for their selected executable.
        self.assertNotIn("config.js", render_sources)
        pending = [companion / "prefs.js", companion / "extension.js"]
        entrypoint_imports = set()
        import_pattern = re.compile(r"(?:import|export)\b.*?\bfrom\s+['\"](\./[^'\"]+\.js)['\"]", re.DOTALL)
        while pending:
            module = pending.pop()
            if module in entrypoint_imports:
                continue
            entrypoint_imports.add(module)
            pending.extend((module.parent / path).resolve()
                           for path in import_pattern.findall(module.read_text()))
        required_render = {module.name for module in entrypoint_imports} - {"config.js"}
        self.assertEqual(render_sources, required_render | {"metadata.json", "extension.js"},
                         "render-dev inventory must be the preferences import closure plus its metadata and entrypoint")

        host = (ROOT / "scripts/test-fedora-gnome.sh").read_text()
        self.assertIn('cp -R companion "$root/seed/companion"', host,
                      "Fedora host must seed the checked-in companion tree")
        guest = (ROOT / "scripts/test-fedora-guest.sh").read_text()
        transport = re.search(
            r'install -m 0644 (?P<sources>.*?)"\$RUNNER_TEMP/companion/"', guest, re.DOTALL
        )
        self.assertIsNotNone(transport, "guest companion transport command was not found")
        transported = set(re.findall(r'"\$seed/companion/([^" ]+\.(?:js|json|sh))"', transport.group("sources")))
        expected_guest = generated - {"config.js"}
        self.assertTrue(expected_guest <= transported,
                        f"guest staging omits generated runtime modules: {sorted(expected_guest - transported)}")
        self.assertTrue({"install-link.js", "install-link-app.js", "test-client.js"} <= transported)

        tty = (ROOT / "scripts/test-gnome-tty.sh").read_text()
        readability = re.search(r"for input in (.*?); do", tty, re.DOTALL)
        self.assertIsNotNone(readability, "TTY guest readability inventory was not found")
        readable = set(re.findall(r"companion/([^\s]+)", readability.group(1)))
        expected_readable = (transported - {"metadata.json"}) | {"metadata.json"}
        self.assertEqual(readable, expected_readable,
                         f"TTY readability inventory differs from guest companion staging: "
                         f"missing={sorted(expected_readable - readable)} extra={sorted(readable - expected_readable)}")

        # Exercise the actual selective install command and renderer with disposable files.
        with tempfile.TemporaryDirectory(prefix="extstream-companion-stage-") as temporary:
            root = pathlib.Path(temporary)
            seed_companion = root / "seed/companion"
            seed_companion.mkdir(parents=True)
            for name in transported:
                shutil.copyfile(companion / name, seed_companion / name)
            staged = root / "runner/companion"
            staged.parent.mkdir()
            command = transport.group("sources") + '"$RUNNER_TEMP/companion/"'
            result = subprocess.run(
                ["bash", "-c", 'set -euo pipefail\nseed="$1" RUNNER_TEMP="$2"\ninstall -d "$RUNNER_TEMP/companion"\ninstall -m 0644 ' + command,
                 "guest-stage", str(root / "seed"), str(root / "runner")],
                cwd=ROOT, capture_output=True, text=True, check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual({path.name for path in staged.iterdir()}, transported)

            executable = root / "extstream"
            executable.write_text("#!/bin/sh\nexit 0\n")
            executable.chmod(0o755)
            shutil.copyfile(ROOT / "Cargo.toml", root / "runner/Cargo.toml")
            render_output = root / "rendered"
            result = subprocess.run(
                ["bash", str(staged / "render-dev-fixture.sh"), str(executable), str(render_output)],
                cwd=ROOT, capture_output=True, text=True, check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual({path.name for path in render_output.iterdir()}, render_sources | {"config.js"})

    def test_preferences_views_have_complete_staged_gjs_import_closure(self):
        companion = ROOT / "companion"
        pending = [companion / "prefs.js"]
        imported = set()
        import_pattern = re.compile(r"(?:import|export)\b.*?\bfrom\s+['\"](\./[^'\"]+\.js)['\"]", re.DOTALL)
        while pending:
            module = pending.pop()
            if module in imported:
                continue
            imported.add(module)
            for relative in import_pattern.findall(module.read_text()):
                dependency = (module.parent / relative).resolve()
                self.assertTrue(dependency.is_relative_to(companion))
                pending.append(dependency)

        view_modules = {
            "preferences-presentation.js",
            "preferences-overview.js",
            "preferences-add-view.js",
            "preferences-install-flow.js",
            "preferences-source-view.js",
            "preferences-source-list.js",
            "preferences-window-lifecycle.js",
            "preferences-refresh.js",
            "preferences-source-flow.js",
            "preferences-source-review.js",
        }
        imported_names = {module.name for module in imported}
        self.assertTrue(view_modules <= imported_names,
                        f"preferences UI import closure omits modules: {sorted(view_modules - imported_names)}")
        for name in view_modules:
            self.assertTrue((companion / name).is_file(), f"generated preferences module is missing: {name}")

        staged_scripts = (
            "scripts/test-fedora-guest.sh",
            "scripts/test-gnome-registered.sh",
            "scripts/test-gnome-tty.sh",
            "companion/render-dev-fixture.sh",
            "scripts/gnome-scenario-setup.sh",
        )
        for relative in staged_scripts:
            content = (ROOT / relative).read_text()
            for name in view_modules:
                self.assertIn(name, content, f"{relative} does not stage {name}")

    def test_guest_transports_all_client_runtime_imports(self):
        guest = (ROOT / "scripts/test-fedora-guest.sh").read_text()
        transport = re.search(
            r'install -m 0644 (?P<sources>.*?)"\$RUNNER_TEMP/companion/"',
            guest,
            re.DOTALL,
        )
        self.assertIsNotNone(transport, "guest companion transport command was not found")
        transported = set(re.findall(r'"\$seed/companion/([^" ]+\.js)"', transport.group("sources")))

        pending = [ROOT / "companion/install-link.js"]
        imported = set()
        import_pattern = re.compile(r"(?:import|export)\b.*?\bfrom\s+['\"](\./[^'\"]+\.js)['\"]", re.DOTALL)
        while pending:
            module = pending.pop()
            if module in imported:
                continue
            imported.add(module)
            for relative in import_pattern.findall(module.read_text()):
                dependency = (module.parent / relative).resolve()
                self.assertTrue(dependency.is_relative_to(ROOT / "companion"))
                pending.append(dependency)

        client_runtime = {
            module.name for module in imported
            if module.parent == ROOT / "companion"
            and (module.name == "client.js" or module.name.startswith("client-"))
        }
        self.assertTrue(client_runtime, "install-link client import closure was empty")
        self.assertTrue(client_runtime <= transported,
                        f"guest transport omits imported client modules: {sorted(client_runtime - transported)}")

    def test_timed_background_boundary_normalizes_absence_and_preserves_identity(self):
        verify_path = ROOT / "scripts/gnome-packaged-verify.py"
        spec = importlib.util.spec_from_file_location("packaged_verify_journal_boundary", verify_path)
        verify = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(verify)
        with tempfile.TemporaryDirectory(prefix="extstream-background-journal-") as temporary:
            before = pathlib.Path(temporary) / "before.json"
            after = pathlib.Path(temporary) / "after.json"
            # The exact Rust Default is the predecessor when no journal exists.
            before.write_text("null\n")
            after.write_text(json.dumps({"version": 1, "cursor": None, "checked": [{"uuid": "x"}],
                                         "actions": [], "notified": []}))
            output = io.StringIO()
            with patch("sys.stdout", output):
                verify.background_check_journal(before, after)
            self.assertIn("checked", output.getvalue())
            self.assertIn("before=list(count=0) after=list(count=1)", output.getvalue())
            self.assertNotIn('"uuid"', output.getvalue())
            # Existing v1 state accepts ordinary updates with omitted optional
            # fields normalized to their serde defaults.
            before.write_text(json.dumps({"version": 1, "cursor": None, "notified": []}))
            after.write_text(json.dumps({"version": 1, "cursor": "x", "notified": [],
                                         "checked": [{"uuid": "x"}]}))
            verify.background_check_journal(before, after)
            stable_before = pathlib.Path(temporary) / "stable-before"
            stable_after = pathlib.Path(temporary) / "stable-after"
            stable_before.write_bytes(b"registry and pending snapshots")
            stable_after.write_bytes(stable_before.read_bytes())
            verify.background_check_boundary(stable_before, stable_after, before, after)
            stable_after.write_bytes(b"registry and mutated pending snapshots")
            with self.assertRaisesRegex(AssertionError, "source, pending"):
                verify.background_check_boundary(stable_before, stable_after, before, after)
            stable_after.write_bytes(stable_before.read_bytes())
            after.write_text(json.dumps({"version": 1, "cursor": None, "checked": [],
                                         "actions": [{"pending": "changed"}], "notified": []}))
            with self.assertRaisesRegex(AssertionError, "identity/pending field changed"):
                verify.background_check_boundary(stable_before, stable_after, before, after)
            for field, value in (("notified", [{"uuid": "secret-value"}]),
                                 ("actions", [{"uuid": "secret-value"}])):
                after.write_text(json.dumps({"version": 1, "cursor": None, "notified": [],
                                             "actions": [], field: value}))
                output = io.StringIO()
                with patch("sys.stdout", output), self.assertRaisesRegex(
                        AssertionError, "identity/pending field changed"):
                    verify.background_check_journal(before, after)
                self.assertIn(f"{field}: before=", output.getvalue())
                self.assertNotIn("secret-value", output.getvalue())
            for invalid_version in (2, 1.0, True):
                after.write_text(json.dumps({"version": invalid_version, "cursor": None, "notified": []}))
                with self.assertRaisesRegex(AssertionError, "unsupported after background journal version"):
                    verify.background_check_journal(before, after)
            before.write_text(json.dumps({"version": 1, "cursor": None, "notified": []}))
            after.write_text("null\n")
            output = io.StringIO()
            with patch("sys.stdout", output), self.assertRaisesRegex(AssertionError, "unexpectedly deleted"):
                verify.background_check_journal(before, after)
            self.assertIn("background journal deletion: before=object after=null", output.getvalue())
            before.write_text("null\n")
            after.write_text(json.dumps({"version": 1, "cursor": None, "notified": []}))
            cli = subprocess.run(
                [sys.executable, "-I", str(verify_path), "background-check-boundary",
                 str(stable_before), str(stable_after), str(before), str(after)],
                capture_output=True, text=True, check=False,
            )
            self.assertEqual(cli.returncode, 0, cli.stderr)
            after.write_text(json.dumps({"version": 9, "cursor": None, "notified": []}))
            cli = subprocess.run(
                [sys.executable, "-I", str(verify_path), "background-check-boundary",
                 str(stable_before), str(stable_after), str(before), str(after)],
                capture_output=True, text=True, check=False,
            )
            self.assertNotEqual(cli.returncode, 0)
            self.assertIn("unsupported after background journal version", cli.stderr)

    def test_input_fixture_cleanup_accepts_fixture_list_changes_and_rejects_unrelated_changes(self):
        verify_path = ROOT / "scripts/gnome-packaged-verify.py"
        spec = importlib.util.spec_from_file_location("packaged_verify_fixture_cleanup", verify_path)
        verify = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(verify)
        uuid = "extstream-ci-input-fixture@example.org"
        enabled_before = "['org.example.enabled']"
        disabled_before = "['org.example.disabled']"
        verify.fixture_membership_change_allowed(enabled_before, "['org.example.enabled', "
                                                 f"'{uuid}']", uuid)
        verify.fixture_membership_change_allowed(disabled_before, "['org.example.disabled', "
                                                 f"'{uuid}']", uuid)
        verify.fixture_membership_change_allowed(disabled_before, disabled_before, uuid)
        with self.assertRaisesRegex(AssertionError, "unrelated extension-list mutation"):
            verify.fixture_membership_change_allowed(disabled_before,
                                                     f"['org.example.disabled', '{uuid}', 'org.example.other']", uuid)
        with self.assertRaisesRegex(AssertionError, "order or unrelated membership changed"):
            verify.fixture_membership_change_allowed("['org.example.first', 'org.example.second']",
                                                     "['org.example.second', 'org.example.first']", uuid)

    def test_atspi_zeroed_screen_extents_are_never_reinterpreted(self):
        driver_path = ROOT / "scripts/test-gnome-production-link.py"
        tree = ast.parse(driver_path.read_text())
        function = next(node for node in tree.body if isinstance(node, ast.FunctionDef)
                        and node.name == "node_extents")
        requests = []
        class Component:
            def getExtents(self, coordinate):
                requests.append(coordinate)
                if coordinate == 0:
                    return types.SimpleNamespace(x=0, y=0, width=417, height=34)
                return types.SimpleNamespace(x=17, y=23, width=417, height=34)
        node = types.SimpleNamespace(queryComponent=lambda: Component())
        namespace = {"pyatspi": types.SimpleNamespace(WINDOW_COORDS=1), "RuntimeError": RuntimeError}
        exec(compile(ast.Module(body=[function], type_ignores=[]), str(driver_path), "exec"), namespace)
        self.assertEqual(namespace["node_extents"](node), (17, 23, 417, 34))
        self.assertEqual(requests, [1], "must request WINDOW_COORDS, never zeroed SCREEN coordinates")

    def test_window_local_geometry_maps_only_when_frame_and_buffer_origin_is_unambiguous(self):
        driver_path = ROOT / "scripts/test-gnome-production-link.py"
        tree = ast.parse(driver_path.read_text())
        functions = [node for node in tree.body if isinstance(node, ast.FunctionDef)
                     and node.name in {"compositor_origin", "global_control_extents"}]
        root, button = object(), object()
        extents = {root: (0, 0, 417, 73), button: (0, 0, 417, 34)}
        namespace = {"node_extents": lambda node: extents[node], "RuntimeError": RuntimeError,
                     "print": lambda *_args: None}
        exec(compile(ast.Module(body=functions, type_ignores=[]), str(driver_path), "exec"), namespace)
        info = {"bounds": (304, 364, 417, 73), "buffer": (304, 364, 417, 73)}
        self.assertEqual(namespace["global_control_extents"](root, button, info),
                         (304, 364, 417, 34))
        with self.assertRaisesRegex(RuntimeError, "ambiguous"):
            namespace["compositor_origin"]((0, 0, 417, 73), (304, 364, 417, 73), (300, 360, 417, 73))
        with self.assertRaisesRegex(RuntimeError, "neither"):
            namespace["compositor_origin"]((0, 0, 417, 72), (304, 364, 417, 73), (304, 364, 415, 73))
        with self.assertRaisesRegex(RuntimeError, "incompatible origins"):
            namespace["compositor_origin"]((0, 0, 417, 73), (304, 364, 417, 73), (900, 900, 416, 72))

    def test_fedora_seed_executes_complete_input_fixture_staging(self):
        host = (ROOT / "scripts/test-fedora-gnome.sh").read_text()
        match = re.search(r"^stage_gnome_input_fixture\(\) \{\n(.*?)^\}", host,
                          re.MULTILINE | re.DOTALL)
        self.assertIsNotNone(match, "Fedora host has no input fixture staging function")
        function = "stage_gnome_input_fixture() {\n" + match.group(1) + "}\n"
        self.assertIn('stage_gnome_input_fixture "$root/seed"', host)
        self.assertLess(host.index('stage_gnome_input_fixture "$root/seed"'), host.index('genisoimage '))
        with tempfile.TemporaryDirectory(prefix="extstream-gnome-input-seed-") as temporary:
            seed = pathlib.Path(temporary) / "seed"
            result = subprocess.run(
                ["bash", "-c", function + '\nstage_gnome_input_fixture "$1"', "stage-test", str(seed)],
                cwd=ROOT, capture_output=True, text=True, check=False,
            )
            self.assertEqual(result.returncode, 0, result.stderr)
            staged = seed / "gnome-input-fixture"
            self.assertEqual(sorted(path.name for path in staged.iterdir()), ["extension.js", "metadata.json"])
            for name in ("metadata.json", "extension.js"):
                self.assertEqual((staged / name).read_bytes(),
                                 (ROOT / "scripts/gnome-input-fixture" / name).read_bytes())

    def test_bridge_staging_follows_isolated_host_guest_seed_layout(self):
        host = (ROOT / "scripts/test-fedora-gnome.sh").read_text()
        guest = (ROOT / "scripts/test-fedora-guest.sh").read_text()
        tty = (ROOT / "scripts/test-gnome-tty.sh").read_text()
        self.assertIn('install -d -m 0755 "$root/seed/install"', host)
        self.assertIn('install -m 0644 install/index.html install/bridge.js install/repository-corpus.json "$root/seed/install/"', host)
        self.assertIn('install -m 0644 "$seed/install/index.html" "$seed/install/bridge.js"', guest)
        self.assertIn('"$(dirname "$0")/install/index.html"', tty)
        self.assertIn('"$(dirname "$0")/install/bridge.js"', tty)
        self.assertNotIn('"$(dirname "$0")/../install/', tty)
        with tempfile.TemporaryDirectory(prefix="extstream-bridge-seed-") as temporary:
            root = pathlib.Path(temporary)
            seed = root / "seed"
            host_lines = host.splitlines()
            host_start = next(i for i, line in enumerate(host_lines)
                              if line == 'install -d -m 0755 "$root/seed/install"')
            host_stage = "\n".join(host_lines[host_start:host_start + 2])
            result = subprocess.run(["bash", "-c", f'root="$1"\n{host_stage}', "host-stage", str(root)],
                                    cwd=ROOT, capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            guest_lines = guest.splitlines()
            guest_start = next(i for i, line in enumerate(guest_lines)
                               if line == 'install -d -m 0755 "$RUNNER_TEMP/install"')
            guest_stage = "\n".join(guest_lines[guest_start:guest_start + 3])
            result = subprocess.run(["bash", "-c", f'seed="$1" RUNNER_TEMP="$2"\n{guest_stage}',
                                     "guest-stage", str(seed), str(root / "guest")],
                                    cwd=ROOT, capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            for name in ("index.html", "bridge.js"):
                self.assertEqual((root / "guest/install" / name).read_bytes(),
                                 (seed / "install" / name).read_bytes())
            # Execute the exact TTY install commands with its real mounted-seed
            # $0, substituting only the disposable destination and owner flags.
            lines = tty.splitlines()
            start = next(i for i, line in enumerate(lines) if line.startswith('install -d -o extstream-ci -g extstream-ci -m 0755 /home/extstream-ci/install'))
            end = next(i for i in range(start + 1, len(lines)) if lines[i].startswith("install -d "))
            block = "\n".join(lines[start:end]) + "\n"
            block = block.replace("/home/extstream-ci", str(root / "home"))
            block = block.replace("-o extstream-ci -g extstream-ci ", "")
            dest = root / "home" / "install"
            result = subprocess.run(["bash", "-c", block, str(seed / "test-gnome-tty.sh")],
                                    cwd=ROOT, capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            for name in ("index.html", "bridge.js"):
                self.assertEqual((dest / name).read_bytes(), (ROOT / "install" / name).read_bytes())
            self.assertFalse((root / "install").exists(), "test must not create a sibling install directory")

    def test_input_fixture_is_gnome_51_esm_and_xml_matches_executed_result(self):
        fixture = (ROOT / "scripts/gnome-input-fixture/extension.js").read_text()
        self.assertIn("import Gio from 'gi://Gio';", fixture)
        self.assertIn("import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';", fixture)
        self.assertIn("export default class CiInputFixture extends Extension", fixture)
        self.assertNotIn("imports.gi", fixture)
        self.assertNotIn("function init()", fixture)
        driver = (ROOT / "scripts/test-gnome-production-link.py").read_text()
        self.assertIn('reply.get_type_string() != "(biiiiiiiiii)"', driver)
        syntax = subprocess.run(["node", "--input-type=module", "--check"], input=fixture,
                                capture_output=True, text=True, check=False)
        self.assertEqual(syntax.returncode, 0, syntax.stderr)

        xml_text = re.search(r"const XML = `(.+?)`;", fixture, re.DOTALL).group(1)
        root = ET.fromstring(xml_text)
        js = re.sub(r"^import .*?;\n", "", fixture, flags=re.MULTILINE)
        js = "class Extension {}\nconst Main = {layoutManager: {monitors: " \
             "[{x: 0, y: 0, width: 100, height: 100}]}};\n" + js
        js += "\nglobal.get_pointer = () => [19, 23];\n"
        js += "const target = {get_frame_rect: () => ({x: 2, y: 3, width: 640, height: 480}), " \
              "get_buffer_rect: () => ({x: 2, y: 3, width: 640, height: 480})};\n"
        js += "validateTarget(target, 20, 20, 20, 20);\n"
        js += "for (const point of [[642, 20], [150, 150], [90, 20]]) { let rejected = false; " \
              "try { validateTarget(target, ...point, 20, 20); } catch { rejected = true; } " \
              "if (!rejected) throw new Error('invalid pointer target was accepted'); }\n"
        js += "process.stdout.write(JSON.stringify(describe({get_frame_rect: () => " \
              "({x: 2, y: 3, width: 640, height: 480}), get_buffer_rect: () => " \
              "({x: 2, y: 3, width: 640, height: 480})}, true)));\n"
        executed = subprocess.run(["node", "--input-type=module"], input=js,
                                  capture_output=True, text=True, check=False)
        self.assertEqual(executed.returncode, 0, executed.stderr)
        result = json.loads(executed.stdout)
        self.assertEqual([type(value) for value in result], [bool] + [int] * 10)
        actual_signature = "b" + "i" * (len(result) - 1)
        self.assertEqual(actual_signature, "biiiiiiiiii")
        for method in root.findall(".//method"):
            output_signature = "".join(argument.attrib["type"] for argument in method.findall("arg")
                                        if argument.attrib["direction"] == "out")
            expected_signature = "a(suiiii)" if method.attrib["name"] == "ListWindows" else actual_signature
            self.assertEqual(output_signature, expected_signature, method.attrib["name"])
        self.assertIn("ListWindows()", fixture)
        self.assertIn("global.get_window_actors().map(actor => actor.meta_window)", fixture)
        self.assertIn("window.get_title().slice(0, 180), window.get_pid()", fixture)
        for method_name in ("MovePointer", "ClickPrimary"):
            method = root.find(f".//method[@name='{method_name}']")
            input_signature = "".join(argument.attrib["type"] for argument in method.findall("arg")
                                       if argument.attrib["direction"] == "in")
            self.assertEqual(input_signature, "suiiii")
        self.assertIn("notify_absolute_motion(GLib.get_monotonic_time(), x + Math.trunc(width / 2)", fixture)
        self.assertIn("global.stage?.context", fixture)
        self.assertIn("context.get_backend()", fixture)
        self.assertIn("backend.get_default_seat()", fixture)
        self.assertIn("create_virtual_device(Clutter.InputDeviceType.POINTER_DEVICE)", fixture)
        self.assertIn("notify_button(GLib.get_monotonic_time(), 1, Clutter.ButtonState.PRESSED)", fixture)
        self.assertIn("Clutter.ButtonState.PRESSED", fixture)
        self.assertIn("Clutter.ButtonState.RELEASED", fixture)
        self.assertIn("GLib.timeout_add(GLib.PRIORITY_DEFAULT, 80", fixture)

    def test_input_fixture_disposes_pointer_on_disable_and_partial_enable_failure(self):
        fixture = (ROOT / "scripts/gnome-input-fixture/extension.js").read_text()
        js = re.sub(r"^import .*?;\n", "", fixture, flags=re.MULTILINE)
        js = """class Extension {}
const events = [];
const pointer = {
    notify_absolute_motion() {}, notify_button() {},
    run_dispose() { events.push('dispose'); },
};
const Clutter = {InputDeviceType: {POINTER_DEVICE: 0}, ButtonState: {PRESSED: 1, RELEASED: 0}};
const GLib = {get_monotonic_time: () => 1, source_remove() {}, timeout_add() { return 1; },
    PRIORITY_DEFAULT: 0, SOURCE_REMOVE: false};
const Gio = {
    BusType: {SESSION: 0}, BusNameOwnerFlags: {DO_NOT_QUEUE: 0},
    bus_get_sync() { if (global.failBus) throw new Error('bus failure'); return {}; },
    DBusExportedObject: {wrapJSObject() { return {export() {}, unexport() {}}; }},
    bus_own_name_on_connection() { return 1; }, bus_unown_name() {},
};
const Main = {layoutManager: {monitors: []}};
global.stage = {context: {get_backend() { return {get_default_seat() {
    return {create_virtual_device(type) {
        if (type !== Clutter.InputDeviceType.POINTER_DEVICE) throw new Error('wrong type');
        return pointer;
    }};
}}}}};
""" + js
        js += """
const normal = new CiInputFixture();
normal.enable();
normal.disable();
if (normal._pointer !== null || events.join(',') !== 'dispose')
    throw new Error('disable did not dispose and clear the pointer');
events.length = 0;
global.failBus = true;
const partial = new CiInputFixture();
let failed = false;
try { partial.enable(); } catch (error) { failed = error.message === 'bus failure'; }
if (!failed || partial._pointer !== null || events.join(',') !== 'dispose')
    throw new Error('partial enable failure did not dispose and clear the pointer');
process.stdout.write('ok');
"""
        executed = subprocess.run(["node", "--input-type=module"], input=js,
                                  capture_output=True, text=True, check=False)
        self.assertEqual(executed.returncode, 0, executed.stderr)
        self.assertEqual(executed.stdout, "ok")

    def test_shell_input_fixture_is_test_only_and_excluded_from_companion_archive(self):
        fixture = ROOT / "scripts/gnome-input-fixture"
        metadata = json.loads((fixture / "metadata.json").read_text())
        self.assertEqual(metadata["uuid"], "extstream-ci-input-fixture@example.org")
        self.assertNotEqual(metadata["uuid"], "extstream@vyachean.github.io")
        with zipfile.ZipFile(io.BytesIO(render_bundle(ROOT))) as archive:
            names = archive.namelist()
        self.assertNotIn("extension.js", [name for name in names if "input-fixture" in name])
        self.assertFalse(any("gnome-input-fixture" in name or metadata["uuid"] in name for name in names))
        tty = (ROOT / "scripts/test-gnome-tty.sh").read_text()
        packaged = (ROOT / "scripts/test-gnome-packaged.sh").read_text()
        self.assertIn('"$(dirname "$0")/gnome-input-fixture/extension.js"', tty)
        self.assertLess(packaged.index('upgrade_state_snapshot | cmp - "$work/post-D1-state.txt"'),
                        packaged.index('gnome-extensions enable "$input_fixture_uuid"'))
        self.assertLess(packaged.index('install -d -m 0755 "$input_fixture_dir"'),
                        packaged.index('start_shell\n'))
        self.assertIn('input_fixture_files_active=1', packaged)
        self.assertIn('input_fixture_activation_active=1', packaged)
        self.assertIn('gsettings set org.gnome.shell enabled-extensions "$enabled_before_input_fixture"', packaged)
        self.assertIn('gsettings set org.gnome.shell disabled-extensions "$disabled_before_input_fixture"', packaged)
        self.assertIn('shell-info-input-fixture.json', packaged)
        self.assertIn('gnome-extensions disable "$input_fixture_uuid"', packaged)
        self.assertIn('rm -rf -- "$input_fixture_dir"', packaged)
        self.assertIn('cleanup_input_fixture || status=1', packaged)
        self.assertGreaterEqual(packaged.count('cleanup_input_fixture'), 3)
        self.assertIn('fixture-list-change', packaged)
        self.assertIn('Test-only input fixture D-Bus name remained owned', packaged)

    def test_input_fixture_cleanup_lifecycle_preserves_prior_canonical_membership(self):
        packaged = (ROOT / "scripts/test-gnome-packaged.sh").read_text()
        match = re.search(r"^cleanup_input_fixture\(\) \{\n(.*?)^\}", packaged, re.M | re.S)
        self.assertIsNotNone(match)
        cleanup = "cleanup_input_fixture() {\n" + match.group(1) + "}\n"
        verify = ROOT / "scripts/gnome-packaged-verify.py"
        with tempfile.TemporaryDirectory() as temporary:
            fixture_dir = pathlib.Path(temporary) / "fixture"
            prefix = f'''set -u
verify={str(verify)!r}
input_fixture_uuid=extstream-ci-input-fixture@example.org
input_fixture_dir={str(fixture_dir)!r}
input_fixture_files_active=1
input_fixture_activation_active=0
enabled_before_input_fixture=""
disabled_before_input_fixture=""
enabled="[]"
disabled="['extstream@vyachean.github.io']"
gsettings() {{
  if [[ "$1 $2 $3" == "get org.gnome.shell enabled-extensions" ]]; then printf '%s\\n' "$enabled"
  elif [[ "$1 $2 $3" == "get org.gnome.shell disabled-extensions" ]]; then printf '%s\\n' "$disabled"
  elif [[ "$1 $2 $3" == "set org.gnome.shell enabled-extensions" ]]; then enabled="$4"
  elif [[ "$1 $2 $3" == "set org.gnome.shell disabled-extensions" ]]; then disabled="$4"
  else return 2; fi
}}
gnome-extensions() {{
  if [[ "$1" == enable ]]; then enabled="['extstream-ci-input-fixture@example.org']"; return "${{ACTIVATE_STATUS:-0}}"; fi
  enabled='[]'; disabled="['extstream@vyachean.github.io', 'extstream-ci-input-fixture@example.org']"
}}
gdbus() {{ return 1; }}
'''

            def run_case(case):
                script = prefix + cleanup + f'''case={case!r}
if [[ "$case" == early ]]; then
  cleanup_input_fixture
else
  enabled_before_input_fixture="[]"
  disabled_before_input_fixture="['extstream@vyachean.github.io']"
  input_fixture_activation_active=1
  if [[ "$case" == activation-failure ]]; then ACTIVATE_STATUS=1; fi
  gnome-extensions enable "$input_fixture_uuid" || [[ "$case" == activation-failure ]]
  cleanup_input_fixture
fi
test ! -e "$input_fixture_dir"
test "$enabled" = '[]'
test "$disabled" = "['extstream@vyachean.github.io']"
'''
                result = subprocess.run(["bash", "-c", script], text=True, capture_output=True,
                                        check=False, timeout=10)
                self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

            for case in ("early", "success", "activation-failure"):
                fixture_dir.mkdir(exist_ok=True)
                (fixture_dir / "extension.js").write_text("fixture")
                run_case(case)

    def test_driver_entrypoint_executes_gi_preflight_and_rejects_unknown_phase(self):
        calls = []
        with tempfile.TemporaryDirectory(prefix="extstream-gio-preflight-") as temporary:
            socket_path = pathlib.Path(temporary) / "bus"
            bus_socket = __import__("socket").socket(__import__("socket").AF_UNIX)
            bus_socket.bind(str(socket_path))
            address = f"unix:path={socket_path}"

            class Variant:
                def get_child_value(self, _index): return self
                def get_string(self): return "fixture-bus-id"
            class Connection:
                def close_sync(self, cancellable): calls.append(("close", cancellable))
                def get_unique_name(self): return ":1.42"
                def call_sync(self, *args): calls.append(("call", args)); return Variant()

            gio = types.SimpleNamespace(
                BusType=types.SimpleNamespace(SESSION="session"),
                DBusConnectionFlags=types.SimpleNamespace(AUTHENTICATION_CLIENT=1, MESSAGE_BUS_CONNECTION=2),
                DBusCallFlags=types.SimpleNamespace(NONE=0),
                DBusConnection=types.SimpleNamespace(new_for_address_sync=lambda *args: (
                    calls.append(("connect", args)) or Connection()
                )),
                dbus_address_get_for_bus_sync=lambda *args: calls.append(("address", args)) or address,
            )
            glib = types.SimpleNamespace(VariantType=types.SimpleNamespace(new=lambda value: value))
            gi_repository = types.ModuleType("gi.repository")
            gi_repository.Gio = gio
            gi_repository.GLib = glib
            gi = types.ModuleType("gi")
            gi.repository = gi_repository
            pyatspi = types.ModuleType("pyatspi")
            driver = ROOT / "scripts/test-gnome-production-link.py"
            with patch.dict(sys.modules, {"gi": gi, "gi.repository": gi_repository, "pyatspi": pyatspi}), \
                    patch.dict(os.environ, {"DBUS_SESSION_BUS_ADDRESS": address}):
                with patch.object(sys, "argv", [str(driver), "gi-preflight"]):
                    runpy.run_path(str(driver), run_name="__main__")
                self.assertEqual([entry[0] for entry in calls], ["address", "connect", "call", "close"])
                self.assertEqual(calls[0][1], ("session", None))
                self.assertEqual(calls[1][1], (address, 3, None, None))
                self.assertEqual(calls[3], ("close", None))
            bus_socket.close()

            with patch.dict(sys.modules, {"gi": gi, "gi.repository": gi_repository, "pyatspi": pyatspi}), \
                    patch.dict(os.environ, {"DBUS_SESSION_BUS_ADDRESS": address}), \
                    patch.object(sys, "argv", [str(driver), "unknown-phase"]):
                with self.assertRaises(SystemExit) as raised:
                    with patch("sys.stderr", new_callable=io.StringIO) as stderr:
                        runpy.run_path(str(driver), run_name="__main__")
            self.assertEqual(raised.exception.code, 1)
            self.assertIn("usage: test-gnome-production-link.py [gi-preflight|cancel|apply]", stderr.getvalue())

            with tempfile.TemporaryDirectory() as home:
                for args in ([], ["cancel"], ["apply"]):
                    with self.subTest(args=args), patch.dict(sys.modules, {"gi": gi, "gi.repository": gi_repository, "pyatspi": pyatspi}), \
                            patch.dict(os.environ, {"HOME": home, "DBUS_SESSION_BUS_ADDRESS": address}), \
                            patch.object(sys, "argv", [str(driver), *args]):
                        with self.assertRaises(SystemExit) as raised:
                            with patch("sys.stderr", new_callable=io.StringIO) as stderr:
                                runpy.run_path(str(driver), run_name="__main__")
                        self.assertEqual(raised.exception.code, 1)
                        self.assertIn("setup-created production desktop handler is missing", stderr.getvalue())

    def test_driver_shell_invocations_match_entrypoint_arguments(self):
        accepted = {"gi-preflight", "cancel", "apply"}
        shell_files = [ROOT / "scripts" / name for name in (
            "test-gnome-packaged.sh", "test-gnome-tty.sh", "test-fedora-guest.sh", "test-fedora-gnome.sh",
        )]
        invocations = []
        for path in shell_files:
            for line in path.read_text().splitlines():
                if "test-gnome-production-link.py" not in line or "python3 " not in line:
                    continue
                match = re.search(r"test-gnome-production-link\.py[\"']?\s+([^\s\"']+)", line)
                if match:
                    self.assertIn(match.group(1), accepted, f"unsupported driver argument in {path.name}: {line}")
                    invocations.append((path.name, match.group(1)))
        self.assertEqual(sorted(invocations), sorted([
            ("test-gnome-packaged.sh", "gi-preflight"),
            ("test-gnome-packaged.sh", "cancel"),
            ("test-gnome-packaged.sh", "apply"),
        ]))

    def test_fedora_seed_transports_current_install_page_and_bridge_without_prototype_tree(self):
        host = (ROOT / "scripts/test-fedora-gnome.sh").read_text()
        guest = (ROOT / "scripts/test-fedora-guest.sh").read_text()
        self.assertIn("install/index.html install/bridge.js install/repository-corpus.json", host)
        self.assertIn('"$seed/install/index.html" "$seed/install/bridge.js"', guest)
        self.assertIn('"$seed/install/repository-corpus.json"', guest)
        self.assertNotIn('cp -R prototype ', host)
        self.assertNotIn('"$seed/prototype/', guest)

    def test_production_link_driver_is_transported_guest_to_tty_to_pam_package_phase(self):
        host = (ROOT / "scripts/test-fedora-gnome.sh").read_text()
        guest = (ROOT / "scripts/test-fedora-guest.sh").read_text()
        tty = (ROOT / "scripts/test-gnome-tty.sh").read_text()
        packaged = (ROOT / "scripts/test-gnome-packaged.sh").read_text()
        self.assertIn("scripts/test-gnome-production-link.py", host)
        self.assertIn('"$seed/test-gnome-production-link.py" "$seed/test-gnome-browser-link.py"', guest)
        self.assertIn('install -m 0644 "$(dirname "$0")/test-gnome-production-link.py" /home/extstream-ci/', tty)
        self.assertIn('python3 "$HOME/test-gnome-production-link.py"', packaged)
        self.assertNotIn('python3 "$RUNNER_TEMP/scripts/test-gnome-production-link.py"', packaged)

    def test_browser_https_driver_is_transported_and_runs_after_user_choice_preservation(self):
        host = (ROOT / "scripts/test-fedora-gnome.sh").read_text()
        tty = (ROOT / "scripts/test-gnome-tty.sh").read_text()
        guest = (ROOT / "scripts/test-fedora-guest.sh").read_text()
        packaged = (ROOT / "scripts/test-gnome-packaged.sh").read_text()
        browser = (ROOT / "scripts/test-gnome-browser-link.py").read_text()
        for expected in (
            "scripts/test-gnome-browser-link.py",
            'install -m 0644 "$(dirname "$0")/test-gnome-browser-link.py" /home/extstream-ci/',
            'timeout --kill-after=2s 150s python3 "$HOME/test-gnome-browser-link.py"',
            '"openssl", "x509", "-req"', 'subjectAltName = IP:127.0.0.1',
            'certutil", "-A"', 'Extstream disposable HTTPS test CA',
            'observer.click_fixture_link(url, live_link, identity[0], desktop=desktop)',
            '"WebDriver:FindElement", {', '"using": "css selector", "value": "#open"',
            '"WebDriver:GetElementAttribute", {"id": element_id, "name": "href"}',
            '"WebDriver:GetElementText", {"id": element_id}',
            '"WebDriver:ElementClick", {"id": element_id}',
            'pointer_click_count=1 javascript_click=False',
            'action_count={len(action_names)}', 'focus_firefox_link(desktop, process, profile, identity, keyboard)',
            'driver.tap_virtual_key(keyboard, 28)', 'refusing Enter because exact link focus changed',
            'chooser_candidates(desktop)', 'portal_service_pids()',
            'role != pyatspi.ROLE_DIALOG', '"choose application"',
            'click_button(frame, {"Open Link", "Launch Application", "Open"}',
            'verify_native_review(desktop, uri,', 'wait_firefox_permission(desktop, browser_identity',
            'handler.unlink()', 'Browser fallback classified=',
            'wait_missing_handler_terminal(\n                    desktop, fallback, fallback_profile, fallback_identity, fallback_observer)',
        ):
            self.assertIn(expected, host + tty + guest + packaged + browser)
        self.assertIn("firefox nss-tools openssl", guest)
        self.assertIn('"$seed/install/index.html" "$seed/install/bridge.js"', guest)
        self.assertLess(packaged.index('cmp "$mimeapps" "$work/mimeapps-before-unsetup.list"',
                                       packaged.index('restored-setup')),
                        packaged.rindex('timeout --kill-after=2s 150s python3 "$HOME/test-gnome-browser-link.py"'))
        self.assertNotIn("--ignore-certificate-errors", browser)
        self.assertNotIn("security.enterprise_roots.enabled", browser)
        self.assertNotIn('"gio", "open"', browser)
        self.assertIn("def keep_handler_nondefault", browser)
        self.assertIn("activate_chooser_control(checkbox, frame, identity)", browser)

    def test_published_latest_predecessor_fixture_is_v143_and_refresh_registers_owned_handler(self):
        packaged = (ROOT / "scripts/test-gnome-packaged.sh").read_text()
        block = packaged[packaged.index("# Seed the published stable package independently"):
                         packaged.index("# Keep the dormant legacy migration proof separate")]
        self.assertIn("releases/download/v1.4.3", block)
        self.assertIn('release_archive="extstream-1.4.3-linux-$arch.tar.gz"', block)
        self.assertIn('info[0] == "Version: 1.4.3"', block)
        self.assertIn("extstream 1.4.3", block)
        self.assertIn('test ! -e "$XDG_DATA_HOME/applications/extstream-install-link.desktop"', block)
        self.assertIn("Recognized GNOME companion refreshed from verified local package.", block)
        self.assertIn('Exec=$stable_launcher open-install-link %u', block)
        self.assertIn('gio mime x-scheme-handler/extstream | tee "$HOME/v143-gio-mime.txt"', block)
        self.assertIn('assert_v143_gio_baseline "$HOME/v143-gio-mime-before-refresh.txt"', block)
        self.assertIn('assert_migrated_gio_discovery "$HOME/v143-gio-mime.txt"', block)
        self.assertIn('test ! -e "$XDG_DATA_HOME/applications/extstream-install-link.desktop"', block)
        self.assertIn("Automatic v1.4.3 migration replaced the existing user URI-handler choice", block)
        self.assertIn('cp -p -- "$mimeapps" "$work/pre-background-mimeapps.list"', block)
        self.assertIn('upgrade_source_settings_snapshot | cmp - "$work/pre-background-sources-settings.txt"', block)
        self.assertIn('background-check-boundary "$work/pre-background-user-data.txt"', block)
        self.assertIn('timer_state | cmp - "$work/pre-background-timer.txt"', block)
        self.assertIn('legacy_reseed_user_data_snapshot | cmp - "$work/$label-user-data-before.txt"', packaged)
        self.assertIn('Name=User owned URI target', packaged)
        self.assertLess(packaged.index('Name=User owned URI target'),
                        packaged.index('run_companion_lifecycle v143-setup'))

    def test_browser_fixture_certificate_has_loopback_ip_san_and_fresh_profile_imports_only_test_ca(self):
        path = ROOT / "scripts/test-gnome-browser-link.py"
        source = path.read_text()
        tree = ast.parse(source)
        functions = [node for node in tree.body if isinstance(node, ast.FunctionDef)
                     and node.name in {"run", "make_ca"}]
        namespace = {
            "pathlib": pathlib,
            "subprocess": subprocess,
            "run": None,
        }
        exec(compile(ast.Module(body=functions, type_ignores=[]), str(path), "exec"), namespace)
        with tempfile.TemporaryDirectory(prefix="extstream-browser-cert-test-") as temporary:
            ca_cert, server_key, server_cert = namespace["make_ca"](pathlib.Path(temporary))
            self.assertTrue(ca_cert.is_file())
            self.assertTrue(server_key.is_file())
            for extension, expected in (("subjectAltName", "IP Address:127.0.0.1"),
                                        ("extendedKeyUsage", "TLS Web Server Authentication"),
                                        ("basicConstraints", "CA:FALSE"),
                                        ("keyUsage", "Digital Signature, Key Encipherment"),
                                        ("subjectKeyIdentifier", "Subject Key Identifier"),
                                        ("authorityKeyIdentifier", "Authority Key Identifier")):
                decoded = subprocess.run(["openssl", "x509", "-in", str(server_cert), "-noout",
                                          "-ext", extension], check=True, capture_output=True, text=True)
                self.assertIn(expected, decoded.stdout)
                if extension in {"basicConstraints", "keyUsage"}:
                    self.assertIn("critical", decoded.stdout)
            for extension, expected in (("basicConstraints", "CA:TRUE, pathlen:0"),
                                        ("keyUsage", "Certificate Sign, CRL Sign"),
                                        ("subjectKeyIdentifier", "Subject Key Identifier")):
                ca_extensions = subprocess.run(["openssl", "x509", "-in", str(ca_cert), "-noout",
                                                "-ext", extension], check=True, capture_output=True, text=True)
                self.assertIn(expected, ca_extensions.stdout)
                if extension in {"basicConstraints", "keyUsage"}:
                    self.assertIn("critical", ca_extensions.stdout)
        profile_source = source[source.index("def firefox_profile("):source.index("def launch_firefox(")]
        self.assertIn('"certutil", "-N"', profile_source)
        self.assertIn('"certutil", "-A"', profile_source)
        self.assertIn('"-t", "C,,"', profile_source)
        self.assertIn('"certutil", "-L"', profile_source)
        self.assertNotIn("--ignore-certificate-errors", source)
        self.assertNotIn("acceptInsecureCerts", source)

    def test_browser_fallback_removes_and_restores_only_exact_owned_entry(self):
        source = (ROOT / "scripts/test-gnome-browser-link.py").read_text()
        main = source[source.index("def main():"):source.index("if __name__ == \"__main__\"")]
        self.assertIn('handler.unlink()', main)
        self.assertIn('handler.write_bytes(saved.read_bytes())', main)
        self.assertIn('handler.chmod(handler_mode)', main)
        self.assertIn('update-desktop-database", str(handler.parent)', main)
        self.assertIn("installation instructions</a>", (ROOT / "install/index.html").read_text())
        self.assertIn('commandLine.hidden = false', (ROOT / "install/index.html").read_text())
        self.assertIn("with its owned desktop entry absent", main)
        self.assertIn('process_matches(home / "extstream")', main)

    def test_browser_wait_and_process_control_helpers_execute_bounded_transient_paths(self):
        path = ROOT / "scripts/test-gnome-browser-link.py"
        tree = ast.parse(path.read_text())
        names = {"wait_for", "exact_link", "firefox_process_tree", "firefox_profile"}
        functions = [node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name in names]
        namespace = {"time": types.SimpleNamespace(monotonic=lambda: 0.0, sleep=lambda _delay: None),
                     "re": re, "pathlib": pathlib, "pyatspi": types.SimpleNamespace(ROLE_LINK=1),
                     "driver": types.SimpleNamespace(walk=lambda _frame: [], showing=lambda _node: True,
                         safe_role=lambda _node: 1, safe_name=lambda _node: "Open"),
                     "RuntimeError": RuntimeError}
        exec(compile(ast.Module(body=functions, type_ignores=[]), str(path), "exec"), namespace)
        calls = iter([None, "ready"])
        self.assertEqual(namespace["wait_for"](lambda: next(calls), "page link", .1), "ready")
        self.assertIsNone(namespace["exact_link"](object(), "Open"))
        class Node: pass
        namespace["driver"].walk = lambda _frame: [Node(), Node()]
        with self.assertRaisesRegex(RuntimeError, "ambiguous"):
            namespace["exact_link"](object(), "Open")

    def test_firefox_actionless_link_uses_fresh_focus_and_never_enters_without_exact_focus(self):
        path = ROOT / "scripts/test-gnome-browser-link.py"
        tree = ast.parse(path.read_text())
        functions = [node for node in tree.body if isinstance(node, ast.FunctionDef)
                     and node.name in {"exact_link", "link_is_focused", "focus_firefox_link",
                                       "activate_firefox_link"}]

        class StateSet:
            def __init__(self, values): self.values = set(values)
            def contains(self, value): return value in self.values
        class Actions:
            def __init__(self, names): self.names = names
            @property
            def nActions(self): return len(self.names)
            def getName(self, index): return self.names[index]
        class Node:
            def __init__(self, states, actions=()): self.states, self.actions = states, Actions(actions)
            def queryAction(self): return self.actions
            def queryComponent(self):
                def focus():
                    if behavior["grab"]:
                        self.states.add(5)
                        return True
                    raise RuntimeError("focus rejected")
                return types.SimpleNamespace(grabFocus=focus)
        class Frame: pass
        class Process:
            pid = 10
            extstream_firefox_executable = "/usr/bin/firefox"
        behavior = {"grab": False, "tab_focus": True, "focused": False}
        constants = types.SimpleNamespace(ROLE_LINK=7, STATE_SHOWING=1, STATE_VISIBLE=2,
                                          STATE_ENABLED=3, STATE_SENSITIVE=4, STATE_FOCUSED=5)
        calls = []
        frame = Frame()
        nodes = []
        def new_node():
            states = {1, 2, 3, 4}
            if behavior["focused"]:
                states.add(5)
            node = Node(states, [])  # Exact missing-action path from Firefox.
            nodes.append(node)
            return node
        fake_driver = types.SimpleNamespace(
            walk=lambda _frame: [new_node()], showing=lambda _node: True,
            safe_role=lambda _node: 7, safe_name=lambda _node: "Open in Extstream",
            safe_state=lambda node: StateSet(node.states), safe_read=lambda *_args: 12)
        namespace = {"pyatspi": constants, "driver": fake_driver,
                     "firefox_process_tree": lambda *_args: {12}, "RuntimeError": RuntimeError,
                     "wait_for": lambda predicate, _description, _seconds=15: (
                         predicate() or (_ for _ in ()).throw(RuntimeError("bounded wait expired"))),
                     "accessible_browser_frame": lambda *_args: frame,
                     "time": types.SimpleNamespace(sleep=lambda _delay: None)}
        fake_driver.require_window_focus = lambda identity: calls.append(("foreground", identity))
        fake_driver.create_virtual_keyboard = lambda: object()
        def tap(keyboard, keycode):
            calls.append(("key", keycode))
            if keycode == 15 and behavior["tab_focus"]:
                behavior["focused"] = True
        fake_driver.tap_virtual_key = tap
        fake_driver.send_virtual_key = lambda _keyboard, keycode, pressed: calls.append(("modifier", keycode, pressed))
        fake_driver.close_virtual_keyboard = lambda _keyboard: calls.append(("close",))
        exec(compile(ast.Module(body=functions, type_ignores=[]), str(path), "exec"), namespace)
        stale_proxy = new_node()
        namespace["activate_firefox_link"](object(), frame, stale_proxy, Process(), pathlib.Path("/profile"))
        self.assertEqual(sum(call == ("key", 28) for call in calls), 1)
        self.assertGreater(len(nodes), 4, "every focus check should reacquire an AT-SPI link proxy")
        self.assertTrue(any(call == ("key", 15) for call in calls), "missing Action must reach keyboard path")

        calls.clear()
        behavior["tab_focus"] = False
        behavior["focused"] = False
        nodes.clear()
        with self.assertRaisesRegex(RuntimeError, "could not resolve the exact focused link"):
            namespace["activate_firefox_link"](object(), frame, new_node(), Process(), pathlib.Path("/profile"))
        self.assertNotIn(("key", 28), calls, "Enter must never be sent without exact fresh focus")

    def test_browser_launch_and_link_readiness_have_distinct_executable_failure_stages(self):
        path = ROOT / "scripts/test-gnome-browser-link.py"
        tree = ast.parse(path.read_text())
        names = {"wait_for", "wait_for_browser_launch", "wait_for_open_link", "accessible_browser_frame", "exact_link"}
        functions = [node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name in names]
        class Process:
            def __init__(self, status=None): self.status = status
            def poll(self): return self.status
        frame = object()
        fake_driver = types.SimpleNamespace(walk=lambda _frame: [], showing=lambda _node: True,
                                            safe_role=lambda _node: 1, safe_name=lambda _node: "Open",
                                            safe_read=lambda *_args: 12)
        namespace = {"time": types.SimpleNamespace(monotonic=lambda: 0.0, sleep=lambda _delay: None),
                     "re": re, "pathlib": pathlib, "pyatspi": types.SimpleNamespace(ROLE_LINK=1),
                     "driver": fake_driver, "firefox_process_tree": lambda *_args: {12},
                     "RuntimeError": RuntimeError}
        exec(compile(ast.Module(body=functions, type_ignores=[]), str(path), "exec"), namespace)
        process = Process(status=9)
        with self.assertRaisesRegex(RuntimeError, "native launch with status 9"):
            namespace["wait_for_browser_launch"](object(), process, pathlib.Path("/profile"), 1)
        process.status = None
        with self.assertRaisesRegex(RuntimeError, "document/JS readiness with status 9"):
            process.status = 9
            namespace["wait_for_open_link"](object(), process, pathlib.Path("/profile"), 1)

    def test_browser_https_fixture_checks_exact_served_bytes_mime_and_logs_only_fixture_paths(self):
        path = ROOT / "scripts/test-gnome-browser-link.py"
        source = path.read_text()
        tree = ast.parse(source)
        names = {"run", "make_ca", "start_server", "canonical_fixture_origin", "verify_fixture_https"}
        functions = [node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name in names]
        handler = next(node for node in tree.body if isinstance(node, ast.ClassDef) and node.name == "QuietHandler")
        namespace = {"pathlib": pathlib, "subprocess": subprocess, "ssl": __import__("ssl"),
                     "mimetypes": __import__("mimetypes"),
                     "urllib": types.SimpleNamespace(request=__import__("urllib.request", fromlist=["urlopen"]),
                                                      parse=__import__("urllib.parse", fromlist=["urlparse"])),
                     "socket": __import__("socket"),
                     "threading": __import__("threading"), "ThreadingHTTPServer": __import__("http.server").server.ThreadingHTTPServer,
                     "SimpleHTTPRequestHandler": __import__("http.server").server.SimpleHTTPRequestHandler,
                     "re": re, "run": None, "RuntimeError": RuntimeError}
        exec(compile(ast.Module(body=[handler] + functions, type_ignores=[]), str(path), "exec"), namespace)
        with tempfile.TemporaryDirectory(prefix="extstream-browser-https-stage-") as temporary:
            root = pathlib.Path(temporary)
            (root / "index.html").write_bytes(b"<!doctype html><script src=bridge.js></script>")
            (root / "bridge.js").write_bytes(b"document.title='ready';")
            ca, key, cert = namespace["make_ca"](root)
            server, url = namespace["start_server"](root, key, cert)
            try:
                expected = {name: (root / name).read_bytes() for name in ("index.html", "bridge.js")}
                observed = namespace["verify_fixture_https"](url, ca, root, expected)
                self.assertEqual(observed["index.html"], (200, "text/html", len((root / "index.html").read_bytes())))
                self.assertEqual(observed["bridge.js"][0:2], (200, "text/javascript"))
                origin = namespace["canonical_fixture_origin"](url)
                parts = __import__("urllib.parse", fromlist=["urlsplit"]).urlsplit(url)
                self.assertEqual(origin, f"{parts.scheme}://{parts.netloc}")
                self.assertEqual(origin, f"https://127.0.0.1:{server.server_port}")
                for bad_url in (url.replace("127.0.0.1", "127.0.0.2"),
                                url.replace("https://", "http://", 1)):
                    with self.assertRaisesRegex(RuntimeError, "invalid HTTPS fixture URL"):
                        namespace["canonical_fixture_origin"](bad_url)
                self.assertTrue(namespace["QuietHandler"].requests)
                self.assertTrue(all(line.split(" ", 1)[0] in ("/index.html", "/bridge.js")
                                    for line in namespace["QuietHandler"].requests))
                self.assertIn("VERIFY_X509_STRICT", source)
                (root / "bridge.js").write_bytes(b"changed")
                with self.assertRaisesRegex(RuntimeError, "HTTPS fixture mismatch for bridge.js"):
                    namespace["verify_fixture_https"](url, ca, root, expected)
            finally:
                server.shutdown()
                server.server_close()

    def test_browser_profile_parent_creation_and_pam_transport_execute(self):
        path = ROOT / "scripts/test-gnome-browser-link.py"
        tree = ast.parse(path.read_text())
        function = next(node for node in tree.body if isinstance(node, ast.FunctionDef)
                        and node.name == "firefox_profile")
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary) / "missing-parent" / "fallback-profile"
            commands = []
            def fake_run(args, **_kwargs):
                commands.append(args)
                return types.SimpleNamespace(stdout="Extstream disposable HTTPS test CA")
            namespace = {"pathlib": pathlib, "run": fake_run, "os": os, "ROOT": pathlib.Path(temporary)}
            exec(compile(ast.Module(body=[function], type_ignores=[]), str(path), "exec"), namespace)
            result = namespace["firefox_profile"](root, pathlib.Path(temporary) / "ca.pem")
            self.assertTrue(result.is_dir())
            self.assertTrue((result / "user.js").is_file())
            self.assertEqual(len(commands), 3)

        tty = (ROOT / "scripts/test-gnome-tty.sh").read_text()
        staging = re.search(r"^install -d -o extstream-ci -g extstream-ci -m 0755 /home/extstream-ci/install\ninstall -o extstream-ci -g extstream-ci -m 0644 .*? /home/extstream-ci/install/", tty, re.MULTILINE | re.DOTALL)
        self.assertIsNotNone(staging)
        with tempfile.TemporaryDirectory() as temporary:
            seed = pathlib.Path(temporary) / "seed"
            (seed / "install").mkdir(parents=True)
            for name in ("index.html", "bridge.js"):
                shutil.copyfile(ROOT / "install" / name, seed / "install" / name)
            target = pathlib.Path(temporary) / "home/install"
            rewritten = staging.group(0).replace("/home/extstream-ci/install", str(target))
            rewritten = rewritten.replace("-o extstream-ci -g extstream-ci ", "")
            script = "set -eu\n" + rewritten
            result = subprocess.run(["bash", "-c", script, str(seed / "test-gnome-tty.sh")], cwd=temporary, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(sorted(item.name for item in target.iterdir()), ["bridge.js", "index.html"])
            for name in ("bridge.js", "index.html"):
                self.assertEqual((target / name).read_bytes(), (ROOT / "install" / name).read_bytes())

    def test_external_chooser_executes_two_step_application_selection_and_confirmation(self):
        path = ROOT / "scripts/test-gnome-browser-link.py"
        tree = ast.parse(path.read_text())
        names = {"complete_external_chooser", "click_button", "activate_chooser_control",
                 "chooser_control_state", "wait_chooser_change", "wait_final_chooser_transition", "actionable",
                 "canonical_fixture_origin"}
        functions = [node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name in names]
        class Node:
            def __init__(self, name, role=2):
                self.name, self.role = name, role
                self.selected = False
        class Frame:
            def __init__(self, nodes): self.nodes = nodes
        first = Frame([Node("Choose Application")])
        second = Frame([Node("Extstream", 1), Node("Open", 2)])
        frames = iter([first, first, second, second, second])
        activated = []
        def activate(node, _frame, identity):
            node.selected = True
            activated.append((node.name, identity))
        class StateSet:
            def __init__(self, selected): self.selected = selected
            def contains(self, state): return state == 8 and self.selected
        fake_driver = types.SimpleNamespace(
            walk=lambda frame: frame.nodes, showing=lambda _node: True,
            safe_name=lambda node: getattr(node, "name", "Chooser"), safe_role=lambda node: getattr(node, "role", 0),
            safe_read=lambda _node, _method: 44,
            safe_state=lambda node: StateSet(node.selected),
            activate_compositor_control=activate,
            require_window_focus=lambda _identity: {"focused": True},
            global_control_extents=lambda _frame, _node, _info: (1, 1, 10, 10),
            diagnostics=lambda _frame: "fake tree",
        )
        namespace = {"wait_dialog": lambda _desktop, _expected, _seconds=15: next(frames), "wait_for": lambda predicate, _description, _seconds=15: predicate(), "portal_status": lambda: "bounded portal fixture", "driver": fake_driver,
                     "firefox_process_tree": lambda *_args: {44}, "portal_service_pids": lambda: {55},
                     "chooser_candidates": lambda _desktop: [],
                     "urllib": types.SimpleNamespace(parse=__import__("urllib.parse", fromlist=["urlparse"])),
                     "re": re,
                     "pyatspi": types.SimpleNamespace(ROLE_PUSH_BUTTON=2, ROLE_LIST_ITEM=1,
                                                     ROLE_RADIO_BUTTON=3, STATE_SELECTED=8),
                     "keep_handler_nondefault": lambda *_args: None,
                     "RuntimeError": RuntimeError}
        exec(compile(ast.Module(body=functions, type_ignores=[]), str(path), "exec"), namespace)
        action_node = Node("Open")
        action_calls = []
        action_node.queryAction = lambda: types.SimpleNamespace(
            nActions=1, getName=lambda _index: "click",
            doAction=lambda index: action_calls.append(index) or True)
        namespace["activate_chooser_control"](action_node, first, ("Chooser", 44))
        self.assertEqual(action_calls, [0])
        self.assertEqual(namespace["wait_final_chooser_transition"](object(), first, ("before", ())),
                         (None, "chooser closed"))
        process = types.SimpleNamespace(pid=10, extstream_firefox_executable="/usr/bin/firefox")
        fixture_url = "https://127.0.0.1:45678/index.html?repo=Vyachean/gnome-extension-market-quotes"
        expected_origin = namespace["canonical_fixture_origin"](fixture_url)
        namespace["complete_external_chooser"](object(), process, pathlib.Path("/profile"),
                                                ("Firefox", 44), expected_origin, object())
        self.assertEqual([name for name, _identity in activated], ["Choose Application", "Extstream", "Open"])

        permission_title = "chrome://mozapps/content/handling/permissionDialog.xhtml"
        permission = Frame([Node("Open Link", 2)])
        permission.name = permission_title
        permission_button = permission.nodes[0]
        permission_button.enabled = False
        consent_calls = []
        namespace["wait_dialog"] = lambda *_args, **_kwargs: permission
        namespace["chooser_candidates"] = lambda _desktop: []
        namespace["wait_firefox_permission"] = lambda *_args, **_kwargs: (
            setattr(permission_button, "enabled", True) or (permission, permission_button, False))
        namespace["chooser_control_state"] = lambda _frame: ("Open Link", permission_button.enabled)
        namespace["activate_chooser_control"] = lambda node, *_args: (
            consent_calls.append(node.name) if node.enabled else
            (_ for _ in ()).throw(AssertionError("consent before enabled transition")))
        namespace["driver"].activate_compositor_control = lambda node, *_args: consent_calls.append(node.name)
        namespace["wait_final_chooser_transition"] = lambda *_args: (None, "chooser closed")
        namespace["wait_for"] = lambda *_args: (_ for _ in ()).throw(RuntimeError("chooser closed"))
        namespace["complete_external_chooser"](object(), process, pathlib.Path("/profile"),
                                                ("Firefox", 44), expected_origin, object())
        self.assertEqual(consent_calls, ["Open Link"],
                         "the actual permission consent path acts once after Open Link becomes enabled")

        unchanged = Frame([Node("Extstream", 1)])
        clicks = []
        namespace["activate_chooser_control"] = lambda node, *_args: clicks.append(node.name)
        namespace["wait_dialog"] = lambda _desktop, _expected, _seconds=15: unchanged
        namespace["wait_for"] = lambda predicate, _description, _seconds=15: (
            predicate() or (_ for _ in ()).throw(RuntimeError("state unchanged")))
        namespace["driver"].activate_compositor_control = lambda node, _frame, _identity: clicks.append(node.name)
        namespace["driver"].diagnostics = lambda _frame: "bounded native chooser"
        with self.assertRaisesRegex(RuntimeError, "no observable dialog/control change"):
            namespace["complete_external_chooser"](object(), process, pathlib.Path("/profile"),
                                                    ("Firefox", 44), expected_origin, object())
        self.assertEqual(clicks, ["Extstream"], "an unchanged chooser row must not be clicked repeatedly")

    def test_firefox_permission_uses_authoritative_browser_chrome_state_and_fails_closed(self):
        browser = (ROOT / "scripts/test-gnome-browser-link.py").read_text()
        self.assertIn("class BrowserChromeObserver", browser)
        self.assertIn("127.0.0.1", browser)
        self.assertIn("security.dialog_enable_delay", browser)
        self.assertIn("activeIsBrowser", browser)
        self.assertIn("documentHasFocus", browser)
        self.assertIn("normal_enable_delay_ms", browser)
        self.assertIn("activate_compositor_control(button, frame, browser_identity)", browser)
        self.assertIn('env["MOZ_REMOTE_ALLOW_SYSTEM_ACCESS"] = "1"', browser)
        self.assertIn('env.pop("MOZ_REMOTE_ALLOW_SYSTEM_ACCESS", None)', browser)
        self.assertIn("launch_firefox(profile, url, marionette=True)", browser)
        self.assertIn("observer.navigate_fixture(url)", browser)
        self.assertIn("const selectedBrowser = browserWindow.gBrowser.selectedBrowser", browser)
        self.assertIn("const box = selectedBrowser.tabDialogBox", browser)
        self.assertIn("const manager = box?.getTabDialogManager?.()", browser)
        self.assertIn("Array.isArray(manager?._dialogs)", browser)
        self.assertIn("for (const subDialog of manager._dialogs)", browser)
        self.assertNotIn("getTabDialogBox(", browser)
        self.assertNotIn("box?._dialogs", browser)
        self.assertIn('"unhandledPromptBehavior": "ignore"', browser)
        self.assertIn('document.querySelector("#description")', browser)
        self.assertIn('document.querySelector("input#remember[type=checkbox]")', browser)
        self.assertIn('dialog?.getButton("accept")', browser)
        self.assertIn('dialog?.getAttribute("buttondisabledaccept")', browser)
        self.assertIn('"newSandbox": True', browser)
        self.assertIn('args?.browsingContext?.topChromeWindow', browser)
        self.assertNotIn("activeWindow.blur()", browser)
        self.assertNotIn("blur_active_window", browser)
        self.assertIn("no verified other-window transition was available", browser)
        self.assertIn("def close(self):", browser)
        self.assertIn("observer.close()", browser)
        self.assertNotIn('user_pref("security.dialog_enable_delay"', browser)

    def test_firefox_launch_modes_isolate_marionette_and_navigation_is_fixture_bounded(self):
        path = ROOT / "scripts/test-gnome-browser-link.py"
        tree = ast.parse(path.read_text())
        launch = next(node for node in tree.body if isinstance(node, ast.FunctionDef)
                      and node.name == "launch_firefox")
        origin = next(node for node in tree.body if isinstance(node, ast.FunctionDef)
                      and node.name == "canonical_fixture_origin")
        observer = next(node for node in tree.body if isinstance(node, ast.ClassDef)
                        and node.name == "BrowserChromeObserver")
        launch_calls = [node for node in ast.walk(tree) if isinstance(node, ast.Call)
                        and isinstance(node.func, ast.Name) and node.func.id == "launch_firefox"]
        self.assertEqual(len(launch_calls), 3)
        self.assertEqual(sum(any(keyword.arg == "marionette" and isinstance(keyword.value, ast.Constant)
                                 and keyword.value.value is True for keyword in call.keywords)
                             for call in launch_calls), 2,
                         "only affirmative and missing-handler observer journeys may enable Marionette")
        plain_calls = [call for call in launch_calls
                       if not any(keyword.arg == "marionette" for keyword in call.keywords)]
        self.assertEqual(len(plain_calls), 1,
                         "ordinary page readiness must retain plain Firefox launch")
        popen_calls, popen_kwargs, socket_calls = [], [], []
        class Executable:
            def is_file(self): return True
        class FakeSocket:
            def bind(self, address): socket_calls.append(address)
            def close(self): pass
        class Process:
            pass
        def popen(command, **kwargs):
            popen_calls.append(command)
            popen_kwargs.append(kwargs)
            return Process()
        with tempfile.TemporaryDirectory(prefix="extstream-launch-mode-") as temporary:
            profile = pathlib.Path(temporary) / "profile"
            profile.mkdir()
            namespace = {"pathlib": types.SimpleNamespace(Path=lambda value: Executable()
                                                            if str(value) == "/usr/bin/firefox"
                                                            else pathlib.Path(value)),
                         "os": types.SimpleNamespace(path=types.SimpleNamespace(realpath=os.path.realpath),
                                                     environ={"MOZ_REMOTE_ALLOW_SYSTEM_ACCESS": "inherited"},
                                                     access=lambda *_args: True, X_OK=os.X_OK),
                         "subprocess": types.SimpleNamespace(Popen=popen, DEVNULL=-3),
                         "socket": types.SimpleNamespace(socket=lambda *_args: FakeSocket(), AF_INET=2,
                                                          SOCK_STREAM=1), "RuntimeError": RuntimeError}
            exec(compile(ast.Module(body=[launch], type_ignores=[]), str(path), "exec"), namespace)
            plain = namespace["launch_firefox"](profile, "https://127.0.0.1:45678/index.html?repo=Vyachean/gnome-extension-market-quotes")
            self.assertNotIn("--marionette", popen_calls[-1])
            self.assertNotIn("--remote-allow-system-access", popen_calls[-1])
            self.assertNotIn("MOZ_REMOTE_ALLOW_SYSTEM_ACCESS", popen_kwargs[-1]["env"],
                             "ordinary Firefox must not inherit system access")
            self.assertEqual(socket_calls, [], "ordinary page readiness must not reserve the Marionette port")
            controlled = namespace["launch_firefox"](profile, "https://127.0.0.1:45678/index.html?repo=Vyachean/gnome-extension-market-quotes",
                                                      marionette=True)
            self.assertIn("--marionette", popen_calls[-1])
            self.assertNotIn("--remote-allow-system-access", popen_calls[-1])
            self.assertEqual(popen_kwargs[-1]["env"].get("MOZ_REMOTE_ALLOW_SYSTEM_ACCESS"), "1",
                             "only the affirmative disposable observer gets system access")
            self.assertEqual(namespace["os"].environ["MOZ_REMOTE_ALLOW_SYSTEM_ACCESS"], "inherited",
                             "launch scoping must not modify the driver or production environment")
            self.assertEqual(socket_calls, [("127.0.0.1", 2828)])
            fallback = namespace["launch_firefox"](profile, "https://127.0.0.1:45678/index.html?repo=Vyachean/gnome-extension-market-quotes",
                                                    marionette=True)
            self.assertIn("--marionette", popen_calls[-1])
            self.assertEqual(popen_kwargs[-1]["env"].get("MOZ_REMOTE_ALLOW_SYSTEM_ACCESS"), "1",
                             "fallback observer must use the same isolated test-only mode")
            self.assertEqual(socket_calls, [("127.0.0.1", 2828), ("127.0.0.1", 2828)])
            for process in (plain, controlled, fallback):
                process.extstream_stdout_file.close()
                process.extstream_stderr_file.close()

        namespace = {"os": os, "json": json, "time": time, "socket": __import__("socket"),
                     "urllib": urllib,
                     "RuntimeError": RuntimeError, "firefox_process_tree": lambda *_args: {1},
                     "canonical_fixture_origin": None}
        exec(compile(ast.Module(body=[origin, observer], type_ignores=[]), str(path), "exec"), namespace)
        requests = []
        instance = namespace["BrowserChromeObserver"].__new__(namespace["BrowserChromeObserver"])
        instance._request = lambda name, params: (
            requests.append((name, params)) or
            ({"value": fixture} if name == "WebDriver:ExecuteScript" else {}))
        fixture = "https://127.0.0.1:45678/index.html?repo=Vyachean/gnome-extension-market-quotes"
        instance.navigate_fixture(fixture)
        self.assertEqual([name for name, _ in requests], [
            "Marionette:SetContext", "WebDriver:Navigate", "WebDriver:ExecuteScript", "Marionette:SetContext"])
        self.assertEqual(requests[1][1], {"url": fixture})
        self.assertEqual(requests[0][1], {"value": "content"})
        self.assertEqual(requests[-1][1], {"value": "chrome"})
        requests.clear()
        for bad in ("http://127.0.0.1:45678/index.html?repo=Vyachean/gnome-extension-market-quotes",
                    "https://127.0.0.2:45678/index.html?repo=Vyachean/gnome-extension-market-quotes",
                    "https://127.0.0.1:45678/extstream://install"):
            with self.subTest(url=bad), self.assertRaisesRegex(RuntimeError, "refusing non-fixture"):
                instance.navigate_fixture(bad)
        self.assertEqual(requests, [], "invalid destinations must be rejected before any WebDriver command")

    def test_permission_controller_compares_gecko_with_fresh_atspi_and_returns_stale_state(self):
        path = ROOT / "scripts/test-gnome-browser-link.py"
        tree = ast.parse(path.read_text())
        names = {"wait_firefox_permission", "actionable", "state_names", "permission_focus_chain"}
        functions = [node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name in names]
        constants = types.SimpleNamespace(ROLE_DIALOG=1, ROLE_LABEL=2, ROLE_TEXT=3,
                                          ROLE_PUSH_BUTTON=4, ROLE_CHECK_BOX=5,
                                          STATE_ENABLED=10, STATE_SENSITIVE=11, STATE_CHECKED=12,
                                          STATE_SHOWING=13, STATE_VISIBLE=14, STATE_FOCUSED=15)
        origin = "https://127.0.0.1:45678"
        title = "chrome://mozapps/content/handling/permissionDialog.xhtml"
        prompt = "Allow this site to open the extstream link with Extstream?"
        checkbox_name = f"Always allow {origin} to open extstream links"

        class StateSet:
            def __init__(self, values): self.values = set(values)
            def contains(self, flag): return flag in self.values

        class Node:
            def __init__(self, role, name, states): self.role, self.name, self.states = role, name, states

        button = Node(constants.ROLE_PUSH_BUTTON, "Open Link",
                      {constants.STATE_SHOWING, constants.STATE_VISIBLE})
        cancel = Node(constants.ROLE_PUSH_BUTTON, "Cancel",
                      {constants.STATE_SHOWING, constants.STATE_VISIBLE})
        remember = Node(constants.ROLE_CHECK_BOX, checkbox_name,
                        {constants.STATE_SHOWING, constants.STATE_VISIBLE})
        nodes = [Node(constants.ROLE_LABEL, prompt, {constants.STATE_SHOWING}), remember, cancel, button]
        frame = Node(constants.ROLE_DIALOG, title, {constants.STATE_SHOWING})
        fake_driver = types.SimpleNamespace(
            safe_read=lambda _node, method: 44 if method == "get_process_id" else None,
            safe_name=lambda node: node.name,
            walk=lambda _frame: nodes,
            showing=lambda _node: True,
            safe_role=lambda node: node.role,
            safe_state=lambda node: StateSet(node.states),
            diagnostics=lambda _frame: "fake permission tree",
            require_window_focus=lambda _identity: {"focused": True},
            compositor_window_call=lambda _method, *_identity: {"focused": True},
        )

        class Observer:
            def __init__(self, **overrides): self.overrides = overrides
            def observe(self, *_args):
                value = {"uri": title, "prompt": prompt, "rememberLabel": checkbox_name,
                         "rememberChecked": False, "buttonLabel": "Open Link", "buttonDisabled": False,
                         "matchCount": 1, "browserWindowIsExpected": True,
                         "delayMs": 1000, "activeWindowTitle": "Firefox", "activeIsBrowser": True,
                         "documentHasFocus": True, "focusedId": "open", "focusedLabel": "Open Link"}
                value.update(self.overrides)
                return value

        namespace = {"driver": fake_driver, "pyatspi": constants,
                     "chooser_candidates": lambda _desktop: [frame],
                     "firefox_process_tree": lambda *_args: {44},
                     "wait_for": lambda predicate, _description, _seconds: predicate(),
                     "browser_inventory": lambda _desktop: "permission fixture",
                     "time": __import__("time"), "RuntimeError": RuntimeError}
        exec(compile(ast.Module(body=functions, type_ignores=[]), str(path), "exec"), namespace)
        process = types.SimpleNamespace(pid=10, extstream_firefox_executable="/usr/bin/firefox")
        result = namespace["wait_firefox_permission"](
            object(), ("Firefox", 44), process, pathlib.Path("/profile"), origin,
            (title, 44), Observer(), seconds=2)
        self.assertIs(result[1], button)
        self.assertFalse(result[2], "AT-SPI stale sensitivity must be reported separately from Gecko state")
        self.assertEqual(result[1].name, "Open Link")
        with self.assertRaisesRegex(RuntimeError, "identity/focus observation mismatch"):
            namespace["wait_firefox_permission"](
                object(), ("Firefox", 44), process, pathlib.Path("/profile"), origin,
                (title, 44), Observer(buttonLabel="Other"), seconds=1)
        for overrides in ({"prompt": "Other prompt"},
                          {"rememberLabel": "Always allow https://attacker.invalid to open extstream links"},
                          {"rememberChecked": True}, {"delayMs": 6000}):
            with self.subTest(overrides=overrides), self.assertRaisesRegex(
                    RuntimeError, "identity/focus observation mismatch"):
                namespace["wait_firefox_permission"](
                    object(), ("Firefox", 44), process, pathlib.Path("/profile"), origin,
                    (title, 44), Observer(**overrides), seconds=1)
        with self.assertRaisesRegex(RuntimeError, "dialog disappeared before focus setup"):
            namespace["wait_firefox_permission"](
                object(), ("Firefox", 44), process, pathlib.Path("/profile"), origin,
                (title, 45), Observer(), seconds=1)
        nodes.append(Node(constants.ROLE_PUSH_BUTTON, "Open Link",
                          {constants.STATE_SHOWING, constants.STATE_VISIBLE}))
        with self.assertRaisesRegex(RuntimeError, "permission dialog was not available for focus setup") as duplicate:
            namespace["wait_firefox_permission"](
                object(), ("Firefox", 44), process, pathlib.Path("/profile"), origin,
                (title, 44), Observer(), seconds=1)
        self.assertIn("control counts mismatch", str(duplicate.exception.__cause__))
        nodes.pop()

        disabled = Observer(buttonDisabled=True)
        with self.assertRaisesRegex(RuntimeError, "stayed disabled after the normal delay"):
            namespace["wait_firefox_permission"](
                object(), ("Firefox", 44), process, pathlib.Path("/profile"), origin,
                (title, 44), disabled, seconds=0.01)

    def test_loopback_marionette_client_uses_bounded_sequential_protocol_frames(self):
        path = ROOT / "scripts/test-gnome-browser-link.py"
        tree = ast.parse(path.read_text())
        observer_class = next(node for node in tree.body if isinstance(node, ast.ClassDef)
                              and node.name == "BrowserChromeObserver")
        namespace = {"socket": __import__("socket"), "json": json,
                     "time": time, "RuntimeError": RuntimeError}
        exec(compile(ast.Module(body=[observer_class], type_ignores=[]), str(path), "exec"), namespace)
        observer = namespace["BrowserChromeObserver"].__new__(namespace["BrowserChromeObserver"])
        observer.sequence = 0
        sock = __import__("socket")
        client, server = sock.socketpair()
        client.settimeout(2)
        server.settimeout(2)
        observer.connection = client

        def encode_packet(value):
            payload = json.dumps(value, separators=(",", ":"), ensure_ascii=False).encode("utf-8")
            return str(len(payload)).encode("ascii") + b":" + payload

        greeting = {"applicationType": "gecko", "marionetteProtocol": 3}
        response = [1, 1, None, {"value": {"disabled": False}}]
        server_errors = []
        def serve():
            try:
                greeting_packet = encode_packet(greeting)
                for part in (greeting_packet[:2], greeting_packet[2:7], greeting_packet[7:]):
                    server.sendall(part)
                received = bytearray()
                while b":" not in received:
                    received.extend(server.recv(1))
                size_text, payload = bytes(received).split(b":", 1)
                size = int(size_text)
                while len(payload) < size:
                    payload += server.recv(size - len(payload))
                self.assertEqual(json.loads(payload),
                                 [0, 1, "WebDriver:ExecuteScript", {"script": "return 1;"}])
                reply = encode_packet(response)
                for part in (reply[:1], reply[1:4], reply[4:]):
                    server.sendall(part)
            except Exception as error:
                server_errors.append(error)

        import threading
        worker = threading.Thread(target=serve)
        worker.start()
        self.assertEqual(observer._read_packet(), greeting)
        self.assertEqual(observer._request("WebDriver:ExecuteScript", {"script": "return 1;"}),
                         {"value": {"disabled": False}})
        worker.join(timeout=2)
        self.assertFalse(worker.is_alive(), "fragmented socket peer did not finish")
        self.assertEqual(server_errors, [])
        observer.connection.close()
        server.close()

        class OversizedPacket:
            def recv(self, count):
                data, self.data = self.data[:count], self.data[count:]
                return data
            def __init__(self): self.data = b"65537:"
        observer.connection = OversizedPacket()
        with self.assertRaisesRegex(RuntimeError, "packet size is outside bounds"):
            observer._read_packet()

    def test_marionette_new_session_uses_raw_capabilities_and_binds_returned_identity(self):
        path = ROOT / "scripts/test-gnome-browser-link.py"
        tree = ast.parse(path.read_text())
        observer_class = next(node for node in tree.body if isinstance(node, ast.ClassDef)
                              and node.name == "BrowserChromeObserver")
        namespace = {"os": os, "RuntimeError": RuntimeError,
                     "firefox_process_tree": lambda _pid, _exe, _profile: {42, 43}}
        exec(compile(ast.Module(body=[observer_class], type_ignores=[]), str(path), "exec"), namespace)
        observer = namespace["BrowserChromeObserver"].__new__(namespace["BrowserChromeObserver"])
        process = types.SimpleNamespace(pid=42, extstream_firefox_executable="/usr/bin/firefox",
                                        extstream_firefox_profile="/tmp/firefox-disposable")
        requests = []
        observer._request = lambda name, params: (
            requests.append((name, params)) or
            {"sessionId": "session-1", "capabilities": {
                "moz:processID": 43, "moz:profile": "/tmp/firefox-disposable",
                "unhandledPromptBehavior": "ignore"}})
        observer._start_session(process)
        self.assertEqual(requests, [("WebDriver:NewSession", {
            "unhandledPromptBehavior": "ignore"})])
        self.assertEqual(observer.session_id, "session-1")
        self.assertEqual(observer.capabilities["moz:processID"], 43)
        self.assertEqual(observer.capabilities["moz:profile"], "/tmp/firefox-disposable")

        for bad_result, message in (
                ({"sessionId": "", "capabilities": {}}, "invalid session"),
                ({"sessionId": "session-1"}, "omitted returned capabilities"),
                ({"sessionId": "session-1", "capabilities": {"moz:processID": 99}},
                 "outside the disposable Firefox process tree"),
                ({"sessionId": "session-1", "capabilities": {"moz:profile": "/tmp/other"}},
                 "does not match the disposable Firefox profile")):
            observer._request = lambda _name, _params, value=bad_result: value
            with self.subTest(result=bad_result), self.assertRaisesRegex(RuntimeError, message):
                observer._start_session(process)

    def test_missing_handler_accepts_browser_error_page_and_cancelable_chooser(self):
        path = ROOT / "scripts/test-gnome-browser-link.py"
        tree = ast.parse(path.read_text())
        functions = [node for node in tree.body if isinstance(node, ast.FunctionDef)
                     and node.name in {"wait_missing_handler_terminal", "actionable"}]
        class StateSet:
            def contains(self, _state): return True
        class Node:
            def __init__(self, role, name): self.role, self.name = role, name
        process = types.SimpleNamespace(pid=10, extstream_firefox_executable="/usr/bin/firefox")
        constants = types.SimpleNamespace(ROLE_DIALOG=1, ROLE_FRAME=2, ROLE_PUSH_BUTTON=3,
                                          STATE_ENABLED=10, STATE_SENSITIVE=11)
        parent = ("Firefox Test", 44)

        def run_case(role, content, controls):
            frame = Node(role, "Firefox Test")
            activated, closed = [], []
            driver = types.SimpleNamespace(
                safe_read=lambda _node, _method: 44, safe_name=lambda node: node.name,
                accessible_text=lambda _node: content, safe_role=lambda node: node.role,
                showing=lambda _node: True, safe_state=lambda _node: StateSet(),
                windows=lambda _desktop: [],
                walk=lambda _node: controls, diagnostics=lambda _node: "fixture",
                close_frame=lambda _node: closed.append(True) or True)
            namespace = {"driver": driver, "pyatspi": constants,
                         "firefox_process_tree": lambda *_args: {44}, "portal_service_pids": lambda: set(),
                         "chooser_candidates": lambda _desktop: [frame],
                         "wait_for": lambda predicate, *_args: predicate(),
                         "activate_chooser_control": lambda node, _frame, identity: activated.append((node.name, identity)),
                         "observer": types.SimpleNamespace(current_url=lambda: "about:neterror?e=unknownProtocolFound",
                                                           external_protocol_handler_exists=lambda _scheme: False),
                         "browser_inventory": lambda _desktop: "fixture", "compositor_inventory": lambda: "fixture",
                         "RuntimeError": RuntimeError}
            exec(compile(ast.Module(body=functions, type_ignores=[]), str(path), "exec"), namespace)
            result = namespace["wait_missing_handler_terminal"](
                object(), process, pathlib.Path("/profile"), parent, namespace["observer"])
            return result, activated, closed

        content = "Firefox doesn't know how to open extstream://install; no application is registered"
        result, activated, closed = run_case(constants.ROLE_FRAME, content, [])
        self.assertIn("doesn't know how", result[1])
        self.assertEqual((activated, closed), ([], []), "leave the usable Firefox error page open")
        cancel = Node(constants.ROLE_PUSH_BUTTON, "Cancel")
        result, activated, closed = run_case(constants.ROLE_DIALOG,
                                             "No application found; choose an application for extstream",
                                             [cancel])
        self.assertIn("choose an application", result[1])
        self.assertEqual(activated, [("Cancel", parent)], "cancel through the verified browser parent identity")
        self.assertEqual(closed, [], "never close the entire browser to dismiss a chooser")

    def test_migration_gio_assertions_use_authentic_predecessor_and_candidate_fixture_outputs(self):
        source = (ROOT / "scripts/test-gnome-packaged.sh").read_text()
        start = source.index("assert_v143_gio_baseline() {")
        end = source.index("\n}\n", start) + 3
        start_candidate = source.index("assert_migrated_gio_discovery() {", end)
        end_candidate = source.index("\n}\n", start_candidate) + 3
        block = source[start:end] + source[start_candidate:end_candidate]
        with tempfile.TemporaryDirectory(prefix="extstream-v143-gio-") as temporary:
            root = pathlib.Path(temporary)
            data = root / "data"
            (data / "applications").mkdir(parents=True)
            env = os.environ.copy()
            env["XDG_DATA_HOME"] = str(data)
            old_output = root / "v143-gio.txt"
            new_output = root / "candidate-gio.txt"
            old_output.write_text("Default application for ‘x-scheme-handler/extstream’: user-owned-link-target.desktop\nRecommended applications: user-owned-link-target.desktop\n")
            new_output.write_text(old_output.read_text() + "Registered applications: extstream-install-link.desktop\n")
            invoke = (block + "\nassert_v143_gio_baseline \"$1\"\nassert_migrated_gio_discovery \"$2\"\n")
            result = subprocess.run(["bash", "-c", invoke, "migration-check", str(old_output), str(new_output)],
                                    env=env, capture_output=True, text=True, check=False)
            self.assertEqual(result.returncode, 0, result.stderr)
            (data / "applications/extstream-install-link.desktop").write_text("owned")
            result = subprocess.run(["bash", "-ec", block + "\nassert_v143_gio_baseline \"$1\"\n",
                                    "migration-negative", str(old_output)], env=env,
                                   capture_output=True, text=True, check=False)
            self.assertNotEqual(result.returncode, 0, "predecessor must reject candidate-owned entry")

    def test_production_link_acceptance_checks_visible_controls_process_exit_and_timer_pause(self):
        driver = (ROOT / "scripts/test-gnome-production-link.py").read_text()
        packaged = (ROOT / "scripts/test-gnome-packaged.sh").read_text()
        registered = (ROOT / "scripts/test-gnome-registered.sh").read_text()
        for expected in (
            'actions.getName(index).lower() in ("click", "activate")',
            'name not in ("close", "close window")',
            'def accessible_text(frame):',
            'snapshot(extension_trees)', 'snapshot(pending_trees)', 'snapshot(receipt)',
            'settings_after', 'process remained after cancelling the review',
            'mapped Gtk accessibility probe control was not exposed',
            'GetAddress status=', 'AT-SPI registry owner status=', 'owners_before', 'owners_after',
            'def trusted_gjs_path():', 'launch_env.pop("EXTSTREAM_GITHUB_TOKEN", None)',
            'os.stat(owner_dir / "exe").st_ino',
        ):
            self.assertIn(expected, driver)
        self.assertIn('GTK_A11Y=atspi', packaged)
        self.assertIn('toolkit_accessibility_before=', packaged)
        self.assertIn('at-spi2-core', (ROOT / "scripts/test-fedora-guest.sh").read_text())
        self.assertIn('"$HOME/extstream" pause', packaged)
        self.assertIn("stat -c '%n type=%F mode=%a uid=%u gid=%g links=%h'", packaged)
        self.assertIn('rpm -qf /usr/bin/gjs /usr/bin/gjs-console', packaged)
        self.assertLess(packaged.index('systemctl --user is-enabled --quiet extstream-check.timer', packaged.index('restored-setup')),
                        packaged.index('"$HOME/extstream" pause'))
        self.assertLess(packaged.index('"$HOME/extstream" pause'),
                        packaged.index('timeout --kill-after=2s 70s python3 "$HOME/test-gnome-production-link.py"'))
        self.assertIn('timeout --kill-after=1s 10s env DBUS_SYSTEM_BUS_ADDRESS=invalid', registered)
        self.assertIn('test "$link_invalid_status" = 1', registered)
        self.assertIn('[str(executable), "open-install-link", "extstream://install/github/owner/repo?extra"]', driver)

    def test_mutter_virtual_keyboard_is_guest_session_bus_only_and_probe_proves_real_effect(self):
        guest = (ROOT / "scripts/test-fedora-guest.sh").read_text()
        tty = (ROOT / "scripts/test-gnome-tty.sh").read_text()
        packaged = (ROOT / "scripts/test-gnome-packaged.sh").read_text()
        driver = (ROOT / "scripts/test-gnome-production-link.py").read_text()
        for content in (guest, tty, packaged):
            self.assertNotIn("ydotool", content)
            self.assertNotIn("/dev/uinput", content)
        self.assertIn('Gio.dbus_address_get_for_bus_sync(Gio.BusType.SESSION, None)', driver)
        self.assertNotIn('Gio.DBusAddress', driver)
        self.assertIn('connection.close_sync(None)', driver)
        self.assertIn('def gi_api_preflight():', driver)
        self.assertIn('gi-preflight', driver)
        self.assertIn('python3 "$HOME/test-gnome-production-link.py" gi-preflight', packaged)
        self.assertLess(packaged.index('dbus-update-activation-environment --systemd'),
                        packaged.index('python3 "$HOME/test-gnome-production-link.py" gi-preflight'))
        self.assertIn('test -S "$XDG_RUNTIME_DIR/bus"', packaged)
        self.assertIn('connection.get_unique_name()', driver)
        self.assertIn('"GetId"', driver)
        self.assertIn('"CreateSession"', driver)
        self.assertIn('"NotifyKeyboardKeycode", "ub"', driver)
        self.assertIn('"Start", "")', driver)
        self.assertIn('"Stop", "")', driver)
        self.assertIn('def close_virtual_keyboard(keyboard):', driver)
        self.assertIn('def _require_mutter_method(', driver)
        self.assertIn('"NotifyKeyboardKeycode", "ub"', driver)
        self.assertNotIn("grabFocus", driver)
        self.assertIn('click_compositor_target(identity, frame, button)', driver)
        self.assertIn('elif not activate(button):', driver)
        self.assertIn('probe_accessibility(desktop, prove_virtual_input=False)', driver)
        self.assertIn('benign GTK probe disappeared without its own clicked-signal marker', driver)
        self.assertIn('wait_state(expander, pyatspi.STATE_EXPANDED, True', driver)
        self.assertIn('scroll_until_inside_viewport(review, digest_node', driver)
        self.assertIn('prepare_add_after_detail_collapse(review, review_identity, details_keyboard)', driver)
        self.assertIn('Technical details did not report collapsed state after the real click', driver)
        self.assertIn('Add extension is SHOWING but not wholly inside root and scroll-pane viewport', driver)
        self.assertIn('require_pinned_preview(details)', driver)
        self.assertIn('activate_compositor_control(notify_radio, review, review_identity)', driver)
        self.assertIn('if safe_state(auto_radio).contains(pyatspi.STATE_CHECKED):', driver)
        self.assertIn('actions.doAction(index)', driver)  # cancel keeps the native AT-SPI click path

    def test_cancel_probe_uses_atspi_action_and_real_gio_preflight_uses_exported_api(self):
        driver_path = ROOT / "scripts/test-gnome-production-link.py"
        tree = ast.parse(driver_path.read_text())
        probe = next(node for node in tree.body if isinstance(node, ast.FunctionDef)
                     and node.name == "probe_accessibility")
        calls = [node for node in ast.walk(probe) if isinstance(node, ast.Call)]
        self.assertTrue(any(isinstance(node.func, ast.Name) and node.func.id == "click_compositor_target"
                            for node in calls))
        self.assertFalse(any(isinstance(node.func, ast.Name) and node.func.id == "create_virtual_keyboard"
                             for node in calls), "apply probe must use the Shell seat pointer")
        source = driver_path.read_text()
        self.assertIn('Gio.dbus_address_get_for_bus_sync(Gio.BusType.SESSION, None)', source)
        self.assertIn('Gio.DBusConnection.new_for_address_sync(address, flags, None, None)', source)
        self.assertIn('address_getter = getattr(Gio, "dbus_address_get_for_bus_sync", None)', source)

    def test_visible_detail_identity_collapses_equal_values_and_rejects_distinct_values(self):
        driver_path = ROOT / "scripts/test-gnome-production-link.py"
        tree = ast.parse(driver_path.read_text())
        function = next(node for node in tree.body if isinstance(node, ast.FunctionDef)
                        and node.name == "scroll_to_visible_identity")
        first, duplicate = object(), object()
        namespace = {
            "walk": lambda _frame: [first, duplicate], "showing": lambda _node: True,
            "text": lambda _node: "Published digest: sha256:abc", "node_extents": lambda _node: None,
            "diagnostics": lambda _frame: "fixture", "tap_virtual_key": lambda *_args: None,
            "time": time, "RuntimeError": RuntimeError,
        }
        exec(compile(ast.Module(body=[function], type_ignores=[]), str(driver_path), "exec"), namespace)
        self.assertIs(namespace["scroll_to_visible_identity"](object(), "published digest:", object()), first)
        namespace["text"] = lambda node: ("Published digest: sha256:abc" if node is first
                                          else "Published digest: sha256:def")
        with self.assertRaisesRegex(RuntimeError, "ambiguous"):
            namespace["scroll_to_visible_identity"](object(), "published digest:", object())

    def test_mutter_remote_desktop_signature_is_checked_before_real_keyboard_input(self):
        driver_path = ROOT / "scripts/test-gnome-production-link.py"
        tree = ast.parse(driver_path.read_text())
        methods = [node for node in tree.body if isinstance(node, ast.FunctionDef)
                   and node.name == "_require_mutter_method"]
        namespace = {"ET": __import__("xml.etree.ElementTree", fromlist=["ElementTree"]),
                     "RuntimeError": RuntimeError}
        exec(compile(ast.Module(body=methods, type_ignores=[]), str(driver_path), "exec"), namespace)
        interface = "org.gnome.Mutter.RemoteDesktop.Session"
        good = (f'<node><interface name="{interface}"><method name="NotifyKeyboardKeycode">'
                '<arg type="u" direction="in"/><arg type="b" direction="in"/>'
                '</method></interface></node>')
        namespace["_require_mutter_method"](good, interface, "NotifyKeyboardKeycode", "ub")
        with self.assertRaisesRegex(RuntimeError, "signature mismatch"):
            namespace["_require_mutter_method"](good.replace('type="b"', 'type="i"'),
                                                   interface, "NotifyKeyboardKeycode", "ub")
        driver_tree = ast.parse(driver_path.read_text())
        transport = [node for node in driver_tree.body if isinstance(node, ast.FunctionDef)
                     and node.name in {"send_virtual_key", "tap_virtual_key"}]
        calls = []
        class Variant:
            def __init__(self, signature, value): self.signature, self.value = signature, value
        fake = {"_mutter_call": lambda *args: calls.append(args)}
        exec(compile(ast.Module(body=transport, type_ignores=[]), str(driver_path), "exec"), fake)
        repository = types.ModuleType("gi.repository")
        repository.GLib = types.SimpleNamespace(Variant=Variant)
        gi_module = types.ModuleType("gi")
        gi_module.repository = repository
        with patch.dict(sys.modules, {"gi": gi_module, "gi.repository": repository}):
            fake["tap_virtual_key"]({"connection": "bus", "path": "/session"}, 15)
        self.assertEqual([call[3] for call in calls], ["NotifyKeyboardKeycode", "NotifyKeyboardKeycode"])
        self.assertEqual([call[4].value for call in calls], [(15, True), (15, False)])
        self.assertTrue(all(call[4].signature == "(ub)" for call in calls))

    def test_apply_activation_uses_absolute_clutter_pointer_and_checks_coordinates(self):
        driver_path = ROOT / "scripts/test-gnome-production-link.py"
        tree = ast.parse(driver_path.read_text())
        names = {"click_compositor_target", "activate_compositor_control", "global_control_extents",
                 "compositor_origin"}
        functions = [node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name in names]
        frame, target = object(), object()
        calls = []
        rows = iter([
            {"focused": True, "bounds": (100, 100, 500, 400), "buffer": (100, 100, 500, 400), "pointer": (140, 150)},
            {"focused": True, "bounds": (100, 100, 500, 400), "buffer": (100, 100, 500, 400), "pointer": (320, 320)},
            {"focused": True, "bounds": (100, 100, 500, 400), "buffer": (100, 100, 500, 400), "pointer": (320, 320)},
            {"focused": True, "bounds": (100, 100, 500, 400), "buffer": (100, 100, 500, 400), "pointer": (320, 320)},
            {"focused": True, "bounds": (100, 100, 500, 400), "buffer": (100, 100, 500, 400), "pointer": (320, 320)},
        ])
        def call(method, *args):
            calls.append((method, args))
            return next(rows)
        namespace = {"RuntimeError": RuntimeError, "time": time, "walk": lambda _frame: [target],
                     "showing": lambda _node: True, "safe_role": lambda _node: "push button",
                     "safe_name": lambda _node: "Apply",
                     "node_extents": lambda node: (0, 0, 500, 400) if node is frame else (200, 200, 40, 40),
                     "safe_read": lambda _node, method, default=None: "push button" if method == "getRole" else "Apply",
                     "compositor_window_call": call, "require_window_focus": lambda _identity: None,
                     "diagnostics": lambda _frame: "fixture"}
        exec(compile(ast.Module(body=functions, type_ignores=[]), str(driver_path), "exec"), namespace)
        namespace["activate_compositor_control"](target, frame, ("Review", 42))
        self.assertEqual([entry[0] for entry in calls],
                         ["InspectWindow", "MovePointer", "InspectWindow", "ClickPrimary"])
        self.assertEqual(calls[1][1], ("Review", 42, 300, 300, 40, 40))
        self.assertEqual(calls[3][1], ("Review", 42, 300, 300, 40, 40))
        self.assertNotIn("Tab", driver_path.read_text())

        namespace["node_extents"] = lambda node: (0, 0, 500, 400) if node is frame else (480, 200, 40, 40)
        namespace["compositor_window_call"] = lambda *_args: {
            "focused": True, "bounds": (100, 100, 500, 400), "buffer": (100, 100, 500, 400), "pointer": (140, 150)}
        with self.assertRaisesRegex(RuntimeError, "exceed root extents|outside exact foreground window"):
            namespace["click_compositor_target"](("Review", 42), frame, target)
        namespace["node_extents"] = lambda node: (0, 0, 500, 400) if node is frame else (200, 200, 40, 40)
        namespace["compositor_window_call"] = lambda method, *_args: (
            {"focused": True, "bounds": (100, 100, 500, 400), "buffer": (100, 100, 500, 400),
             "pointer": (319, 240)} if method == "MovePointer" else
            {"focused": True, "bounds": (100, 100, 500, 400), "buffer": (100, 100, 500, 400), "pointer": (300, 240)})
        with self.assertRaisesRegex(RuntimeError, "made no progress"):
            namespace["click_compositor_target"](("Review", 42), frame, target)

    def test_compositor_pointer_converges_across_axes_and_refuses_stalls_or_off_target_clicks(self):
        driver_path = ROOT / "scripts/test-gnome-production-link.py"
        tree = ast.parse(driver_path.read_text())
        functions = [node for node in tree.body if isinstance(node, ast.FunctionDef)
                     and node.name in {"click_compositor_target", "global_control_extents",
                                       "compositor_origin"}]
        frame, target_node = object(), object()
        extents = {frame: (0, 0, 417, 73), target_node: (0, 39, 417, 34)}

        def run(pointer_sequence):
            calls = []
            values = iter(pointer_sequence)

            def compositor_call(method, *_args):
                calls.append(method)
                pointer = next(values)
                return {"focused": True, "bounds": (304, 364, 417, 73),
                        "buffer": (290, 352, 445, 102), "pointer": pointer}

            namespace = {"RuntimeError": RuntimeError, "time": time, "walk": lambda _frame: [target_node],
                         "showing": lambda _node: True, "safe_role": lambda _node: "push button",
                         "safe_name": lambda _node: "Close", "node_extents": lambda node: extents[node],
                         "safe_read": lambda _node, method, default=None: "push button" if method == "getRole" else "Close",
                         "compositor_window_call": compositor_call, "require_window_focus": lambda _identity: None,
                         "diagnostics": lambda _frame: "fixture", "print": lambda *_args: None}
            exec(compile(ast.Module(body=functions, type_ignores=[]), str(driver_path), "exec"), namespace)
            return namespace, calls

        # The hot-corner barrier first allows horizontal motion, then vertical motion.
        namespace, calls = run([(0, 0), (0, 0), (512, 0), (512, 0), (512, 420),
                                (512, 420), (512, 420)])
        namespace["click_compositor_target"](("Review", 77), frame, target_node)
        self.assertEqual(calls.count("MovePointer"), 2)
        self.assertEqual(calls[-1], "ClickPrimary")

        namespace, calls = run([(0, 0), (0, 0), (0, 0)])
        with self.assertRaisesRegex(RuntimeError, "made no progress"):
            namespace["click_compositor_target"](("Review", 77), frame, target_node)
        self.assertNotIn("ClickPrimary", calls)

        namespace, calls = run([(0, 0), (0, 0), (512, 0), (512, 0),
                                (512, 100), (512, 100), (512, 200), (512, 200)])
        with self.assertRaisesRegex(RuntimeError, "did not reach control center in 3 moves"):
            namespace["click_compositor_target"](("Review", 77), frame, target_node)
        self.assertNotIn("ClickPrimary", calls)

    def test_compositor_target_uniqueness_and_focus_refusal(self):
        driver_path = ROOT / "scripts/test-gnome-production-link.py"
        tree = ast.parse(driver_path.read_text())
        functions = [node for node in tree.body if isinstance(node, ast.FunctionDef)
                     and node.name in {"unique_window_target", "require_window_focus"}]
        namespace = {"RuntimeError": RuntimeError}
        exec(compile(ast.Module(body=functions, type_ignores=[]), str(driver_path), "exec"), namespace)
        self.assertEqual(namespace["unique_window_target"](
            [{"title": "Review", "pid": 77}], "Review", 77), {"title": "Review", "pid": 77})
        for rows in (
            [], [{"title": "Review", "pid": 77}, {"title": "Review", "pid": 77}],
            [{"title": "Other", "pid": 77}],
        ):
            with self.subTest(rows=rows), self.assertRaisesRegex(RuntimeError, "expected one compositor target"):
                namespace["unique_window_target"](rows, "Review", 77)
        namespace["compositor_window_call"] = lambda *_args: {
            "focused": False, "bounds": (100, 50, 400, 300)}
        with self.assertRaisesRegex(RuntimeError, "did not focus the exact review window"):
            namespace["require_window_focus"](("Review", 77))

    def test_compositor_dbus_pointer_calls_use_bounded_suii_protocol(self):
        driver_path = ROOT / "scripts/test-gnome-production-link.py"
        tree = ast.parse(driver_path.read_text())
        function = next(node for node in tree.body if isinstance(node, ast.FunctionDef)
                        and node.name == "compositor_window_call")
        calls = []
        class Variant:
            def __init__(self, signature, values): self.signature, self.values = signature, values
        class Reply:
            def get_type_string(self): return "(biiiiiiiiii)"
            def unpack(self): return (True, 10, 20, 400, 300, 10, 20, 400, 300, 120, 130)
        class Connection:
            def call_sync(self, *args): calls.append(args); return Reply()
            def close_sync(self, _cancellable): calls.append(("closed",))
        gio = types.SimpleNamespace(
            dbus_address_get_for_bus_sync=lambda *_args: "session-address",
            BusType=types.SimpleNamespace(SESSION=1),
            DBusConnectionFlags=types.SimpleNamespace(AUTHENTICATION_CLIENT=1, MESSAGE_BUS_CONNECTION=2),
            DBusConnection=types.SimpleNamespace(new_for_address_sync=lambda *_args: Connection()),
            DBusCallFlags=types.SimpleNamespace(NONE=0),
        )
        glib = types.SimpleNamespace(Variant=Variant)
        repository = types.ModuleType("gi.repository")
        repository.Gio, repository.GLib = gio, glib
        gi_module = types.ModuleType("gi")
        gi_module.repository = repository
        namespace = {"RuntimeError": RuntimeError}
        exec(compile(ast.Module(body=[function], type_ignores=[]), str(driver_path), "exec"), namespace)
        with patch.dict(sys.modules, {"gi": gi_module, "gi.repository": repository}):
            result = namespace["compositor_window_call"]("MovePointer", "Review", 77, 120, 130, 20, 20)
            self.assertEqual(result["pointer"], (120, 130))
            parameters = calls[0][4]
            self.assertEqual((parameters.signature, parameters.values),
                             ("(suiiii)", ("Review", 77, 120, 130, 20, 20)))
            with self.assertRaisesRegex(RuntimeError, "bounded coordinate range"):
                namespace["compositor_window_call"]("ClickPrimary", "Review", 77, -1, 130, 20, 20)
        self.assertEqual(calls[-1], ("closed",))

    def test_production_apply_is_a_separate_real_pinned_review_and_local_identity_logic_fails_closed(self):
        driver_path = ROOT / "scripts/test-gnome-production-link.py"
        source = driver_path.read_text()
        packaged = (ROOT / "scripts/test-gnome-packaged.sh").read_text()
        for expected in (
            'visible_named_control(review, pyatspi.ROLE_PUSH_BUTTON, "Review release")',
            'visible_named_control(review, pyatspi.ROLE_PUSH_BUTTON, "Add extension")',
            'pyatspi.ROLE_LIST_ITEM, "Technical details"',
            'pyatspi.ROLE_RADIO_BUTTON',
            'mode_radio(review, "Notify me (recommended)")',
            'mode_radio(review, "Apply automatically")',
            'if safe_state(auto_radio).contains(pyatspi.STATE_CHECKED):',
            'Clutter virtual pointer activation failed',
            'MovePointer',
            'ClickPrimary',
            'NotifyKeyboardKeycode',
            'snapshot(pending_trees) != pending_before',
            'enabled_after != enabled_before',
            'apply_reviewed_release(desktop, desktop_file',
            'PINNED_RELEASE = json.loads(expected_path.read_text())',
            'EXTSTREAM_APPLY_EXPECTED',
            'require_catalog_absence(executable, PINNED_RELEASE["uuid"])',
            'listed in the official gnome catalog',
        ):
            self.assertIn(expected, source)
        self.assertIn('Vyachean/gnome-extension-market-quotes', packaged)
        self.assertIn('market-quotes@vyachean.github.io', packaged)
        self.assertIn('market-quotes.shell-extension.zip', packaged)
        self.assertNotIn('internetstaff/stocks-extension', packaged)
        tree = ast.parse(source)
        wanted = {"require_pinned_preview", "require_single_registered_source"}
        functions = [node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name in wanted]
        namespace = {"json": json, "re": re, "RuntimeError": RuntimeError}
        exec(compile(ast.Module(body=functions, type_ignores=[]), str(driver_path), "exec"), namespace)
        # The native fixture supplies this identity from the release resolved at runtime.
        pinned = {
            "uuid": "resolved-fixture@example.org",
            "repository_url": "https://github.com/example/resolved-fixture",
            "repository_id": "123456789", "owner_id": "987654321",
            "release_tag": "resolved-current-tag", "release_id": "31415926",
            "asset_name": "resolved-fixture.shell-extension.zip", "asset_id": "27182818",
            "digest": "sha256:" + "ab" * 32, "gnome_major": "51",
        }
        namespace["PINNED_RELEASE"] = pinned
        preview = "\n".join((
            f"UUID: {pinned['uuid']}", f"Repository URL: {pinned['repository_url']}",
            f"Repository ID: {pinned['repository_id']}", f"Owner ID: {pinned['owner_id']}",
            f"Release tag: {pinned['release_tag']}", f"Release ID: {pinned['release_id']}",
            f"Asset: {pinned['asset_name']}", f"Asset ID: {pinned['asset_id']}",
            f"Published digest: {pinned['digest']}", f"GNOME major: {pinned['gnome_major']}",
        ))
        namespace["require_pinned_preview"](preview)
        with self.assertRaisesRegex(RuntimeError, "pinned production preview drift"):
            namespace["require_pinned_preview"](preview.replace(pinned["digest"], "sha256:" + "0" * 64))
        with self.assertRaisesRegex(RuntimeError, "pinned production preview drift"):
            namespace["require_pinned_preview"](preview + f"\nRelease tag: {pinned['release_tag']}")

        accepted_asset = {"release_id": int(pinned["release_id"]), "asset_id": int(pinned["asset_id"]),
                          "digest": pinned["digest"]}
        source = {
            "uuid": pinned["uuid"],
            "repository": {"repository_id": int(pinned["repository_id"]), "owner_id": int(pinned["owner_id"]),
                           "url": pinned["repository_url"]},
            "asset_name": pinned["asset_name"], "release_tag": pinned["release_tag"],
            "accepted_asset": accepted_asset,
            "installed": {"path": "/isolated/extensions/resolved-fixture@example.org",
                          "asset": accepted_asset, "fingerprint": "sha256:" + "a" * 64},
        }
        before = {"version": 1, "sources": [], "automatic": [], "deliveries": []}
        after = {"version": 1, "sources": [source], "automatic": [], "deliveries": []}
        validate = namespace["require_single_registered_source"]
        self.assertEqual(validate(json.dumps(before).encode(), json.dumps(after).encode()), source)
        invalid_release = json.loads(json.dumps(after))
        invalid_release["sources"][0]["accepted_asset"]["digest"] = "sha256:" + "0" * 64
        with self.assertRaisesRegex(RuntimeError, "pinned reviewed identity"):
            validate(json.dumps(before).encode(), json.dumps(invalid_release).encode())
        auto = json.loads(json.dumps(after))
        auto["automatic"] = [pinned["uuid"]]
        with self.assertRaisesRegex(RuntimeError, "automatic authorization"):
            validate(json.dumps(before).encode(), json.dumps(auto).encode())
        unrelated = json.loads(json.dumps(after))
        unrelated["sources"].append({"uuid": "other@example.org"})
        with self.assertRaisesRegex(RuntimeError, "exactly one reviewed source"):
            validate(json.dumps(before).encode(), json.dumps(unrelated).encode())

    def test_showing_offscreen_add_is_scrolled_then_relocated_after_real_detail_collapse(self):
        driver_path = ROOT / "scripts/test-gnome-production-link.py"
        tree = ast.parse(driver_path.read_text())
        functions = [node for node in tree.body if isinstance(node, ast.FunctionDef)
                     and node.name in {"prepare_add_after_detail_collapse", "scroll_until_inside_viewport"}]
        expander = object()
        add_before, add_after = object(), object()
        events = []
        rect = {add_before: (287, 618, 130, 34), add_after: (287, 430, 130, 34)}
        expanded = {"value": True}
        calls = {"add_lookup": 0}
        did_scroll = {"value": False}

        class States:
            def __init__(self, checked=False, sensitive=False):
                self.checked, self.sensitive = checked, sensitive
            def contains(self, flag):
                return self.checked if flag == 3 else self.sensitive if flag == 2 else False

        class Clock:
            now = 0.0
            def monotonic(self): return self.now
            def sleep(self, duration): self.now += duration

        clock = Clock()
        notify, auto = object(), object()
        def locate(_frame, role, name):
            if name == "Technical details": return expander
            calls["add_lookup"] += 1
            return add_after if did_scroll["value"] else add_before
        def activate(node, _frame, _identity):
            events.append(("real_click", node))
            expanded["value"] = False
        def wait(node, _flag, wanted, timeout=5):
            return node is expander and expanded["value"] is wanted
        def state(node):
            if node is notify: return States(checked=True)
            if node is auto: return States(checked=False)
            return States(sensitive=node in (add_before, add_after))
        def mode(_frame, name):
            events.append(("mode_query", name))
            return notify if name.startswith("Notify") else auto
        def viewport(_frame, node, _info):
            bounds = rect.get(node, (200, 200, 20, 20))
            pane = (0, 100, 430, 400)
            inside = bounds[1] >= 0 and bounds[1] + bounds[3] <= 600 and \
                bounds[1] >= pane[1] and bounds[1] + bounds[3] <= pane[1] + pane[3]
            return inside, bounds, pane
        def tap(_keyboard, keycode):
            events.append(("bounded_scroll", keycode))
            rect[add_before] = (287, 430, 130, 34)
            did_scroll["value"] = True

        namespace = {
            "pyatspi": types.SimpleNamespace(ROLE_LIST_ITEM="list item", ROLE_PUSH_BUTTON="push button",
                                               STATE_EXPANDED=1, STATE_SENSITIVE=2, STATE_CHECKED=3),
            "visible_named_control": locate, "require_window_focus": lambda _identity: {
                "focused": True, "bounds": (0, 0, 430, 600)},
            "scroll_until_inside_viewport": None, "inside_review_viewport": viewport,
            "activate_compositor_control": activate, "wait_state": wait,
            "mode_radio": mode, "safe_state": state, "node_extents": lambda node: rect.get(node, (0, 0, 20, 20)),
            "safe_name": lambda _node: "Add extension", "diagnostics": lambda _frame: "fixture",
            "showing": lambda _node: True, "tap_virtual_key": tap, "compositor_window_call":
                lambda _method, *_identity: {"focused": True, "bounds": (0, 0, 430, 600)},
            "time": clock, "RuntimeError": RuntimeError,
        }
        # Run both production helpers: the driver must perform a real bounded
        # page event, inspect fresh geometry, and return a freshly located target.
        scroll_helpers = [node for node in tree.body if isinstance(node, ast.FunctionDef)
                          and node.name == "scroll_until_inside_viewport"]
        exec(compile(ast.Module(body=scroll_helpers, type_ignores=[]), str(driver_path), "exec"), namespace)
        namespace["inside_review_viewport"] = viewport
        prepare_node = next(node for node in functions if node.name == "prepare_add_after_detail_collapse")
        exec(compile(ast.Module(body=[prepare_node], type_ignores=[]), str(driver_path), "exec"), namespace)
        result = namespace["prepare_add_after_detail_collapse"](object(), ("Review", 77), object())
        # scroll_until_inside_viewport sees the Add button as offscreen even
        # though the fixture's separate SHOWING state remains true.
        self.assertIn(("bounded_scroll", 109), events)
        self.assertIn(("real_click", expander), events)
        self.assertIs(result, add_after, "Add must be re-located after the actual scroll")
        self.assertEqual([name for kind, name in events if kind == "mode_query"],
                         ["Notify me (recommended)", "Apply automatically"])
        self.assertGreaterEqual(calls["add_lookup"], 2)

    def test_review_viewport_requires_full_control_inside_root_and_scroll_pane(self):
        driver_path = ROOT / "scripts/test-gnome-production-link.py"
        tree = ast.parse(driver_path.read_text())
        functions = [node for node in tree.body if isinstance(node, ast.FunctionDef)
                     and node.name in {"fully_inside", "inside_review_viewport"}]
        pane = (0, 100, 430, 400)
        namespace = {"global_control_extents": lambda _frame, node, _info, **_kwargs: node,
                     "scroll_pane_for": lambda _frame, _node: pane,
                     "RuntimeError": RuntimeError}
        exec(compile(ast.Module(body=functions, type_ignores=[]), str(driver_path), "exec"), namespace)
        # GTK's SHOWING flag alone is not sufficient: this button spills below
        # both the visible pane and the 430x600 root.
        inside = namespace["inside_review_viewport"]
        info = {"bounds": (0, 0, 430, 600)}
        self.assertFalse(inside(object(), (287, 618, 130, 34), info)[0])
        self.assertFalse(inside(object(), (287, 480, 130, 34), info)[0])
        self.assertTrue(inside(object(), (287, 430, 130, 34), info)[0])

    def test_malformed_link_uses_real_binary_and_snapshot_covers_files_symlinks_and_absence(self):
        registered = (ROOT / "scripts/test-gnome-registered.sh").read_text()
        malformed_start = registered.index("DBUS_SYSTEM_BUS_ADDRESS=invalid")
        malformed_end = registered.index("link_app_dir=", malformed_start)
        malformed_call = registered[malformed_start:malformed_end]
        self.assertIn('"$HOME/extstream" open-install-link', malformed_call)
        self.assertNotIn('"$test_binary" open-install-link', malformed_call)
        self.assertIn('render-dev-fixture.sh" "$test_binary" "$fixture_dir"', registered)
        self.assertIn('"$fixture_dir/config.js" "$test_binary"', registered)
        driver_path = ROOT / "scripts/test-gnome-production-link.py"
        tree = ast.parse(driver_path.read_text())
        snapshot_function = next(
            node for node in tree.body
            if isinstance(node, ast.FunctionDef) and node.name == "snapshot"
        )
        snapshot_module = ast.Module(body=[snapshot_function], type_ignores=[])
        namespace = {"pathlib": pathlib, "os": os, "hashlib": hashlib}
        exec(compile(snapshot_module, str(driver_path), "exec"), namespace)
        snapshot = namespace["snapshot"]
        with tempfile.TemporaryDirectory(prefix="extstream-link-snapshot-") as temporary:
            root = pathlib.Path(temporary)
            receipt = root / "receipt.json"
            receipt.write_text("first")
            first = snapshot(receipt)
            receipt.write_text("second")
            self.assertNotEqual(first, snapshot(receipt))
            target = root / "target"
            target.write_text("target")
            link = root / "foreign-link"
            link.symlink_to(target)
            self.assertEqual(snapshot(link), [("", "symlink", link.lstat().st_mode & 0o7777, str(target))])
            self.assertIsNone(snapshot(root / "missing"))

    def test_production_link_error_text_and_gjs_child_ownership_are_exact(self):
        driver_path = ROOT / "scripts/test-gnome-production-link.py"
        tree = ast.parse(driver_path.read_text())
        names = {"gjs_owner_matches", "exact_cli_error"}
        functions = [node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name in names]
        namespace = {"pathlib": pathlib, "os": os, "re": re}
        exec(compile(ast.Module(body=functions, type_ignores=[]), str(driver_path), "exec"), namespace)
        error_check = namespace["exact_cli_error"]
        expected_line = "Open a canonical extstream://install/github/OWNER/REPOSITORY link; no source was changed\n"
        self.assertTrue(error_check(expected_line))
        self.assertTrue(error_check("Gdk-Message: portal activation warning\n" + expected_line
                                    + "Another unrelated native warning\n"))
        self.assertFalse(error_check("Gdk-Message: portal activation warning\n"))
        self.assertFalse(error_check("Open a canonical extstream://install/github/OWNER/REPOSITORY link; no source was changed twice\n"))
        self.assertFalse(error_check(expected_line + expected_line))
        self.assertFalse(error_check("Could not display the Extstream link error window: unavailable\n" + expected_line))
        self.assertFalse(error_check("Error: " + expected_line))

        with tempfile.TemporaryDirectory(prefix="extstream-link-owner-") as temporary:
            root = pathlib.Path(temporary)
            proc = root / "proc"
            gjs = root / "usr/bin/gjs"
            executable = root / "home/extstream"
            entrypoint = root / "data/gnome-shell/extensions/extstream@vyachean.github.io/install-link-app.js"
            for path in (gjs, executable, entrypoint):
                path.parent.mkdir(parents=True, exist_ok=True)
                path.write_text("fixture")
            launcher = proc / "410"
            owner = proc / "411"
            for path in (launcher, owner):
                path.mkdir(parents=True)
            (launcher / "exe").symlink_to(executable)
            (owner / "exe").symlink_to(gjs)
            (launcher / "cmdline").write_bytes(os.fsencode(executable) + b"\0open-install-link\0")
            (launcher / "status").write_text("Name:\textstream\nPPid:\t1\n")
            (owner / "cmdline").write_bytes(os.fsencode(gjs) + b"\0-m\0" + os.fsencode(entrypoint) + b"\0"
                                               b"extstream://install/github/vyachean/extstream\0")
            (owner / "status").write_text("Name:\tgjs\nPPid:\t410\n")
            active = [(410, str(executable) + " open-install-link")]
            check = namespace["gjs_owner_matches"]
            uri = "extstream://install/github/vyachean/extstream"
            self.assertTrue(check(411, executable, entrypoint, uri, active, proc, gjs))
            (owner / "cmdline").write_bytes(os.fsencode(gjs) + b"\0-m\0" + os.fsencode(entrypoint) + b"\0"
                                               b"extstream://install/github/other/repo\0")
            self.assertFalse(check(411, executable, entrypoint, uri, active, proc, gjs))
            (owner / "cmdline").write_bytes(os.fsencode(gjs) + b"\0-m\0" + os.fsencode(entrypoint) + b"\0"
                                               + os.fsencode(uri) + b"\0")
            (owner / "status").write_text("Name:\tgjs\nPPid:\t999\n")
            self.assertFalse(check(411, executable, entrypoint, uri, active, proc, gjs))

    def test_gio_launch_waits_for_launcher_not_child_inheriting_log_descriptors(self):
        driver_path = ROOT / "scripts/test-gnome-production-link.py"
        tree = ast.parse(driver_path.read_text())
        launch_function = next(
            node for node in tree.body
            if isinstance(node, ast.FunctionDef) and node.name == "launch_gio"
        )
        namespace = {"pathlib": pathlib, "subprocess": subprocess,
                     "FAILURE_CONTEXT": {"launch_logs": []}}
        exec(compile(ast.Module(body=[launch_function], type_ignores=[]), str(driver_path), "exec"), namespace)
        launch_gio = namespace["launch_gio"]

        with tempfile.TemporaryDirectory(prefix="extstream-gio-launch-test-") as temporary:
            root = pathlib.Path(temporary)
            bindir = root / "bin"
            bindir.mkdir()
            child_pid_path = root / "child.pid"
            fake_gio = bindir / "gio"
            fake_gio.write_text(
                "#!/usr/bin/env python3\n"
                "import subprocess, sys\n"
                f"child = subprocess.Popen([sys.executable, '-c', 'import time; time.sleep(0.5)'])\n"
                f"open({str(child_pid_path)!r}, 'w').write(str(child.pid))\n"
                "print('launcher returned')\n"
            )
            fake_gio.chmod(0o755)
            launch_env = os.environ.copy()
            launch_env["PATH"] = f"{bindir}:{launch_env.get('PATH', '')}"
            diagnostics = root / "logs"
            diagnostics.mkdir()

            started = time.monotonic()
            status, stdout, stderr = launch_gio(
                root / "handler.desktop", "extstream://install/github/owner/repo",
                launch_env, diagnostics, "inherited-child",
            )
            elapsed = time.monotonic() - started
            self.assertEqual(status, 0)
            self.assertIn("launcher returned", stdout)
            self.assertEqual(stderr, "")
            self.assertLess(elapsed, 2)
            child_pid = int(child_pid_path.read_text())
            os.kill(child_pid, 0)
            deadline = time.monotonic() + 2
            while time.monotonic() < deadline:
                try:
                    os.kill(child_pid, 0)
                except ProcessLookupError:
                    break
                time.sleep(0.02)
            else:
                self.fail("inherited-descriptor child was not cleaned up")

    def test_atspi_walk_and_reads_tolerate_missing_or_disappearing_nodes(self):
        driver_path = ROOT / "scripts/test-gnome-production-link.py"
        tree = ast.parse(driver_path.read_text())
        wanted = {"safe_read", "safe_role", "safe_name", "safe_state", "walk", "text", "windows", "showing", "accessible_text"}
        functions = [node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name in wanted]

        class States:
            def __init__(self, values=()):
                self.values = set(values)

            def contains(self, value):
                return value in self.values

        class PyAtspi:
            ROLE_FRAME = 1
            ROLE_PUSH_BUTTON = 2
            ROLE_APPLICATION = 3
            STATE_SHOWING = "showing"
            STATE_VISIBLE = "visible"

        class Node:
            def __init__(self, role=0, name="", children=(), states=()):
                self.role, self.name = role, name
                self.children = list(children)
                self.states = States(states)
                self.childCount = len(self.children)

            def getRole(self):
                if self.role == "gone":
                    raise RuntimeError("defunct")
                return self.role

            def getRoleName(self):
                if self.role == "gone":
                    raise RuntimeError("defunct")
                return str(self.role)

            def getState(self):
                if self.states == "gone":
                    raise RuntimeError("defunct")
                return self.states

            def getChildAtIndex(self, index):
                child = self.children[index]
                if child == "gone":
                    raise RuntimeError("disappeared")
                return child

            def queryText(self):
                raise RuntimeError("text interface disappeared")

        namespace = {"pyatspi": PyAtspi}
        exec(compile(ast.Module(body=functions, type_ignores=[]), str(driver_path), "exec"), namespace)
        good = Node(PyAtspi.ROLE_FRAME, "still here", states=("showing", "visible"))
        vanished_role = Node("gone", "temporary")
        gone_state = Node(PyAtspi.ROLE_FRAME, "state vanished")
        gone_state.states = "gone"
        root = Node(0, children=[None, "gone", vanished_role, gone_state, good])
        self.assertEqual(list(namespace["walk"](root)), [root, vanished_role, gone_state, good])
        self.assertEqual(namespace["windows"](root), [gone_state, good])
        self.assertTrue(namespace["showing"](good))
        self.assertFalse(namespace["showing"](gone_state))
        self.assertEqual(namespace["accessible_text"](root), "still here")

    @staticmethod
    def _validator_body(source, function_name):
        match = re.search(
            rf"{function_name}\(\) \{{\n\s*python3 -I - .*?<<'PY'\n(.*?)^PY$",
            source, re.MULTILINE | re.DOTALL,
        )
        if match is None:
            raise AssertionError(f"could not find executable body for {function_name}")
        return match.group(1)

    def test_current_candidate_validators_accept_only_rendered_eight_member_tree(self):
        setup = (ROOT / "scripts/gnome-scenario-setup.sh").read_text()
        validators = {
            "packaged": self._validator_body(setup, "companion_expect_packaged"),
            "exact": self._validator_body(setup, "companion_expect_exact"),
        }
        with tempfile.TemporaryDirectory(prefix="extstream-gnome-bundle-") as temporary:
            root = pathlib.Path(temporary)
            tree, state = root / "tree", root / "state"
            tree.mkdir(mode=0o755)
            state.mkdir()
            executable = root / "extstream"
            executable.write_text("fixture executable\n")
            executable.chmod(0o755)
            package = root / "companion.zip"
            package.write_bytes(render_bundle(ROOT))
            manifest = root / "Cargo.toml"
            shutil.copyfile(ROOT / "Cargo.toml", manifest)
            with zipfile.ZipFile(package) as archive:
                members = {name: archive.read(name) for name in archive.namelist()}
            canonical_exe = os.path.realpath(executable)
            members["config.js"] = (
                "// Rendered by extstream from the verified installation executable.\n"
                "export const executablePath = " + json.dumps(canonical_exe) + ";\n"
            ).encode()
            for name, data in members.items():
                (tree / name).write_bytes(data)
                (tree / name).chmod(0o644)
            tree.chmod(0o755)
            version_match = re.search(r'^version = "([0-9]+\.[0-9]+\.[0-9]+)"$',
                                      manifest.read_text(), re.MULTILINE)
            self.assertIsNotNone(version_match)
            version = version_match.group(1)
            receipt = {
                "format": "extstream-companion-receipt", "version": 1,
                "uuid": "extstream@vyachean.github.io", "destination": str(tree),
                "tree": {"build": {
                    "package_version": version, "executable": canonical_exe,
                    "members": [{"name": name, "len": len(data),
                                 "sha256": "sha256:" + hashlib.sha256(data).hexdigest()}
                                for name, data in members.items()],
                }},
            }
            (state / "receipt.json").write_text(json.dumps(receipt))

            def run_validator(kind, *, tree_path=tree, package_path=package):
                args = [str(tree_path), str(state), str(executable), str(package_path)]
                if kind == "packaged":
                    args.append(str(manifest))
                else:
                    args.append(version)
                return subprocess.run(
                    ["python3", "-I", "-c", validators[kind], *args],
                    capture_output=True, text=True, check=False,
                )

            for kind in validators:
                with self.subTest(validator=kind):
                    accepted = run_validator(kind)
                    self.assertEqual(accepted.returncode, 0, accepted.stdout + accepted.stderr)

            missing = root / "missing-tree"
            shutil.copytree(tree, missing)
            (missing / "preferences-ui.js").unlink()
            extra = root / "extra-tree"
            shutil.copytree(tree, extra)
            (extra / "unexpected.js").write_text("unexpected\n")
            for kind in validators:
                with self.subTest(validator=kind, invalid="missing"):
                    self.assertNotEqual(run_validator(kind, tree_path=missing).returncode, 0)
                with self.subTest(validator=kind, invalid="extra"):
                    self.assertNotEqual(run_validator(kind, tree_path=extra).returncode, 0)

            wrong_order = root / "wrong-order.zip"
            with zipfile.ZipFile(package) as archive, zipfile.ZipFile(wrong_order, "w") as output:
                entries = [(item.filename, archive.read(item)) for item in archive.infolist()]
                entries[2], entries[3] = entries[3], entries[2]
                for name, data in entries:
                    output.writestr(name, data)
            for kind in validators:
                with self.subTest(validator=kind, invalid="order"):
                    self.assertNotEqual(run_validator(kind, package_path=wrong_order).returncode, 0)

    def test_link_capture_export_is_root_orchestrated_and_path_bounded(self):
        registered = (ROOT / "scripts/test-gnome-registered.sh").read_text()
        tty = (ROOT / "scripts/test-gnome-tty.sh").read_text()
        fedora = (ROOT / "scripts/test-fedora-gnome.sh").read_text()
        helper_path = ROOT / "scripts/export-gnome-link-captures.py"
        helper_spec = importlib.util.spec_from_file_location("link_capture_export", helper_path)
        helper = importlib.util.module_from_spec(helper_spec)
        helper_spec.loader.exec_module(helper)
        self.assertNotIn("gnome-visual-export", registered)
        self.assertIn("/home/extstream-ci/extstream-link-captures", tty)
        self.assertIn("export-gnome-link-captures.py", tty)
        self.assertIn("scripts/export-gnome-link-captures.py", fedora)

        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            source, destination = root / "user-captures", root / "root-export"
            source.mkdir(mode=0o700)
            payload = GnomeVisualDecoderTests.png()
            for name in helper.NAMES:
                (source / (name + ".png")).write_bytes(payload)
                (source / (name + ".json")).write_text(json.dumps({
                    "width": 2, "height": 3,
                    "sha256": hashlib.sha256(payload).hexdigest(),
                }))
            extra_name = helper.EXTRA_FILES[0]
            (source / extra_name).write_bytes(payload)
            (source / "unlisted.png").write_bytes(payload)
            (source / "standalone-link-compact.json").unlink()
            (source / "standalone-link-compact.json").symlink_to("unlisted.png")
            fifo = source / "standalone-link-compact.json"
            fifo.unlink()
            os.mkfifo(fifo)
            helper.export(source, destination)
            self.assertEqual(destination.stat().st_mode & 0o777, 0o700)
            self.assertEqual((destination / extra_name).read_bytes(), payload)
            self.assertEqual((destination / extra_name).stat().st_mode & 0o777, 0o600)
            self.assertFalse((destination / "unlisted.png").exists())
            self.assertFalse((destination / "standalone-link-compact.json").exists())
            for name in helper.NAMES[1:]:
                image = destination / (name + ".png")
                record = json.loads((destination / (name + ".json")).read_text())
                self.assertEqual(hashlib.sha256(image.read_bytes()).hexdigest(), record["sha256"])
                self.assertEqual((image.stat().st_mode & 0o777), 0o600)

    def test_link_capture_wait_requires_marker_and_all_files_and_stops_on_failure(self):
        registered = (ROOT / "scripts/test-gnome-registered.sh").read_text()
        functions = []
        for name in ("link_capture_complete", "link_capture_terminal"):
            match = re.search(rf"^    {name}\(\) \{{\n(.*?)^    \}}$", registered,
                              re.MULTILINE | re.DOTALL)
            self.assertIsNotNone(match, f"could not find {name}")
            functions.append(name + "() {\n" + match.group(1) + "}\n")
        shell = "\n".join(functions)

        def predicate(name, *args):
            result = subprocess.run(["bash", "-c", shell + f"\n{name} \"$@\"", "test", *map(str, args)],
                                    capture_output=True, text=True, check=False)
            return result.returncode == 0

        with tempfile.TemporaryDirectory(prefix="extstream-link-capture-wait-") as temporary:
            root = pathlib.Path(temporary)
            captures, log = root / "captures", root / "app.log"
            captures.mkdir()
            names = ("standalone-link-compact", "standalone-link-narrow", "standalone-link-dark")
            for name in names:
                (captures / (name + ".png")).write_bytes(b"png")
                (captures / (name + ".json")).write_text("{}\n")

            # The six files can precede the marker; that state must keep polling.
            self.assertFalse(predicate("link_capture_complete", captures, log))
            log.write_text("EXTSTREAM_INSTALL_LINK_WINDOW_MAPPED\n")
            self.assertFalse(predicate("link_capture_complete", captures, log))
            self.assertFalse(predicate("link_capture_terminal", log))
            with log.open("a") as stream:
                stream.write("EXTSTREAM_INSTALL_LINK_REVIEW_CAPTURE_COMPLETE\n")
            self.assertTrue(predicate("link_capture_complete", captures, log))
            (captures / "standalone-link-dark.json").unlink()
            self.assertFalse(predicate("link_capture_complete", captures, log))
            self.assertFalse(predicate("link_capture_terminal", log))
            log.write_text("EXTSTREAM_INSTALL_LINK_CAPTURE_FAILED\n")
            self.assertTrue(predicate("link_capture_terminal", log))
            self.assertFalse(predicate("link_capture_complete", captures, log))
            log.write_text("EXTSTREAM_INSTALL_LINK_PROCESS_EXIT status=1\n")
            self.assertTrue(predicate("link_capture_terminal", log))

    def test_link_visual_artifacts_have_end_to_end_allowlists(self):
        registered = (ROOT / "scripts/test-gnome-registered.sh").read_text()
        tty = (ROOT / "scripts/test-gnome-tty.sh").read_text()
        guest = (ROOT / "scripts/test-fedora-guest.sh").read_text()
        exporter = (ROOT / "scripts/export-gnome-link-captures.py").read_text()
        host = (ROOT / "scripts/test-fedora-gnome.sh").read_text()
        decoder_source = (ROOT / "scripts/decode-gnome-visual-stream.py").read_text()
        for label, source in (("producer", registered), ("guest sender", guest),
                              ("host decoder", decoder_source)):
            with self.subTest(stage=label):
                self.assertTrue(LINK_ARTIFACTS <= {name for name in LINK_ARTIFACTS if name in source},
                                f"missing link visual artifact in {label}")
        self.assertIn("export-gnome-link-captures.py", tty)
        self.assertIn('NAMES = ("standalone-link-compact", "standalone-link-narrow", "standalone-link-dark")', exporter)
        self.assertIn("scripts/decode-gnome-visual-stream.py", host)
        self.assertIn("REQUIRED = {", decoder_source)
        self.assertIn("ALLOWED = REQUIRED |", decoder_source)
        self.assertIn("REQUIRED <= found.keys()", decoder_source)
        self.assertIn("name not in ALLOWED", decoder_source)
        self.assertIn("set(names) != set(found)", decoder_source)
        decoder_path = ROOT / "scripts/decode-gnome-visual-stream.py"
        spec = importlib.util.spec_from_file_location("transport_visual_decoder", decoder_path)
        decoder = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(decoder)
        required_names = decoder.REQUIRED
        self.assertTrue(LINK_ARTIFACTS <= required_names,
                        "host decoder does not require all standalone link evidence")

    def test_guest_gjs_smoke_test_runs_from_staged_relative_paths(self):
        guest = (ROOT / "scripts/test-fedora-guest.sh").read_text()
        app = (ROOT / "companion/install-link-app.js").read_text()
        self.assertIn("installLinkApplication({ createErrorWindow, createReviewWindow }).run([", app)
        self.assertIn("System.programInvocationName", app)
        self.assertIn("...ARGV", app)
        self.assertNotIn("installLinkApplication({ createErrorWindow, createReviewWindow }).run(ARGV)", app)
        self.assertIn('"$seed/gnome-companion-source-scenario.js"', guest)
        self.assertIn('"$seed/install-link-test-app.js"', guest)
        self.assertIn('gjs -m "$RUNNER_TEMP/scripts/test-install-link.js"', guest)
        gjs = shutil.which("gjs")
        if gjs is None:
            self.skipTest("gjs is unavailable; staged import contract was checked statically")

        with tempfile.TemporaryDirectory(prefix="extstream-gnome-stage-") as temporary:
            stage = pathlib.Path(temporary)
            scripts, companion, install = (
                stage / "scripts", stage / "companion", stage / "install"
            )
            scripts.mkdir()
            companion.mkdir()
            install.mkdir(parents=True)
            for source, target in (
                ("scripts/test-install-link.js", scripts / "test-install-link.js"),
                ("scripts/gnome-companion-source-scenario.js",
                 scripts / "gnome-companion-source-scenario.js"),
                ("companion/install-link.js", companion / "install-link.js"),
                ("companion/client.js", companion / "client.js"),
                ("companion/client-io.js", companion / "client-io.js"),
                ("companion/client-flags.js", companion / "client-flags.js"),
                ("companion/client-process.js", companion / "client-process.js"),
                ("companion/client-trust.js", companion / "client-trust.js"),
                ("companion/client-errors.js", companion / "client-errors.js"),
                ("companion/client-operations.js", companion / "client-operations.js"),
                ("companion/client-sources.js", companion / "client-sources.js"),
                ("companion/client-json.js", companion / "client-json.js"),
                ("companion/client-views.js", companion / "client-views.js"),
                ("companion/client-review.js", companion / "client-review.js"),
                ("install/bridge.js", install / "bridge.js"),
            ):
                shutil.copyfile(ROOT / source, target)
            shutil.copyfile(ROOT / "install/repository-corpus.json", install / "repository-corpus.json")
            completed = subprocess.run(
                [gjs, "-m", str(scripts / "test-install-link.js")],
                cwd=stage, check=False, capture_output=True, text=True,
            )
            self.assertEqual(completed.returncode, 0, completed.stdout + completed.stderr)
            self.assertIn("install-link URI and desktop-entry checks passed", completed.stdout)

    def test_https_bridge_requires_one_repo_and_only_uses_an_explicit_anchor(self):
        page = (ROOT / "install/index.html").read_text()
        script = page.split('<script type="module">', 1)[1].split("</script>", 1)[0]
        self.assertIn("params.size === 1 && values.length === 1", script)
        self.assertIn("open.href = installUri(canonical)", script)
        self.assertIn("repository.textContent", script)
        self.assertNotIn("location.href =", script)
        self.assertNotIn("fetch(", script)

    def test_shipped_install_link_has_no_test_driver_or_capture_hooks(self):
        production = (ROOT / "companion/install-link.js").read_text() + (ROOT / "companion/install-link-app.js").read_text()
        for token in ("EXTSTREAM_LINK_TEST_DRIVER", "test-apply-notify", "test-capture-review", "captureReview"):
            self.assertNotIn(token, production)
        self.assertTrue((ROOT / "scripts/install-link-test-app.js").is_file())


class GnomeVisualDecoderTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        path = ROOT / "scripts/decode-gnome-visual-stream.py"
        spec = importlib.util.spec_from_file_location("gnome_visual_decoder", path)
        cls.decoder = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(cls.decoder)

    @staticmethod
    def png(width=2, height=3):
        def chunk(kind, payload):
            body = kind + payload
            return struct.pack(">I", len(payload)) + body + struct.pack(">I", zlib.crc32(body) & 0xffffffff)

        pixels = b"".join(b"\0" + bytes((20 + row, 80, 140, 255)) * width for row in range(height))
        header = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
        return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) +
                chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND", b""))

    @staticmethod
    def stream(records, *, bad_hash=False, bad_size=False):
        lines = []
        for name, data in records.items():
            digest = hashlib.sha256(data).hexdigest()
            if bad_hash:
                digest = "0" * 64
            size = len(data) + (1 if bad_size else 0)
            lines.extend((f"EXTSTREAM_VISUAL_BEGIN {name} {size} {digest}",
                          base64.b64encode(data).decode(), f"EXTSTREAM_VISUAL_END {name}"))
        return "\n".join(lines) + "\n"

    def test_actual_decoder_accepts_complete_bounded_png_json_stream(self):
        png = self.png()
        record = json.dumps({"width": 2, "height": 3,
                             "sha256": hashlib.sha256(png).hexdigest()}).encode()
        records = {"standalone-link-compact.png": png,
                   "standalone-link-compact.json": record}
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            serial = root / "stream"
            serial.write_text(self.stream(records))
            self.decoder.decode(serial, root / "artifacts", False)
            self.assertEqual((root / "artifacts/standalone-link-compact.png").read_bytes(), png)
            self.assertEqual(json.loads((root / "artifacts/standalone-link-compact.json").read_bytes()),
                             json.loads(record))

    def test_actual_decoder_rejects_hash_and_size_mismatches(self):
        data = self.png()
        for options in ({"bad_hash": True}, {"bad_size": True}):
            with self.subTest(options=options), tempfile.TemporaryDirectory() as temporary:
                root = pathlib.Path(temporary)
                serial = root / "stream"
                serial.write_text(self.stream({"standalone-link-compact.png": data}, **options))
                with self.assertRaisesRegex(ValueError, "size or SHA-256 mismatch"):
                    self.decoder.decode(serial, root / "artifacts", False)

    def test_actual_decoder_rejects_malformed_json(self):
        png = self.png()
        records = {"standalone-link-compact.png": png,
                   "standalone-link-compact.json": b"{not-json"}
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            serial = root / "stream"
            serial.write_text(self.stream(records))
            with self.assertRaisesRegex(ValueError, "Invalid standalone link visual evidence"):
                self.decoder.decode(serial, root / "artifacts", False)


if __name__ == "__main__":
    unittest.main()
