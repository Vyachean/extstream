#!/usr/bin/env python3
"""Exercise the checked HTTPS bridge in Firefox inside the disposable GNOME guest."""
import importlib.util
import os
import pathlib
import ssl
import re
import subprocess
import sys
import tempfile
import threading
import time
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer

import pyatspi

ROOT = pathlib.Path.home()
DRIVER_PATH = pathlib.Path.home() / "test-gnome-production-link.py"
spec = importlib.util.spec_from_file_location("production_link_driver", DRIVER_PATH)
driver = importlib.util.module_from_spec(spec)
spec.loader.exec_module(driver)


def run(args, **kwargs):
    check = kwargs.pop("check", True)
    return subprocess.run(args, check=check, timeout=kwargs.pop("timeout", 10),
                          capture_output=True, text=True, **kwargs)


def wait_for(predicate, description, seconds=15):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        try:
            value = predicate()
        except (LookupError, OSError):
            value = None
        if value:
            return value
        time.sleep(0.2)
    raise RuntimeError(f"timed out waiting for {description}")


def accessible_browser_frame(desktop, process, profile):
    descendants = firefox_process_tree(process.pid, process.extstream_firefox_executable, profile)
    matches = [frame for frame in driver.windows(desktop) if driver.showing(frame)
               and driver.safe_read(frame, "get_process_id") in descendants]
    if len(matches) > 1:
        raise RuntimeError(f"Firefox launcher PID {process.pid} exposed multiple visible windows")
    return matches[0] if matches else None


def exact_link(frame, label):
    matches = [node for node in driver.walk(frame) if driver.showing(node)
               and driver.safe_role(node) == pyatspi.ROLE_LINK
               and driver.safe_name(node).strip() == label]
    if len(matches) > 1:
        raise RuntimeError(f"accessible link {label!r} is ambiguous ({len(matches)} matches)")
    return matches[0] if matches else None


def firefox_process_tree(root_pid, executable, profile):
    """Resolve wrapper/forked Firefox windows through bounded /proc ancestry."""
    parents = {}
    profile = str(profile)
    executable = str(executable)
    verified = {root_pid}
    for item in pathlib.Path("/proc").iterdir():
        if not item.name.isdigit():
            continue
        try:
            status = (item / "status").read_text()
            match = re.search(r"^PPid:\s+(\d+)$", status, re.MULTILINE)
            pid = int(item.name)
            parents[pid] = int(match.group(1)) if match else 0
            command = (item / "cmdline").read_bytes().replace(b"\0", b" ").decode(errors="replace")
            if profile in command and os.path.realpath(item / "exe") == executable:
                verified.add(pid)
        except OSError:
            continue
    found, frontier = set(verified), list(verified)
    while frontier and len(found) < 256:
        parent = frontier.pop()
        children = [pid for pid, ppid in parents.items() if ppid == parent and pid not in found]
        found.update(children)
        frontier.extend(children)
    return found


class QuietHandler(SimpleHTTPRequestHandler):
    def log_message(self, *_args):
        pass


def make_ca(directory):
    ca_key, ca_cert = directory / "test-ca.key", directory / "test-ca.pem"
    server_key, server_csr, server_cert = (directory / name for name in
                                            ("server.key", "server.csr", "server.pem"))
    ext = directory / "server.ext"
    ext.write_text("subjectAltName=IP:127.0.0.1\nextendedKeyUsage=serverAuth\n")
    run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
         "-subj", "/CN=Extstream Disposable Test CA", "-keyout", str(ca_key), "-out", str(ca_cert)])
    run(["openssl", "req", "-newkey", "rsa:2048", "-nodes", "-subj", "/CN=127.0.0.1",
         "-keyout", str(server_key), "-out", str(server_csr)])
    run(["openssl", "x509", "-req", "-in", str(server_csr), "-CA", str(ca_cert), "-CAkey",
         str(ca_key), "-CAcreateserial", "-days", "1", "-extfile", str(ext), "-out", str(server_cert)])
    return ca_cert, server_key, server_cert


