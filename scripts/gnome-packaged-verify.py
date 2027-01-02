#!/usr/bin/env python3
"""Strict observations for the packaged companion native phase (CI-only).

Run as `python3 -I`. Every subcommand either prints an observation or raises,
so the calling shell fails closed. Nothing here mutates installed state.
"""
import ast
import hashlib
import io
import json
import os
import pathlib
import re
import stat
import subprocess
import sys
import urllib.request
import zipfile

CANONICAL_UUID = "extstream@vyachean.github.io"
GITHUB_API = "https://api.github.com"
LEGACY_MEMBERS = [
    "metadata.json", "extension.js", "prefs.js", "client.js", "poll.js", "config.js", "LICENSE",
]
CURRENT_MEMBERS = [
    "metadata.json", "extension.js", "prefs.js", "preferences-ui.js", "preferences-ui-composition.js", "preferences-ui-controls.js", "preferences-ui-lifecycle.js", "preferences-window-lifecycle.js", "preferences-refresh.js", "preferences-source-list.js", "preferences-source-flow.js", "preferences-source-review.js", "preferences-operation.js", "preferences-presentation.js", "preferences-overview.js", "preferences-add-view.js", "preferences-install-flow.js", "preferences-source-view.js", "client.js", "client-io.js", "client-flags.js", "client-process.js", "client-trust.js", "client-errors.js", "client-operations.js", "client-sources.js", "client-json.js", "client-views.js", "client-review.js", "poll.js", "config.js", "install-link.js", "install-link-app.js", "LICENSE",
]
# GNOME Shell extension state values: ENABLED is 1. DISABLED and INITIALIZED are not enabled.
NOT_ENABLED_STATES = (2, 6)


def fixture_membership_change_allowed(before_text, current_text, uuid):
    """Allow only an unchanged list or the fixture UUID being added/removed."""
    def parse_string_list(text):
        # gsettings prints an empty string array as the typed GVariant form
        # `@as []`; nonempty arrays are printed as Python-like string lists.
        # Accept only that exact optional type annotation, then use the
        # restricted literal parser below (never eval or a GVariant coercion).
        if text.startswith("@as "):
            text = text[4:]
        value = ast.literal_eval(text)
        assert isinstance(value, list), "extension setting is not a list"
        assert all(isinstance(item, str) for item in value), "extension setting has a non-string item"
        assert len(value) == len(set(value)), "extension setting has duplicate UUIDs"
        return value

    before = parse_string_list(before_text)
    current = parse_string_list(current_text)
    assert uuid not in before, "fixture UUID was present in the original extension list"
    assert set(current) in (set(before), set(before) | {uuid}), (
        f"unrelated extension-list mutation: before={before!r} current={current!r}"
    )
    assert [item for item in current if item != uuid] == before, (
        f"extension-list order or unrelated membership changed: before={before!r} current={current!r}"
    )


def sha(path):
    return hashlib.sha256(pathlib.Path(path).read_bytes()).hexdigest()


def snapshot(path):
    root = pathlib.Path(path)
    if not os.path.lexists(root):
        return "absent"
    st = os.lstat(root)
    if stat.S_ISREG(st.st_mode):
        return f"file {oct(stat.S_IMODE(st.st_mode))} sha256:{sha(root)}"
    lines = []
    for item in sorted(root.rglob("*")):
        rel = item.relative_to(root).as_posix()
        st = os.lstat(item)
        if stat.S_ISLNK(st.st_mode):
            lines.append(f"{rel} symlink {os.readlink(item)}")
        elif stat.S_ISDIR(st.st_mode):
            lines.append(f"{rel} dir {oct(stat.S_IMODE(st.st_mode))}")
        else:
            lines.append(f"{rel} file {oct(stat.S_IMODE(st.st_mode))} sha256:{sha(item)}")
    return "\n".join(lines) if lines else "empty-dir"


