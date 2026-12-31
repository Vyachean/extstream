#!/usr/bin/env python3
"""Exercise the setup-created production URI handler through the real desktop."""
import hashlib
import json
import os
import pathlib
import re
import subprocess
import sys
import tempfile
import time
import xml.etree.ElementTree as ET

import pyatspi

ACTIVE_REVIEW = None
FAILURE_CONTEXT = {"desktop": None, "launch_logs": []}

PINNED_RELEASE = None


def safe_read(node, attribute, default=None):
    if node is None:
        return default
    try:
        value = getattr(node, attribute)
        return value() if callable(value) else value
    except Exception:
        return default


def safe_role(node):
    return safe_read(node, "getRole")


def safe_name(node):
    return safe_read(node, "name", "") or ""


def safe_state(node):
    return safe_read(node, "getState")

def snapshot(path):
    path = pathlib.Path(path)
    if not os.path.lexists(path):
        return None
    mode = path.lstat().st_mode & 0o7777
    if path.is_symlink():
        return [("", "symlink", mode, os.readlink(path))]
    if path.is_file():
        return [("", "file", mode, hashlib.sha256(path.read_bytes()).hexdigest())]
    records = [("", "dir", mode, "")]
    for item in sorted(path.rglob("*")):
        item_mode = item.lstat().st_mode & 0o7777
        if item.is_symlink():
            records.append((str(item.relative_to(path)), "symlink", item_mode, os.readlink(item)))
        elif item.is_file():
            records.append((str(item.relative_to(path)), "file", item_mode,
                            hashlib.sha256(item.read_bytes()).hexdigest()))
        elif item.is_dir():
            records.append((str(item.relative_to(path)), "dir", item_mode, ""))
    return records


def installed_fingerprint(root):
    """Mirror src/prepare.rs fingerprint_installed's deterministic tree encoding."""
    root = pathlib.Path(root)
    root_meta = root.stat(follow_symlinks=False)
    digest = hashlib.sha256(b"extstream-candidate-v1\0")

    def visit(path, relative):
        meta = path.stat(follow_symlinks=False)
        if meta.st_uid != os.geteuid() or meta.st_dev != root_meta.st_dev:
            raise RuntimeError(f"installed tree has an unexpected owner or filesystem: {path}")
        mode = meta.st_mode & 0o7777
        name = os.fsencode(relative)
        digest.update(len(name).to_bytes(8, "big"))
        digest.update(name)
        digest.update(mode.to_bytes(4, "big"))
        if path.is_dir() and not path.is_symlink() and mode & 0o7022 == 0 and mode & 0o500 == 0o500:
            digest.update(b"D")
            for child in sorted(path.iterdir(), key=lambda item: os.fsencode(item.name)):
                visit(child, child.name if not relative else str(pathlib.PurePosixPath(relative) / child.name))
        elif path.is_file() and not path.is_symlink() and mode & 0o7022 == 0 and mode & 0o400 and meta.st_nlink == 1:
            contents = path.read_bytes()
            if len(contents) != meta.st_size:
                raise RuntimeError(f"installed file changed while fingerprinting: {path}")
            digest.update(b"F")
            digest.update(len(contents).to_bytes(8, "big"))
            digest.update(contents)
        else:
            raise RuntimeError(f"installed tree contains an unsupported or unsafe node: {path}")

    visit(root, "")
    return "sha256:" + digest.hexdigest()


def walk(node, depth=0):
    if node is None or depth > 32:
        return
    yield node
    count = safe_read(node, "childCount", 0)
    if not isinstance(count, int) or count < 0:
        return
    for index in range(count):
        try:
            child = node.getChildAtIndex(index)
        except Exception:
            continue
        if child is not None:
            yield from walk(child, depth + 1)


def walk_with_ancestors(node, ancestors=(), depth=0):
    if node is None or depth > 32:
        return
    yield node, ancestors
    count = safe_read(node, "childCount", 0)
    if not isinstance(count, int) or count < 0:
        return
    next_ancestors = ancestors + (node,)
    for index in range(count):
        try:
            child = node.getChildAtIndex(index)
        except Exception:
            continue
        if child is not None:
            yield from walk_with_ancestors(child, next_ancestors, depth + 1)


def text(node):
    values = [safe_name(node)]
    try:
        iface = node.queryText()
        values.append(iface.getText(0, iface.characterCount))
    except Exception:
        pass
    # GTK often reports identical Accessible.name and AccessibleText values.
    # Collapse only that per-node duplicate, preserving distinct identity data.
    return " ".join(dict.fromkeys(value for value in values if value))


def windows(desktop):
    return [node for node in walk(desktop) if safe_role(node) == pyatspi.ROLE_FRAME]


def showing(node):
    states = safe_state(node)
    try:
        return states is not None and states.contains(pyatspi.STATE_SHOWING) and states.contains(pyatspi.STATE_VISIBLE)
    except Exception:
        return False


def diagnostics(frame):
    lines = []
    for node in walk(frame):
        if len(lines) >= 80:
            lines.append("... diagnostics truncated")
            break
        try:
            role = safe_read(node, "getRoleName", "unknown") or "unknown"
        except Exception:
            role = "unknown"
        try:
            states = safe_state(node)
            state = ",".join(name for name, flag in (
                ("showing", pyatspi.STATE_SHOWING), ("visible", pyatspi.STATE_VISIBLE),
                ("enabled", pyatspi.STATE_ENABLED), ("sensitive", pyatspi.STATE_SENSITIVE),
            ) if states is not None and states.contains(flag))
        except Exception:
            state = "unknown"
        actions = []
        try:
            iface = node.queryAction()
            actions = [iface.getName(index) for index in range(iface.nActions)]
        except Exception:
            pass
        lines.append(f"role={role!r} name={safe_name(node)[:100]!r} actions={actions[:12]!r} state={state!r}")
    return "\n".join(lines)


def accessibility_info(desktop):
    try:
        address = subprocess.run(
            ["gdbus", "call", "--session", "--dest", "org.a11y.Bus", "--object-path",
             "/org/a11y/bus", "--method", "org.a11y.Bus.GetAddress"],
            timeout=3, check=False, capture_output=True, text=True,
        )
        bus = f"GetAddress status={address.returncode} output={address.stdout[-1000:]!r} error={address.stderr[-1000:]!r}"
        match = re.search(r"\('([^']+)'", address.stdout)
        if address.returncode == 0 and match:
            registry = subprocess.run(
                ["gdbus", "call", "--address", match.group(1), "--dest", "org.freedesktop.DBus",
                 "--object-path", "/org/freedesktop/DBus", "--method",
                 "org.freedesktop.DBus.GetNameOwner", "org.a11y.atspi.Registry"],
                timeout=3, check=False, capture_output=True, text=True,
            )
            bus += (f"\nAT-SPI registry owner status={registry.returncode} "
                    f"output={registry.stdout[-500:]!r} error={registry.stderr[-500:]!r}")
        else:
            bus += "\nAT-SPI registry owner probe skipped: no usable accessibility bus address"
    except Exception as error:
        bus = f"GetAddress error={str(error)[:500]!r}"
    apps = []
    for node in walk(desktop):
        try:
            role = safe_read(node, "getRoleName", "unknown")
            if safe_role(node) == pyatspi.ROLE_APPLICATION:
                apps.append(f"application name={safe_name(node)[:100]!r} role={role!r}")
        except Exception:
            continue
        if len(apps) >= 24:
            apps.append("... applications truncated")
            break
    return bus + "\n" + "\n".join(apps)


def capture_atspi_failure():
    destination = pathlib.Path.home() / "extstream-link-captures" / "standalone-link-atspi-failure.png"
    destination.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    try:
        subprocess.run(["gnome-screenshot", "--file", str(destination)],
                       timeout=5, check=True, capture_output=True, text=True)
    except Exception as error:
        return f" screenshot_error={str(error)[:300]!r}"
    try:
        if destination.is_symlink() or not destination.is_file() or destination.stat().st_size > 1_048_576:
            destination.unlink(missing_ok=True)
            return " screenshot_error='capture was missing or exceeded the 1 MiB evidence limit'"
        return f" screenshot={destination.name!r} bytes={destination.stat().st_size}"
    except OSError as error:
        return f" screenshot_error={str(error)[:300]!r}"


def capture_review_screenshot():
    destination = pathlib.Path.home() / "extstream-link-captures" / "standalone-link-review.png"
    try:
        destination.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        if destination.parent.is_symlink() or destination.is_symlink():
            return "review screenshot unavailable: capture path contains a symlink"
        subprocess.run(["gnome-screenshot", "--file", str(destination)], timeout=5,
                       check=True, capture_output=True, text=True)
        if destination.is_symlink() or not destination.is_file() or destination.stat().st_size > 1_048_576:
            destination.unlink(missing_ok=True)
            return "review screenshot unavailable: invalid or oversized capture"
        return f"review screenshot={destination.name!r} bytes={destination.stat().st_size}"
    except Exception as error:
        return f"review screenshot unavailable: {str(error)[:250]}"


