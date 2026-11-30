#!/usr/bin/env python3
"""Generate the Nexus icon set (PNG + ICO) with no image dependencies.

Tauri wants 32/128/256/512 PNGs and a Windows .ico. Rather than commit opaque
binaries produced by a GUI tool, the mark is drawn here from scratch: a rounded
teal-to-violet tile with a dark "N", antialiased by 2x2 supersampling.

Run from apps/desktop:  python scripts/gen-icons.py
"""

from __future__ import annotations

import math
import os
import struct
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
ICON_DIR = os.path.normpath(os.path.join(HERE, "..", "src-tauri", "icons"))

TOP_LEFT = (74, 222, 203)     # teal
BOTTOM_RIGHT = (139, 92, 246)  # violet
MARK = (6, 16, 18)            # near-black for the letter
CORNER = 0.20


def mix(a, b, t: float):
    return tuple(round(x + (y - x) * t) for x, y in zip(a, b))


def inside_rounded(px: float, py: float, r: float = CORNER) -> bool:
    """Signed-distance test for a rounded unit square."""
    cx = min(max(px, r), 1.0 - r)
    cy = min(max(py, r), 1.0 - r)
    dx, dy = px - cx, py - cy
    return dx * dx + dy * dy <= r * r


def distance_to_segment(px, py, ax, ay, bx, by) -> float:
    vx, vy = bx - ax, by - ay
    wx, wy = px - ax, py - ay
    length2 = vx * vx + vy * vy
    t = 0.0 if length2 == 0 else max(0.0, min(1.0, (wx * vx + wy * vy) / length2))
    dx, dy = px - (ax + t * vx), py - (ay + t * vy)
    return math.hypot(dx, dy)


def inside_mark(px: float, py: float) -> bool:
    """The letter N: two stems plus a diagonal."""
    if 0.275 <= px <= 0.375 and 0.255 <= py <= 0.745:
        return True
    if 0.625 <= px <= 0.725 and 0.255 <= py <= 0.745:
        return True
    return distance_to_segment(px, py, 0.315, 0.275, 0.685, 0.725) <= 0.055


def sample(px: float, py: float):
    if not inside_rounded(px, py):
        return (0, 0, 0, 0)
    colour = mix(TOP_LEFT, BOTTOM_RIGHT, min(1.0, max(0.0, (px + py) / 2.0)))
    if inside_mark(px, py):
        colour = MARK
    return (colour[0], colour[1], colour[2], 255)


def render_pixels(size: int) -> bytes:
    rows = bytearray()
    for y in range(size):
        rows.append(0)  # PNG filter type 0 (none)
        for x in range(size):
            acc = [0, 0, 0, 0]
            for sy in (0.25, 0.75):
                for sx in (0.25, 0.75):
                    px = (x + sx) / size
                    py = (y + sy) / size
                    r, g, b, a = sample(px, py)
                    acc[0] += r
                    acc[1] += g
                    acc[2] += b
                    acc[3] += a
            rows += bytes(round(c / 4) for c in acc)
    return bytes(rows)


def chunk(tag: bytes, data: bytes) -> bytes:
    return (
        struct.pack(">I", len(data))
        + tag
        + data
        + struct.pack(">I", zlib.crc32(tag + data) & 0xFFFFFFFF)
    )


def png_bytes(size: int) -> bytes:
    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", zlib.compress(render_pixels(size), 9))
        + chunk(b"IEND", b"")
    )


def write_ico(path: str, png: bytes) -> None:
    """A single 256x256 PNG-compressed ICO entry (Vista and newer)."""
    header = struct.pack("<HHH", 0, 1, 1)
    entry = struct.pack("<BBBBHHII", 0, 0, 0, 0, 1, 32, len(png), 6 + 16)
    with open(path, "wb") as fh:
        fh.write(header + entry + png)


def main() -> None:
    os.makedirs(ICON_DIR, exist_ok=True)
    for size, name in [
        (32, "32x32.png"),
        (128, "128x128.png"),
        (256, "128x128@2x.png"),
        (512, "icon.png"),
    ]:
        path = os.path.join(ICON_DIR, name)
        with open(path, "wb") as fh:
            fh.write(png_bytes(size))
        print(f"wrote {path}")

    ico = os.path.join(ICON_DIR, "icon.ico")
    write_ico(ico, png_bytes(256))
    print(f"wrote {ico}")


if __name__ == "__main__":
    main()
