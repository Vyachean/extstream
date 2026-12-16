#!/usr/bin/env python3
"""Dispatch and validate exact-revision release gates with the job GITHUB_TOKEN."""
import argparse
import json
import os
import re
import subprocess
import time
from concurrent.futures import ThreadPoolExecutor, as_completed

CI_JOBS = frozenset({
    "rust", "msrv", "advisories", "licenses", "filesystems", "integration",
    "gnome_51", "live_packages", "live_tracking", "live_discovery",
})
NATIVE_JOBS = frozenset({
    "plan", "Build (x86_64)", "Build (aarch64)", "assemble",
    "Install and upgrade (x86_64)", "Install and upgrade (aarch64)",
})
WORKFLOWS = {"ci.yml": CI_JOBS, "release.yml": NATIVE_JOBS}
INITIAL_VISIBILITY_SECONDS = 60
INITIAL_VISIBILITY_POLL_SECONDS = 2


class ApiError(RuntimeError):
    """A GitHub CLI API failure with its HTTP status when available."""

    def __init__(self, path, detail):
        self.path = path
        # gh's API error diagnostic ends with the status in parentheses. Do
        # not treat arbitrary response text or transport output as an HTTP code.
        match = re.fullmatch(r"gh: .+ \(HTTP ([1-5]\d{2})\)", detail.strip())
        self.status = int(match.group(1)) if match else None
        super().__init__(f"GitHub API request failed for {path}: {detail.strip()}")


def positive_id(value):
    if type(value) is not int or value <= 0:
        raise ValueError("Expected positive GitHub run/attempt identifier")
    return value


def validate_run(run, workflow_id, repository, branch, sha, event):
    if (
        run.get("workflow_id") != workflow_id
        or run.get("head_sha") != sha
        or run.get("head_branch") != branch
        or run.get("event") != event
        or (run.get("head_repository") or {}).get("full_name") != repository
    ):
        raise ValueError("Workflow run is not the expected workflow, repository, event or revision")
    positive_id(run.get("id"))
    positive_id(run.get("run_attempt"))
    return run.get("status") == "completed"


def validate_jobs(workflow, run, jobs, published_formula=False, publication=False,
                  recovery=False):
    if recovery and (workflow != "release.yml" or not publication or published_formula):
        raise ValueError("Recovery evidence requires native publication")
    conclusions = {"success", "failure", "cancelled"} if recovery else {"success"}
    if run.get("status") != "completed" or run.get("conclusion") not in conclusions:
        raise ValueError("Required workflow did not succeed")
    required = WORKFLOWS[workflow]
    if publication:
        if workflow != "release.yml":
            raise ValueError("Publication requires the release workflow")
        # A completed publish job is sufficient evidence for recovering the
        # separate formula delivery. All preceding native gates still must pass.
        required = required | ({"publish"} if recovery else {"publish", "homebrew"})
    if published_formula and (workflow != "release.yml" or publication):
        raise ValueError("Published formula test requires native preparation only")
    expected = {name: [] for name in required}
    for job in jobs:
        name = job.get("name")
        if name in expected:
            expected[name].append(job)
    for name, matches in expected.items():
        if len(matches) != 1:
            raise ValueError(f"Missing or ambiguous required job: {name}")
        job = matches[0]
        if (
            job.get("run_id") != run["id"]
            or job.get("run_attempt", run["run_attempt"]) != run["run_attempt"]
            or job.get("head_sha") != run["head_sha"]
            or job.get("status") != "completed"
            or job.get("conclusion") != "success"
        ):
            raise ValueError(f"Required exact-attempt job did not succeed: {name}")
        if published_formula and name.startswith("Install and upgrade"):
            steps = [
                step for step in job.get("steps", [])
                if step.get("name") == "Verify and install the exact published Homebrew formula"
            ]
            if len(steps) != 1 or steps[0].get("conclusion") != "success":
                raise ValueError(f"Published HTTPS formula test did not succeed: {name}")


def api(path, payload=None, timeout=60):
    args = ["gh", "api", "-H", "X-GitHub-Api-Version: 2026-03-10", path]
    if payload is not None:
        args += ["--method", "POST", "--input", "-"]
    result = subprocess.run(
        args, input=json.dumps(payload) if payload is not None else None,
        text=True, stdout=subprocess.PIPE, stderr=subprocess.PIPE, timeout=timeout,
    )
    if result.returncode:
        detail = result.stderr or f"gh exited {result.returncode}"
        for secret in (os.environ.get("EXTSTREAM_GITHUB_TOKEN"), os.environ.get("GITHUB_TOKEN"),
                       os.environ.get("GH_TOKEN")):
            if secret:
                detail = detail.replace(secret, "[REDACTED]")
        raise ApiError(path, detail)
    return json.loads(result.stdout)


