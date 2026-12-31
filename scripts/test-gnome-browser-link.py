#!/usr/bin/env python3
"""Exercise the checked HTTPS bridge in Firefox inside the disposable GNOME guest."""
import importlib.util
import json
import mimetypes
import os
import pathlib
import socket
import ssl
import re
import subprocess
import sys
import tempfile
import threading
import time
import urllib.request
import urllib.parse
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


def bounded_file(path, limit=8192):
    try:
        return pathlib.Path(path).read_bytes()[-limit:].decode(errors="replace")
    except OSError as error:
        return f"<unavailable: {error}>"


def browser_inventory(desktop):
    rows = []
    for node in driver.walk(desktop):
        role = driver.safe_read(node, "getRoleName", "unknown")
        if role not in ("application", "frame", "window"):
            continue
        states = driver.safe_read(node, "getState")
        state_names = ("SHOWING", "VISIBLE", "ENABLED", "SENSITIVE", "ACTIVE", "FOCUSED", "ICONIFIED")
        state_summary = []
        for state_name in state_names:
            flag = getattr(pyatspi, f"STATE_{state_name}", None)
            if flag is not None and states is not None:
                try:
                    if states.contains(flag):
                        state_summary.append(state_name.lower())
                except Exception:
                    state_summary = ["<unavailable>"]
                    break
        rows.append(f"name={driver.safe_name(node)[:120]!r} role={role!r} "
                    f"pid={driver.safe_read(node, 'get_process_id')!r} "
                    f"showing={driver.showing(node)} state={state_summary!r}")
        if len(rows) >= 40:
            rows.append("... AT-SPI inventory truncated")
            break
    return "\n".join(rows) or "<no AT-SPI application/frame nodes>"


def compositor_inventory():
    result = subprocess.run(["ps", "-eo", "pid,ppid,stat,etime,comm,args"], timeout=3,
                            check=False, capture_output=True, text=True)
    rows = [line[:400] for line in result.stdout.splitlines()
            if re.search(r"firefox|gnome-shell|mutter", line, re.I)][:40]
    windows = subprocess.run(["gdbus", "call", "--session", "--dest",
                              "org.vyachean.Extstream.CiInputFixture", "--object-path",
                              "/org/vyachean/Extstream/CiInputFixture", "--method",
                              "org.vyachean.Extstream.CiInputFixture.ListWindows"],
                             timeout=3, check=False, capture_output=True, text=True)
    return ("GNOME compositor windows (title, PID, frame rect): "
            f"status={windows.returncode} output={windows.stdout[-6000:]!r} "
            f"error={windows.stderr[-500:]!r}\nprocesses:\n" +
            ("\n".join(rows) or "<no compositor/browser process rows>"))


def verify_fixture_https(url, ca_cert, directory, expected_files=None):
    context = ssl.create_default_context(cafile=str(ca_cert))
    context.verify_flags |= ssl.VERIFY_X509_STRICT
    observed = {}
    for name in ("index.html", "bridge.js"):
        path = pathlib.Path(directory) / name
        request_url = re.sub(r"/index\.html(?:\?.*)?$", f"/{name}", url)
        with urllib.request.urlopen(request_url, context=context, timeout=5) as response:
            body = response.read(1_048_577)
            mime = response.headers.get_content_type()
            expected = (expected_files or {}).get(name, path.read_bytes())
            expected_mime = mimetypes.guess_type(str(path))[0]
            if len(body) > 1_048_576 or body != expected or mime != expected_mime:
                raise RuntimeError(f"HTTPS fixture mismatch for {name}: status={response.status} "
                                   f"mime={mime!r} expected_mime={expected_mime!r} "
                                   f"bytes={len(body)} expected_bytes={len(expected)}")
            observed[name] = (response.status, mime, len(body))
    host, port = urllib.parse.urlparse(url).hostname, urllib.parse.urlparse(url).port
    for label, negative_context, server_name in (
            ("unknown CA", ssl.create_default_context(), host),
            ("wrong hostname", context, "127.0.0.2")):
        try:
            with socket.create_connection((host, port), timeout=3) as connection:
                with negative_context.wrap_socket(connection, server_hostname=server_name):
                    raise RuntimeError(f"strict TLS accepted {label} for the test endpoint")
        except ssl.SSLCertVerificationError:
            pass
    return observed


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


def link_is_focused(frame, label):
    """Read focus from a newly acquired exact link proxy, never compare proxy identity."""
    link = exact_link(frame, label)
    if link is None:
        return None
    states = driver.safe_state(link)
    try:
        required = (pyatspi.STATE_SHOWING, pyatspi.STATE_VISIBLE,
                    pyatspi.STATE_ENABLED, pyatspi.STATE_SENSITIVE, pyatspi.STATE_FOCUSED)
        return link if states is not None and all(states.contains(flag) for flag in required) else None
    except Exception:
        return None


def focus_firefox_link(desktop, process, profile, identity, keyboard, label="Open in Extstream"):
    """Focus the exact live link, with bounded foreground Tab traversal if grabFocus fails."""
    frame = accessible_browser_frame(desktop, process, profile)
    if frame is None or (driver.safe_name(frame).strip(), driver.safe_read(frame, "get_process_id")) != identity:
        raise RuntimeError("verified Firefox frame disappeared before link focus")
    link = exact_link(frame, label)
    if link is None:
        raise RuntimeError(f"exact showing Firefox link {label!r} disappeared before focus")
    states = driver.safe_state(link)
    required = (pyatspi.STATE_SHOWING, pyatspi.STATE_VISIBLE,
                pyatspi.STATE_ENABLED, pyatspi.STATE_SENSITIVE)
    try:
        if states is None or any(not states.contains(flag) for flag in required):
            raise RuntimeError(f"fresh exact Firefox link {label!r} is not showing/enabled/sensitive")
    except Exception as error:
        raise RuntimeError(f"fresh exact Firefox link {label!r} has unreadable or invalid state: {error}") from error
    attempts = []
    try:
        component = link.queryComponent()
        focus_result = component.grabFocus()
        attempts.append(f"grabFocus={focus_result!r}")
    except Exception as error:
        attempts.append(f"grabFocus_error={str(error)[:180]!r}")

    def focused_live_link():
        current_frame = accessible_browser_frame(desktop, process, profile)
        if current_frame is None:
            return None
        current_identity = (driver.safe_name(current_frame).strip(),
                            driver.safe_read(current_frame, "get_process_id"))
        if current_identity != identity:
            return None
        focused_nodes = []
        for node in driver.walk(current_frame):
            try:
                states = driver.safe_state(node)
                if states is not None and states.contains(pyatspi.STATE_FOCUSED):
                    focused_nodes.append((driver.safe_role(node), driver.safe_name(node).strip()))
            except Exception:
                continue
        exact = link_is_focused(current_frame, label)
        return (exact, focused_nodes) if exact is not None else None

    try:
        focused = wait_for(focused_live_link, "fresh exact Firefox link focused state", 1)
    except RuntimeError:
        focused = None
    if focused is not None:
        print(f"Firefox focus chain={attempts!r} focused_nodes={focused[1]!r} "
              f"result=exact-link-focused title={identity[0]!r} pid={identity[1]}")
        return

    for step in range(16):
        # Shift+Tab is a complete, real key chord; every traversal step is
        # followed by fresh frame, exact-link and focused-state reads.
        backward = step >= 8
        if backward:
            driver.send_virtual_key(keyboard, 42, True)
        driver.tap_virtual_key(keyboard, 15)  # evdev KEY_TAB
        if backward:
            driver.send_virtual_key(keyboard, 42, False)
        try:
            focused = wait_for(focused_live_link, "fresh exact Firefox link focused state", 0.5)
        except RuntimeError:
            focused = None
        attempts.append(f"{'Shift+Tab' if backward else 'Tab'}[{step % 8 + 1}]="
                        f"{'exact-link-focused' if focused is not None else 'other/no-focused-link'}")
        if focused is not None:
            print(f"Firefox focus chain={attempts!r} focused_nodes={focused[1]!r} result=exact-link-focused "
                  f"title={identity[0]!r} pid={identity[1]}")
            return
    raise RuntimeError(f"bounded Firefox focus traversal could not resolve the exact focused link; "
                       f"focus chain={attempts!r}")


def activate_firefox_link(desktop, frame, link, process, profile):
    """Focus and activate the exact link through verified Mutter foreground keyboard input."""
    if exact_link(frame, "Open in Extstream") is None:
        raise RuntimeError("Firefox Open in Extstream link is no longer the unique showing accessible link")
    states = driver.safe_state(link)
    required = (pyatspi.STATE_SHOWING, pyatspi.STATE_VISIBLE,
                pyatspi.STATE_ENABLED, pyatspi.STATE_SENSITIVE)
    if states is None or any(not states.contains(flag) for flag in required):
        raise RuntimeError("Firefox Open in Extstream link is not showing, enabled, and sensitive")
    pid = driver.safe_read(frame, "get_process_id")
    descendants = firefox_process_tree(process.pid, process.extstream_firefox_executable, profile)
    if pid not in descendants:
        raise RuntimeError(f"accessible Firefox frame PID {pid!r} is outside the verified profile process tree")
    identity = (driver.safe_name(frame).strip(), pid)
    driver.require_window_focus(identity)
    action_names = []
    try:
        actions = link.queryAction()
        action_names = [actions.getName(index).strip() for index in range(actions.nActions)]
    except Exception:
        pass
    print(f"Firefox link activation diagnostics: action_count={len(action_names)} "
          f"actions={action_names!r} title={identity[0]!r} pid={pid}")
    keyboard = driver.create_virtual_keyboard()
    try:
        focus_firefox_link(desktop, process, profile, identity, keyboard)
        # Reacquire all identities after focus; never trust the original proxy.
        live_frame = accessible_browser_frame(desktop, process, profile)
        if live_frame is None or (driver.safe_name(live_frame).strip(),
                                  driver.safe_read(live_frame, "get_process_id")) != identity:
            raise RuntimeError("verified Firefox frame changed before final keyboard activation")
        if link_is_focused(live_frame, "Open in Extstream") is None:
            raise RuntimeError("refusing Enter because the exact fresh Firefox link is not focused")
        driver.require_window_focus(identity)
        # Confirm exact focus after the foreground check and before the sole Enter.
        live_frame = accessible_browser_frame(desktop, process, profile)
        if live_frame is None or (driver.safe_name(live_frame).strip(),
                                  driver.safe_read(live_frame, "get_process_id")) != identity or \
                link_is_focused(live_frame, "Open in Extstream") is None:
            raise RuntimeError("refusing Enter because exact link focus changed before activation")
        driver.tap_virtual_key(keyboard, 28)  # exactly one evdev KEY_ENTER
    finally:
        driver.close_virtual_keyboard(keyboard)
    print(f"Firefox user action path=Mutter KEY_ENTER title={identity[0]!r} pid={pid} "
          "fresh_exact_link_focused=True enter_count=1")