def probe_accessibility(desktop, prove_virtual_input=True):
    marker_dir = pathlib.Path(tempfile.mkdtemp(prefix="extstream-probe-marker-")) if prove_virtual_input else None
    marker = marker_dir / "clicked" if marker_dir else None
    source = r"""
imports.gi.versions.Gtk = '4.0';
const Gtk = imports.gi.Gtk;
const GLib = imports.gi.GLib;
const System = imports.system;
const app = new Gtk.Application({application_id: 'org.vyachean.Extstream.ATSPIProbe'});
app.connect('activate', application => {
    const window = new Gtk.ApplicationWindow({application, title: 'Extstream AT-SPI probe'});
    const button = new Gtk.Button({label: 'Probe Close'});
    button.connect('clicked', () => {
        const marker = GLib.getenv('EXTSTREAM_PROBE_MARKER');
        if (marker) GLib.file_set_contents(marker, 'clicked');
        window.close();
    });
    window.set_child(button);
    window.present();
});
app.run([System.programInvocationName]);
"""
    probe_env = dict(os.environ)
    if marker is not None:
        probe_env["EXTSTREAM_PROBE_MARKER"] = str(marker)
    try:
        probe = subprocess.Popen(["gjs", "-c", source], stdout=subprocess.DEVNULL,
                                 stderr=subprocess.PIPE, text=True, env=probe_env)
    except Exception:
        if marker is not None:
            marker.parent.rmdir()
        raise
    try:
        deadline = time.monotonic() + 8
        found = None
        while time.monotonic() < deadline:
            for frame in windows(desktop):
                if showing(frame) and safe_name(frame) == "Extstream AT-SPI probe":
                    for node in walk(frame):
                        if safe_role(node) == pyatspi.ROLE_PUSH_BUTTON and safe_name(node) == "Probe Close":
                            found = (frame, node)
                            break
                if found:
                    break
            if found:
                break
            if probe.poll() is not None:
                break
            time.sleep(0.2)
        if found is None:
            status = probe.poll()
            stderr = ""
            if status is not None:
                stderr = (probe.stderr.read() or "")[-2000:]
            raise RuntimeError("mapped Gtk accessibility probe control was not exposed; "
                               f"probe_status={status!r} stderr={stderr!r}; " + accessibility_info(desktop))
        frame, button = found
        if not safe_state(button).contains(pyatspi.STATE_SENSITIVE):
            raise RuntimeError("benign mapped Gtk probe button was not sensitive")
        node_extents(button)
        if prove_virtual_input:
            pid = safe_read(frame, "get_process_id")
            if pid != probe.pid:
                raise RuntimeError(f"benign GTK probe PID mismatch: AT-SPI={pid!r} launched={probe.pid}")
            identity = (safe_name(frame).strip(), pid)
            info = require_window_focus(identity)
            print(f"Input fixture focus title={identity[0]!r} pid={pid} rect={info['bounds']!r} "
                  f"role={safe_role(button)!r} widget_state="
                  f"visible={showing(button)} focused={focused(button)} "
                  f"sensitive={safe_state(button).contains(pyatspi.STATE_SENSITIVE)}")
            click_compositor_target(identity, frame, button)
        elif not activate(button):
            raise RuntimeError("mapped Gtk accessibility probe button did not expose a working click/activate action")
        deadline = time.monotonic() + 3
        while time.monotonic() < deadline and showing(frame):
            time.sleep(0.1)
        if showing(frame):
            raise RuntimeError("mapped Gtk accessibility probe did not close through its real focused control; "
                               f"AT-SPI:\n{diagnostics(frame)}")
        if marker is not None and (not marker.is_file() or marker.read_text() != "clicked"):
            raise RuntimeError("benign GTK probe disappeared without its own clicked-signal marker")
        return accessibility_info(desktop)
    finally:
        if marker is not None:
            marker.unlink(missing_ok=True)
            marker.parent.rmdir()
        if probe.poll() is None:
            probe.terminate()
            try:
                probe.wait(timeout=3)
            except subprocess.TimeoutExpired:
                probe.kill()
                probe.wait(timeout=3)


def close_frame(frame):
    # GTK buttons normally expose the action as click/activate; Close is the
    # accessible name, not the action name. Restrict this to the real control.
    for node in walk(frame):
        try:
            name = safe_name(node).strip().lower()
            role = safe_role(node)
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


def accessible_dump(frame):
    lines = []
    seen = set()
    for node in walk(frame):
        if not showing(node):
            continue
        for line in text(node).splitlines():
            if line not in seen:
                seen.add(line)
                lines.append(line)
    return "\n".join(lines)


def mode_radio(frame, title):
    """Find the real radio button nested under its exact ActionRow title."""
    matches = []
    for node, ancestors in walk_with_ancestors(frame):
        if safe_role(node) != pyatspi.ROLE_RADIO_BUTTON or not showing(node):
            continue
        if any(safe_name(parent).strip() == title or
               any(line.strip() == title for line in text(parent).splitlines()) for parent in ancestors):
            matches.append(node)
    if len(matches) != 1:
        raise RuntimeError(f"expected one visible radio button under {title!r}, found {len(matches)}")
    return matches[0]


def apply_completion(text_value, uuid, release_tag):
    expected = f"Added {uuid} at {release_tag} with notify mode."
    return re.search(rf"(?:^|\s){re.escape(expected)}(?:$|\s)", text_value, re.IGNORECASE) is not None


def apply_overview_row(frame, uuid, display_name, release_tag):
    """Require the exact visible installed row, with title and summary on one row."""
    if not showing(frame):
        return False
    expected_summary = f"{release_tag} · Notify me".casefold()
    if not any(showing(node) and text(node).strip() == "Extensions" for node in walk(frame)):
        return False
    for node in walk(frame):
        if not showing(node) or safe_role(node) != pyatspi.ROLE_LIST_ITEM:
            continue
        # GTK exposes the title and subtitle as children of one ActionRow. Keep
        # them together so labels elsewhere in the page cannot form a false match.
        joined = "\n".join(text(child) for child in walk(node) if showing(child))
        lines = {line.strip().casefold() for line in joined.splitlines()}
        if display_name.casefold() in lines and expected_summary in lines:
            return True
    return False


def apply_outcome_state(review, desktop, identity, uuid, display_name, release_tag):
    """Return success only for the exact label or a transitioned overview row."""
    review_text = accessible_text(review)
    if apply_completion(review_text, uuid, release_tag):
        return "label"
    visible_frames = [frame for frame in windows(desktop) if showing(frame)]
    for frame in visible_frames:
        current_identity = (safe_name(frame).strip(), safe_read(frame, "get_process_id"))
        if current_identity != identity:
            continue
        details = accessible_text(frame)
        refusal = apply_refusal(details)
        if refusal:
            raise RuntimeError(f"production review exposed refusal/uncertain state ({refusal}): {details[:6000]!r}")
        # Navigation can reuse the same AT-SPI frame object. Require the review's
        # real button to be gone, then match the exact overview row and heading.
        review_controls_visible = any(
            showing(node) and safe_role(node) == pyatspi.ROLE_PUSH_BUTTON and
            safe_name(node).strip() == "Review release" for node in walk(frame))
        if not review_controls_visible and apply_overview_row(frame, uuid, display_name, release_tag):
            return "overview"
    refusal = apply_refusal(review_text)
    if refusal:
        raise RuntimeError(f"production review exposed refusal/uncertain state ({refusal}): {review_text[:6000]!r}")
    return None


def apply_refusal(text_value):
    lowered = text_value.casefold()
    markers = (
        "listed in the official gnome catalog", "catalog status unknown", "could not ",
        "unable to ", "refused", "failed to ", "installation error", "not supported",
    )
    return next((marker for marker in markers if marker in lowered), None)


def require_catalog_absence_result(result, uuid):
    expected = f"{uuid}: not found in official GNOME catalog"
    stdout = result.stdout[-1000:]
    stderr = result.stderr[-1000:]
    if result.returncode != 0 or stdout.strip() != expected or stderr.strip():
        raise RuntimeError(
            f"catalog-status preflight did not confirm absence for {uuid}: "
            f"exit={result.returncode} stdout={stdout!r} stderr={stderr!r}"
        )


def require_catalog_absence(executable, uuid):
    try:
        result = subprocess.run(
            [str(executable), "catalog-status", uuid], timeout=15,
            check=False, capture_output=True, text=True,
        )
    except (OSError, subprocess.TimeoutExpired) as error:
        raise RuntimeError(f"catalog-status preflight failed for {uuid}: {str(error)[:1000]}") from error
    require_catalog_absence_result(result, uuid)


def apply_repository_uri(expected):
    """Build the launch URI from the separately verified repository identity."""
    match = re.fullmatch(r"https://github\.com/([A-Za-z0-9-]+)/([A-Za-z0-9._-]+)",
                         str(expected.get("repository_url", "")), re.IGNORECASE)
    if not match:
        raise RuntimeError("resolved apply repository URL is not a canonical GitHub repository")
    owner, repository = (part.lower() for part in match.groups())
    return f"extstream://install/github/{owner}/{repository}"


def verify_apply_fixture(data, state, uuid):
    """Require the original coherent session roots to lack the reviewed target."""
    data = pathlib.Path(data)
    state = pathlib.Path(state)
    target = data / "gnome-shell/extensions" / uuid
    registry = state / "state.json"
    if os.path.lexists(target):
        raise RuntimeError(f"original apply fixture already contains target tree: {target}")
    if os.path.lexists(registry):
        if registry.is_symlink() or not registry.is_file():
            raise RuntimeError(f"original apply fixture has a non-regular registry: {registry}")
        value = json.loads(registry.read_text())
        sources = value.get("sources", []) if isinstance(value, dict) else None
        if not isinstance(sources, list):
            raise RuntimeError("original apply fixture has an invalid registry source list")
        if any(isinstance(row, dict) and row.get("uuid") == uuid for row in sources):
            raise RuntimeError(f"original apply fixture already registers target UUID: {uuid}")
    companion = data / "gnome-shell/extensions/extstream@vyachean.github.io"
    receipt = data / "extstream-companion-install/receipt.json"
    if not companion.is_dir() or not receipt.is_file():
        raise RuntimeError("original apply fixture lacks its recognized companion and receipt")