def background_check_journal(before_path, after_path):
    """Allow only normal source-check journal fields to change at this boundary."""
    def shape(value):
        if value is None:
            return "null"
        if isinstance(value, bool):
            return "bool"
        if isinstance(value, (int, float)):
            return "number"
        if isinstance(value, str):
            return f"string(len={len(value)})"
        if isinstance(value, list):
            return f"list(count={len(value)})"
        if isinstance(value, dict):
            return f"object(fields={len(value)})"
        return type(value).__name__

    def load(path, label):
        raw = json.loads(pathlib.Path(path).read_text())
        if raw is None:
            return None
        assert isinstance(raw, dict), f"{label} background journal must be an object or null absence marker"
        allowed = {"version", "cursor", "delivery_cursor", "notified", "delivery_warnings",
                   "actions", "checked", "retry_at", "retry_from", "failures", "shared_health"}
        unexpected = sorted(set(raw) - allowed)
        print(f"background journal {label}: " + (", ".join(
            f"{field}={shape(raw[field])}" for field in sorted(raw)) or "empty object"))
        assert not unexpected, f"unexpected field in {label} background journal: {', '.join(unexpected)}"
        for required in ("version", "cursor", "notified"):
            assert required in raw, f"required field missing from {label} background journal: {required}"
        assert type(raw["version"]) is int and raw["version"] == 1, \
            f"unsupported {label} background journal version (expected type=int value=1, got {shape(raw['version'])})"
        defaults = {"delivery_cursor": None, "delivery_warnings": [], "actions": [], "checked": [],
                    "retry_at": 0, "retry_from": 0, "failures": 0, "shared_health": None}
        return {**defaults, **raw}

    before = load(before_path, "before")
    after = load(after_path, "after")
    default = {"version": 1, "cursor": None, "delivery_cursor": None, "notified": [],
               "delivery_warnings": [], "actions": [], "checked": [], "retry_at": 0,
               "retry_from": 0, "failures": 0, "shared_health": None}
    before_state = default if before is None else before
    after_state = default if after is None else after
    ordinary_fields = {"cursor", "checked", "retry_at", "retry_from", "failures", "shared_health"}
    identity_fields = ("version", "delivery_cursor", "notified", "delivery_warnings", "actions")
    changed_identity = [field for field in identity_fields if before_state[field] != after_state[field]]
    changed_ordinary = sorted(field for field in ordinary_fields if before_state[field] != after_state[field])
    if before is not None and after is None:
        print("background journal deletion: before=object after=null")
    for field in changed_identity:
        print(f"background journal identity/pending diff: {field}: "
              f"before={shape(before_state[field])} after={shape(after_state[field])}")
    print("background journal ordinary-check field diff (values redacted):")
    for field in changed_ordinary[:8]:
        print(f"{field}: before={shape(before_state[field])} after={shape(after_state[field])}")
    if len(changed_ordinary) > 8:
        print(f"additional changed fields omitted: {len(changed_ordinary) - 8}")
    if not changed_ordinary:
        print("none")

    assert not (before is not None and after is None), "background journal was unexpectedly deleted"
    assert not changed_identity, \
        f"background journal identity/pending field changed: {', '.join(changed_identity)}"

def background_check_boundary(before_user, after_user, before_journal, after_journal):
    assert pathlib.Path(before_user).read_bytes() == pathlib.Path(after_user).read_bytes(), \
        "source, pending, installed-tree, workspace or settings snapshot changed during background check"
    background_check_journal(before_journal, after_journal)


def expected_version(manifest):
    text = pathlib.Path(manifest).read_text()
    match = re.search(r'^version = "([0-9]+)\.([0-9]+)\.([0-9]+)"$', text, re.M)
    assert match, "Cargo.toml package version not found"
    major, minor, patch = (int(part) for part in match.groups())
    return ".".join(match.groups()), major * 1000000 + minor * 1000 + patch


def tree(profile, tree_dir, state_dir, executable, package, manifest):
    """Verify the installed companion against the package, the executable and the receipt."""
    assert profile in ("legacy", "current"), f"unknown companion tree profile: {profile}"
    members_expected = LEGACY_MEMBERS if profile == "legacy" else CURRENT_MEMBERS
    tree_path, state_path = pathlib.Path(tree_dir), pathlib.Path(state_dir)
    version, numeric = expected_version(manifest)
    canonical_exe = os.path.realpath(executable)
    with zipfile.ZipFile(package) as archive:
        assert archive.namelist() == members_expected, archive.namelist()
        members = {name: archive.read(name) for name in members_expected}
    assert sorted(os.listdir(tree_path)) == sorted(members_expected), sorted(os.listdir(tree_path))
    assert stat.S_IMODE(os.lstat(tree_path).st_mode) == 0o755
    for name in members_expected:
        path = tree_path / name
        st = os.lstat(path)
        assert stat.S_ISREG(st.st_mode) and st.st_nlink == 1, name
        assert stat.S_IMODE(st.st_mode) == 0o644, name
        expected = members[name]
        if name == "config.js":
            expected = ('// Rendered by extstream from the verified installation executable.\n'
                        'export const executablePath = ' + json.dumps(canonical_exe) + ';\n').encode()
        assert path.read_bytes() == expected, name
    metadata = json.loads(members["metadata.json"])
    assert metadata["uuid"] == CANONICAL_UUID
    assert metadata["version-name"] == version and metadata["version"] == numeric
    receipt = json.loads((state_path / "receipt.json").read_bytes())
    assert receipt["format"] == "extstream-companion-receipt" and receipt["version"] == 1
    assert receipt["uuid"] == CANONICAL_UUID
    assert os.path.realpath(receipt["destination"]) == os.path.realpath(tree_path)
    build = receipt["tree"]["build"]
    assert build["package_version"] == version and build["executable"] == canonical_exe
    assert [member["name"] for member in build["members"]] == members_expected
    for member in build["members"]:
        data = (tree_path / member["name"]).read_bytes()
        assert member["len"] == len(data), member["name"]
        assert member["sha256"] == "sha256:" + hashlib.sha256(data).hexdigest(), member["name"]
    assert sorted(os.listdir(state_path)) == ["receipt.json"], sorted(os.listdir(state_path))
    print(f"packaged companion tree verified: profile={profile} version={version} numeric={numeric}")


