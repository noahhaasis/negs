#!/usr/bin/env python3
"""Writes the display-profile test profiles beside this script (made here,
not copied from any vendor):

- wide-gamma22.icc: matrix/TRC, Rec. 2020 primaries, D65 white, gamma 2.2.
  sRGB red on it is far less saturated, so a converted screenshot shows it.
- lut-only.icc: an RGB display profile with only A2B0/B2A0 (no colorant
  tags), as some profiling tools write.

Run: python3 -I make_profiles.py
"""
import os
import struct

D50 = (0.9642, 1.0, 0.8249)


def s15(v):
    return struct.pack(">i", round(v * 65536))


def xyz_tag(c):
    return b"XYZ " + b"\0" * 4 + b"".join(s15(v) for v in c)


def desc_tag(text):
    ascii_ = text.encode("ascii") + b"\0"
    # v2 textDescriptionType: ASCII, then empty Unicode and ScriptCode parts.
    return b"desc" + b"\0" * 4 + struct.pack(">I", len(ascii_)) + ascii_ + b"\0" * 8 + b"\0" * 3 + b"\0" * 67


def text_tag(text):
    return b"text" + b"\0" * 4 + text.encode("ascii") + b"\0"


def curv_gamma(g):
    return b"curv" + b"\0" * 4 + struct.pack(">IH", 1, round(g * 256)) + b"\0\0"


def mft2_identity():
    body = b"mft2" + b"\0" * 4 + bytes([3, 3, 2, 0])
    for i in range(3):
        for j in range(3):
            body += s15(1.0 if i == j else 0.0)
    body += struct.pack(">HH", 2, 2)
    body += struct.pack(">6H", 0, 65535, 0, 65535, 0, 65535)
    for r in (0, 65535):
        for g in (0, 65535):
            for b in (0, 65535):
                body += struct.pack(">3H", r, g, b)
    body += struct.pack(">6H", 0, 65535, 0, 65535, 0, 65535)
    return body


def profile(tags):
    count = len(tags)
    offset = 128 + 4 + 12 * count
    table, data = b"", b""
    for sig, body in tags:
        while (offset + len(data)) % 4:
            data += b"\0"
        table += sig + struct.pack(">II", offset + len(data), len(body))
        data += body
    size = offset + len(data)
    header = struct.pack(">I", size) + b"negs" + struct.pack(">I", 0x02100000) + b"mntr" + b"RGB " + b"XYZ "
    header += struct.pack(">6H", 2026, 12, 16, 0, 0, 0) + b"acsp" + b"APPL" + b"\0" * 4 + b"\0" * 4 + b"\0" * 4
    header += b"\0" * 8 + b"\0" * 4 + b"".join(s15(v) for v in D50) + b"negs"
    header += b"\0" * (128 - len(header))
    return header + struct.pack(">I", count) + table + data


def mat(a, b):
    return [[sum(a[i][k] * b[k][j] for k in range(3)) for j in range(3)] for i in range(3)]


def inv(m):
    (a, b, c), (d, e, f), (g, h, i) = m
    det = a * (e * i - f * h) - b * (d * i - f * g) + c * (d * h - e * g)
    return [[(e * i - f * h) / det, (c * h - b * i) / det, (b * f - c * e) / det],
            [(f * g - d * i) / det, (a * i - c * g) / det, (c * d - a * f) / det],
            [(d * h - e * g) / det, (b * g - a * h) / det, (a * e - b * d) / det]]


def colorants(primaries, white):
    cols = [[x / y, 1.0, (1 - x - y) / y] for x, y in primaries]
    m = [[cols[j][i] for j in range(3)] for i in range(3)]
    wx, wy = white
    w = [wx / wy, 1.0, (1 - wx - wy) / wy]
    s = [sum(inv(m)[i][k] * w[k] for k in range(3)) for i in range(3)]
    rgb_to_xyz = [[m[i][j] * s[j] for j in range(3)] for i in range(3)]
    bradford = [[0.8951, 0.2664, -0.1614], [-0.7502, 1.7135, 0.0367], [0.0389, -0.0685, 1.0296]]
    src = [sum(bradford[i][k] * w[k] for k in range(3)) for i in range(3)]
    dst = [sum(bradford[i][k] * D50[k] for k in range(3)) for i in range(3)]
    scale = [[dst[i] / src[i] if i == j else 0.0 for j in range(3)] for i in range(3)]
    adapt = mat(inv(bradford), mat(scale, bradford))
    return mat(adapt, rgb_to_xyz)


here = os.path.dirname(os.path.abspath(__file__))
c = colorants([(0.708, 0.292), (0.170, 0.797), (0.131, 0.046)], (0.3127, 0.3290))
wide = profile([
    (b"desc", desc_tag("Negs Test Wide")),
    (b"cprt", text_tag("No copyright, use freely")),
    (b"wtpt", xyz_tag(D50)),
    (b"rXYZ", xyz_tag([c[0][0], c[1][0], c[2][0]])),
    (b"gXYZ", xyz_tag([c[0][1], c[1][1], c[2][1]])),
    (b"bXYZ", xyz_tag([c[0][2], c[1][2], c[2][2]])),
    (b"rTRC", curv_gamma(2.2)),
    (b"gTRC", curv_gamma(2.2)),
    (b"bTRC", curv_gamma(2.2)),
])
lut = profile([
    (b"desc", desc_tag("Negs Test LUT")),
    (b"cprt", text_tag("No copyright, use freely")),
    (b"wtpt", xyz_tag(D50)),
    (b"A2B0", mft2_identity()),
    (b"B2A0", mft2_identity()),
])
for name, data in (("wide-gamma22.icc", wide), ("lut-only.icc", lut)):
    with open(os.path.join(here, name), "wb") as f:
        f.write(data)
    print(name, len(data))