def start_server(directory, key, cert):
    class Handler(QuietHandler):
        def __init__(self, *args, **kwargs):
            super().__init__(*args, directory=str(directory), **kwargs)

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    context = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    context.load_cert_chain(str(cert), str(key))
    server.socket = context.wrap_socket(server.socket, server_side=True)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    return server, f"https://127.0.0.1:{server.server_port}/index.html?repo=Vyachean/gnome-extension-market-quotes"


def firefox_profile(root, ca_cert):
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    profile = root / "firefox-profile"
    profile.mkdir(mode=0o700)
    (profile / "user.js").write_text("\n".join((
        'user_pref("toolkit.telemetry.enabled", false);',
        'user_pref("datareporting.healthreport.uploadEnabled", false);',
        'user_pref("datareporting.policy.dataSubmissionEnabled", false);',
        'user_pref("app.normandy.enabled", false);',
        'user_pref("app.shield.optoutstudies.enabled", false);',
        'user_pref("app.update.enabled", false);',
        'user_pref("extensions.blocklist.enabled", false);',
        'user_pref("browser.newtabpage.activity-stream.telemetry", false);',
        'user_pref("network.captive-portal-service.enabled", false);',
        'user_pref("browser.safebrowsing.provider.mozilla.updateURL", "");',
        'user_pref("browser.safebrowsing.provider.google.updateURL", "");',
        'user_pref("services.settings.server", "http://127.0.0.1:9/v1");',
    )) + "\n")
    run(["certutil", "-N", "-d", f"sql:{profile}", "--empty-password"])
    run(["certutil", "-A", "-d", f"sql:{profile}", "-n", "Extstream disposable HTTPS test CA",
         "-t", "C,,", "-i", str(ca_cert)])
    trust = run(["certutil", "-L", "-d", f"sql:{profile}"])
    if "Extstream disposable HTTPS test CA" not in trust.stdout:
        raise RuntimeError("test CA was not imported into the fresh Firefox NSS profile")
    return profile


def launch_firefox(profile, url):
    executable = pathlib.Path(os.path.realpath("/usr/bin/firefox"))
    if not executable.is_file() or not os.access(executable, os.X_OK):
        raise RuntimeError("could not resolve the packaged Firefox executable")
    process = subprocess.Popen([str(executable), "--no-remote", "--profile", str(profile), url],
                               stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                               stderr=subprocess.DEVNULL, env=dict(os.environ))
    process.extstream_firefox_executable = str(executable)
    return process


def wait_dialog(desktop, expected, seconds=15):
    def find():
        for frame in driver.windows(desktop):
            if driver.showing(frame):
                contents = driver.accessible_text(frame)
                if expected.casefold() in contents.casefold() and any(
                        label in contents.casefold() for label in ("open link", "launch application", "choose application")):
                    return frame
        return None
    return wait_for(find, f"standard external-protocol chooser containing {expected!r}", seconds)


def portal_status():
    output = []
    for unit in ("xdg-desktop-portal.service", "xdg-desktop-portal-gnome.service",
                 "xdg-desktop-portal-gtk.service"):
        result = subprocess.run(["systemctl", "--user", "show", unit, "-p", "LoadState",
                                 "-p", "ActiveState", "-p", "SubState", "-p", "MainPID"],
                                timeout=4, check=False, capture_output=True, text=True)
        output.append(f"{unit}: {result.stdout.strip() or result.stderr.strip()[:400]}")
    journal = subprocess.run(["journalctl", "--user", "-b", "-u", "xdg-desktop-portal.service",
                              "-u", "xdg-desktop-portal-gnome.service", "-u",
                              "xdg-desktop-portal-gtk.service", "-n", "30", "--no-pager", "-o", "cat"],
                             timeout=4, check=False, capture_output=True, text=True)
    output.append("portal journal tail:\n" + journal.stdout[-4000:])
    return "\n".join(output)


def click_button(frame, names, identity):
    matches = [node for node in driver.walk(frame) if driver.showing(node)
               and driver.safe_role(node) == pyatspi.ROLE_PUSH_BUTTON
               and driver.safe_name(node).strip().casefold() in {name.casefold() for name in names}]
    if len(matches) != 1:
        raise RuntimeError(f"expected one Firefox confirmation button from {names!r}; "
                           f"AT-SPI:\n{driver.diagnostics(frame)}")
    driver.activate_compositor_control(matches[0], frame, identity)


