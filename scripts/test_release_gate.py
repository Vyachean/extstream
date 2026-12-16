import unittest
from unittest.mock import Mock, patch
import os
import sys
import threading

import release_gate
import release_orchestrate
from release_gate import CI_JOBS, NATIVE_JOBS, validate_jobs, validate_run

SHA = "a" * 40
REPO = "Vyachean/extstream"
RUN = {"workflow_id": 19, "id": 29, "run_attempt": 1, "head_sha": SHA,
       "head_branch": "main", "head_repository": {"full_name": REPO},
       "event": "workflow_dispatch", "status": "completed", "conclusion": "success"}


def jobs(names):
    return [
        {"name": name, "run_id": RUN["id"], "run_attempt": RUN["run_attempt"],
         "head_sha": SHA, "status": "completed", "conclusion": "success",
         "steps": [{"name": "Verify and install the exact published Homebrew formula", "conclusion": "success"}]}
        for name in sorted(names)
    ]


class ReleaseGateTest(unittest.TestCase):
    def test_pair_dispatches_once_then_checks_concurrently_with_exact_identity(self):
        barrier = threading.Barrier(2, timeout=3)
        calls = []
        def api(path, payload=None, **kwargs):
            calls.append((path, payload))
            if path.endswith("/dispatches"):
                return {"workflow_run_id": 31 if "ci.yml" in path else 32}
            if "/actions/runs/" in path:
                return dict(RUN, id=int(path.rsplit("/", 1)[-1]))
            raise AssertionError(path)
        def check(repository, workflow, run_id, branch, sha, event, **kwargs):
            barrier.wait()
            self.assertEqual((repository, branch, sha, event), (REPO, "main", SHA, "workflow_dispatch"))
            self.assertEqual(run_id, 31 if workflow == "ci.yml" else 32)
            self.assertTrue(kwargs["wait"] and kwargs["new_dispatch"])
            self.assertEqual(kwargs.get("published_formula", False), workflow == "release.yml")
            self.assertTrue(kwargs["return_attempt"])
            return run_id, 1
        specs = [("ci.yml", "main", SHA, {}, {}),
                 ("release.yml", "main", SHA, {"publish": False}, {"published_formula": True})]
        with patch.object(release_gate, "api", side_effect=api), patch.object(release_gate, "check", side_effect=check):
            self.assertEqual(release_gate.dispatch_pair(REPO, specs), {"ci.yml": 31, "release.yml": 32})
        dispatches = [(path, body) for path, body in calls if path.endswith("/dispatches")]
        self.assertEqual(len(dispatches), 2)
        self.assertCountEqual(dispatches, [
            ("repos/Vyachean/extstream/actions/workflows/ci.yml/dispatches",
             {"ref": "main", "inputs": {}}),
            ("repos/Vyachean/extstream/actions/workflows/release.yml/dispatches",
             {"ref": "main", "inputs": {"publish": False}}),
        ])

    def test_first_check_starts_before_slow_second_dispatch_returns(self):
        first_check_started = threading.Event()
        second_dispatch_returned = threading.Event()
        ids = {"ci.yml": 61, "release.yml": 62}

        def api(path, payload=None, **kwargs):
            if path.endswith("/dispatches"):
                workflow = "ci.yml" if "ci.yml" in path else "release.yml"
                if workflow == "release.yml":
                    self.assertTrue(first_check_started.wait(2), "first check did not start before second POST")
                    second_dispatch_returned.set()
                return {"workflow_run_id": ids[workflow]}
            run_id = int(path.rsplit("/", 1)[-1])
            return dict(RUN, id=run_id)

        def check(repository, workflow, run_id, *args, **kwargs):
            if workflow == "ci.yml":
                first_check_started.set()
                self.assertTrue(second_dispatch_returned.wait(2), "second dispatch did not finish")
            return run_id, 1

        with patch.object(release_gate, "api", side_effect=api), \
                patch.object(release_gate, "check", side_effect=check):
            self.assertEqual(release_gate.dispatch_pair(REPO, [
                ("ci.yml", "main", SHA, {}, {}),
                ("release.yml", "main", SHA, {"publish": False}, {}),
            ]), ids)

    def test_pair_rechecks_both_attempts_after_sibling_completion(self):
        def api(path, payload=None, **kwargs):
            if path.endswith("/dispatches"):
                return {"workflow_run_id": 71 if "ci.yml" in path else 72}
            run_id = int(path.rsplit("/", 1)[-1])
            attempt = 2 if run_id == 72 else 1
            return dict(RUN, id=run_id, run_attempt=attempt)

        def check(repository, workflow, run_id, *args, **kwargs):
            return run_id, 1

        with patch.object(release_gate, "api", side_effect=api) as mocked_api, \
                patch.object(release_gate, "check", side_effect=check):
            with self.assertRaisesRegex(ValueError, "release.yml run 72: final attempt identity check failed"):
                release_gate.dispatch_pair(REPO, [
                    ("ci.yml", "main", SHA, {}, {}),
                    ("release.yml", "main", SHA, {"publish": False}, {}),
                ])
        final_reads = [call for call in mocked_api.call_args_list
                       if "/actions/runs/" in call.args[0]]
        self.assertCountEqual([call.args[0].rsplit("/", 1)[-1] for call in final_reads], ["71", "72"])

    def test_pair_gate_failure_reports_both_run_ids_and_dispatch_failure_fails_closed(self):
        def api(path, payload=None, **kwargs):
            if path.endswith("/dispatches"):
                return {"workflow_run_id": 41 if "ci.yml" in path else 42}
            if "/actions/runs/" in path:
                return dict(RUN, id=int(path.rsplit("/", 1)[-1]))
            raise AssertionError(path)
        def failed_check(repository, workflow, run_id, *args, **kwargs):
            if workflow == "release.yml":
                raise ValueError("jobs failed")
            return run_id, 1
        with patch.object(release_gate, "api", side_effect=api), patch.object(release_gate, "check", side_effect=failed_check):
            with self.assertRaisesRegex(ValueError, r"ci.yml=41, release.yml=42.*release.yml run 42"):
                release_gate.dispatch_pair(REPO, [("ci.yml", "main", SHA, {}, {}),
                    ("release.yml", "main", SHA, {"publish": False}, {})])
        ids = iter((51,))
        def partial(path, payload=None, **kwargs):
            if "ci.yml" in path:
                return {"workflow_run_id": next(ids)}
            raise release_gate.ApiError(path, "gh: denied (HTTP 403)")
        with patch.object(release_gate, "api", side_effect=partial), patch.object(release_gate, "check", return_value=(51, 1)) as checked:
            with self.assertRaisesRegex(ValueError, r"ci.yml=51.*release.yml on main"):
                release_gate.dispatch_pair(REPO, [("ci.yml", "main", SHA, {}, {}),
                    ("release.yml", "main", SHA, {"publish": False}, {})])
        checked.assert_called_once()

    def api_success_responses(self, run=None):
        run = run or RUN
        return [
            {"id": 19}, run,
            {"total_count": len(CI_JOBS), "jobs": [
                {"name": name, "run_id": RUN["id"], "run_attempt": RUN["run_attempt"],
                 "head_sha": SHA, "status": "completed", "conclusion": "success"}
                for name in sorted(CI_JOBS)
            ]}, run,
        ]

    def dispatched(self, responses):
        outputs = [{"workflow_run_id": RUN["id"]}] + list(responses)
        mocked_api = Mock(side_effect=outputs)
        with patch.object(release_orchestrate, "api", mocked_api), \
                patch.object(release_gate, "api", mocked_api), \
                patch.object(release_gate.time, "monotonic", side_effect=[0, 0, 0, 0, 0, 0, 0]), \
                patch.object(release_gate.time, "sleep") as sleep:
            result = release_orchestrate.dispatch("ci.yml", "main", SHA)
        return result, mocked_api, sleep

    def test_explicit_dispatch_retries_initial_404_once_path_until_run_is_visible(self):
        sequence = [{"id": 19}, release_gate.ApiError("run", "gh: Not Found (HTTP 404)"),
                    *self.api_success_responses()[1:]]
        result, mocked_api, sleep = self.dispatched(sequence)
        self.assertEqual(result, RUN["id"])
        self.assertEqual(mocked_api.call_count, 6)  # one dispatch and five read requests
        self.assertEqual(sleep.call_count, 1)
        self.assertEqual(sleep.call_args.args[0], 2)
        self.assertEqual(mocked_api.call_args_list[0].args[1], {"ref": "main", "inputs": {}})

    def test_initial_404_expires_at_bounded_visibility_deadline(self):
        now = [0.0]
        errors = [release_gate.ApiError("run", "gh: Not Found (HTTP 404)") for _ in range(40)]
        mock_api = Mock(side_effect=[{"workflow_run_id": RUN["id"]}, {"id": 19}, *errors])
        with patch.object(release_orchestrate, "api", mock_api), \
                patch.object(release_gate, "api", mock_api), \
                patch.object(release_gate.time, "monotonic", side_effect=lambda: now[0]), \
                patch.object(release_gate.time, "sleep", side_effect=lambda delay: now.__setitem__(0, now[0] + delay)) as sleep:
            with self.assertRaisesRegex(ValueError, "remained unavailable.*HTTP 404"):
                release_orchestrate.dispatch("ci.yml", "main", SHA)
        self.assertEqual(mock_api.call_count, 32)  # dispatch, workflow, and 30 run GETs
        self.assertEqual(now[0], 60)

    def test_visibility_retry_never_starts_at_deadline_or_accepts_slow_response(self):
        # The initial request returns a 404 at t=59; a sleep advances to t=60.
        mock_api = Mock(side_effect=[{"id": 19}, release_gate.ApiError("run", "gh: Not Found (HTTP 404)")])
        now = [0.0]
        def slow_404(path, **kwargs):
            if path.endswith("/workflows/ci.yml"):
                return {"id": 19}
            now[0] = 59
            raise release_gate.ApiError("run", "gh: Not Found (HTTP 404)")
        mock_api = Mock(side_effect=slow_404)
        with patch.object(release_gate, "api", mock_api), \
                patch.object(release_gate.time, "monotonic", side_effect=lambda: now[0]), \
                patch.object(release_gate.time, "sleep", side_effect=lambda delay: now.__setitem__(0, now[0] + delay)) as sleep:
            with self.assertRaisesRegex(ValueError, "remained unavailable"):
                release_gate.check(REPO, "ci.yml", RUN["id"], "main", SHA,
                                   "workflow_dispatch", wait=True, new_dispatch=True)
        self.assertEqual(mock_api.call_count, 2)
        sleep.assert_called_once_with(1)

        # A retry starts with one second left, receives a bounded subprocess
        # timeout, but a successful result arriving exactly at the deadline is rejected.
        now = [0.0]
        def slow_success(path, **kwargs):
            if path.endswith("/workflows/ci.yml"):
                return {"id": 19}
            if mock_api.call_count == 2:
                now[0] = 57
                raise release_gate.ApiError("run", "gh: Not Found (HTTP 404)")
            self.assertEqual(kwargs["timeout"], 1)
            now[0] = 60
            return RUN
        mock_api = Mock(side_effect=slow_success)
        with patch.object(release_gate, "api", mock_api), \
                patch.object(release_gate.time, "monotonic", side_effect=lambda: now[0]), \
                patch.object(release_gate.time, "sleep", side_effect=lambda delay: now.__setitem__(0, now[0] + delay)):
            with self.assertRaisesRegex(ValueError, "outside the 60s"):
                release_gate.check(REPO, "ci.yml", RUN["id"], "main", SHA,
                                   "workflow_dispatch", wait=True, new_dispatch=True)
        self.assertEqual(mock_api.call_count, 3)
        self.assertEqual(mock_api.call_args_list[2].kwargs, {"timeout": 1})

    def test_only_initial_new_dispatch_404_is_retryable(self):
        for error in (
            release_gate.ApiError("run", "HTTP 403: Resource not accessible"),
            ValueError("invalid JSON"),
        ):
            mock_api = Mock(side_effect=[{"workflow_run_id": RUN["id"]}, {"id": 19}, error])
            with patch.object(release_orchestrate, "api", mock_api), \
                    patch.object(release_gate, "api", mock_api), \
                    patch.object(release_gate.time, "monotonic", return_value=0), \
                    patch.object(release_gate.time, "sleep") as sleep:
                with self.assertRaises(type(error)):
                    release_orchestrate.dispatch("ci.yml", "main", SHA)
            sleep.assert_not_called()

        root = f"repos/{REPO}/actions"
        # Existing-run mode: first run GET is 404 and must fail immediately.
        mock_api = Mock(side_effect=[{"id": 19}, release_gate.ApiError("run", "gh: Not Found (HTTP 404)")])
        with patch.object(release_gate, "api", mock_api), \
                patch.object(release_gate.time, "monotonic", return_value=0), \
                patch.object(release_gate.time, "sleep") as sleep:
            with self.assertRaises(release_gate.ApiError):
                release_gate.check(REPO, "ci.yml", RUN["id"], "main", SHA,
                                   "workflow_dispatch", wait=True)
        self.assertEqual([call.args[0] for call in mock_api.call_args_list],
                         [f"{root}/workflows/ci.yml", f"{root}/runs/{RUN['id']}"])
        sleep.assert_not_called()

        # Dispatched run is first observed queued; a later poll's 404 is not retried.
        queued = dict(RUN, status="queued")
        mock_api = Mock(side_effect=[{"id": 19}, queued,
                                     release_gate.ApiError("run", "gh: Not Found (HTTP 404)")])
        with patch.object(release_gate, "api", mock_api), \
                patch.object(release_gate.time, "monotonic", return_value=0), \
                patch.object(release_gate.time, "sleep") as sleep:
            with self.assertRaises(release_gate.ApiError):
                release_gate.check(REPO, "ci.yml", RUN["id"], "main", SHA,
                                   "workflow_dispatch", wait=True, new_dispatch=True)
        self.assertEqual([call.args[0] for call in mock_api.call_args_list],
                         [f"{root}/workflows/ci.yml", f"{root}/runs/{RUN['id']}", f"{root}/runs/{RUN['id']}"])
        sleep.assert_called_once_with(15)

    def test_wrong_identity_after_initial_404_fails_without_second_dispatch(self):
        wrong = dict(RUN, head_sha="b" * 40)
        mock_api = Mock(side_effect=[{"workflow_run_id": RUN["id"]}, {"id": 19},
                                     release_gate.ApiError("run", "gh: Not Found (HTTP 404)"), wrong])
        with patch.object(release_orchestrate, "api", mock_api), \
                patch.object(release_gate, "api", mock_api), \
                patch.object(release_gate.time, "monotonic", return_value=0), \
                patch.object(release_gate.time, "sleep"):
            with self.assertRaisesRegex(ValueError, "not the expected"):
                release_orchestrate.dispatch("ci.yml", "main", SHA)
        self.assertEqual(mock_api.call_args_list[0].args[0].split("/")[-1], "dispatches")
        self.assertEqual(sum("dispatches" in call.args[0] for call in mock_api.call_args_list), 1)

    def test_cli_dispatch_uses_visibility_retry(self):
        mock_api = Mock(side_effect=[{"workflow_run_id": RUN["id"]}, {"id": 19},
                                     release_gate.ApiError("run", "gh: Not Found (HTTP 404)"),
                                     *self.api_success_responses()[1:]])
        with patch.object(release_gate, "api", mock_api), \
                patch.object(release_gate.time, "monotonic", return_value=0), \
                patch.object(release_gate.time, "sleep") as sleep, \
                patch.object(sys, "argv", ["release_gate.py", "ci.yml", "--branch", "main",
                                            "--sha", SHA, "--dispatch"]), \
                patch.dict(os.environ, {"GITHUB_REPOSITORY": REPO}):
            release_gate.main()
        self.assertEqual(mock_api.call_count, 6)
        self.assertEqual(sum("dispatches" in call.args[0] for call in mock_api.call_args_list), 1)
        self.assertEqual(mock_api.call_args_list[0].args[0].split("/")[-1], "dispatches")
        self.assertEqual(mock_api.call_args_list[2].args[0], mock_api.call_args_list[3].args[0])
        sleep.assert_called_once_with(2)

    def test_cli_rejects_pair_conflicts_and_unverified_formula_branch(self):
        for flag in ("--dispatch", "--wait"):
            with self.subTest(flag=flag), \
                    patch.object(sys, "argv", ["release_gate.py", "--branch", "main", "--sha", SHA,
                                                  "--dispatch-pair", flag]), \
                    patch.dict(os.environ, {"GITHUB_REPOSITORY": REPO}), \
                    self.assertRaises(SystemExit) as caught:
                release_gate.main()
            self.assertEqual(caught.exception.code, 2)

        with patch.object(sys, "argv", ["release_gate.py", "release.yml", "--branch",
                                          "release/homebrew-v1.1.3", "--sha", SHA, "--run-id", "29"]), \
                patch.dict(os.environ, {"GITHUB_REPOSITORY": REPO}), \
                self.assertRaises(SystemExit) as caught:
            release_gate.main()
        self.assertEqual(caught.exception.code, 2)

    def test_api_error_preserves_status_and_diagnostic(self):
        result = type("Result", (), {"returncode": 1, "stderr": "gh: Not Found (HTTP 404)",
                                      "stdout": ""})()
        with patch.object(release_gate.subprocess, "run", return_value=result):
            with self.assertRaises(release_gate.ApiError) as caught:
                release_gate.api("repos/example/actions/runs/12")
        self.assertEqual(caught.exception.status, 404)
        self.assertIn("Not Found (HTTP 404)", str(caught.exception))

    def test_api_error_status_requires_gh_http_suffix_from_stderr(self):
        for stderr, stdout in (("request failed: HTTP 404", ""),
                               ("response body ended with (HTTP 404)", ""),
                               ("gh: connection refused", "HTTP 404"),
                               ("gh: invalid JSON", ""),
                               ("gh: Resource not accessible (HTTP 403)", "")):
            result = type("Result", (), {"returncode": 1, "stderr": stderr, "stdout": stdout})()
            with patch.object(release_gate.subprocess, "run", return_value=result):
                with self.assertRaises(release_gate.ApiError) as caught:
                    release_gate.api("repos/example/actions/runs/12")
            self.assertEqual(caught.exception.status, 403 if "(HTTP 403)" in stderr else None)

        result = type("Result", (), {"returncode": 1, "stderr": "gh: secret-value (HTTP 404)",
                                      "stdout": "secret-value"})()
        with patch.object(release_gate.subprocess, "run", return_value=result), \
                patch.dict(os.environ, {"GH_TOKEN": "secret-value"}):
            with self.assertRaises(release_gate.ApiError) as caught:
                release_gate.api("repos/example/actions/runs/12")
        self.assertEqual(caught.exception.status, 404)
        self.assertNotIn("secret-value", str(caught.exception))
        self.assertIn("[REDACTED] (HTTP 404)", str(caught.exception))

    def test_only_initial_run_get_404_is_retryable_not_jobs_or_final_get(self):
        root = f"repos/{REPO}/actions"
        for failure_path in (f"{root}/runs/{RUN['id']}/attempts/1/jobs?per_page=100",
                             f"{root}/runs/{RUN['id']}"):
            success = self.api_success_responses()
            # workflow, initial 404, visible completed run, then the selected
            # validation endpoint; for final GET the jobs listing succeeds first.
            sequence = [{"id": 19}, release_gate.ApiError("run", "gh: Not Found (HTTP 404)"), RUN]
            if failure_path.endswith("jobs?per_page=100"):
                sequence.append(release_gate.ApiError("jobs", "gh: Not Found (HTTP 404)"))
            else:
                sequence.append(success[2])
                sequence.append(release_gate.ApiError("final", "gh: Not Found (HTTP 404)"))
            mock_api = Mock(side_effect=sequence)
            with patch.object(release_gate, "api", mock_api), \
                    patch.object(release_gate.time, "monotonic", return_value=0), \
                    patch.object(release_gate.time, "sleep") as sleep:
                with self.assertRaises(release_gate.ApiError):
                    release_gate.check(REPO, "ci.yml", RUN["id"], "main", SHA,
                                       "workflow_dispatch", wait=True, new_dispatch=True)
            paths = [call.args[0] for call in mock_api.call_args_list]
            self.assertEqual(paths.count(f"{root}/runs/{RUN['id']}"), 2 if failure_path.endswith("jobs?per_page=100") else 3)
            self.assertEqual(paths.count(f"{root}/runs/{RUN['id']}/attempts/1/jobs?per_page=100"),
                             1 if failure_path.endswith("jobs?per_page=100") else 1)
            sleep.assert_called_once_with(2)

    def test_run_identity(self):
        self.assertTrue(validate_run(RUN, 19, REPO, "main", SHA, "workflow_dispatch"))
        self.assertFalse(validate_run(dict(RUN, status="queued"), 19, REPO, "main", SHA, "workflow_dispatch"))
        for change in (
            {"workflow_id": 20}, {"head_sha": "b" * 40},
            {"head_branch": "other"}, {"event": "push"},
            {"head_repository": {"full_name": "foreign/extstream"}},
            {"run_attempt": 0}, {"id": None},
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                validate_run(dict(RUN, **change), 19, REPO, "main", SHA, "workflow_dispatch")

    def test_required_jobs_must_all_succeed(self):
        validate_jobs("ci.yml", RUN, jobs(CI_JOBS))
        for change in (
            {"conclusion": "skipped"}, {"conclusion": "failure"},
            {"run_attempt": 2}, {"run_id": 30},
            {"head_sha": "b" * 40}, {"status": "queued"},
        ):
            rows = jobs(CI_JOBS)
            rows[0].update(change)
            with self.subTest(change=change), self.assertRaises(ValueError):
                validate_jobs("ci.yml", RUN, rows)
        rows = jobs(CI_JOBS)
        for invalid in (rows[:-1], rows + rows[:1]):
            with self.assertRaises(ValueError):
                validate_jobs("ci.yml", RUN, invalid)
        with self.assertRaises(ValueError):
            validate_jobs("ci.yml", dict(RUN, conclusion="failure"), rows)

    def test_native_preparation_and_publication_are_distinct(self):
        rows = jobs(NATIVE_JOBS)
        validate_jobs("release.yml", RUN, rows)
        with self.assertRaises(ValueError):
            validate_jobs("release.yml", RUN, rows, publication=True)
        validate_jobs("release.yml", RUN, jobs(NATIVE_JOBS | {"publish", "homebrew"}), publication=True)

    def test_published_formula_requires_real_step_on_both_architectures(self):
        rows = jobs(NATIVE_JOBS)
        validate_jobs("release.yml", RUN, rows, published_formula=True)
        for row in rows:
            if row["name"] == "Install and upgrade (aarch64)":
                row["steps"][0]["conclusion"] = "skipped"
        with self.assertRaises(ValueError):
            validate_jobs("release.yml", RUN, rows, published_formula=True)

    def test_recovery_requires_all_native_jobs_and_successful_publish(self):
        run = dict(RUN, conclusion="failure")
        rows = jobs(NATIVE_JOBS | {"publish", "homebrew"})
        next(job for job in rows if job["name"] == "homebrew")["conclusion"] = "failure"
        validate_jobs("release.yml", run, rows, publication=True, recovery=True)
        with self.assertRaises(ValueError):
            validate_jobs("release.yml", run, rows, publication=True)
        for name in NATIVE_JOBS | {"publish"}:
            invalid = [dict(job, conclusion="skipped") if job["name"] == name else job for job in rows]
            with self.subTest(name=name), self.assertRaises(ValueError):
                validate_jobs("release.yml", run, invalid, publication=True, recovery=True)
        with self.assertRaises(ValueError):
            validate_jobs("ci.yml", RUN, jobs(CI_JOBS), recovery=True)
