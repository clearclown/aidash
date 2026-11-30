"""`file_read` page images: one PDF page drawn at 150 dpi by poppler (#1168 decision 8)."""
import shutil
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).parent))

import render  # noqa: E402
from test_extract import write_pdf  # noqa: E402


@unittest.skipUnless(shutil.which("pdftoppm") and shutil.which("pdfinfo"), "poppler-utils is in the sandbox image")
class Render(unittest.TestCase):
    def setUp(self):
        try:
            import pypdf  # noqa: F401
        except ImportError:
            self.skipTest("pypdf is installed only in the sandbox image and CI")
        self.directory = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, self.directory)
        self.original = write_pdf(self.directory / "original", ["First page text.", "Second page text."])
        self.output = self.directory / "page.png"

    def test_one_page_is_drawn_as_a_png_at_150_dpi(self):
        outcome = render.render(self.original, 2, self.output)
        self.assertEqual(outcome["state"], "ready")
        self.assertEqual(outcome["page_count"], 2)
        self.assertEqual(outcome["dpi"], 150)
        data = self.output.read_bytes()
        self.assertTrue(data.startswith(b"\x89PNG\r\n\x1a\n"))
        self.assertEqual(outcome["bytes"], len(data))
        # A 200 pt page at 150 dpi is 417 pixels wide.
        self.assertEqual(int.from_bytes(data[16:20], "big"), 417)

    def test_a_page_outside_the_document_is_named(self):
        outcome = render.render(self.original, 3, self.output)
        self.assertEqual(outcome, {"state": "page_out_of_range", "page_count": 2})
        self.assertFalse(self.output.exists())

    def test_only_a_pdf_is_drawn(self):
        text = self.directory / "plain"
        text.write_bytes(b"plain text")
        self.assertEqual(render.render(text, 1, self.output), {"state": "unsupported"})


if __name__ == "__main__":
    unittest.main()
