#!/usr/bin/env python3
"""Zeichnet das Programmsymbol (Wellenform zwischen zwei Pfeilen) und schreibt symbol/ableton-sync.ico und symbol/fenster.rgba."""
import pathlib, struct, zlib

ziel = pathlib.Path(__file__).resolve().parent.parent / "symbol"

def farbe(x, y):  # x, y in 0..1
    r = 0.22
    dx, dy = max(abs(x - .5) - (.5 - r), 0), max(abs(y - .5) - (.5 - r), 0)
    if (dx * dx + dy * dy) ** .5 > r:
        return None
    weiss, gelb = (245, 247, 250), (255, 205, 92)
    # Wellenform
    for i, h in enumerate((.07, .15, .10, .19, .12, .06)):
        if abs(x - (.25 + i * .10)) < .030 and abs(y - .5) < h: return weiss
    # Pfeil hoch und Pfeil runter
    if .10 < y < .24 and abs(x - .5) < (y - .10) * 1.1: return gelb
    if .76 < y < .90 and abs(x - .5) < (.90 - y) * 1.1: return gelb
    return (int(0 + 10 * y), int(128 - 50 * y), int(200 - 60 * y))

def bild(n, s=4):
    aus = bytearray()
    for j in range(n):
        for i in range(n):
            t = [farbe((i + (a + .5) / s) / n, (j + (b + .5) / s) / n) for a in range(s) for b in range(s)]
            v = [c for c in t if c]
            aus += bytes([*(sum(c[k] for c in v) // len(v) for k in range(3)), 255 * len(v) // len(t)]) if v else b"\0\0\0\0"
    return bytes(aus)

def png(n, rgba):
    def teil(k, d): return struct.pack(">I", len(d)) + k + d + struct.pack(">I", zlib.crc32(k + d))
    roh = b"".join(b"\0" + rgba[y * n * 4:(y + 1) * n * 4] for y in range(n))
    return b"\x89PNG\r\n\x1a\n" + teil(b"IHDR", struct.pack(">IIBBBBB", n, n, 8, 6, 0, 0, 0)) + teil(b"IDAT", zlib.compress(roh, 9)) + teil(b"IEND", b"")

groessen = [16, 24, 32, 48, 64, 128, 256]
bilder = [png(n, bild(n)) for n in groessen]
kopf, ort = struct.pack("<HHH", 0, 1, len(bilder)), 6 + 16 * len(bilder)
for n, b in zip(groessen, bilder):
    kopf += struct.pack("<BBBBHHII", n % 256, n % 256, 0, 0, 1, 32, len(b), ort)
    ort += len(b)
(ziel / "ableton-sync.ico").write_bytes(kopf + b"".join(bilder))
(ziel / "fenster.rgba").write_bytes(bild(64))