def chooser_candidates(desktop):
    """Return actual showing chooser dialogs or explicitly titled chooser frames."""
    found = []
    seen = set()
    for node in driver.walk(desktop):
        role = driver.safe_role(node)
        title = driver.safe_name(node).strip().casefold()
        if not driver.showing(node):
            continue
        if role != pyatspi.ROLE_DIALOG and not (
                role == pyatspi.ROLE_FRAME and any(token in title for token in
                                                   ("open link", "launch application", "choose application"))):
            continue
        # Avoid returning generic parent windows whose descendants happen to
        # contain chooser text. Controls are searched only below this boundary.
        key = (driver.safe_read(node, "get_process_id"), title, role)
        if key not in seen:
            seen.add(key)
            found.append(node)
    return found


def observe_prompt_after_click(desktop, observer, browser_identity, expected_origin, seconds=5):
    """Boundedly inspect Firefox chrome and AT-SPI after the single WebDriver click."""
    deadline = time.monotonic() + seconds
    authority = None
    accessible = []
    while True:
        try:
            authority = observer.observe(expected_origin, browser_identity[0])
        except Exception as error:
            authority = {"observerError": str(error)[:400]}
        accessible = chooser_candidates(desktop)
        accessible_identity = [(driver.safe_name(node), driver.safe_read(node, "get_process_id"),
                                driver.safe_read(node, "getRoleName")) for node in accessible[:12]]
        print(f"Firefox post-click prompt observation: browser_title={browser_identity[0]!r} "
              f"browser_pid={browser_identity[1]!r} chrome={authority!r} "
              f"atspi={accessible_identity!r}")
        if (isinstance(authority, dict) and authority.get("matchCount") == 1
                and authority.get("prompt", "").strip().casefold() ==
                "allow this site to open the extstream link with extstream?") or accessible:
            return authority, accessible
        if time.monotonic() >= deadline:
            return authority, accessible
        time.sleep(0.2)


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
    requests = []
    request_lock = threading.Lock()

    def log_message(self, *_args):
        fmt, *args = _args
        path = self.path.split("?", 1)[0]
        if path not in ("/index.html", "/bridge.js"):
            path = "<non-fixture-path>"
        try:
            detail = fmt % tuple(args)
        except (TypeError, ValueError):
            detail = f"{fmt} {args!r}"
        with self.request_lock:
            self.requests.append(f"{path} {detail}"[:300])
            del self.requests[:-100]


def make_ca(directory):
    ca_key, ca_cert = directory / "test-ca.key", directory / "test-ca.pem"
    server_key, server_csr, server_cert = (directory / name for name in
                                            ("server.key", "server.csr", "server.pem"))
    ca_config, leaf_config = directory / "ca.cnf", directory / "leaf.cnf"
    ext = directory / "server.ext"
    ca_config.write_text("\n".join(("[ req ]", "prompt = no", "distinguished_name = dn",
        "x509_extensions = v3_ca", "[ dn ]", "CN = Extstream Disposable Test CA", "[ v3_ca ]",
        "basicConstraints = critical,CA:TRUE,pathlen:0", "keyUsage = critical,keyCertSign,cRLSign",
        "subjectKeyIdentifier = hash", "")))
    leaf_config.write_text("\n".join(("[ req ]", "prompt = no", "distinguished_name = dn",
        "[ dn ]", "CN = 127.0.0.1", "")))
    ext.write_text("\n".join(("[ server_cert ]", "basicConstraints = critical,CA:FALSE",
        "keyUsage = critical,digitalSignature,keyEncipherment", "extendedKeyUsage = serverAuth",
        "subjectKeyIdentifier = hash", "authorityKeyIdentifier = keyid,issuer",
        "subjectAltName = IP:127.0.0.1", "")))
    run(["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-days", "1",
         "-config", str(ca_config), "-extensions", "v3_ca", "-keyout", str(ca_key), "-out", str(ca_cert)])
    run(["openssl", "req", "-new", "-newkey", "rsa:2048", "-nodes", "-config", str(leaf_config),
         "-keyout", str(server_key), "-out", str(server_csr)])
    run(["openssl", "x509", "-req", "-in", str(server_csr), "-CA", str(ca_cert), "-CAkey",
         str(ca_key), "-CAcreateserial", "-days", "1", "-extfile", str(ext),
         "-extensions", "server_cert", "-out", str(server_cert)])
    run(["openssl", "verify", "-x509_strict", "-purpose", "sslserver", "-verify_ip", "127.0.0.1",
         "-CAfile", str(ca_cert), str(server_cert)])
    return ca_cert, server_key, server_cert


def start_server(directory, key, cert):
    with QuietHandler.request_lock:
        QuietHandler.requests.clear()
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


def canonical_fixture_origin(url):
    """Return the validated HTTPS origin used by the controlled browser fixture."""
    try:
        parts = urllib.parse.urlsplit(url)
        port = parts.port
    except (AttributeError, ValueError) as error:
        raise RuntimeError("invalid HTTPS fixture URL for Firefox permission origin") from error
    if (parts.scheme != "https" or parts.hostname != "127.0.0.1" or not parts.netloc
            or parts.username is not None or parts.password is not None or parts.fragment
            or port is None or not 1 <= port <= 65535 or parts.path != "/index.html"
            or parts.query != "repo=Vyachean/gnome-extension-market-quotes"):
        raise RuntimeError("invalid HTTPS fixture URL for Firefox permission origin")
    return f"{parts.scheme}://{parts.netloc}"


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
        'user_pref("browser.newtabpage.activity-stream.telemetry", false);',
        'user_pref("browser.aboutwelcome.enabled", false);',
        'user_pref("browser.startup.homepage_override.mstone", "ignore");',
        'user_pref("accessibility.force_disabled", -1);',
    )) + "\n")
    run(["certutil", "-N", "-d", f"sql:{profile}", "--empty-password"])
    run(["certutil", "-A", "-d", f"sql:{profile}", "-n", "Extstream disposable HTTPS test CA",
         "-t", "C,,", "-i", str(ca_cert)])
    trust = run(["certutil", "-L", "-d", f"sql:{profile}"])
    if "Extstream disposable HTTPS test CA" not in trust.stdout:
        raise RuntimeError("test CA was not imported into the fresh Firefox NSS profile")
    return profile


def launch_firefox(profile, url, *, marionette=False):
    executable = pathlib.Path(os.path.realpath("/usr/bin/firefox"))
    if not executable.is_file() or not os.access(executable, os.X_OK):
        raise RuntimeError("could not resolve the packaged Firefox executable")
    stdout_path, stderr_path = profile.parent / "firefox.stdout.log", profile.parent / "firefox.stderr.log"
    stdout_file, stderr_file = stdout_path.open("wb"), stderr_path.open("wb")
    env = dict(os.environ)
    env["MOZ_ACCESSIBILITY_ATK2"] = "1"
    env["MOZ_ENABLE_WAYLAND"] = "1"
    env.pop("MOZ_REMOTE_ALLOW_SYSTEM_ACCESS", None)
    command = [str(executable), "--no-remote"]
    if marionette:
        marionette_port = 2828
        port_socket = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
        try:
            port_socket.bind(("127.0.0.1", marionette_port))
        except OSError as error:
            port_socket.close()
            raise RuntimeError("Firefox Marionette loopback port 2828 is already occupied") from error
        port_socket.close()
        command.append("--marionette")
        env["MOZ_REMOTE_ALLOW_SYSTEM_ACCESS"] = "1"
    command.extend(("--profile", str(profile), url))
    process = subprocess.Popen(command,
                               stdin=subprocess.DEVNULL, stdout=stdout_file,
                               stderr=stderr_file, env=env, close_fds=True)
    process.extstream_firefox_executable = str(executable)
    process.extstream_firefox_profile = str(profile)
    if marionette:
        process.extstream_marionette_port = marionette_port
    process.extstream_stdout_path, process.extstream_stderr_path = stdout_path, stderr_path
    process.extstream_stdout_file, process.extstream_stderr_file = stdout_file, stderr_file
    return process


class MarionetteCommandTimeout(TimeoutError):
    """A command deadline expired after the request may have reached Firefox."""

    def __init__(self, command, sent_at, timed_out_at):
        super().__init__(f"Marionette command {command} timed out")
        self.command = command
        self.sent_at = sent_at
        self.timed_out_at = timed_out_at


