#!/usr/bin/env python3
"""Draw the README's pictures of the tray app into assets/.

The scenes (scripts/readme/Scenes.qml) use the app's own QML with made-up
requests, so a change to the UI shows up here by running this again:

    python3 -m venv /tmp/readme && /tmp/readme/bin/pip install pyside6-essentials pillow
    /tmp/readme/bin/python clients/tray/scripts/readme_images.py [scene ...]

Needs the Inter font. No brain, no network, nothing on your screen is read.
"""

import argparse
import json
import os
import sys
import tempfile
from pathlib import Path

os.environ.setdefault("QT_QPA_PLATFORM", "offscreen")
os.environ.setdefault("QT_QUICK_BACKEND", "software")

from PIL import Image, ImageChops, ImageDraw, ImageFilter
from PySide6.QtCore import QPointF, QRectF, Qt, QTimer, QUrl
from PySide6.QtGui import QColor, QFont, QFontDatabase, QFontMetricsF, QGuiApplication, QImage, QPainter
from PySide6.QtQuick import QQuickView
from PySide6.QtSvg import QSvgRenderer

HERE = Path(__file__).resolve().parent
ASSETS = HERE.parents[2] / "assets"
SCENES = {
    # scene: looks to draw it in
    "hero": ("light", "dark"),
    "popover": ("light", "dark"),
    "confirm": ("light", "dark"),
    "activity": ("light", "dark"),
    "settings": ("light", "dark"),
    "looks": ("both",),
    "how-it-works": ("light", "dark"),
}
# Corner colours of each desktop: top left, top right, bottom left, bottom right.
DESKTOPS = {
    "light": ("#a9b8f5", "#c9d4fb", "#f4e3f5", "#cbb2f7"),
    "dark": ("#1a1740", "#20264f", "#331a4d", "#4b2486"),
    "plain-light": ("#f8f7fb", "#ece7fb", "#f3eefb", "#f8f7fb"),
    "plain-dark": ("#14141b", "#1d1930", "#1a1626", "#14141b"),
}
SCALE = 2
# KWin's default blur is about a 6 px Gaussian (see scripts/blur.py).
BLUR = 6


