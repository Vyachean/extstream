#!/usr/bin/env python3
"""Orchestrate an explicitly approved stable release using GITHUB_TOKEN.

Only run from the trusted main workflow. GitHub's own PR merge endpoint
enforces repository rules; explicit workflow dispatch does not bypass them.
"""
import argparse
import json
import os
import subprocess
import tempfile
from pathlib import Path

from release_bump import FILES, expected_bump, git, tree_text, verify_candidate, verify_tree
from release_gate import api, check, positive_id
from release_plan import plan_release

REPO = "Vyachean/extstream"
FORMULA = "Formula/extstream.rb"


def remote_main():
    rows = git("ls-remote", "--refs", "origin", "refs/heads/main").decode().splitlines()
    if len(rows) != 1:
        raise ValueError("Cannot establish current main")
    sha, ref = rows[0].split("\t")
    if ref != "refs/heads/main":
        raise ValueError("Unexpected main reference")
    return sha


def require_main(expected):
    if remote_main() != expected:
        raise ValueError("Main advanced; stop and inspect release recovery state")


def gh(*args):
    return subprocess.check_output(["gh", *args], text=True, timeout=120)


def dispatch(workflow, branch, sha, inputs=None, **kwargs):
    result = api(f"repos/{REPO}/actions/workflows/{workflow}/dispatches",
                 {"ref": branch, "inputs": inputs or {}})
    run_id = positive_id(result.get("workflow_run_id"))
    print(f"Dispatched {workflow}: {run_id}", flush=True)
    return check(REPO, workflow, run_id, branch, sha, "workflow_dispatch", wait=True, **kwargs)


def get_pr(branch):
    rows = api(f"repos/{REPO}/pulls?state=all&base=main&head=Vyachean:{branch}&per_page=100")
    if len(rows) > 1:
        raise ValueError("Ambiguous release pull requests")
    return rows[0] if rows else None


def validate_pr(pr, branch, base, head):
    if (
        pr.get("state") != "open" or pr.get("draft") is not False
        or pr["base"]["ref"] != "main" or pr["base"]["sha"] != base
        or pr["head"]["ref"] != branch or pr["head"]["sha"] != head
        or pr["head"]["repo"]["full_name"] != REPO
        or pr["base"]["repo"]["full_name"] != REPO
    ):
        raise ValueError("Unexpected release PR state, repository or revision")
    return positive_id(pr.get("number"))


def fetch_branch(branch):
    git("fetch", "--no-tags", "origin", f"refs/heads/{branch}")
    return git("rev-parse", "FETCH_HEAD").decode().strip()


def merge_checked(branch, base, head, verify):
    # Never merge a PR whose remote head/base or complete tree changed.
    require_main(base)
    if fetch_branch(branch) != head:
        raise ValueError("Release PR head changed")
    verify(base, head)
    pr = get_pr(branch)
    if pr is None:
        raise ValueError("Expected release PR")
    number = validate_pr(pr, branch, base, head)
    # No --admin, no bypass, no force push, no auto-merge setting needed.
    gh("pr", "merge", str(number), "--repo", REPO, "--squash", "--match-head-commit", head)
    merged = api(f"repos/{REPO}/pulls/{number}")
    if merged.get("merged") is not True:
        raise ValueError("GitHub did not merge the exact release PR")
    sha = merged["merge_commit_sha"]
    require_main(sha)
    if fetch_branch("main") != sha:
        raise ValueError("Main changed during merge")
    # The REST merge endpoint pins head but not base. Recheck actual
    # resulting parent and full tree before any publication or next step.
    verify(base, sha)
    print(f"Merged {branch}: {sha}", flush=True)
    return sha


def remote_release_state():
    tags = git("ls-remote", "--tags", "--refs", "origin", "refs/tags/v*").decode()
    pages = json.loads(gh("api", "--paginate", "--slurp", f"repos/{REPO}/releases?per_page=100"))
    if not isinstance(pages, list) or any(not isinstance(page, list) for page in pages):
        raise ValueError("Unexpected release listing")
    return tags, [release for page in pages for release in page]


def plan_from_snapshot(source, bump, tags, releases):
    result = plan_release(
        tree_text(source, "Cargo.toml"), tree_text(source, "Cargo.lock"),
        tree_text(source, FORMULA), tags, releases, source, source, bump,
    )
    git("merge-base", "--is-ancestor", result["previous_commit"], source)
    if result["previous_commit"] == source:
        raise ValueError("No changes after published source")
    return result


def fresh_plan(source, bump):
    require_main(source)
    result = plan_from_snapshot(source, bump, *remote_release_state())
    require_main(source)
    return result


def recovery_plan(source, bump, approved):
    from release import validate_published_release
    from release_plan import next_version, parse_tags, project_version

    original = project_version(tree_text(source, "Cargo.toml"), tree_text(source, "Cargo.lock"))
    version = next_version(original, bump)
    tag = f"v{version}"
    tags, releases = remote_release_state()
    refs = parse_tags(tags)
    matching = [item for item in releases if item.get("tag_name") == tag]
    if tag in refs or matching:
        if tag not in refs or len(matching) != 1:
            raise ValueError("Incomplete or ambiguous candidate publication; inspect original native run")
        validate_published_release(version, matching[0])
        if matching[0].get("prerelease") is not False:
            raise ValueError("Expected stable candidate publication")
    # Only this dispatch's complete candidate is excluded when reconstructing
    # its historical baseline. Every unrelated newer tag/draft still blocks.
    baseline = plan_from_snapshot(
        source, bump,
        "\n".join(line for line in tags.splitlines() if not line.endswith(f"\trefs/tags/{tag}")),
        [item for item in releases if item.get("tag_name") != tag],
    )
    if baseline != approved:
        raise ValueError("Original approved release plan changed")
    return baseline, refs.get(tag)


