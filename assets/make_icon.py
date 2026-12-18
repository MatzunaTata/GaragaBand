"""Draws the GaragaBand app icon: a garage roof over four level bars.

Writes icon.ico (for the .exe) and icon.png (for the window) next to this
script. Needs only the Python standard library:

    python assets/make_icon.py
"""

import math
import os
import struct
import zlib

TOP = (132, 96, 255)
BOTTOM = (70, 120, 255)
WHITE = (255, 255, 255)

# All coordinates are fractions of the icon size.
ROOF = [(0.20, 0.44), (0.50, 0.21), (0.80, 0.44)]
ROOF_WIDTH = 0.075
BAR_WIDTH = 0.09
BAR_BOTTOM = 0.80
BARS = [(0.29, 0.17), (0.43, 0.29), (0.57, 0.22), (0.71, 0.12)]  # (centre x, height)


def segment_distance(px, py, ax, ay, bx, by):
    dx, dy = bx - ax, by - ay
    t = max(0.0, min(1.0, ((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)))
    return math.hypot(px - ax - t * dx, py - ay - t * dy)


def in_background(x, y):
    inset, radius = 0.03, 0.22
    qx = abs(x - 0.5) - (0.5 - inset - radius)
    qy = abs(y - 0.5) - (0.5 - inset - radius)
    return math.hypot(max(qx, 0.0), max(qy, 0.0)) + min(max(qx, qy), 0.0) <= radius


def in_symbol(x, y):
    for (ax, ay), (bx, by) in zip(ROOF, ROOF[1:]):
        if segment_distance(x, y, ax, ay, bx, by) <= ROOF_WIDTH / 2:
            return True
    for cx, height in BARS:
        r = BAR_WIDTH / 2
        if segment_distance(x, y, cx, BAR_BOTTOM - r, cx, BAR_BOTTOM - height + r) <= r:
            return True
    return False


def render(size, samples=4):
    """RGBA rows, top to bottom, anti-aliased by supersampling."""
    rows = []
    for py in range(size):
        row = bytearray()
        for px in range(size):
            r = g = b = a = 0.0
            for sy in range(samples):
                for sx in range(samples):
                    x = (px + (sx + 0.5) / samples) / size
                    y = (py + (sy + 0.5) / samples) / size
                    if not in_background(x, y):
                        continue
                    col = WHITE if in_symbol(x, y) else tuple(TOP[i] + (BOTTOM[i] - TOP[i]) * y for i in range(3))
                    r, g, b, a = r + col[0], g + col[1], b + col[2], a + 1
            n = samples * samples
            if a:
                row += bytes((round(r / a), round(g / a), round(b / a), round(255 * a / n)))
            else:
                row += bytes(4)
        rows.append(bytes(row))
    return rows


def png(rows, size):
    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body))

    raw = b"".join(b"\x00" + row for row in rows)
    header = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")


def bmp_entry(rows, size):
    """32-bit bitmap as stored inside an .ico: bottom-up BGRA plus an (empty) mask."""
    header = struct.pack("<IiiHHIIiiII", 40, size, size * 2, 1, 32, 0, 0, 0, 0, 0, 0)
    pixels = b"".join(bytes(c for i in range(0, len(row), 4) for c in (row[i + 2], row[i + 1], row[i], row[i + 3])) for row in reversed(rows))
    mask = bytes(((size + 31) // 32) * 4) * size
    return header + pixels + mask


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    images = []
    for size in (16, 24, 32, 48, 64, 256):
        rows = render(size)
        images.append((size, png(rows, size) if size == 256 else bmp_entry(rows, size)))
        if size == 256:
            with open(os.path.join(here, "icon.png"), "wb") as f:
                f.write(png(rows, size))
    ico = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    for size, data in images:
        ico += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(data), offset)
        offset += len(data)
    with open(os.path.join(here, "icon.ico"), "wb") as f:
        f.write(ico + b"".join(data for _, data in images))


if __name__ == "__main__":
    main()
