# PNG package interface proposal (PNG-01)

Status: **ACCEPT WITH CONDITIONS (C1-C9) at independent re-review;
conditions folded into this revision.** No provider code is
committed with this proposal. The B5 spike gate below may now run;
full implementation follows a passing spike.

This document follows `.agents/skills/yom-yni/mapping.md`. Verified
facts were checked against the pinned upstream sources (libpng
v1.6.59 tag tree, read file-by-file as cited) and against this
repository; assumptions are labelled A1-A5.

## User operation

An ordinary Yom programmer imports `png`, decodes PNG bytes held in a
`buffer` to RGBA pixels plus dimensions, asks only for dimensions, or
encodes RGBA pixels back to PNG bytes. No C type, pointer, allocator,
callback, linker argument or zlib detail appears in Yom code.

```yom
import png

fn show(data: buffer):
    match png.dimensions(data):
        case Result.Ok(size):
            print(size.width)
            print(size.height)
        case Result.Err(code):
            print(code)

fn round_trip(data: buffer):
    match png.decode(data):
        case Result.Ok(image):
            # image.width, image.height: int
            # image.pixels: buffer, row-major RGBA8, len == w*h*4
            match png.encode(image.pixels, image.width, image.height):
                case Result.Ok(encoded):
                    print(buffer_len(encoded))
                case Result.Err(code):
                    print(code)
        case Result.Err(code):
            print(code)
```

## Mapping worksheet

