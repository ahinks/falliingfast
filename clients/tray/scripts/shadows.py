#!/usr/bin/env python3
"""Draws the glass's drop shadows: qml/shadows/liquid.png and smoked.png.

Each is a nine-slice picture of the shadow of one rounded glass slab, with
the slab itself cut out, so the shadow lies only around the glass and never
darkens its tint (as CSS box-shadow). Glass.qml stretches it to any size
with a BorderImage, so the shadow costs one texture and no blur at run time.

The shadow is a Gaussian blur of the slab (sigma = blur / 2, as CSS) moved
down by `y`. The numbers match Theme.qml (shadow, shadowY, shadowBlur,
radius, shadowMargins, shadowSlices); this script prints the last two.

    scripts/shadows.py          write the pictures
    scripts/shadows.py --check  exit 1 if their pixels differ from what this
                                draws (pixels, not bytes: zlib builds compress
                                differently), or Theme.qml has other numbers
"""

import math
import struct
import sys
import zlib
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from contrast import read_png  # noqa: E402

# name: (r, g, b, alpha), y, blur, radius
LOOKS = {
    "liquid": ((50, 30, 110, 0.28), 30, 70, 28),
    "smoked": ((0, 0, 0, 0.55), 24, 60, 26),
}
# Room beyond the blur, so the last pixels fade to nothing.
EXTRA = 8
# How far along an edge a corner still shows in the shadow, in blurs
# (3.5 sigma): past it every row or column of the edge is the same.
REACH = 1.75
# The few columns and rows between the corners that stretch.
STRAIGHT = 4


def geometry(y, blur, radius):
    """Margins (side, top, bottom) and slices (side, top, bottom) in pixels.
    The glass must be at least 2 * (radius + REACH * blur) + y tall and
    2 * (radius + REACH * blur) wide for the slices to fit."""
    side = blur + EXTRA
    top = max(0, side - y)
    bottom = side + y
    along = radius + math.ceil(REACH * blur)
    return (side, top, bottom), (side + along, top + along + y, bottom + along)


def box(px, py, x0, y0, w, h, r):
    """Signed distance from (px, py) to a rounded box, negative inside."""
    cx, cy = x0 + w / 2, y0 + h / 2
    qx = abs(px - cx) - w / 2 + r
    qy = abs(py - cy) - h / 2 + r
    outside = math.hypot(max(qx, 0.0), max(qy, 0.0))
    return outside + min(max(qx, qy), 0.0) - r


def unfold(at, near, far, grown):
    """Where pixel `at` of the picture lies on the grown slab's picture: the
    near corner as it is, the far corner moved by `grown`, the middle from
    the middle of the long edge."""
    if at < near:
        return at + 0.5
    if at >= far:
        return at + 0.5 + grown
    return near + grown / 2


def draw(color, y, blur, radius):
    (side, top, bottom), (slice_side, slice_top, slice_bottom) = geometry(y, blur, radius)
    width, height = 2 * slice_side + STRAIGHT, slice_top + slice_bottom + STRAIGHT
    r, g, b, alpha = color
    sigma = blur / 2
    # Drawn for a slab far longer than the blur, so the middle of an edge is
    # what a long edge gets (a small slab's blur is fainter); the picture
    # keeps its corners and a few columns and rows from the middle.
    grown = 4 * blur
    big_w, big_h = width - 2 * side + grown, height - top - bottom + grown
    rows = []
    for j in range(height):
        py = unfold(j, slice_top, height - slice_bottom, grown)
        row = bytearray()
        for i in range(width):
            px = unfold(i, slice_side, width - slice_side, grown)
            # The slab's shadow: the slab moved down, blurred.
            d = box(px, py - y, side, top, big_w, big_h, radius)
            shade = 0.5 * math.erfc(d / (sigma * math.sqrt(2)))
            # Cut the slab out (antialiased edge).
            inside = min(1.0, max(0.0, 0.5 - box(px, py, side, top, big_w, big_h, radius)))
            a = alpha * shade * (1 - inside)
            row += bytes((r, g, b, round(255 * a)))
        rows.append(bytes(row))
    return width, height, rows


def png(width, height, rows):
    raw = b"".join(b"\x00" + row for row in rows)

    def chunk(kind, body):
        crc = zlib.crc32(kind + body) & 0xFFFFFFFF
        return struct.pack(">I", len(body)) + kind + body + struct.pack(">I", crc)

    header = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")


def pixels(row):
    """An RGBA row as contrast.read_png gives it."""
    return [tuple(row[i : i + 4]) for i in range(0, len(row), 4)]


def main():
    qml = Path(__file__).resolve().parent.parent / "qml"
    folder = qml / "shadows"
    theme = (qml / "Theme.qml").read_text()
    check = "--check" in sys.argv[1:]
    stale = []
    for name, (color, y, blur, radius) in LOOKS.items():
        width, height, rows = draw(color, y, blur, radius)
        path = folder / f"{name}.png"
        (side, top, bottom), (slice_side, slice_top, slice_bottom) = geometry(y, blur, radius)
        margins = f"[{side}, {top}, {side}, {bottom}]"
        slices = f"[{slice_side}, {slice_top}, {slice_side}, {slice_bottom}]"
        print(f"{name}: margins {margins}, slices {slices}")
        if check:
            if not path.exists() or read_png(path) != (width, height, [pixels(row) for row in rows]):
                stale.append(path.name)
            if margins not in theme or slices not in theme:
                stale.append(f"Theme.qml's shadowMargins or shadowSlices for {name}")
        else:
            folder.mkdir(parents=True, exist_ok=True)
            path.write_bytes(png(width, height, rows))
    if stale:
        print("out of date: " + ", ".join(stale) + " (run scripts/shadows.py, copy its numbers to Theme.qml)")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
