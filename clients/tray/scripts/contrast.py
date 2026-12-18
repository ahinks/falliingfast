#!/usr/bin/env python3
"""Text over the glass must pass WCAG AA (4.5:1) in both looks.

Renders the popover, the Settings window and the overlay's pieces (drops with
labels and say bubbles, the confirm pill) offscreen with the app itself
(`freefall-tray --render <popover|activity|settings|overlay> <light|dark>
<background.png> <out.png> [peak]`)
over each background in `tests/backgrounds/`, and checks every text run
against what is behind it.
Each look is rendered twice: still, and with the sheen at its brightest
under every pixel (`peak`), since a moving band can pass under any text.

With `--blur` it checks the popover's floor for a blurred desktop instead
(Theme.blurBehind, set where KWin or Acrylic blurs behind it): over the
backgrounds as the desktop blurs them (`<name>-blurred.png` in
`tests/backgrounds/`, drawn by `scripts/blur.py`). The overlay has no blur
behind it and keeps the stronger floor, so only the popover and the Settings
window are checked then.

The renderer writes two pictures: the popover as it looks, and the same
popover with its text hidden (`<out>.notext.png`). It also prints every
visible text run (its rectangle, colour and opacity) on a `RUNS` line. A
run's contrast is the worst over every pixel behind it, so a run passes only
if it is readable wherever the wallpaper is darkest or lightest.

The backgrounds: `busy.png` is the worst case, tiles of pure white, pure
black and saturated colours, fine stripes and a 6 px checker; `plain.png`
is a calm light gradient.

Standard library only. Exit status 1 when a run fails or nothing rendered.

    contrast.py --bin target/debug/freefall-tray [--keep DIR] [--blur]

`--keep DIR` saves the renders there (`<look>-<background>.png` for the
popover, `settings-<look>-<background>.png` and `overlay-<look>-<background>.png`
for the others), drawn at 2x.
"""

import argparse
import json
import os
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

AA = 4.5
COMPONENTS = ("popover", "activity", "settings", "overlay")
# Glass with blur behind it (the overlay has none).
BLURRED = ("popover", "activity", "settings")
LOOKS = ("light", "dark")
BACKGROUNDS = ("busy", "plain")
SHEEN = ("still", "peak")
# A broken walk over the scene must not pass by finding nothing.
MIN_RUNS = 12
# Kept renders are drawn at twice the size, as on a HiDPI screen; the
# check alone draws at 1x, which is faster and tests the same pixels behind.
KEEP_SCALE = "2"