def info(busctl_json, uuid, tree_dir, manifest):
    """Check the GNOME Shell view of one extension: path, version, default state and no update."""
    _, numeric = expected_version(manifest)
    data = json.loads(pathlib.Path(busctl_json).read_text())["data"][0]
    assert data["uuid"]["data"] == uuid, data["uuid"]
    assert os.path.realpath(data["path"]["data"]) == os.path.realpath(tree_dir), data["path"]
    assert data["version"]["data"] == numeric, data["version"]
    assert data["state"]["data"] in NOT_ENABLED_STATES, data["state"]
    assert data["hasUpdate"]["data"] is False, data["hasUpdate"]
    print(f"shell info: uuid={uuid} path=verified version={numeric} "
          f"state={data['state']['data']} hasUpdate=False")


def sources(json_path, uuid):
    """Validate the CLI sources view and print the one row for UUID, or 'absent'."""
    data = json.loads(pathlib.Path(json_path).read_text())
    assert data["format"] == "extstream-companion-sources" and data["version"] == 1
    uuids = [source["uuid"] for source in data["sources"]]
    assert uuids == sorted(uuids), uuids
    row = next((source for source in data["sources"] if source["uuid"] == uuid), None)
    if row is None:
        print("absent")
    else:
        print(f"mode={row['mode']} state={row['state']} installed={row['installed_version']} "
              f"available={row['available_version']}")


def source_state(json_path, uuid, expected):
    data = json.loads(pathlib.Path(json_path).read_text())
    assert data["format"] == "extstream-companion-sources" and data["version"] == 1
    rows = [row for row in data["sources"] if row["uuid"] == uuid]
    assert len(rows) == 1 and rows[0]["state"] == expected, \
        f"expected CLI source state {expected} for {uuid}, got {rows}"
    print(f"CLI source state verified: {uuid} state={expected}")


def source_result(json_path, uuid, action):
    data = json.loads(pathlib.Path(json_path).read_text())
    assert data == {"format": "extstream-companion-source-action-result", "version": 1,
                    "uuid": uuid, "action": action}, data
    print(f"source-action result verified: {action} {uuid}")


def read_token(path):
    # Never echo the token: every failure message below is fixed text.
    token = pathlib.Path(path).read_text().strip()
    assert token and not any(ch.isspace() for ch in token), "CI token file is empty or malformed"
    return token


def github_json(api_path, token):
    """One authenticated read-only GET to api.github.com; the token stays in memory only."""
    request = urllib.request.Request(
        GITHUB_API + api_path,
        headers={"Accept": "application/vnd.github+json", "Authorization": "Bearer " + token,
                 "X-GitHub-Api-Version": "2022-11-28", "User-Agent": "extstream-packaged-ci"})
    with urllib.request.urlopen(request, timeout=30) as response:
        return json.loads(response.read())


