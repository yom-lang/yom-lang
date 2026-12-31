"""Explicit pinned libpng+zlib preparation, ABI interop and
source-free Yom consumption for the png package (PNG-01).

The PNG fixtures below are constructed byte-by-byte from the PNG
format (signature/IHDR/PLTE/tRNS/IDAT/IEND/CRC, Python zlib for the
IDAT streams) purely as a test oracle. The package itself performs
all PNG/zlib work through upstream libpng 1.6.59 and zlib 1.4.
"""
import hashlib
import io
import json
import os
import random
import re
import runpy
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
WIN = os.name == "nt"
TARGET = "x86_64-pc-windows-msvc" if WIN else "x86_64-unknown-linux-gnu"
EXE = ".exe" if WIN else ""
ARCHIVE_NAME = "yni_png.lib" if WIN else "libyni_png.a"
CAP = 16777216

LIBPNG_URL = "https://download.sourceforge.net/libpng/libpng-1.6.59.tar.gz"
LIBPNG_SHA256 = "86a3e4b501f7f50e392c4e456ea158893e9a595b1c63eb88c7bb9f6cf8772dad"
LIBPNG_SOURCES = ("png pngerror pngget pngmem pngpread pngread pngrio "
                  "pngrtran pngrutil pngset pngtrans pngwio pngwrite "
                  "pngwtran pngwutil").split()
LIBPNG_HEADERS = ("png.h pngconf.h pngpriv.h pngstruct.h pnginfo.h "
                  "pngdebug.h").split()
ZLIB_URL = "https://github.com/madler/zlib/releases/download/v1.4/zlib-1.4.tar.gz"
ZLIB_SHA256 = "02dd159783677a749c04adbdd02b55b8a2bcc7e054f51b76b549199a916ad584"
ZLIB_SOURCES = "adler32 compress crc32 deflate inflate inftrees inffast trees zutil".split()
SIG = b"\x89PNG\r\n\x1a\n"
OPT_DEFS = ("PNG_INTEL_SSE_OPT=0 PNG_ARM_NEON_OPT=0 PNG_MIPS_MSA_OPT=0 "
            "PNG_POWERPC_VSX_OPT=0 PNG_RISCV_RVV_OPT=0").split()


def run(cwd, *args, expected=0):
    p = subprocess.run(args, cwd=cwd, stdout=subprocess.PIPE,
                       stderr=subprocess.STDOUT, timeout=600)
    if p.returncode != expected:
        raise RuntimeError(f"{args}: expected {expected}, got "
                           f"{p.returncode}\n"
                           + p.stdout.decode("utf-8", "replace"))
    return p.stdout


def verify(blob, sha256, label):
    if hashlib.sha256(blob).hexdigest() != sha256:
        raise ValueError(f"{label} archive digest mismatch")


def download(url, sha256, label):
    with urllib.request.urlopen(url, timeout=120) as response:
        blob = response.read()
    verify(blob, sha256, label)
    try:
        verify(blob[:-1], sha256, label)
    except ValueError:
        pass
    else:
        raise AssertionError(f"{label}: accepted damaged source")
    return blob


def extract(work, blob, wanted):
    """wanted: {archive member name: local file name}. Only regular
    files, only allowlisted members - nothing else is unpacked."""
    seen = set()
    with tarfile.open(fileobj=io.BytesIO(blob), mode="r:gz") as archive:
        for member in archive:
            local = wanted.get(member.name)
            if local is None or not member.isfile():
                continue
            (work / local).write_bytes(archive.extractfile(member).read())
            seen.add(local)
    missing = set(wanted.values()) - seen
    if missing:
        raise AssertionError(f"missing upstream files: {sorted(missing)}")


