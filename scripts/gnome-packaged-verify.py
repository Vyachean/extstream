#!/usr/bin/env python3
"""Strict observations for the packaged companion native phase (CI-only).

Run as `python3 -I`. Every subcommand either prints an observation or raises,
so the calling shell fails closed. Nothing here mutates installed state.
"""
import hashlib
import json
import os
import pathlib
import re
import stat
import sys
import zipfile

CANONICAL_UUID = "extstream@vyachean.github.io"
MEMBERS = ["metadata.json", "extension.js", "prefs.js", "client.js", "poll.js", "config.js", "LICENSE"]
# GNOME Shell extension state values: ENABLED is 1. DISABLED and INITIALIZED are not enabled.
NOT_ENABLED_STATES = (2, 6)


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


def expected_version(manifest):
    text = pathlib.Path(manifest).read_text()
    match = re.search(r'^version = "([0-9]+)\.([0-9]+)\.([0-9]+)"$', text, re.M)
    assert match, "Cargo.toml package version not found"
    major, minor, patch = (int(part) for part in match.groups())
    return ".".join(match.groups()), major * 1000000 + minor * 1000 + patch


def tree(tree_dir, state_dir, executable, package, manifest):
    """Verify the installed companion against the package, the executable and the receipt."""
    tree_path, state_path = pathlib.Path(tree_dir), pathlib.Path(state_dir)
    version, numeric = expected_version(manifest)
    canonical_exe = os.path.realpath(executable)
    with zipfile.ZipFile(package) as archive:
        assert archive.namelist() == MEMBERS, archive.namelist()
        members = {name: archive.read(name) for name in MEMBERS}
    assert sorted(os.listdir(tree_path)) == sorted(MEMBERS), sorted(os.listdir(tree_path))
    assert stat.S_IMODE(os.lstat(tree_path).st_mode) == 0o755
    for name in MEMBERS:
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
    assert [member["name"] for member in build["members"]] == MEMBERS
    for member in build["members"]:
        data = (tree_path / member["name"]).read_bytes()
        assert member["len"] == len(data), member["name"]
        assert member["sha256"] == "sha256:" + hashlib.sha256(data).hexdigest(), member["name"]
    assert sorted(os.listdir(state_path)) == ["receipt.json"], sorted(os.listdir(state_path))
    print(f"packaged companion tree verified: version={version} numeric={numeric}")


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


def source_result(json_path, uuid, action):
    data = json.loads(pathlib.Path(json_path).read_text())
    assert data == {"format": "extstream-companion-source-action-result", "version": 1,
                    "uuid": uuid, "action": action}, data
    print(f"source-action result verified: {action} {uuid}")


def main(argv):
    command, args = argv[1], argv[2:]
    if command == "tree":
        tree(*args)
    elif command == "snapshot":
        print(snapshot(args[0]))
    elif command == "info":
        info(args[0], args[1], args[2], args[3])
    elif command == "sources":
        sources(args[0], args[1])
    elif command == "source-result":
        source_result(args[0], args[1], args[2])
    else:
        raise SystemExit(f"unknown command: {command}")


if __name__ == "__main__":
    main(sys.argv)