def expect(token_path, repository, uuid, manifest, out, gnome_major="51", asset_name=None):
    """Resolve the observed latest stable release and its unique compatible asset from GitHub directly.

    This does not use the CLI under test. It fails on drafts, prereleases, a missing or
    duplicate asset, or an unreadable digest; it never selects a fixed release.
    """
    owner, name = repository.split("/")
    assert re.fullmatch(r"[A-Za-z0-9-]+", owner) and re.fullmatch(r"[A-Za-z0-9._-]+", name), "repository must be owner/name"
    token = read_token(token_path)
    base = f"/repos/{owner}/{name}"
    repo = github_json(base, token)
    assert repo["full_name"].lower() == f"{owner}/{name}".lower(), "repository name differs from the request"
    assert repo["private"] is False, "repository is not public"
    release = github_json(base + "/releases/latest", token)
    assert release["draft"] is False and release["prerelease"] is False, "latest release is not a stable published release"
    asset_name = asset_name if asset_name is not None else f"{uuid}.shell-extension.zip"
    assert isinstance(asset_name, str) and asset_name and "/" not in asset_name, \
        "asset name must be a non-empty exact filename"
    matches = [item for item in release["assets"] if item["name"] == asset_name]
    assert len(matches) == 1, f"expected exactly one {asset_name} asset, found {len(matches)}"
    asset = matches[0]
    assert asset["state"] == "uploaded", "compatible asset is not fully uploaded"
    digest = asset.get("digest") or ""
    assert re.fullmatch(r"sha256:[0-9a-f]{64}", digest), "compatible asset digest is missing or malformed"
    asset_request = urllib.request.Request(asset["browser_download_url"],
                                           headers={"Accept": "application/octet-stream",
                                                    "User-Agent": "extstream-packaged-ci"})
    with urllib.request.urlopen(asset_request, timeout=30) as response:
        archive = response.read(64 * 1024 * 1024 + 1)
    assert len(archive) <= 64 * 1024 * 1024, "compatible asset exceeds fixture size limit"
    assert "sha256:" + hashlib.sha256(archive).hexdigest() == digest, "downloaded asset differs from release API digest"
    with zipfile.ZipFile(io.BytesIO(archive)) as package:
        metadata_names = [name for name in package.namelist() if name == "metadata.json" or name.endswith("/metadata.json")]
        assert len(metadata_names) == 1, "compatible asset must contain exactly one metadata.json"
        metadata = json.loads(package.read(metadata_names[0]))
    assert metadata.get("uuid") == uuid, "asset metadata UUID differs from requested UUID"
    shell_versions = metadata.get("shell-version")
    assert isinstance(shell_versions, list) and gnome_major in shell_versions, \
        f"latest release asset does not declare GNOME {gnome_major} compatibility"
    version_name, numeric = expected_version(manifest)
    expected = {
        "uuid": uuid,
        "repository_url": "https://github.com/" + repo["full_name"].lower(),
        "repository_id": str(repo["id"]),
        "owner_id": str(repo["owner"]["id"]),
        "release_tag": release["tag_name"],
        "release_id": str(release["id"]),
        "asset_name": asset_name,
        "asset_id": str(asset["id"]),
        "digest": digest,
        "gnome_major": gnome_major,
        "canonical_version_name": version_name,
        "canonical_version": numeric,
    }
    pathlib.Path(out).write_text(json.dumps(expected, indent=2, sort_keys=True) + "\n")
    print(f"expected release resolved: uuid={uuid} tag={expected['release_tag']} "
          f"release_id={expected['release_id']} asset_id={expected['asset_id']}")


def driver_info(busctl_json, uuid, tree_dir):
    """An empty GetExtensionInfo dictionary is not a running driver: require uuid and path."""
    entries = json.loads(pathlib.Path(busctl_json).read_text())["data"]
    assert entries and entries[0], "GetExtensionInfo returned an empty dictionary"
    data = entries[0]
    assert data["uuid"]["data"] == uuid, data.get("uuid")
    assert os.path.realpath(data["path"]["data"]) == os.path.realpath(tree_dir), data.get("path")
    print(f"driver shell info verified: uuid={uuid} path=verified")


def registry(state_path, uuid, expected_path, dash_dir, expectation):
    """Exact registry row for the dash source; expectation is absent, notify or auto."""
    # A registry that has never been written is an empty registry, not an error.
    if os.path.lexists(state_path):
        data = json.loads(pathlib.Path(state_path).read_bytes())
    else:
        data = {"sources": [], "automatic": []}
    expected = json.loads(pathlib.Path(expected_path).read_text())
    pending = [item for item in data.get("deliveries", [])
               if uuid in (item["before"]["uuid"], item["target"]["uuid"])]
    assert not pending, "a pending delivery is recorded for the dash source"
    automatic = uuid in data.get("automatic", [])
    rows = [row for row in data["sources"] if row["uuid"] == uuid]
    if expectation == "absent":
        assert not rows and not automatic, "dash source is still registered or automatic"
        print("registry verified: dash source absent")
        return
    assert len(rows) == 1, f"expected one registry row, found {len(rows)}"
    row = rows[0]
    assert row["repository"] == {"repository_id": int(expected["repository_id"]),
                                 "owner_id": int(expected["owner_id"]),
                                 "url": expected["repository_url"]}, row["repository"]
    assert row["asset_name"] == expected["asset_name"] and row["release_tag"] == expected["release_tag"]
    accepted = {"release_id": int(expected["release_id"]), "asset_id": int(expected["asset_id"]),
                "digest": expected["digest"]}
    assert row["accepted_asset"] == accepted, row["accepted_asset"]
    installed = row.get("installed")
    assert installed is not None, "installed identity is missing"
    assert os.path.realpath(installed["path"]) == os.path.realpath(dash_dir), installed["path"]
    assert installed["asset"] == accepted, installed["asset"]
    assert automatic == (expectation == "auto"), f"automatic={automatic} expected {expectation}"
    print(f"registry verified: mode={expectation} accepted_asset=expected installed=accepted")


