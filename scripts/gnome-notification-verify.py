#!/usr/bin/env python3
"""Strict observations for the packaged companion notification phase (CI-only).

Run as `python3 -I`. Every subcommand either prints an observation or raises, so
the calling shell fails closed. The only subcommand that writes is `watch-opens`,
which writes its own counter file; nothing here mutates extension or registry state.
"""
import ast
import ctypes
import json
import os
import pathlib
import struct
import sys

TARGET_NOT_ENABLED_STATES = (2, 6)
NOTIFICATION_TITLE = "Extension Updates Available"
NOTIFICATION_BODY = "Extension updates are ready to be installed"
NOTIFICATION_APPS = ("org.gnome.Extensions.desktop", "com.mattjakeman.ExtensionManager.desktop")
IN_OPEN = 0x00000020
IN_CLOEXEC = os.O_CLOEXEC


def load_json(path):
    return json.loads(pathlib.Path(path).read_bytes())


def seed_delta(pre_path, post_path, manifest_path):
    """The 5c seed adds exactly the manifest row to the registry; every other key is unchanged."""
    manifest = load_json(manifest_path)
    assert manifest["format"] == "extstream-packaged-notification-seed" and manifest["version"] == 1
    before, after = load_json(pre_path), load_json(post_path)
    assert isinstance(before.get("sources"), list), "pre-seed registry has no sources list"
    assert after["sources"] == before["sources"] + [manifest["source"]], \
        "seed changed registry rows other than adding the notification target"
    assert after.get("automatic", []) == before.get("automatic", []), "seed changed automatic permissions"
    assert after.get("deliveries", []) == before.get("deliveries", []), "seed recorded a delivery"
    for key in set(before) | set(after):
        if key not in ("sources", "automatic", "deliveries"):
            assert before.get(key) == after.get(key), f"seed changed registry key {key}"
    print("notification seed delta verified: one target row added, no delivery recorded")


def publish_delta(pre_path, post_path, publication_path):
    """Publishing adds exactly one pending record and leaves every source row and permission unchanged."""
    publication = load_json(publication_path)
    assert publication["format"] == "extstream-packaged-notification-publish" and publication["version"] == 1
    before, after = load_json(pre_path), load_json(post_path)
    assert after["sources"] == before["sources"], "publish changed registry source rows"
    assert after.get("automatic", []) == before.get("automatic", []), "publish changed automatic permissions"
    assert after.get("deliveries", []) == before.get("deliveries", []) + [publication["pending_delivery"]], \
        "publish changed deliveries other than adding the verified v2 record"
    for key in set(before) | set(after):
        if key not in ("sources", "automatic", "deliveries"):
            assert before.get(key) == after.get(key), f"publish changed registry key {key}"
    print("notification publish delta verified: one pending record added, sources unchanged")


def pending_none(json_path):
    """No pending delivery of any UUID is visible through the CLI companion view."""
    data = load_json(json_path)
    assert data["format"] == "extstream-companion-pending" and data["version"] == 1
    assert data["pending"] == [], f"unexpected pending deliveries: {data['pending']}"
    print("pending verified: none")


def target_info(busctl_json, uuid, tree_dir, version, has_update):
    """GNOME Shell's view of the target: recognized at the expected version and path, never enabled."""
    data = load_json(busctl_json)["data"][0]
    assert data["uuid"]["data"] == uuid, data.get("uuid")
    assert os.path.realpath(data["path"]["data"]) == os.path.realpath(tree_dir), data.get("path")
    assert data["version"]["data"] == int(version), data.get("version")
    assert data["hasUpdate"]["data"] is (has_update == "true"), data.get("hasUpdate")
    assert data["state"]["data"] in TARGET_NOT_ENABLED_STATES, data.get("state")
    print(f"target info verified: uuid={uuid} version={version} hasUpdate={has_update} "
          f"state={data['state']['data']}")


def matching_notifications(notifications):
    return [item for item in notifications
            if item.get("title") == NOTIFICATION_TITLE and item.get("body") == NOTIFICATION_BODY
            and item.get("appId") in NOTIFICATION_APPS]


def observer_count(observer_path):
    """Print `matching created maximum sequence has_update version` from the observer.

    `matching` is the stock notifications present now, `created` the cumulative unique stock notification
    objects the observer saw (its `notification-added` signal plus sampling), and `maximum` the largest
    matching count in any single sample. Always matching <= maximum <= created.
    """
    data = load_json(observer_path)
    matching = len(matching_notifications(data["notifications"]))
    created, maximum = data["created"], data["maximum"]
    assert matching <= maximum <= created, \
        f"observer counts are inconsistent: matching={matching} maximum={maximum} created={created}"
    assert matching <= data["count"] == len(data["notifications"]), "observer count is inconsistent"
    has_update = {True: 1, False: 0, None: -1}[data.get("hasUpdate")]
    print(f"{matching} {created} {maximum} {data['sequence']} {has_update} {data.get('version')}")


def single_row(registry_value, uuid):
    rows = [row for row in registry_value["sources"] if row["uuid"] == uuid]
    assert len(rows) == 1, f"expected one registry row for {uuid}, found {len(rows)}"
    return rows[0]


