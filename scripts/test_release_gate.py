import unittest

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
