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
from release_gate import api, check, dispatch_pair as run_dispatch_pair, positive_id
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
    return check(REPO, workflow, run_id, branch, sha, "workflow_dispatch",
                 wait=True, new_dispatch=True, **kwargs)


def dispatch_pair(branch, sha, published_formula=False):
    native_options = {"published_formula": True} if published_formula else {}
    return run_dispatch_pair(REPO, [
        ("ci.yml", branch, sha, {}, {}),
        ("release.yml", branch, sha, {"publish": False}, native_options),
    ])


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
    if merged.get("merged") is not True or merged.get("number") != number:
        raise ValueError("GitHub did not merge the exact release PR")
    if merged["head"]["sha"] != head:
        raise ValueError("Merged release PR head changed")
    sha = merged_revision(merged, branch, base, verify)
    # A normal merge must be the current tip, not an earlier ancestor.
    require_main(sha)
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
            # Empty expected lease requires the branch to be absent at the
            # server, so an existing ref is never updated even on a race.
            git("-C", str(work), "push", f"--force-with-lease=refs/heads/{branch}:",
                "origin", f"HEAD:refs/heads/{branch}")
        finally:
            git("worktree", "remove", "--force", str(work))
    gh("pr", "create", "--repo", REPO, "--base", "main", "--head", branch,
       "--title", f"release: v{version}", "--body",
       f"Deterministic version-only bump from {source}. Full CI and native preparation are required.")
    return branch, head


def published_formula(version, source):
    # The release workflow validates archive integrity before publication.
    # Read the actual published formula, validate metadata and tag again.
    from release import published_index
    tag = f"v{version}"
    refs = git("ls-remote", "--refs", "origin", f"refs/tags/{tag}").decode().splitlines()
    if refs != [f"{source}\trefs/tags/{tag}"]:
        raise ValueError("Published tag does not point to exact tested main")
    release = api(f"repos/{REPO}/releases/tags/{tag}")
    if release.get("prerelease") is not False:
        raise ValueError("Expected stable release")
    expected, checksums = published_index(version, release)
    with tempfile.TemporaryDirectory() as directory:
        gh("release", "download", tag, "--repo", REPO, "--pattern", "extstream.rb",
           "--pattern", "SHA256SUMS", "--dir", directory)
        if ((Path(directory) / "extstream.rb").read_bytes() != expected.encode("ascii")
                or (Path(directory) / "SHA256SUMS").read_bytes() != checksums.encode("ascii")):
            raise ValueError("Published formula or checksum bytes mismatch")
    return {FORMULA: expected}


def merged_revision(pr, branch, base, verify):
    """Revalidate a prior squash merge against the original approved tree."""
    if (
        pr.get("state") != "closed" or not pr.get("merged_at")
        or pr["base"]["ref"] != "main" or pr["head"]["ref"] != branch
        or pr["base"]["repo"]["full_name"] != REPO
        or pr["head"]["repo"]["full_name"] != REPO
    ):
        raise ValueError("Unexpected previous release PR state")
    number = positive_id(pr.get("number"))
    head = pr["head"]["sha"]
    git("fetch", "--no-tags", "origin", f"refs/pull/{number}/head")
    if git("rev-parse", "FETCH_HEAD").decode().strip() != head:
        raise ValueError("Previous release PR head changed")
    verify(base, head)

    # GitHub may omit merge_commit_sha even for a closed, merged PR.
    # Derive the only possible squash result from the approved base and
    # current main's first-parent chain; never accept the PR head itself,
    # an arbitrary caller-provided SHA, or a matching tree on another base.
    main = fetch_branch("main")
    git("merge-base", "--is-ancestor", base, main)
    chain = git("rev-list", "--first-parent", "--reverse", f"{base}..{main}").decode().splitlines()
    # During version recovery, main may already contain the formula merge.
    # The caller verifies that second commit independently before proceeding.
    limit = 2 if branch.startswith("release/version-v") else 1
    if not 1 <= len(chain) <= limit:
        raise ValueError("Unexpected main history after approved release base")
    sha = chain[0]
    recorded = pr.get("merge_commit_sha")
    if recorded is not None and recorded != sha:
        raise ValueError("Recorded squash merge does not match main history")
    verify(base, sha)
    return sha