class BrowserChromeObserver:
    """Small test-only Marionette client, restricted to this guest's loopback."""
    OBSERVE = r'''((expectedOrigin, expectedBrowserTitle) => {
      if (typeof Services === "undefined") return {observerError: "privileged Services global unavailable"};
      const dialogURI = "chrome://mozapps/content/handling/permissionDialog.xhtml";
      const browserWindows = [];
      const windows = Services.wm.getEnumerator("navigator:browser");
      while (windows.hasMoreElements()) {
        const candidate = windows.getNext();
        if (candidate.gBrowser?.selectedBrowser && candidate.gBrowser?.selectedTab) {
          browserWindows.push(candidate);
        }
      }
      const matches = [];
      for (const browserWindow of browserWindows) {
        const selectedBrowser = browserWindow.gBrowser.selectedBrowser;
        // Observe existing state only; getTabDialogBox can create UI state.
        const box = selectedBrowser.tabDialogBox;
        const manager = box?.getTabDialogManager?.();
        // SubDialogManager owns active SubDialog instances in _dialogs.
        // Check the known frame/document shape instead of assuming a top-level window.
        if (!Array.isArray(manager?._dialogs)) continue;
        for (const subDialog of manager._dialogs) {
          const frame = subDialog?._frame;
          const document = frame?.contentDocument;
          if (document?.documentURI === dialogURI) {
            matches.push({browserWindow, document, frame});
          }
        }
      }
      // Older Firefox may use a real standalone prompt window. Accept only an
      // actual top-level document with the exact URI, and retain its owner.
      const standalone = Services.wm.getEnumerator(null);
      while (standalone.hasMoreElements()) {
        const candidate = standalone.getNext();
        // Validate the exact trusted chrome document before reading its window args.
        if (candidate.document?.documentURI === dialogURI && !browserWindows.includes(candidate)) {
          const args = candidate.arguments?.[0]?.wrappedJSObject || candidate.arguments?.[0];
          const owner = args?.browsingContext?.topChromeWindow;
          if (owner?.gBrowser?.selectedBrowser) {
            matches.push({browserWindow: owner, document: candidate.document, frame: null});
          }
        }
      }
      if (matches.length !== 1) return {matchCount: matches.length};
      const {browserWindow, document} = matches[0];
      const dialog = document.querySelector("dialog");
      const button = dialog?.getButton("accept");
      const remember = document.querySelector("input#remember[type=checkbox]");
      const rememberLabel = document.querySelector("#remember-label");
      const prompt = document.querySelector("#description")?.textContent?.trim() || "";
      const active = Services.focus.activeWindow;
      const focused = document.activeElement;
      return {
        uri: document.documentURI,
        matchCount: matches.length,
        browserWindowTitle: browserWindow.document?.title || "",
        browserWindowIsExpected: browserWindow.document?.title === expectedBrowserTitle &&
          browserWindow.gBrowser?.selectedBrowser?.currentURI?.prePath === expectedOrigin,
        prompt,
        rememberLabel: rememberLabel?.textContent?.trim() || "",
        rememberChecked: !!remember?.checked,
        buttonLabel: button?.label || button?.getAttribute("label") || button?.textContent?.trim() || "",
        buttonDisabled: !button || !!button.disabled || dialog?.getAttribute("buttondisabledaccept") === "true",
        delayMs: Services.prefs.getIntPref("security.dialog_enable_delay"),
        activeWindowTitle: active?.document?.title || "",
        activeIsBrowser: active === browserWindow,
        documentHasFocus: document.hasFocus(),
        focusedId: focused?.id || "",
        focusedLabel: focused?.label || focused?.getAttribute?.("label") || ""
      };
    })'''

    def __init__(self, process):
        self.port = process.extstream_marionette_port
        self.connection = None
        self.sequence = 0
        deadline = time.monotonic() + 10
        while time.monotonic() < deadline:
            if process.poll() is not None:
                raise RuntimeError(f"Firefox exited before Marionette readiness: {process.returncode}")
            try:
                self.connection = socket.create_connection(("127.0.0.1", self.port), timeout=0.5)
                self.connection.settimeout(2)
                if self.connection.getpeername()[0] != "127.0.0.1":
                    raise RuntimeError("Marionette peer was not loopback")
                if self.connection.getsockname()[0] != "127.0.0.1":
                    raise RuntimeError("Marionette local endpoint was not loopback")
                hello = self._read_packet()
                if hello.get("applicationType") != "gecko" or hello.get("marionetteProtocol") != 3:
                    raise RuntimeError(f"unexpected Marionette greeting: {hello!r}")
                self._start_session(process)
                self._request("Marionette:SetContext", {"value": "content"})
                return
            except (OSError, TimeoutError):
                if self.connection is not None:
                    self.connection.close()
                    self.connection = None
                time.sleep(0.1)
            except Exception:
                if self.connection is not None:
                    self.connection.close()
                    self.connection = None
                raise
        raise RuntimeError("Firefox Marionette did not become ready on loopback")

    def _start_session(self, process):
        capabilities = {"unhandledPromptBehavior": "ignore"}
        result = self._request("WebDriver:NewSession", capabilities)
        if not isinstance(result, dict) or not isinstance(result.get("sessionId"), str) or not result["sessionId"]:
            raise RuntimeError(f"Marionette returned an invalid session: {result!r}")
        returned = result.get("capabilities")
        if not isinstance(returned, dict):
            raise RuntimeError("Marionette session omitted returned capabilities")
        process_id = returned.get("moz:processID")
        if process_id is not None:
            if isinstance(process_id, bool) or not isinstance(process_id, int):
                raise RuntimeError("Marionette returned an invalid moz:processID")
            profile = process.extstream_firefox_profile
            allowed = firefox_process_tree(process.pid, process.extstream_firefox_executable, profile)
            if process_id not in allowed:
                raise RuntimeError("Marionette moz:processID is outside the disposable Firefox process tree")
        returned_profile = returned.get("moz:profile")
        if returned_profile is not None:
            expected_profile = os.path.realpath(process.extstream_firefox_profile)
            if not isinstance(returned_profile, str) or os.path.realpath(returned_profile) != expected_profile:
                raise RuntimeError("Marionette moz:profile does not match the disposable Firefox profile")
        self.session_id = result["sessionId"]
        self.capabilities = returned

    def _read_exact(self, count):
        data = bytearray()
        while len(data) < count:
            deadline = getattr(self, "_request_deadline", None)
            if deadline is not None:
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    raise socket.timeout("Marionette command deadline expired")
                self.connection.settimeout(remaining)
            chunk = self.connection.recv(count - len(data))
            if not chunk:
                raise RuntimeError("Marionette closed its loopback connection")
            data.extend(chunk)
        return bytes(data)

    def _read_packet(self):
        prefix = bytearray()
        while len(prefix) <= 5:
            char = self._read_exact(1)
            if char == b":":
                break
            if char < b"0" or char > b"9":
                raise RuntimeError("Marionette packet length prefix is not ASCII decimal")
            prefix.extend(char)
        else:
            raise RuntimeError("Marionette packet length prefix exceeds bounds")
        if not prefix:
            raise RuntimeError("Marionette packet length prefix is empty")
        size = int(prefix)
        if size < 2 or size > 65536:
            raise RuntimeError(f"Marionette packet size is outside bounds: {size}")
        return json.loads(self._read_exact(size).decode("utf-8"))

    def _request(self, name, parameters):
        self.sequence += 1
        payload = json.dumps([0, self.sequence, name, parameters], separators=(",", ":")).encode("utf-8")
        if len(payload) > 65536:
            raise RuntimeError("Marionette request exceeded its size bound")
        previous_timeout = self.connection.gettimeout()
        command_timeout = 12 if name == "WebDriver:ElementClick" else 2
        sent_at = time.time()
        self._request_deadline = time.monotonic() + command_timeout
        timed_out = False
        try:
            self.connection.settimeout(command_timeout)
            self.connection.sendall(str(len(payload)).encode("ascii") + b":" + payload)
            response = self._read_packet()
        except (socket.timeout, TimeoutError) as error:
            timed_out = True
            raise MarionetteCommandTimeout(name, sent_at, time.time()) from error
        finally:
            self._request_deadline = None
            # After an in-flight timeout the caller must close this socket. Do not
            # touch it again or put another command on the outstanding sequence.
            if not timed_out:
                self.connection.settimeout(previous_timeout)
        received_at = time.time()
        if name == "WebDriver:ElementClick":
            self.last_click_timing = (sent_at, received_at)
        if not isinstance(response, list) or len(response) != 4 or response[0] != 1 or response[1] != self.sequence:
            raise RuntimeError(f"unexpected Marionette response for {name}: {response!r}")
        if response[2] is not None:
            raise RuntimeError(f"Marionette command {name} failed: {response[2]!r}")
        return response[3]

    @staticmethod
    def _wrapped_value(response, command):
        if not isinstance(response, dict) or set(response) != {"value"}:
            detail = repr(response)[:240]
            raise RuntimeError(f"Marionette {command} returned a malformed value wrapper: {detail}")
        return response["value"]

    def observe(self, expected_origin, expected_browser_title):
        result = self._request("WebDriver:ExecuteScript", {
            "script": f"return {self.OBSERVE}(arguments[0], arguments[1]);",
            "args": [expected_origin, expected_browser_title], "sandbox": "default",
            "newSandbox": True, "scriptTimeout": 1000,
        })
        return self._wrapped_value(result, "WebDriver:ExecuteScript")

    def navigate_fixture(self, url):
        """Navigate only to the exact bounded controlled HTTPS fixture in content context."""
        try:
            canonical_fixture_origin(url)
        except RuntimeError as error:
            raise RuntimeError("refusing non-fixture Marionette navigation") from error
        self._request("Marionette:SetContext", {"value": "content"})
        self._request("WebDriver:Navigate", {"url": url})
        result = self._request("WebDriver:ExecuteScript", {
            "script": "return window.location.href;", "args": [], "sandbox": "default",
            "newSandbox": True, "scriptTimeout": 1000,
        })
        current_url = self._wrapped_value(result, "WebDriver:ExecuteScript")
        if current_url != url:
            raise RuntimeError("WebDriver did not remain on the exact controlled HTTPS fixture URL")
        self._request("Marionette:SetContext", {"value": "chrome"})

    def current_url(self):
        """Read the selected content URL from the active disposable session."""
        self._request("Marionette:SetContext", {"value": "content"})
        try:
            result = self._request("WebDriver:ExecuteScript", {
                "script": "return window.location.href;", "args": [], "sandbox": "default",
                "newSandbox": True, "scriptTimeout": 1000,
            })
            return self._wrapped_value(result, "WebDriver:ExecuteScript")
        finally:
            self._request("Marionette:SetContext", {"value": "chrome"})

    def back_to_fixture(self, url, expected_browser_title):
        """Use one ordinary browser Back only after a verified Firefox error page."""
        if self.current_url() == url:
            raise RuntimeError("refusing browser Back while the exact HTTPS fixture is still selected")
        current = self.current_url()
        if not isinstance(current, str) or not current.startswith("about:neterror?"):
            raise RuntimeError(f"refusing browser Back from an unverified protocol error page: {current!r}")
        self._request("Marionette:SetContext", {"value": "content"})
        try:
            result = self._request("WebDriver:ExecuteScript", {
                "script": "return document.body?.innerText || '';", "args": [], "sandbox": "default",
                "newSandbox": True, "scriptTimeout": 1000,
            })
            error_text = self._wrapped_value(result, "WebDriver:ExecuteScript")
            if not isinstance(error_text, str) or "extstream" not in error_text.casefold():
                raise RuntimeError("Firefox protocol error page did not identify the extstream scheme")
            self._request("WebDriver:Back", {})
        finally:
            self._request("Marionette:SetContext", {"value": "chrome"})
        wait_for(lambda: self.current_url() == url, "ordinary Back to the exact HTTPS fixture", 5)
        self.preflight(canonical_fixture_origin(url), expected_browser_title, url)

    def verify_fallback_instructions(self, url):
        """Require the exact copy command and installation link to be visibly rendered."""
        self._request("Marionette:SetContext", {"value": "content"})
        try:
            result = self._request("WebDriver:ExecuteScript", {
                "script": """return (() => {
                  const commandLine = document.querySelector('#command-line');
                  const command = document.querySelector('#command');
                  const instructions = [...document.querySelectorAll('a')].filter(a =>
                    a.textContent.trim() === 'installation instructions' &&
                    a.href === 'https://github.com/Vyachean/extstream#install');
                  const visible = e => !!e && !e.hidden && getComputedStyle(e).display !== 'none' &&
                    getComputedStyle(e).visibility !== 'hidden' && e.getClientRects().length > 0;
                  return {url: location.href, command: command?.textContent || '',
                    commandVisible: visible(commandLine) && visible(command),
                    instructionsCount: instructions.length,
                    instructionsVisible: instructions.length === 1 && visible(instructions[0])};
                })();""", "args": [], "sandbox": "default", "newSandbox": True,
                "scriptTimeout": 1000,
            })
            value = self._wrapped_value(result, "WebDriver:ExecuteScript")
        finally:
            self._request("Marionette:SetContext", {"value": "chrome"})
        expected = "extstream install https://github.com/vyachean/gnome-extension-market-quotes"
        if value != {"url": url, "command": expected, "commandVisible": True,
                     "instructionsCount": 1, "instructionsVisible": True}:
            raise RuntimeError(f"fallback command/instructions are not exact and visibly usable: {value!r}")
        return value

    def click_fixture_link(self, url, live_accessible_link, expected_browser_title, desktop=None):
        """Verify the fixture's real link and perform one WebDriver pointer click."""
        expected_href = "extstream://install/github/vyachean/gnome-extension-market-quotes"
        expected_text = "Open in Extstream"
        states = driver.safe_state(live_accessible_link)
        if live_accessible_link is None or driver.safe_role(live_accessible_link) != pyatspi.ROLE_LINK \
                or driver.safe_name(live_accessible_link).strip() != expected_text \
                or not driver.showing(live_accessible_link) or states is None \
                or not states.contains(pyatspi.STATE_ENABLED) \
                or not states.contains(pyatspi.STATE_SENSITIVE):
            raise RuntimeError("refusing WebDriver click without the live exact AT-SPI link")
        click_timed_out = False
        try:
            origin = canonical_fixture_origin(url)
        except RuntimeError as error:
            raise RuntimeError("refusing WebDriver click for a non-fixture HTTPS URL") from error
        self._request("Marionette:SetContext", {"value": "chrome"})
        self.preflight(origin, expected_browser_title, url)
        self._request("Marionette:SetContext", {"value": "content"})
        try:
            observed = self._request("WebDriver:ExecuteScript", {
                "script": """return {url: location.href, count: document.querySelectorAll('#open').length,
                  visible: (() => { const a = document.querySelector('#open'); if (!a) return false;
                    const s = getComputedStyle(a), r = a.getClientRects();
                    return s.visibility !== 'hidden' && s.display !== 'none' && r.length > 0; })()};""",
                "args": [], "sandbox": "default", "newSandbox": True, "scriptTimeout": 1000,
            })
            observed = self._wrapped_value(observed, "WebDriver:ExecuteScript")
            if observed != {"url": url, "count": 1, "visible": True}:
                raise RuntimeError(f"fixture URL or unique visible #open anchor mismatch: {observed!r}")
            found_response = self._request("WebDriver:FindElement", {
                "using": "css selector", "value": "#open"})
            found = self._wrapped_value(found_response, "WebDriver:FindElement")
            element_key = "element-6066-11e4-a52e-4f735466cecf"
            if not isinstance(found, dict) or set(found) != {element_key}:
                detail = repr(found)[:240]
                raise RuntimeError(f"WebDriver returned an invalid #open element identity: {detail}")
            element_id = found[element_key]
            if not isinstance(element_id, str) or not re.fullmatch(
                    r"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}",
                    element_id):
                raise RuntimeError(f"WebDriver returned an invalid element UUID: {repr(element_id)[:160]}")
            href = self._wrapped_value(
                self._request("WebDriver:GetElementAttribute", {"id": element_id, "name": "href"}),
                "WebDriver:GetElementAttribute")
            text_value = self._wrapped_value(
                self._request("WebDriver:GetElementText", {"id": element_id}), "WebDriver:GetElementText")
            if not isinstance(href, str) or not isinstance(text_value, str) \
                    or href != expected_href or text_value != expected_text:
                raise RuntimeError(f"WebDriver #open identity mismatch: href={repr(href)[:240]} "
                                   f"text={repr(text_value)[:240]}")
            print(f"Firefox WebDriver link identity: fixture_url={url!r} href={href!r} "
                  f"text={text_value!r} accessible_name={driver.safe_name(live_accessible_link)!r} "
                  f"element_id={element_id!r}")
            try:
                self._request("WebDriver:ElementClick", {"id": element_id})
            except MarionetteCommandTimeout as error:
                if error.command != "WebDriver:ElementClick":
                    raise
                click_timed_out = True
                sent = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(error.sent_at))
                timed_out = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(error.timed_out_at))
                try:
                    atspi = browser_inventory(desktop) if desktop is not None else "<desktop unavailable>"
                except Exception as diagnostic_error:
                    atspi = f"<AT-SPI inventory failed: {str(diagnostic_error)[:400]}>"
                try:
                    foreground = compositor_inventory()
                except Exception as diagnostic_error:
                    foreground = f"<foreground/compositor inventory failed: {str(diagnostic_error)[:400]}>"
                print(f"Firefox WebDriver:ElementClick timed out: sent_at={sent!r} timeout_at={timed_out!r}; "
                      "actual pre-cleanup read-only state follows\n"
                      f"AT-SPI browser/chooser inventory:\n{atspi}\n"
                      f"Foreground/compositor inventory:\n{foreground}")
                if self.connection is not None:
                    self.connection.close()
                    self.connection = None
                raise
            sent_at, received_at = self.last_click_timing
            sent = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(sent_at))
            received = time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime(received_at))
            print(f"Firefox WebDriver:ElementClick timing: sent_at={sent!r} reply_at={received!r}")
            print(f"Firefox user action path=WebDriver:ElementClick element_id={element_id!r} "
                  "pointer_click_count=1 javascript_click=False")
            click_result = {"element_id": element_id, "returned": True}
        finally:
            if not click_timed_out:
                self._request("Marionette:SetContext", {"value": "chrome"})
        return click_result

    def preflight(self, expected_origin, expected_browser_title, expected_url):
        """Require exact active chrome window and selected fixture page before input."""
        result = self._request("WebDriver:ExecuteScript", {
            "script": """return (() => {
              if (typeof Services === "undefined") return {ok:false, reason:"privileged Services global unavailable"};
              const active = Services.focus.activeWindow;
              const rows = [], e = Services.wm.getEnumerator("navigator:browser");
              while (e.hasMoreElements() && rows.length < 20) {
                const w = e.getNext(), b = w.gBrowser?.selectedBrowser;
                if (!b) continue;
                rows.push({title:w.document?.title || "", selectedURI:b.currentURI?.spec || "",
                  selectedOrigin:b.currentURI?.prePath || "", active:w === active});
              }
              const matches = rows.filter(r => r.title === arguments[1] && r.selectedURI === arguments[2]
                && r.selectedOrigin === arguments[0] && r.active);
              return {ok:matches.length === 1, matches:matches.length, rows};
            })();""",
            "args": [expected_origin, expected_browser_title, expected_url],
            "sandbox": "default", "newSandbox": True, "scriptTimeout": 1000,
        })
        value = self._wrapped_value(result, "WebDriver:ExecuteScript")
        if not isinstance(value, dict) or value.get("ok") is not True or value.get("matches") != 1:
            raise RuntimeError(f"Firefox chrome preflight failed before click: {value!r}")
        return value

    def chrome_inventory(self):
        """Return a bounded, read-only inventory after the click if no chooser appeared."""
        result = self._request("WebDriver:ExecuteScript", {
            "script": """if (typeof Services === "undefined") throw new Error("privileged Services global unavailable");
              return (() => { const rows = [], e = Services.wm.getEnumerator(null);
              while (e.hasMoreElements() && rows.length < 40) { const w = e.getNext();
                const d = w.document, b = w.gBrowser?.selectedBrowser;
                const box = b?.tabDialogBox, manager = box?.getTabDialogManager?.();
                const dialogs = Array.isArray(manager?._dialogs) ? manager._dialogs.map(x => ({
                  uri: x?._frame?.contentDocument?.documentURI || '',
                  text: (x?._frame?.contentDocument?.body?.textContent || '').trim().slice(0, 300)
                })).slice(0, 8) : [];
                rows.push({title: d?.title || '', uri: d?.documentURI || '',
                  selectedURI: b?.currentURI?.spec || '', dialogs}); }
              return rows; })();""",
            "args": [], "sandbox": "default", "newSandbox": True, "scriptTimeout": 1000,
        })
        return self._wrapped_value(result, "WebDriver:ExecuteScript")

    def external_protocol_handler_exists(self, scheme="extstream"):
        """Read Firefox's authoritative protocol-handler state in browser chrome."""
        if scheme != "extstream":
            raise RuntimeError("refusing protocol-handler inspection for an unexpected scheme")
        result = self._request("WebDriver:ExecuteScript", {
            "script": """if (typeof Cc === "undefined" || typeof Ci === "undefined")
                throw new Error("Firefox chrome component registry unavailable");
              const service = Cc["@mozilla.org/uriloader/external-protocol-service;1"]
                .getService(Ci.nsIExternalProtocolService);
              return service.externalProtocolHandlerExists(arguments[0]);""",
            "args": [scheme], "sandbox": "default", "newSandbox": True, "scriptTimeout": 1000,
        })
        value = self._wrapped_value(result, "WebDriver:ExecuteScript")
        if type(value) is not bool:
            raise RuntimeError(f"Firefox externalProtocolHandlerExists returned unknown state: {value!r}")
        return value

    def protocol_warning_inventory(self):
        """Read only bounded Firefox console warnings mentioning this protocol, when exposed."""
        result = self._request("WebDriver:ExecuteScript", {
            "script": """try {
              const service = Cc["@mozilla.org/consoleservice;1"].getService(Ci.nsIConsoleService);
              const messages = service.getMessageArray();
              return messages.slice(-100).map(m => String(m.message || ""))
                .filter(s => /extstream|unknown protocol/i.test(s)).slice(-10).map(s => s.slice(0, 500));
            } catch (e) { return {unavailable: String(e).slice(0, 240)}; }""",
            "args": [], "sandbox": "default", "newSandbox": True, "scriptTimeout": 1000,
        })
        return self._wrapped_value(result, "WebDriver:ExecuteScript")

    def close(self):
        if self.connection is None:
            return
        try:
            self._request("WebDriver:DeleteSession", {})
        finally:
            self.connection.close()
            self.connection = None


