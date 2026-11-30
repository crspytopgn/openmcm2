#!/usr/bin/env python3
"""Makes the Steam library pictures the launcher's "Add to Steam" button
puts in place (assets/steam/brand/), from our own logo and app icon only:
no screenshots, so nothing from the original game's art.
Needs Pillow and NumPy: pip install pillow numpy
Usage: python3 tools/make-steam-brand-art.py"""
import math
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "assets" / "steam" / "brand"
LOGO = ROOT / "assets" / "icon" / "openmcm2-worn.png"
ICON = ROOT / "assets" / "icon" / "app-icon.png"

LIME = (163, 194, 74)
RNG = np.random.default_rng(2000)


def ground(w, h):
    """Warm black with a soft light from the top and a fine dirt grain."""
    y, x = np.mgrid[0:h, 0:w].astype(np.float32)
    cx, cy = w * 0.5, h * 0.3
    d = np.sqrt(((x - cx) / w) ** 2 + ((y - cy) / h) ** 2)
    light = np.clip(1.0 - d * 1.5, 0, 1) ** 1.6
    base = np.array([14, 13, 12], np.float32)
    lit = np.array([46, 42, 35], np.float32)
    img = base + (lit - base) * light[..., None]
    # Grain at two sizes: fine speckle and soft blotches like packed dirt.
    fine = RNG.normal(0, 5.0, (h, w))
    blot = Image.fromarray(np.uint8(np.clip(RNG.normal(128, 60, (h // 16 + 1, w // 16 + 1)), 0, 255)))
    blot = np.asarray(blot.resize((w, h), Image.BICUBIC), np.float32) - 128
    img += (fine + blot * 0.08)[..., None]
    return Image.fromarray(np.uint8(np.clip(img, 0, 255)), "RGB")


def tread(im, x0, slope, width, alpha):
    """A knobby tyre track running across the picture: rows of short
    bars either side of a centre line, catching the light."""
    w, h = im.size
    layer = Image.new("L", (w, h), 0)
    d = ImageDraw.Draw(layer)
    step = width * 0.42
    n = int((h + w) / step) + 4
    ang = math.atan(slope)
    ux, uy = math.sin(ang), math.cos(ang)  # along the track
    px, py = uy, -ux  # across it
    for i in range(-2, n):
        t = i * step
        cx, cy = x0 + ux * t, -width + uy * t
        side = 1 if i % 2 else -1
        for k, (off, length) in enumerate(((0.08, 0.34), (0.0, 0.22))):
            o = side * width * off if k == 0 else -side * width * 0.3
            ax, ay = cx + px * o, cy + py * o
            bx, by = ax + px * width * length * side, ay + py * width * length * side
            d.line([(ax, ay), (bx, by)], fill=int(255 * alpha), width=max(2, int(width * 0.12)))
    layer = layer.filter(ImageFilter.GaussianBlur(width * 0.03))
    dark = Image.new("RGB", (w, h), (74, 67, 55))
    return Image.composite(dark, im, layer)


def stripes(im, corner, size):
    """Two lime racing stripes across a corner, like a plate graphic."""
    w, h = im.size
    layer = Image.new("RGBA", (w, h), (0, 0, 0, 0))
    d = ImageDraw.Draw(layer)
    s = size
    for off, thick, a in ((0, 0.16, 235), (0.24, 0.07, 200)):
        o, t = s * off, s * thick
        if corner == "br":
            pts = [(w, h - s - o - t), (w, h - s - o), (w - s - o, h), (w - s - o - t, h)]
        else:
            pts = [(0, s + o), (0, s + o + t), (s + o + t, 0), (s + o, 0)]
        d.polygon(pts, fill=LIME + (a,))
    im = im.convert("RGBA")
    im.alpha_composite(layer)
    return im.convert("RGB")


def ghost_wheel(im, size, centre, alpha):
    """The app icon's wheel, big, grey and faint, as a backdrop."""
    wheel = Image.open(ICON).convert("RGBA").resize((size, size), Image.LANCZOS)
    grey = wheel.convert("LA").convert("RGBA")
    a = grey.getchannel("A").point(lambda v: int(v * alpha))
    # Only the wheel, not the plate tile around it.
    ring = Image.new("L", (size, size), 0)
    r = size * 0.41
    ImageDraw.Draw(ring).ellipse((size / 2 - r, size / 2 - r, size / 2 + r, size / 2 + r), fill=255)
    ring = ring.filter(ImageFilter.GaussianBlur(size / 80))
    grey.putalpha(Image.fromarray(np.uint8(np.asarray(a, np.float32) * np.asarray(ring, np.float32) / 255)))
    im = im.convert("RGBA")
    im.alpha_composite(grey, (int(centre[0] - size / 2), int(centre[1] - size / 2)))
    return im.convert("RGB")


def logo(width):
    im = Image.open(LOGO).convert("RGBA")
    return im.resize((width, round(width * im.height / im.width)), Image.LANCZOS)


def with_logo(im, width, centre_y):
    lg = logo(width)
    shadow = Image.new("RGBA", lg.size, (0, 0, 0, 0))
    shadow.putalpha(lg.getchannel("A").filter(ImageFilter.GaussianBlur(width / 40)).point(lambda v: int(v * 0.8)))
    im = im.convert("RGBA")
    at = ((im.width - lg.width) // 2, int(centre_y - lg.height / 2))
    im.alpha_composite(shadow, (at[0], at[1] + max(3, width // 120)))
    im.alpha_composite(lg, at)
    return im.convert("RGB")


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    # Cover (portrait capsule).
    cap = ground(600, 900)
    cap = tread(cap, 120, 0.18, 150, 0.55)
    cap = ghost_wheel(cap, 760, (520, 760), 0.13)
    cap = stripes(cap, "br", 170)
    with_logo(cap, 500, 360).save(OUT / "capsule.jpg", quality=90, optimize=True)
    # Wide capsule.
    wide = ground(920, 430)
    wide = tread(wide, 80, 0.9, 120, 0.5)
    wide = ghost_wheel(wide, 620, (800, 330), 0.12)
    wide = stripes(wide, "br", 120)
    with_logo(wide, 440, 205).save(OUT / "wide.jpg", quality=90, optimize=True)
    # Hero banner: Steam lays the logo over it, so none here.
    hero = ground(1920, 620)
    hero = tread(hero, 260, 1.6, 170, 0.5)
    hero = tread(hero, 900, 1.9, 150, 0.35)
    hero = ghost_wheel(hero, 1000, (1620, 420), 0.14)
    hero = stripes(hero, "br", 200)
    hero.save(OUT / "hero.jpg", quality=88, optimize=True)
    logo(800).save(OUT / "logo.png", optimize=True)
    Image.open(ICON).convert("RGBA").resize((256, 256), Image.LANCZOS).save(OUT / "icon.png", optimize=True)
    for p in sorted(OUT.iterdir()):
        print(p.name, Image.open(p).size, p.stat().st_size)


if __name__ == "__main__":
    main()
