import hashlib
import unittest

from release import ARCHES, asset_name, formula
from release_plan import next_version, plan_release, project_version

SOURCE = "a" * 40
PREVIOUS = "b" * 40
MANIFEST = '[package]\nname = "extstream"\nversion = "1.1.0"\n'
LOCK = 'version = 4\n[[package]]\nname = "extstream"\nversion = "1.1.0"\n'
HASHES = dict(zip(ARCHES, ("c" * 64, "d" * 64)))
TAP = formula("1.1.0", HASHES)
TAGS = f"{PREVIOUS}\trefs/tags/v1.1.0\n"


def published():
    hashes = {asset_name("1.1.0", arch): value for arch, value in HASHES.items()}
    sums = "".join(f"{HASHES[arch]}  {asset_name('1.1.0', arch)}\n" for arch in ARCHES)
    hashes["SHA256SUMS"] = hashlib.sha256(sums.encode("ascii")).hexdigest()
    hashes["extstream.rb"] = hashlib.sha256(TAP.encode()).hexdigest()
    return {
        "tag_name": "v1.1.0", "draft": False, "prerelease": False,
        "assets": [
            {"name": name, "state": "uploaded", "size": 1, "digest": f"sha256:{value}"}
            for name, value in hashes.items()
        ],
    }


def plan(**changes):
    args = dict(manifest=MANIFEST, lock=LOCK, tap=TAP, tags=TAGS,
                releases=[published()], source=SOURCE, main=SOURCE, bump="patch")
    args.update(changes)
    return plan_release(**args)


class ReleasePlanTest(unittest.TestCase):
    def test_semver_selection(self):
        for bump, version in (("patch", "1.1.1"), ("minor", "1.2.0"), ("major", "2.0.0")):
            with self.subTest(bump=bump):
                self.assertEqual(plan(bump=bump), {
                    "source": SOURCE, "previous_version": "1.1.0",
                    "previous_commit": PREVIOUS, "version": version,
                })
        self.assertEqual(next_version("1.9.99", "minor"), "1.10.0")
        for invalid in ("1.1", "1.01.0", "1.1.0-rc1"):
            with self.assertRaises(ValueError):
                next_version(invalid, "patch")
        with self.assertRaises(ValueError):
            next_version("1.1.0", "invalid")

    def test_stale_revision_and_mismatched_versions(self):
        for change in (
            {"main": PREVIOUS}, {"source": "invalid", "main": "invalid"},
            {"lock": LOCK.replace("1.1.0", "1.1.1")},
            {"manifest": MANIFEST.replace("1.1.0", "1.1.1")},
            {"lock": LOCK + "[[package]]" + LOCK.split("[[package]]")[1]},
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                plan(**change)
        self.assertEqual(project_version(MANIFEST, LOCK), "1.1.0")

    def test_refuses_orphan_tag_draft_duplicate_or_newer_release(self):
        newer = dict(published(), tag_name="v1.1.1")
        extra = f"{SOURCE}\trefs/tags/v1.1.1\n"
        for change in (
            {"tags": ""},
            {"tags": TAGS + extra},
            {"releases": [published(), newer]},
            {"tags": TAGS + extra, "releases": [published(), newer]},
            {"tags": TAGS + TAGS},
            {"releases": [published(), published()]},
            {"releases": [dict(published(), draft=True)]},
            {"releases": [dict(published(), prerelease=True)]},
            {"releases": [dict(published(), assets=published()["assets"][:-1])]},
            {"tags": "not a remote listing"},
        ):
            with self.subTest(change=change), self.assertRaises(ValueError):
                plan(**change)

    def test_refuses_incomplete_or_altered_formula(self):
        release = published()
        release["assets"][-1]["digest"] = "sha256:" + "0" * 64
        wrong_sums = published()
        next(asset for asset in wrong_sums["assets"] if asset["name"] == "SHA256SUMS")["digest"] = "sha256:" + "0" * 64
        for change in ({"tap": TAP + "# modified\n"}, {"releases": [release]}, {"releases": [wrong_sums]}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                plan(**change)

    def test_accepts_historical_preview_and_numeric_order(self):
        old = {"tag_name": "v0.1.0", "draft": False, "prerelease": True, "assets": []}
        result = plan(tags=TAGS + f"{SOURCE}\trefs/tags/v0.1.0\n", releases=[old, published()])
        self.assertEqual(result["version"], "1.1.1")