def stop_firefox(process):
    if process.poll() is None:
        process.terminate()
        try:
            process.wait(timeout=4)
        except subprocess.TimeoutExpired:
            process.kill()
            process.wait(timeout=4)
    for attr in ("extstream_stdout_file", "extstream_stderr_file"):
        stream = getattr(process, attr, None)
        if stream is not None:
            stream.close()


def wait_for_browser_launch(desktop, process, profile, seconds=45):
    deadline = time.monotonic() + seconds
    while time.monotonic() < deadline:
        status = process.poll()
        if status is not None:
            raise RuntimeError(f"Firefox exited during native launch with status {status}")
        frame = accessible_browser_frame(desktop, process, profile)
        if frame is not None:
            return frame
        time.sleep(0.2)
    raise RuntimeError(f"no profile-bound Firefox window after {seconds}s")


def wait_for_open_link(desktop, process, profile, seconds=30):
    def find():
        status = process.poll()
        if status is not None:
            raise RuntimeError(f"Firefox exited during document/JS readiness with status {status}")
        frame = accessible_browser_frame(desktop, process, profile)
        if frame is None:
            return None
        link = exact_link(frame, "Open in Extstream")
        return (frame, link) if link is not None else None
    return wait_for(find, "profile-bound accessible Open in Extstream link", seconds)