def target_identity(baseline_path, post_path, publication_path, target_uuid):
    """After the applied phase the target row carries exactly the published v2 identity; no delivery remains."""
    publication = load_json(publication_path)
    assert publication["format"] == "extstream-packaged-notification-publish" and publication["version"] == 1
    assert publication["uuid"] == target_uuid
    record = publication["pending_delivery"]
    assert record["before"]["uuid"] == target_uuid
    before, after = load_json(baseline_path), load_json(post_path)
    old, row, target = single_row(before, target_uuid), single_row(after, target_uuid), record["target"]
    assert row["release_tag"] == target["release_tag"] == "v2", f"release_tag={row['release_tag']}"
    assert row["accepted_asset"] == target["accepted_asset"], "accepted identity differs from the published record"
    assert row["installed"] is not None and row["installed"]["asset"] == target["accepted_asset"], \
        "installed identity differs from the published record"
    assert row["installed"]["path"] == old["installed"]["path"], "installed path changed"
    assert row["installed"]["fingerprint"] != old["installed"]["fingerprint"], "installed tree did not change"
    assert not any(item["before"]["uuid"] == target_uuid for item in after.get("deliveries", [])), \
        "a pending delivery for the target remains"
    print(f"target identity verified: uuid={target_uuid} installed=v2 matches the published record; no pending")


def without_target(registry_value, uuid):
    value = dict(registry_value)
    value["sources"] = [row for row in registry_value["sources"] if row["uuid"] != uuid]
    if "deliveries" in value:
        value["deliveries"] = [item for item in value["deliveries"] if item["before"]["uuid"] != uuid]
    return value


def without_empty_automatic(registry_value):
    """Drop an explicitly empty `automatic` list: the canonical registry omits it (serde skip when empty).

    Absent and [] are the same known default. A nonempty list is kept, so any grant or loss of permission
    still differs in the key set or in the list comparison.
    """
    value = dict(registry_value)
    if value.get("automatic", None) == []:
        del value["automatic"]
    return value


def registry_except_target(baseline_path, post_path, target_uuid):
    """The raw registry after the applied phase equals the pre-publish registry except the target row and record."""
    before = without_empty_automatic(without_target(load_json(baseline_path), target_uuid))
    after = without_empty_automatic(without_target(load_json(post_path), target_uuid))
    assert set(before) == set(after), f"registry keys differ: {sorted(set(before) ^ set(after))}"
    for key in sorted(before):
        assert before[key] == after[key], f"registry key {key} changed outside the target"
    print("registry verified: unchanged outside the target row and its pending record")


def parse_gvariant_list(text):
    text = text.strip()
    if text.startswith("@as "):
        text = text[4:]
    value = ast.literal_eval(text)
    assert isinstance(value, list) and all(isinstance(item, str) for item in value), text
    return value


def enabled_list(baseline_path, *operations):
    """Print a gsettings list from the baseline with `+uuid` appended or `-uuid` removed, in order."""
    values = parse_gvariant_list(pathlib.Path(baseline_path).read_text())
    for operation in operations:
        uuid = operation[1:]
        if operation[0] == "+":
            if uuid not in values:
                values.append(uuid)
        elif operation[0] == "-":
            values = [value for value in values if value != uuid]
        else:
            raise SystemExit(f"bad operation: {operation}")
    print(repr(values))


def disabled_list(baseline_path, *operations):
    """Print disabled extensions after applying native enable/disable operations."""
    values = parse_gvariant_list(pathlib.Path(baseline_path).read_text())
    for operation in operations:
        uuid = operation[1:]
        if operation[0] == "+":
            values = [value for value in values if value != uuid]
        elif operation[0] == "-":
            if uuid not in values:
                values.append(uuid)
        else:
            raise SystemExit(f"bad operation: {operation}")
    print(repr(values))


def write_count(count_path, count):
    temporary = f"{count_path}.tmp"
    with open(temporary, "w", encoding="ascii") as handle:
        handle.write(f"{count}\n")
    os.replace(temporary, count_path)


def watch_opens(directory, count_path, limit=None):
    """Count IN_OPEN events for direct children of DIRECTORY, rewriting COUNT_PATH after each batch.

    The companion writes no log, so each real invocation of the CLI that reads the registry is observed
    here as an open of its state directory. This watcher is independent of GNOME Shell and of the CLI.
    """
    libc = ctypes.CDLL(None, use_errno=True)
    descriptor = libc.inotify_init1(IN_CLOEXEC)
    if descriptor < 0:
        raise OSError(ctypes.get_errno(), "inotify_init1")
    try:
        watch = libc.inotify_add_watch(descriptor, os.fsencode(directory), IN_OPEN)
        if watch < 0:
            raise OSError(ctypes.get_errno(), "inotify_add_watch")
        count = 0
        write_count(count_path, count)
        while limit is None or count < limit:
            data = os.read(descriptor, 65536)
            offset = 0
            while offset + 16 <= len(data):
                _, mask, _, length = struct.unpack_from("iIII", data, offset)
                if mask & IN_OPEN:
                    count += 1
                offset += 16 + length
            write_count(count_path, count)
    finally:
        os.close(descriptor)


def main(argv):
    command, args = argv[1], argv[2:]
    if command == "seed-delta":
        seed_delta(*args)
    elif command == "publish-delta":
        publish_delta(*args)
    elif command == "pending-none":
        pending_none(*args)
    elif command == "target-info":
        target_info(*args)
    elif command == "observer-count":
        observer_count(*args)
    elif command == "target-identity":
        target_identity(*args)
    elif command == "registry-except-target":
        registry_except_target(*args)
    elif command == "enabled-list":
        enabled_list(*args)
    elif command == "disabled-list":
        disabled_list(*args)
    elif command == "watch-opens":
        watch_opens(*args)
    else:
        raise SystemExit(f"unknown command: {command}")


if __name__ == "__main__":
    main(sys.argv)