def upstream(work):
    blob = download(LIBPNG_URL, LIBPNG_SHA256, "libpng 1.6.59")
    wanted = {f"libpng-1.6.59/{n}.c": f"{n}.c" for n in LIBPNG_SOURCES}
    wanted.update({f"libpng-1.6.59/{n}": n for n in LIBPNG_HEADERS})
    wanted["libpng-1.6.59/scripts/pnglibconf.h.prebuilt"] = "pnglibconf.h"
    wanted["libpng-1.6.59/LICENSE"] = "libpng-LICENSE.txt"
    extract(work, blob, wanted)
    conf = (work / "pnglibconf.h").read_text(encoding="utf-8")
    assert "#define PNG_SETJMP_SUPPORTED" in conf
    assert "#define PNG_USER_WIDTH_MAX 1000000" in conf
    assert (work / "libpng-LICENSE.txt").read_bytes() == (
        HERE / "upstream/libpng-LICENSE.txt").read_bytes()

    blob = download(ZLIB_URL, ZLIB_SHA256, "zlib 1.4")
    wanted = {f"zlib-1.4/{n}.c": f"{n}.c" for n in ZLIB_SOURCES}
    wanted["zlib-1.4/LICENSE"] = "zlib-LICENSE.txt"
    extract(work, blob, wanted)
    # All root headers (the YNI-05 pattern): zlib's internal headers
    # are part of its public source layout, all regular files under
    # the verified tarball root.
    with tarfile.open(fileobj=io.BytesIO(blob), mode="r:gz") as archive:
        for member in archive:
            path = Path(member.name)
            if (member.isfile() and member.name == "zlib-1.4/" + path.name
                    and path.suffix == ".h"):
                (work / path.name).write_bytes(
                    archive.extractfile(member).read())
    assert (work / "zlib-LICENSE.txt").read_bytes() == (
        HERE / "upstream/zlib-LICENSE.txt").read_bytes()


def compile_archive(work, archive):
    sources = [s + ".c" for s in LIBPNG_SOURCES + ZLIB_SOURCES]
    local = ["provider.c", "generated/adapter.c", "probe.c"]
    objects = [s + (".obj" if WIN else ".o")
               for s in LIBPNG_SOURCES + ZLIB_SOURCES
               + ["provider", "adapter"]]
    opt = [f"/D{d}" if WIN else f"-D{d}" for d in OPT_DEFS]
    # -DZ_PREFIX renames zlib's functions but not the z_errmsg data
    # array (verified by the coexistence consumer link failure):
    # rename it too, or the png and zlib archives collide.
    zdef = ["/Dz_errmsg=png_z_errmsg" if WIN else "-Dz_errmsg=png_z_errmsg"]
    if WIN:
        # /MT, not the zlib precedent's /MD: the Yom consumer links
        # /MT (crates/yom-driver/src/linker.rs linker_args), and
        # libpng's wider CRT surface (stdio/math/time) leaves
        # unresolved __imp_ imports under an /MD archive there -
        # found by CI run 52850776799 (raw fixtures all passed).
        cc = ["cl", "/nologo", "/std:c11", "/MT", "/DZ_PREFIX",
              "/DZLIB_CONST", *zdef, *opt, "/I.", "/c"]
        run(work, *cc, "/O2", *sources)
        run(work, *cc, "/W4", "/WX", "/w14255",
            "/D_CRT_SECURE_NO_WARNINGS", *local)
        run(work, "lib", "/nologo", f"/OUT:{archive}", *objects)
        run(work, "cl", "/nologo", "/MT", "probe.obj", archive,
            "/Fe:probe.exe")
    else:
        cc = ["cc", "-std=c11", "-DZ_PREFIX", "-DZLIB_CONST", *zdef,
              *[f"-D{d}" for d in OPT_DEFS], "-I.", "-c"]
        run(work, *cc, "-O2", *sources)
        run(work, "cc", "-std=c11", "-Wall", "-Wextra",
            "-Wstrict-prototypes", "-Werror", "-I.", "-c", *local)
        run(work, "ar", "rcs", str(archive), *objects)
        run(work, "cc", "probe.o", archive, "-lm", "-o", "probe")


# ---------------------------------------------------------------- fixtures

def chunk(kind, data, flip_crc=False):
    crc = zlib.crc32(kind + data) & 0xFFFFFFFF
    if flip_crc:
        crc ^= 1
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", crc)


def ihdr(w, h, bit_depth, color_type, interlace=0):
    return chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, bit_depth,
                                      color_type, 0, 0, interlace))


def pass_rows(rows, width, height, bpp):
    passes = ((0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4),
              (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2))
    out = []
    for xs, ys, xi, yi in passes:
        y = ys
        while y < height:
            row = b"".join(rows[y][x * bpp:(x + 1) * bpp]
                           for x in range(xs, width, xi))
            out.append(row)
            y += yi
    return out


CHANNELS = {0: 1, 2: 3, 3: 1, 4: 2, 6: 4}


