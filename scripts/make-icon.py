"""Generates flint/resources/flint.ico: an orange knapped-flint arrowhead on a dark round badge.
The design lives in a 64x64 box (same coordinates as the logo audition). Pure Python (no
imaging libraries): each size is rendered with 4x4 supersampling and stored as a PNG inside
the .ico."""
import math, os, struct, zlib

BACKGROUND = (0x19, 0x19, 0x19)
# Arrowhead facets, drawn in order (later ones on top), before the 40 degree tilt.
FACETS = [
    ([(32, 7), (32, 50), (26, 54), (19, 34)], (0xF5, 0x9E, 0x2B)),
    ([(32, 7), (45, 34), (38, 54), (32, 50)], (0xC9, 0x66, 0x1A)),
    ([(32, 7), (26, 20), (32, 30)], (0xFF, 0xC0, 0x62)),
]
TILT = math.radians(40)

def inside(poly, x, y):
    hit = False
    j = len(poly) - 1
    for i in range(len(poly)):
        xi, yi = poly[i]; xj, yj = poly[j]
        if (yi > y) != (yj > y) and x < (xj - xi) * (y - yi) / (yj - yi) + xi:
            hit = not hit
        j = i
    return hit

def colour_at(u, v):
    """Colour at a point of the 64x64 design, or None outside the badge."""
    if (u - 32) ** 2 + (v - 32) ** 2 > 32 * 32:
        return None
    # Undo the tilt so the point can be tested against the upright facets.
    c, s = math.cos(-TILT), math.sin(-TILT)
    du, dv = u - 32, v - 32
    x, y = 32 + du * c - dv * s, 32 + du * s + dv * c
    colour = BACKGROUND
    for poly, col in FACETS:
        if inside(poly, x, y):
            colour = col
    return colour

def render(size):
    ss = 4
    px = []
    for y in range(size):
        row = []
        for x in range(size):
            acc = [0, 0, 0]; hits = 0
            for sy in range(ss):
                for sx in range(ss):
                    u = (x + (sx + 0.5) / ss) * 64 / size
                    v = (y + (sy + 0.5) / ss) * 64 / size
                    col = colour_at(u, v)
                    if col:
                        hits += 1
                        for k in range(3): acc[k] += col[k]
            if hits == 0:
                row.append((0, 0, 0, 0))
            else:
                row.append((acc[0] // hits, acc[1] // hits, acc[2] // hits, round(255 * hits / (ss * ss))))
        px.append(row)
    return px

def png(px):
    h, w = len(px), len(px[0])
    raw = b"".join(b"\x00" + bytes(c for p in row for c in p) for row in px)
    def chunk(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xffffffff)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))

sizes = [16, 20, 24, 32, 40, 48, 64, 256]
images = [png(render(s)) for s in sizes]
header = struct.pack("<HHH", 0, 1, len(images))
offset = 6 + 16 * len(images)
entries = b""
for s, img in zip(sizes, images):
    entries += struct.pack("<BBBBHHII", s % 256, s % 256, 0, 0, 1, 32, len(img), offset)
    offset += len(img)
out = os.path.join(os.path.dirname(__file__), "..", "flint", "resources", "flint.ico")
with open(out, "wb") as f:
    f.write(header + entries + b"".join(images))
# Also a PNG preview for checking.
with open(os.path.join(os.path.dirname(__file__), "..", "flint", "resources", "flint-256.png"), "wb") as f:
    f.write(images[-1])
print("wrote", os.path.normpath(out))