def check(repository, workflow, run_id, branch, sha, event, published_formula=False, publication=False,
          wait=False, new_dispatch=False, return_attempt=False):
    root = f"repos/{repository}/actions"
    workflow_id = positive_id(api(f"{root}/workflows/{workflow}")["id"])
    started = time.monotonic()
    deadline = started + 1800
    visibility_deadline = started + INITIAL_VISIBILITY_SECONDS if new_dispatch else started
    observed = False
    last_visibility_error = None
    while True:
        retry = new_dispatch and not observed
        if retry:
            remaining = min(visibility_deadline, deadline) - time.monotonic()
            if remaining <= 0:
                raise ValueError(
                    f"Dispatched run {run_id} remained unavailable for up to "
                    f"{INITIAL_VISIBILITY_SECONDS}s; last error: {last_visibility_error}"
                )
            run_timeout = min(60, remaining)
        else:
            run_timeout = 60
        try:
            run = api(f"{root}/runs/{run_id}", timeout=run_timeout)
        except ApiError as error:
            if error.status != 404 or observed or not new_dispatch:
                raise
            now = time.monotonic()
            last_visibility_error = error
            if now >= visibility_deadline or now >= deadline:
                raise ValueError(
                    f"Dispatched run {run_id} remained unavailable for up to "
                    f"{INITIAL_VISIBILITY_SECONDS}s; last error: {error}"
                ) from error
            time.sleep(min(INITIAL_VISIBILITY_POLL_SECONDS, visibility_deadline - now, deadline - now))
            continue
        if retry and time.monotonic() >= visibility_deadline:
            raise ValueError(
                f"Dispatched run {run_id} became visible outside the "
                f"{INITIAL_VISIBILITY_SECONDS}s initial visibility window"
            )
        observed = True
        if run.get("id") != run_id:
            raise ValueError("Unexpected workflow run ID")
        if validate_run(run, workflow_id, repository, branch, sha, event):
            break
        if not wait or time.monotonic() >= deadline:
            raise ValueError(f"Required run {run_id} has not completed; inspect Actions")
        time.sleep(15)
    attempt = run["run_attempt"]
    # The current suite is much smaller than one page. Refuse truncation
    # rather than accepting a subset of jobs from a different attempt.
    result = api(f"{root}/runs/{run_id}/attempts/{attempt}/jobs?per_page=100")
    jobs = result["jobs"]
    if result["total_count"] != len(jobs):
        raise ValueError("Incomplete workflow job listing")
    validate_jobs(workflow, run, jobs, published_formula, publication)
    latest = api(f"{root}/runs/{run_id}")
    if latest.get("run_attempt") != attempt or latest.get("conclusion") != "success":
        raise ValueError("Workflow was rerun during validation")
    return (run_id, attempt) if return_attempt else run_id


