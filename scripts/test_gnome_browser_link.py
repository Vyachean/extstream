"""Local wire regressions for the disposable Firefox browser observer."""
import ast
import json
import pathlib
import re
import socket
import time
import types
import urllib.parse
import unittest

ROOT = pathlib.Path(__file__).resolve().parents[1]
SOURCE = ROOT / "scripts/test-gnome-browser-link.py"
TREE = ast.parse(SOURCE.read_text())
OBSERVER_NODES = [node for node in TREE.body if isinstance(node, ast.ClassDef)
                 and node.name in {"MarionetteCommandTimeout", "BrowserChromeObserver"}]
OBSERVER_NODES.extend(node for node in TREE.body if isinstance(node, ast.FunctionDef)
                      and node.name == "canonical_fixture_origin")
OBSERVER_NODES.extend(node for node in TREE.body if isinstance(node, ast.FunctionDef)
                      and node.name in {"require_missing_owned_handler", "require_no_extstream_dbus_owner",
                                        "classify_silent_fallback"})


class BrowserLinkObserverTests(unittest.TestCase):
    def setUp(self):
        self.requests = []
        self.element_id = "8a7b6c5d-4e3f-2a19-8b7c-6d5e4f3a2b1c"
        self.observer = self.observer_type.__new__(self.observer_type)
        self.observer._request = self.request

    def request(self, command, payload):
        self.requests.append((command, payload))
        if command == "WebDriver:ExecuteScript":
            script = payload.get("script", "")
            if "privileged Services global unavailable" in script:
                matches = payload.get("args") == [FIXTURE_ORIGIN, EXPECTED_BROWSER_TITLE, FIXTURE_URL]
                return {"value": {"ok": matches, "matches": int(matches), "rows": []}}
            return {"value": {"url": FIXTURE_URL, "count": 1, "visible": True}}
        if command == "WebDriver:FindElement":
            return {"value": {"element-6066-11e4-a52e-4f735466cecf": self.element_id}}
        if command == "WebDriver:GetElementAttribute":
            return {"value": EXPECTED_HREF}
        if command == "WebDriver:GetElementText":
            return {"value": EXPECTED_TEXT}
        return None

    def test_exact_webdriver_wire_identity_and_one_element_pointer_click(self):
        original_request = self.observer._request

        def request(command, payload):
            result = original_request(command, payload)
            if command == "WebDriver:ElementClick":
                self.observer.last_click_timing = (100.0, 100.1)
            return result

        self.observer._request = request
        link = types.SimpleNamespace(role=1, name=EXPECTED_TEXT, visible=True,
                                     states=types.SimpleNamespace(contains=lambda _flag: True))
        click_result = self.observer.click_fixture_link(FIXTURE_URL, link, "Firefox")
        self.assertEqual(click_result, {"element_id": self.element_id, "returned": True})
        commands = [command for command, _payload in self.requests]
        self.assertEqual(commands, [
            "Marionette:SetContext", "WebDriver:ExecuteScript", "Marionette:SetContext",
            "WebDriver:ExecuteScript", "WebDriver:FindElement",
            "WebDriver:GetElementAttribute", "WebDriver:GetElementText",
            "WebDriver:ElementClick", "Marionette:SetContext",
        ])
        self.assertEqual(self.requests[4][1], {"using": "css selector", "value": "#open"})
        self.assertEqual(self.requests[1][1]["args"],
                         [FIXTURE_ORIGIN, EXPECTED_BROWSER_TITLE, FIXTURE_URL])
        self.assertEqual(self.requests[5][1], {"id": self.element_id, "name": "href"})
        self.assertEqual(self.requests[6][1], {"id": self.element_id})
        self.assertEqual(self.requests[7][1], {"id": self.element_id})
        self.assertEqual(commands.count("WebDriver:ElementClick"), 1)
        self.assertNotIn("WebDriver:ExecuteScript", commands[commands.index("WebDriver:ElementClick"):])

    def test_fallback_uses_fresh_marionette_profile_and_same_single_pointer_click(self):
        main = next(node for node in TREE.body if isinstance(node, ast.FunctionDef) and node.name == "main")
        fallback_launches = [node.value for node in ast.walk(main)
                             if isinstance(node, ast.Assign)
                             and any(isinstance(target, ast.Name) and target.id == "fallback"
                                     for target in node.targets)
                             and isinstance(node.value, ast.Call)
                             and isinstance(node.value.func, ast.Name)
                             and node.value.func.id == "launch_firefox"]
        self.assertEqual(len(fallback_launches), 1)
        self.assertEqual(fallback_launches[0].args[0].id, "fallback_profile")
        self.assertTrue(any(keyword.arg == "marionette" and keyword.value.value is True
                            for keyword in fallback_launches[0].keywords))
        main_calls = [node for node in ast.walk(main) if isinstance(node, ast.Call)
                      and isinstance(node.func, ast.Attribute)]
        self.assertTrue(any(node.func.attr == "click_fixture_link"
                            and isinstance(node.func.value, ast.Name)
                            and node.func.value.id == "fallback_observer" for node in main_calls))
        self.assertFalse(any(node.func.attr == "activate_firefox_link"
                             for node in main_calls
                             if any(isinstance(child, ast.Name) and child.id == "fallback"
                                    for child in ast.walk(node))))
        source = SOURCE.read_text()
        self.assertIn('temp / "fallback-profile"', source)
        self.assertIn("fallback_observer.close()", source)
        self.assertIn("stop_firefox(fallback)", source)
        self.assertIn("require_missing_owned_handler()", source)
        self.assertIn('external_protocol_handler_exists("extstream") is not False', source)
        self.assertIn("require_no_extstream_dbus_owner()", source)

    def test_fallback_handler_absence_requires_gio_database_not_to_list_owned_entry(self):
        namespace["run"] = lambda *_args, **_kwargs: types.SimpleNamespace(
            returncode=0, stdout="Registered Applications:\n", stderr="")
        self.assertEqual(namespace["require_missing_owned_handler"](), "Registered Applications:\n")
        namespace["run"] = lambda *_args, **_kwargs: types.SimpleNamespace(
            returncode=0, stdout="extstream-install-link.desktop\n", stderr="")
        with self.assertRaisesRegex(RuntimeError, "GIO still discovers"):
            namespace["require_missing_owned_handler"]()

    def test_firefox_protocol_handler_observer_requires_exact_boolean(self):
        for observed in (False, True, None, "false"):
            with self.subTest(observed=observed):
                self.observer._request = lambda *_args, **_kwargs: {"value": observed}
                if type(observed) is bool:
                    self.assertIs(self.observer.external_protocol_handler_exists(), observed)
                else:
                    with self.assertRaisesRegex(RuntimeError, "unknown state"):
                        self.observer.external_protocol_handler_exists()
        self.observer._request = lambda command, payload: (
            self.requests.append((command, payload)) or {"value": False})
        with self.assertRaisesRegex(RuntimeError, "unexpected scheme"):
            self.observer.external_protocol_handler_exists("https")
        self.observer.external_protocol_handler_exists()
        script = self.requests[-1][1]["script"]
        self.assertIn('Cc["@mozilla.org/uriloader/external-protocol-service;1"]', script)
        self.assertIn("externalProtocolHandlerExists(arguments[0])", script)

    def test_silent_fallback_requires_false_and_every_exact_observation(self):
        classify = namespace["classify_silent_fallback"]
        args = (False, FIXTURE_URL, FIXTURE_URL, True, True, True, True, True)
        self.assertEqual(classify(*args), "silent-no-handler")
        failures = (
            (True, *args[1:]), (None, *args[1:]),
            (False, "https://wrong.test/", *args[2:]),
            (False, FIXTURE_URL, FIXTURE_URL, False, *args[4:]),
            (False, FIXTURE_URL, FIXTURE_URL, True, False, *args[5:]),
            (False, FIXTURE_URL, FIXTURE_URL, True, True, False, *args[6:]),
            (False, FIXTURE_URL, FIXTURE_URL, True, True, True, False, True),
            (False, FIXTURE_URL, FIXTURE_URL, True, True, True, True, False),
        )
        for failure in failures:
            with self.subTest(failure=failure):
                with self.assertRaises(RuntimeError):
                    classify(*failure)

    def test_extstream_dbus_owner_must_be_positively_absent(self):
        namespace["run"] = lambda *_args, **_kwargs: types.SimpleNamespace(
            returncode=0, stdout="':1.44'", stderr="")
        with self.assertRaisesRegex(RuntimeError, "unexpected Extstream D-Bus owner"):
            namespace["require_no_extstream_dbus_owner"]()
        namespace["run"] = lambda *_args, **_kwargs: types.SimpleNamespace(
            returncode=1, stdout="", stderr="org.freedesktop.DBus.Error.NameHasNoOwner")
        self.assertIsNone(namespace["require_no_extstream_dbus_owner"]())
        namespace["run"] = lambda *_args, **_kwargs: types.SimpleNamespace(
            returncode=1, stdout="", stderr="transport unavailable")
        with self.assertRaisesRegex(RuntimeError, "could not positively establish"):
            namespace["require_no_extstream_dbus_owner"]()

    def test_fallback_instruction_check_requires_exact_visible_command_and_link(self):
        observed = {"url": FIXTURE_URL,
                    "command": "extstream install https://github.com/vyachean/gnome-extension-market-quotes",
                    "commandVisible": True, "instructionsCount": 1, "instructionsVisible": True}
        self.observer._request = lambda command, _payload: (
            self.requests.append(command) or {"value": observed})
        self.assertEqual(self.observer.verify_fallback_instructions(FIXTURE_URL), observed)
        self.assertEqual(self.requests, ["Marionette:SetContext", "WebDriver:ExecuteScript",
                                         "Marionette:SetContext"])
        observed["commandVisible"] = False
        self.requests.clear()
        with self.assertRaisesRegex(RuntimeError, "not exact and visibly usable"):
            self.observer.verify_fallback_instructions(FIXTURE_URL)
        self.assertEqual(self.requests[-1], "Marionette:SetContext")

    def test_preflight_rejects_wrong_window_or_missing_services_before_click(self):
        link = types.SimpleNamespace(role=1, name=EXPECTED_TEXT, visible=True,
                                     states=types.SimpleNamespace(contains=lambda _flag: True))
        for failure in ({"ok": False, "matches": 0, "rows": [{"title": "Other", "active": True}]},
                        {"ok": False, "reason": "privileged Services global unavailable"}):
            with self.subTest(failure=failure):
                self.requests.clear()

                def request(command, payload):
                    self.requests.append((command, payload))
                    if command == "WebDriver:ExecuteScript":
                        return {"value": failure}
                    return None

                self.observer._request = request
                with self.assertRaisesRegex(RuntimeError, "preflight failed before click"):
                    self.observer.click_fixture_link(FIXTURE_URL, link, "Firefox")
                self.assertEqual([name for name, _ in self.requests],
                                 ["Marionette:SetContext", "WebDriver:ExecuteScript"])
                self.assertEqual(self.requests[1][1]["args"],
                                 [FIXTURE_ORIGIN, EXPECTED_BROWSER_TITLE, FIXTURE_URL])

    def test_preflight_rejects_wrong_origin(self):
        self.observer._request = self.request
        with self.assertRaisesRegex(RuntimeError, "preflight failed before click"):
            self.observer.preflight("https://wrong.test:4443", EXPECTED_BROWSER_TITLE, FIXTURE_URL)
        self.assertEqual(self.requests[0][1]["args"],
                         ["https://wrong.test:4443", EXPECTED_BROWSER_TITLE, FIXTURE_URL])

    def test_privileged_observers_use_services_global_without_import(self):
        source = SOURCE.read_text()
        self.assertNotIn("Services.sys.mjs", source)
        self.assertIn("typeof Services === \"undefined\"", source)
        self.assertIn("Services.wm.getEnumerator(\"navigator:browser\")", source)

    def test_invalid_live_accessible_link_fails_before_any_webdriver_input(self):
        states = types.SimpleNamespace(contains=lambda _flag: True)
        for link in (None, types.SimpleNamespace(role=0, name=EXPECTED_TEXT, visible=True, states=states),
                     types.SimpleNamespace(role=1, name="Different link", visible=True, states=states),
                     types.SimpleNamespace(role=1, name=EXPECTED_TEXT, visible=False, states=states)):
            with self.subTest(link=link):
                self.requests.clear()
                with self.assertRaisesRegex(RuntimeError, "live exact AT-SPI link"):
                    self.observer.click_fixture_link(FIXTURE_URL, link, "Firefox")
                self.assertEqual(self.requests, [])

    def test_dom_identity_mismatch_never_clicks(self):
        def request(command, payload):
            self.requests.append((command, payload))
            is_preflight = "privileged Services global unavailable" in payload.get("script", "")
            if command == "WebDriver:ExecuteScript" and is_preflight:
                return {"value": {"ok": True, "matches": 1}}
            return {"value": {"url": "https://wrong.test/", "count": 1, "visible": True}}
        self.observer._request = request
        link = types.SimpleNamespace(role=1, name=EXPECTED_TEXT, visible=True,
                                     states=types.SimpleNamespace(contains=lambda _flag: True))
        with self.assertRaisesRegex(RuntimeError, "fixture URL or unique visible"):
            self.observer.click_fixture_link(FIXTURE_URL, link, "Firefox")
        self.assertNotIn("WebDriver:ElementClick", [name for name, _ in self.requests])
        self.assertEqual(self.requests[-1], ("Marionette:SetContext", {"value": "chrome"}))

    def test_duplicate_anchor_wrong_href_or_text_never_clicks(self):
        link = types.SimpleNamespace(role=1, name=EXPECTED_TEXT, visible=True,
                                     states=types.SimpleNamespace(contains=lambda _flag: True))
        for observed, href, text_value in (
                ({"url": FIXTURE_URL, "count": 2, "visible": True}, EXPECTED_HREF, EXPECTED_TEXT),
                ({"url": FIXTURE_URL, "count": 1, "visible": True}, "extstream://install/github/other/repo", EXPECTED_TEXT),
                ({"url": FIXTURE_URL, "count": 1, "visible": True}, EXPECTED_HREF, "Wrong action")):
            with self.subTest(observed=observed, href=href, text_value=text_value):
                self.requests.clear()

                def request(command, payload):
                    self.requests.append((command, payload))
                    if command == "WebDriver:ExecuteScript":
                        if "privileged Services global unavailable" in payload.get("script", ""):
                            return {"value": {"ok": True, "matches": 1}}
                        return {"value": observed}
                    if command == "WebDriver:FindElement":
                        return {"value": {"element-6066-11e4-a52e-4f735466cecf": self.element_id}}
                    if command == "WebDriver:GetElementAttribute":
                        return {"value": href}
                    if command == "WebDriver:GetElementText":
                        return {"value": text_value}
                    return None

                self.observer._request = request
                with self.assertRaises(RuntimeError):
                    self.observer.click_fixture_link(FIXTURE_URL, link, "Firefox")
                self.assertNotIn("WebDriver:ElementClick", [name for name, _ in self.requests])

    def test_malformed_wrappers_element_keys_and_values_never_click(self):
        link = types.SimpleNamespace(role=1, name=EXPECTED_TEXT, visible=True,
                                     states=types.SimpleNamespace(contains=lambda _flag: True))
        malformed = (
            ("WebDriver:FindElement", {"element-6066-11e4-a52e-4f735466cecf": self.element_id}),
            ("WebDriver:FindElement", {"value": {"wrong-key": self.element_id}}),
            ("WebDriver:FindElement", {"value": {"element-6066-11e4-a52e-4f735466cecf": self.element_id,
                                                  "extra": "no"}}),
            ("WebDriver:FindElement", {"value": {"element-6066-11e4-a52e-4f735466cecf": ""}}),
            ("WebDriver:FindElement", {"value": {"element-6066-11e4-a52e-4f735466cecf": 7}}),
            ("WebDriver:GetElementAttribute", EXPECTED_HREF),
            ("WebDriver:GetElementAttribute", {"value": None}),
            ("WebDriver:GetElementText", {"value": EXPECTED_TEXT + " "}),
            ("WebDriver:GetElementText", {"value": [EXPECTED_TEXT]}),
        )
        for bad_command, bad_response in malformed:
            with self.subTest(command=bad_command, response=bad_response):
                self.requests.clear()

                def request(command, payload):
                    self.requests.append((command, payload))
                    if command == "WebDriver:ExecuteScript":
                        if "privileged Services global unavailable" in payload.get("script", ""):
                            return {"value": {"ok": True, "matches": 1}}
                        return {"value": {"url": FIXTURE_URL, "count": 1, "visible": True}}
                    if command == bad_command:
                        return bad_response
                    if command == "WebDriver:FindElement":
                        return {"value": {"element-6066-11e4-a52e-4f735466cecf": self.element_id}}
                    if command == "WebDriver:GetElementAttribute":
                        return {"value": EXPECTED_HREF}
                    if command == "WebDriver:GetElementText":
                        return {"value": EXPECTED_TEXT}
                    return None

                self.observer._request = request
                with self.assertRaises(RuntimeError):
                    self.observer.click_fixture_link(FIXTURE_URL, link, "Firefox")
                self.assertNotIn("WebDriver:ElementClick", [name for name, _ in self.requests])
                self.assertEqual(self.requests[-1], ("Marionette:SetContext", {"value": "chrome"}))

    def test_rpc_deadlines_are_command_specific_and_restore_after_reply(self):
        class FakeSocket:
            def __init__(self):
                self.timeout = 2
                self.deadlines = []

            def gettimeout(self):
                return self.timeout

            def settimeout(self, value):
                self.timeout = value
                self.deadlines.append(value)

            def sendall(self, _payload):
                pass

        connection = FakeSocket()
        self.observer.connection = connection
        self.observer.sequence = 0
        self.observer._read_packet = lambda: [1, 1, None, None]
        namespace["BrowserChromeObserver"]._request(
            self.observer, "WebDriver:ElementClick", {"id": self.element_id})
        self.assertEqual(connection.deadlines, [12, 2])
        self.assertEqual(connection.timeout, 2)

        connection.deadlines.clear()
        self.observer.sequence = 0
        namespace["BrowserChromeObserver"]._request(
            self.observer, "WebDriver:ExecuteScript", {"script": "return 1;"})
        self.assertEqual(connection.deadlines, [2, 2])
        self.assertEqual(connection.timeout, 2)

    def test_click_timeout_captures_state_then_closes_without_another_rpc(self):
        class FakeSocket:
            def __init__(self):
                self.closed = False

            def close(self):
                self.closed = True

        connection = FakeSocket()
        self.observer.connection = connection
        self.requests.clear()

        def request(command, payload):
            self.requests.append((command, payload))
            if command == "WebDriver:ElementClick":
                raise namespace["MarionetteCommandTimeout"](command, 100.0, 112.0)
            if command == "WebDriver:ExecuteScript":
                if "privileged Services global unavailable" in payload.get("script", ""):
                    return {"value": {"ok": True, "matches": 1}}
                return {"value": {"url": FIXTURE_URL, "count": 1, "visible": True}}
            if command == "WebDriver:FindElement":
                return {"value": {"element-6066-11e4-a52e-4f735466cecf": self.element_id}}
            if command == "WebDriver:GetElementAttribute":
                return {"value": EXPECTED_HREF}
            if command == "WebDriver:GetElementText":
                return {"value": EXPECTED_TEXT}
            return None

        self.observer._request = request
        namespace["browser_inventory"] = lambda _desktop: "actual browser and chooser"
        namespace["compositor_inventory"] = lambda: "actual foreground=true"
        output = []
        namespace["print"] = lambda *items: output.append(" ".join(map(str, items)))
        link = types.SimpleNamespace(role=1, name=EXPECTED_TEXT, visible=True,
                                     states=types.SimpleNamespace(contains=lambda _flag: True))
        with self.assertRaises(TimeoutError):
            self.observer.click_fixture_link(FIXTURE_URL, link, "Firefox", desktop=object())
        commands = [command for command, _payload in self.requests]
        self.assertEqual(commands.count("WebDriver:ElementClick"), 1)
        self.assertNotIn("Marionette:SetContext", commands[commands.index("WebDriver:ElementClick"):])
        self.assertTrue(connection.closed)
        self.assertIsNone(self.observer.connection)
        self.assertIn("actual browser and chooser", "\n".join(output))
        self.assertIn("actual foreground=true", "\n".join(output))
        self.assertIn("sent_at=", "\n".join(output))


