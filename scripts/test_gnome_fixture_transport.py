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

    def test_input_fixture_is_gnome_51_esm_and_xml_matches_executed_result(self):
        fixture = (ROOT / "scripts/gnome-input-fixture/extension.js").read_text()
        self.assertIn("import Gio from 'gi://Gio';", fixture)
        self.assertIn("import {Extension} from 'resource:///org/gnome/shell/extensions/extension.js';", fixture)
        self.assertIn("export default class CiInputFixture extends Extension", fixture)
        self.assertNotIn("imports.gi", fixture)
        self.assertNotIn("function init()", fixture)
        driver = (ROOT / "scripts/test-gnome-production-link.py").read_text()
        self.assertIn('reply.get_type_string() != "(biiiiii)"', driver)
        syntax = subprocess.run(["node", "--input-type=module", "--check"], input=fixture,
                                capture_output=True, text=True, check=False)
        self.assertEqual(syntax.returncode, 0, syntax.stderr)

        xml_text = re.search(r"const XML = `(.+?)`;", fixture, re.DOTALL).group(1)
        root = ET.fromstring(xml_text)
        js = "class Extension {}\n" + re.sub(r"^import .*?;\n", "", fixture, count=2, flags=re.MULTILINE)
        js += "\nglobal.get_pointer = () => [19, 23];\n"
        js += "process.stdout.write(JSON.stringify(describe({get_frame_rect: () => " \
              "({x: 2, y: 3, width: 640, height: 480})}, true)));\n"
        executed = subprocess.run(["node", "--input-type=module"], input=js,
                                  capture_output=True, text=True, check=False)
        self.assertEqual(executed.returncode, 0, executed.stderr)
        result = json.loads(executed.stdout)
        self.assertEqual([type(value) for value in result], [bool, int, int, int, int, int, int])
        actual_signature = "b" + "i" * (len(result) - 1)
        self.assertEqual(actual_signature, "biiiiii")
        for method in root.findall(".//method"):
            output_signature = "".join(argument.attrib["type"] for argument in method.findall("arg")
                                        if argument.attrib["direction"] == "out")
            self.assertEqual(output_signature, actual_signature, method.attrib["name"])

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
        self.assertIn('input_fixture_active=1', packaged)
        self.assertIn('gsettings set org.gnome.shell enabled-extensions "$enabled_before_input_fixture"', packaged)
        self.assertIn('gsettings set org.gnome.shell disabled-extensions "$disabled_before_input_fixture"', packaged)
        self.assertIn('shell-info-input-fixture.json', packaged)
        self.assertIn('gnome-extensions disable "$input_fixture_uuid"', packaged)
        self.assertIn('rm -rf -- "$input_fixture_dir"', packaged)

    def test_driver_entrypoint_executes_gi_preflight_and_rejects_unknown_phase(self):
        calls = []

        class Connection:
            def close_sync(self, cancellable):
                calls.append(("close", cancellable))

        gio = types.SimpleNamespace(
            BusType=types.SimpleNamespace(SESSION="session"),
            DBusConnectionFlags=types.SimpleNamespace(AUTHENTICATION_CLIENT=1, MESSAGE_BUS_CONNECTION=2),
            DBusConnection=types.SimpleNamespace(new_for_address_sync=lambda *args: (
                calls.append(("connect", args)) or Connection()
            )),
            dbus_address_get_for_bus_sync=lambda *args: calls.append(("address", args)) or "fixture-address",
        )
        gi_repository = types.ModuleType("gi.repository")
        gi_repository.Gio = gio
        gi = types.ModuleType("gi")
        gi.repository = gi_repository
        pyatspi = types.ModuleType("pyatspi")
        driver = ROOT / "scripts/test-gnome-production-link.py"
        with patch.dict(sys.modules, {"gi": gi, "gi.repository": gi_repository, "pyatspi": pyatspi}):
            with patch.object(sys, "argv", [str(driver), "gi-preflight"]):
                runpy.run_path(str(driver), run_name="__main__")
            self.assertEqual([entry[0] for entry in calls], ["address", "connect", "close"])
            self.assertEqual(calls[0][1], ("session", None))
            self.assertEqual(calls[1][1], ("fixture-address", 3, None, None))
            self.assertEqual(calls[2], ("close", None))

            with patch.object(sys, "argv", [str(driver), "unknown-phase"]):
                with self.assertRaises(SystemExit) as raised:
                    with patch("sys.stderr", new_callable=io.StringIO) as stderr:
                        runpy.run_path(str(driver), run_name="__main__")
            self.assertEqual(raised.exception.code, 1)
            self.assertIn("usage: test-gnome-production-link.py [gi-preflight|cancel|apply]", stderr.getvalue())

            with tempfile.TemporaryDirectory() as home:
                for args in ([], ["cancel"], ["apply"]):
                    with self.subTest(args=args), patch.dict(os.environ, {"HOME": home}), \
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
        self.assertIn('"$seed/install/bridge.js" "$seed/install/repository-corpus.json"', guest)
        self.assertNotIn('cp -R prototype ', host)
        self.assertNotIn('"$seed/prototype/', guest)

    def test_production_link_driver_is_transported_guest_to_tty_to_pam_package_phase(self):
        host = (ROOT / "scripts/test-fedora-gnome.sh").read_text()
        guest = (ROOT / "scripts/test-fedora-guest.sh").read_text()
        tty = (ROOT / "scripts/test-gnome-tty.sh").read_text()
        packaged = (ROOT / "scripts/test-gnome-packaged.sh").read_text()
        self.assertIn("scripts/test-gnome-production-link.py", host)
        self.assertIn('"$seed/test-gnome-production-link.py" "$RUNNER_TEMP/scripts/"', guest)
        self.assertIn('install -m 0644 "$(dirname "$0")/test-gnome-production-link.py" /home/extstream-ci/', tty)
        self.assertIn('python3 "$HOME/test-gnome-production-link.py"', packaged)
        self.assertNotIn('python3 "$RUNNER_TEMP/scripts/test-gnome-production-link.py"', packaged)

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
            'malformed_stderr = malformed.stderr.read() or ""',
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
        self.assertIn('"CreateSession"', driver)
        self.assertIn('"NotifyKeyboardKeycode", "ub"', driver)
        self.assertIn('"Start", "")', driver)
        self.assertIn('"Stop", "")', driver)
        self.assertIn('def close_virtual_keyboard(keyboard):', driver)
        self.assertIn('finally:\n        if owned_keyboard and keyboard is not None:', driver)
        self.assertIn('def _require_mutter_method(', driver)
        self.assertIn('"NotifyKeyboardKeycode", "ub"', driver)
        self.assertNotIn("grabFocus", driver)
        self.assertIn('keyboard_activate(button, frame, identity, "Return", keyboard)', driver)
        self.assertIn('elif not activate(button):', driver)
        self.assertIn('probe_accessibility(desktop, prove_virtual_input=False)', driver)
        self.assertIn('mapped Gtk accessibility probe did not close through its real focused control', driver)
        self.assertIn('wait_state(expander, pyatspi.STATE_EXPANDED, True', driver)
        self.assertIn('node_extents(digest_node)', driver)
        self.assertIn('require_pinned_preview(details)', driver)
        self.assertIn('keyboard_activate(notify_radio, review, review_identity, "Space")', driver)
        self.assertIn('if safe_state(auto_radio).contains(pyatspi.STATE_CHECKED):', driver)
        self.assertIn('actions.doAction(index)', driver)  # cancel keeps the native AT-SPI click path

    def test_cancel_probe_uses_atspi_action_and_real_gio_preflight_uses_exported_api(self):
        driver_path = ROOT / "scripts/test-gnome-production-link.py"
        tree = ast.parse(driver_path.read_text())
        probe = next(node for node in tree.body if isinstance(node, ast.FunctionDef)
                     and node.name == "probe_accessibility")
        calls = [node for node in ast.walk(probe) if isinstance(node, ast.Call)]
        keyboard_calls = [node for node in calls if isinstance(node.func, ast.Name)
                          and node.func.id == "create_virtual_keyboard"]
        self.assertEqual(len(keyboard_calls), 1)
        guarded = any(isinstance(parent, ast.If) and parent.test is not None
                      and isinstance(parent.test, ast.Name) and parent.test.id == "prove_virtual_input"
                      and keyboard_calls[0] in list(ast.walk(parent))
                      for parent in ast.walk(probe))
        self.assertTrue(guarded, "virtual keyboard creation must be conditional on apply-only proof")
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

    def test_mutter_remote_desktop_signature_is_checked_before_real_input(self):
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

    def test_focus_checked_single_tab_then_real_pointer_fallback(self):
        driver_path = ROOT / "scripts/test-gnome-production-link.py"
        tree = ast.parse(driver_path.read_text())
        wanted = {"safe_read", "safe_role", "safe_name", "safe_state", "walk", "showing",
                  "focused", "diagnostics", "keyboard_activate"}
        functions = [node for node in tree.body if isinstance(node, ast.FunctionDef) and node.name in wanted]

        class States:
            def __init__(self, values=()): self.values = set(values)
            def contains(self, value): return value in self.values

        class Atspi:
            ROLE_PUSH_BUTTON = 2
            STATE_SHOWING = "showing"
            STATE_VISIBLE = "visible"
            STATE_ENABLED = "enabled"
            STATE_SENSITIVE = "sensitive"
            STATE_FOCUSED = "focused"

        class Node:
            def __init__(self, name, focused=False):
                self.name, self.role = name, Atspi.ROLE_PUSH_BUTTON
                self.states = States(("showing", "visible", "sensitive", "enabled") +
                                     (("focused",) if focused else ()))
                self.childCount = 0
            def getRole(self): return self.role
            def getRoleName(self): return "push button"
            def getState(self): return self.states
            def queryAction(self): raise AssertionError("key traversal must not invoke AT-SPI actions")
            def queryComponent(self): raise AssertionError("grabFocus must not be called")

        first, target = Node("First"), Node("Target")
        frame = Node("Frame")
        frame.role = 1
        frame.children = [first, target]
        frame.childCount = 2
        frame.getChildAtIndex = lambda index: frame.children[index]
        first.parent, target.parent = frame, frame
        frame.states = States(("showing", "visible"))
        focus = [first]
        emitted = []
        def fake_tap(_keyboard, code):
            emitted.append(code)
            if code == 15:
                focus[0].states = States(("showing", "visible", "sensitive", "enabled"))
                target.states = States(("showing", "visible", "sensitive", "enabled", "focused"))
        clicks = []
        namespace = {"pyatspi": Atspi, "RuntimeError": RuntimeError, "time": time,
                     "safe_read": None, "safe_role": None, "safe_name": None, "safe_state": None,
                     "walk": None, "showing": None, "focused": None, "diagnostics": lambda _f: "fixture tree",
                     "tap_virtual_key": fake_tap, "create_virtual_keyboard": lambda: object(),
                     "close_virtual_keyboard": lambda _k: None,
                     "require_window_focus": lambda _identity: {"bounds": (10, 20, 400, 300), "pointer": (20, 30)},
                     "create_virtual_pointer": lambda: object(), "close_virtual_pointer": lambda _p: None,
                     "compositor_window_call": lambda *_args: {"focused": True, "pointer": (20, 30)},
                     "click_virtual_target": lambda *_args: clicks.append("click")}
        exec(compile(ast.Module(body=functions, type_ignores=[]), str(driver_path), "exec"), namespace)
        namespace["keyboard_activate"](target, frame, ("review", 42), "Return", object())
        self.assertEqual(emitted, [15, 28])
        self.assertEqual([node.name for node in (first, target) if namespace["focused"](node)], ["Target"])

        stuck = Node("Stuck", focused=True)
        stuck_frame = Node("Frame")
        stuck_frame.role = 1
        stuck_frame.children = [stuck, Node("Other")]
        stuck_frame.childCount = 2
        stuck_frame.getChildAtIndex = lambda index: stuck_frame.children[index]
        namespace["keyboard_activate"](stuck_frame.children[1], stuck_frame, ("review", 42), "Space", object())
        self.assertEqual(clicks, ["click"])
        emitted.clear()
        namespace["require_window_focus"] = lambda _identity: (_ for _ in ()).throw(
            RuntimeError("focus refused"))
        with self.assertRaisesRegex(RuntimeError, "focus refused"):
            namespace["keyboard_activate"](target, frame, ("review", 42), "Return", object())
        self.assertEqual(emitted, [], "keyboard events must not be sent after compositor focus refusal")

    def test_compositor_target_uniqueness_pointer_translation_and_focus_refusal(self):
        driver_path = ROOT / "scripts/test-gnome-production-link.py"
        tree = ast.parse(driver_path.read_text())
        functions = [node for node in tree.body if isinstance(node, ast.FunctionDef)
                     and node.name in {"unique_window_target", "pointer_delta", "require_window_focus"}]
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
        self.assertEqual(namespace["pointer_delta"]((100, 50, 400, 300), (150, 100, 40, 20), (120, 90)), (50, 20))
        self.assertEqual(namespace["pointer_delta"]((100, 50, 400, 300), (150, 100, 40, 20), (20, 30)), (150, 80))
        with self.assertRaisesRegex(RuntimeError, "outside the verified compositor window"):
            namespace["pointer_delta"]((100, 50, 400, 300), (490, 100, 40, 20), (120, 90))
        namespace["compositor_window_call"] = lambda *_args: {
            "focused": False, "bounds": (100, 50, 400, 300)}
        with self.assertRaisesRegex(RuntimeError, "did not focus the exact review window"):
            namespace["require_window_focus"](("Review", 77))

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
            'Mutter virtual keyboard activation failed',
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
        self.assertFalse(error_check("Open a canonical extstream://install/github/OWNER/OTHER; no source was changed\n"))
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
        self.assertIn("installLinkApplication().run([System.programInvocationName, ...ARGV]);", app)
        self.assertNotIn("installLinkApplication().run(ARGV);", app)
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