def dispatch_pair(repository, specs):
    """Dispatch and validate each independent gate in its own worker.

    Each spec is (workflow, branch, sha, inputs, check_options). Dispatches
    and checks proceed independently, so a slow POST cannot delay the other
    run's visibility window.
    """
    def dispatch_and_check(spec):
        workflow, branch, sha, inputs, options = spec
        result = api(f"repos/{repository}/actions/workflows/{workflow}/dispatches",
                     {"ref": branch, "inputs": inputs})
        run_id = positive_id(result.get("workflow_run_id"))
        dispatched[workflow] = run_id
        print(f"Dispatched {workflow} on {branch} at {sha}: run {run_id}", flush=True)
        try:
            attempt_identity = check(repository, workflow, run_id, branch, sha,
                                     "workflow_dispatch", wait=True, new_dispatch=True,
                                     return_attempt=True, **options)
        except Exception as error:
            raise ValueError(f"{workflow} run {run_id}: {error}") from error
        print(f"Validated {workflow} run {run_id}", flush=True)
        return attempt_identity

    failures = []
    dispatched = {}
    results = {}
    attempts = {}
    if specs:
        with ThreadPoolExecutor(max_workers=len(specs)) as pool:
            futures = {}
            for spec in specs:
                future = pool.submit(dispatch_and_check, spec)
                futures[future] = spec
            for future in as_completed(futures):
                workflow, branch, sha, _, _ = futures[future]
                try:
                    run_id, attempt = future.result()
                    results[workflow] = run_id
                    attempts[workflow] = (run_id, attempt)
                except Exception as error:
                    failures.append(f"{workflow} on {branch} at {sha}: {error}")
    # A sibling can finish after an earlier check's final GET. Recheck both
    # attempt identities at the mutation boundary, after all workers complete.
    for workflow, (run_id, attempt) in attempts.items():
        try:
            latest = api(f"repos/{repository}/actions/runs/{run_id}")
            if latest.get("id") != run_id or latest.get("run_attempt") != attempt or \
                    latest.get("status") != "completed" or latest.get("conclusion") != "success":
                raise ValueError("Workflow attempt changed after validation")
        except Exception as error:
            failures.append(f"{workflow} run {run_id}: final attempt identity check failed: {error}")
    if failures:
        ids = ", ".join(f"{workflow}={dispatched[workflow]}" for workflow, *_ in specs
                         if workflow in dispatched) or "none"
        raise ValueError(f"Parallel release gates failed; dispatched run IDs: {ids}; " + "; ".join(failures))
    return results


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("workflow", nargs="?", choices=tuple(WORKFLOWS))
    parser.add_argument("--branch", required=True)
    parser.add_argument("--sha", required=True)
    parser.add_argument("--run-id", type=int)
    parser.add_argument("--event", choices=("push", "workflow_dispatch"), default="workflow_dispatch")
    parser.add_argument("--dispatch", action="store_true")
    parser.add_argument("--published-formula", action="store_true")
    parser.add_argument("--wait", action="store_true")
    parser.add_argument("--dispatch-pair", action="store_true")
    args = parser.parse_args()
    repository = os.environ["GITHUB_REPOSITORY"]
    if repository.lower() != "vyachean/extstream":
        raise ValueError("Release gates require the Extstream repository")
    if not re.fullmatch(r"[0-9a-f]{40}", args.sha):
        raise ValueError("Expected exact revision SHA")
    if not re.fullmatch(r"main|release/(?:version|homebrew)-v[0-9]+\.[0-9]+\.[0-9]+", args.branch):
        raise ValueError("Unexpected release gate branch")
    if args.dispatch_pair:
        if args.workflow is not None or args.run_id is not None or args.event != "workflow_dispatch" or \
                args.published_formula or args.dispatch or args.wait:
            parser.error("Pair dispatch accepts only branch and SHA")
        if args.branch != "main":
            parser.error("Pair rehearsal is restricted to trusted main")
        dispatch_pair(repository, [
            ("ci.yml", args.branch, args.sha, {}, {}),
            ("release.yml", args.branch, args.sha, {"publish": False}, {}),
        ])
        print("Both exact-head gates succeeded", flush=True)
        return
    if args.workflow is None:
        parser.error("workflow is required unless --dispatch-pair is used")
    if args.published_formula and not args.branch.startswith("release/homebrew-v"):
        raise ValueError("Published formula gate requires a formula branch")
    if args.workflow == "release.yml" and args.branch.startswith("release/homebrew-v") and not args.published_formula:
        parser.error("Formula branch release checks require --published-formula")
    if args.dispatch:
        if args.run_id is not None or args.event != "workflow_dispatch":
            parser.error("Dispatch or check an existing run, not both")
        # Explicit dispatch is supported with GITHUB_TOKEN. The 2026-03-10
        # API returns a run ID; never select a run by approximate timestamp.
        inputs = {"publish": False} if args.workflow == "release.yml" else {}
        result = api(f"repos/{repository}/actions/workflows/{args.workflow}/dispatches",
                     {"ref": args.branch, "inputs": inputs})
        run_id = positive_id(result.get("workflow_run_id"))
        print(f"Dispatched {args.workflow}: {run_id}", flush=True)
        new_dispatch = True
    else:
        run_id = positive_id(args.run_id)
        new_dispatch = False
    check(repository, args.workflow, run_id, args.branch, args.sha, args.event,
          published_formula=args.published_formula, wait=args.wait or args.dispatch,
          new_dispatch=new_dispatch)
    print(run_id)


if __name__ == "__main__":
    main()