def prepare_version(source, bump, version):
    branch = f"release/version-v{version}"
    require_main(source)
    if get_pr(branch) is not None or git("ls-remote", "--refs", "origin", f"refs/heads/{branch}"):
        raise ValueError(f"Existing release branch or PR {branch}; inspect recovery, do not overwrite")
    expected = expected_bump(*(tree_text(source, path) for path in FILES), bump)
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp) / "candidate"
        git("worktree", "add", "--detach", str(work), source)
        try:
            for path, content in expected.items():
                (work / path).write_text(content, encoding="utf-8")
            subprocess.run(["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"],
                           cwd=work, stdout=subprocess.DEVNULL, check=True, timeout=120)
            git("-C", str(work), "add", *FILES)
            git("-C", str(work), "-c", "user.name=github-actions[bot]",
                "-c", "user.email=41898282+github-actions[bot]@users.noreply.github.com",
                "-c", "commit.gpgsign=false", "commit", "-m", f"release: v{version}")
            head = git("-C", str(work), "rev-parse", "HEAD").decode().strip()
            if verify_candidate(source, head, bump) != version:
                raise ValueError("Unexpected candidate version")
            require_main(source)
            git("-C", str(work), "push", "origin", f"HEAD:refs/heads/{branch}")
        finally:
            git("worktree", "remove", "--force", str(work))
    gh("pr", "create", "--repo", REPO, "--base", "main", "--head", branch,
       "--title", f"release: v{version}", "--body",
       f"Deterministic version-only bump from {source}. Full CI and native preparation are required.")
    return branch, head


def published_formula(version, source):
    # The release workflow validates archive integrity before publication.
    # Read the actual published formula, validate metadata and tag again.
    from release import ARCHES, asset_name, formula, validate_published_release
    import hashlib
    tag = f"v{version}"
    refs = git("ls-remote", "--refs", "origin", f"refs/tags/{tag}").decode().splitlines()
    if refs != [f"{source}\trefs/tags/{tag}"]:
        raise ValueError("Published tag does not point to exact tested main")
    release = api(f"repos/{REPO}/releases/tags/{tag}")
    validate_published_release(version, release)
    if release.get("prerelease") is not False:
        raise ValueError("Expected stable release")
    assets = {asset["name"]: asset["digest"][7:] for asset in release["assets"]}
    expected = formula(version, {arch: assets[asset_name(version, arch)] for arch in ARCHES})
    if assets["extstream.rb"] != hashlib.sha256(expected.encode()).hexdigest():
        raise ValueError("Published formula digest mismatch")
    with tempfile.TemporaryDirectory() as directory:
        gh("release", "download", tag, "--repo", REPO, "--pattern", "extstream.rb", "--dir", directory)
        actual = (Path(directory) / "extstream.rb").read_bytes()
        if actual != expected.encode():
            raise ValueError("Published formula bytes mismatch")
    return {FORMULA: expected}


def orchestrate(source, bump, source_ci, source_event):
    if os.environ["GITHUB_REPOSITORY"] != REPO or os.environ["GITHUB_REF"] != "refs/heads/main":
        raise ValueError("Release requires trusted main dispatch")
    if git("rev-parse", "HEAD").decode().strip() != source:
        raise ValueError("Unexpected checked-out source")
    plan = fresh_plan(source, bump)
    version = plan["version"]
    print(f"Release plan: {json.dumps(plan)}", flush=True)

    # Explicit dispatches run even when bot-generated PR events require
    # approval. The merge API still independently enforces all protections.
    check(REPO, "ci.yml", source_ci, "main", source, source_event)
    require_main(source)
    if fresh_plan(source, bump) != plan:
        raise ValueError("Release plan changed during checks")
    branch, head = prepare_version(source, bump, version)
    dispatch("ci.yml", branch, head)
    dispatch("release.yml", branch, head, {"publish": False})
    merged = merge_checked(branch, source, head,
                           lambda base, candidate: verify_candidate(base, candidate, bump))

    ci_run = dispatch("ci.yml", "main", merged)
    require_main(merged)
    dispatch("release.yml", "main", merged,
             {"publish": True, "version": version, "commit": merged, "ci_run": str(ci_run),
              "previous_tag": f'v{plan["previous_version"]}', "previous_commit": plan["previous_commit"]},
             publication=True)
    print(f"Published v{version}; verifying Homebrew delivery", flush=True)

    branch = f"release/homebrew-v{version}"
    require_main(merged)
    expected = published_formula(version, merged)
    head = fetch_branch(branch)
    verify_tree(merged, head, expected)
    dispatch("ci.yml", branch, head)
    dispatch("release.yml", branch, head, {"publish": False}, published_formula=True)
    if published_formula(version, merged) != expected:
        raise ValueError("Published formula changed")
    final = merge_checked(branch, merged, head,
                          lambda base, candidate: verify_tree(base, candidate, expected))
    dispatch("ci.yml", "main", final)
    print(f"Release v{version} and Homebrew delivery complete: {final}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", required=True)
    parser.add_argument("--bump", required=True, choices=("patch", "minor", "major"))
    parser.add_argument("--source-ci", required=True, type=int)
    parser.add_argument("--source-event", required=True, choices=("push", "workflow_dispatch"))
    args = parser.parse_args()
    orchestrate(args.source, args.bump, positive_id(args.source_ci), args.source_event)


if __name__ == "__main__":
    main()
