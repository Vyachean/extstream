#!/usr/bin/env python3
"""Validate and extract the bounded visual stream emitted by the GNOME guest."""

import base64
import hashlib
import json
import os
import pathlib
import sys
import zipfile


REQUIRED = {
    "overview.png", "add-review.png", "add-review-dark.png", "source-review.png",
    "source-review-light.png", "restricted-remove.png", "empty.png",
    "standalone-link-compact.png", "standalone-link-narrow.png", "standalone-link-dark.png",
    "standalone-link-compact.json", "standalone-link-narrow.json", "standalone-link-dark.json",
    "manifest.json",
}
ALLOWED = REQUIRED | {
    "standalone-link-atspi-failure.png",
    "partial-capture.png", "driver-trace.jsonl", "shell-trace.log",
    "driver-heartbeat.txt", "partial-manifest.json",
}


def decode(serial, target, guest_passed):
    serial, target = pathlib.Path(serial), pathlib.Path(target)
    if serial.stat().st_size > 12 * 1024 * 1024:
        raise ValueError("Dedicated visual stream exceeded its aggregate transfer bound")
    lines = serial.read_text(errors="strict").splitlines()
    found = {}
    index = 0
    while index < len(lines):
        parts = lines[index].split()
        index += 1
        if len(parts) != 4 or parts[0] != "EXTSTREAM_VISUAL_BEGIN":
            raise ValueError("Unexpected bytes in the dedicated visual stream")
        name = parts[1]
        if name not in ALLOWED or name in found:
            raise ValueError("Unexpected or duplicate guest visual artifact")
        try:
            size = int(parts[2])
            expected_hash = parts[3]
        except ValueError as error:
            raise ValueError("Malformed guest visual artifact header") from error
        if not 0 < size <= 1_048_576:
            raise ValueError("Guest visual artifact exceeded its transfer bound")
        chunks = []
        while index < len(lines) and lines[index] != f"EXTSTREAM_VISUAL_END {name}":
            if not lines[index] or any(char not in "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/=" for char in lines[index]):
                raise ValueError("Malformed screenshot base64 framing")
            chunks.append(lines[index])
            index += 1
        if index == len(lines):
            raise ValueError("Incomplete guest visual artifact transfer")
        index += 1
        try:
            data = base64.b64decode("".join(chunks), validate=True)
        except ValueError as error:
            raise ValueError("Malformed guest visual artifact base64") from error
        if len(data) != size or hashlib.sha256(data).hexdigest() != expected_hash:
            raise ValueError("Guest visual artifact size or SHA-256 mismatch")
        found[name] = data

    for name in ("standalone-link-compact", "standalone-link-narrow", "standalone-link-dark"):
        png_name, record_name = name + ".png", name + ".json"
        if png_name not in found or record_name not in found:
            continue
        try:
            record = json.loads(found[record_name])
            png = found[png_name]
            if len(png) < 24 or png[:8] != b"\x89PNG\r\n\x1a\n" or png[12:16] != b"IHDR":
                raise ValueError("invalid PNG header")
            width = int.from_bytes(png[16:20], "big")
            height = int.from_bytes(png[20:24], "big")
            if not (0 < width <= 8192 and 0 < height <= 8192 and width * height <= 16_777_216):
                raise ValueError("PNG dimensions outside bounds")
            if record.get("width") != width or record.get("height") != height:
                raise ValueError("PNG dimensions differ from capture record")
            if record.get("sha256") != hashlib.sha256(png).hexdigest():
                raise ValueError("PNG SHA-256 differs from capture record")
        except (ValueError, TypeError, json.JSONDecodeError) as error:
            raise ValueError(f"Invalid standalone link visual evidence {name}: {error}") from error

    if guest_passed and not REQUIRED <= found.keys():
        raise ValueError("The GNOME guest did not transfer every required visual artifact")
    if guest_passed and serial.stat().st_size == 0:
        raise ValueError("The GNOME guest visual stream was empty")
    target.mkdir(parents=True, exist_ok=True)
    for name, data in found.items():
        (target / name).write_bytes(data)
    archive = target.parent / "visual-artifacts.zip"
    with zipfile.ZipFile(archive, "w", compression=zipfile.ZIP_DEFLATED) as output:
        for name in sorted(found):
            output.writestr(name, found[name])
    with zipfile.ZipFile(archive) as check:
        names = check.namelist()
        if len(names) != len(set(names)) or set(names) != set(found):
            raise ValueError("Visual evidence archive entries do not match the verified guest files")
        for name in names:
            payload = check.read(name)
            if not payload or hashlib.sha256(payload).hexdigest() != hashlib.sha256(found[name]).hexdigest():
                raise ValueError(f"Visual evidence archive payload mismatch: {name}")
    if guest_passed and not REQUIRED <= set(names):
        raise ValueError("Visual evidence archive is missing required successful-run entries")
    print("Verified visual evidence archive entries: " + ", ".join(names))


if __name__ == "__main__":
    decode(sys.argv[1], sys.argv[2], os.environ.get("EXTSTREAM_GUEST_PASSED") == "true")
