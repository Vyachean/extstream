import base64
import hashlib
import importlib.util
import json
import pathlib
import shutil
import struct
import subprocess
import tempfile
import unittest
import zlib


ROOT = pathlib.Path(__file__).resolve().parents[1]
LINK_ARTIFACTS = {
    f"standalone-link-{variant}.{suffix}"
    for variant in ("compact", "narrow", "dark")
    for suffix in ("png", "json")
}


class GnomeFixtureTransportTests(unittest.TestCase):
    def test_link_capture_export_is_root_orchestrated_and_path_bounded(self):
        registered = (ROOT / "scripts/test-gnome-registered.sh").read_text()
        tty = (ROOT / "scripts/test-gnome-tty.sh").read_text()
        fedora = (ROOT / "scripts/test-fedora-gnome.sh").read_text()
        helper_path = ROOT / "scripts/export-gnome-link-captures.py"
        helper_spec = importlib.util.spec_from_file_location("link_capture_export", helper_path)
        helper = importlib.util.module_from_spec(helper_spec)
        helper_spec.loader.exec_module(helper)
        self.assertNotIn("gnome-visual-export", registered)
        self.assertIn("/home/extstream-ci/extstream-link-captures", tty)
        self.assertIn("export-gnome-link-captures.py", tty)
        self.assertIn("scripts/export-gnome-link-captures.py", fedora)

        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            source, destination = root / "user-captures", root / "root-export"
            source.mkdir(mode=0o700)
            payload = GnomeVisualDecoderTests.png()
            for name in helper.NAMES:
                (source / (name + ".png")).write_bytes(payload)
                (source / (name + ".json")).write_text(json.dumps({
                    "width": 2, "height": 3,
                    "sha256": hashlib.sha256(payload).hexdigest(),
                }))
            (source / "unlisted.png").write_bytes(payload)
            (source / "standalone-link-compact.json").unlink()
            (source / "standalone-link-compact.json").symlink_to("unlisted.png")
            helper.export(source, destination)
            self.assertEqual(destination.stat().st_mode & 0o777, 0o700)
            self.assertFalse((destination / "unlisted.png").exists())
            self.assertFalse((destination / "standalone-link-compact.json").exists())
            for name in helper.NAMES[1:]:
                image = destination / (name + ".png")
                record = json.loads((destination / (name + ".json")).read_text())
                self.assertEqual(hashlib.sha256(image.read_bytes()).hexdigest(), record["sha256"])
                self.assertEqual((image.stat().st_mode & 0o777), 0o600)

    def test_link_visual_artifacts_have_end_to_end_allowlists(self):
        registered = (ROOT / "scripts/test-gnome-registered.sh").read_text()
        tty = (ROOT / "scripts/test-gnome-tty.sh").read_text()
        guest = (ROOT / "scripts/test-fedora-guest.sh").read_text()
        exporter = (ROOT / "scripts/export-gnome-link-captures.py").read_text()
        host = (ROOT / "scripts/test-fedora-gnome.sh").read_text()
        decoder_source = (ROOT / "scripts/decode-gnome-visual-stream.py").read_text()
        for label, source in (("producer", registered), ("guest sender", guest),
                              ("host decoder", decoder_source)):
            with self.subTest(stage=label):
                self.assertTrue(LINK_ARTIFACTS <= {name for name in LINK_ARTIFACTS if name in source},
                                f"missing link visual artifact in {label}")
        self.assertIn("export-gnome-link-captures.py", tty)
        self.assertIn('NAMES = ("standalone-link-compact", "standalone-link-narrow", "standalone-link-dark")', exporter)
        self.assertIn("scripts/decode-gnome-visual-stream.py", host)
        self.assertIn("REQUIRED = {", decoder_source)
        self.assertIn("ALLOWED = REQUIRED |", decoder_source)
        self.assertIn("REQUIRED <= found.keys()", decoder_source)
        self.assertIn("name not in ALLOWED", decoder_source)
        self.assertIn("set(names) != set(found)", decoder_source)
        decoder_path = ROOT / "scripts/decode-gnome-visual-stream.py"
        spec = importlib.util.spec_from_file_location("transport_visual_decoder", decoder_path)
        decoder = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(decoder)
        required_names = decoder.REQUIRED
        self.assertTrue(LINK_ARTIFACTS <= required_names,
                        "host decoder does not require all standalone link evidence")

    def test_guest_gjs_smoke_test_runs_from_staged_relative_paths(self):
        guest = (ROOT / "scripts/test-fedora-guest.sh").read_text()
        app = (ROOT / "companion/install-link-app.js").read_text()
        self.assertIn("installLinkApplication().run([System.programInvocationName, ...ARGV]);", app)
        self.assertNotIn("installLinkApplication().run(ARGV);", app)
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


class GnomeVisualDecoderTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        path = ROOT / "scripts/decode-gnome-visual-stream.py"
        spec = importlib.util.spec_from_file_location("gnome_visual_decoder", path)
        cls.decoder = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(cls.decoder)

    @staticmethod
    def png(width=2, height=3):
        def chunk(kind, payload):
            body = kind + payload
            return struct.pack(">I", len(payload)) + body + struct.pack(">I", zlib.crc32(body) & 0xffffffff)

        pixels = b"".join(b"\0" + bytes((20 + row, 80, 140, 255)) * width for row in range(height))
        header = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
        return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) +
                chunk(b"IDAT", zlib.compress(pixels)) + chunk(b"IEND", b""))

    @staticmethod
    def stream(records, *, bad_hash=False, bad_size=False):
        lines = []
        for name, data in records.items():
            digest = hashlib.sha256(data).hexdigest()
            if bad_hash:
                digest = "0" * 64
            size = len(data) + (1 if bad_size else 0)
            lines.extend((f"EXTSTREAM_VISUAL_BEGIN {name} {size} {digest}",
                          base64.b64encode(data).decode(), f"EXTSTREAM_VISUAL_END {name}"))
        return "\n".join(lines) + "\n"

    def test_actual_decoder_accepts_complete_bounded_png_json_stream(self):
        png = self.png()
        record = json.dumps({"width": 2, "height": 3,
                             "sha256": hashlib.sha256(png).hexdigest()}).encode()
        records = {"standalone-link-compact.png": png,
                   "standalone-link-compact.json": record}
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            serial = root / "stream"
            serial.write_text(self.stream(records))
            self.decoder.decode(serial, root / "artifacts", False)
            self.assertEqual((root / "artifacts/standalone-link-compact.png").read_bytes(), png)
            self.assertEqual(json.loads((root / "artifacts/standalone-link-compact.json").read_bytes()),
                             json.loads(record))

    def test_actual_decoder_rejects_hash_and_size_mismatches(self):
        data = self.png()
        for options in ({"bad_hash": True}, {"bad_size": True}):
            with self.subTest(options=options), tempfile.TemporaryDirectory() as temporary:
                root = pathlib.Path(temporary)
                serial = root / "stream"
                serial.write_text(self.stream({"standalone-link-compact.png": data}, **options))
                with self.assertRaisesRegex(ValueError, "size or SHA-256 mismatch"):
                    self.decoder.decode(serial, root / "artifacts", False)

    def test_actual_decoder_rejects_malformed_json(self):
        png = self.png()
        records = {"standalone-link-compact.png": png,
                   "standalone-link-compact.json": b"{not-json"}
        with tempfile.TemporaryDirectory() as temporary:
            root = pathlib.Path(temporary)
            serial = root / "stream"
            serial.write_text(self.stream(records))
            with self.assertRaisesRegex(ValueError, "Invalid standalone link visual evidence"):
                self.decoder.decode(serial, root / "artifacts", False)


if __name__ == "__main__":
    unittest.main()