FIXTURE_URL = "https://127.0.0.1:4443/index.html?repo=Vyachean/gnome-extension-market-quotes"
FIXTURE_ORIGIN = "https://127.0.0.1:4443"
EXPECTED_HREF = "extstream://install/github/vyachean/gnome-extension-market-quotes"
EXPECTED_TEXT = "Open in Extstream"
EXPECTED_BROWSER_TITLE = "Firefox"


class FakeDriver:
    @staticmethod
    def safe_role(node):
        return node.role

    @staticmethod
    def safe_name(node):
        return node.name

    @staticmethod
    def showing(node):
        return node.visible

    @staticmethod
    def safe_state(node):
        return node.states if node is not None else None


namespace = {
    "driver": FakeDriver,
    "pyatspi": types.SimpleNamespace(ROLE_LINK=1, STATE_ENABLED=2, STATE_SENSITIVE=3),
    "urllib": urllib,
    "re": re,
    "json": json,
    "socket": socket,
    "time": time,
    "RuntimeError": RuntimeError,
    "print": lambda *_args: None,
}
module = ast.Module(body=OBSERVER_NODES, type_ignores=[])
exec(compile(module, str(SOURCE), "exec"), namespace)
BrowserLinkObserverTests.observer_type = namespace["BrowserChromeObserver"]


if __name__ == "__main__":
    unittest.main()
