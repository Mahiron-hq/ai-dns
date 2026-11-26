"""Draws the AI-DNS icon: a white shield with "AI" on a blue rounded square."""

import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ROOT = Path(__file__).resolve().parents[2]
ASSETS = ROOT / "crates" / "app" / "assets"


def draw(size):
    scale = 4
    s = size * scale
    image = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    d = ImageDraw.Draw(image)
    d.rounded_rectangle((0, 0, s - 1, s - 1), radius=int(s * 0.22), fill=(31, 111, 235, 255))
    w = s * 0.62
    left = (s - w) / 2
    top = s * 0.16
    bottom = s * 0.86
    shield = [(left, top + s * 0.06), (s / 2, top), (left + w, top + s * 0.06), (left + w, s * 0.5), (s / 2, bottom), (left, s * 0.5)]
    d.polygon(shield, fill=(255, 255, 255, 255))
    try:
        font = ImageFont.truetype("C:/Windows/Fonts/segoeuib.ttf", int(s * 0.3))
    except OSError:
        font = ImageFont.load_default()
    box = d.textbbox((0, 0), "AI", font=font)
    tw, th = box[2] - box[0], box[3] - box[1]
    d.text(((s - tw) / 2 - box[0], s * 0.47 - th / 2 - box[1]), "AI", font=font, fill=(31, 111, 235, 255))
    return image.resize((size, size), Image.LANCZOS)


def main():
    ASSETS.mkdir(parents=True, exist_ok=True)
    big = draw(256)
    big.save(ASSETS / "icon-256.png")
    big.save(ASSETS / "icon.ico", sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)])
    (ASSETS / "icon-64.rgba").write_bytes(draw(64).tobytes())
    return 0


if __name__ == "__main__":
    sys.exit(main())