def recover_open_pr(branch, base, verify, create):
    """Accept an existing branch only if its exact tree is authorized."""
    require_main(base)
    pr = get_pr(branch)
    refs = git("ls-remote", "--refs", "origin", f"refs/heads/{branch}")
    if not refs:
        if pr is not None:
            raise ValueError("Existing release PR has no branch")
        head = create()
    else:
        head = fetch_branch(branch)
    verify(base, head)
    if pr is None:
        # Recheck before creating a PR after a prior interrupted push.
        pr = get_pr(branch)
        if pr is None:
            require_main(base)
            gh("pr", "create", "--repo", REPO, "--base", "main", "--head", branch,
               "--title", f"release: {branch.split('/')[-1]}",
               "--body", f"Recovered verified release-only change from {base}.")
            pr = get_pr(branch)
    if pr is None:
        raise ValueError("Missing recovered release PR")
    validate_pr(pr, branch, base, head)
    return head


def create_formula_branch(branch, base, expected):
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp) / "formula"
        git("worktree", "add", "--detach", str(work), base)
        try:
            (work / FORMULA).write_text(expected[FORMULA], encoding="utf-8")
            git("-C", str(work), "add", FORMULA)
            git("-C", str(work), "-c", "user.name=github-actions[bot]",
                "-c", "user.email=41898282+github-actions[bot]@users.noreply.github.com",
                "-c", "commit.gpgsign=false", "commit", "-m", f"release: {branch.split('/')[-1]}")
            head = git("-C", str(work), "rev-parse", "HEAD").decode().strip()
            verify_tree(base, head, expected)
            require_main(base)
            # Empty expected lease requires the branch to be absent at the
            # server, so an existing ref is never updated even on a race.
            git("-C", str(work), "push", f"--force-with-lease=refs/heads/{branch}:",
                "origin", f"HEAD:refs/heads/{branch}")
            return head
        finally:
            git("worktree", "remove", "--force", str(work))


def completed_runs(workflow, branch, sha):
    pages = json.loads(gh("api", "--paginate", "--slurp",
                          f"repos/{REPO}/actions/workflows/{workflow}/runs?head_sha={sha}&branch={branch}&event=workflow_dispatch&per_page=100"))
    if not isinstance(pages, list):
        raise ValueError("Unexpected workflow listing")
    runs = [run for page in pages for run in page["workflow_runs"]]
    if any(run.get("status") != "completed" for run in runs):
        raise ValueError(f"A {workflow} workflow is still active; inspect it before recovery")
    return runs


def require_prior_publication(sha):
    """A tag or release listing alone is insufficient acceptance evidence."""
    from release_gate import validate_jobs, validate_run
    root = f"repos/{REPO}/actions"
    workflow_id = positive_id(api(f"{root}/workflows/release.yml")["id"])
    proven = []
    for item in completed_runs("release.yml", "main", sha):
        run_id = positive_id(item.get("id"))
        run = api(f"{root}/runs/{run_id}")
        if run.get("id") != run_id or not validate_run(run, workflow_id, REPO, "main", sha, "workflow_dispatch"):
            raise ValueError("Unexpected prior publication run")
        attempt = run["run_attempt"]
        result = api(f"{root}/runs/{run_id}/attempts/{attempt}/jobs?per_page=100")
        jobs = result["jobs"]
        if result["total_count"] != len(jobs):
            raise ValueError("Incomplete prior native job listing")
        if not any(job.get("name") == "publish" and job.get("conclusion") == "success" for job in jobs):
            continue
        validate_jobs("release.yml", run, jobs, publication=True, recovery=True)
        latest = api(f"{root}/runs/{run_id}")
        if latest.get("run_attempt") != attempt or latest.get("status") != "completed":
            raise ValueError("Prior publication run changed")
        proven.append(run_id)
    if len(proven) != 1:
        raise ValueError("No unique complete native publication evidence; inspect original run")
    return proven[0]


def require_prior_pr_checks(pr, branch, published=False):
    sha = pr["head"]["sha"]
    for workflow in ("ci.yml", "release.yml"):
        successes = [item for item in completed_runs(workflow, branch, sha)
                     if item.get("conclusion") == "success"]
        if not successes:
            raise ValueError(f"No successful prior PR {workflow}; inspect merged PR")
        check(REPO, workflow, positive_id(successes[0]["id"]), branch, sha,
              "workflow_dispatch", published_formula=published and workflow == "release.yml")


def publish_candidate(merged, plan):
    version = plan["version"]
    require_main(merged)
    ci_run = dispatch("ci.yml", "main", merged)
    require_main(merged)
    dispatch("release.yml", "main", merged,
             {"publish": True, "version": version, "commit": merged, "ci_run": str(ci_run),
              "previous_tag": f'v{plan["previous_version"]}', "previous_commit": plan["previous_commit"]},
             publication=True)
    print(f"Published v{version}; verifying Homebrew delivery", flush=True)