def chooser_control_state(frame):
    """Return bounded observable dialog/control state for post-click progress."""
    state = []
    for node in driver.walk(frame):
        if not driver.showing(node):
            continue
        role = driver.safe_role(node)
        name = driver.safe_name(node).strip()
        if name:
            try:
                state_set = driver.safe_state(node)
                state_names = ("showing", "visible", "enabled", "sensitive", "selected",
                               "checked", "focused", "expanded")
                states = tuple(name for name in state_names
                               if hasattr(pyatspi, f"STATE_{name.upper()}")
                               and state_set is not None
                               and state_set.contains(getattr(pyatspi, f"STATE_{name.upper()}")))
            except Exception:
                states = ("<unavailable>",)
            state.append((role, name[:200], states))
        if len(state) >= 100:
            break
    return (driver.safe_name(frame).strip()[:200], tuple(state))


def wait_chooser_change(desktop, previous):
    last_frame = [None]
    def changed():
        frame = wait_dialog(desktop, "extstream", 5)
        last_frame[0] = frame
        current = chooser_control_state(frame)
        return (frame, current) if current != previous else None
    try:
        return wait_for(changed, "observable external-protocol chooser state change", 5)
    except Exception as error:
        native = (driver.diagnostics(last_frame[0])[:6000] if last_frame[0] is not None
                  else "chooser frame unavailable")
        raise RuntimeError("chooser click produced no observable dialog/control change; "
                           f"bounded native controls:\n{native}\nbounded portal status:\n{portal_status()[:4000]}") from error


def complete_external_chooser(desktop):
    """Use the real chooser's application list and confirmation, bounded to three screens."""
    last_activated_choice = None
    for _step in range(3):
        try:
            frame = wait_dialog(desktop, "extstream")
        except Exception as error:
            raise RuntimeError(f"standard external-protocol chooser did not appear; bounded portal status follows:\n{portal_status()}") from error
        pid = driver.safe_read(frame, "get_process_id")
        identity = (driver.safe_name(frame).strip(), pid)
        if not isinstance(pid, int) or pid <= 1:
            raise RuntimeError("external-protocol chooser has no verified live PID")
        keep_handler_nondefault(frame, identity)
        choices = [node for node in driver.walk(frame) if driver.showing(node)
                   and driver.safe_role(node) in (pyatspi.ROLE_LIST_ITEM, pyatspi.ROLE_RADIO_BUTTON,
                                                  pyatspi.ROLE_PUSH_BUTTON)
                  and "extstream" in driver.safe_name(node).casefold()
                  and (driver.safe_role(node), driver.safe_name(node).strip()) != last_activated_choice
                  and not (driver.safe_state(node) is not None
                           and hasattr(pyatspi, "STATE_SELECTED")
                           and driver.safe_state(node).contains(pyatspi.STATE_SELECTED))]
        if choices:
            if len(choices) != 1:
                raise RuntimeError("external-protocol chooser has ambiguous Extstream entries")
            previous = chooser_control_state(frame)
            driver.activate_compositor_control(choices[0], frame, identity)
            last_activated_choice = (driver.safe_role(choices[0]), driver.safe_name(choices[0]).strip())
            wait_chooser_change(desktop, previous)
            continue
        buttons = [node for node in driver.walk(frame) if driver.showing(node)
                   and driver.safe_role(node) == pyatspi.ROLE_PUSH_BUTTON]
        labels = {driver.safe_name(node).strip().casefold(): node for node in buttons}
        if any(label in labels for label in ("open link", "launch application", "open")):
            click_button(frame, {"Open Link", "Launch Application", "Open"}, identity)
            return
        if "choose application" in labels:
            previous = chooser_control_state(frame)
            click_button(frame, {"Choose Application"}, identity)
            wait_chooser_change(desktop, previous)
            continue
        raise RuntimeError(f"unsupported standard external-protocol chooser step: {driver.diagnostics(frame)}")
    raise RuntimeError("standard external-protocol chooser exceeded three bounded steps")


