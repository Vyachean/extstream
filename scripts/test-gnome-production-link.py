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
    if not path.exists():
        return None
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


def close_frame(frame):
    for node in walk(frame):
        try:
            actions = node.queryAction()
            for index in range(actions.nActions):
                if actions.getName(index).lower() in ("close", "close window"):
                    return actions.doAction(index)
        except Exception:
            continue
    return False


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
    extension = pathlib.Path(os.environ["XDG_DATA_HOME"]) / "gnome-shell/extensions/extstream@vyachean.github.io"
    before = (snapshot(state), snapshot(extension))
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
            content = " ".join(text(node) for node in walk(frame)).lower()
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
        raise RuntimeError("malformed production link did not show the expected bounded GUI error window")
    if not close_frame(error_window):
        malformed.kill()
        malformed.wait(timeout=3)
        raise RuntimeError("AT-SPI did not expose a GUI close action for the malformed-link error window")
    try:
        malformed_status = malformed.wait(timeout=10)
    except subprocess.TimeoutExpired:
        malformed.kill()
        malformed.wait(timeout=3)
        raise RuntimeError("malformed-link error process did not close after the GUI close action")
    if malformed_status == 0:
        raise RuntimeError("malformed production link unexpectedly returned success")

    deadline = time.monotonic() + 25
    review = None
    while time.monotonic() < deadline:
        for frame in windows(desktop):
            if showing(frame) and "https://github.com/vyachean/extstream" in " ".join(text(node) for node in walk(frame)).lower():
                review = frame
                break
        if review:
            break
        time.sleep(0.2)
    if review is None:
        raise RuntimeError("production review window did not expose the canonical repository through AT-SPI")
    ACTIVE_REVIEW = review

    result = subprocess.run(["gio", "launch", str(desktop_file), second], timeout=10, check=False, capture_output=True, text=True)
    if result.returncode:
        raise RuntimeError(f"concurrent production GIO launch failed: {result.stderr[-2000:]}")
    deadline = time.monotonic() + 10
    refused = False
    while time.monotonic() < deadline:
        visible = " ".join(text(node) for node in walk(review)).lower()
        if "another extstream review is already open" in visible:
            refused = True
            break
        time.sleep(0.2)
    if not refused:
        raise RuntimeError("concurrent production link refusal was not visible through AT-SPI")

    if not close_frame(review):
        raise RuntimeError("AT-SPI did not expose a GUI close action for the production review")
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline and any(
        showing(frame) and "https://github.com/vyachean/extstream" in " ".join(text(node) for node in walk(frame)).lower()
        for frame in windows(desktop)
    ):
        time.sleep(0.2)
    if any(
        showing(frame) and "https://github.com/vyachean/extstream" in " ".join(text(node) for node in walk(frame)).lower()
        for frame in windows(desktop)
    ):
        raise RuntimeError("production review window remained mapped after the AT-SPI close action")
    ACTIVE_REVIEW = None
    after = (snapshot(state), snapshot(extension))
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