def desktop(name: str, size: tuple[int, int]) -> Image.Image:
    """A smooth four-corner gradient."""
    corners = Image.new("RGB", (2, 2))
    corners.putdata([tuple(int(c[i : i + 2], 16) for i in (1, 3, 5)) for c in DESKTOPS[name]])
    return corners.resize((size[0] * 2, size[1] * 2), Image.Resampling.BICUBIC).crop(
        (size[0] // 2, size[1] // 2, size[0] * 3 // 2, size[1] * 3 // 2)
    )


def backdrop(scene: str, look: str, size: tuple[int, int]) -> Image.Image:
    if scene == "how-it-works":
        return desktop(f"plain-{look}", size)
    if look == "both":
        left, right = desktop("light", size), desktop("dark", size)
        left.paste(right.crop((size[0] // 2, 0, *size)), (size[0] // 2, 0))
        return left
    return desktop(look, size)


class Painter:
    def __init__(self, app: QGuiApplication, tmp: Path):
        self.app = app
        self.tmp = tmp

    def grab(self, scene, dark, picture=None, glass=True, props=True):
        """One picture of a scene over `picture`, and where its glass is."""
        view = QQuickView()
        view.setInitialProperties({"name": scene, "dark": dark, "glassShown": glass, "propsShown": props})
        view.setSource(QUrl.fromLocalFile(str(HERE / "readme" / "Scenes.qml")))
        if view.status() != QQuickView.Status.Ready:
            sys.exit("\n".join(e.toString() for e in view.errors()))
        root = view.rootObject()
        size = (int(root.width()), int(root.height()))
        if picture is None:
            return size, None, None
        source = self.tmp / f"{scene}-{dark}-{glass}-{id(picture)}.png"
        picture.save(source)
        root.setProperty("backdrop", QUrl.fromLocalFile(str(source)))
        view.show()
        done = {}

        def shoot():
            view.grabWindow().save(str(self.tmp / "shot.png"))
            done["image"] = Image.open(self.tmp / "shot.png").convert("RGB")
            done["areas"] = json.loads(root.areas())
            self.app.quit()

        QTimer.singleShot(500, shoot)
        self.app.exec()
        view.close()
        return size, done["image"], done["areas"]

    def draw(self, scene: str, look: str) -> Image.Image:
        dark = look == "dark"
        size, _, _ = self.grab(scene, dark)
        plain = backdrop(scene, look, (size[0] * SCALE, size[1] * SCALE))
        _, behind, _ = self.grab(scene, dark, plain, glass=False)
        _, sharp, areas = self.grab(scene, dark, plain)
        if not areas:
            return sharp
        # The glass over the blurred desktop, everything else over the sharp one.
        blurred = behind.filter(ImageFilter.GaussianBlur(BLUR * SCALE))
        _, soft, _ = self.grab(scene, dark, blurred, props=False)
        mask = Image.new("L", sharp.size, 0)
        for x, y, w, h, radius in areas:
            one = Image.new("L", sharp.size, 0)
            box = [round(v * SCALE) for v in (x, y, x + w, y + h)]
            ImageDraw.Draw(one).rounded_rectangle(
                (box[0], box[1], box[2] - 1, box[3] - 1), round(radius * SCALE), fill=255
            )
            mask = ImageChops.lighter(mask, one)
        return Image.composite(soft, sharp, mask)


def logo(look: str, path: Path) -> None:
    """The drop and the name, on nothing, so it sits on GitHub's own page."""
    font = QFont("Inter")
    font.setPixelSize(120)
    font.setWeight(QFont.Weight.Bold)
    font.setLetterSpacing(QFont.SpacingType.AbsoluteSpacing, -4)
    drop, gap, height = 132.0, 26.0, 172
    width = int(drop + gap + QFontMetricsF(font).horizontalAdvance("Falling Fast")) + 8
    image = QImage(width, height, QImage.Format.Format_ARGB32_Premultiplied)
    image.fill(Qt.GlobalColor.transparent)
    p = QPainter(image)
    p.setRenderHints(QPainter.RenderHint.Antialiasing | QPainter.RenderHint.TextAntialiasing)
    QSvgRenderer(str(HERE.parent / "qml" / "icons" / "tray.svg")).render(p, QRectF(0, (height - drop) / 2, drop, drop))
    p.setFont(font)
    p.setPen(QColor("#f4f2fa" if look == "dark" else "#17131f"))
    p.drawText(QPointF(drop + gap, height / 2 + QFontMetricsF(font).capHeight() / 2), "Falling Fast")
    p.end()
    image.save(str(path))


def main() -> int:
    ask = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawTextHelpFormatter)
    ask.add_argument("scenes", nargs="*", choices=[*SCENES, "logo", []], help="default: all of them")
    ask.add_argument("--out", type=Path, default=ASSETS)
    args = ask.parse_args()
    os.environ["QT_SCALE_FACTOR"] = str(SCALE)
    app = QGuiApplication(sys.argv[:1])
    if "Inter" not in QFontDatabase.families():
        sys.exit("Install the Inter font first (Arch inter-font, Debian fonts-inter).")
    app.setFont(QFont("Inter"))
    args.out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory() as tmp:
        painter = Painter(app, Path(tmp))
        for scene in args.scenes or ["logo", *SCENES]:
            if scene == "logo":
                for look in ("light", "dark"):
                    logo(look, args.out / f"falling-fast-logo-{look}.png")
                continue
            for look in SCENES[scene]:
                name = f"falling-fast-{scene}" + ("" if look == "both" else f"-{look}")
                picture = painter.draw(scene, look)
                # 256 colours would band the gradients; optimised RGB is fine.
                picture.save(args.out / f"{name}.png", optimize=True)
                print(f"{name}.png {picture.size[0]}x{picture.size[1]}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
