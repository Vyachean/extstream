#!/usr/bin/env python3
"""Bound shipped companion JavaScript line length for review readability."""

from pathlib import Path


def lint(root=Path(__file__).resolve().parents[1]):
    files = ("client.js", "client-io.js", "client-flags.js", "client-process.js", "client-trust.js", "client-errors.js", "client-operations.js", "client-sources.js", "client-json.js", "client-views.js", "client-review.js", "config.js", "extension.js", "poll.js", "prefs.js")
    failures = []
    for name in files:
        path = root / "companion" / name
        for number, line in enumerate(path.read_text(encoding="utf-8").splitlines(), 1):
            if len(line) > 200:
                failures.append(f"{path.relative_to(root)}:{number}: {len(line)} characters (limit 200)")
    return failures


if __name__ == "__main__":
    issues = lint()
    if issues:
        raise SystemExit("Companion readability lint failed:\n" + "\n".join(issues))
    print("Companion readability lint passed")
