"""Exercise recovery without GitHub writes or production release fixtures."""
import unittest
from unittest.mock import ANY, Mock, patch

import release_orchestrate as release
from test_release_orchestrate import (
    SOURCE, MERGED, HEAD, FINAL, FORMULA_HEAD, VERSION_BRANCH, FORMULA_BRANCH,
)
from test_release_plan import MANIFEST, LOCK, TAP, TAGS, published, plan


class RecoveryPlanTest(unittest.TestCase):
    def test_original_version_is_never_incremented_twice(self):
        candidate = dict(published(), tag_name="v1.1.1")
        candidate["assets"] = [
            dict(asset, name=asset["name"].replace("1.1.0", "1.1.1"))
            for asset in candidate["assets"]
        ]
        tags = TAGS + f"{MERGED}\trefs/tags/v1.1.1\n"
        approved = plan()
        trees = {"Cargo.toml": MANIFEST, "Cargo.lock": LOCK, release.FORMULA: TAP}
        with patch.object(release, "tree_text", side_effect=lambda sha, path: trees[path]), \
             patch.object(release, "git"), patch.object(release, "remote_release_state") as snapshot:
            snapshot.return_value = TAGS, [published()]
            self.assertEqual(release.recovery_plan(SOURCE, "patch", approved), (approved, None))
            snapshot.return_value = tags, [published(), candidate]
            self.assertEqual(release.recovery_plan(SOURCE, "patch", approved), (approved, MERGED))
            for invalid in (
                (tags, [published()]),
                (TAGS, [published(), candidate]),
                (tags, [published(), dict(candidate, draft=True)]),
                (tags, [published(), dict(candidate, prerelease=True)]),
                (tags, [published(), dict(candidate, assets=candidate["assets"][:-1])]),
                (tags, [published(), candidate, candidate]),
                (tags + f"{FINAL}\trefs/tags/v1.2.0\n", [published(), candidate]),
            ):
                snapshot.return_value = invalid
                with self.subTest(snapshot=invalid), self.assertRaises(ValueError):
                    release.recovery_plan(SOURCE, "patch", approved)
            snapshot.return_value = tags, [published(), candidate]
            with self.assertRaises(ValueError):
                release.recovery_plan(SOURCE, "patch", dict(approved, version="1.1.2"))


