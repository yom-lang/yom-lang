"""Generate float_vectors.json (Python 3, no compiler or runtime dependencies).

Inputs and exact outputs are decimal integers or hexadecimal IEEE bit strings.
Decode with integer arithmetic; compare rational values, not rounded bounds.
"""

import json
import struct
from fractions import Fraction
from pathlib import Path

INTS = dict(i8=8, i16=16, i32=32, i64=64, int=64,
            u8=8, u16=16, u32=32, u64=64, usize=64)
FLOATS = dict(f32=32, f64=64, float=64)


def bounds(name):
    n = INTS[name]
    return (0, 2**n - 1) if name.startswith("u") else (-2**(n-1), 2**(n-1)-1)


def encode(x, width):
    return struct.pack(">f" if width == 32 else ">d", x).hex()


def decode(bits, width):
    p, e = (23, 8) if width == 32 else (52, 11)
    sign = -1 if bits >> (width - 1) else 1
    exponent = (bits >> p) & (2**e - 1)
    fraction = bits & (2**p - 1)
    if exponent == 2**e - 1:
        return "nan" if fraction else ("-inf" if sign < 0 else "inf")
    mantissa = fraction + (2**p if exponent else 0)
    power = max(exponent, 1) - (2**(e-1) - 1) - p
    return sign * mantissa * Fraction(2)**power


def total(src, dst):
    if dst in INTS:
        return False
    if src in FLOATS:
        return FLOATS[src] <= FLOATS[dst]
    return INTS[src] <= (16 if dst == "f32" else 32)


def cases(src, dst):
    if src in INTS:
        lo, hi = bounds(src)
        values = {lo, lo+1, hi-1, hi, -1, 0, 1}
        for power in (24, 53, 62, 63):
            for delta in (-1, 0, 1, 2):
                values.update([2**power+delta, -(2**power+delta)])
        for n in sorted(values):
            if lo <= n <= hi:
                yield str(n), Fraction(n), False
        return
    width = FLOATS[src]
    sign = 2**(width-1)
    inf = int(encode(float("inf"), width), 16)
    normal = 2**(23 if width == 32 else 52)
    magnitudes = {0, 1, normal-1, normal, normal+1, inf-1, inf, inf+1, inf+normal//2}
    points = [0.5, 1, 255.5, 2**63, 2**64]
    if dst in INTS:
        points.extend(bounds(dst))
    elif width == 64 and dst == "f32":
        points.extend([2**-150, 2**-149, 2**-126, (2**24-1)*2**104])
    for point in points:
        center = int(encode(abs(point), width), 16)
        magnitudes.update([center-1, center, center+1])
    for negative in (False, True):
        for magnitude in sorted(magnitudes):
            if magnitude >= 0:
                bits = magnitude | (sign if negative else 0)
                yield f"{bits:0{width//4}x}", decode(bits, width), negative


def expected(src, dst, x, negative):
    if isinstance(x, str):
        if not total(src, dst):
            return "NonFinite"
        return x if x == "nan" else encode(float(x), FLOATS[dst])
    if dst in INTS:
        lo, hi = bounds(dst)
        if not lo <= x <= hi:
            return "OutOfRange"
        return str(x) if x.denominator == 1 else "Inexact"
    width = FLOATS[dst]
    if width == 32 and abs(x) > (2**24-1)*2**104:
        return "OutOfRange"
    bits = encode(-0.0 if negative and not x else float(x), width)
    return bits if decode(int(bits, 16), width) == x else "Inexact"


def matrix():
    types = [*INTS, *FLOATS]
    for src in types:
        for dst in types:
            if src in FLOATS or dst in FLOATS:
                yield [src, dst, total(src, dst),
                       [[raw, expected(src, dst, x, neg)] for raw, x, neg in cases(src, dst)]]


if __name__ == "__main__":
    lines = [json.dumps(row, separators=(",", ":")) for row in matrix()]
    Path(__file__).with_name("float_vectors.json").write_text(
        "[\n" + ",\n".join(lines) + "\n]\n", encoding="ascii")
