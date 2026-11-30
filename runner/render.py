"""Render one PDF page as a PNG for `file_read` representation=page_image (#1168 decision 8).

Executed only in gVisor, like extract.py. The original mount is read-only;
poppler's `pdftoppm` draws the page at a fixed 150 dpi into /work/page.png, and
standard output carries only a small summary that the server reads before it
fetches the image in parts.

Usage: render.py <page>, counted from 1.
"""
import json
import re
import subprocess
import sys
from pathlib import Path

ORIGINAL = Path('/references/original')
OUTPUT = Path('/work/page.png')
# A page image is drawn at this resolution (#1168 decision 8): legible for a
# vision model, and a letter page stays near 1275 x 1650 pixels.
DPI = 150
# One page may take this long, as in extract.py; it protects the operation
# from one pathological page.
PAGE_SECONDS = 30


def page_count(path):
    """The number of pages poppler reads in this PDF, or None when it cannot."""
    result = subprocess.run(['pdfinfo', str(path)], capture_output=True, timeout=PAGE_SECONDS, check=False)
    match = re.search(rb'^Pages:\s+(\d+)\s*$', result.stdout, re.MULTILINE)
    return int(match[1]) if result.returncode == 0 and match else None


def render(path, page, output=OUTPUT):
    """Draw `page` of `path` into `output`; return the summary."""
    with path.open('rb') as file:
        if not file.read(8).startswith(b'%PDF-'):
            return {'state': 'unsupported'}
    pages = page_count(path)
    if pages is None:
        return {'state': 'malformed'}
    if not 1 <= page <= pages:
        return {'state': 'page_out_of_range', 'page_count': pages}
    stem = output.with_suffix('')
    try:
        result = subprocess.run(['pdftoppm', '-f', str(page), '-l', str(page), '-r', str(DPI), '-png',
                                 '-singlefile', str(path), str(stem)],
                                capture_output=True, timeout=PAGE_SECONDS, check=False)
    except subprocess.TimeoutExpired:
        output.unlink(missing_ok=True)
        return {'state': 'page_timeout', 'page_count': pages, 'seconds': PAGE_SECONDS}
    if result.returncode != 0 or not output.exists():
        output.unlink(missing_ok=True)
        return {'state': 'malformed', 'page_count': pages}
    return {'state': 'ready', 'output': output.name, 'bytes': output.stat().st_size,
            'page_count': pages, 'dpi': DPI, 'media_type': 'image/png'}


if __name__ == '__main__':
    try:
        page = int(sys.argv[1])
        outcome = render(ORIGINAL, page)
    except Exception:
        outcome = {'state': 'malformed'}
    print(json.dumps(outcome))