class ResumeTest(unittest.TestCase):
    def run_resume(self, published_sha, version_merged=True, formula_merged=False,
                   stale=False, active=False, denied=False):
        approved = plan()
        version_pr = {"merged_at": "earlier"} if version_merged else None
        formula_pr = {"merged_at": "earlier"} if formula_merged else None
        expected = {release.FORMULA: "verified formula"}
        mocks = dict(
            check=Mock(), fetch_branch=Mock(), recovery_plan=Mock(return_value=(approved, published_sha)),
            get_pr=Mock(side_effect=lambda branch: version_pr if branch == VERSION_BRANCH else formula_pr),
            merged_revision=Mock(side_effect=lambda pr, branch, base, verify: MERGED if branch == VERSION_BRANCH else FINAL),
            require_prior_pr_checks=Mock(),
            recover_open_pr=Mock(side_effect=lambda branch, *args: HEAD if branch == VERSION_BRANCH else FORMULA_HEAD),
            dispatch=Mock(return_value=101),
            dispatch_pair=Mock(return_value={"ci.yml": 101, "release.yml": 102}),
            merge_checked=Mock(side_effect=ValueError("permission denied") if denied else
                               lambda branch, *args: MERGED if branch == VERSION_BRANCH else FINAL),
            require_main=Mock(side_effect=ValueError("stale main") if stale else None),
            completed_runs=Mock(side_effect=ValueError("active native run") if active else None),
            publish_candidate=Mock(), require_prior_publication=Mock(),
            published_formula=Mock(return_value=expected),
        )
        with patch.multiple(release, **mocks):
            if stale or active or denied or (published_sha not in (None, MERGED)) or (published_sha and not version_merged):
                with self.assertRaises(ValueError):
                    release.resume(SOURCE, "patch", approved, 99, "push")
            else:
                release.resume(SOURCE, "patch", approved, 99, "push")
        return mocks

    def test_resume_before_and_after_version_merge(self):
        for merged in (False, True):
            with self.subTest(merged=merged):
                mocks = self.run_resume(None, version_merged=merged)
                mocks["publish_candidate"].assert_called_once_with(MERGED, plan())
                mocks["require_prior_publication"].assert_not_called()
                mocks["recover_open_pr"].assert_any_call(FORMULA_BRANCH, MERGED, ANY, ANY)
                expected_pairs = ([(VERSION_BRANCH, HEAD), (FORMULA_BRANCH, FORMULA_HEAD)]
                                  if not merged else [(FORMULA_BRANCH, FORMULA_HEAD)])
                self.assertEqual([call.args for call in mocks["dispatch_pair"].call_args_list], expected_pairs)
                self.assertEqual(mocks["dispatch"].call_args.args, ("ci.yml", "main", FINAL))

    def test_published_release_is_not_published_again(self):
        for merged in (False, True):
            with self.subTest(formula_merged=merged):
                mocks = self.run_resume(MERGED, formula_merged=merged)
                mocks["publish_candidate"].assert_not_called()
                mocks["require_prior_publication"].assert_called_once_with(MERGED)
                if merged:
                    mocks["recover_open_pr"].assert_not_called()
                    mocks["merge_checked"].assert_not_called()
                if merged:
                    mocks["dispatch_pair"].assert_not_called()
                else:
                    mocks["dispatch_pair"].assert_called_once_with(
                        FORMULA_BRANCH, FORMULA_HEAD, published_formula=True)
                self.assertEqual(mocks["dispatch"].call_args.args, ("ci.yml", "main", FINAL))

    def test_stop_on_foreign_tag_missing_merge_stale_main_active_run_or_denied_merge(self):
        for kwargs in (
            {"published_sha": FINAL},
            {"published_sha": MERGED, "version_merged": False},
            {"published_sha": None, "stale": True},
            {"published_sha": None, "active": True},
            {"published_sha": None, "version_merged": False, "denied": True},
        ):
            with self.subTest(kwargs=kwargs):
                mocks = self.run_resume(**kwargs)
                mocks["publish_candidate"].assert_not_called()
                mocks["published_formula"].assert_not_called()


