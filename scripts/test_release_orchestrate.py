import os
import unittest
from unittest.mock import Mock, patch

import release_orchestrate as release

SOURCE = "a" * 40
HEAD = "b" * 40
MERGED = "c" * 40
FORMULA_HEAD = "d" * 40
FINAL = "e" * 40
PLAN = {"source": SOURCE, "previous_version": "1.1.0", "version": "1.1.1",
        "previous_commit": "f" * 40}
VERSION_BRANCH = "release/version-v1.1.1"
FORMULA_BRANCH = "release/homebrew-v1.1.1"


class OrchestrateTest(unittest.TestCase):
    def test_pr_identity(self):
        pr = {"number": 3, "state": "open", "draft": False,
              "head": {"ref": VERSION_BRANCH, "sha": HEAD, "repo": {"full_name": release.REPO}},
              "base": {"ref": "main", "sha": SOURCE, "repo": {"full_name": release.REPO}}}
        self.assertEqual(release.validate_pr(pr, VERSION_BRANCH, SOURCE, HEAD), 3)
        for change in (
            {"draft": True}, {"state": "closed"},
            {"head": dict(pr["head"], sha=FINAL)},
            {"base": dict(pr["base"], sha=FINAL)},
            {"head": dict(pr["head"], repo={"full_name": "other/extstream"})},
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                release.validate_pr(dict(pr, **change), VERSION_BRANCH, SOURCE, HEAD)

    def run_with_mocks(self, fail_dispatch=None, fail_merge=False):
        events = []

        def dispatch(workflow, branch, sha, inputs=None, **kwargs):
            events.append((workflow, branch, sha, inputs, kwargs))
            if fail_dispatch == (workflow, branch):
                raise ValueError("gate failed")
            return 101

        def merge(branch, base, head, verify):
            events.append(("merge", branch, base, head))
            if fail_merge:
                raise ValueError("protection denied merge")
            return MERGED if branch == VERSION_BRANCH else FINAL

        mocks = dict(
            git=Mock(return_value=(SOURCE + "\n").encode()),
            fresh_plan=Mock(return_value=PLAN),
            require_main=Mock(),
            check=Mock(),
            prepare_version=Mock(return_value=(VERSION_BRANCH, HEAD)),
            dispatch=Mock(side_effect=dispatch),
            dispatch_pair=Mock(side_effect=lambda branch, sha, published_formula=False: (
                events.append(("ci.yml", branch, sha, {}, {})),
                events.append(("release.yml", branch, sha, {"publish": False},
                               {"published_formula": True} if published_formula else {})),
                (_ for _ in ()).throw(ValueError("gate failed"))
                if fail_dispatch and fail_dispatch[1] == branch else {"ci.yml": 101, "release.yml": 102}
            )),
            merge_checked=Mock(side_effect=merge),
            published_formula=Mock(return_value={release.FORMULA: "formula"}),
            fetch_branch=Mock(return_value=FORMULA_HEAD),
            verify_tree=Mock(),
        )
        with patch.multiple(release, **mocks), patch.dict(os.environ, {
            "GITHUB_REPOSITORY": release.REPO, "GITHUB_REF": "refs/heads/main",
        }):
            if fail_dispatch or fail_merge:
                with self.assertRaises(ValueError):
                    release.orchestrate(SOURCE, "patch", 99, "push")
            else:
                release.orchestrate(SOURCE, "patch", 99, "push")
        return events

    def test_independent_pair_succeeds_before_mutation_and_publication(self):
        events = self.run_with_mocks()
        self.assertEqual([(e[0], e[1]) for e in events], [
            ("ci.yml", VERSION_BRANCH), ("release.yml", VERSION_BRANCH),
            ("merge", VERSION_BRANCH), ("ci.yml", "main"),
            ("release.yml", "main"), ("ci.yml", FORMULA_BRANCH),
            ("release.yml", FORMULA_BRANCH), ("merge", FORMULA_BRANCH),
            ("ci.yml", "main"),
        ])
        self.assertEqual(events[4][3], {
            "publish": True, "version": "1.1.1", "commit": MERGED, "ci_run": "101",
            "previous_tag": "v1.1.0", "previous_commit": "f" * 40,
        })
        self.assertEqual(events[4][4], {"publication": True})
        self.assertEqual(events[6][4], {"published_formula": True})

    def test_failed_gate_or_denied_merge_stops_before_publication(self):
        for workflow in ("ci.yml", "release.yml"):
            events = self.run_with_mocks(fail_dispatch=(workflow, VERSION_BRANCH))
            self.assertFalse(any(e[0] == "merge" for e in events))
        events = self.run_with_mocks(fail_merge=True)
        self.assertEqual(events[-1][0:2], ("merge", VERSION_BRANCH))
        self.assertFalse(any(e[0:2] == ("release.yml", "main") for e in events))

    def test_formula_failure_stops_before_formula_merge(self):
        events = self.run_with_mocks(fail_dispatch=("release.yml", FORMULA_BRANCH))
        self.assertEqual(events[-1][0:2], ("release.yml", FORMULA_BRANCH))
        self.assertFalse(any(e[0:2] == ("merge", FORMULA_BRANCH) for e in events))
