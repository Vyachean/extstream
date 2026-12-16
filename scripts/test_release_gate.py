import unittest
from unittest.mock import Mock, patch
import os
import sys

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
        sequence = [{"id": 19}, release_gate.ApiError("run", "HTTP 404: Not Found"),
                    *self.api_success_responses()[1:]]
        result, mocked_api, sleep = self.dispatched(sequence)
        self.assertEqual(result, RUN["id"])
        self.assertEqual(mocked_api.call_count, 6)  # one dispatch and five read requests
        self.assertEqual(sleep.call_count, 1)
        self.assertEqual(sleep.call_args.args[0], 2)
        self.assertEqual(mocked_api.call_args_list[0].args[1], {"ref": "main", "inputs": {}})

    def test_initial_404_expires_at_bounded_visibility_deadline(self):
        errors = [release_gate.ApiError("run", "HTTP 404: Not Found") for _ in range(40)]
        times = [0, 0] + [float(i) for i in range(2, 62, 2)]
        mock_api = Mock(side_effect=[{"workflow_run_id": RUN["id"]}, {"id": 19}, *errors])
        with patch.object(release_orchestrate, "api", mock_api), \
                patch.object(release_gate, "api", mock_api), \
                patch.object(release_gate.time, "monotonic", side_effect=times), \
                patch.object(release_gate.time, "sleep") as sleep:
            with self.assertRaisesRegex(ValueError, "remained unavailable.*HTTP 404"):
                release_orchestrate.dispatch("ci.yml", "main", SHA)
        self.assertEqual(mock_api.call_count, 33)  # dispatch, workflow, and 31 run GETs
        self.assertLessEqual(sum(call.args[0] for call in sleep.call_args_list), 60)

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

        for existing in (True, False):
            first = self.api_success_responses()[1]
            sequence = [{"id": 19}, first,
                        release_gate.ApiError("run", "HTTP 404: Not Found")]
            mock_api = Mock(side_effect=sequence)
            with patch.object(release_gate, "api", mock_api), \
                    patch.object(release_gate.time, "monotonic", return_value=0), \
                    patch.object(release_gate.time, "sleep") as sleep:
                if existing:
                    with self.assertRaises(release_gate.ApiError):
                        release_gate.check(REPO, "ci.yml", RUN["id"], "main", SHA,
                                           "workflow_dispatch", wait=True)
                else:
                    with self.assertRaises(release_gate.ApiError):
                        release_gate.check(REPO, "ci.yml", RUN["id"], "main", SHA,
                                           "workflow_dispatch", wait=True, new_dispatch=True)
            sleep.assert_not_called()

    def test_wrong_identity_after_initial_404_fails_without_second_dispatch(self):
        wrong = dict(RUN, head_sha="b" * 40)
        mock_api = Mock(side_effect=[{"workflow_run_id": RUN["id"]}, {"id": 19},
                                     release_gate.ApiError("run", "HTTP 404: Not Found"), wrong])
        with patch.object(release_orchestrate, "api", mock_api), \
                patch.object(release_gate, "api", mock_api), \
                patch.object(release_gate.time, "monotonic", return_value=0), \
                patch.object(release_gate.time, "sleep"):
            with self.assertRaisesRegex(ValueError, "not the expected"):
                release_orchestrate.dispatch("ci.yml", "main", SHA)
        self.assertEqual(mock_api.call_args_list[0].args[0].split("/")[-1], "dispatches")
        self.assertEqual(sum("dispatches" in call.args[0] for call in mock_api.call_args_list), 1)

    def test_cli_dispatch_uses_visibility_retry(self):
        mock_api = Mock(side_effect=[{"workflow_run_id": RUN["id"]}, *self.api_success_responses()])
        with patch.object(release_gate, "api", mock_api), \
                patch.object(release_gate.time, "monotonic", return_value=0), \
                patch.object(release_gate.time, "sleep") as sleep, \
                patch.object(sys, "argv", ["release_gate.py", "ci.yml", "--branch", "main",
                                            "--sha", SHA, "--dispatch"]), \
                patch.dict(os.environ, {"GITHUB_REPOSITORY": REPO}):
            release_gate.main()
        self.assertEqual(mock_api.call_count, 5)
        self.assertEqual(sum("dispatches" in call.args[0] for call in mock_api.call_args_list), 1)
        sleep.assert_not_called()

    def test_api_error_preserves_status_and_diagnostic(self):
        result = type("Result", (), {"returncode": 1, "stderr": "gh: HTTP 404: Not Found",
                                      "stdout": ""})()
        with patch.object(release_gate.subprocess, "run", return_value=result):
            with self.assertRaises(release_gate.ApiError) as caught:
                release_gate.api("repos/example/actions/runs/12")
        self.assertEqual(caught.exception.status, 404)
        self.assertIn("HTTP 404: Not Found", str(caught.exception))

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