def require_pinned_preview(details):
    """Fail closed unless the visible production review matches the pinned release."""
    expected = {
        "UUID": PINNED_RELEASE["uuid"],
        "Repository URL": PINNED_RELEASE["repository_url"],
        "Repository ID": PINNED_RELEASE["repository_id"],
        "Owner ID": PINNED_RELEASE["owner_id"],
        "Release tag": PINNED_RELEASE["release_tag"],
        "Release ID": PINNED_RELEASE["release_id"],
        "Asset": PINNED_RELEASE["asset_name"],
        "Asset ID": PINNED_RELEASE["asset_id"],
        "Published digest": PINNED_RELEASE["digest"],
        "GNOME major": PINNED_RELEASE["gnome_major"],
    }
    lines = details.splitlines()
    for label, value in expected.items():
        matches = [line for line in lines if line.startswith(f"{label}: ")]
        if matches != [f"{label}: {value}"]:
            raise RuntimeError(f"pinned production preview drift for {label}: expected {value!r}, got {matches!r}")


def require_single_registered_source(before_bytes, after_bytes):
    """Require exactly the reviewed release to be added, with notify mode only."""
    before = json.loads(before_bytes) if before_bytes else {"version": 1, "sources": [], "automatic": [], "deliveries": []}
    after = json.loads(after_bytes)
    if (not isinstance(after, dict) or after.get("version") != 1 or
            set(after) - {"version", "sources", "deliveries", "automatic"} or
            not isinstance(after.get("sources"), list) or
            not isinstance(after.get("deliveries", []), list) or
            not isinstance(after.get("automatic", []), list)):
        raise RuntimeError(f"production apply wrote an unexpected registry schema: {after!r}")
    sources_before = before.get("sources", [])
    sources_after = after.get("sources", [])
    uuid = PINNED_RELEASE["uuid"]
    if any(source.get("uuid") == uuid for source in sources_before):
        raise RuntimeError(f"pinned apply fixture UUID already existed before review: {uuid}")
    added = [source for source in sources_after if source.get("uuid") == uuid]
    if len(added) != 1 or len(sources_after) != len(sources_before) + 1:
        raise RuntimeError(f"production apply did not add exactly one reviewed source: {len(added)} matching, "
                           f"{len(sources_before)} before, {len(sources_after)} after")
    source = added[0]
    if (not isinstance(source, dict) or
            set(source) - {"uuid", "repository", "asset_name", "release_tag", "accepted_asset", "installed", "previous"} or
            not {"uuid", "repository", "asset_name", "release_tag", "accepted_asset", "installed"}.issubset(source) or
            not isinstance(source.get("repository"), dict) or
            set(source["repository"]) != {"repository_id", "owner_id", "url"} or
            not isinstance(source.get("accepted_asset"), dict) or
            set(source["accepted_asset"]) != {"release_id", "asset_id", "digest"} or
            not isinstance(source.get("installed"), dict) or
            set(source["installed"]) != {"path", "fingerprint", "asset"} or source.get("previous") is not None):
        raise RuntimeError(f"registered source does not match the serialized Rust state schema: {source!r}")
    expected = {
        "uuid": uuid,
        "repository": {"repository_id": int(PINNED_RELEASE["repository_id"]),
                       "owner_id": int(PINNED_RELEASE["owner_id"]),
                       "url": PINNED_RELEASE["repository_url"]},
        "asset_name": PINNED_RELEASE["asset_name"],
        "release_tag": PINNED_RELEASE["release_tag"],
        "accepted_asset": {"release_id": int(PINNED_RELEASE["release_id"]),
                           "asset_id": int(PINNED_RELEASE["asset_id"]),
                           "digest": PINNED_RELEASE["digest"]},
    }
    if any(source.get(key) != value for key, value in expected.items()):
        raise RuntimeError(f"registered source does not match the pinned reviewed identity: {source!r}")
    installed = source.get("installed")
    if (not isinstance(installed, dict) or installed.get("asset") != expected["accepted_asset"] or
            not re.fullmatch(r"sha256:[0-9a-f]{64}", str(installed.get("fingerprint", "")))):
        raise RuntimeError(f"registered installed fingerprint is missing or not bound to the reviewed release: {installed!r}")
    before_other = [source for source in sources_before if source.get("uuid") != uuid]
    after_other = [source for source in sources_after if source.get("uuid") != uuid]
    if before_other != after_other:
        raise RuntimeError("production apply changed an unrelated registry source")
    if after.get("automatic", []) != before.get("automatic", []) or uuid in after.get("automatic", []):
        raise RuntimeError("production apply changed automatic authorization or enabled automatic mode")
    if after.get("deliveries", []) != before.get("deliveries", []):
        raise RuntimeError("production apply changed an unrelated pending delivery record")
    untouched_before = {key: value for key, value in before.items() if key not in ("sources", "automatic", "deliveries")}
    untouched_after = {key: value for key, value in after.items() if key not in ("sources", "automatic", "deliveries")}
    if untouched_before != untouched_after:
        raise RuntimeError("production apply changed unrelated registry metadata")
    return source


def activate(node):
    try:
        actions = node.queryAction()
        for index in range(actions.nActions):
            if actions.getName(index).lower() in ("click", "activate", "toggle", "expand"):
                if actions.doAction(index):
                    return True
    except Exception:
        return False
    return False


def visible_named_control(frame, role, name):
    matches = [node for node in walk(frame) if (role is None or safe_role(node) == role) and showing(node)
               and safe_name(node).strip().casefold() == name.casefold()]
    if len(matches) != 1:
        raise RuntimeError(f"expected one visible accessible {name!r} control, found {len(matches)}; AT-SPI:\n"
                           + diagnostics(frame))
    return matches[0]


def node_extents(node):
    try:
        component = node.queryComponent()
        extents = component.getExtents(pyatspi.WINDOW_COORDS)
        values = (int(extents.x), int(extents.y), int(extents.width), int(extents.height))
    except Exception as error:
        raise RuntimeError(f"AT-SPI did not expose verified WINDOW_COORDS extents: {str(error)[:300]}") from error
    if values[0] < 0 or values[1] < 0 or values[2] <= 0 or values[3] <= 0:
        raise RuntimeError(f"AT-SPI returned invalid or offscreen control extents: {values!r}")
    return values


def compositor_origin(root_bounds, frame_bounds, buffer_bounds):
    """Relate root WINDOW_COORDS extents to the exact Mutter frame or buffer."""
    rx, ry, rw, rh = root_bounds
    fx, fy, fw, fh = frame_bounds
    bx, by, bw, bh = buffer_bounds
    if min(rw, rh, fw, fh, bw, bh) <= 0:
        raise RuntimeError(f"invalid root/frame/buffer dimensions: {root_bounds!r}/{frame_bounds!r}/{buffer_bounds!r}")
    candidates = []
    if (rw, rh) == (fw, fh):
        candidates.append((fx - rx, fy - ry, "frame"))
    if (rw, rh) == (bw, bh):
        candidates.append((bx - rx, by - ry, "buffer"))
    origins = {(candidate[0], candidate[1]) for candidate in candidates}
    if not candidates:
        raise RuntimeError(f"root WINDOW_COORDS size matches neither Mutter frame nor buffer: "
                           f"root={root_bounds!r} frame={frame_bounds!r} buffer={buffer_bounds!r}")
    if len(origins) != 1:
        raise RuntimeError(f"ambiguous root WINDOW_COORDS origin for frame/buffer: "
                           f"root={root_bounds!r} frame={frame_bounds!r} buffer={buffer_bounds!r}")
    frame_contains_buffer = (fx <= bx and fy <= by and bx + bw <= fx + fw and by + bh <= fy + fh)
    buffer_contains_frame = (bx <= fx and by <= fy and fx + fw <= bx + bw and fy + fh <= by + bh)
    if not (frame_contains_buffer or buffer_contains_frame):
        raise RuntimeError(f"Mutter frame and buffer have incompatible origins: {frame_bounds!r}/{buffer_bounds!r}")
    ox, oy = next(iter(origins))
    return ox, oy, "+".join(candidate[2] for candidate in candidates)


def global_control_extents(frame, node, info, allow_outside_root=False):
    root_bounds = node_extents(frame)
    control = node_extents(node)
    rx, ry, rw, rh = root_bounds
    x, y, width, height = control
    if not allow_outside_root and (x < rx or y < ry or x + width > rx + rw or y + height > ry + rh):
        raise RuntimeError(f"control WINDOW_COORDS extents {control!r} exceed root extents {root_bounds!r}")
    ox, oy, basis = compositor_origin(root_bounds, info["bounds"], info["buffer"])
    translated = (ox + x, oy + y, width, height)
    print(f"Verified geometry frame={info['bounds']!r} buffer={info['buffer']!r} "
          f"root_window={root_bounds!r} control_window={control!r} "
          f"origin_basis={basis!r} control_global={translated!r}")
    return translated


