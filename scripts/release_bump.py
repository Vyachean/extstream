#!/usr/bin/env python3
"""Generate and verify the only files allowed in an automated version bump.

No GitHub writes. A candidate tree must equal the approved source tree except
for deterministic changes to the two Cargo versions and the README version
note. Validate actual Git blob contents, not a PR's description or labels.
"""
import argparse
import json
import re
import subprocess
from pathlib import Path

from release_plan import next_version, project_version

FILES = ("Cargo.toml", "Cargo.lock", "README.md")


def replace_once(text, old, new):
    if text.count(old) != 1:
        raise ValueError("Expected exactly one version marker")
    return text.replace(old, new, 1)


def expected_bump(manifest, lock, readme, bump):
    old = project_version(manifest, lock)
    new = next_version(old, bump)
    manifest = replace_once(
        manifest, f'[package]\nname = "extstream"\nversion = "{old}"\n',
        f'[package]\nname = "extstream"\nversion = "{new}"\n',
    )
    lock = replace_once(
        lock, f'[[package]]\nname = "extstream"\nversion = "{old}"\n',
        f'[[package]]\nname = "extstream"\nversion = "{new}"\n',
    )
    # A candidate is not necessarily published yet. Remove the development
    # warning only by replacing it with a release-specific truthful statement.
    note = f'**Version note:** the guided installation, status and lifecycle commands below describe the development branch after {old}; they are not available in the published {old} binary until a new release is published. For that binary use the [v{old} documentation](https://github.com/Vyachean/extstream/tree/v{old}).'
    previous = f'**Version note:** this documentation describes Extstream {old}. Consult the Releases page for publication status; a source version alone does not establish availability.'
    updated = f'**Version note:** this documentation describes Extstream {new}. Consult the Releases page for publication status; a source version alone does not establish availability.'
    if note in readme:
        readme = replace_once(readme, note, updated)
    else:
        readme = replace_once(readme, previous, updated)
    readme = replace_once(readme, f"    version={old}\n", f"    version={new}\n")
    if project_version(manifest, lock) != new:
        raise ValueError("Generated project versions disagree")
    return dict(zip(FILES, (manifest, lock, readme)))


def git(*args):
    return subprocess.check_output(["git", *args])


def exact_commit(value):
    if not re.fullmatch(r"[0-9a-f]{40}", value):
        raise ValueError("Expected full commit SHA")
    if git("rev-parse", f"{value}^{{commit}}").decode().strip() != value:
        raise ValueError("Expected an exact commit object")
    return value


def tree_text(commit, path):
    return git("show", f"{commit}:{path}").decode("utf-8")


def verify_tree(source, candidate, expected):
    source, candidate = exact_commit(source), exact_commit(candidate)
    parents = git("rev-list", "--parents", "-n", "1", candidate).decode().split()
    if parents != [candidate, source]:
        raise ValueError("Candidate must be a single direct child of approved source")
    changed = git("diff-tree", "--no-commit-id", "--name-status", "--no-renames", "-r", "-z", source, candidate).split(b"\0")
    expected_changes = {b"M", *[p.encode() for p in expected]}
    if changed[-1] != b"" or len(changed) != 2 * len(expected) + 1:
        raise ValueError("Unexpected candidate file set")
    if set(changed[:-1]) != expected_changes or any(status != b"M" for status in changed[:-1:2]):
        raise ValueError("Candidate may modify only the expected regular files")
    for path, content in expected.items():
        old_entry = git("ls-tree", source, "--", path).split()
        new_entry = git("ls-tree", candidate, "--", path).split()
        if old_entry[:2] != [b"100644", b"blob"] or new_entry[:2] != old_entry[:2]:
            raise ValueError("Unexpected file type or mode")
        if tree_text(candidate, path) != content:
            raise ValueError(f"Unexpected content in {path}")


def verify_candidate(source, candidate, bump):
    source, candidate = exact_commit(source), exact_commit(candidate)
    expected = expected_bump(*(tree_text(source, path) for path in FILES), bump)
    verify_tree(source, candidate, expected)
    return project_version(expected["Cargo.toml"], expected["Cargo.lock"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", required=True)
    parser.add_argument("--bump", required=True, choices=("patch", "minor", "major"))
    parser.add_argument("--candidate")
    parser.add_argument("--output", type=Path)
    args = parser.parse_args()
    if (args.candidate is None) == (args.output is None):
        parser.error("Choose exactly one of --candidate or --output")
    source = exact_commit(args.source)
    if args.candidate:
        print(verify_candidate(source, args.candidate, args.bump))
        return
    expected = expected_bump(*(tree_text(source, path) for path in FILES), args.bump)
    # Output must be a new directory. Never modify the working checkout.
    args.output.mkdir(mode=0o700)
    for path, content in expected.items():
        (args.output / path).write_text(content, encoding="utf-8")
    print(json.dumps({"source": source, "version": project_version(expected["Cargo.toml"], expected["Cargo.lock"]), "files": list(FILES)}))


if __name__ == "__main__":
    main()