def make_png(w, h, bit_depth, color_type, rows, *, interlace=0,
             middle=(), idat=None, idat_chunks=None, flip_crc=(),
             omit_iend=False, trailing=b"", ihdr_dims=None):
    """rows: packed sample bytes per row (no filter bytes)."""
    if idat is None and idat_chunks is None:
        bpp = CHANNELS[color_type] * bit_depth // 8
        assert bit_depth == 8 or not interlace
        scan = pass_rows(rows, w, h, bpp) if interlace else rows
        idat = zlib.compress(b"".join(b"\0" + r for r in scan))
    parts = [SIG]
    dw, dh = ihdr_dims or (w, h)
    parts.append(ihdr(dw, dh, bit_depth, color_type, interlace)
                 if b"IHDR" not in flip_crc else
                 chunk(b"IHDR",
                       struct.pack(">IIBBBBB", dw, dh, bit_depth,
                                   color_type, 0, 0, interlace), True))
    for kind, data in middle:
        parts.append(chunk(kind, data, kind in flip_crc))
    if idat_chunks is not None:
        parts.extend(chunk(b"IDAT", d, b"IDAT" in flip_crc)
                     for d in idat_chunks)
    else:
        parts.append(chunk(b"IDAT", idat, b"IDAT" in flip_crc))
    if not omit_iend:
        parts.append(chunk(b"IEND", b"", b"IEND" in flip_crc))
    return b"".join(parts) + trailing


def le_dims(w, h):
    return struct.pack("<II", w, h)


def rgba(*pixels):
    return b"".join(bytes(p) for p in pixels)