def read_png(path):
    """Width, height and rows of (r, g, b, a) for an 8-bit RGB(A) PNG."""
    data = Path(path).read_bytes()
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise ValueError(f"{path}: not a PNG")
    pos, idat, header = 8, b"", None
    while pos < len(data):
        (length,) = struct.unpack(">I", data[pos : pos + 4])
        kind = data[pos + 4 : pos + 8]
        body = data[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if kind == b"IHDR":
            header = struct.unpack(">IIBBBBB", body)
        elif kind == b"IDAT":
            idat += body
        elif kind == b"IEND":
            break
    width, height, depth, color, _, _, interlace = header
    if depth != 8 or color not in (2, 6) or interlace:
        raise ValueError(f"{path}: only 8-bit RGB or RGBA, not interlaced")
    channels = 4 if color == 6 else 3
    stride = width * channels
    raw = zlib.decompress(idat)
    rows, prev = [], bytearray(stride)
    for y in range(height):
        kind = raw[y * (stride + 1)]
        line = bytearray(raw[y * (stride + 1) + 1 : (y + 1) * (stride + 1)])
        for i in range(stride):
            a = line[i - channels] if i >= channels else 0
            b = prev[i]
            c = prev[i - channels] if i >= channels else 0
            if kind == 1:
                line[i] = (line[i] + a) & 0xFF
            elif kind == 2:
                line[i] = (line[i] + b) & 0xFF
            elif kind == 3:
                line[i] = (line[i] + (a + b) // 2) & 0xFF
            elif kind == 4:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pred = a if pa <= pb and pa <= pc else b if pb <= pc else c
                line[i] = (line[i] + pred) & 0xFF
        prev = line
        if channels == 4:
            rows.append([tuple(line[x * 4 : x * 4 + 4]) for x in range(width)])
        else:
            rows.append([tuple(line[x * 3 : x * 3 + 3]) + (255,) for x in range(width)])
    return width, height, rows


def linear(channel):
    c = channel / 255
    return c / 12.92 if c <= 0.04045 else ((c + 0.055) / 1.055) ** 2.4


def luminance(rgb):
    r, g, b = rgb
    return 0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)


def contrast(a, b):
    la, lb = luminance(a), luminance(b)
    hi, lo = max(la, lb), min(la, lb)
    return (hi + 0.05) / (lo + 0.05)


def worst(run, rows, scale):
    """The lowest contrast of the run's text over any pixel behind it."""
    r, g, b, a = run["color"]
    alpha = a * run["opacity"]
    x0, y0 = int(run["x"] * scale), int(run["y"] * scale)
    x1, y1 = int((run["x"] + run["w"]) * scale + 0.999), int((run["y"] + run["h"]) * scale + 0.999)
    seen, low = set(), None
    for y in range(max(y0, 0), min(y1, len(rows))):
        row = rows[y]
        for x in range(max(x0, 0), min(x1, len(row))):
            back = row[x][:3]
            if back in seen:
                continue
            seen.add(back)
            text = tuple(alpha * t + (1 - alpha) * k for t, k in zip((r, g, b), back))
            ratio = contrast(text, back)
            low = ratio if low is None else min(low, ratio)
    return low


def render(binary, component, look, background, out, scale, sheen, blur):
    # QT_FORCE_STDERR_LOGGING: Qt built with journald (Arch) otherwise sends console.log
    # to the journal when stderr is not a terminal, and the RUNS lines never arrive.
    env = dict(os.environ, QT_QPA_PLATFORM="offscreen", QT_SCALE_FACTOR=scale, QT_FORCE_STDERR_LOGGING="1")
    options = (["peak"] if sheen == "peak" else []) + (["blur"] if blur else [])
    done = subprocess.run(
        [binary, "--render", component, look, str(background), str(out), *options],
        env=env,
        capture_output=True,
        text=True,
        timeout=60,
    )
    lines = (done.stdout + done.stderr).splitlines()
    runs = [json.loads(line.split("RUNS ", 1)[1]) for line in lines if "RUNS " in line]
    if done.returncode != 0 or not runs:
        raise RuntimeError(
            f"render {component} {look} {background.name} failed ({done.returncode}):\n" + "\n".join(lines)
        )
    return runs[-1]


def check(binary, backgrounds, keep, blur=False):
    failures = 0
    with tempfile.TemporaryDirectory() as tmp:
        components = BLURRED if blur else COMPONENTS
        renders = ((c, lk, bg, sh) for c in components for lk in LOOKS for bg in BACKGROUNDS for sh in SHEEN)
        for component, look, name, sheen in renders:
            prefix = "" if component == "popover" else f"{component}-"
            stem = f"{prefix}{look}-{name}" + ("-sheen" if sheen == "peak" else "") + ("-blur" if blur else "")
            out = Path(tmp) / f"{stem}.png"
            background = backgrounds / (f"{name}-blurred.png" if blur else f"{name}.png")
            scene = render(binary, component, look, background, out, KEEP_SCALE if keep else "1", sheen, blur)
            width, _, plain = read_png(out.with_suffix(".notext.png"))
            _, _, shown = read_png(out)
            scale = width / scene["width"]
            runs = scene["runs"]
            drawn = sum(1 for run in runs if painted(run, plain, shown, scale))
            lows = [(run, low) for run in runs if (low := worst(run, plain, scale)) is not None]
            lowest = min((low for _, low in lows), default=0)
            print(
                f"{component:7} {look:5} over {name:5}, sheen {sheen:5}: {len(runs)} text runs, {drawn} painted,"
                f" lowest {lowest:.2f}:1"
            )
            if len(runs) < MIN_RUNS or drawn < len(runs):
                print(f"  FAIL: expected at least {MIN_RUNS} runs, all painted")
                failures += 1
            for run, low in lows:
                mark = "ok " if low >= AA else "FAIL"
                if low < AA:
                    failures += 1
                if low < AA or os.environ.get("CONTRAST_VERBOSE"):
                    print(f"  {mark} {low:5.2f}:1  {run['text'][:48]!r}")
            if keep:
                keep.mkdir(parents=True, exist_ok=True)
                shutil.copy(out, keep / out.name)
    return failures


def painted(run, plain, shown, scale):
    """The run's text changed some pixel: it really is on screen."""
    x0, y0 = int(run["x"] * scale), int(run["y"] * scale)
    x1, y1 = int((run["x"] + run["w"]) * scale), int((run["y"] + run["h"]) * scale)
    return any(
        plain[y][x] != shown[y][x]
        for y in range(max(y0, 0), min(y1, len(plain)))
        for x in range(max(x0, 0), min(x1, len(plain[0])))
    )


def main():
    here = Path(__file__).resolve().parent.parent
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--bin", required=True, help="the freefall-tray binary")
    parser.add_argument("--keep", type=Path, help="save the renders in this folder")
    parser.add_argument("--blur", action="store_true", help="check the floor for a blurred desktop")
    args = parser.parse_args()
    failures = check(args.bin, here / "tests" / "backgrounds", args.keep, args.blur)
    if failures:
        print(f"{failures} contrast failure(s); every text run needs {AA}:1")
        return 1
    print(f"every text run is at least {AA}:1 in both looks" + (" with blur behind" if args.blur else ""))
    return 0


if __name__ == "__main__":
    sys.exit(main())
