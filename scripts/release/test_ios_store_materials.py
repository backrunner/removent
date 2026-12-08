import importlib.util
import json
import struct
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest.mock import patch

spec = importlib.util.spec_from_file_location("store", Path(__file__).with_name("ios_store_materials.py"))
store = importlib.util.module_from_spec(spec)
spec.loader.exec_module(store)


class StorePackageTests(unittest.TestCase):
    def test_keywords_limit_counts_utf8_bytes(self):
        with tempfile.TemporaryDirectory() as directory:
            public = Path(directory) / "public"
            store.copy_public_templates(public)
            path = public / "metadata.json"
            meta = json.loads(path.read_text())
            meta["localizations"]["zh-Hans"]["keywords"] = "远" * 34
            path.write_text(json.dumps(meta))
            with patch.object(store, "PUBLIC", public), self.assertRaisesRegex(ValueError, "100 UTF-8 bytes"):
                store.verify_public()

    def visual_metadata(self, output):
        public = output / "public"
        public.mkdir()
        (public / "metadata.json").write_text(json.dumps({"version":"0.1.3","build":"4","bundle_id":"com.alkinum.removent.mobile"}))
        return public

    def test_rebuild_cannot_include_stale_private_files(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            public = root / "public"; public.mkdir()
            for name in store.PUBLIC_DOCUMENTS:
                (public / name).write_text("Public review material")
            for locale in store.LOCALES:
                (public / locale).mkdir()
                for name in store.LOCALIZED_COPY:
                    (public / locale / name).write_text("Public store copy")
            (public / "private").mkdir()
            (public / "private" / "receipt.pdf").write_bytes(b"synthetic receipt")
            (public / "en-US" / "reviewer.private.json").write_text("{}")
            output = root / "output"; output.mkdir()
            meta = {"version": "0.1.3", "build": "4", "bundle_id": "com.alkinum.removent.mobile"}
            (output / "readiness.json").write_text(json.dumps(meta))
            for name in ["screenshot-manifest.json", "public-url-checks.json", "visual-privacy-check.json", "review-demo.mp4"]:
                (output / name).write_bytes(b"example")
            screenshots = output / "screenshots"
            screenshots.mkdir()
            (screenshots / "old-contact.png").write_bytes(b"private")
            (screenshots / "selected.png").write_bytes(b"selected")
            visuals = {"screenshots": [{"file": "screenshots/selected.png"}]}
            stale = output / "private-package"; stale.mkdir()
            (stale / "old-contact.txt").write_text("old private contact")
            private = {"review_contact": {"first_name": "Synthetic", "last_name": "Reviewer", "email": "review@example.invalid", "phone": "+10000000000"}}
            with patch.object(store, "PUBLIC", public), patch.object(store, "OUTPUT", output), patch.object(store, "load_private", return_value=private), patch.object(store, "verify_public", return_value=meta), patch.object(store, "verify_visuals", return_value=visuals):
                store.package(root / "private.json")
                archive = output / "Removent-iOS-0.1.3-4-private.zip"
                self.assertEqual(archive.stat().st_mode & 0o777, 0o600)
                with zipfile.ZipFile(archive) as bundle:
                    self.assertNotIn("old-contact.txt", bundle.namelist())
                    self.assertNotIn("screenshots/old-contact.png", bundle.namelist())
                    self.assertNotIn("materials/private/receipt.pdf", bundle.namelist())
                    self.assertNotIn("materials/en-US/reviewer.private.json", bundle.namelist())
                    self.assertIn("materials/zh-Hans/what-to-test.txt", bundle.namelist())
                    self.assertIn("screenshots/selected.png", bundle.namelist())
                    self.assertIn("connect-payload.private.json", bundle.namelist())
                    self.assertNotIn(b"Synthetic", bundle.read("materials/review-notes.en.txt"))
                self.assertFalse(list(output.glob("private-package-*")))

    def test_unknown_device_is_rejected(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            public = self.visual_metadata(output)
            png = bytes([137,80,78,71,13,10,26,10]) + bytes(8) + struct.pack(">II",2064,2752)
            (output / "capture.png").write_bytes(png)
            item = {"file":"capture.png", "device":"unknown", "locale":"en-US", "kind":"settings"}
            (output / "screenshot-manifest.json").write_text(json.dumps({"version":"0.1.3","build":"4","bundle_id":"com.alkinum.removent.mobile","screenshots":[item]*20}))
            with patch.object(store,"OUTPUT",output), patch.object(store, "PUBLIC", public), self.assertRaisesRegex(ValueError,"Unknown screenshot device"):
                store.verify_visuals()

    def test_path_traversal_is_rejected_before_read(self):
        with tempfile.TemporaryDirectory() as directory:
            output = Path(directory)
            public = self.visual_metadata(output)
            (output / "screenshot-manifest.json").write_text(json.dumps({"version":"0.1.3","build":"4","bundle_id":"com.alkinum.removent.mobile","screenshots":[{"file":"../private.json"}]*20}))
            with patch.object(store,"OUTPUT",output), patch.object(store, "PUBLIC", public), self.assertRaisesRegex(ValueError,"Unsafe screenshot path"):
                store.verify_visuals()


if __name__ == "__main__":
    unittest.main()