def browser_failure(stage, desktop, process, profile):
    status = process.poll()
    descendants = firefox_process_tree(process.pid, process.extstream_firefox_executable, profile)
    matching = [frame for frame in driver.windows(desktop)
                if driver.safe_read(frame, "get_process_id") in descendants]
    tree = "\n--- profile-bound Firefox frame ---\n".join(driver.diagnostics(frame) for frame in matching[:2])
    requests = "\n".join(QuietHandler.requests[-40:]) or "<no fixture HTTP requests>"
    return (f"Firefox stage={stage!r} launcher_pid={process.pid} executable={process.extstream_firefox_executable!r} "
            f"descendants={sorted(descendants)[:80]!r} exit_status={status!r} profile={str(profile)!r}\n"
            f"stderr tail:\n{bounded_file(process.extstream_stderr_path)}\nstdout tail:\n{bounded_file(process.extstream_stdout_path)}\n"
            f"fixture HTTP requests:\n{requests}\nAT-SPI applications/frames:\n{browser_inventory(desktop)}\n"
            f"compositor process inventory:\n{compositor_inventory()}\nmatching frame tree:\n"
            f"{tree[:10000] or '<no profile-bound Firefox frame>'}\n{portal_status()}"
            + driver.capture_atspi_failure())


def wait_dialog(desktop, expected, seconds=15):
    def find():
        for frame in chooser_candidates(desktop):
            contents = driver.accessible_text(frame)
            if expected.casefold() in contents.casefold() and any(
                    label in contents.casefold() for label in ("open link", "launch application", "choose application")):
                return frame
        return None
    return wait_for(find, f"standard external-protocol chooser containing {expected!r}", seconds)


def actionable(node):
    """Require fresh showing controls to report enabled and sensitive where AT-SPI exposes those states."""
    states = driver.safe_state(node)
    if states is None:
        return False
    try:
        for name in ("STATE_ENABLED", "STATE_SENSITIVE"):
            flag = getattr(pyatspi, name, None)
            if flag is not None and not states.contains(flag):
                return False
        return True
    except Exception:
        return False


def state_names(node):
    """Return bounded fresh AT-SPI state names for permission diagnostics."""
    states = driver.safe_state(node)
    if states is None:
        return ("<unavailable>",)
    names = ("showing", "visible", "enabled", "sensitive", "checked", "focused")
    result = []
    for name in names:
        flag = getattr(pyatspi, f"STATE_{name.upper()}", None)
        if flag is None:
            continue
        try:
            if states.contains(flag):
                result.append(name)
        except Exception:
            return ("<unavailable>",)
    return tuple(result)


def permission_focus_chain(frame):
    chain = []
    for node in driver.walk(frame):
        if not driver.showing(node):
            continue
        states = state_names(node)
        if "focused" in states:
            chain.append((driver.safe_role(node), driver.safe_name(node).strip()[:160]))
    return chain[:20]


def focus_permission_dialog(frame, identity, reacquire):
    """Focus a safe actual dialog control without activating or changing consent."""
    cancels = [node for node in driver.walk(frame) if driver.showing(node)
               and driver.safe_role(node) == pyatspi.ROLE_PUSH_BUTTON
               and driver.safe_name(node).strip().casefold() == "cancel"]
    if len(cancels) != 1:
        raise RuntimeError(f"permission dialog has {len(cancels)} exact Cancel focus controls")
    foreground = driver.compositor_window_call("InspectWindow", *identity)
    if not foreground["focused"]:
        raise RuntimeError(f"verified Firefox parent lost compositor foreground before dialog focus: {foreground!r}")
    focus_attempt = ""
    try:
        result = cancels[0].queryComponent().grabFocus()
        focus_attempt = f"grabFocus={result!r}"
    except Exception as error:
        focus_attempt = f"grabFocus_error={str(error)[:180]!r}"

    def cancel_is_focused():
        fresh_frame = reacquire()
        if fresh_frame is None:
            return None, []
        chain = permission_focus_chain(fresh_frame)
        return (fresh_frame if any(name.casefold() == "cancel" for _role, name in chain) else None), chain

    focused_frame, chain = cancel_is_focused()
    if focused_frame is None:
        keyboard = driver.create_virtual_keyboard()
        traversal = []
        try:
            for index in range(8):
                foreground = driver.compositor_window_call("InspectWindow", *identity)
                if not foreground["focused"]:
                    raise RuntimeError(f"Firefox parent lost foreground during safe dialog focus traversal: {foreground!r}")
                driver.tap_virtual_key(keyboard, 15)  # one real user-equivalent Tab
                focused_frame, chain = cancel_is_focused()
                traversal.append((index + 1, tuple(chain)))
                if focused_frame is not None:
                    break
        finally:
            driver.close_virtual_keyboard(keyboard)
        if focused_frame is None:
            raise RuntimeError(f"safe permission Cancel focus not observed; {focus_attempt}; "
                               f"bounded Tab observations={traversal!r}")
    return chain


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
    owner = subprocess.run(["gdbus", "call", "--session", "--dest", "org.freedesktop.DBus",
                            "--object-path", "/org/freedesktop/DBus", "--method",
                            "org.freedesktop.DBus.GetNameOwner", "org.freedesktop.portal.Desktop"],
                           timeout=3, check=False, capture_output=True, text=True)
    output.append(f"portal bus owner status={owner.returncode} output={owner.stdout[-600:]!r} "
                  f"error={owner.stderr[-400:]!r}")
    if owner.returncode == 0:
        interface = subprocess.run(["gdbus", "introspect", "--session", "--dest",
                                    "org.freedesktop.portal.Desktop", "--object-path",
                                    "/org/freedesktop/portal/desktop"], timeout=4, check=False,
                                   capture_output=True, text=True)
        lines = [line for line in interface.stdout.splitlines()
                 if "OpenURI" in line or "org.freedesktop.portal.OpenURI" in line][:20]
        output.append(f"portal OpenURI introspection status={interface.returncode} "
                      f"interface_lines={lines!r} error={interface.stderr[-400:]!r}")
    return "\n".join(output)


def click_button(frame, names, identity):
    matches = [node for node in driver.walk(frame) if driver.showing(node)
               and actionable(node)
               and driver.safe_role(node) == pyatspi.ROLE_PUSH_BUTTON
               and driver.safe_name(node).strip().casefold() in {name.casefold() for name in names}]
    if len(matches) != 1:
        raise RuntimeError(f"expected one Firefox confirmation button from {names!r}; "
                           f"AT-SPI:\n{driver.diagnostics(frame)}")
    activate_chooser_control(matches[0], frame, identity)


def activate_chooser_control(node, frame, identity):
    """Use the real AT-SPI native action when available, otherwise verified input."""
    try:
        actions = node.queryAction()
        supported = [index for index in range(actions.nActions)
                     if actions.getName(index).strip().casefold() in ("click", "activate", "press")]
    except Exception:
        supported = []
    if len(supported) > 1:
        raise RuntimeError(f"chooser control exposes ambiguous activation actions: {supported!r}")
    if supported:
        result = actions.doAction(supported[0])
        if result is not True:
            raise RuntimeError(f"chooser AT-SPI activation action returned failure: {result!r}")
        return
    info = driver.require_window_focus(identity)
    try:
        # Determine whether real extents exist before attempting a pointer
        # event. Once input is sent, never retry via a second input path.
        driver.global_control_extents(frame, node, info)
    except Exception as extent_error:
        keyboard_activate_chooser_control(node, frame, identity, extent_error)
        return
    driver.activate_compositor_control(node, frame, identity)


def keyboard_activate_chooser_control(node, frame, identity, pointer_error=None):
    """Use real foreground keyboard input when an exact chooser control has no usable action/extents."""
    target_role, target_name = driver.safe_role(node), driver.safe_name(node).strip()
    if not target_name:
        raise RuntimeError("refusing keyboard activation of an unnamed chooser control")

    def current_target():
        candidates = [candidate for candidate in driver.walk(frame) if driver.showing(candidate)
                      and driver.safe_role(candidate) == target_role
                      and driver.safe_name(candidate).strip() == target_name]
        if len(candidates) != 1:
            return None, candidates
        candidate = candidates[0]
        states = driver.safe_state(candidate)
        try:
            focused = states is not None and states.contains(pyatspi.STATE_FOCUSED)
        except Exception:
            focused = False
        return (candidate if focused else None), candidates

    driver.require_window_focus(identity)
    try:
        node.queryComponent().grabFocus()
    except Exception:
        pass
    focused, candidates = current_target()
    keyboard = None
    try:
        if focused is None:
            keyboard = driver.create_virtual_keyboard()
            for step in range(12):
                driver.tap_virtual_key(keyboard, 15)  # evdev KEY_TAB
                focused, candidates = current_target()
                if focused is not None:
                    break
        if focused is None or len(candidates) != 1:
            raise RuntimeError(f"exact chooser control never became focused after bounded traversal; "
                               f"role={target_role!r} name={target_name!r} matches={len(candidates)}")
        driver.require_window_focus(identity)
        focused, candidates = current_target()
        if focused is None or len(candidates) != 1:
            raise RuntimeError("refusing chooser Enter because exact fresh control focus changed")
        if keyboard is None:
            keyboard = driver.create_virtual_keyboard()
        driver.tap_virtual_key(keyboard, 28)  # one explicit Enter after exact focus
        print(f"Chooser keyboard consent title={identity[0]!r} pid={identity[1]} "
              f"role={target_role!r} name={target_name!r} enter_count=1")
    except Exception as error:
        raise RuntimeError(f"chooser control input failed after pointer path: {str(pointer_error)[:220]}; "
                           f"keyboard path: {str(error)[:400]}") from error
    finally:
        if keyboard is not None:
            driver.close_virtual_keyboard(keyboard)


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


def wait_final_chooser_transition(desktop, frame, previous):
    """Require the explicit Open consent to change controls or close the chooser."""
    def changed():
        for candidate in chooser_candidates(desktop):
            if (driver.safe_read(candidate, "get_process_id") == driver.safe_read(frame, "get_process_id")
                    and driver.safe_name(candidate).strip() == driver.safe_name(frame).strip()):
                current = chooser_control_state(candidate)
                return (candidate, current) if current != previous else None
        return (None, "chooser closed")
    try:
        return wait_for(changed, "observable chooser transition after explicit Open consent", 8)
    except Exception as error:
        raise RuntimeError("explicit chooser Open action produced no observable state change or dismissal; "
                           f"AT-SPI:\n{driver.diagnostics(frame)}") from error


