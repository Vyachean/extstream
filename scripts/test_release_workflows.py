"""Regression checks for avoiding redundant bot-owned formula PR runs."""
from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parent.parent


def workflow_section(path, start, end):
    text = (ROOT / path).read_text(encoding="utf-8")
    match = re.search(rf"(?ms)^  {re.escape(start)}:\n(.*?)(?=^  {re.escape(end)}:|^permissions:)", text)
    if not match:
        raise AssertionError(f"Could not find {start} trigger section in {path}")
    return match.group(1)


class WorkflowTriggerTest(unittest.TestCase):
    def test_ci_ignores_formula_only_pull_requests(self):
        pull_request = workflow_section(".github/workflows/ci.yml", "pull_request", "workflow_dispatch")
        self.assertRegex(pull_request, r"(?ms)^    paths-ignore:\n      - ['\"]Formula/\*\*['\"]\s*$")

    def test_release_preparation_does_not_trigger_for_formula_only_pr(self):
        pull_request = workflow_section(".github/workflows/release.yml", "pull_request", "workflow_dispatch")
        self.assertNotRegex(pull_request, r"(?m)^      - ['\"]Formula/\*\*['\"]\s*$")

    def test_exact_head_dispatch_validation_remains_present(self):
        source = (ROOT / "scripts/release_orchestrate.py").read_text(encoding="utf-8")
        self.assertIn('"ci.yml", branch, sha', source)
        self.assertIn('"release.yml", branch, sha', source)
        self.assertIn('published_formula=True', source)
        gate = (ROOT / "scripts/release_gate.py").read_text(encoding="utf-8")
        self.assertIn('"workflow_dispatch", wait=True, new_dispatch=True', gate)


if __name__ == "__main__":
    unittest.main()
