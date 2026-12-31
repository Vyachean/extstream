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

ROOT = pathlib.Path(os.environ["RUNNER_TEMP"])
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
        value = predicate()
        if value:
            return value
        time.sleep(0.2)
    raise RuntimeError(f"timed out waiting for {description}")


def accessible_browser_frame(desktop, pid):
    matches = [frame for frame in driver.windows(desktop) if driver.showing(frame)
               and driver.safe_read(frame, "get_process_id") == pid]
    if len(matches) > 1:
        raise RuntimeError(f"Firefox PID {pid} exposed multiple visible windows")
    return matches[0] if matches else None


def exact_link(frame, label):
    matches = [node for node in driver.walk(frame) if driver.showing(node)
               and driver.safe_role(node) == pyatspi.ROLE_LINK
               and driver.safe_name(node).strip() == label]
    if len(matches) != 1:
        raise RuntimeError(f"expected one accessible {label!r} link, got {len(matches)}")
    return matches[0]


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
    process = subprocess.Popen(["/usr/bin/firefox", "--no-remote", "--profile", str(profile), url],
                               stdin=subprocess.DEVNULL, stdout=subprocess.DEVNULL,
                               stderr=subprocess.DEVNULL, env=dict(os.environ))
    return process


def wait_dialog(desktop, expected):
    def find():
        for frame in driver.windows(desktop):
            if driver.showing(frame):
                contents = driver.accessible_text(frame)
                if expected.casefold() in contents.casefold() and any(
                        label in contents.casefold() for label in ("open link", "launch application", "choose application")):
                    return frame
        return None
    return wait_for(find, f"standard external-protocol chooser containing {expected!r}")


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
            frame = wait_for(lambda: accessible_browser_frame(desktop, firefox.pid), "Firefox page window")
            open_link = wait_for(lambda: exact_link(frame, "Open in Extstream"),
                                 "accessible Open in Extstream link")
            identity = (driver.safe_name(frame).strip(), firefox.pid)
            driver.activate_compositor_control(open_link, frame, identity)
            confirmation = wait_dialog(desktop, "extstream")
            confirm_identity = (driver.safe_name(confirmation).strip(),
                                driver.safe_read(confirmation, "get_process_id"))
            if not isinstance(confirm_identity[1], int) or confirm_identity[1] <= 1:
                raise RuntimeError("external-protocol confirmation has no verified window PID")
            keep_handler_nondefault(confirmation, confirm_identity)
            click_button(confirmation, {"Open Link", "Launch Application", "Choose Application"},
                         confirm_identity)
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
        saved.write_bytes(handler.read_bytes())
        saved.chmod(0o600)
        handler.unlink()
        try:
            fallback_profile = firefox_profile(temp / "fallback-profile", ca)
            fallback = launch_firefox(fallback_profile, url)
            try:
                fallback_frame = wait_for(lambda: accessible_browser_frame(desktop, fallback.pid),
                                          "fallback Firefox page window")
                command_text = driver.accessible_text(fallback_frame)
                if "extstream install https://github.com/vyachean/gnome-extension-market-quotes" not in command_text:
                    raise RuntimeError(f"fallback page does not expose the exact copyable command: {command_text[:3000]!r}")
                exact_link(fallback_frame, "installation instructions")
                if driver.process_matches(home / "extstream"):
                    raise RuntimeError("fallback page launched the native handler with its owned desktop entry absent")
                print("Browser fallback with owned handler absent: the exact copyable command and installation link are visible; no native launch.")
            finally:
                fallback.terminate()
                try:
                    fallback.wait(timeout=4)
                except subprocess.TimeoutExpired:
                    fallback.kill()
                    fallback.wait(timeout=4)
        finally:
            handler.write_bytes(saved.read_bytes())
            handler.chmod(0o644)
            saved.unlink(missing_ok=True)
        server.shutdown()
        server.server_close()


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        import traceback
        print(f"Browser bridge acceptance failed: {error}", file=sys.stderr)
        traceback.print_exc(file=sys.stderr)
        raise SystemExit(1)