def resume(source, bump, approved, source_ci, source_event):
    check(REPO, "ci.yml", source_ci, "main", source, source_event)
    fetch_branch("main")
    plan, published_sha = recovery_plan(source, bump, approved)
    version = plan["version"]
    version_branch = f"release/version-v{version}"
    formula_branch = f"release/homebrew-v{version}"
    verify_version = lambda base, candidate: verify_candidate(base, candidate, bump)
    pr = get_pr(version_branch)
    if pr is not None and pr.get("merged_at"):
        merged = merged_revision(pr, version_branch, source, verify_version)
        require_prior_pr_checks(pr, version_branch)
    else:
        if published_sha is not None:
            raise ValueError("Published candidate without verified version PR merge")
        head = recover_open_pr(version_branch, source, verify_version,
                               lambda: prepare_version(source, bump, version)[1])
        dispatch_pair(version_branch, head)
        merged = merge_checked(version_branch, source, head, verify_version)

    if published_sha is None:
        require_main(merged)
        completed_runs("release.yml", "main", merged)
        # A publisher could have finished since the original snapshot.
        if recovery_plan(source, bump, approved)[1] is not None:
            raise ValueError("Publication state changed; inspect and rerun original job")
        publish_candidate(merged, plan)
    elif published_sha != merged:
        raise ValueError("Existing tag does not match approved version merge")
    else:
        require_prior_publication(merged)
        print(f"Reusing verified published v{version}; no new tag or release", flush=True)

    expected = published_formula(version, merged)
    verify_formula = lambda base, candidate: verify_tree(base, candidate, expected)
    pr = get_pr(formula_branch)
    if pr is not None and pr.get("merged_at"):
        final = merged_revision(pr, formula_branch, merged, verify_formula)
        require_main(final)
        require_prior_pr_checks(pr, formula_branch, published=True)
    else:
        head = recover_open_pr(formula_branch, merged, verify_formula,
                               lambda: create_formula_branch(formula_branch, merged, expected))
        dispatch_pair(formula_branch, head, published_formula=True)
        if published_formula(version, merged) != expected:
            raise ValueError("Published formula changed")
        final = merge_checked(formula_branch, merged, head, verify_formula)
    dispatch("ci.yml", "main", final)
    require_main(final)
    print(f"Release v{version} and Homebrew delivery complete: {final}", flush=True)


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
    dispatch_pair(branch, head)
    merged = merge_checked(branch, source, head,
                           lambda base, candidate: verify_candidate(base, candidate, bump))

    publish_candidate(merged, plan)

    branch = f"release/homebrew-v{version}"
    require_main(merged)
    expected = published_formula(version, merged)
    head = fetch_branch(branch)
    verify_tree(merged, head, expected)
    dispatch_pair(branch, head, published_formula=True)
    if published_formula(version, merged) != expected:
        raise ValueError("Published formula changed")
    final = merge_checked(branch, merged, head,
                          lambda base, candidate: verify_tree(base, candidate, expected))
    dispatch("ci.yml", "main", final)
    require_main(final)
    print(f"Release v{version} and Homebrew delivery complete: {final}", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", required=True)
    parser.add_argument("--bump", required=True, choices=("patch", "minor", "major"))
    parser.add_argument("--source-ci", required=True, type=int)
    parser.add_argument("--source-event", required=True, choices=("push", "workflow_dispatch"))
    parser.add_argument("--approved-plan", required=True)
    args = parser.parse_args()
    if os.environ["GITHUB_REPOSITORY"] != REPO or os.environ["GITHUB_REF"] != "refs/heads/main":
        raise ValueError("Release requires trusted main dispatch")
    if git("rev-parse", "HEAD").decode().strip() != args.source:
        raise ValueError("Unexpected checked-out source")
    approved = json.loads(args.approved_plan)
    if positive_id(int(os.environ["GITHUB_RUN_ATTEMPT"])) > 1:
        resume(args.source, args.bump, approved, positive_id(args.source_ci), args.source_event)
    else:
        if fresh_plan(args.source, args.bump) != approved:
            raise ValueError("Approved plan changed")
        orchestrate(args.source, args.bump, positive_id(args.source_ci), args.source_event)


if __name__ == "__main__":
    main()