def scroll_pane_for(frame, node):
    matches = [ancestor for candidate, ancestors in walk_with_ancestors(frame)
               if candidate is node or candidate == node for ancestor in ancestors
               if safe_role(ancestor) == pyatspi.ROLE_SCROLL_PANE]
    if not matches:
        raise RuntimeError(f"no actual scroll-pane ancestor for {safe_name(node)!r}")
    return matches[-1]


def fully_inside(inner, outer):
    x, y, width, height = inner
    ox, oy, outer_width, outer_height = outer
    return (width > 0 and height > 0 and x >= ox and y >= oy and
            x + width <= ox + outer_width and y + height <= oy + outer_height)


def inside_review_viewport(frame, node, info):
    control = global_control_extents(frame, node, info, allow_outside_root=True)
    pane = scroll_pane_for(frame, node)
    viewport = global_control_extents(frame, pane, info)
    root = info["bounds"]
    return fully_inside(control, root) and fully_inside(control, viewport), control, viewport


def scroll_until_inside_viewport(frame, node, keyboard, identity, info, max_pages=8):
    for attempt in range(max_pages + 1):
        if not showing(node):
            raise RuntimeError(f"viewport target stopped SHOWING: {safe_name(node)!r}")
        inside, control, viewport = inside_review_viewport(frame, node, info)
        if inside:
            return control, viewport
        if attempt == max_pages:
            break
        # Real PageDown/PageUp events are bounded and followed by fresh geometry.
        control_y = control[1] + control[3] // 2
        viewport_y = viewport[1] + viewport[3] // 2
        tap_virtual_key(keyboard, 109 if control_y >= viewport_y else 104)
        time.sleep(0.08)
        info = compositor_window_call("InspectWindow", *identity)
        if not info["focused"]:
            raise RuntimeError("exact review window lost foreground during bounded viewport scrolling")
    raise RuntimeError(f"{safe_name(node)!r} remained outside the real review viewport "
                       f"after {max_pages} bounded scroll events: control={control!r} "
                       f"viewport={viewport!r}")


def prepare_add_after_detail_collapse(review, identity, keyboard):
    expander = visible_named_control(review, pyatspi.ROLE_LIST_ITEM, "Technical details")
    info = require_window_focus(identity)
    scroll_until_inside_viewport(review, expander, keyboard, identity, info)
    activate_compositor_control(expander, review, identity)
    if not wait_state(expander, pyatspi.STATE_EXPANDED, False, timeout=5):
        raise RuntimeError(f"Technical details did not report collapsed state after the real click; "
                           f"AT-SPI:\n{diagnostics(review)}")

    previous_geometry = None
    stable_geometry = 0
    deadline = time.monotonic() + 3
    while time.monotonic() < deadline and stable_geometry < 2:
        button = visible_named_control(review, pyatspi.ROLE_PUSH_BUTTON, "Add extension")
        geometry = node_extents(button)
        stable_geometry = stable_geometry + 1 if geometry == previous_geometry else 0
        previous_geometry = geometry
        time.sleep(0.1)
    if stable_geometry < 2:
        raise RuntimeError(f"review geometry did not settle after Technical details collapse: "
                           f"last={previous_geometry!r}; AT-SPI:\n{diagnostics(review)}")

    notify_radio = mode_radio(review, "Notify me (recommended)")
    auto_radio = mode_radio(review, "Apply automatically")
    try:
        if not safe_state(notify_radio).contains(pyatspi.STATE_CHECKED):
            raise RuntimeError("Notify radio lost its selected state after Technical details collapse")
        if safe_state(auto_radio).contains(pyatspi.STATE_CHECKED):
            raise RuntimeError("Apply automatically became selected after Technical details collapse")
    except AttributeError as error:
        raise RuntimeError("AT-SPI did not expose mode radio selection state after collapse") from error

    button = visible_named_control(review, pyatspi.ROLE_PUSH_BUTTON, "Add extension")
    if not safe_state(button).contains(pyatspi.STATE_SENSITIVE):
        raise RuntimeError("Add extension remained insensitive after exact release review and Notify selection")
    info = require_window_focus(identity)
    scroll_until_inside_viewport(review, button, keyboard, identity, info)
    # Geometry or AT-SPI proxies can change after scrolling: re-query both.
    button = visible_named_control(review, pyatspi.ROLE_PUSH_BUTTON, "Add extension")
    info = require_window_focus(identity)
    inside, rect, viewport = inside_review_viewport(review, button, info)
    if not inside:
        raise RuntimeError(f"Add extension is SHOWING but not wholly inside root and scroll-pane viewport: "
                           f"rect={rect!r} viewport={viewport!r} root={info['bounds']!r}")
    if not safe_state(button).contains(pyatspi.STATE_SENSITIVE):
        raise RuntimeError("re-located Add extension became insensitive after bounded viewport scrolling")
    return button


def _mutter_call(connection, path, interface, method, parameters=None, reply_type=None):
    from gi.repository import Gio
    return connection.call_sync(
        "org.gnome.Mutter.RemoteDesktop", path, interface, method, parameters,
        reply_type, Gio.DBusCallFlags.NONE, 1000, None,
    )


def _require_mutter_method(xml, interface_name, method_name, input_signature, output_signature=""):
    root = ET.fromstring(xml)
    for interface in root.findall("interface"):
        if interface.get("name") != interface_name:
            continue
        for method in interface.findall("method"):
            if method.get("name") != method_name:
                continue
            incoming = "".join(arg.get("type", "") for arg in method.findall("arg")
                               if arg.get("direction", "in") == "in")
            outgoing = "".join(arg.get("type", "") for arg in method.findall("arg")
                               if arg.get("direction", "in") == "out")
            if incoming == input_signature and outgoing == output_signature:
                return
            raise RuntimeError(f"Mutter method signature mismatch for {method_name}: "
                               f"input={incoming!r} output={outgoing!r}")
    raise RuntimeError(f"Mutter session bus lacks {interface_name}.{method_name}")


def create_virtual_keyboard():
    """Create a bounded keyboard session through Mutter's real session bus API."""
    from gi.repository import Gio
    address = Gio.dbus_address_get_for_bus_sync(Gio.BusType.SESSION, None)
    flags = (Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT |
             Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION)
    connection = Gio.DBusConnection.new_for_address_sync(address, flags, None, None)
    root_path = "/org/gnome/Mutter/RemoteDesktop"
    session_path = None
    keyboard = None
    session_iface = "org.gnome.Mutter.RemoteDesktop.Session"
    try:
        root_xml = _mutter_call(connection, root_path, "org.freedesktop.DBus.Introspectable", "Introspect")
        _require_mutter_method(root_xml.unpack()[0], "org.gnome.Mutter.RemoteDesktop", "CreateSession", "", "o")
        created = _mutter_call(connection, root_path, "org.gnome.Mutter.RemoteDesktop", "CreateSession")
        session_path = created.unpack()[0]
        if not isinstance(session_path, str) or not session_path.startswith(root_path + "/"):
            raise RuntimeError(f"Mutter returned an unexpected virtual keyboard session path: {session_path!r}")
        keyboard = {"connection": connection, "path": session_path, "active": False}
        session_xml = _mutter_call(connection, session_path, "org.freedesktop.DBus.Introspectable", "Introspect")
        session_xml = session_xml.unpack()[0]
        _require_mutter_method(session_xml, session_iface, "Start", "")
        _require_mutter_method(session_xml, session_iface, "Stop", "")
        _require_mutter_method(session_xml, session_iface, "NotifyKeyboardKeycode", "ub")
        _mutter_call(connection, session_path, session_iface, "Start")
        keyboard["active"] = True
        return keyboard
    except Exception:
        if session_path is not None:
            try:
                _mutter_call(connection, session_path, session_iface, "Stop")
            except Exception:
                pass
        try:
            connection.close_sync(None)
        except Exception:
            pass
        raise


def compositor_window_call(method, title, pid, x=None, y=None, width=None, height=None):
    from gi.repository import Gio, GLib
    if method not in ("FocusWindow", "InspectWindow", "MovePointer", "ClickPrimary"):
        raise RuntimeError(f"unsupported CI compositor request: {method!r}")
    address = Gio.dbus_address_get_for_bus_sync(Gio.BusType.SESSION, None)
    flags = (Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT |
             Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION)
    connection = Gio.DBusConnection.new_for_address_sync(address, flags, None, None)
    try:
        if method in ("MovePointer", "ClickPrimary"):
            if (type(x) is not int or type(y) is not int or type(width) is not int or
                    type(height) is not int or x < 0 or y < 0 or x > 16384 or y > 16384 or
                    width <= 0 or height <= 0 or width > 16384 or height > 16384):
                raise RuntimeError("CI compositor pointer target is outside the bounded coordinate range")
            parameters = GLib.Variant("(suiiii)", (title, pid, x, y, width, height))
        else:
            parameters = GLib.Variant("(su)", (title, pid))
        reply = connection.call_sync(
            "org.vyachean.Extstream.CiInputFixture", "/org/vyachean/Extstream/CiInputFixture",
            "org.vyachean.Extstream.CiInputFixture", method,
            parameters, None, Gio.DBusCallFlags.NONE, 1000, None,
        )
        if reply.get_type_string() != "(biiiiiiiiii)":
            raise RuntimeError("CI compositor fixture returned an unexpected D-Bus tuple signature")
        values = reply.unpack()
        if len(values) != 11 or not isinstance(values[0], bool):
            raise RuntimeError("CI compositor fixture returned an invalid bounded window record")
        focused_now, x, y, width, height, bx, by, bw, bh, pointer_x, pointer_y = values
        bounds = (int(x), int(y), int(width), int(height))
        buffer = (int(bx), int(by), int(bw), int(bh))
        pointer = (int(pointer_x), int(pointer_y))
        if (bounds[0] < 0 or bounds[1] < 0 or bounds[0] > 16384 or bounds[1] > 16384 or
                bounds[2] <= 0 or bounds[3] <= 0 or
                buffer[0] < 0 or buffer[1] < 0 or buffer[0] > 16384 or buffer[1] > 16384 or
                bounds[2] > 16384 or bounds[3] > 16384 or buffer[2] <= 0 or buffer[3] <= 0 or
                buffer[2] > 16384 or buffer[3] > 16384 or
                pointer[0] < 0 or pointer[1] < 0 or pointer[0] > 16384 or pointer[1] > 16384):
            raise RuntimeError(f"CI compositor fixture returned invalid geometry/pointer: "
                               f"frame={bounds!r} buffer={buffer!r} pointer={pointer!r}")
        return {"focused": focused_now, "bounds": bounds, "buffer": buffer, "pointer": pointer,
                "title": title, "pid": pid}
    finally:
        connection.close_sync(None)


