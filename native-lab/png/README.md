# C libpng through YNI

After explicit preparation, the application uses ordinary Yom buffers:

```yom
import png

fn show(data: buffer):
    match png.decode(data):
        case Result.Ok(pixels):
            print(buffer_len(pixels))
        case Result.Err(code):
            print(code)
```

All three operations return `Result[buffer, int]`. Inputs are borrowed
for the call; results own their bytes.

| Operation | Result bytes on success |
|---|---|
| `png.decode(data)` | RGBA8 pixels, row-major, length `width*height*4` |
| `png.dimensions(data)` | exactly 8 bytes: width (u32 LE), then height (u32 LE) |
| `png.encode(pixels, width, height)` | a complete PNG stream |

```yom
fn byte_value(b: u8) -> int:
    var candidate: u8 = 0
    var n = 0
    while candidate != b:
        candidate += 1
        n += 1
    return n

fn u32le(data: buffer, offset: int) -> int:
    return byte_value(buffer_get(data, offset)) + byte_value(buffer_get(data, offset + 1)) * 256 + byte_value(buffer_get(data, offset + 2)) * 65536 + byte_value(buffer_get(data, offset + 3)) * 16777216

fn width_of(raw: buffer) -> int:
    assert buffer_len(raw) == 8
    return u32le(raw, 0)

fn height_of(raw: buffer) -> int:
    assert buffer_len(raw) == 8
    return u32le(raw, 4)
```

These are verbatim from `main.yom`. Yom has no implicit
`u8`-to-`int` conversion, so `byte_value` counts a `u8` candidate
up to each byte (no overflow: the candidate increments only while
unequal to the target).

Decoding is sample-preserving: palette images expand to RGB,
grayscale expands to RGB, missing alpha becomes opaque (255),
16-bit samples keep their high byte, and colour bytes of fully
transparent pixels are preserved (no premultiplication, no gamma or
colour-space conversion - pixel values are the PNG samples
themselves, expanded). Encoding writes 8-bit RGBA PNGs with no
ancillary chunks; encoded bytes are not promised byte-stable across
libpng/zlib versions - compare by decoding.

| Error | Meaning |
|---|---|
| `1` | Invalid input: bad signature, truncated/corrupt/CRC-failed stream, trailing bytes after IEND (decode), zero dimension, encode `width`/`height` < 1, or pixel length != `width*height*4`. In decode this also covers allocation failure inside libpng ("undecodable under package limits"). |
| `2` | Range/capacity: decoded pixels exceed 16,777,216 bytes, encoded PNG exceeds 16,777,216 bytes, encode dimension > 4,294,967,295, or input length > 9,223,372,036,854,775,807. |
| `3` | Provider/protocol failure (creation failure, write-side libpng errors after validation, internal inconsistencies). |

Limits and policies, stated plainly:

- Output cap is 16 MiB per call (the YNI schema maximum): at most
  4,194,304 RGBA pixels (e.g. 2048x2048). Most phone photos exceed
  this; raising it needs a schema change.
- `png.dimensions` reports any spec-valid size up to 2,147,483,647
  per axis, including sizes `decode` then rejects with `Err(2)`.
  It reads only the header: a truncated IDAT still yields its size.
- Chunk policy: only IHDR, PLTE, tRNS, IDAT and IEND are processed.
  Every ancillary chunk is skipped without storage or
  decompression; unknown critical chunks are rejected (`Err(1)`),
  as the PNG specification requires. APNG files decode as their
  static default image. Ancillary CRC errors warn-and-discard in
  libpng; critical-chunk CRC errors are `Err(1)`.
- `decode` is strict about the end of the stream: bytes after IEND
  are `Err(1)`, mirroring the zlib package's one-stream strictness.

## Preparation and qualification

From the isolated remote project:

```text
rbuild cargo build --locked -p yom-cli
rbuild python3 native-lab/png/check.py
```

`check.py` downloads the pinned distributions and verifies their
digests (including rejecting deliberately damaged copies) before
unpacking selected files only:

- libpng 1.6.59 (`libpng-1.6.59.tar.gz`, SHA-256
  `86a3e4b501f7f50e392c4e456ea158893e9a595b1c63eb88c7bb9f6cf8772dad`,
  from libpng.org's official download links). Upstream files are
  unmodified. The build copies upstream's own generated
  `scripts/pnglibconf.h.prebuilt` verbatim and compiles the 15
  upstream units listed in its `scripts/makefile.std`, with hardware
  optimization objects disabled via upstream's documented
  `PNG_*_OPT=0` switches.
- zlib 1.4 (`zlib-1.4.tar.gz`, SHA-256
  `02dd159783677a749c04adbdd02b55b8a2bcc7e054f51b76b549199a916ad584`,
  the same pin as the YNI zlib package), compiled with zlib's own
  `-DZ_PREFIX` switch so its symbols are `z_*`, plus an explicit
  `-Dz_errmsg=png_z_errmsg` rename (the one data symbol
  `Z_PREFIX` misses - found by the coexistence link): a program
  may link the `png` and `zlib` packages together without duplicate
  symbols, and the two packages' zlib copies can never cross-bind.
  No host
  libz is used on either platform (`system_libraries` is empty on
  Windows and `["m"]` on Linux, for libpng's `pow`/`floor`).
  A future second `Z_PREFIX` consumer must reuse this archive
  rather than compile its own prefixed copy.

Licence texts for both libraries are checked in under `upstream/`
and verified byte-for-byte against the pinned tarballs during
preparation; a real distribution must bundle them with the package
products (libpng: PNG Reference Library License version 2; zlib:
zlib License, Copyright 1995-2026 Jean-loup Gailly and Mark Adler).

The SDK generates the C adapter from `png.json` (schema 3);
`provider.h` maps the adapter's short names to private
`package_png_*` functions, leaving upstream names intact.
`check.py` generates the adapter twice (and once from a
key-reordered declaration) and byte-compares, compiles libpng +
prefixed zlib + provider + adapter into one archive with
`cc`/`ar` or MSVC `cl`/`lib`, audits the archive symbols,
exercises the raw ABI against independently constructed PNG
fixtures (including an ASan/LSan leak stress on Linux), then
removes the build tree and builds/runs Yom consumers against only
the archive, `native.json` and `yom.toml` - including one binary
that imports both `png` and `zlib`. `main.yom` is a template: the
harness inserts buffer constructors for the reference fixtures.
`live_allocations()` tracks Yom owners after cleanup, not libpng's
internal allocations. These checks qualify temporary host
packages, not a release.
