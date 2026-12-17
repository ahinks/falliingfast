#!/usr/bin/env python3
"""Blurred backgrounds for the contrast check with blur behind the glass.

With KWin's blur or Windows' Acrylic behind it, the glass shows a blurred
desktop, so its readability floor can be lighter (Theme.floorWithBlur). The
check (`contrast.py --blur`) measures it over each background in
`tests/backgrounds/` blurred the way the desktop roughly does it, written
next to it as `<name>-blurred.png`.

The blur: a Gaussian with a standard deviation of 6 px (it reaches about
18 px), in sRGB like the compositors, edges extended, approximated by three
box blurs. That is about KWin's default blur strength, the weaker of the two
(Acrylic blurs more), so the floor holds on both. Pure white and black areas
wider than the blur stay white and black: blur never makes a flat wallpaper
safer, which is why the floor never goes away.

Standard library only.

    blur.py            write the blurred backgrounds
    blur.py --check    exit 1 if they are not what this draws
"""

import sys
from pathlib import Path

import contrast
import shadows

SIGMA = 6.0
PASSES = 3
BACKGROUNDS = ("busy", "plain")


def boxes(sigma, passes):
    """Widths of `passes` box blurs whose sum approximates a Gaussian."""
    ideal = (12 * sigma * sigma / passes + 1) ** 0.5
    low = int(ideal)
    low -= 1 if low % 2 == 0 else 0
    high = low + 2
    m = round((12 * sigma * sigma - passes * low * low - 4 * passes * low - 3 * passes) / (-4 * low - 4))
    return [low if i < m else high for i in range(passes)]


def box(line, width):
    """One box blur of a list of numbers, edges extended."""
    half = width // 2
    n = len(line)
    padded = [line[0]] * half + line + [line[-1]] * half
    total = sum(padded[:width])
    out = [0.0] * n
    for i in range(n):
        out[i] = total / width
        if i + width < len(padded):
            total += padded[i + width] - padded[i]
    return out


def blur(width, height, rows):
    channels = [[[row[x][c] for x in range(width)] for row in rows] for c in range(3)]
    for size in boxes(SIGMA, PASSES):
        for plane in channels:
            for y in range(height):
                plane[y] = box(plane[y], size)
            for x in range(width):
                column = box([plane[y][x] for y in range(height)], size)
                for y in range(height):
                    plane[y][x] = column[y]
    out = []
    for y in range(height):
        row = bytearray()
        for x in range(width):
            row += bytes(min(255, max(0, round(channels[c][y][x]))) for c in range(3)) + b"\xff"
        out.append(bytes(row))
    return out


def main():
    folder = Path(__file__).resolve().parent.parent / "tests" / "backgrounds"
    check = "--check" in sys.argv[1:]
    stale = []
    for name in BACKGROUNDS:
        width, height, rows = contrast.read_png(folder / f"{name}.png")
        blurred = blur(width, height, rows)
        path = folder / f"{name}-blurred.png"
        if check:
            same = path.exists() and contrast.read_png(path)[2] == [shadows.pixels(r) for r in blurred]
            if not same:
                stale.append(path.name)
        else:
            path.write_bytes(shadows.png(width, height, blurred))
            print(f"wrote {path.name}")
    if stale:
        print("out of date: " + ", ".join(stale) + " (run scripts/blur.py)")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