def wait_firefox_permission(desktop, browser_identity, process, profile, expected_origin,
                            permission_identity, observer, seconds=10):
    """Wait for Firefox's exact transient site permission and an enabled Open Link control."""
    expected_prompt = "allow this site to open the extstream link with extstream?"
    expected_remember = f"always allow {expected_origin} to open extstream links".casefold()
    def find():
        browser_pids = firefox_process_tree(process.pid, process.extstream_firefox_executable, profile)
        matches = []
        for frame in chooser_candidates(desktop):
            pid = driver.safe_read(frame, "get_process_id")
            if pid not in browser_pids:
                continue
            title = driver.safe_name(frame).strip()
            # Firefox exposes the nested XUL dialog URI as its AT-SPI name. Do
            # not confuse that URI with the Mutter browser window identity.
            if ("chrome://mozapps/content/handling/permissiondialog.xhtml" not in title.casefold()
                    or (title, pid) != permission_identity):
                continue
            visible_nodes = [node for node in driver.walk(frame) if driver.showing(node)]
            labels = [node for node in visible_nodes
                      if driver.safe_role(node) in (pyatspi.ROLE_LABEL, pyatspi.ROLE_TEXT)
                      and driver.safe_name(node).strip().casefold() == expected_prompt]
            buttons = [node for node in visible_nodes
                       if driver.safe_role(node) == pyatspi.ROLE_PUSH_BUTTON
                       and driver.safe_name(node).strip().casefold() == "open link"]
            cancels = [node for node in visible_nodes
                       if driver.safe_role(node) == pyatspi.ROLE_PUSH_BUTTON
                       and driver.safe_name(node).strip().casefold() == "cancel"]
            remembers = [node for node in visible_nodes
                         if driver.safe_role(node) == pyatspi.ROLE_CHECK_BOX
                         and driver.safe_name(node).strip().casefold() == expected_remember]
            if len(labels) != 1 or len(buttons) != 1 or len(remembers) != 1 or len(cancels) != 1:
                actual_labels = [driver.safe_name(node).strip()[:240] for node in visible_nodes
                                 if driver.safe_role(node) == pyatspi.ROLE_CHECK_BOX][:5]
                raise RuntimeError(
                    "Firefox permission dialog control counts mismatch "
                    f"(exact prompt labels={len(labels)}, Open Link push buttons={len(buttons)}, "
                    f"exact-origin remember checkboxes={len(remembers)}, Cancel push buttons={len(cancels)}; "
                    "expected 1 each; "
                    f"expected checkbox label={expected_remember[:240]!r}; "
                    f"actual checkbox labels={actual_labels!r}): "
                    + driver.diagnostics(frame))
            try:
                if driver.safe_state(remembers[0]).contains(pyatspi.STATE_CHECKED):
                    raise RuntimeError("Firefox permission dialog unexpectedly has permanent permission checked")
            except RuntimeError:
                raise
            except Exception as error:
                raise RuntimeError(f"cannot verify Firefox remember checkbox state: {error}") from error
            return frame, buttons[0], remembers[0], cancels[0], pid
        return None

    # Read the real XUL control and focus owner in browser chrome. AT-SPI can
    # lag Gecko's disabled property; it is diagnostic only for that case.
    foreground = driver.require_window_focus(browser_identity)
    try:
        initial = wait_for(find, "same exact Firefox permission dialog before focus setup", seconds)
    except Exception as error:
        raise RuntimeError("exact Firefox permission dialog was not available for focus setup; "
                           f"cause={str(error)[:400]}; AT-SPI={browser_inventory(desktop)}") from error
    if initial is None:
        raise RuntimeError("exact Firefox permission dialog disappeared before focus setup")
    frame, _button, _remember, _cancel, pid = initial
    started = time.monotonic()
    last_observation = "<no dialog observation>"
    while True:
        fresh = find()
        if fresh is None:
            raise RuntimeError("exact Firefox permission dialog disappeared during enable delay")
        frame, button, remember, _cancel, pid = fresh
        authority = observer.observe(expected_origin, browser_identity[0])
        if not isinstance(authority, dict):
            raise RuntimeError("Firefox browser-chrome observation is missing for the exact permission dialog")
        if (authority.get("uri") != "chrome://mozapps/content/handling/permissionDialog.xhtml"
                or authority.get("prompt", "").strip().casefold() != expected_prompt
                or authority.get("rememberLabel", "").strip().casefold() != expected_remember
                or authority.get("buttonLabel", "").strip().casefold() != "open link"
                or authority.get("matchCount") != 1
                or authority.get("browserWindowIsExpected") is not True
                or authority.get("rememberChecked") is not False
                or type(authority.get("delayMs")) is not int
                or not 0 <= authority["delayMs"] <= 5000):
            raise RuntimeError(f"Firefox browser-chrome identity/focus observation mismatch: {authority!r}")
        foreground = driver.compositor_window_call("InspectWindow", *browser_identity)
        focus_chain = permission_focus_chain(frame)
        button_states = state_names(button)
        remember_states = state_names(remember)
        last_observation = (f"elapsed={time.monotonic() - started:.2f}s "
                            f"button_states={button_states!r} remember_states={remember_states!r} "
                            f"gecko_disabled={authority['buttonDisabled']!r} "
                            f"gecko_active_is_browser={authority['activeIsBrowser']!r} "
                            f"gecko_document_has_focus={authority['documentHasFocus']!r} "
                            f"gecko_active_title={authority['activeWindowTitle'][:160]!r} "
                            f"gecko_focused={authority['focusedId'][:100]!r}/{authority['focusedLabel'][:160]!r} "
                            f"normal_enable_delay_ms={authority['delayMs']} "
                            f"compositor_foreground={foreground!r} dialog_focus_chain={focus_chain!r}")
        if not foreground["focused"] or not authority["activeIsBrowser"] or not authority["documentHasFocus"]:
            raise RuntimeError("Firefox permission dialog lost verified browser foreground/focus; " + last_observation)
        normal_delay_elapsed = time.monotonic() - started >= authority["delayMs"] / 1000
        if not authority["buttonDisabled"] and normal_delay_elapsed:
            break
        if time.monotonic() - started >= seconds:
            raise RuntimeError("Firefox's actual Open Link control stayed disabled after the normal delay; "
                               "no verified other-window transition was available; "
                               f"browser_identity={browser_identity!r}; {last_observation}; "
                               f"AT-SPI={browser_inventory(desktop)}")
        time.sleep(0.2)
    browser_pids = firefox_process_tree(process.pid, process.extstream_firefox_executable, profile)
    if pid not in browser_pids:
        raise RuntimeError("Firefox permission dialog PID left the verified profile process tree")
    # Reacquire the frame and button immediately before input. The original
    # proxies may have become stale during Firefox's security delay.
    fresh = find()
    authority = observer.observe(expected_origin, browser_identity[0])
    if (fresh is None or fresh[4] != pid or not isinstance(authority, dict)
            or authority.get("uri") != "chrome://mozapps/content/handling/permissionDialog.xhtml"
            or not isinstance(authority.get("prompt"), str)
            or authority["prompt"].strip().casefold() != expected_prompt
            or not isinstance(authority.get("rememberLabel"), str)
            or authority["rememberLabel"].strip().casefold() != expected_remember
            or not isinstance(authority.get("buttonLabel"), str)
            or authority["buttonLabel"].strip().casefold() != "open link"
            or authority.get("matchCount") != 1
            or authority.get("browserWindowIsExpected") is not True
            or authority.get("rememberChecked") is not False
            or authority.get("buttonDisabled") is not False):
        raise RuntimeError("Firefox permission identity or actual enabled Open Link state changed before consent")
    foreground = driver.compositor_window_call("InspectWindow", *browser_identity)
    final_focus_chain = permission_focus_chain(fresh[0])
    if not foreground["focused"] or not authority.get("activeIsBrowser") or not authority.get("documentHasFocus"):
        raise RuntimeError("Firefox foreground/dialog focus changed before the single consent; "
                           f"compositor_foreground={foreground!r} dialog_focus_chain={final_focus_chain!r}")
    elapsed = time.monotonic() - started
    atspi_actionable = actionable(fresh[1])
    print(f"Firefox permission enabled observation elapsed={elapsed:.2f}s focus_recovery=not-attempted "
          f"authoritative_disabled={authority['buttonDisabled']!r} atspi_actionable={atspi_actionable!r} "
          f"button_states={state_names(fresh[1])!r} remember_states={state_names(fresh[2])!r} "
          f"compositor_foreground={foreground!r} dialog_focus_chain={final_focus_chain!r} "
          f"consent_ready=True")
    return fresh[0], fresh[1], atspi_actionable


def portal_service_pids():
    pids = set()
    owner = subprocess.run(["gdbus", "call", "--session", "--dest", "org.freedesktop.DBus",
                            "--object-path", "/org/freedesktop/DBus", "--method",
                            "org.freedesktop.DBus.GetNameOwner", "org.freedesktop.portal.Desktop"],
                           timeout=3, check=False, capture_output=True, text=True)
    match = re.search(r"'(:[0-9]+\.[0-9]+)'", owner.stdout)
    if owner.returncode == 0 and match:
        pid = subprocess.run(["gdbus", "call", "--session", "--dest", "org.freedesktop.DBus",
                              "--object-path", "/org/freedesktop/DBus", "--method",
                              "org.freedesktop.DBus.GetConnectionUnixProcessID", match.group(1)],
                             timeout=3, check=False, capture_output=True, text=True)
        found = re.search(r"\(uint32\s+(\d+),?\)", pid.stdout)
        if pid.returncode == 0 and found and int(found.group(1)) > 1:
            pids.add(int(found.group(1)))
    for unit in ("xdg-desktop-portal.service", "xdg-desktop-portal-gnome.service",
                 "xdg-desktop-portal-gtk.service"):
        result = subprocess.run(["systemctl", "--user", "show", unit, "-p", "MainPID", "--value"],
                                timeout=3, check=False, capture_output=True, text=True)
        value = result.stdout.strip()
        if result.returncode == 0 and value.isdecimal() and int(value) > 1:
            pids.add(int(value))
    return pids