def keep_handler_nondefault(frame, identity):
    candidates = [node for node in driver.walk(frame) if driver.showing(node)
                  and driver.safe_role(node) == pyatspi.ROLE_CHECK_BOX
                  and any(word in driver.safe_name(node).casefold() for word in ("always", "remember"))]
    if len(candidates) > 1:
        raise RuntimeError(f"external-protocol confirmation has ambiguous remember/default controls; "
                           f"AT-SPI:\n{driver.diagnostics(frame)}")
    if not candidates:
        return
    checkbox = candidates[0]
    try:
        checked = driver.safe_state(checkbox).contains(pyatspi.STATE_CHECKED)
    except Exception as error:
        raise RuntimeError(f"could not inspect external-protocol default checkbox: {error}") from error
    if checked:
        driver.activate_compositor_control(checkbox, frame, identity)
        if driver.safe_state(checkbox).contains(pyatspi.STATE_CHECKED):
            raise RuntimeError("could not clear the external-protocol permanent-default checkbox")


def verify_native_review(desktop, uri, expected_repo):
    def find_review():
        for frame in driver.windows(desktop):
            if not driver.showing(frame) or driver.safe_name(frame).strip() != "Extstream":
                continue
            pid = driver.safe_read(frame, "get_process_id")
            if not isinstance(pid, int) or pid <= 1:
                continue
            executable = pathlib.Path.home() / "extstream"
            entrypoint = pathlib.Path(os.environ["XDG_DATA_HOME"]) / "gnome-shell/extensions" / \
                "extstream@vyachean.github.io/install-link-app.js"
            if driver.gjs_owner_matches(pid, executable, entrypoint, uri, driver.process_matches(executable)):
                return frame
        return None
    frame = wait_for(find_review, "canonical Extstream native review from the browser launch", 20)
    details = driver.accessible_text(frame)
    if expected_repo not in details:
        raise RuntimeError(f"native review did not expose canonical repository {expected_repo!r}: {details[:4000]!r}")
    pid = driver.safe_read(frame, "get_process_id")
    owner = run(["gdbus", "call", "--session", "--dest", "org.freedesktop.DBus", "--object-path",
                 "/org/freedesktop/DBus", "--method", "org.freedesktop.DBus.GetNameOwner",
                 "org.vyachean.Extstream.InstallLink"])
    match = re.search(r"'(:[0-9.]+)'", owner.stdout)
    if match is None:
        raise RuntimeError(f"the reviewed native window has no production D-Bus owner: {owner.stdout!r}")
    owner_pid_output = run(["gdbus", "call", "--session", "--dest", "org.freedesktop.DBus",
                            "--object-path", "/org/freedesktop/DBus", "--method",
                            "org.freedesktop.DBus.GetConnectionUnixProcessID", match.group(1)])
    owner_pid_match = re.search(r"uint32\s+(\d+)", owner_pid_output.stdout)
    if owner_pid_match is None or int(owner_pid_match.group(1)) != pid:
        raise RuntimeError(f"D-Bus owner PID did not match exact native review: window={pid!r} "
                           f"owner={owner_pid_output.stdout!r}")
    print(f"Browser native review: title={driver.safe_name(frame)!r} pid="
          f"{pid} canonical={expected_repo!r}")
    if not driver.close_frame(frame):
        raise RuntimeError("could not cancel the actual browser-launched native review through its Close control")
    owner_path = pathlib.Path("/proc") / str(pid)
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline and (owner_path.exists() or
                                           driver.process_matches(pathlib.Path.home() / "extstream")):
        time.sleep(0.1)
    if owner_path.exists() or driver.process_matches(pathlib.Path.home() / "extstream"):
        raise RuntimeError("browser-launched GJS owner or Extstream CLI remained alive after cancellation")
    no_owner = subprocess.run(["gdbus", "call", "--session", "--dest", "org.freedesktop.DBus",
                               "--object-path", "/org/freedesktop/DBus", "--method",
                               "org.freedesktop.DBus.GetNameOwner", "org.vyachean.Extstream.InstallLink"],
                              timeout=3, check=False, capture_output=True, text=True)
    if no_owner.returncode == 0:
        raise RuntimeError(f"browser-launched native D-Bus owner remained after close: {no_owner.stdout!r}")