def build_cases():
    cases = []

    def add(name, data, decode, dimensions=None):
        cases.append((name, data, decode, dimensions))

    rgb_rows = [bytes([1, 2, 3, 4, 5, 6])]
    add("rgba2x2", make_png(2, 2, 8, 6, [bytes([255, 0, 0, 255, 0, 255, 0, 128]),
                                         bytes([0, 0, 255, 0, 10, 20, 30, 40])]),
        (0, rgba((255, 0, 0, 255), (0, 255, 0, 128),
                 (0, 0, 255, 0), (10, 20, 30, 40))))
    add("rgb2x1", make_png(2, 1, 8, 2, rgb_rows),
        (0, rgba((1, 2, 3, 255), (4, 5, 6, 255))))
    add("gray3x1", make_png(3, 1, 8, 0, [bytes([0, 127, 255])]),
        (0, rgba((0, 0, 0, 255), (127, 127, 127, 255), (255, 255, 255, 255))))
    add("ga2x1", make_png(2, 1, 8, 4, [bytes([200, 55, 30, 255])]),
        (0, rgba((200, 200, 200, 55), (30, 30, 30, 255))))
    palette = bytes([255, 0, 0, 0, 255, 0, 0, 0, 255, 9, 9, 9])
    add("pal3x1", make_png(3, 1, 8, 3, [bytes([0, 1, 2])],
                           middle=[(b"PLTE", palette)]),
        (0, rgba((255, 0, 0, 255), (0, 255, 0, 255), (0, 0, 255, 255))))
    add("pal_trns", make_png(3, 1, 8, 3, [bytes([0, 1, 2])],
                             middle=[(b"PLTE", palette),
                                     (b"tRNS", bytes([0, 128, 255]))]),
        (0, rgba((255, 0, 0, 0), (0, 255, 0, 128), (0, 0, 255, 255))))
    add("gray_trns", make_png(2, 1, 8, 0, [bytes([127, 128])],
                              middle=[(b"tRNS", struct.pack(">H", 127))]),
        (0, rgba((127, 127, 127, 0), (128, 128, 128, 255))))
    add("gray1", make_png(8, 1, 1, 0, [bytes([0b10101010])]),
        (0, rgba(*[(255, 255, 255, 255) if b else (0, 0, 0, 255)
                   for b in (1, 0, 1, 0, 1, 0, 1, 0)])))
    add("gray2", make_png(4, 1, 2, 0, [bytes([0b00011011])]),
        (0, rgba(*[(v, v, v, 255) for v in (0, 85, 170, 255)])))
    add("gray4", make_png(2, 1, 4, 0, [bytes([0x0F])]),
        (0, rgba((0, 0, 0, 255), (255, 255, 255, 255))))
    add("pal1", make_png(8, 1, 1, 3, [bytes([0b10100101])],
                         middle=[(b"PLTE", bytes([255, 0, 0, 0, 0, 255]))]),
        (0, rgba(*[((0, 0, 255, 255) if b else (255, 0, 0, 255))
                   for b in (1, 0, 1, 0, 0, 1, 0, 1)])))
    add("pal2", make_png(4, 1, 2, 3, [bytes([0b00011011])],
                         middle=[(b"PLTE", bytes([10, 0, 0, 0, 20, 0,
                                                  0, 0, 30, 40, 40, 40]))]),
        (0, rgba((10, 0, 0, 255), (0, 20, 0, 255),
                 (0, 0, 30, 255), (40, 40, 40, 255))))
    rgb16 = struct.pack(">HHHHHH", 0x1234, 0x8080, 0xFFFF,
                        0x00FF, 0xFF00, 0x7F7F)
    add("rgb16", make_png(2, 1, 16, 2, [rgb16]),
        (0, rgba((0x12, 0x80, 0xFF, 255), (0x00, 0xFF, 0x7F, 255))))
    add("gray16", make_png(2, 1, 16, 0, [struct.pack(">HH", 0xABCD, 0x1234)]),
        (0, rgba((0xAB,) * 3 + (255,), (0x12,) * 3 + (255,))))
    add("ga16", make_png(1, 1, 16, 4, [struct.pack(">HH", 0x9A8B, 0x7C6D)]),
        (0, rgba((0x9A, 0x9A, 0x9A, 0x7C))))
    add("rgba16", make_png(1, 1, 16, 6,
                           [struct.pack(">HHHH", 0x1111, 0x2222, 0x3333, 0x4444)]),
        (0, rgba((0x11, 0x22, 0x33, 0x44))))
    add("rgb16_trns", make_png(2, 1, 16, 2, [rgb16],
                               middle=[(b"tRNS", struct.pack(
                                   ">HHH", 0x1234, 0x8080, 0xFFFF))]),
        (0, rgba((0x12, 0x80, 0xFF, 0), (0x00, 0xFF, 0x7F, 255))))

    grid = [[(x * 40, y * 60, x + y, 255) for x in range(5)]
            for y in range(3)]
    rgb_grid = [b"".join(bytes(p[:3]) for p in row) for row in grid]
    add("interlaced_rgb", make_png(5, 3, 8, 2, rgb_grid, interlace=1),
        (0, b"".join(rgba(*row) for row in grid)))
    pal_grid_rows = [bytes([0, 1, 2, 3, 0]), bytes([3, 2, 1, 0, 1]),
                     bytes([1, 1, 2, 2, 3])]
    pal4 = bytes([255, 0, 0, 0, 255, 0, 0, 0, 255, 7, 8, 9])
    pal_expected = []
    for row in pal_grid_rows:
        for idx in row:
            r, g, b = pal4[idx * 3:idx * 3 + 3]
            pal_expected.append(rgba((r, g, b, (0, 128, 255, 255)[idx])))
    add("interlaced_pal", make_png(5, 3, 8, 3, pal_grid_rows, interlace=1,
                                   middle=[(b"PLTE", pal4),
                                           (b"tRNS", bytes([0, 128, 255]))]),
        (0, b"".join(pal_expected)))

    grad_row = b"".join(bytes([x % 256, (x * 3) % 256, (x * 7) % 256])
                        for x in range(258))
    grad_rows = [grad_row] * 3
    grad_expected = b"".join(
        bytes([x % 256, (x * 3) % 256, (x * 7) % 256, 255])
        for x in range(258)) * 3
    grad = make_png(258, 3, 8, 2, grad_rows)
    add("grad258x3", grad, (0, grad_expected), (0, le_dims(258, 3)))

    solid_row_rgba = bytes([9, 8, 7, 255]) * 2048
    add("solid2048", make_png(2048, 2048, 8, 6, [solid_row_rgba] * 2048),
        (0, None))  # hash-compared in interop
    add("over2049x2048", make_png(2049, 2048, 8, 6, [], idat=b"",
                                  ihdr_dims=(2049, 2048)), (2, None),
        (0, le_dims(2049, 2048)))
    add("huge100000", make_png(100000, 100000, 8, 6, [], idat=b"",
                               ihdr_dims=(100000, 100000)), (2, None),
        (0, le_dims(100000, 100000)))
    add("maxdim", make_png(2147483647, 1, 8, 6, [], idat=b"",
                           ihdr_dims=(2147483647, 1)), (2, None),
        (0, le_dims(2147483647, 1)))
    add("zero_width", make_png(0, 1, 8, 6, [], idat=b"",
                               ihdr_dims=(0, 1)), (1, None), (1, None))
    base = make_png(2, 1, 8, 2, rgb_rows)
    add("bad_sig", bytes([base[0] ^ 1]) + base[1:], (1, None), (1, None))
    add("empty", b"", (1, None), (1, None))
    truncated_data = zlib.compress(b"\0" + rgb_rows[0])
    truncated = make_png(2, 1, 8, 2, rgb_rows,
                         idat=truncated_data[:len(truncated_data) // 2])
    add("truncated", truncated, (1, None), (0, le_dims(2, 1)))
    corrupt = bytearray(truncated_data)
    corrupt[len(corrupt) // 2] ^= 0xFF
    add("corrupt_idat", make_png(2, 1, 8, 2, rgb_rows, idat=bytes(corrupt)),
        (1, None))
    add("bad_idat_crc", make_png(2, 1, 8, 2, rgb_rows, flip_crc=(b"IDAT",)),
        (1, None))
    add("bad_ihdr_crc", make_png(2, 1, 8, 2, rgb_rows, flip_crc=(b"IHDR",)),
        (1, None), (1, None))
    add("bad_plte_crc", make_png(3, 1, 8, 3, [bytes([0, 1, 2])],
                                 middle=[(b"PLTE", palette)],
                                 flip_crc=(b"PLTE",)), (1, None))
    add("bad_gama_crc", make_png(2, 1, 8, 2, rgb_rows,
                                 middle=[(b"gAMA", struct.pack(">I", 45455))],
                                 flip_crc=(b"gAMA",)),
        (0, rgba((1, 2, 3, 255), (4, 5, 6, 255))))
    add("bad_text_crc", make_png(2, 1, 8, 2, rgb_rows,
                                 middle=[(b"tEXt", b"Comment\0hello")],
                                 flip_crc=(b"tEXt",)),
        (0, rgba((1, 2, 3, 255), (4, 5, 6, 255))))
    add("missing_iend", make_png(2, 1, 8, 2, rgb_rows, omit_iend=True),
        (1, None))
    add("trailing", make_png(2, 1, 8, 2, rgb_rows, trailing=b"X"),
        (1, None), (0, le_dims(2, 1)))
    add("overcap_corrupt", make_png(2049, 2048, 8, 6, [], idat=b"garbage!",
                                    ihdr_dims=(2049, 2048)), (2, None))
    iccp = b"ICC\0\0" + zlib.compress(b"\0" * (8 * 1024 * 1024))
    add("iccp_bomb", make_png(2, 1, 8, 2, rgb_rows,
                              middle=[(b"iCCP", iccp)]),
        (0, rgba((1, 2, 3, 255), (4, 5, 6, 255))))
    ztxt = b"Comment\0\0" + zlib.compress(b"\0" * (4 * 1024 * 1024))
    add("ztxt_bomb", make_png(2, 1, 8, 2, rgb_rows,
                              middle=[(b"zTXt", ztxt)]),
        (0, rgba((1, 2, 3, 255), (4, 5, 6, 255))))
    many = [(b"tEXt", b"K\0v")] * 10000
    add("many_chunks", make_png(2, 1, 8, 2, rgb_rows, middle=many),
        (0, rgba((1, 2, 3, 255), (4, 5, 6, 255))))
    add("unknown_ancillary", make_png(2, 1, 8, 2, rgb_rows,
                                      middle=[(b"abCD", b"hello")]),
        (0, rgba((1, 2, 3, 255), (4, 5, 6, 255))))
    # Unknown critical chunk: libpng's png_handle_unknown ends with
    # an unhandled-critical-chunk png_error (Err(1)) even under
    # PNG_HANDLE_CHUNK_NEVER - spec-correct, no deviation.
    add("unknown_critical", make_png(2, 1, 8, 2, rgb_rows,
                                     middle=[(b"ABCD", b"hello")]),
        (1, None), (1, None))

    rng = random.Random(20261230)
    pix = rng.randbytes(1024 * 1024 * 3)
    rows1024 = [pix[i * 3072:(i + 1) * 3072] for i in range(1024)]
    expected1024 = bytearray()
    for row in rows1024:
        for x in range(1024):
            expected1024 += row[x * 3:x * 3 + 3]
            expected1024.append(255)
    add("large_idat1024", make_png(1024, 1024, 8, 2, rows1024),
        (0, bytes(expected1024)))
    return cases


def parse_png_rgba(data):
    """Independent test oracle: chunk walk + IDAT inflate + unfilter."""
    assert data[:8] == SIG
    pos = 8
    idat = b""
    width = height = None
    while pos < len(data):
        (length,) = struct.unpack(">I", data[pos:pos + 4])
        kind = data[pos + 4:pos + 8]
        body = data[pos + 8:pos + 8 + length]
        (crc,) = struct.unpack(">I", data[pos + 8 + length:pos + 12 + length])
        assert crc == zlib.crc32(kind + body) & 0xFFFFFFFF, kind
        if kind == b"IHDR":
            width, height, depth, ctype = struct.unpack(">IIBB", body[:10])
            assert (depth, ctype) == (8, 6)
        elif kind == b"IDAT":
            idat += body
        elif kind == b"IEND":
            break
        pos += 12 + length
    raw = zlib.decompress(idat)
    stride = width * 4
    out = bytearray()
    prev = bytearray(stride)
    for y in range(height):
        line = bytearray(raw[y * (stride + 1) + 1:(y + 1) * (stride + 1)])
        filt = raw[y * (stride + 1)]
        for i in range(stride):
            a = line[i - 4] if i >= 4 else 0
            b = prev[i]
            c = prev[i - 4] if i >= 4 else 0
            if filt == 1:
                line[i] = (line[i] + a) & 0xFF
            elif filt == 2:
                line[i] = (line[i] + b) & 0xFF
            elif filt == 3:
                line[i] = (line[i] + (a + b) // 2) & 0xFF
            elif filt == 4:
                p = a + b - c
                pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
                pred = a if (pa <= pb and pa <= pc) else (b if pb <= pc else c)
                line[i] = (line[i] + pred) & 0xFF
            elif filt != 0:
                raise AssertionError(f"bad filter {filt}")
        out += line
        prev = line
    return bytes(out)


def interop(work, archive):
    probe = work / ("probe" + EXE)
    cases = build_cases()
    by_name = {c[0]: c for c in cases}

    def call(op, data, *extra, status=0):
        (work / "input.bin").write_bytes(data)
        output = work / "output.bin"
        output.unlink(missing_ok=True)
        run(work, str(probe), op, "input.bin", "output.bin", *extra,
            expected=status)
        if status:
            assert not output.exists(), (op, status)
            return None
        return output.read_bytes()

    solid_row = bytes([9, 8, 7, 255]) * 2048
    solid_hash = hashlib.sha256()
    for _ in range(2048):
        solid_hash.update(solid_row)
    for name, data, decode_exp, dims_exp in cases:
        dstatus, dexpected = decode_exp
        got = call("decode", data, status=dstatus)
        if dstatus == 0:
            if name == "solid2048":
                assert hashlib.sha256(got).digest() == solid_hash.digest(), name
            else:
                assert got == dexpected, (name, got.hex(), dexpected.hex())
        if dims_exp is not None:
            xstatus, xexpected = dims_exp
            got = call("dimensions", data, status=xstatus)
            if xstatus == 0:
                assert got == xexpected, name
        print(f"case {name}: ok")
    print("decode/dimensions fixtures passed")

    # Encode: independent parse + decode round trip (case 36).
    pixels = rgba((255, 0, 0, 255), (0, 255, 0, 128),
                  (0, 0, 255, 0), (10, 20, 30, 40))
    encoded = call("encode", pixels, "2", "2")
    assert parse_png_rgba(encoded) == pixels
    assert call("decode", encoded) == pixels
    # Encode precedence (case 37).
    for data, w, h in ((pixels, "0", "2"), (pixels, "-3", "2"),
                       (pixels[:15], "2", "2"), (pixels + b"x", "2", "2"),
                       (pixels[:4], str(2**63 - 1), "1")):
        call("encode", data, w, h, status=1)
    call("encode", pixels[:4], "1", "1")
    # Solid 2048x2048 encodes; incompressible 2048x2048 exceeds (38).
    solid = bytes([5, 5, 5, 255]) * (2048 * 2048)
    encoded = call("encode", solid, "2048", "2048")
    decoded_hash = hashlib.sha256(call("decode", encoded)).digest()
    expected_hash = hashlib.sha256()
    for _ in range(2048):
        expected_hash.update(bytes([5, 5, 5, 255]) * 2048)
    assert decoded_hash == expected_hash.digest()
    noise = random.Random(99).randbytes(2048 * 2048 * 4)
    call("encode", noise, "2048", "2048", status=2)
    del noise, solid
    print("encode fixtures passed")

    # Leak stress: ASan/LSan probe on Linux (case 39).
    if not WIN:
        run(work, "cc", "-fsanitize=address", "-g", "probe.c",
            str(archive), "-lm", "-o", "probe_asan")
        (work / "valid.png").write_bytes(by_name["rgb2x1"][1])
        # truncated (not bad_sig): rejected inside libpng after
        # create/setjmp, so the loop stresses longjmp cleanup + leak
        # paths, per implementation-review condition F2.
        (work / "corrupt.png").write_bytes(by_name["truncated"][1])
        (work / "pixels.bin").write_bytes(pixels[:8])
        out = subprocess.run([str(work / "probe_asan"), "stress",
                              "valid.png", "corrupt.png", "pixels.bin"],
                             cwd=work, capture_output=True, timeout=300)
        if out.returncode:
            raise RuntimeError("ASan stress failed:\n"
                               + out.stdout.decode("utf-8", "replace")
                               + out.stderr.decode("utf-8", "replace"))
        print("ASan/LSan stress (200 iterations) passed")
    else:
        print("ASan stress skipped on Windows (Linux-only evidence)")


def symbol_audit(work, archive):
    if WIN:
        text = run(work, "dumpbin", "/symbols", str(archive)).decode(
            "utf-8", "replace")
        assert "z_inflate" in text and "yni3_png_v1_decode" in text
    else:
        text = run(work, "nm", "-g", str(archive)).decode(
            "utf-8", "replace")
        assert " T z_inflate" in text
        assert "yni3_png_v1_decode" in text
        for sym in ("inflate", "deflate", "compress", "compress2",
                    "crc32", "adler32", "zlibVersion"):
            assert not re.search(rf" [TU] {re.escape(sym)}$", text, re.M), sym
        # Data symbols too: Z_PREFIX misses z_errmsg (see compile).
        assert not re.search(r" [A-Za-z] z_errmsg$", text, re.M)
        assert "png_z_errmsg" in text
    print("archive symbol audit passed")


def prepare(package):
    package.mkdir(parents=True)
    archive = package / ARCHIVE_NAME
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        upstream(work)
        for name in ("provider.c", "provider.h", "probe.c"):
            shutil.copyfile(HERE / name, work / name)
        gen = str(ROOT / "native-lab/sdk/yni/generate.py")
        run(work, sys.executable, gen, str(HERE / "png.json"), "generated")
        run(work, sys.executable, gen, str(HERE / "png.json"), "generated2")
        for name in ("adapter.c", "adapter.rs", "exports.json"):
            assert (work / "generated" / name).read_bytes() == (
                work / "generated2" / name).read_bytes(), name
        doc = json.loads((HERE / "png.json").read_text(encoding="utf-8"))
        reordered = {k: doc[k] for k in reversed(list(doc))}
        reordered["exports"] = {k: doc["exports"][k]
                                for k in reversed(list(doc["exports"]))}
        (work / "reordered.json").write_text(
            json.dumps(reordered), encoding="utf-8")
        run(work, sys.executable, gen, "reordered.json", "generated3")
        for name in ("adapter.c", "adapter.rs"):
            assert (work / "generated" / name).read_bytes() == (
                work / "generated3" / name).read_bytes(), name
        compile_archive(work, archive)
        interop(work, archive)
        symbol_audit(work, archive)
        descriptor = json.loads((work / "generated/exports.json").read_bytes())
        # libpng's gamma code calls pow/floor: libm on Linux, the
        # MSVC CRT on Windows (ADR-035 system_libraries, bare names).
        descriptor.update(target=TARGET,
                          system_libraries=[] if WIN else ["m"],
                          artifact={"path": ARCHIVE_NAME,
                                    "sha256": hashlib.sha256(
                                        archive.read_bytes()).hexdigest()})
    (package / "native.json").write_text(
        json.dumps(descriptor, sort_keys=True), encoding="utf-8")
    (package / "yom.toml").write_text("""schema_version = 1
[package]
name = "png"
version = "0.1.0"
[native]
descriptor = "native.json"
""", encoding="utf-8")


def consume_wrapper(root, cli, functions, expected):
    # Only the source package has a dependency on the native archive.
    for name, dependency in (("images", "png"), ("viewer", "images")):
        package = root / name
        package.mkdir()
        (package / "yom.toml").write_text(f"""schema_version = 1
[package]
name = "{name}"
version = "0.1.0"
entry = "main.yom"
[dependencies]
{dependency} = {{ path = "../{dependency}" }}
""", encoding="utf-8")
    (root / "images/main.yom").write_text("""import png

pub fn pixels(data: buffer) -> Result[buffer, int]:
    return png.decode(data)
""", encoding="utf-8")
    viewer = root / "viewer"
    checks = "\n".join(f"            assert buffer_get(pixels, {i}) == {byte}"
                       for i, byte in enumerate(expected))
    (viewer / "main.yom").write_text(f"""import images

{functions['rgba2x2']}

{functions['bad_sig']}

fn exercise():
    let data = rgba2x2()
    match images.pixels(data):
        case Result.Ok(pixels):
            assert buffer_len(pixels) == {len(expected)}
{checks}
        case Result.Err(code):
            assert false
    assert buffer_get(data, 0) == 137
    match images.pixels(bad_sig()):
        case Result.Ok(pixels):
            assert false
        case Result.Err(code):
            assert code == 1

fn main():
    let base = live_allocations()
    exercise()
    assert live_allocations() == base
    print("wrapper passed")
""", encoding="utf-8")
    binary = viewer / ("viewer" + EXE)
    run(viewer, str(cli), "check", "main.yom")
    run(viewer, str(cli), "build", "main.yom", "-o", str(binary))
    assert run(viewer, str(binary)).splitlines() == [b"wrapper passed"]
    print("viewer -> images -> archive-only png: RGBA, Err(1), zero live delta")


def consume(root, cli):
    zlib_check = runpy.run_path(str(ROOT / "native-lab/zlib/check.py"))
    zlib_check["prepare"](root / "zlib")
    app = root / "app"
    app.mkdir()
    (app / "yom.toml").write_text("""schema_version = 1
[package]
name = "png_consumer"
version = "0.1.0"
entry = "main.yom"
[dependencies]
png = { path = "../png" }
zlib = { path = "../zlib" }
""", encoding="utf-8")
    fixtures = build_cases()
    cases = {c[0]: c[1] for c in fixtures}
    vectors = {
        "rgba2x2": cases["rgba2x2"],
        "gray3": cases["gray3x1"],
        "pal_trns": cases["pal_trns"],
        "bad_sig": cases["bad_sig"],
        "truncated": cases["truncated"],
        "huge_dims": cases["huge100000"],
    }
    functions = {}
    for name, data in vectors.items():
        lines = [f"fn {name}() -> buffer:", "    let data = buffer_new()"]
        lines.extend(f"    buffer_push(data, {byte})" for byte in data)
        functions[name] = "\n".join(lines + ["    return data"])
    expected = next(c[2][1] for c in fixtures if c[0] == "rgba2x2")
    consume_wrapper(root, cli, functions, expected)
    template = (HERE / "main.yom").read_text(encoding="utf-8")
    source = app / "main.yom"
    source.write_text(template.replace("VECTORS", "\n\n".join(functions.values())),
                      encoding="utf-8")
    binary = app / ("consumer" + EXE)
    run(app, str(cli), "check", "main.yom")
    run(app, str(cli), "build", "main.yom", "-o", str(binary))
    assert run(app, str(binary)).splitlines() == [b"png passed"]
    print("png passed: archive-only Yom decode/dimensions/encode, "
          "errors, coexistence, zero live delta")
    # Contract failure variant (skill pattern).
    call = "remaining_pixels(buffer_len(pixels))"
    text = source.read_text(encoding="utf-8")
    assert text.count(call) == 1
    source.write_text(text.replace(call, "remaining_pixels(16777217)"),
                      encoding="utf-8")
    invalid = app / ("invalid" + EXE)
    run(app, str(cli), "build", "main.yom", "-o", str(invalid))
    failure = subprocess.run([str(invalid)], cwd=app, capture_output=True,
                             timeout=60)
    assert failure.returncode != 0 and not failure.stdout
    assert b"precondition failed in function `remaining_pixels`" \
        in failure.stderr, failure.stderr
    print("contract variant: expected precondition failure verified")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("qualification requires Python assertions")
    metadata = json.loads(run(ROOT, "cargo", "metadata", "--locked",
                              "--no-deps", "--format-version", "1"))
    cli = Path(metadata["target_directory"]) / "debug" / ("yom" + EXE)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        prepare(root / "png")
        consume(root, cli)