def other_sources(json_path, *uuids):
    """Print the canonical JSON of every source row not in UUIDS (stdin when the path is -)."""
    text = sys.stdin.read() if json_path == "-" else pathlib.Path(json_path).read_text()
    data = json.loads(text)
    assert data["format"] == "extstream-companion-sources" and data["version"] == 1
    rows = [row for row in data["sources"] if row["uuid"] not in uuids]
    print(json.dumps(rows, indent=2, sort_keys=True))


def pending_absent(json_path, uuid):
    data = json.loads(pathlib.Path(json_path).read_text())
    assert not any(row["uuid"] == uuid for row in data["pending"]), f"{uuid} has a pending delivery"
    print(f"pending verified: none for uuid={uuid}")


def pending_entry(json_path, uuid, version):
    """Exactly one pending entry for UUID, at VERSION (the fixture's verified target)."""
    data = json.loads(pathlib.Path(json_path).read_text())
    assert data["format"] == "extstream-companion-pending" and data["version"] == 1
    entries = [item for item in data["pending"] if item["uuid"] == uuid]
    assert len(entries) == 1 and entries[0]["version"] == version, f"pending entries for {uuid}: {entries}"
    print(f"pending verified: uuid={uuid} version={version}")


def restriction_registry(state_path, manifest_path):
    """Exact on-disk rows and pending record of the disposable restriction fixture.

    The manifest is written by the Rust fixture from the same serialized registry values, so each
    row and the single pending record must match byte-for-byte after JSON parsing. Notify rows must
    not be automatic, and the previous-tree source must have no pending delivery.
    """
    manifest = json.loads(pathlib.Path(manifest_path).read_text())
    assert manifest["format"] == "extstream-packaged-restriction-seed" and manifest["version"] == 1
    data = json.loads(pathlib.Path(state_path).read_bytes())
    pending_uuid, previous_uuid = manifest["pending_uuid"], manifest["previous_uuid"]
    for key, uuid in (("pending", pending_uuid), ("previous", previous_uuid)):
        rows = [row for row in data["sources"] if row["uuid"] == uuid]
        assert len(rows) == 1 and rows[0] == manifest["sources"][key], f"registry row differs: {key}"
        assert uuid not in data.get("automatic", []), f"{key} restriction source is automatic"
    deliveries = data.get("deliveries", [])
    assert [item for item in deliveries if item["before"]["uuid"] == pending_uuid] == [manifest["pending_delivery"]], \
        "pending delivery differs from the seeded record"
    assert not [item for item in deliveries if item["before"]["uuid"] == previous_uuid], \
        "previous-tree source has a pending delivery"
    print("restriction registry verified: pending and previous rows match the seeded fixture")


def restriction_seed_delta(pre_path, post_path, manifest_path):
    """The D1b seed adds exactly the two manifest rows and one pending record; every other key is unchanged."""
    manifest = json.loads(pathlib.Path(manifest_path).read_text())
    assert manifest["format"] == "extstream-packaged-restriction-seed" and manifest["version"] == 1
    before = json.loads(pathlib.Path(pre_path).read_bytes())
    after = json.loads(pathlib.Path(post_path).read_bytes())
    assert isinstance(before.get("sources"), list), "pre-seed registry has no sources list"
    added = [manifest["sources"][key] for key in ("pending", "previous", "registered", "conflict")]
    assert after["sources"] == before["sources"] + added, \
        "seed changed registry rows other than adding the four synthetic overview rows"
    assert after.get("automatic", []) == before.get("automatic", []), "seed changed automatic permissions"
    assert after.get("deliveries", []) == before.get("deliveries", []) + [manifest["pending_delivery"]], \
        "seed changed deliveries other than adding the one pending record"
    for key in set(before) | set(after):
        if key not in ("sources", "automatic", "deliveries"):
            assert before.get(key) == after.get(key), f"seed changed registry key {key}"
    print("overview seed delta verified: four rows and one pending record added")


