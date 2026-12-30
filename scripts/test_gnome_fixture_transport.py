import pathlib
import re
import shutil
import subprocess
import tempfile
import unittest


ROOT = pathlib.Path(__file__).resolve().parents[1]
LINK_ARTIFACTS = {
    f"standalone-link-{variant}.{suffix}"
    for variant in ("compact", "narrow", "dark")
    for suffix in ("png", "json")
}


class GnomeFixtureTransportTests(unittest.TestCase):
    def test_link_visual_artifacts_have_end_to_end_allowlists(self):
        registered = (ROOT / "scripts/test-gnome-registered.sh").read_text()
        tty = (ROOT / "scripts/test-gnome-tty.sh").read_text()
        guest = (ROOT / "scripts/test-fedora-guest.sh").read_text()
        host = (ROOT / "scripts/test-fedora-gnome.sh").read_text()
        for label, source in (("producer", registered), ("tty staging", tty),
                              ("guest sender", guest), ("host decoder", host)):
            with self.subTest(stage=label):
                self.assertTrue(LINK_ARTIFACTS <= {name for name in LINK_ARTIFACTS if name in source},
                                f"missing link visual artifact in {label}")
        self.assertIn("required <= found.keys()", host)
        self.assertIn("name not in allowed", host)
        self.assertIn("set(names) != set(found)", host)
        required_line = re.search(r"^required = \{([^\n]+)\}$", host, re.MULTILINE)
        self.assertIsNotNone(required_line, "host decoder required-artifact set was not found")
        required_names = set(re.findall(r'"([^"]+)"', required_line.group(1)))
        self.assertTrue(LINK_ARTIFACTS <= required_names,
                        "host decoder does not require all standalone link evidence")

    def test_guest_gjs_smoke_test_runs_from_staged_relative_paths(self):
        guest = (ROOT / "scripts/test-fedora-guest.sh").read_text()
        self.assertIn('"$seed/gnome-companion-source-scenario.js" "$RUNNER_TEMP/scripts/"', guest)
        self.assertIn('gjs -m "$RUNNER_TEMP/scripts/test-install-link.js"', guest)
        gjs = shutil.which("gjs")
        if gjs is None:
            self.skipTest("gjs is unavailable; staged import contract was checked statically")

        with tempfile.TemporaryDirectory(prefix="extstream-gnome-stage-") as temporary:
            stage = pathlib.Path(temporary)
            scripts, companion, prototype_install = (
                stage / "scripts", stage / "companion", stage / "prototype/install"
            )
            scripts.mkdir()
            companion.mkdir()
            prototype_install.mkdir(parents=True)
            for source, target in (
                ("scripts/test-install-link.js", scripts / "test-install-link.js"),
                ("scripts/gnome-companion-source-scenario.js",
                 scripts / "gnome-companion-source-scenario.js"),
                ("companion/install-link.js", companion / "install-link.js"),
                ("companion/client.js", companion / "client.js"),
                ("prototype/install/bridge.js", prototype_install / "bridge.js"),
            ):
                shutil.copyfile(ROOT / source, target)
            completed = subprocess.run(
                [gjs, "-m", str(scripts / "test-install-link.js")],
                cwd=stage, check=False, capture_output=True, text=True,
            )
            self.assertEqual(completed.returncode, 0, completed.stdout + completed.stderr)
            self.assertIn("install-link URI and desktop-entry checks passed", completed.stdout)


if __name__ == "__main__":
    unittest.main()
