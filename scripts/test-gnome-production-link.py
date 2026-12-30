#!/usr/bin/env python3
"""Exercise the setup-created production URI handler through the real desktop."""
import hashlib
import os
import pathlib
import subprocess
import sys
import time

import pyatspi

ACTIVE_REVIEW = None

def snapshot(path):
    path = pathlib.Path(path)
    if not os.path.lexists(path):
        return None
    if path.is_symlink():
        return [("", "symlink", os.readlink(path))]
    if path.is_file():
        return [("", "file", hashlib.sha256(path.read_bytes()).hexdigest())]
    records = []
    for item in sorted(path.rglob("*")):
        if item.is_symlink():
            records.append((str(item.relative_to(path)), "symlink", os.readlink(item)))
        elif item.is_file():
            records.append((str(item.relative_to(path)), "file", hashlib.sha256(item.read_bytes()).hexdigest()))
        elif item.is_dir():
            records.append((str(item.relative_to(path)), "dir", ""))
    return records


def walk(node, depth=0):
    if depth > 32:
        return
    yield node
    try:
        count = node.childCount
    except Exception:
        return
    for index in range(count):
        try:
            yield from walk(node.getChildAtIndex(index), depth + 1)
        except Exception:
            continue


def text(node):
    values = [node.name or ""]
    try:
        iface = node.queryText()
        values.append(iface.getText(0, iface.characterCount))
    except Exception:
        pass
    return " ".join(values)


def windows(desktop):
    return [node for node in walk(desktop) if node.getRole() == pyatspi.ROLE_FRAME]


def showing(node):
    states = node.getState()
    return states.contains(pyatspi.STATE_SHOWING) and states.contains(pyatspi.STATE_VISIBLE)


def diagnostics(frame):
    lines = []
    for node in walk(frame):
        if len(lines) >= 80:
            lines.append("... diagnostics truncated")
            break
        try:
            role = node.getRoleName()
        except Exception:
            role = "unknown"
        try:
            state = ",".join(name for name, flag in (
                ("showing", pyatspi.STATE_SHOWING), ("visible", pyatspi.STATE_VISIBLE),
                ("enabled", pyatspi.STATE_ENABLED), ("sensitive", pyatspi.STATE_SENSITIVE),
            ) if node.getState().contains(flag))
        except Exception:
            state = "unknown"
        actions = []
        try:
            iface = node.queryAction()
            actions = [iface.getName(index) for index in range(iface.nActions)]
        except Exception:
            pass
        lines.append(f"role={role!r} name={(node.name or '')[:100]!r} actions={actions[:12]!r} state={state!r}")
    return "\n".join(lines)


def close_frame(frame):
    # GTK buttons normally expose the action as click/activate; Close is the
    # accessible name, not the action name. Restrict this to the real control.
    for node in walk(frame):
        try:
            name = (node.name or "").strip().lower()
            role = node.getRole()
            if name not in ("close", "close window") or role != pyatspi.ROLE_PUSH_BUTTON:
                continue
            actions = node.queryAction()
            for index in range(actions.nActions):
                if actions.getName(index).lower() in ("click", "activate"):
                    return actions.doAction(index)
        except Exception:
            continue
    # Some GTK/window-manager combinations expose the decoration as an action
    # on the frame itself. This is still a real accessible close control.
    try:
        actions = frame.queryAction()
        for index in range(actions.nActions):
            if actions.getName(index).lower() in ("close", "close window"):
                return actions.doAction(index)
    except Exception:
        pass
    return False


def accessible_text(frame):
    return " ".join(text(node) for node in walk(frame) if showing(node)).lower()


def process_matches(executable):
    matches = []
    proc = pathlib.Path("/proc")
    for item in proc.iterdir():
        if not item.name.isdigit():
            continue
        try:
            actual = os.path.realpath(item / "exe")
            cmdline = (item / "cmdline").read_bytes().replace(b"\0", b" ").decode(errors="replace")
            if actual == str(executable) and "open-install-link" in cmdline:
                matches.append((int(item.name), cmdline))
        except (OSError, PermissionError):
            continue
    return matches