def expected_tag(expected_path):
    """Print the exact release tag resolved by `expect`; every installed-version check uses it."""
    tag = json.loads(pathlib.Path(expected_path).read_text())["release_tag"]
    assert isinstance(tag, str) and re.fullmatch(r"[A-Za-z0-9._+-]+", tag), "expected release tag is malformed"
    print(tag)


VISUAL_THEMES = {
    "overview": "prefer-light",
    "add-review": "prefer-light",
    "add-review-dark": "prefer-dark",
    "source-review": "prefer-dark",
    "source-review-light": "prefer-light",
    "restricted-remove": "prefer-dark",
    "empty": "prefer-light",
}


def verify_capture_theme(name, state, expected_theme):
    assert expected_theme in ("prefer-light", "prefer-dark"), "unsupported expected screenshot theme"
    assert name in VISUAL_THEMES and VISUAL_THEMES[name] == expected_theme, \
        f"unexpected theme for screenshot {name}: {expected_theme}"
    expected_dark = expected_theme == "prefer-dark"
    assert state["dark"] is expected_dark and state["color_scheme"] == expected_theme, \
        f"GTK StyleManager capture state differs from requested theme {expected_theme}: {state}"


def screenshot(png_path, manifest_path, name, state_path, expected_theme):
    """Decode a bounded GNOME window capture and record its exact native evidence."""
    from PIL import Image, ImageStat
    image_path = pathlib.Path(png_path)
    raw = image_path.read_bytes()
    assert 32 <= len(raw) <= 1_048_576, "screenshot is empty or exceeds the transfer bound"
    assert raw.startswith(b"\x89PNG\r\n\x1a\n"), "screenshot is not a PNG"
    with Image.open(image_path) as image:
        assert image.format == "PNG", "screenshot decoder did not identify PNG"
        image.verify()
    with Image.open(image_path) as image:
        image = image.convert("RGB")
        width, height = image.size
        assert 300 <= width <= 2048 and 300 <= height <= 1600, f"unexpected window geometry: {image.size}"
        extrema = ImageStat.Stat(image).extrema
        assert any(low != high for low, high in extrema), "screenshot is blank"
    state = json.loads(pathlib.Path(state_path).read_text())
    assert state["title"] == "Extstream" and state["mapped"] and state["visible"], \
        "GTK window was not the visible mapped Extstream preferences window"
    assert isinstance(state["active"], bool), "GTK is_active state was not recorded truthfully"
    assert abs(state["width"] - width) <= 8 and abs(state["height"] - height) <= 8, \
        f"GTK geometry differs from the captured window: {state} vs {width}x{height}"
    verify_capture_theme(name, state, expected_theme)
    entry = {
        "name": name,
        "sha256": hashlib.sha256(raw).hexdigest(),
        "bytes": len(raw),
        "window_capture": True,
        "window_title": "Extstream",
        "geometry_px": [width, height],
        "theme": "'" + state["color_scheme"] + "'",
        "gtk_window_state": state,
        "gtk_state_sha256": hashlib.sha256(json.dumps(state, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
        if state is not None else None,
        "window_title_sha256": hashlib.sha256((state["title"] if state else "Extstream").encode()).hexdigest(),
        "producer": "GTK-rendered mapped window via Gtk.WidgetPaintable in the installed canonical prefs.js driver",
    }
    manifest_file = pathlib.Path(manifest_path)
    data = json.loads(manifest_file.read_text()) if manifest_file.exists() else {"captures": []}
    assert name not in {item["name"] for item in data["captures"]}, "duplicate screenshot name"
    data["captures"].append(entry)
    manifest_file.write_text(json.dumps(data, indent=2, sort_keys=True) + "\n")
    print(f"decoded nonblank native window screenshot: {name} {width}x{height} sha256:{entry['sha256']}")


def visual_theme(state_path, expected):
    """Wait for the real GTK style manager probe to observe the requested theme."""
    state = json.loads(pathlib.Path(state_path).read_text())
    expected_dark = expected == "prefer-dark"
    assert state["dark"] is expected_dark, f"GTK StyleManager dark state is {state['dark']}, expected {expected_dark}"


def visual_manifest(manifest_path, directory):
    """Require the full visual-state set, exact hashes and both explicit themes."""
    root = pathlib.Path(directory)
    data = json.loads(pathlib.Path(manifest_path).read_text())
    entries = {item["name"]: item for item in data["captures"]}
    expected = {
        "overview", "add-review", "add-review-dark", "source-review",
        "source-review-light", "restricted-remove", "empty",
    }
    assert entries.keys() == expected, f"visual-state coverage differs: {sorted(entries)}"
    for name, entry in entries.items():
        raw = (root / f"{name}.png").read_bytes()
        assert hashlib.sha256(raw).hexdigest() == entry["sha256"], f"screenshot hash mismatch: {name}"
        assert entry["window_capture"] is True, f"capture is not marked as a window render: {name}"
        assert entry["producer"] == "GTK-rendered mapped window via Gtk.WidgetPaintable in the installed canonical prefs.js driver", \
            f"capture producer differs: {name}"
        state = entry["gtk_window_state"]
        if state is not None:
            geometry = entry["geometry_px"]
            assert len(geometry) == 2 and all(isinstance(value, int) and value > 0 for value in geometry), \
                f"invalid rendered dimensions: {name}"
            assert abs(state["width"] - geometry[0]) <= 8 and abs(state["height"] - geometry[1]) <= 8, \
                f"rendered dimensions differ from GTK state: {name}"
            state_hash = hashlib.sha256(json.dumps(state, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
            assert state_hash == entry["gtk_state_sha256"], f"GTK state hash mismatch: {name}"
            assert hashlib.sha256(state["title"].encode()).hexdigest() == entry["window_title_sha256"], \
                f"GTK title hash mismatch: {name}"
    for name, expected_theme in VISUAL_THEMES.items():
        assert entries[name]["theme"] == "'" + expected_theme + "'", \
            f"{name} was not captured in expected {expected_theme} theme"
        state = entries[name]["gtk_window_state"]
        assert state is not None, f"{name} capture is missing GTK state"
        verify_capture_theme(name, state, expected_theme)
    for name in ("overview", "add-review", "source-review", "empty"):
        state = entries[name]["gtk_window_state"]
        assert state is not None and state["probe"].startswith("GTK-rendered mapped window")
    overview_rows = set(entries["overview"]["gtk_window_state"]["row_uuids"])
    assert {"extstream-restriction-pending@example.org", "extstream-restriction-previous@example.org",
            "extstream-restriction-registered@example.org", "extstream-restriction-conflict@example.org"} <= overview_rows, \
        "populated overview omitted pending, installed, registered or conflict representatives"
    overview_states = {row["uuid"]: row["state"] for row in entries["overview"]["gtk_window_state"]["row_states"]}
    assert overview_states["extstream-restriction-pending@example.org"] == "pending"
    assert overview_states["extstream-restriction-previous@example.org"] == "installed"
    assert overview_states["extstream-restriction-registered@example.org"] == "registered"
    assert overview_states["extstream-restriction-conflict@example.org"] == "conflict"
    overview = entries["overview"]["gtk_window_state"]
    assert overview["root_page"]["mapped"] and overview["root_page"]["visible"] and \
        overview["root_page"]["width"] > 0 and overview["root_page"]["height"] > 0, \
        "overview root page was not mapped and allocated"
    assert overview["root_group"]["mapped"] and overview["root_group"]["visible"] and \
        overview["root_group"]["width"] > 0 and overview["root_group"]["height"] > 0, \
        "tracked sources group was hidden or unallocated"
    assert "Tracking stopped; installed files kept" not in overview["operation_feedback"], \
        "overview retained stale removal feedback after unrelated sources were added"
    row_widgets = {row["uuid"]: row for row in overview["row_widgets"]}
    for uuid in ("extstream-restriction-pending@example.org", "extstream-restriction-previous@example.org",
                 "extstream-restriction-registered@example.org", "extstream-restriction-conflict@example.org"):
        row = row_widgets.get(uuid)
        assert row and row["mapped"] and row["visible"] and row["width"] > 0 and row["height"] > 0, \
            f"actual GTK source row is not mapped and allocated: {uuid}"
        assert row["title"] and row["subtitle"], f"actual GTK source row lacks visible text: {uuid}"
    assert len(overview["root_controls"]) == 2 and all(
        control["mapped"] and control["visible"] and control["width"] > 0 and control["height"] > 0
        for control in overview["root_controls"]), "overview Add or Refresh control is not mapped and allocated"
    restricted = entries["restricted-remove"]["gtk_window_state"]
    assert restricted["page"] == "detail" and restricted["selected_uuid"] == "extstream-restriction-pending@example.org", \
        "restricted action capture is not the selected source detail page"
    assert "GTK widget signals" in restricted["input_method"]
    assert entries["empty"]["gtk_window_state"]["rows"] == 0, "empty state still had source rows"
    empty = entries["empty"]["gtk_window_state"]
    assert empty["root_page"]["mapped"] and empty["root_page"]["width"] > 0 and empty["root_page"]["height"] > 0 and \
        empty["root_group"]["mapped"] and empty["root_group"]["visible"] and \
        empty["root_group"]["width"] > 0 and empty["root_group"]["height"] > 0, \
        "empty root page or group was not visible and mapped"
    assert "No tracked extensions yet" in empty["empty_message"], "empty-state message was not visible in the GTK page"
    assert "Tracking stopped; installed files kept" in empty["operation_feedback"], \
        "empty page lost the immediate source-removal result"
    assert len(empty["root_controls"]) == 2 and all(
        control["mapped"] and control["visible"] and control["width"] > 0 and control["height"] > 0
        for control in empty["root_controls"]), "empty-state Add or Refresh control is not mapped and allocated"
    assert entries["add-review"]["gtk_window_state"]["page"] == "add"
    assert entries["empty"]["gtk_window_state"]["page"] == "overview", "empty capture is not the mapped root page"
    for name in ("add-review", "source-review", "restricted-remove"):
        assert entries[name]["gtk_window_state"]["width"] == 420, f"{name} was not narrow-window evidence"
    assert entries["overview"]["gtk_window_state"]["width"] >= 600, "overview was not captured at normal width"
    assert entries["overview"]["gtk_window_state"]["page"] == "overview", "populated capture is not the mapped root page"
    assert entries["overview"]["gtk_window_state"]["rows"] >= 4, "populated overview omitted representative source rows"
    for name in ("add-review", "add-review-dark", "source-review", "restricted-remove"):
        state = entries[name]["gtk_window_state"]
        assert state["active_toast"] is False, f"{name} capture contains live toast feedback"
        assert state["native_toolbar"] and state["native_toolbar"]["mapped"] and state["native_toolbar"]["width"] > 0, \
            f"{name} has no mapped native ToolbarView"
        assert state["native_header_bar"] and state["native_header_bar"]["mapped"] and \
            state["native_header_bar"]["width"] > 0 and state["native_back_button"] is True and \
            state["native_title_visible"] is True and state["navigation_page_title"], \
            f"{name} has no mapped native HeaderBar back control"
        assert state["page_content"] and state["page_content"]["mapped"] and state["page_content"]["visible"] and \
            state["page_content"]["width"] > 0 and state["page_content"]["height"] > 0, \
            f"{name} page content was not mapped and allocated"
        assert state["visible_summary"] and len(state["visible_summary"]) < 180 and \
            "CLI preview" not in state["visible_summary"], f"{name} has no concise human review summary"
        assert state["technical_details"]["visible"] and not state["technical_details"]["expanded"] and \
            state["technical_expanded"] is False, f"{name} technical details are hidden or expanded"
        assert state["review_buttons"]["primary_visible"] and state["review_buttons"]["cancel_visible"], \
            f"{name} has no contextual review and cancel controls"
    for name in ("source-review", "restricted-remove"):
        actions = entries[name]["gtk_window_state"]["detail_actions"]
        assert actions and all(item["mapped"] and item["visible"] and item["width"] > 0 and item["height"] > 0
                               for item in actions.values()), f"{name} detail actions are missing from the visible page"
    for name in ("add-review", "source-review", "restricted-remove"):
        state = entries[name]["gtk_window_state"]
        assert state["page"] in ("add", "detail")
    print("native visual manifest verified: populated overview, light/dark add and detail reviews, narrow and normal layouts, and empty root state")


def main(argv):
    command, args = argv[1], argv[2:]
    if command == "tree":
        tree(*args)
    elif command == "snapshot":
        print(snapshot(args[0]))
    elif command == "fixture-list-change":
        fixture_membership_change_allowed(args[0], args[1], args[2])
    elif command == "background-check-boundary":
        background_check_boundary(*args)
    elif command == "info":
        info(args[0], args[1], args[2], args[3])
    elif command == "sources":
        sources(args[0], args[1])
    elif command == "source-state":
        source_state(args[0], args[1], args[2])
    elif command == "source-result":
        source_result(args[0], args[1], args[2])
    elif command == "expect":
        expect(*args)
    elif command == "driver-info":
        driver_info(*args)
    elif command == "registry":
        registry(*args)
    elif command == "other-sources":
        other_sources(*args)
    elif command == "pending-absent":
        pending_absent(*args)
    elif command == "pending-entry":
        pending_entry(*args)
    elif command == "restriction-registry":
        restriction_registry(*args)
    elif command == "restriction-seed-delta":
        restriction_seed_delta(*args)
    elif command == "expected-tag":
        expected_tag(*args)
    elif command == "screenshot":
        screenshot(*args)
    elif command == "visual-theme":
        visual_theme(*args)
    elif command == "visual-manifest":
        visual_manifest(*args)
    else:
        raise SystemExit(f"unknown command: {command}")


if __name__ == "__main__":
    main(sys.argv)