```text
Package/version and user operation:
  png 0.1.0 (Yom wrapper package) over png_native 0.1.0 (YNI native
  package). Operations: decode PNG buffer -> rows of RGBA8 pixels with
  dimensions; dimensions(PNG buffer) -> width/height; encode RGBA8
  pixels -> PNG buffer.
Yom import, call, signature and example success/error:
  import png
  png.decode(data: buffer) -> Result[Image, int]
  png.dimensions(data: buffer) -> Result[Size, int]
  png.encode(pixels: buffer, width: int, height: int) -> Result[buffer, int]
  Image { width: int, height: int, pixels: buffer }  (invariants:
    width >= 1, height >= 1 ONLY - SPIKE FINDING: a buffer_len(...)
    conjunct is rejected by invariant purity (E2020) and predicate
    helpers cannot take buffers or do arithmetic (CONTRACTS.md
    checked-predicate rules), so the exact-length property is
    enforced procedurally: decode() verifies it before construction
    (Err(3)) and encode() re-validates per call in the provider
    (Err(1)). A hand-constructed inconsistent Image is therefore a
    recoverable encode error, never memory-unsafe. Recorded as
    skill-report limitation L5.)
  Size  { width: int, height: int }                  (invariants: w,h >= 1)
  Errors are recoverable Result.Err(code), never contract aborts; see
  the error table below. The illustrative png.decode(data) shape and
  png.encode(pixels, width, height) are preserved exactly.
Upstream repository, release URL, revision, checksum and verification:
  libpng: pnggroup/libpng (GitHub mirror of the official sources),
  release v1.6.59 (2026-09-28), signed tag commit
  cd952f49f95bb27154ae77dbb103032d95f6e580. Preparer URL (official
  distribution channel linked from libpng.org):
  https://download.sourceforge.net/libpng/libpng-1.6.59.tar.gz
  SHA-256 86a3e4b501f7f50e392c4e456ea158893e9a595b1c63eb88c7bb9f6cf8772dad
  (libpng.org "Current version" page checksums, which list this exact
  file; the digest is the anchor - a GitHub tag signature is provenance
  colour, not the verification mechanism). The preparer verifies the
  digest, including rejecting a deliberately damaged copy, before
  extraction. NOTE (verified 2026-12-30): the GitHub release carries
  no file assets (only auto-generated source archives), so the
  SourceForge distribution above is the pinned input, not a GitHub
  release asset.
  zlib: https://github.com/madler/zlib/releases/download/v1.4/zlib-1.4.tar.gz
  SHA-256 02dd159783677a749c04adbdd02b55b8a2bcc7e054f51b76b549199a916ad584
  (the existing YNI-05 pin, native-lab/zlib/check.py).
  1.6.59 is the latest 1.6.x release at pin time; pinning the newest
  patch release is deliberate for a decoder of untrusted input.
  (CVE identifiers: not relied on; the digest + pinned version are.)
Maintenance status, alternatives and reason for this binding:
  VERIFIED: libpng 1.6.x is the maintained production series (2.0 in
  development, not released). It is the canonical PNG reference
  library. Alternatives: (a) libpng simplified API - REJECTED (below);
  (b) rewriting a PNG codec - forbidden by the assignment and the
  skill; (c) system libpng - rejected: host-dependent version, and
  Windows MSVC has no standard system libpng.
License(s), changes, redistributable files and notices per host:
  libpng: PNG Reference Library License version 2 (LICENSE in the
  pinned tarball; copyright notices in png.h). zlib: zlib License
  (LICENSE in zlib-1.4.tar.gz). Both LICENSE texts are checked into
  native-lab/png/upstream/ with their digests recorded in
  native-lab/png/README.md; the archive-only qualification consumer
  directories exclude them (lab precedent, native-lab/zlib/README.md:
  "retain their notices in source distributions"), and gap G5 records
  the Lead decision needed before any real distribution.
  Changes to upstream sources: NONE to .c/.h logic. Build-time only,
  all upstream-documented: (1) scripts/pnglibconf.h.prebuilt copied
  verbatim to pnglibconf.h (the INSTALL section III simple-build
  recipe); (2) hardware-optimization implementations disabled with
  -DPNG_INTEL_SSE_OPT=0 -DPNG_ARM_NEON_OPT=0 -DPNG_MIPS_MSA_OPT=0
  -DPNG_POWERPC_VSX_OPT=0 -DPNG_RISCV_RVV_OPT=0 (makefile.std NOHWOPT)
  as command-line defines - these do not edit the prebuilt header,
  they override its PNG_*_API_SUPPORTED selections at compile time
  exactly as makefile.std does; (3) zlib compiled with -DZ_PREFIX
  (zconf.h's own switch) and libpng compiled with the same define.
Provider revision, lockfile/digest, features, toolchain and flags:
  Provider files in this directory at the reviewed commit; no Cargo
  dependency and no lockfile. Recipes (verified flags in M2 table
  below). Generated adapter.c is compiled; adapter.rs is generated
  only for determinism comparison, never compiled (one adapter rule).
Export -> exact upstream declaration(s), source links and prerequisites:
  Native package png_native, schema 3 (ADR-038), three exports.
  Provider functions are package-prefixed (YNI-05 pattern):
  package_png_decode, package_png_dimensions, package_png_encode,
  mapped in provider.h under the ZLIB-style implementation guard;
  provider.h includes only <stdint.h> (never png.h/zlib.h, so no type
  renaming can leak into the generated adapter translation unit).
  Exact C prototypes (schema-3 tail per ADR-038):
    int32_t package_png_decode(const uint8_t *src, uint64_t len,
        uint8_t *dst, uint64_t cap, uint64_t *written);
    int32_t package_png_dimensions(const uint8_t *src, uint64_t len,
        uint8_t *dst, uint64_t cap, uint64_t *written);
    int32_t package_png_encode(const uint8_t *src, uint64_t len,
        int64_t width, int64_t height,
        uint8_t *dst, uint64_t cap, uint64_t *written);
  * decode(buffer) -> buffer, capacity 16777216.
    Low-level sequential API with an in-memory read callback
    (provider-internal only). Sequence, verified against png.h/pngread.c
    1.6.59: png_create_read_struct(PNG_LIBPNG_VER_STRING, state,
    err_fn, warn_fn); png_create_info_struct; establish setjmp (B4);
    png_set_sig_bytes(png_ptr, 8) after the provider's own
    png_sig_cmp check; png_set_read_fn; png_set_chunk_malloc_max(
    png_ptr, 1048576); png_set_user_limits(png_ptr, 2147483647,
    2147483647); png_set_keep_unknown_chunks(png_ptr,
    PNG_HANDLE_CHUNK_NEVER, NULL, -1); png_read_info;
    png_get_IHDR -> w,h; OVERFLOW-SAFE capacity check (B2);
    png_set_expand; png_set_strip_16; png_set_gray_to_rgb;
    png_set_add_alpha(png_ptr, 0xff, PNG_FILLER_AFTER);
    png_set_interlace_handling (returns passes, B1);
    png_read_update_info; verify png_get_rowbytes == w*4 (else 3);
    for pass in passes: for row in height: png_read_row(png_ptr,
    dst + row*(w*4), NULL); png_read_end; require reader offset ==
    input length (else 1); single cleanup exit.
  * dimensions(buffer) -> buffer, capacity 8.
    Signature check, create/setjmp, then explicitly
    png_set_chunk_malloc_max(png_ptr, 1048576),
    png_set_user_limits(png_ptr, 2147483647, 2147483647),
    png_set_keep_unknown_chunks(png_ptr, PNG_HANDLE_CHUNK_NEVER,
    NULL, -1); png_read_info, png_get_IHDR, w/h >= 1 else 1, write w,h as
    little-endian uint32. No IDAT pixel data is read; trailing bytes
    after the first IDAT are not examined (documented asymmetry).
  * encode(buffer,int,int) -> buffer, capacity 16777216.
    png_create_write_struct(state, err_fn, warn_fn);
    png_create_info_struct; setjmp; png_set_write_fn(state,
    write_fn, flush_noop); validation order (B2/B6); narrowing guard
    w,h <= UINT32_MAX before png_set_IHDR(png_ptr, info_ptr, w, h, 8,
    PNG_COLOR_TYPE_RGBA, PNG_INTERLACE_NONE,
    PNG_COMPRESSION_TYPE_DEFAULT, PNG_FILTER_TYPE_DEFAULT);
    png_write_info; png_write_row per row; png_write_end; overflow
    flag -> 2; single cleanup exit.
  The Yom wrapper (png.yom) is specified algorithmically below.
Schema, ABI major, symbol, ordered profile, result and byte limit/rationale:
  Schema 3, abi_major 1, ownership read_call_only, panic abort
  (native-lab/sdk/yni/generate.py policies). Symbols
  yni3_png_native_v1_decode / _dimensions / _encode.
  decode:     profile ["buffer"],             result buffer, cap 16777216
  dimensions: profile ["buffer"],             result buffer, cap 8
  encode:     profile ["buffer","int","int"], result buffer, cap 16777216
  Rationale: 16777216 is the schema maximum: 4194304 RGBA8 pixels
  (e.g. 2048x2048) or a PNG encoding thereof. This is a real
  limitation - most phone photos exceed 4.2 MP - and is documented as
  such; raising it needs a schema change (gap G1 family). The runtime
  allocates/initializes the declared scratch per call (ADR-038).
  8 bytes is exactly two uint32 dimensions.
Each input: units, encoding, NUL policy, range before conversion, aliasing:
  decode/dimensions input: one PNG byte stream in a Yom buffer;
  arbitrary bytes including NUL (buffer profile). Read-only for the
  call; may overlap other inputs; never retained, mutated or freed by
  the provider. Length > INT64_MAX is rejected by the generated
  adapter (2) before the provider; the provider re-checks it first.
  encode pixels: RGBA8, 4 bytes/pixel, row-major, no padding.
  width/height: Yom int (int64_t) pixels; checked <1, then exact
  length, then >UINT32_MAX, all before narrowing (B2 order).
  Expected pixel length is computed overflow-safely, division-first:
  after the <1 check, if width > (UINT64_MAX/4)/height the length
  cannot match any resident buffer, reported as 1 (length mismatch).
  (Writing UINT64_MAX/(4*height) would itself wrap for height >
  2^62-1 - condition C1.)
Output: owner, initialization, empty value, overflow detection:
  Runtime-owned initialized scratch; provider writes exactly the
  reported prefix. Success is never empty (decode >= 4 bytes,
  dimensions == 8, encode is a complete PNG stream). Decode overflow
  is detected from IHDR before png_read_update_info allocates row
  buffers: if w > (cap/4) / h (division-first, w,h up to 2^31-1, no
  overflow) -> 2. Encode overflow is detected by the bounded writer
  (discard + flag; optionally abort on first overflow via state -
  either is correct, discard-and-continue is the specified default
  because it never longjmps from inside a libpng write callback).
  On every failure the adapter leaves the caller's length slot
  untouched and Yom never reads scratch.
Resources: acquire -> release on success, early failure and cleanup failure:
  See B4 specification below. Summary: one heap provider state;
  create-failure (NULL) -> 3 before any setjmp exists; single
  cleanup exit destroys png/info structs exactly once on success,
  provider-detected failure and error-handler path; state freed
  after destroy. No fd, thread, callback registration or global.
External effects, time bound, call count, redirects/retries, thread assumptions:
  None. No I/O: callbacks touch only caller buffer/scratch. libpng
  warnings are swallowed (no-op warn_fn; nothing to stderr). One
  provider call per native Yom call; wrapper decode = dimensions +
  decode native calls over the same immutable buffer (documented,
  no TOCTOU). No retries/resizing probes. All state is per-call, so
  the provider is reentrant; Yom execution here is single-threaded.
Upstream return/exception -> exact Yom Result for every case:
  Status 1 (invalid input / undecodable under limits):
   - len < 8 or png_sig_cmp != 0 (provider pre-check).
   - Any libpng png_error during png_read_info, png_read_update_info,
     png_read_row, png_read_end (decode/dimensions): corrupt or
     truncated IDAT, critical-chunk CRC failure, zero/invalid IHDR
     fields rejected by libpng, missing PLTE/IEND, reader EOF.
   - Trailing bytes after IEND (decode only; offset != len).
   - Zero width/height observed via png_get_IHDR (defensive; libpng
     normally errors first).
   - encode: width < 1 or height < 1; pixel length != w*h*4
     (including the unrepresentable-product case).
  Status 2 (range/capacity):
   - decode: w*h*4 > capacity (division-first check, B2). Note the
     precedence pair: an over-capacity image with corrupt IDAT
     reports 2, because the IHDR check runs before any IDAT decode.
   - encode: width > UINT32_MAX or height > UINT32_MAX (after the
     length check passes); encoded output exceeds capacity.
   - Input length > INT64_MAX (adapter, before provider).
  Status 3 (provider/protocol failure):
   - png_create_read/write_struct or png_create_info_struct NULL;
     provider state malloc NULL.
   - png_get_IHDR returns 0 after a successful png_read_info
     (protocol inconsistency; unreachable if libpng behaved).
   - decode: png_get_rowbytes != w*4 after png_read_update_info.
   - encode: any libpng png_error after validation (png_set_IHDR,
     png_write_info/row/end) except writer-overflow (2). Encode
     errors are therefore 3, decode longjmp errors are 1: libpng
     merges data and allocation failures into one error channel (no
     string matching on messages - B6), and the split reflects which
     side's input was already validated.
   - Wrapper-generated: dimensions result length != 8; dimensions
     value < 1; decode pixel length not exactly w*h*4 (checked
     division-first, B5).
  Validation precedence (encode, first failure wins):
  (0) adapter guard: pixel-buffer length > INT64_MAX -> 2 (generated
  adapter, before the provider runs - same as decode);
  (i) w<1 or h<1 -> 1; (ii) len != w*h*4 -> 1; (iii) w or h >
  UINT32_MAX -> 2; (iv) writer overflow -> 2; (v) other libpng
  write error -> 3. (Decode precedence: adapter length guard (2),
  signature (1), libpng header errors (1), capacity (2), row/end
  errors (1), trailing-bytes (1).)
  Warnings (incl. ancillary CRC warnings under libpng defaults) are
  ignored; with the keep-unknown setting below, ancillary chunks
  other than PLTE/tRNS are skipped wholesale (CRC still computed by
  png_crc_finish in png_handle_unknown), so their CRC errors surface
  as warnings (ancillary default) and the chunk is discarded.
Contract obligations, pure predicates and checks retained:
  No contract clause removed or weakened. Wrapper structs carry the
  invariants above (gated by the B5 spike). The consumer example uses
  an ordinary Yom helper with requires/ensures over integers only.
  Recoverable input problems are Result errors, not aborts. Provider
  checks (signature, bounds, exact-length, destroy-on-error) stay in
  C; tests do not prove them (docs/CONTRACTS.md, ADR-002).
Independent oracle, boundary fixtures and expected outcomes:
  See the fixture table after this worksheet. Fixtures are built
  byte-by-byte in check.py (signature/IHDR/PLTE/tRNS/IDAT/IEND/CRC,
  Python zlib for IDAT) - test-side construction only; the package
  uses libpng for all PNG/zlib work. Expected RGBA bytes are known
  from constructed samples. Large cases (16 MiB) go through the raw
  ABI probe, not per-byte generated Yom.
Open questions, reviewer, verdict and reviewed revision:
  Review 1 (ses_d3721ddccffeZW4BlSGBGnLdKz): CHANGES_REQUESTED -
  findings B1-B6, M1-M3, O1-O4. This revision addresses all of them;
  re-review pending. Q1/Q2/Q5 answers are recorded under
  "Decisions" below (reviewer recommendations adopted; Lead may
  overturn, which would reopen the affected sections).
```