class RecoveryIdentityTest(unittest.TestCase):
    def pr(self, **changes):
        return dict({
            "number": 17, "state": "open", "draft": False,
            "head": {"ref": VERSION_BRANCH, "sha": HEAD, "repo": {"full_name": release.REPO}},
            "base": {"ref": "main", "sha": SOURCE, "repo": {"full_name": release.REPO}},
        }, **changes)

    def test_existing_branch_is_reused_without_writing(self):
        create, verify = Mock(), Mock()
        with patch.multiple(release, require_main=Mock(),
                            get_pr=Mock(return_value=self.pr()),
                            git=Mock(return_value=b"existing branch"),
                            fetch_branch=Mock(return_value=HEAD),
                            gh=Mock()):
            self.assertEqual(release.recover_open_pr(VERSION_BRANCH, SOURCE, verify, create), HEAD)
            release.gh.assert_not_called()
        create.assert_not_called()
        verify.assert_called_once_with(SOURCE, HEAD)

    def test_modified_or_closed_branch_is_not_recreated(self):
        for pr, verify in (
            (self.pr(), Mock(side_effect=ValueError("unexpected tree"))),
            (self.pr(state="closed"), Mock()),
        ):
            create = Mock()
            with patch.multiple(release, require_main=Mock(), get_pr=Mock(return_value=pr),
                                git=Mock(return_value=b"existing branch"),
                                fetch_branch=Mock(return_value=HEAD), gh=Mock()):
                with self.assertRaises(ValueError):
                    release.recover_open_pr(VERSION_BRANCH, SOURCE, verify, create)
                release.gh.assert_not_called()
            create.assert_not_called()

    def history_git(self, *args):
        if args[0] == "fetch":
            return b""
        if args == ("rev-parse", "FETCH_HEAD"):
            return (HEAD + "\n").encode()
        if args[:2] == ("merge-base", "--is-ancestor"):
            return b""
        if args[:3] == ("rev-list", "--first-parent", "--reverse"):
            return (MERGED + "\n").encode()
        raise AssertionError(args)

    def test_merged_pr_checks_exact_head_and_squash_tree(self):
        for recorded in (MERGED, None):
            pr = self.pr(state="closed", merged_at="earlier")
            if recorded is not None:
                pr["merge_commit_sha"] = recorded
            verify = Mock()
            with patch.multiple(release, git=Mock(side_effect=self.history_git),
                                fetch_branch=Mock(return_value=MERGED)):
                self.assertEqual(release.merged_revision(pr, VERSION_BRANCH, SOURCE, verify), MERGED)
            self.assertEqual([call.args for call in verify.call_args_list],
                             [(SOURCE, HEAD), (SOURCE, MERGED)])

    def test_merged_pr_refuses_wrong_recorded_sha_and_unexpected_history(self):
        pr = self.pr(state="closed", merged_at="earlier", merge_commit_sha=FINAL)
        with patch.multiple(release, git=Mock(side_effect=self.history_git),
                            fetch_branch=Mock(return_value=MERGED)):
            with self.assertRaisesRegex(ValueError, "Recorded squash merge"):
                release.merged_revision(pr, VERSION_BRANCH, SOURCE, Mock())
        pr.pop("merge_commit_sha")
        for chain in ("", f"{MERGED}\n{FINAL}\n{SOURCE}\n"):
            def history(*args):
                if args[0] == "rev-list":
                    return chain.encode()
                return self.history_git(*args)
            with patch.multiple(release, git=Mock(side_effect=history),
                                fetch_branch=Mock(return_value=FINAL)):
                with self.assertRaisesRegex(ValueError, "Unexpected main history"):
                    release.merged_revision(pr, VERSION_BRANCH, SOURCE, Mock())
        with patch.multiple(release, git=Mock(return_value=(FINAL + "\n").encode()),
                            fetch_branch=Mock(return_value=FINAL)):
            with self.assertRaisesRegex(ValueError, "head changed"):
                release.merged_revision(pr, VERSION_BRANCH, SOURCE, Mock())

    def test_recovery_allows_only_one_later_formula_merge(self):
        pr = self.pr(state="closed", merged_at="earlier")
        def history(*args):
            if args[0] == "rev-list":
                return f"{MERGED}\n{FINAL}\n".encode()
            return self.history_git(*args)
        with patch.multiple(release, git=Mock(side_effect=history),
                            fetch_branch=Mock(return_value=FINAL)):
            verify = Mock()
            self.assertEqual(release.merged_revision(pr, VERSION_BRANCH, SOURCE, verify), MERGED)
            verify.assert_called_with(SOURCE, MERGED)
            formula_pr = dict(pr, head=dict(pr["head"], ref=FORMULA_BRANCH))
            with self.assertRaisesRegex(ValueError, "Unexpected main history"):
                release.merged_revision(formula_pr, FORMULA_BRANCH, SOURCE, Mock())

    def test_normal_merge_without_api_merge_sha(self):
        pr = self.pr()
        merged = dict(pr, state="closed", merged=True, merged_at="earlier")
        verify = Mock()
        with patch.multiple(release, git=Mock(side_effect=self.history_git),
                            fetch_branch=Mock(side_effect=lambda branch: MERGED if branch == "main" else HEAD),
                            require_main=Mock(), get_pr=Mock(return_value=pr),
                            gh=Mock(), api=Mock(return_value=merged)):
            self.assertEqual(release.merge_checked(VERSION_BRANCH, SOURCE, HEAD, verify), MERGED)
            release.gh.assert_called_once_with("pr", "merge", "17", "--repo", release.REPO,
                                               "--squash", "--match-head-commit", HEAD)
            release.require_main.assert_called_with(MERGED)
        verify.assert_called_with(SOURCE, MERGED)

    def test_normal_merge_refuses_unconfirmed_or_wrong_pr(self):
        pr = self.pr()
        for changed in ({"merged": False}, {"number": 19}, {"head": dict(pr["head"], sha=FINAL)}):
            merged = dict(pr, state="closed", merged=True, merged_at="earlier")
            merged.update(changed)
            with patch.multiple(release, fetch_branch=Mock(return_value=HEAD),
                                require_main=Mock(), get_pr=Mock(return_value=pr),
                                gh=Mock(), api=Mock(return_value=merged)):
                with self.assertRaises(ValueError):
                    release.merge_checked(VERSION_BRANCH, SOURCE, HEAD, Mock())
