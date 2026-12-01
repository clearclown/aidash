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
# The longest side of a drawn page, in pixels. A page larger than about
# 27 inches (a poster or a plan sheet) at 150 dpi would draw an image whose
# decoded pixels pass the Runner's memory, so such a page is drawn at a lower
# resolution that fits; a book page is drawn at 150 dpi as before.
PIXELS = 4096


def page_count(path):
    """The number of pages poppler reads in this PDF, or None when it cannot."""
    result = subprocess.run(['pdfinfo', str(path)], capture_output=True, timeout=PAGE_SECONDS, check=False)
    match = re.search(rb'^Pages:\s+(\d+)\s*$', result.stdout, re.MULTILINE)
    return int(match[1]) if result.returncode == 0 and match else None


def page_points(path, page):
    """The longer side of `page` in points (1/72 inch), or None when poppler
    does not say."""
    result = subprocess.run(['pdfinfo', '-f', str(page), '-l', str(page), str(path)],
                            capture_output=True, timeout=PAGE_SECONDS, check=False)
    match = re.search(rb'^Page\s+\d+\s+size:\s+([\d.]+)\s+x\s+([\d.]+)', result.stdout, re.MULTILINE)
    return max(float(match[1]), float(match[2])) if result.returncode == 0 and match else None


def resolution(points):
    """150 dpi, or less for a page whose longer side would pass PIXELS."""
    if not points:
        return DPI
    return max(1, min(DPI, int(PIXELS * 72 / points)))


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
    dpi = resolution(page_points(path, page))
    try:
        result = subprocess.run(['pdftoppm', '-f', str(page), '-l', str(page), '-r', str(dpi), '-png',
                                 '-singlefile', str(path), str(stem)],
                                capture_output=True, timeout=PAGE_SECONDS, check=False)
    except subprocess.TimeoutExpired:
        output.unlink(missing_ok=True)
        return {'state': 'page_timeout', 'page_count': pages, 'seconds': PAGE_SECONDS}
    if result.returncode != 0 or not output.exists():
        output.unlink(missing_ok=True)
        return {'state': 'malformed', 'page_count': pages}
    return {'state': 'ready', 'output': output.name, 'bytes': output.stat().st_size,
            'page_count': pages, 'dpi': dpi, 'media_type': 'image/png'}


if __name__ == '__main__':
    try:
        page = int(sys.argv[1])
        outcome = render(ORIGINAL, page)
    except Exception:
        outcome = {'state': 'malformed'}
    print(json.dumps(outcome))