## Decisions (adopting review 1; Q1, Q2, Q4, Q5)

- Q1: two-package wrapper is within bounds (schema 3 + ordinary Yom
  source package + ADR-034 transitive imports; no compiler/SDK/spec
  change), **gated on the B5 spike**. If the spike fails, work returns
  to the Lead; it does not silently degrade to a bytes-level API.
- Q2/B2: the 8192 cap is dropped. `dimensions` reports any valid IHDR
  size (zero -> 1). `decode` enforces only `w*h*4 <= 16777216`.
  `encode` has no pixel-product cap. Error precedence as tabled.
  Consequence: `dimensions` Ok + `decode` Err(2) for huge-but-valid
  images is intentional and documented.
- Q4: strict trailing-byte rejection for `decode` (mirrors YNI-05
  one-stream strictness). `dimensions` ignores everything after the
  first IDAT header by design.
- Q5: a new branch-scoped workflow `.github/workflows/ni-png-libpng.yml`
  (branch `ni/png-libpng`, paths `native-lab/png/**` + the workflow
  itself) running the same check on both hosts. Shared
  `ni-compiler.yml` is **not** modified (gap G3 for the Lead).

## B1: interlace

`png_set_interlace_handling(png_ptr)` is called before
`png_read_update_info` (png.h 1.6.59: "MUST be called before
png_read_update_info ... it is still necessary to call png_read_row
png_get_image_height times for each pass"). The provider loops
`passes * height` row reads into the same destination rows; later
passes overwrite earlier pass contributions (same pattern as
`png_read_image` in pngread.c). Mandatory fixtures: interlaced RGB8
and interlaced palette+tRNS with asymmetric dimensions (5x3), so
pass-order/transposition errors are visible.

## B2: budgets (replacing the 8192 cap)

Three distinct budgets, no shared cap:
- `dimensions` output: 8 bytes fixed. Accepts w,h in 1..2^31-1
  (libpng's png_get_uint_31 already rejects larger). To make that
  true, the provider calls `png_set_user_limits(png_ptr,
  2147483647, 2147483647)` - the prebuilt default (1,000,000) would
  otherwise make png_handle_IHDR error on spec-valid huge images.
- `decode` output: capacity 16777216 bytes of RGBA. Check after
  png_read_info, before transforms/update_info allocate row buffers:
  `if (w > (cap/4) / h) -> 2` (h >= 1 proven by IHDR validation;
  division-first so w,h up to 2^31-1 cannot overflow). Post-check,
  w <= 4194304 and rowbytes = w*4 <= cap fits size_t everywhere.
- `encode` output: capacity 16777216 bytes of PNG. Input pixels are
  the caller's own resident buffer (already allocated by Yom), so no
  product cap is needed for safety; the writer bound is the budget.
  The u32 narrowing guard exists because png_set_IHDR takes
  png_uint_32.

## B3: allocation audit (pinned 1.6.59 source) and bounds

Allocations reachable during png_read_info *before* the decode
capacity check, audited in pngrutil.c/pngset.c/pngread.c:
- png_struct + info_struct: fixed size.
- Chunk keep-list: `png_set_keep_unknown_chunks(png_ptr,
  PNG_HANDLE_CHUNK_NEVER, NULL, -1)` (pngset.c) puts every known
  ancillary chunk except IHDR/PLTE/tRNS/IDAT/IEND (bKGD, cHRM, cICP,
  cLLI, eXIf, gAMA, hIST, iCCP, iTXt, mDCV, oFFs, pCAL, pHYs, sBIT,
  sPLT, sTER, sRGB, tEXt, tIME, zTXt) on the ignore list, and sets
  the unknown-chunk default to NEVER. Verified dispatch in
  png_read_info (pngread.c): chunks with unknown-handling != 0 go to
  png_handle_unknown and never reach their known handlers - so iCCP
  profile decompression/storage, zTXt/iTXt decompression, text
  storage and sPLT storage **do not run at all** in this provider.
  png_handle_unknown with NEVER discards via png_crc_finish in fixed
  1024-byte stack steps (png_crc_finish_critical). This is the same
  mechanism libpng's own simplified reader uses
  (png_image_skip_unused_chunks calls the identical API).
  Documented deviation: unknown *critical* chunks are likewise
  discarded rather than rejected (libpng default for NEVER; their
  CRC is still computed by png_crc_finish, and a CRC mismatch on a
  critical chunk surfaces as a chunk error under libpng's
  critical-CRC default, i.e. decode Err(1) - the discard policy
  applies to well-formed unknown chunks); the README states the
  package's chunk policy plainly. No allocation occurs for IDAT
  during png_read_info: it breaks at the first IDAT header
  (pngread.c dispatch) without reading IDAT data.
- PLTE: transient storage bounded by 768 bytes (png_handle_PLTE
  validates length <= 3*256 first; a PLTE in a non-palette image
  runs the same bounded handler and is benign-errored/discarded),
  then two 768-byte palette copies (png_set_PLTE) - fixed bound,
  regardless of mechanism details.
- tRNS: two 256-byte copies - fixed.
- png_read_buffer (the only path that allocates chunk-sized buffers,
  pngrutil.c) returns NULL when requested > png_chunk_max(), i.e.
  user_chunk_malloc_max. With the ignore list its decompression
  callers are unreachable for ancillary chunks; belt-and-braces the
  provider sets `png_set_chunk_malloc_max(png_ptr, 1048576)` before
  png_read_info (still >> PLTE/tRNS needs, caps any future path).
  png_decompress_chunk likewise caps at png_chunk_max.
  Row-phase audit (condition C2, verified in png_read_IDAT_data,
  pngrutil.c): the IDAT input buffer request is
  min(IDAT_read_size=PNG_ZBUF_SIZE=8192, png_chunk_max, remaining
  idat_size) - never above 8192 bytes, so the 1 MiB chunk cap cannot
  spuriously fail wide or large-single-IDAT images. (Fixture 41
  still pins a large single-IDAT decode behaviourally.) The
  progressive reader (pngpread) is not used: the provider only calls
  the sequential API, so pngpread.o stays unpulled from the archive.
- Cumulative-count attack surface that remains: number of chunks is
  bounded by input length (each chunk costs >= 12 resident bytes) and
  per-chunk work for ignored chunks is O(chunk length) streaming -
  no per-chunk allocation accumulates.
Row phase (after capacity check): row buffers sized by the checked
rowbytes (<= 16 MiB), zlib window 32 KiB fixed. Encode phase: libpng
allocates row/zlib buffers proportional to the *already resident*
input row width; output goes to the bounded writer.
Post-IDAT phase (png_read_end, condition C2): the same keep-list
dispatch applies (pngread.c png_read_end): ignored chunks are
discarded in fixed-size steps, remaining IDAT bytes are inflated
through a fixed 1024-byte tmpbuf (bounded memory, CPU proportional
to input), and post-IDAT PLTE/tRNS handlers run bounded as above
(errors there are decode Err(1) via the error handler).
Rewritten bounded-memory claim: "Allocations before the capacity
check are fixed-size (structs, 20-entry keep list, <= 2 KiB palette/
transparency copies) plus one chunk buffer capped at 1 MiB; the
IHDR-bomb case (2^31-1 x 2^31-1 header) costs one header parse.
Post-check decode allocations are proportional to the checked
rowbytes (<= 16 MiB)."

## B4: setjmp / cleanup specification

One heap-allocated provider state struct per call (malloc before
create; NULL -> 3; freed after destroy). Fields: `active` (int),
`failed` (int), reader {src,len,offset} or writer {dst,cap,used,
overflow}. error_fn retrieves the state via
png_get_error_ptr(png_ptr), records failed=1; if active,
png_longjmp; if !active, returns - and it is png_error itself that
then longjmps (into libpng's temporary create_jmp_buf during the
create phase - verified in png.c png_create_png_struct, which
installs its own setjmp and allocates with png_malloc_warn,
returning NULL on failure; png_create_info_struct likewise uses
png_malloc_base and returns NULL). Sequence:
  1. state = malloc; zero; active=0.
  2. png_ptr = png_create_*_struct(PNG_LIBPNG_VER_STRING, state,
     png_err, png_warn); NULL -> {free(state); return 3;}
  3. info_ptr = png_create_info_struct(png_ptr); NULL ->
     {png_destroy_*_struct(&png_ptr,NULL,NULL); free(state);
     return 3;}  (no libpng error-capable call yet)
  4. state->active = 1;
     if (setjmp(png_jmpbuf(png_ptr))) { status = state->failed ?
       decode:1 / encode: writer.overflow ? 2 : 3; goto cleanup; }
     ... all remaining libpng calls inside the guarded region ...
     status = success or provider-detected 1/2/3;
  cleanup (single exit):
     state->active = 0;
     png_destroy_*_struct(&png_ptr, &info_ptr, NULL);  // exactly once
     free(state);
     if (status == 0) *written = ... (only on success);
     return status;
Notes: png_ptr/info_ptr/state are assigned before setjmp and never
modified between setjmp and a possible longjmp except through the
state pointer (heap, so not subject to indeterminate-automatic
rules); width/height locals are written after setjmp but only read
on the success path (a longjmp goes to cleanup, which does not read
them); `status` is assigned after the setjmp return in both paths.
Destroy safety rests solely on the default allocator free() never
erroring (no custom png_malloc/png_free functions are installed,
and png_free with the default allocator cannot png_error): with
active=0 a hypothetical png_error inside destroy would still
longjmp via png_error's own mechanism, so the design does not rely
on the flag for destroy safety, only on that allocator fact.
Reader EOF: read_fn calls png_error(png_ptr,
"truncated PNG") when offset==len but more is requested -> error_fn
-> decode status 1. Writer: never calls png_error; overflow is a
flag read at cleanup (2), so no longjmp originates in a callback
except the reader's EOF error, which is the canonical libpng
pattern (cf. png_image_memory_read in pngread.c).

## B5: wrapper algorithms, manifests, spike gate

Native package manifest (native-lab/png/png_native/yom.toml):
schema_version=1, [package] name="png_native" version="0.1.0",
[native] descriptor="native.json" (no entry).
Wrapper package manifest (native-lab/png/png/yom.toml):
schema_version=1, [package] name="png" version="0.1.0",
entry="png.yom", [dependencies] png_native={path="../png_native"}.
Consumer tree (temp, archive-only): app/yom.toml depends only on
png={path="../png"}; png/ contains exactly {yom.toml, png.yom};
png_native/ contains exactly {yom.toml, native.json, <archive>}.

Wrapper (png/png.yom) algorithms:
- `byte_value(b: u8) -> int`: u8-counter widening loop (Yom has no
  implicit u8->int conversion; buffer_get returns u8):
  candidate:u8=0, n:int=0; while candidate != b { candidate+=1;
  n+=1 }; return n. (No overflow: candidate only increments while
  != b, so it reaches b <= 255 at most.) `u32le(data, off)` sums
  byte_value(buffer_get(data,off+i)) * 256^i for i in 0..3.
- `dimensions(data)`: match png_native.dimensions(data): Ok(raw)
  -> FIRST check buffer_len(raw) != 8 => Err(3) (sequentially, before
  any buffer_get - an out-of-range buffer_get would trap, not
  return); only then read w=u32le(raw,0), h=u32le(raw,4);
  w<1 or h<1 => Err(3); else Ok(Size{w,h});
  Err(code) -> Err(code) unchanged.
- `decode(data)`: match dimensions(data): Err(code) -> Err(code)
  (short-circuit; code wins over any later decode error - stated
  precedence); Ok(size) -> match png_native.decode(data): Ok(px)
  -> division-first exact check: len%4==0 and (len/4)/w == h and
  (len/4)%w==0 using int arithmetic on len<=16777216, w,h>=1 (no
  overflow possible; w > len/4 is caught by the quotient check) -
  mismatch => Err(3); Ok(Image{w,h,px}); Err(code) -> Err(code).
- `encode(pixels,w,h)`: single forwarding call to
  png_native.encode - the provider is the sole validation source;
  the wrapper adds no rules of its own.
- Struct invariants: width/height >= 1 only. SPIKE RESULT: an
  invariant conjunct calling buffer_len(self.pixels) is rejected
  (E2020, "invariant expressions must be pure; calls are not
  allowed in invariants", rbuild job 20261230T214634Z-d7e51d14210f),
  and checked predicate helpers cannot accept buffers, call
  builtins, or do arithmetic - so the pixel-length property cannot
  be an invariant in current Yom. It is enforced by decode()
  procedurally (exact_length check -> Err(3)) and by encode() in
  the provider (-> Err(1)); see limitation L5 in SKILL-REPORT.md.

SPIKE GATE (before full provider implementation): a minimal stub
native provider (fixed 300x1 pattern image; dimensions/decode/
encode coherent stubs) compiled through the real pipeline - the
deterministic generator's adapter.c plus the stub provider compiled
into a genuine source-free png_native archive (native.json + archive
+ yom.toml), NOT a hand-written Yom stand-in - + the real wrapper +
a consumer exercising
cross-package Result[Image,int] construction/match/field access,
u8 widening on values > 255 (width 300 => bytes 44,1,0,0), forwarded
and discarded results, and archive-only two-package layout - run
remotely via rbuild on Linux. If any element fails, implementation
stops and returns to the Lead with the failure; the bytes-level
fallback is NOT adopted silently. (Windows proof comes with the
full check; the spike gates language mechanics, which are shared.)

## B6: error mapping (no string matching)

Adopted the reviewer's preferred option: no message-string matching
(A3 withdrawn). png_malloc's exact "Out of memory" text was verified
in pngmem.c but is deliberately not used. Classification: decode
longjmp errors -> 1 ("undecodable input under package limits",
including allocation failure inside decode); encode longjmp errors
after validation -> 3, except writer overflow flag -> 2; create
NULL -> 3 both sides; rowbytes mismatch -> 3. Complete case table in
the worksheet above (update_info, set_IHDR, reader-EOF, flush all
classified: update_info failure is a decode longjmp -> 1;
png_set_IHDR/write failures are encode longjmps -> 3; flush is a
no-op that cannot fail). Precedence fixtures added below.

## M1: provider.h

As tabled in the worksheet: only <stdint.h>, three exact
prototypes, implementation-guarded macros
decode->package_png_decode etc. (mirroring native-lab/zlib/
provider.h). encode's argument order in C is (src,len,width,height,
dst,cap,written) matching the generated adapter's expansion of
profile ["buffer","int","int"] (generate.py c_adapter: buffer
expands to ptr+len, ints pass through, tail appended).

## M2: build recipe

Exact preparer URL + digest + allowlist in the worksheet. Member
allowlist (regular files only, by basename pattern like YNI-05):
libpng-1.6.59/{png.h,pngconf.h,pnglibconf.h.prebuilt,LICENSE,
pngpriv.h,pngstruct.h,pnginfo.h,
pngdebug.h} + the 15 units from scripts/makefile.std OBJS:
png pngerror pngget pngmem pngpread pngread pngrio pngrtran
pngrutil pngset pngtrans pngwio pngwrite pngwtran pngwutil (.c).
zlib: zlib.h zconf.h LICENSE + adler32 compress crc32 deflate
inflate inftrees inffast trees zutil (.c) (YNI-05 SOURCES).
Damaged-digest rejection self-test mirrors YNI-05 verify().
Recipe table (per host):
  TU class        | Linux gcc                              | Windows MSVC
  upstream units  | cc -std=c11 -O2 -DZ_PREFIX -D<option=0> | cl /nologo /std:c11 /MD /O2 /DZ_PREFIX /D<option=0>
  provider/adapter| cc -std=c11 -Wall -Wextra               | cl /nologo /std:c11 /MD /W4 /WX
                  |   -Wstrict-prototypes -Werror          |   /w14255
  probe           | (same as provider)                     | (same as provider)
  archive         | ar rcs                                   | lib /OUT:
  Defines on upstream compile only: Z_PREFIX (both), ZLIB_CONST,
  PNG_INTEL_SSE_OPT=0 PNG_ARM_NEON_OPT=0 PNG_MIPS_MSA_OPT=0
  PNG_POWERPC_VSX_OPT=0 PNG_RISCV_RVV_OPT=0, -I. (include dir).
  Provider/adapter compile with -DZ_PREFIX too for consistency
  (provider.c includes png.h; macros must match the png.h the
  library was built with - harmless because png.h does not expose
  zlib types in the declarations the provider uses, verified) -
  correction to the first draft either way is compile-checked by
  the strict flags. LICENSE files are copied into the work dir and
  their texts checked into native-lab/png/upstream/ (see above).

## M3: fixture table (expected outcome per case)

Raw-ABI probe cases (generated symbols; sentinel = UINT64_MAX
untouched on every failure; wrong-capacity/null handled by the
generated adapter - covered by SDK check suite pattern):
 1. RGBA8 2x2 [(255,0,0,255),(0,255,0,128),(0,0,255,0),(10,20,30,40)]
    decode -> exact bytes (alpha 0 keeps colour: premultiply guard).
 2. RGB8 2x1 -> alpha 255 filler.
 3. Gray8 3x1 [0,127,255] -> replicated RGBA.
 4. GrayAlpha8 2x1 [(200,55),(30,255)].
 5. Palette8 3x1 PLTE rgb -> alpha 255.
 6. Palette8+tRNS alphas [0,128,255] (partial).
 7. Gray8+tRNS: sample 127 transparent, 128 opaque.
 8. Gray1 8x1 packed 0b10101010 -> 255/0 replicated.
 8b. Gray2 4x1 (values 0,1,2,3 packed -> 0,85,170,255) and Gray4 2x1
    (0x0F -> 0,255 replicated per nibble), Palette2 4x1 packed
    indices (condition C8; same expand path, pinned behaviourally).
 9. Palette1 (2-entry PLTE, packed bits).
10. RGB16 2x1 -> high bytes only (strip, not scale).
11. Gray16, GrayAlpha16, RGBA16 1-2px each -> high bytes.
12. RGB16+tRNS (16-bit transparent colour: exact sample matches ->
    alpha 0 after strip).
13. Interlaced RGB8 5x3 distinct pixels -> exact (B1).
14. Interlaced Palette+tRNS 5x3 -> exact (B1).
15. 258x3 RGB8 gradient (dimensions endianness >255; decode exact).
16. 2048x2048 solid RGBA8: decode output 16777216 bytes, SHA-256
    equals Python-computed pattern hash (exact fit).
17. 2049x2048 IHDR (+minimal IDAT): decode Err(2).
18. 100000x100000 IHDR (+empty IDAT chunk): dimensions Ok(100000,
    100000); decode Err(2) (B2 headline pair).
19. (2^31-1)x1 IHDR (+empty IDAT): dimensions Ok(2147483647,1);
    decode Err(2) (overflow-wrap trap: naive w*h*4 wraps u32/u64).
20. Zero-width IHDR (valid CRC): dimensions Err(1), decode Err(1).
21. Bad signature (byte 0 flipped): 1/1.
22. Empty input: 1/1.
23. Truncated IDAT (half the zlib stream): decode Err(1);
    dimensions Ok (A2 pair - dimensions stops at first IDAT header).
24. Corrupt IDAT data byte: decode Err(1).
24b. Valid IDAT data with its chunk CRC flipped: decode Err(1)
    (critical-chunk CRC path, distinct from 24's zlib-data path).
25. Corrupt IHDR CRC: 1/1 (critical).
26. Corrupt PLTE CRC (palette image): decode Err(1) (critical).
27. Corrupt ancillary CRC (gAMA chunk, CRC flipped): decode Ok -
    chunk is ignored wholesale; CRC error is a warning (native
    probe asserts success; documented policy).
28. Corrupt tEXt CRC: decode Ok (ignored chunk).
29. Missing IEND (EOF after IDAT): decode Err(1).
30. Trailing byte after IEND: decode Err(1); dimensions Ok (it stops
    at the first IDAT header - pinned asymmetry, condition C8).
31. Over-capacity + corrupt IDAT precedence: Err(2) (case 17 with
    garbled IDAT payload).
32. Oversized iCCP: valid IHDR + iCCP chunk whose zlib stream
    inflates to 8 MiB of zeros (compressed ~8 KiB) + valid RGB
    IDAT: decode Ok with exact pixels, probe completes quickly -
    proves the chunk is skipped, not decompressed (B3).
33. Oversized zTXt (same construction): decode Ok exact.
34. Many-chunk file: 10,000 tEXt chunks (small) + valid image:
    decode Ok exact (no cumulative storage).
35. Unknown ancillary chunk "abCD": Ok. Unknown critical "ABCD":
    Ok (documented NEVER policy).
36. Encode 2x2 RGBA -> independent Python parse (chunk walk, IDAT
    inflate, unfilter all 5 filter types) equals input pixels;
    probe decode of the encoded bytes also equals input.
37. Encode precedence: (w=0, wrong len) -> 1; (w=-3,h=2, len 24) -> 1;
    (w=2,h=2, len 15) -> 1; (w=2,h=2, len 17) -> 1;
    (w=INT64_MAX,h=1, len 4) -> 1 (length mismatch wins over u32
    guard, per stated order); (w=1,h=1,len 4) -> Ok.
38. Encode incompressible 2048x2048 (seeded PRNG pixels): Err(2)
    (encoded size exceeds capacity) via raw probe; solid 2048x2048:
    Ok. (No exact-fit encode fixture: encoded length is zlib-version
    dependent; A5.)
39. Repeat-loop leak check: 200 iterations of decode(valid),
    decode(corrupt), encode(ok) through the probe process; RSS
    growth bounded (Linux: /proc self status delta asserted in the
    probe harness wrapper or a conservative bound; Windows: working
    set via ctypes in check.py - if platform measurement proves
    flaky, fall back to process-success + ASan/LSan Linux build of
    the probe in check.py. Decision recorded in check.py comments.)
40. Adapter width guard: decode with len=UINT64_MAX -> 2, sentinel
    untouched (generated symbol level, zlib probe pattern).
41. Large single IDAT: 1024x1024 deterministic pseudo-random RGB8
    pixels (seeded in check.py) in ONE IDAT chunk (~3 MiB compressed):
    decode -> exact bytes, SHA-256 compared (pins the C2
    png_read_buffer/chunk-cap audit behaviourally).
Yom consumer cases (archive-only, via wrapper; solid-colour large
image built by a Yom loop, not per-byte generated source):
 - decode known 2x2 RGBA fixture (generated byte literals), assert
   width/height/pixels per byte; input buffer unchanged afterwards
   (re-assert its bytes) and reusable for a second decode.
 - dimensions(258x3 fixture) -> Size{258,3} (widening >255 in Yom).
 - encode known pixels -> decode back -> equal pixels (round trip);
   plus the raw-level independent parse (case 36).
 - errors: bad signature Err(1), truncated Err(1), huge-IHDR
   dimensions Ok but decode Err(2) (Yom-level B2 pair, small file).
 - forwarded result helper and discarded result (zlib pattern).
 - one integer contract helper (skill pattern): fn
   remaining_pixels(size:int)->int requires 0<=size<=16777216
   ensures result==16777216-size; consumer passes a decoded length;
   harness also builds a 16777217 variant expecting precondition
   failure exit (skill check.py pattern).
 - png+zlib coexistence in the same binary (compress/decompress a
   buffer with zlib package + decode a PNG with png package).
 - zero net live_allocations delta after every group (input reuse,
   success, forwarded, discarded, errors).
Determinism: generate adapters twice, byte-compare all three files;
also generate from a key-reordered JSON and compare (SDK check
pattern). Archive symbol audit (B5/(5)): Linux `nm` / Windows
`dumpbin /symbols` on the built archive - assert no unprefixed zlib
symbols (no bare inflate/deflate/compress/crc32/adler32), assert
yni3_png_native_v1_* present exactly once, assert png_* presence.
Dual-host: same revision on Linux (rbuild) and Windows+Linux
Actions via the new branch workflow (Q5).

## Why two packages (the dimensions problem)

Schema 3 returns exactly one owned buffer per export and schema 2
exactly one int; schemas cannot be mixed in one descriptor
(ADR-038). A single native decode therefore cannot return pixels AND
width/height, and a scalar width export cannot accept binary input at
all (schema 2 profiles are int/string only, and PNG bytes are not
valid UTF-8). Options considered:
1. **Chosen (gated on B5 spike):** native png_native exports decode
   (pixels), dimensions (8-byte little-endian width,height) and
   encode; an ordinary Yom wrapper package png (source package with
   [dependencies] png_native, exporting Image/Size structs) combines
   them into png.decode -> Result[Image,int] and
   png.dimensions -> Result[Size,int]. ADR-034 explicitly allows Yom
   source modules to import native packages transitively ("Transitive
   Yom source modules may import native packages"). Costs: decode
   parses the header twice over the same immutable buffer; no result
   can change between the two calls. The wrapper re-verifies
   len(pixels) == w*h*4 division-first.
2. Rejected: prepend an 8-byte header to the decoded pixel buffer -
   leaks a wire format into the Yom API.
3. Rejected: two native packages imported directly by the
   application - schema 2 cannot take a buffer input, so dimensions
   would still return bytes the caller must unpack.
4. Rejected: YNI extension (tuple/struct result) - forbidden by the
   assignment; recorded as gap G1 for the Lead.
If the spike fails, this returns to the Lead (Q1 decision) - option 3
is NOT adopted silently.

## zlib dependency composition

libpng requires zlib >= 1.0.4 (1.2.13+ recommended). The existing YNI
zlib package pins zlib 1.4 (SHA-256 checked in the worksheet).
Decision: the PNG preparer downloads the same pinned zlib 1.4
tarball, verifies the same digest, compiles the same units into the
PNG archive with -DZ_PREFIX (zconf.h renames every exported symbol
and type z_*, e.g. inflate -> z_inflate, zlibVersion ->
z_zlibVersion), and compiles libpng units with the same define.
Consequences:
- png and zlib YNI packages co-link in one application (proven by
  the coexistence consumer + symbol audit).
- Version skew between the two packages' zlib pins cannot silently
  cross-bind: prefixed and unprefixed symbols coexist distinctly.
- system_libraries stays empty on both hosts; no host libz (Windows
  MSVC needs no zlib.lib).
- A second future -DZ_PREFIX consumer must reuse this archive rather
  than compile its own z_* copy (duplicate z_* symbols) - recorded
  with the png_* note as gap G2.
- Remaining collision surface: libpng's own png_* symbols are
  unprefixed; no other package here provides png_*. libpng's
  configure-time --with-libpng-prefix exists for that future case.

## Ownership and semantics risks

- **Simplified API rejected (verified in png.h 1.6.59, Section 5
  comments):** 8-bit simplified formats return associated
  (premultiplied) alpha - "the color/gray channels are scaled
  (pre-multiplied) by the alpha value" - and perform sRGB/linear
  conversion. The low-level provider applies no gamma/background/
  alpha-mode transform, so samples pass through except the
  documented expansions (palette->RGB, gray<8->8, tRNS->alpha,
  gray->RGB, missing alpha->0xff, 16->8 high-byte strip). gAMA/sRGB/
  cICP chunks are ignored wholesale (keep list), so no colour
  management is applied; README states values are PNG samples, not
  colour-managed. Ancillary CRC errors are warnings under libpng
  defaults (ancillary chunks discarded); critical CRC errors are
  Err(1). (Reviewer-endorsed, O4.)
- **Chunk policy:** all chunks except IHDR/PLTE/tRNS/IDAT/IEND are
  skipped (never stored, never decompressed), including unknown
  critical chunks. This is a deliberate, documented deviation from
  strict PNG unknown-critical rejection, chosen for the bounded-
  memory guarantee; APNG chunks therefore decode as the static
  default image.
- **setjmp:** see B4. PNG_SETJMP_SUPPORTED is on in the prebuilt
  pnglibconf.h (verified in the pinned prebuilt text fetched for
  this revision: `#define PNG_SETJMP_SUPPORTED`,
  `#define PNG_USER_CHUNK_MALLOC_MAX 8000000`,
  `#define PNG_USER_WIDTH_MAX 1000000` - the latter overridden at
  runtime by png_set_user_limits; the former overridden by
  png_set_chunk_malloc_max).
- **Callbacks** are provider-internal (memory read/write over the
  caller's buffer/scratch); nothing crosses the YNI boundary.
- **Interlace:** handled via png_set_interlace_handling + pass loop
  (B1 section).

## Assumptions (unverified until spike/implementation)

- A1: png_set_add_alpha(0xff, PNG_FILLER_AFTER) is a no-op when the
  expanded image already has alpha. Fixtures 1,4,6,11 verify.
- A2: png_read_info stops at the first IDAT header without reading
  IDAT data, so dimensions succeeds on truncated-IDAT files
  (fixture 23 pins this; pngread.c dispatch verified by reading -
  png_read_info breaks on IDAT after setting idat_size).
- A4: cross-package pub struct in Result + invariant with
  buffer_len + transitive native import work in the current compiler.
  GATED BY THE SPIKE (B5); not assumed by the rest of the design.
- A5: encoded PNG bytes are not promised stable across libpng/zlib
  versions/hosts; tests assert decode(encode(x)) == x and an
  independent parse, never golden-byte equality.

## Open questions

- Q3 (answered by review): interlaced RGB8+palette, 16-bit
  gray+alpha/RGBA16, ancillary-CRC-success are mandatory fixtures -
  adopted in the M3 table.
- Remaining: none blocking. Gaps G1-G5 in SKILL-REPORT.md stand for
  the Lead (multi-output results, symbol namespaces, shared-CI
  folding, double header parse, license placement in distributions),
  plus G6: Lead ratification of the unknown-critical-chunk discard
  policy (condition C9 - adopted in this proposal, flagged for the
  Lead; it does not block the spike or implementation, but a contrary
  Lead decision would reopen the chunk-policy fixtures).

## Review record

- Review 1: ses_d3721ddccffeZW4BlSGBGnLdKz - CHANGES_REQUESTED
  (B1-B6, M1-M3, O1-O4) against the first INTERFACE.md draft.
- Review 2 (re-review): ses_d3721ddccffeZW4BlSGBGnLdKz -
  **ACCEPT WITH CONDITIONS C1-C9** (B1/O1/O2/O4 closed; B2-B6/M1-M3
  minor residuals). Conditions C1-C8 are folded into this revision
  (division-first encode formula, adapter-guard precedence,
  explicit user-limits in dimensions, read_end/progressive/PLTE/
  CRC-qualifier text, png_read_buffer row-phase audit + fixture 41,
  setjmp wording + png_get_error_ptr, wrapper sequential checks +
  spike-archive wording, get_IHDR classification, allowlist fix,
  fixtures 8b/24b/30). C9 (Lead ratification of unknown-critical
  discard) is recorded as gap G6 - pending Lead, not author-ratified.
- Next gate: B5 spike (remote Linux). Full implementation only after
  the spike passes; pinned-source claims in B3/B4/M2 to be
  re-verified at implementation review against the extracted tree.
- **B5 SPIKE RESULT (2026-12-30, remote Linux): GATE FAILED.**
  Job 20261230T214427Z-02302b4b90d8 built yom-cli; spike jobs
  736e7e8888ff (harness include bug, fixed), d7e51d14210f
  (E2020: buffer_len call rejected in invariant), d916f2e2ac8e
  (E2024: `pub fn dimensions -> Result[Size,int]` - user struct
  cannot cross a module boundary), cb85f1d1f2c1 (E2024:
  `pub fn decode -> Result[buffer,int]` likewise cannot cross).
  Root cause verified in compiler source: source-package exported
  signatures are canonicalised by canonical_external_signature
  (crates/yom-driver/src/pipeline.rs:1814-1909), which admits only
  primitive/Option[int|string]/specific catalog Result shapes
  (error types InputError/FileError/EnvError/ProcessError/
  JsonError); Type::Struct has no canonical form
  (crates/yom-types/src/check.rs canonical_type_of). Native
  packages bypass this layer (descriptor-constructed signatures,
  ADR-034) - which is why zlib/http native exports work but a Yom
  wrapper re-exporting native Results cannot. Per the Q1 gate
  decision, full implementation STOPPED here; no fallback adopted
  silently. Fallback proposal v3 (single native package `png`,
  decode/encode passthrough + documented 8-byte dimensions buffer,
  example-app widening helpers) submitted for independent
  re-review (round 3) before any further implementation.