def complete_external_chooser(desktop, process, profile, browser_identity, expected_origin, observer):
    """Use the real chooser's application list and confirmation, bounded to three screens."""
    last_activated_choice = None
    for _step in range(3):
        try:
            frame = wait_dialog(desktop, "extstream")
        except Exception as error:
            try:
                chrome = observer.chrome_inventory()
            except Exception as inventory_error:
                chrome = f"<unavailable: {str(inventory_error)[:400]}>"
            raise RuntimeError("standard external-protocol chooser did not appear after the recorded Firefox user action; "
                               f"read-only Firefox chrome inventory: {chrome!r}\n"
                               f"AT-SPI candidate inventory:\n{browser_inventory(desktop)}\n"
                               f"compositor inventory:\n{compositor_inventory()}\n"
                               f"bounded portal status:\n{portal_status()}") from error
        pid = driver.safe_read(frame, "get_process_id")
        identity = (driver.safe_name(frame).strip(), pid)
        if not isinstance(pid, int) or pid <= 1:
            raise RuntimeError("external-protocol chooser has no verified live PID")
        browser_pids = firefox_process_tree(process.pid, process.extstream_firefox_executable, profile)
        portal_pids = portal_service_pids()
        if pid not in browser_pids and pid not in portal_pids:
            raise RuntimeError(f"external-protocol chooser owner PID {pid} is neither verified Firefox "
                               f"nor an actual portal service PID {sorted(portal_pids)!r}")
        print(f"Firefox native chooser owner: role={driver.safe_read(frame, 'getRoleName')!r} "
              f"title={identity[0]!r} pid={pid} owner_kind={'firefox' if pid in browser_pids else 'portal'}")
        if "chrome://mozapps/content/handling/permissiondialog.xhtml" in identity[0].casefold():
            frame, button, atspi_actionable = wait_firefox_permission(
                desktop, browser_identity, process, profile, expected_origin, identity, observer)
            fresh_identity = (driver.safe_name(frame).strip(), driver.safe_read(frame, "get_process_id"))
            if fresh_identity[1] != pid:
                raise RuntimeError("Firefox permission changed before the single Open Link consent")
            previous = chooser_control_state(frame)
            if atspi_actionable:
                activate_chooser_control(button, frame, browser_identity)
            else:
                # Gecko is authoritative when AT-SPI sensitivity is stale. A
                # single real compositor pointer consent targets the exact
                # verified Firefox button after fresh identity/focus checks.
                driver.activate_compositor_control(button, frame, browser_identity)
            next_frame, _transition = wait_final_chooser_transition(desktop, frame, previous)
            if next_frame is None:
                def distinct_chooser():
                    for candidate in chooser_candidates(desktop):
                        candidate_pid = driver.safe_read(candidate, "get_process_id")
                        candidate_identity = (driver.safe_name(candidate).strip(), candidate_pid)
                        if candidate_identity == identity:
                            continue
                        if candidate_pid in firefox_process_tree(process.pid,
                                process.extstream_firefox_executable, profile) or candidate_pid in portal_service_pids():
                            return candidate
                    return None
                try:
                    next_frame = wait_for(distinct_chooser, "next distinct verified chooser or native review", 2)
                except RuntimeError:
                    return
                if next_frame is None:
                    return
            continue
        keep_handler_nondefault(frame, identity)
        choices = [node for node in driver.walk(frame) if driver.showing(node)
                   and actionable(node)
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
            activate_chooser_control(choices[0], frame, identity)
            last_activated_choice = (driver.safe_role(choices[0]), driver.safe_name(choices[0]).strip())
            wait_chooser_change(desktop, previous)
            continue
        buttons = [node for node in driver.walk(frame) if driver.showing(node)
                   and actionable(node)
                   and driver.safe_role(node) == pyatspi.ROLE_PUSH_BUTTON]
        labels = {driver.safe_name(node).strip().casefold(): node for node in buttons}
        if any(label in labels for label in ("open link", "launch application", "open")):
            previous = chooser_control_state(frame)
            click_button(frame, {"Open Link", "Launch Application", "Open"}, identity)
            wait_final_chooser_transition(desktop, frame, previous)
            return
        if "choose application" in labels:
            previous = chooser_control_state(frame)
            click_button(frame, {"Choose Application"}, identity)
            wait_chooser_change(desktop, previous)
            continue
        raise RuntimeError(f"unsupported standard external-protocol chooser step: {driver.diagnostics(frame)}")
    raise RuntimeError("standard external-protocol chooser exceeded three bounded steps")


def wait_missing_handler_terminal(desktop, process, profile, browser_identity, observer, seconds=8):
    """Classify a real prompt/error or Firefox's verified silent no-handler refusal."""
    browser_pids = firefox_process_tree(process.pid, process.extstream_firefox_executable, profile)
    portal_pids = portal_service_pids()
    expected_words = ("no application", "could not", "cannot", "choose an application",
                      "open link", "launch application")
    def find():
        candidates = chooser_candidates(desktop)
        candidates.extend(frame for frame in driver.windows(desktop)
                          if driver.showing(frame) and driver.safe_read(frame, "get_process_id") in browser_pids)
        seen = set()
        for frame in candidates:
            pid = driver.safe_read(frame, "get_process_id")
            if pid not in browser_pids and pid not in portal_pids:
                continue
            key = (pid, driver.safe_name(frame).strip())
            if key in seen:
                continue
            seen.add(key)
            content = driver.accessible_text(frame).casefold()
            no_handler = any(word in content for word in ("no application", "could not", "cannot", "doesn't know how"))
            chooser = any(word in content for word in ("choose an application", "open link", "launch application"))
            if "extstream" in content and (no_handler or chooser) and any(word in content for word in expected_words):
                return frame, content
        return None
    try:
        frame, content = wait_for(find, "actual missing-handler browser error or external-protocol chooser", seconds)
    except RuntimeError as error:
        if not str(error).startswith("timed out waiting for actual missing-handler browser error or external-protocol chooser"):
            raise
        if observer.external_protocol_handler_exists("extstream") is not False:
            raise RuntimeError("silent fallback refusal lacks Firefox's affirmative no-handler state")
        return ("silent-no-handler", "Firefox returned no chooser/error; extstream handler absent")
    role = driver.safe_role(frame)
    if role == pyatspi.ROLE_DIALOG:
        cancels = [node for node in driver.walk(frame) if driver.showing(node) and actionable(node)
                   and driver.safe_role(node) == pyatspi.ROLE_PUSH_BUTTON
                   and driver.safe_name(node).strip().casefold() in {"cancel", "close"}]
        if len(cancels) == 1:
            activate_chooser_control(cancels[0], frame, browser_identity)
        elif len(cancels) > 1:
            raise RuntimeError("missing-handler chooser has ambiguous Cancel controls")
        else:
            raise RuntimeError("visible fallback dialog has no unique strict Cancel control")
    elif observer.current_url().startswith("about:neterror?"):
        # back_to_fixture independently verifies that this is an extstream-specific Firefox error page.
        pass
    else:
        raise RuntimeError(f"unexpected visible fallback terminal classification: role={role!r}")
    # A Firefox error page is left intact so its fallback instructions remain
    # visible; the common bounded Firefox shutdown handles the disposable app.
    return ("visible-terminal", "role=" + str(role) + " text=" + content[:2400])


def require_no_extstream_dbus_owner():
    result = run(["gdbus", "call", "--session", "--dest", "org.freedesktop.DBus", "--object-path",
                  "/org/freedesktop/DBus", "--method", "org.freedesktop.DBus.GetNameOwner",
                  "org.vyachean.Extstream.InstallLink"], check=False)
    if result.returncode == 0:
        raise RuntimeError(f"unexpected Extstream D-Bus owner after missing-handler click: {result.stdout!r}")
    if "NameHasNoOwner" not in result.stderr and "NameHasNoOwner" not in result.stdout:
        raise RuntimeError(f"could not positively establish no Extstream D-Bus owner: "
                           f"stdout={result.stdout!r} stderr={result.stderr!r}")


def classify_silent_fallback(handler_exists, current_url, expected_url, click_returned,
                             gio_absent, active_exact, no_launch, observations_present):
    """Accept silent protocol refusal only when every independent observation is established."""
    if handler_exists is not False:
        raise RuntimeError(f"silent fallback requires Firefox handler state exactly false: {handler_exists!r}")
    if not all((isinstance(current_url, str), expected_url, click_returned, gio_absent,
                active_exact, no_launch, observations_present)):
        raise RuntimeError("silent fallback is missing a required positive observation")
    if current_url != expected_url:
        raise RuntimeError(f"silent fallback selected wrong page: {current_url!r}")
    return "silent-no-handler"


def keep_handler_nondefault(frame, identity):
    candidates = [node for node in driver.walk(frame) if driver.showing(node)
                  and actionable(node)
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
        activate_chooser_control(checkbox, frame, identity)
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


def page_readiness(install_dir, desktop):
    """Short browser-only readiness check; it never activates the protocol link."""
    with tempfile.TemporaryDirectory(prefix="extstream-browser-readiness-") as temporary:
        temp = pathlib.Path(temporary)
        ca, key, cert = make_ca(temp)
        server, url = start_server(install_dir, key, cert)
        firefox = None
        try:
            atspi = driver.accessibility_info(desktop)
            if "AT-SPI registry owner status=0" not in atspi:
                raise RuntimeError(f"AT-SPI registry was not running before Firefox launch: {atspi[:3000]}")
            checked = {name: (install_dir / name).read_bytes() for name in ("index.html", "bridge.js")}
            observed = verify_fixture_https(url, ca, install_dir, checked)
            profile = firefox_profile(temp, ca)
            firefox = launch_firefox(profile, url)
            wait_for_browser_launch(desktop, firefox, profile, 45)
            descendants = firefox_process_tree(firefox.pid, firefox.extstream_firefox_executable, profile)
            if not any(driver.safe_role(node) == pyatspi.ROLE_APPLICATION
                       and driver.safe_read(node, "get_process_id") in descendants
                       for node in driver.walk(desktop)):
                raise RuntimeError("Firefox application did not start its AT-SPI tree")
            _frame, _link = wait_for_open_link(desktop, firefox, profile, 20)
            print(f"Browser page readiness passed: HTTPS exact bytes/MIME={observed!r}; "
                  f"Firefox pid={firefox.pid}; accessible link visible; "
                  f"fixture requests={QuietHandler.requests[-20:]!r}; native chooser not activated.")
        except Exception as error:
            if firefox is None:
                raise RuntimeError(f"browser readiness failed before Firefox launch: {error}") from error
            raise RuntimeError("browser readiness stage failed: "
                               + browser_failure("page-readiness", desktop, firefox, profile)) from error
        finally:
            if firefox is not None:
                stop_firefox(firefox)
            server.shutdown()
            server.server_close()


def main():
    if len(sys.argv) > 1:
        if sys.argv[1:] not in (["preflight"], ["readiness"]):
            raise RuntimeError("usage: test-gnome-browser-link.py [preflight|readiness]")
        if os.environ.get("XDG_SESSION_TYPE") != "wayland" or not os.environ.get("DBUS_SESSION_BUS_ADDRESS"):
            raise RuntimeError("browser test preflight requires the actual PAM Wayland session and user bus")
        if not all((ROOT / "install" / name).is_file() for name in ("index.html", "bridge.js")):
            raise RuntimeError("PAM browser bridge fixture files were not transported into HOME/install")
        if not DRIVER_PATH.is_file() or not pathlib.Path("/usr/bin/firefox").is_file():
            raise RuntimeError("PAM browser driver or packaged Firefox is unavailable")
        if not pathlib.Path("/usr/bin/update-desktop-database").is_file():
            raise RuntimeError("desktop-file-utils was not provisioned in the guest")
        if sys.argv[1:] == ["readiness"]:
            page_readiness(ROOT / "install", pyatspi.Registry.getDesktop(0))
            return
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
        pathlib.Path(os.environ["XDG_DATA_HOME"]) / "applications/mimeapps.list",
    ]
    before = [driver.snapshot(path) for path in before_paths]
    settings_before = run(["gsettings", "list-recursively", "org.gnome.shell"]).stdout
    timer_before = tuple(run(["systemctl", "--user", action, "extstream-check.timer"],
                             check=False).stdout for action in ("is-active", "is-enabled"))
    mime_before = run(["gio", "mime", "x-scheme-handler/extstream"], check=False).stdout
    desktop = pyatspi.Registry.getDesktop(0)
    if os.environ.get("XDG_SESSION_TYPE") != "wayland" or not os.environ.get("WAYLAND_DISPLAY"):
        raise RuntimeError("browser trial requires the imported native Wayland session")
    print("Browser protocol portal services before launch:\n" + portal_status())
    atspi = driver.accessibility_info(desktop)
    if "AT-SPI registry owner status=0" not in atspi:
        raise RuntimeError(f"AT-SPI registry was not running before Firefox launch: {atspi[:3000]}")
    with tempfile.TemporaryDirectory(prefix="extstream-browser-https-") as temporary:
        temp = pathlib.Path(temporary)
        ca, key, cert = make_ca(temp)
        server, url = start_server(install_dir, key, cert)
        profile = firefox_profile(temp, ca)
        try:
            checked_bytes = {name: (install_dir / name).read_bytes() for name in ("index.html", "bridge.js")}
            fixture_response = verify_fixture_https(url, ca, install_dir, checked_bytes)
        except Exception as error:
            server.shutdown()
            server.server_close()
            raise RuntimeError(f"HTTPS document/JS readiness stage failed: {error}; "
                               f"requests={QuietHandler.requests[-20:]!r}") from error
        print(f"Browser HTTPS stage passed: exact checked bytes and MIME {fixture_response!r}")
        firefox = launch_firefox(profile, url, marionette=True)
        observer = None
        try:
            try:
                wait_for_browser_launch(desktop, firefox, profile, 45)
            except Exception as error:
                raise RuntimeError("Firefox launch stage failed: " + browser_failure("launch", desktop, firefox, profile)) from error
            descendants = firefox_process_tree(firefox.pid, firefox.extstream_firefox_executable, profile)
            apps = [node for node in driver.walk(desktop)
                    if driver.safe_role(node) == pyatspi.ROLE_APPLICATION
                    and driver.safe_read(node, "get_process_id") in descendants]
            if not apps:
                raise RuntimeError("Firefox accessibility startup failed: no AT-SPI application for verified "
                                   "profile-bound Firefox process; " + browser_failure("accessibility", desktop, firefox, profile))
            print(f"Firefox native Wayland launch passed: executable={firefox.extstream_firefox_executable!r} "
                  f"pid={firefox.pid} descendants={sorted(descendants)[:40]!r}; "
                  f"AT-SPI applications={[(driver.safe_name(node), driver.safe_read(node, 'get_process_id')) for node in apps]!r}")
            observer = BrowserChromeObserver(firefox)
            observer.navigate_fixture(url)
            print("Firefox browser-chrome Marionette observation ready on verified loopback only; "
                  "authoritative DOM state is read-only and security preferences are unchanged.")
            try:
                frame, open_link = wait_for_open_link(desktop, firefox, profile, 30)
            except Exception as error:
                raise RuntimeError("Firefox bridge JS/link readiness stage failed: "
                                   + browser_failure("link", desktop, firefox, profile)) from error
            print("Firefox bridge JS ready: exact accessible Open in Extstream link is visible.")
            print(f"Firefox fixture HTTP requests: {QuietHandler.requests[-30:]!r}")
            identity = (driver.safe_name(frame).strip(), driver.safe_read(frame, "get_process_id"))
            live_frame = accessible_browser_frame(desktop, firefox, profile)
            if live_frame is None or (driver.safe_name(live_frame).strip(),
                                      driver.safe_read(live_frame, "get_process_id")) != identity:
                raise RuntimeError("profile-bound Firefox frame changed before WebDriver link activation")
            live_link = exact_link(live_frame, "Open in Extstream")
            if live_link is None:
                raise RuntimeError("exact accessible Firefox link is not unique and visible before WebDriver activation")
            observer.click_fixture_link(url, live_link, identity[0], desktop=desktop)
            observe_prompt_after_click(desktop, observer, identity, canonical_fixture_origin(url))
            complete_external_chooser(desktop, firefox, profile, identity,
                                      canonical_fixture_origin(url), observer)
            uri = "extstream://install/github/vyachean/gnome-extension-market-quotes"
            verify_native_review(desktop, uri, "https://github.com/vyachean/gnome-extension-market-quotes")
        finally:
            try:
                if observer is not None:
                    observer.close()
            finally:
                stop_firefox(firefox)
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
            require_missing_owned_handler()
            fallback_profile = firefox_profile(temp / "fallback-profile", ca)
            fallback_state_before = [driver.snapshot(path) for path in before_paths]
            fallback_settings_before = run(["gsettings", "list-recursively", "org.gnome.shell"]).stdout
            fallback_timer_before = tuple(run(["systemctl", "--user", action, "extstream-check.timer"],
                                              check=False).stdout for action in ("is-active", "is-enabled"))
            fallback = launch_firefox(fallback_profile, url, marionette=True)
            fallback_observer = None
            try:
                fallback_observer = BrowserChromeObserver(fallback)
                fallback_observer.navigate_fixture(url)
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
                fallback_identity = (driver.safe_name(live_frame).strip(),
                                     driver.safe_read(live_frame, "get_process_id"))
                if fallback_observer.current_url() != url:
                    raise RuntimeError("fresh fallback Firefox profile did not remain on the exact HTTPS fixture")
                require_missing_owned_handler()
                if fallback_observer.external_protocol_handler_exists("extstream") is not False:
                    raise RuntimeError("Firefox reports an extstream handler before fallback click")
                click_result = fallback_observer.click_fixture_link(
                    url, fallback_link, fallback_identity[0], desktop=desktop)
                click_returned = (isinstance(click_result, dict) and click_result.get("returned") is True
                                  and isinstance(click_result.get("element_id"), str))
                outcome_kind, outcome = wait_missing_handler_terminal(
                    desktop, fallback, fallback_profile, fallback_identity, fallback_observer)
                current_url = fallback_observer.current_url()
                chrome_after_fallback = fallback_observer.chrome_inventory()
                firefox_handler_after = fallback_observer.external_protocol_handler_exists("extstream")
                if firefox_handler_after is not False:
                    raise RuntimeError(f"Firefox handler state after fallback is not exact false: {firefox_handler_after!r}")
                warnings = fallback_observer.protocol_warning_inventory()
                print(f"Fallback Firefox protocol warning inventory: {warnings!r}")
                if current_url != url:
                    # Only a visible Firefox protocol error page with extstream-specific text
                    # permits ordinary browser Back to restore the fixture instructions.
                    fallback_observer.back_to_fixture(url, fallback_identity[0])
                live_frame = wait_for(lambda: accessible_browser_frame(desktop, fallback, fallback_profile),
                                      "fallback Firefox page after chooser dismissal")
                fallback_identity_after = (driver.safe_name(live_frame).strip(),
                                           driver.safe_read(live_frame, "get_process_id"))
                if fallback_identity_after != fallback_identity or fallback_observer.current_url() != url:
                    raise RuntimeError("fallback did not return to the exact active HTTPS fixture page")
                active_preflight = fallback_observer.preflight(canonical_fixture_origin(url), fallback_identity[0], url)
                fallback_observer.verify_fallback_instructions(url)
                wait_for(lambda: exact_link(live_frame, "installation instructions"),
                         "visible fallback installation instructions after chooser dismissal")
                wait_for(lambda: exact_link(live_frame, "Open in Extstream"),
                         "visible fallback link after chooser dismissal")
                deadline = time.monotonic() + 8
                while time.monotonic() < deadline and driver.process_matches(home / "extstream"):
                    time.sleep(0.1)
                if driver.process_matches(home / "extstream"):
                    raise RuntimeError("fallback page launched the native handler with its owned desktop entry absent")
                require_no_extstream_dbus_owner()
                gio_after_fallback = require_missing_owned_handler()
                if outcome_kind == "silent-no-handler":
                    outcome_kind = classify_silent_fallback(
                        firefox_handler_after, fallback_observer.current_url(), url, click_returned,
                        gio_absent="extstream-install-link.desktop" not in gio_after_fallback,
                        active_exact=(active_preflight.get("ok") is True and active_preflight.get("matches") == 1),
                        no_launch=True,
                        observations_present=(isinstance(chrome_after_fallback, list)
                                              and any(isinstance(row, dict) and row.get("selectedURI") == url
                                                      for row in chrome_after_fallback)
                                              and warnings is not None
                                              and fallback_identity_after == fallback_identity))
                fallback_state_after = [driver.snapshot(path) for path in before_paths]
                fallback_settings_after = run(["gsettings", "list-recursively", "org.gnome.shell"]).stdout
                fallback_timer_after = tuple(run(["systemctl", "--user", action, "extstream-check.timer"],
                                                 check=False).stdout for action in ("is-active", "is-enabled"))
                if (fallback_state_after, fallback_settings_after, fallback_timer_after) != (
                        fallback_state_before, fallback_settings_before, fallback_timer_before):
                    raise RuntimeError("missing-handler path changed registry/trees/settings/timer")
                if "extstream install https://github.com/vyachean/gnome-extension-market-quotes" not in driver.accessible_text(live_frame):
                    raise RuntimeError("fallback click did not leave a usable exact copy command visible")
                print(f"Browser fallback classified={outcome_kind!r} with Firefox and GIO handler absence; "
                      "no native launch; "
                      f"exact copy command remains usable; selected_uri={current_url!r}; "
                      f"outcome={outcome!r}; chrome_inventory={chrome_after_fallback!r}")
            finally:
                try:
                    if fallback_observer is not None:
                        fallback_observer.close()
                finally:
                    stop_firefox(fallback)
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


def require_missing_owned_handler():
    """Require the regenerated GIO database to contain no owned Extstream handler."""
    result = run(["gio", "mime", "x-scheme-handler/extstream"], check=False)
    if result.returncode not in (0, 1):
        raise RuntimeError(f"could not inspect fresh missing-handler GIO state: {result.stderr[-800:]!r}")
    if "extstream-install-link.desktop" in result.stdout:
        raise RuntimeError("GIO still discovers the owned Extstream handler after cache regeneration")
    return result.stdout


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        import traceback
        print(f"Browser bridge acceptance failed: {error}", file=sys.stderr)
        traceback.print_exc(file=sys.stderr)
        raise SystemExit(1)