def main():
    global ACTIVE_REVIEW
    home = pathlib.Path.home()
    desktop_file = home / ".local/share/applications/extstream-install-link.desktop"
    expected_exec = f"Exec={home}/extstream open-install-link %u"
    if not desktop_file.is_file() or expected_exec not in desktop_file.read_text():
        raise RuntimeError("setup-created production desktop handler is missing or names another executable")
    executable = home / "extstream"
    if not executable.is_file() or not os.access(executable, os.X_OK):
        raise RuntimeError("verified production CLI is unavailable")

    state = pathlib.Path(os.environ["XDG_STATE_HOME"]) / "extstream"
    data = pathlib.Path(os.environ["XDG_DATA_HOME"])
    extension_trees = data / "gnome-shell/extensions"
    pending_trees = data / "gnome-shell/extension-updates"
    extension = extension_trees / "extstream@vyachean.github.io"
    receipt = data / "extstream-companion-install/receipt.json"
    settings = subprocess.run(
        ["gsettings", "list-recursively", "org.gnome.shell"],
        timeout=5, check=True, capture_output=True, text=True,
    ).stdout
    mimeapps = [
        pathlib.Path(os.environ["XDG_CONFIG_HOME"]) / "mimeapps.list",
        data / "applications/mimeapps.list",
    ]
    mime_defaults = subprocess.run(
        ["gio", "mime", "x-scheme-handler/extstream"],
        timeout=5, check=True, capture_output=True, text=True,
    ).stdout
    before = (snapshot(state), snapshot(extension_trees), snapshot(pending_trees),
              snapshot(receipt), settings, tuple(snapshot(path) for path in mimeapps), mime_defaults)
    if process_matches(executable):
        raise RuntimeError("a production Extstream link process was already running before the acceptance launch")
    first = "extstream://install/github/vyachean/extstream"
    second = "extstream://install/github/vyachean/other-extension"
    result = subprocess.run(["gio", "launch", str(desktop_file), first], timeout=10, check=False, capture_output=True, text=True)
    if result.returncode:
        raise RuntimeError(f"production GIO launch failed: {result.stderr[-2000:]}")

    desktop = pyatspi.Registry.getDesktop(0)
    malformed = subprocess.Popen(
        [str(executable), "open-install-link", "extstream://install/github/owner/repo?extra"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
        text=True,
    )
    deadline = time.monotonic() + 15
    error_window = None
    while time.monotonic() < deadline:
        for frame in windows(desktop):
            content = accessible_text(frame)
            if showing(frame) and "extstream link" in (frame.name or "").lower() and "canonical" in content:
                error_window = frame
                break
        if error_window:
            break
        if malformed.poll() is not None:
            break
        time.sleep(0.2)
    if error_window is None:
        malformed.kill()
        malformed.wait(timeout=3)
        details = "\n".join(diagnostics(frame) for frame in windows(desktop))[:12000]
        raise RuntimeError("malformed production link did not show the expected bounded GUI error window; AT-SPI:\n" + details)
    if not close_frame(error_window):
        details = diagnostics(error_window)
        malformed.kill()
        malformed.wait(timeout=3)
        raise RuntimeError("AT-SPI did not expose a GUI close control for malformed-link error window; AT-SPI:\n" + details)
    try:
        malformed_status = malformed.wait(timeout=10)
    except subprocess.TimeoutExpired:
        malformed.kill()
        malformed.wait(timeout=3)
        raise RuntimeError("malformed-link error process did not close after the GUI close action")
    if malformed_status != 1:
        raise RuntimeError(f"malformed production link exited {malformed_status}, expected CLI error status 1")

    deadline = time.monotonic() + 25
    review = None
    while time.monotonic() < deadline:
        for frame in windows(desktop):
            if showing(frame) and "https://github.com/vyachean/extstream" in accessible_text(frame):
                review = frame
                break
        if review:
            break
        time.sleep(0.2)
    if review is None:
        details = "\n".join(diagnostics(frame) for frame in windows(desktop))[:12000]
        raise RuntimeError("production review window did not expose a showing canonical repository node through AT-SPI; AT-SPI:\n" + details)
    ACTIVE_REVIEW = review
    active = process_matches(executable)
    if not active:
        raise RuntimeError("visible review was not owned by a running production Extstream CLI process")
    active_pids = {pid for pid, _ in active}

    result = subprocess.run(["gio", "launch", str(desktop_file), second], timeout=10, check=False, capture_output=True, text=True)
    if result.returncode:
        raise RuntimeError(f"concurrent production GIO launch failed: {result.stderr[-2000:]}")
    deadline = time.monotonic() + 10
    refused = False
    while time.monotonic() < deadline:
        visible = accessible_text(review)
        if "another extstream review is already open" in visible:
            refused = True
            break
        time.sleep(0.2)
    if not refused:
        raise RuntimeError("concurrent production link refusal was not visible through AT-SPI")

    if not close_frame(review):
        raise RuntimeError("AT-SPI did not expose a GUI close control for the production review; AT-SPI:\n" + diagnostics(review))
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline and any(
        showing(frame) and "https://github.com/vyachean/extstream" in accessible_text(frame)
        for frame in windows(desktop)
    ):
        time.sleep(0.2)
    if any(
        showing(frame) and "https://github.com/vyachean/extstream" in accessible_text(frame)
        for frame in windows(desktop)
    ):
        raise RuntimeError("production review window remained mapped after the AT-SPI close action")
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline and any(pid in {p for p, _ in process_matches(executable)} for pid in active_pids):
        time.sleep(0.1)
    if any(pid in {p for p, _ in process_matches(executable)} for pid in active_pids):
        raise RuntimeError("production Extstream CLI process remained after cancelling the review")
    ACTIVE_REVIEW = None
    settings_after = subprocess.run(
        ["gsettings", "list-recursively", "org.gnome.shell"],
        timeout=5, check=True, capture_output=True, text=True,
    ).stdout
    mime_defaults_after = subprocess.run(
        ["gio", "mime", "x-scheme-handler/extstream"],
        timeout=5, check=True, capture_output=True, text=True,
    ).stdout
    after = (snapshot(state), snapshot(extension_trees), snapshot(pending_trees),
             snapshot(receipt), settings_after, tuple(snapshot(path) for path in mimeapps), mime_defaults_after)
    if after != before:
        raise RuntimeError("closing the production review changed Extstream state or the companion tree")
    print("Production URI handler launch, visible canonical target, concurrent refusal, GUI close, and no-mutation checks passed.")


if __name__ == "__main__":
    try:
        main()
    except Exception as error:
        if ACTIVE_REVIEW is not None:
            close_frame(ACTIVE_REVIEW)
        print(f"Production link acceptance failed: {error}", file=sys.stderr)
        raise SystemExit(1)