def main():
    if len(sys.argv) > 1:
        if sys.argv[1:] != ["preflight"]:
            raise RuntimeError("usage: test-gnome-browser-link.py [preflight]")
        if os.environ.get("XDG_SESSION_TYPE") != "wayland" or not os.environ.get("DBUS_SESSION_BUS_ADDRESS"):
            raise RuntimeError("browser test preflight requires the actual PAM Wayland session and user bus")
        if not all((ROOT / "install" / name).is_file() for name in ("index.html", "bridge.js")):
            raise RuntimeError("PAM browser bridge fixture files were not transported into HOME/install")
        if not DRIVER_PATH.is_file() or not pathlib.Path("/usr/bin/firefox").is_file():
            raise RuntimeError("PAM browser driver or packaged Firefox is unavailable")
        if not pathlib.Path("/usr/bin/update-desktop-database").is_file():
            raise RuntimeError("desktop-file-utils was not provisioned in the guest")
        print("Browser fixture PAM transport preflight passed.")
        return
    install_dir = ROOT / "install"
    if not (install_dir / "index.html").is_file() or not (install_dir / "bridge.js").is_file():
        raise RuntimeError("checked HTTPS bridge page and bridge.js were not staged together")
    home = pathlib.Path.home()
    handler = pathlib.Path(os.environ["XDG_DATA_HOME"]) / "applications/extstream-install-link.desktop"
    if not handler.is_file() or handler.is_symlink():
        raise RuntimeError("exact setup-created Extstream URI handler is absent or unsafe")
    before_paths = [
        pathlib.Path(os.environ["XDG_STATE_HOME"]) / "extstream",
        pathlib.Path(os.environ["XDG_DATA_HOME"]) / "gnome-shell/extensions",
        pathlib.Path(os.environ["XDG_DATA_HOME"]) / "gnome-shell/extension-updates",
        pathlib.Path(os.environ["XDG_DATA_HOME"]) / "extstream-companion-install",
    ]
    before = [driver.snapshot(path) for path in before_paths]
    settings_before = run(["gsettings", "list-recursively", "org.gnome.shell"]).stdout
    timer_before = tuple(run(["systemctl", "--user", action, "extstream-check.timer"],
                             check=False).stdout for action in ("is-active", "is-enabled"))
    mime_before = run(["gio", "mime", "x-scheme-handler/extstream"], check=False).stdout
    desktop = pyatspi.Registry.getDesktop(0)
    print("Browser protocol portal services before launch:\n" + portal_status())
    with tempfile.TemporaryDirectory(prefix="extstream-browser-https-") as temporary:
        temp = pathlib.Path(temporary)
        ca, key, cert = make_ca(temp)
        server, url = start_server(install_dir, key, cert)
        profile = firefox_profile(temp, ca)
        firefox = launch_firefox(profile, url)
        try:
            def live_open_link():
                live_frame = accessible_browser_frame(desktop, firefox, profile)
                if live_frame is None:
                    return None
                link = exact_link(live_frame, "Open in Extstream")
                return (live_frame, link) if link is not None else None
            frame, open_link = wait_for(live_open_link, "accessible Open in Extstream link")
            identity = (driver.safe_name(frame).strip(), driver.safe_read(frame, "get_process_id"))
            driver.activate_compositor_control(open_link, frame, identity)
            complete_external_chooser(desktop)
            uri = "extstream://install/github/vyachean/gnome-extension-market-quotes"
            verify_native_review(desktop, uri, "https://github.com/vyachean/gnome-extension-market-quotes")
        finally:
            firefox.terminate()
            try:
                firefox.wait(timeout=4)
            except subprocess.TimeoutExpired:
                firefox.kill()
                firefox.wait(timeout=4)
        after = [driver.snapshot(path) for path in before_paths]
        settings_after = run(["gsettings", "list-recursively", "org.gnome.shell"]).stdout
        timer_after = tuple(run(["systemctl", "--user", action, "extstream-check.timer"],
                                check=False).stdout for action in ("is-active", "is-enabled"))
        mime_after = run(["gio", "mime", "x-scheme-handler/extstream"], check=False).stdout
        if (after, settings_after, timer_after, mime_after) != (before, settings_before, timer_before, mime_before):
            raise RuntimeError("browser-launched review cancellation changed registry/trees/settings/timer")
        print("Browser HTTPS→native cancel preserved Extstream state, Shell settings, and timer.")

        # Verify the fallback with the exact generated handler absent, then restore
        # its exact bytes for the packaged fixture's remaining lifecycle checks.
        saved = temp / "saved-owned-handler.desktop"
        handler_mode = handler.stat().st_mode & 0o7777
        mime_before_fallback = run(["gio", "mime", "x-scheme-handler/extstream"], check=False).stdout
        saved.write_bytes(handler.read_bytes())
        saved.chmod(0o600)
        handler.unlink()
        try:
            update_cache = run(["/usr/bin/update-desktop-database", str(handler.parent)], check=False)
            if update_cache.returncode != 0:
                raise RuntimeError(f"fresh missing-handler MIME cache regeneration failed: {update_cache.stderr[-1000:]!r}")
            fallback_profile = firefox_profile(temp / "fallback-profile", ca)
            fallback = launch_firefox(fallback_profile, url)
            try:
                fallback_frame = wait_for(lambda: accessible_browser_frame(desktop, fallback, fallback_profile),
                                          "fallback Firefox page window")
                command_text = driver.accessible_text(fallback_frame)
                if "extstream install https://github.com/vyachean/gnome-extension-market-quotes" not in command_text:
                    raise RuntimeError(f"fallback page does not expose the exact copyable command: {command_text[:3000]!r}")
                wait_for(lambda: link_if_live(desktop, fallback, fallback_profile, "installation instructions"),
                         "fallback installation instructions link")
                fallback_link = wait_for(lambda: link_if_live(desktop, fallback, fallback_profile, "Open in Extstream"),
                                         "fallback Open in Extstream link")
                live_frame = accessible_browser_frame(desktop, fallback, fallback_profile)
                driver.activate_compositor_control(fallback_link, live_frame,
                                                   (driver.safe_name(live_frame).strip(),
                                                    driver.safe_read(live_frame, "get_process_id")))
                time.sleep(1)
                if driver.process_matches(home / "extstream"):
                    raise RuntimeError("fallback page launched the native handler with its owned desktop entry absent")
                if "extstream install https://github.com/vyachean/gnome-extension-market-quotes" not in driver.accessible_text(live_frame):
                    raise RuntimeError("fallback click did not leave a usable exact copy command visible")
                print("Browser fallback clicked Open with the handler absent; no native launch and exact copy command remains usable.")
            finally:
                fallback.terminate()
                try:
                    fallback.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    fallback.kill()
                    fallback.wait(timeout=4)
        finally:
            handler.write_bytes(saved.read_bytes())
            handler.chmod(handler_mode)
            if handler.read_bytes() != saved.read_bytes() or handler.stat().st_mode & 0o7777 != handler_mode:
                raise RuntimeError("could not restore the exact owned Extstream desktop entry")
            run(["/usr/bin/update-desktop-database", str(handler.parent)])
            mime_after_fallback = run(["gio", "mime", "x-scheme-handler/extstream"], check=False).stdout
            if (mime_after_fallback != mime_before_fallback or
                    "extstream-install-link.desktop" not in mime_after_fallback):
                raise RuntimeError("restored owned desktop entry and regenerated MIME cache did not restore GIO discovery")
            saved.unlink(missing_ok=True)
        server.shutdown()
        server.server_close()


def link_if_live(desktop, process, profile, label):
    frame = accessible_browser_frame(desktop, process, profile)
    return exact_link(frame, label) if frame is not None else None


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        import traceback
        print(f"Browser bridge acceptance failed: {error}", file=sys.stderr)
        traceback.print_exc(file=sys.stderr)
        raise SystemExit(1)