def unique_window_target(records, title, pid):
    """Select exactly one bounded title/PID record; mirror the Shell fixture contract."""
    if not isinstance(title, str) or not title or len(title) > 180 or not isinstance(pid, int) or pid <= 1:
        raise RuntimeError("invalid bounded compositor title/PID target")
    matches = [record for record in records
               if record.get("title") == title and record.get("pid") == pid]
    if len(matches) != 1:
        raise RuntimeError(f"expected one compositor target for title/PID, found {len(matches)}")
    return matches[0]


def verify_review_process(frame, executable, expected_uri):
    title = safe_name(frame).strip()
    pid = safe_read(frame, "get_process_id")
    if not isinstance(pid, int) or pid <= 1 or not title or len(title) > 180:
        raise RuntimeError("AT-SPI review lacks a bounded title and verified process PID")
    try:
        entrypoint = (pathlib.Path(os.environ["XDG_DATA_HOME"]) / "gnome-shell/extensions"
                      / "extstream@vyachean.github.io/install-link-app.js")
        if not gjs_owner_matches(pid, executable, entrypoint, expected_uri, process_matches(executable)):
            raise RuntimeError("AT-SPI review PID does not match trusted GJS argv and active Extstream ancestry")
    except (OSError, ValueError, IndexError) as error:
        raise RuntimeError(f"could not verify review title/PID process identity: {str(error)[:250]}") from error
    return title, pid


def require_window_focus(identity):
    info = compositor_window_call("FocusWindow", *identity)
    if not info["focused"]:
        raise RuntimeError(f"Mutter did not focus the exact review window before input: "
                           f"title={identity[0]!r} pid={identity[1]} rect={info['bounds']!r}")
    return info


