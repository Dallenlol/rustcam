# [INPUT]: depends on numpy and Pillow
# [OUTPUT]: writes app.ico, idle.ico and live.ico next to this file and icon.rgba (64 px) for the window in crates/panel/src
# [POS]: the only source of the app icons: a glowing lens; on a dark tile for the app, alone and larger for the tray
# [PROTOCOL]: Update this header on change, then check AGENTS.md
import struct
from io import BytesIO
from pathlib import Path

import numpy as np
from PIL import Image

N = 1024
SIZES = [16, 20, 24, 32, 40, 48, 64, 256]
y, x = np.mgrid[0:N, 0:N].astype(np.float32)
X, Y = (x - N / 2 + 0.5) / (N / 2), (y - N / 2 + 0.5) / (N / 2)
FIRE = [(0, "FFD27A"), (0.28, "FF9A3C"), (0.6, "F2541B"), (1, "9C1F0C")]
STEEL = [(0, "F4F5F7"), (0.4, "C3C7CF"), (1, "7D828C")]


def rgb(code):
    return np.array([int(code[i:i + 2], 16) / 255 for i in (0, 2, 4)], np.float32)


def ramp(t, stops):
    places = [p for p, _ in stops]
    return np.stack([np.interp(t, places, [rgb(c)[k] for _, c in stops]) for k in range(3)], -1).astype(np.float32)


def cover(distance):
    return np.clip(0.5 - distance * N / 2, 0, 1)[..., None]


def paint(below, above, amount):
    return below + (above - below) * amount


def light(below, colour, amount):
    return 1 - (1 - below) * (1 - colour * amount)


def shine(c, cx, cy, wide, high, strength, k):
    s = 0.7071
    u, v = ((X - cx) * s - (Y - cy) * s) / k, ((X - cx) * s + (Y - cy) * s) / k
    return light(c, np.ones(3), np.exp(-((u / wide) ** 2 + (v / high) ** 2))[..., None] * strength)


def lens(c, k, stops, glow, thick):
    """A ring of light around dark glass; k scales it, thick is half the width of the ring."""
    r = np.hypot(X, Y) / k
    ring = np.abs(r - 0.60) - thick
    slope = ((X + Y) / k / 1.4 + 1) / 2
    c = light(c, rgb("FF5A1A"), np.exp(-np.maximum(ring, 0) / 0.10)[..., None] * glow * (1.1 - 0.6 * slope[..., None]))
    c = paint(c, ramp(slope, stops), cover(ring * k))
    c = light(c, rgb("FFF2DC"), np.exp(-(((r - 0.60 + thick * 0.62) / 0.022) ** 2))[..., None] * np.clip(-(X + Y), 0, 1)[..., None] * 0.8)
    c = paint(c, ramp((Y / k / 0.46 + 1) / 2, [(0, "11131B"), (1, "020203")]), cover((r - 0.60 + thick) * k))
    c = light(c, rgb("4C7DFF"), np.exp(-(((r - 0.33) / 0.07) ** 2))[..., None] * np.clip(X * 0.7 + Y * 0.9, 0, 1)[..., None] * 0.8)
    c = shine(c, -0.17 * k, -0.18 * k, 0.13, 0.07, 0.95, k)
    return shine(c, 0.16 * k, 0.19 * k, 0.035, 0.035, 0.4, k)


def app():
    edge = (np.abs(X / 0.94) ** 5 + np.abs(Y / 0.94) ** 5) ** 0.2 * 0.94 - 0.94
    tile = ramp((Y + 1) / 2, [(0, "2B2D33"), (0.5, "1D1F24"), (1, "08090B")])
    rim = np.clip(1 - np.abs(edge + 0.012) / 0.012, 0, 1) * np.clip(-Y, 0, 1) * 0.55
    return picture(lens(light(tile, np.ones(3), rim[..., None]), 1.0, FIRE, 0.55, 0.135), cover(edge))


def tray(stops):
    k = 1.24  # the ring reaches the edge of the icon
    c = lens(np.zeros((N, N, 3), np.float32), k, stops, 0.0, 0.17)
    return picture(c, cover(np.hypot(X, Y) - 0.77 * k))


def picture(c, alpha):
    return Image.fromarray((np.concatenate([np.clip(c, 0, 1), alpha], -1) * 255 + 0.5).astype(np.uint8), "RGBA")


def at(image, side):
    # Averaging premultiplied pixels keeps the edges free of dark fringes.
    return image.convert("RGBa").resize((side, side), Image.LANCZOS).convert("RGBA")


def write_ico(path, image):
    blobs = []
    for side in SIZES:
        buffer = BytesIO()
        at(image, side).save(buffer, "PNG")
        blobs.append(buffer.getvalue())
    out = struct.pack("<HHH", 0, 1, len(SIZES))
    offset = 6 + 16 * len(SIZES)
    for side, blob in zip(SIZES, blobs):
        out += struct.pack("<BBBBHHII", side % 256, side % 256, 0, 0, 1, 32, len(blob), offset)  # 256 is stored as 0
        offset += len(blob)
    path.write_bytes(out + b"".join(blobs))


here = Path(__file__).parent
tile = app()
write_ico(here / "app.ico", tile)
write_ico(here / "idle.ico", tray(STEEL))
write_ico(here / "live.ico", tray(FIRE))
(here / "../../panel/src/icon.rgba").write_bytes(at(tile, 64).tobytes())