def click_compositor_target(identity, frame, node):
    """Move and click through the CI Shell fixture's absolute Clutter seat pointer."""
    if len([candidate for candidate in walk(frame) if showing(candidate) is True
            and safe_role(candidate) == safe_role(node) and safe_name(candidate) == safe_name(node)]) != 1:
        raise RuntimeError("compositor pointer target is not a unique visible AT-SPI node")
    initial_info = compositor_window_call("InspectWindow", *identity)
    if not initial_info["focused"]:
        raise RuntimeError("Mutter focus changed before absolute pointer input")
    bounds = global_control_extents(frame, node, initial_info)
    wx, wy, ww, wh = initial_info["bounds"]
    x, y, width, height = bounds
    target = (x + width // 2, y + height // 2)
    if (x < wx or y < wy or x + width > wx + ww or y + height > wy + wh or
            target[0] >= wx + ww or target[1] >= wy + wh):
        raise RuntimeError(f"AT-SPI extents {bounds!r} are outside exact foreground window "
                           f"{initial_info['bounds']!r}")
    initial = initial_info["pointer"]
    observations = [initial]
    observed = initial
    for move_number in range(3):
        if observed == target:
            break
        moved = compositor_window_call("MovePointer", *identity, x, y, width, height)
        if not moved["focused"]:
            raise RuntimeError("exact review window lost foreground during absolute pointer movement")
        # Let the compositor process this event before observing it. A subsequent
        # MovePointer call is a distinct event, allowing constrained axes to progress.
        time.sleep(0.05)
        inspected = compositor_window_call("InspectWindow", *identity)
        if not inspected["focused"]:
            raise RuntimeError("exact review window lost foreground while verifying pointer movement")
        observed = inspected["pointer"]
        observations.append(observed)
        if observed == target:
            break
        if observed == observations[-2]:
            raise RuntimeError(f"absolute pointer made no progress after move {move_number + 1}: "
                               f"target={target!r} observations={observations!r} extents={bounds!r}")
    if observed != target:
        raise RuntimeError(f"absolute pointer did not reach control center in 3 moves: "
                           f"target={target!r} observations={observations!r} extents={bounds!r}")
    clicked = compositor_window_call("ClickPrimary", *identity, x, y, width, height)
    if not clicked["focused"] or clicked["pointer"] != target:
        raise RuntimeError(f"primary click did not retain verified foreground/coordinates: "
                           f"target={target!r} actual={clicked!r}")
    deadline = time.monotonic() + 1.0
    final = clicked["pointer"]
    while final != target and time.monotonic() < deadline:
        time.sleep(0.02)
        final = compositor_window_call("InspectWindow", *identity)["pointer"]
        if final == target:
            break
    if final != target:
        raise RuntimeError(f"pointer moved after primary click: initial={initial!r} "
                           f"target={target!r} final={final!r} extents={bounds!r}")
    time.sleep(0.10)  # allow the Shell fixture's scheduled release to run in its main loop
    print(f"Clutter pointer click title={identity[0]!r} pid={identity[1]} initial={initial!r} "
          f"target={target!r} final={final!r} global_control={bounds!r} "
          f"frame={initial_info['bounds']!r} buffer={initial_info['buffer']!r}")


def send_virtual_key(keyboard, keycode, pressed):
    from gi.repository import GLib
    if keycode not in (15, 28, 42, 57, 104, 109) or not isinstance(pressed, bool):
        raise RuntimeError(f"unsupported Mutter virtual key event: {keycode!r}/{pressed!r}")
    _mutter_call(keyboard["connection"], keyboard["path"],
                 "org.gnome.Mutter.RemoteDesktop.Session", "NotifyKeyboardKeycode",
                 GLib.Variant("(ub)", (keycode, pressed)))


def tap_virtual_key(keyboard, keycode):
    send_virtual_key(keyboard, keycode, True)
    send_virtual_key(keyboard, keycode, False)


def close_virtual_keyboard(keyboard):
    try:
        if keyboard.get("active"):
            keyboard["active"] = False
            _mutter_call(keyboard["connection"], keyboard["path"],
                         "org.gnome.Mutter.RemoteDesktop.Session", "Stop")
    finally:
        # The Mutter remote session is bound to this D-Bus connection. Closing
        # it also guarantees teardown if Stop returned an error.
        keyboard["connection"].close_sync(None)


def activate_compositor_control(node, frame, identity):
    """Activate an exact visible control with the CI Shell's verified absolute pointer."""
    target_role, target_name = safe_role(node), safe_name(node)
    if not target_name or len([candidate for candidate in walk(frame)
                               if showing(candidate) and safe_role(candidate) == target_role
                               and safe_name(candidate) == target_name]) != 1:
        raise RuntimeError(f"keyboard target is not a unique visible node: role={target_role!r} "
                           f"name={target_name!r}; AT-SPI:\n{diagnostics(frame)}")
    try:
        require_window_focus(identity)
        click_compositor_target(identity, frame, node)
    except Exception as error:
        if isinstance(error, RuntimeError) and "AT-SPI:" in str(error):
            raise
        raise RuntimeError(f"Clutter virtual pointer activation failed for "
                           f"role={target_role!r} name={target_name!r}: {str(error)[:300]}; "
                           f"AT-SPI:\n{diagnostics(frame)}") from error


def scroll_to_visible_identity(frame, fragment, keyboard, max_pages=8):
    for page in range(max_pages + 1):
        matches = [node for node in walk(frame) if showing(node) and fragment.casefold() in text(node).casefold()]
        # GTK can expose the same visible value through both a row and its
        # label. Collapse equal values, while refusing distinct identities.
        identities = {}
        for node in matches:
            identities.setdefault(text(node), node)
        if len(identities) == 1:
            node = next(iter(identities.values()))
            node_extents(node)
            return node
        if len(identities) > 1:
            raise RuntimeError(f"visible detail identity was ambiguous for {fragment!r}; "
                               f"AT-SPI:\n{diagnostics(frame)}")
        if page < max_pages:
            tap_virtual_key(keyboard, 109)  # Linux evdev KEY_PAGEDOWN
            time.sleep(0.05)
    raise RuntimeError(f"bounded detail scrolling did not reveal {fragment!r}; AT-SPI:\n{diagnostics(frame)}")


def gi_api_preflight():
    """Exercise the real PyGObject Gio names and session-bus connection path."""
    from gi.repository import Gio
    address_getter = getattr(Gio, "dbus_address_get_for_bus_sync", None)
    connection_factory = getattr(Gio.DBusConnection, "new_for_address_sync", None)
    if not callable(address_getter) or not callable(connection_factory):
        raise RuntimeError("PyGObject Gio session-bus address/connection API is unavailable")
    address = address_getter(Gio.BusType.SESSION, None)
    expected_address = os.environ.get("DBUS_SESSION_BUS_ADDRESS")
    if not expected_address or address != expected_address:
        raise RuntimeError("Gio session bus does not match the explicitly exported PAM bus address")
    if not address.startswith("unix:path="):
        raise RuntimeError("PAM session bus address is not the expected local Unix socket")
    socket_path = address.removeprefix("unix:path=").split(",", 1)[0]
    if not os.path.isabs(socket_path) or not os.path.exists(socket_path) or not __import__("stat").S_ISSOCK(os.stat(socket_path).st_mode):
        raise RuntimeError("PAM session bus address does not name an existing Unix socket")
    flags = (Gio.DBusConnectionFlags.AUTHENTICATION_CLIENT |
             Gio.DBusConnectionFlags.MESSAGE_BUS_CONNECTION)
    connection = connection_factory(address, flags, None, None)
    try:
        if not callable(getattr(connection, "close_sync", None)):
            raise RuntimeError("PyGObject Gio connection lacks close_sync cleanup")
        if not connection.get_unique_name():
            raise RuntimeError("Gio connected to the PAM socket without acquiring a bus unique name")
        from gi.repository import GLib
        reply = connection.call_sync("org.freedesktop.DBus", "/org/freedesktop/DBus",
                                     "org.freedesktop.DBus", "GetId", None,
                                     GLib.VariantType.new("(s)"), Gio.DBusCallFlags.NONE, 3000, None)
        if not reply.get_child_value(0).get_string():
            raise RuntimeError("PAM session bus returned an empty daemon ID")
    finally:
        connection.close_sync(None)


def focused(node):
    try:
        return safe_state(node).contains(pyatspi.STATE_FOCUSED)
    except Exception:
        return False


def wait_state(node, state, expected, timeout=2):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        try:
            if safe_state(node).contains(state) == expected:
                return True
        except Exception:
            pass
        time.sleep(0.05)
    try:
        return safe_state(node).contains(state) == expected
    except Exception:
        return False


def apply_reviewed_release(desktop, desktop_file, launch_env, diagnostics_dir, executable,
                           state, extension_trees, pending_trees):
    global ACTIVE_REVIEW
    uuid = PINNED_RELEASE["uuid"]
    registry = state / "state.json"
    enabled_before = subprocess.run(
        ["gsettings", "get", "org.gnome.shell", "enabled-extensions"],
        timeout=5, check=True, capture_output=True, text=True,
    ).stdout
    registry_before = registry.read_bytes() if registry.exists() else b""
    settings_before = subprocess.run(
        ["gsettings", "list-recursively", "org.gnome.shell"],
        timeout=5, check=True, capture_output=True, text=True,
    ).stdout
    pending_before = snapshot(pending_trees)
    installed_trees_before = snapshot(extension_trees)
    companion_trees = extension_trees / "extstream@vyachean.github.io"
    companion_receipt = extension_trees.parent.parent / "extstream-companion-install/receipt.json"
    companion_before = snapshot(companion_trees)
    receipt_before = snapshot(companion_receipt)
    mimeapps = [
        pathlib.Path(os.environ["XDG_CONFIG_HOME"]) / "mimeapps.list",
        pathlib.Path(os.environ["XDG_DATA_HOME"]) / "applications/mimeapps.list",
    ]
    mimeapps_before = tuple(snapshot(path) for path in mimeapps)
    mime_defaults_before = subprocess.run(
        ["gio", "mime", "x-scheme-handler/extstream"],
        timeout=5, check=True, capture_output=True, text=True,
    ).stdout
    timer_before = subprocess.run(
        ["systemctl", "--user", "show", "extstream-check.timer", "-p", "LoadState", "-p",
         "UnitFileState", "-p", "ActiveState"],
        timeout=5, check=True, capture_output=True, text=True,
    ).stdout
    extension = extension_trees / uuid
    extension_before = snapshot(extension)
    if extension_before is not None:
        raise RuntimeError(f"pinned production apply UUID already has an installed tree: {uuid}")
    if uuid in enabled_before:
        raise RuntimeError(f"pinned production apply UUID was already enabled: {uuid}")
    existing = json.loads(registry_before) if registry_before else {"sources": []}
    if any(source.get("uuid") == uuid for source in existing.get("sources", [])):
        raise RuntimeError(f"pinned production apply fixture UUID already existed before review: {uuid}")

    uri = apply_repository_uri(PINNED_RELEASE)
    repository_route = uri.removeprefix("extstream://install/github/")
    status, _stdout, stderr = launch_gio(desktop_file, uri, launch_env, diagnostics_dir, "apply")
    if status:
        raise RuntimeError(f"production apply GIO launch failed: {stderr!r}")
    deadline = time.monotonic() + 25
    review = None
    while time.monotonic() < deadline:
        for frame in windows(desktop):
            if showing(frame) and repository_route in accessible_text(frame):
                review = frame
                break
        if review:
            break
        time.sleep(0.2)
    if review is None:
        raise RuntimeError("pinned production apply review did not appear through AT-SPI")
    ACTIVE_REVIEW = review
    uri = apply_repository_uri(PINNED_RELEASE)
    review_identity = verify_review_process(review, executable, uri)
    # Focus and geometry are obtained from the actual compositor window, matched
    # by the verified GTK title and the exact trusted GJS PID.
    window_info = require_window_focus(review_identity)
    review_controls = [candidate for candidate in walk(review) if showing(candidate)]
    focused_control = next((item for item in review_controls if focused(item)), review)
    focused_states = safe_state(focused_control)
    widget_state = {
        "showing": bool(focused_states and focused_states.contains(pyatspi.STATE_SHOWING)),
        "visible": bool(focused_states and focused_states.contains(pyatspi.STATE_VISIBLE)),
        "focused": focused(focused_control),
        "sensitive": bool(focused_states and focused_states.contains(pyatspi.STATE_SENSITIVE)),
    }
    print(f"Input fixture focus title={review_identity[0]!r} pid={review_identity[1]} "
          f"rect={window_info['bounds']!r} focused_role="
          f"{safe_role(focused_control)!r} widget_state={widget_state!r} visible_widgets={len(review_controls)}")

    preview = visible_named_control(review, pyatspi.ROLE_PUSH_BUTTON, "Review release")
    activate_compositor_control(preview, review, review_identity)
    deadline = time.monotonic() + 45
    details = ""
    while time.monotonic() < deadline:
        details = accessible_dump(review)
        refusal = apply_refusal(details)
        if refusal:
            raise RuntimeError(f"production review refused the release ({refusal}): {details[:6000]!r}")
        if "technical details" in details.casefold() and "notify me (recommended)" in details.casefold():
            break
        time.sleep(0.2)
    if "technical details" not in details.casefold() or "notify me (recommended)" not in details.casefold():
        raise RuntimeError(f"production preview did not expose its technical details and Notify choice through "
                           f"AT-SPI; visible text={details[:6000]!r}; AT-SPI:\n{diagnostics(review)}")
    try:
        notify_radio = mode_radio(review, "Notify me (recommended)")
        auto_radio = mode_radio(review, "Apply automatically")
    except RuntimeError as error:
        raise RuntimeError(f"could not identify mode choices by their actual ActionRow titles: {error}; AT-SPI:\n"
                           + diagnostics(review)) from error
    activate_compositor_control(notify_radio, review, review_identity)
    if not wait_state(notify_radio, pyatspi.STATE_CHECKED, True):
        raise RuntimeError("Notify radio did not respond to the bounded real Space key event")
    try:
        if not safe_state(notify_radio).contains(pyatspi.STATE_CHECKED):
            raise RuntimeError("Notify radio button did not become selected")
        if safe_state(auto_radio).contains(pyatspi.STATE_CHECKED):
            raise RuntimeError("Apply automatically became selected instead of Notify me")
    except AttributeError as error:
        raise RuntimeError("AT-SPI did not expose mode radio selection state") from error

    # Select while mode rows are still in their original position; expanding
    # technical details may scroll them out of view in GTK.
    expander = visible_named_control(review, pyatspi.ROLE_LIST_ITEM, "Technical details")
    details_keyboard = create_virtual_keyboard()
    try:
        activate_compositor_control(expander, review, review_identity)
        if not wait_state(expander, pyatspi.STATE_EXPANDED, True, timeout=5):
            raise RuntimeError(f"Technical details did not report expanded state after the real Return event; "
                               f"AT-SPI:\n{diagnostics(review)}")
        digest_node = scroll_to_visible_identity(review, "published digest:", details_keyboard)
        window_info = require_window_focus(review_identity)
        scroll_until_inside_viewport(review, digest_node, details_keyboard, review_identity, window_info)
    finally:
        close_virtual_keyboard(details_keyboard)
    deadline = time.monotonic() + 5
    while time.monotonic() < deadline:
        details = accessible_dump(review)
        if "published digest:" in details.lower():
            break
        time.sleep(0.1)
    require_pinned_preview(details)
    if not showing(digest_node) or "published digest:" not in text(digest_node).casefold():
        raise RuntimeError(f"published digest identity stopped being visible after detail expansion; "
                           f"AT-SPI:\n{diagnostics(review)}")
    print(capture_review_screenshot())
    details_keyboard = create_virtual_keyboard()
    try:
        apply_button = prepare_add_after_detail_collapse(review, review_identity, details_keyboard)
    finally:
        close_virtual_keyboard(details_keyboard)
    activate_compositor_control(apply_button, review, review_identity)
    deadline = time.monotonic() + 60
    result_message = ""
    apply_outcome = None
    while time.monotonic() < deadline:
        result_message = accessible_text(review)
        apply_outcome = apply_outcome_state(
            review, desktop, review_identity, uuid, "Market Quotes", PINNED_RELEASE["release_tag"])
        if apply_outcome:
            break
        time.sleep(0.2)
    if not apply_outcome:
        raise RuntimeError(f"production apply did not show its exact completion label or transitioned overview row: "
                           f"{result_message!r}; AT-SPI:\n{diagnostics(review)}")
    if not registry.exists() or registry.read_bytes() == registry_before:
        raise RuntimeError("production apply showed completion without writing the registry")
    registry_after = registry.read_bytes()
    source = require_single_registered_source(registry_before, registry_after)
    if result_message and "could not confirm installation" in result_message:
        raise RuntimeError(f"production review reported an uncertain apply result: {result_message!r}")
    if snapshot(pending_trees) != pending_before:
        raise RuntimeError("production add changed the pending update tree")
    if snapshot(extension) is None:
        raise RuntimeError("production add did not create the reviewed installed extension tree")
    installed_trees_after = snapshot(extension_trees)
    unrelated_before = [entry for entry in installed_trees_before
                        if entry[0] != uuid and not entry[0].startswith(uuid + "/")]
    unrelated_after = [entry for entry in installed_trees_after
                       if entry[0] != uuid and not entry[0].startswith(uuid + "/")]
    if unrelated_before != unrelated_after:
        raise RuntimeError("production add changed an unrelated installed extension tree")
    installed_path = pathlib.Path(source["installed"]["path"])
    actual_fingerprint = installed_fingerprint(extension)
    if (installed_path != extension or source["installed"]["fingerprint"] != actual_fingerprint or
            not re.fullmatch(r"sha256:[0-9a-f]{64}", source["installed"]["fingerprint"])):
        raise RuntimeError(f"installed identity does not point to the intended fingerprinted extension tree: {source['installed']!r}")
    enabled_after = subprocess.run(
        ["gsettings", "get", "org.gnome.shell", "enabled-extensions"],
        timeout=5, check=True, capture_output=True, text=True,
    ).stdout
    if enabled_after != enabled_before or uuid in enabled_after:
        raise RuntimeError(f"production add changed GNOME enabled extensions: before={enabled_before!r} after={enabled_after!r}")
    if not close_frame(review):
        raise RuntimeError("AT-SPI did not expose a real close control after the production apply; AT-SPI:\n"
                           + diagnostics(review))
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline and process_matches(executable):
        time.sleep(0.1)
    if process_matches(executable):
        raise RuntimeError(f"production apply review process remained after GUI close: {process_matches(executable)!r}")
    ACTIVE_REVIEW = None
    settings_after = subprocess.run(
        ["gsettings", "list-recursively", "org.gnome.shell"],
        timeout=5, check=True, capture_output=True, text=True,
    ).stdout
    mime_defaults_after = subprocess.run(
        ["gio", "mime", "x-scheme-handler/extstream"],
        timeout=5, check=True, capture_output=True, text=True,
    ).stdout
    timer_after = subprocess.run(
        ["systemctl", "--user", "show", "extstream-check.timer", "-p", "LoadState", "-p",
         "UnitFileState", "-p", "ActiveState"],
        timeout=5, check=True, capture_output=True, text=True,
    ).stdout
    if (settings_after != settings_before or snapshot(companion_trees) != companion_before or
            snapshot(companion_receipt) != receipt_before or
            tuple(snapshot(path) for path in mimeapps) != mimeapps_before or
            mime_defaults_after != mime_defaults_before or timer_after != timer_before):
        raise RuntimeError("production add changed settings, companion, URI handler, or timer state")
    print("Production reviewed apply passed: exact independently resolved public release preview, explicit Notify mode, "
          "one added source/tree, preserved prior source fingerprints and mode, unchanged pending/companion/settings/timer, "
          f"and unchanged GNOME enabled set (completion={apply_outcome}). "
          f"uuid={uuid!r} release={PINNED_RELEASE['release_tag']!r} digest={PINNED_RELEASE['digest']!r}")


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


def trusted_gjs_path():
    """Mirror the CLI's root-owned fixed-path GJS trust decision."""
    for path in (pathlib.Path("/"), pathlib.Path("/usr"), pathlib.Path("/usr/bin")):
        info = path.lstat()
        if not path.is_dir() or path.is_symlink() or info.st_uid != 0 or info.st_mode & 0o022:
            raise RuntimeError(f"unsafe trusted GJS directory metadata: {path}")
    gjs = pathlib.Path("/usr/bin/gjs")
    info = gjs.lstat()
    if gjs.is_symlink():
        if info.st_uid != 0 or os.readlink(gjs) not in ("gjs-console", "/usr/bin/gjs-console"):
            raise RuntimeError("unexpected or unowned /usr/bin/gjs symlink")
        gjs = pathlib.Path("/usr/bin/gjs-console")
        info = gjs.lstat()
        if gjs.is_symlink():
            raise RuntimeError("/usr/bin/gjs-console must be a direct executable")
    if not gjs.is_file() or info.st_uid != 0 or info.st_mode & 0o022 or not info.st_mode & 0o111:
        raise RuntimeError(f"unsafe trusted GJS executable metadata: {gjs}")
    return gjs


def gjs_owner_matches(owner_pid, executable, entrypoint, uri, active, proc_root=pathlib.Path("/proc"), gjs_path="/usr/bin/gjs"):
    """Require the D-Bus owner to be the exact GJS child of a matching CLI."""
    gjs = trusted_gjs_path() if gjs_path == "/usr/bin/gjs" else pathlib.Path(gjs_path)
    proc_root = pathlib.Path(proc_root)
    try:
        owner_dir = proc_root / str(owner_pid)
        if os.stat(owner_dir / "exe").st_ino != gjs.stat().st_ino or os.stat(owner_dir / "exe").st_dev != gjs.stat().st_dev:
            return False
        argv = (owner_dir / "cmdline").read_bytes().split(b"\0")[:-1]
        expected = [os.fsencode(gjs), b"-m", os.fsencode(entrypoint), os.fsencode(uri)]
        if argv != expected:
            return False
        active_pids = {pid for pid, _ in active}
        current = owner_pid
        seen = set()
        while current > 1 and current not in seen:
            seen.add(current)
            status = (proc_root / str(current) / "status").read_text()
            parent_match = re.search(r"^PPid:\s+(\d+)$", status, re.MULTILINE)
            if parent_match is None:
                return False
            current = int(parent_match.group(1))
            if current in active_pids:
                parent_cmdline = (proc_root / str(current) / "cmdline").read_bytes().replace(b"\0", b" ").decode(errors="replace")
                return (os.path.realpath(proc_root / str(current) / "exe") == str(executable)
                        and "open-install-link" in parent_cmdline)
        return False
    except (OSError, ValueError, PermissionError):
        return False


def exact_cli_error(stderr):
    expected = "Open a canonical extstream://install/github/OWNER/REPOSITORY link; no source was changed"
    lines = stderr.splitlines()
    return (lines.count(expected) == 1
            and not any("Could not display the Extstream link error window" in line for line in lines))


def stop_child_if_running(child):
    if child.poll() is None:
        child.kill()
    return child.wait(timeout=3)


def launch_gio(desktop_file, uri, launch_env, diagnostics_dir, label):
    stdout_path = diagnostics_dir / f"{label}.stdout.log"
    stderr_path = diagnostics_dir / f"{label}.stderr.log"
    FAILURE_CONTEXT["launch_logs"].extend((stdout_path, stderr_path))
    with stdout_path.open("wb") as stdout_log, stderr_path.open("wb") as stderr_log:
        child = subprocess.Popen(
            ["gio", "launch", str(desktop_file), uri],
            stdin=subprocess.DEVNULL, stdout=stdout_log, stderr=stderr_log,
            env=launch_env,
        )
        try:
            status = child.wait(timeout=10)
        except subprocess.TimeoutExpired as error:
            stop_child_if_running(child)
            stdout = stdout_path.read_text(errors="replace")[-2000:]
            stderr = stderr_path.read_text(errors="replace")[-2000:]
            raise RuntimeError(
                f"{label} GIO launcher did not exit within 10s; stdout={stdout!r} stderr={stderr!r}"
            ) from error
    stdout = stdout_path.read_text(errors="replace")[-2000:]
    stderr = stderr_path.read_text(errors="replace")[-2000:]
    return status, stdout, stderr


def main(phase="cancel"):
    if phase == "gi-preflight":
        gi_api_preflight()
        return
    global ACTIVE_REVIEW
    global PINNED_RELEASE
    home = pathlib.Path.home()
    desktop_file = home / ".local/share/applications/extstream-install-link.desktop"
    expected_exec = f"Exec={home}/extstream open-install-link %u"
    if not desktop_file.is_file() or expected_exec not in desktop_file.read_text():
        raise RuntimeError("setup-created production desktop handler is missing or names another executable")
    executable = home / "extstream"
    if not executable.is_file() or not os.access(executable, os.X_OK):
        raise RuntimeError("verified production CLI is unavailable")

    if phase == "apply":
        expected_path = pathlib.Path(os.environ["EXTSTREAM_APPLY_EXPECTED"])
        PINNED_RELEASE = json.loads(expected_path.read_text())
        required = ("repository_url", "repository_id", "owner_id", "uuid", "release_tag", "release_id",
                    "asset_name", "asset_id", "digest", "gnome_major")
        if any(not PINNED_RELEASE.get(key) for key in required):
            raise RuntimeError("resolved apply release expectation is incomplete")
        data = pathlib.Path(os.environ["XDG_DATA_HOME"])
        state = pathlib.Path(os.environ["XDG_STATE_HOME"]) / "extstream"
        verify_apply_fixture(data, state, PINNED_RELEASE["uuid"])
        require_catalog_absence(executable, PINNED_RELEASE["uuid"])
        # Prove real Mutter virtual-keyboard focus and activation on a benign
        # mapped GTK control before opening the production review.
        desktop = pyatspi.Registry.getDesktop(0)
        FAILURE_CONTEXT["desktop"] = desktop
        probe_accessibility(desktop)
        launch_env = os.environ.copy()
        launch_env.pop("EXTSTREAM_GITHUB_TOKEN", None)
        diagnostics_dir = pathlib.Path(tempfile.mkdtemp(prefix="extstream-link-apply-"))
        apply_reviewed_release(
            pyatspi.Registry.getDesktop(0), desktop_file, launch_env, diagnostics_dir, executable,
            state, data / "gnome-shell/extensions", data / "gnome-shell/extension-updates",
        )
        return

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
    desktop = pyatspi.Registry.getDesktop(0)
    FAILURE_CONTEXT["desktop"] = desktop
    bus_info = probe_accessibility(desktop, prove_virtual_input=False)
    first = "extstream://install/github/vyachean/extstream"
    second = "extstream://install/github/vyachean/other-extension"
    launch_env = os.environ.copy()
    launch_env.pop("EXTSTREAM_GITHUB_TOKEN", None)
    malformed = subprocess.Popen(
        [str(executable), "open-install-link", "extstream://install/github/owner/repo?extra"],
        stdout=subprocess.DEVNULL,
        stderr=subprocess.PIPE,
        text=True,
        env=launch_env,
    )
    malformed_started = time.monotonic()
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
        time.sleep(0.2)
    if error_window is None:
        status = malformed.poll()
        stderr = (malformed.stderr.read() or "")[-2000:] if status is not None else ""
        if status is None:
            malformed.kill()
            status = malformed.wait(timeout=3)
            stderr = (malformed.stderr.read() or "")[-2000:]
        details = "\n".join(diagnostics(frame) for frame in windows(desktop))[:12000]
        raise RuntimeError("malformed production link did not show the expected bounded GUI error window; "
                           f"elapsed={time.monotonic() - malformed_started:.2f}s exit={status!r} "
                           f"stderr={stderr!r}; {bus_info}; AT-SPI:\n{details}"
                           + capture_atspi_failure())
    if not close_frame(error_window):
        details = diagnostics(error_window)
        stop_child_if_running(malformed)
        raise RuntimeError("AT-SPI did not expose a GUI close control for malformed-link error window; AT-SPI:\n" + details)
    try:
        malformed_status = malformed.wait(timeout=10)
    except subprocess.TimeoutExpired:
        stop_child_if_running(malformed)
        raise RuntimeError("malformed-link error process did not close after the GUI close action")
    if malformed_status != 1:
        raise RuntimeError(f"malformed production link exited {malformed_status}, expected CLI error status 1")
    malformed_stderr = malformed.stderr.read() or ""
    if not exact_cli_error(malformed_stderr):
        raise RuntimeError(f"malformed production link stderr mismatch: {malformed_stderr[-2000:]!r}")

    owners_before = subprocess.run(
        ["gdbus", "call", "--session", "--dest", "org.freedesktop.DBus", "--object-path",
         "/org/freedesktop/DBus", "--method", "org.freedesktop.DBus.GetNameOwner",
         "org.vyachean.Extstream.InstallLink"], timeout=3, check=False, capture_output=True, text=True,
    )
    if owners_before.returncode == 0:
        raise RuntimeError("production review application already had a D-Bus name owner before GIO launch")
    diagnostics_dir = pathlib.Path(tempfile.mkdtemp(prefix="extstream-link-launch-"))
    status, _stdout, stderr = launch_gio(desktop_file, first, launch_env, diagnostics_dir, "initial")
    if status:
        raise RuntimeError(f"production GIO launch failed: {stderr!r}")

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
    owners_after = subprocess.run(
        ["gdbus", "call", "--session", "--dest", "org.freedesktop.DBus", "--object-path",
         "/org/freedesktop/DBus", "--method", "org.freedesktop.DBus.GetNameOwner",
         "org.vyachean.Extstream.InstallLink"], timeout=3, check=False, capture_output=True, text=True,
    )
    if owners_after.returncode != 0:
        raise RuntimeError("visible production review has no clean application D-Bus name owner")
    owner_name = re.search(r"'(:[0-9.]+)'", owners_after.stdout)
    if owner_name is None:
        raise RuntimeError(f"could not identify production review D-Bus owner: {owners_after.stdout[-1000:]!r}")
    owner_pid_result = subprocess.run(
        ["gdbus", "call", "--session", "--dest", "org.freedesktop.DBus", "--object-path",
         "/org/freedesktop/DBus", "--method", "org.freedesktop.DBus.GetConnectionUnixProcessID",
         owner_name.group(1)], timeout=3, check=False, capture_output=True, text=True,
    )
    owner_pid_match = re.search(r"uint32 (\d+)", owner_pid_result.stdout)
    if owner_pid_result.returncode != 0 or owner_pid_match is None:
        raise RuntimeError(f"could not identify production review D-Bus owner process: {owner_pid_result.stderr[-1000:]!r}")
    owner_pid = int(owner_pid_match.group(1))
    active = process_matches(executable)
    if not active:
        raise RuntimeError("visible review was not owned by a running production Extstream CLI process")
    installed_entrypoint = extension / "install-link-app.js"
    if not gjs_owner_matches(owner_pid, executable, installed_entrypoint, first, active):
        raise RuntimeError(f"review D-Bus owner pid={owner_pid} was not the exact trusted GJS child launch; production CLI processes={active!r}")
    active_pids = {pid for pid, _ in active}

    status, _stdout, stderr = launch_gio(desktop_file, second, launch_env, diagnostics_dir, "concurrent")
    if status:
        raise RuntimeError(f"concurrent production GIO launch failed: {stderr!r}")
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
    deadline = time.monotonic() + 10
    while time.monotonic() < deadline and (pathlib.Path("/proc") / str(owner_pid)).exists():
        time.sleep(0.1)
    if (pathlib.Path("/proc") / str(owner_pid)).exists():
        raise RuntimeError(f"production GJS owner process {owner_pid} remained after cancelling the review")
    owners_closed = subprocess.run(
        ["gdbus", "call", "--session", "--dest", "org.freedesktop.DBus", "--object-path",
         "/org/freedesktop/DBus", "--method", "org.freedesktop.DBus.GetNameOwner",
         "org.vyachean.Extstream.InstallLink"], timeout=3, check=False, capture_output=True, text=True,
    )
    if owners_closed.returncode == 0:
        raise RuntimeError(f"production review D-Bus name still has an owner after close: {owners_closed.stdout[-500:]!r}")
    if process_matches(executable):
        raise RuntimeError(f"production launcher processes remained after close: {process_matches(executable)!r}")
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
    print("Production URI handler launch, visible canonical target, concurrent refusal, GUI close, and no-mutation checks passed. "
          f"target={first!r} app_owner_before={owners_before.stderr[-300:]!r} "
          f"app_owner_after={owners_after.stdout.strip()!r} app_owner_pid={owner_pid} "
          f"production_processes={active!r} AT-SPI={bus_info[:1600]!r}")
    print("Production cancel-only review passed with exact no-mutation snapshots.")


if __name__ == "__main__":
    try:
        if len(sys.argv) > 2 or (len(sys.argv) == 2 and sys.argv[1] not in ("gi-preflight", "cancel", "apply")):
            raise RuntimeError("usage: test-gnome-production-link.py [gi-preflight|cancel|apply]")
        main(sys.argv[1] if len(sys.argv) == 2 else "cancel")
    except Exception as error:
        if ACTIVE_REVIEW is not None:
            try:
                close_frame(ACTIVE_REVIEW)
            except Exception:
                pass
        import traceback
        print(f"Production link acceptance failed: {error}", file=sys.stderr)
        traceback.print_exc(file=sys.stderr)
        desktop = FAILURE_CONTEXT.get("desktop")
        if desktop is not None:
            try:
                frames = windows(desktop)
                tree = "\n".join(diagnostics(frame) for frame in frames)[:12000]
                print("Bounded accessible tree:\n" + (tree or "<no accessible frames>"), file=sys.stderr)
            except Exception as diagnostic_error:
                print(f"Accessible tree unavailable: {diagnostic_error!r}", file=sys.stderr)
        for path in FAILURE_CONTEXT.get("launch_logs", []):
            try:
                tail = path.read_text(errors="replace")[-2000:]
                print(f"{path.name} tail: {tail!r}", file=sys.stderr)
            except OSError as diagnostic_error:
                print(f"{path.name} unavailable: {diagnostic_error!r}", file=sys.stderr)
        raise SystemExit(1)
