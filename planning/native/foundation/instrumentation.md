# F12-04 · Full-stack instrumentation and fault-injection protocol

**Status:** design only (lane F, `dispatch.md`). Parent
[F12](F12.md) step 4 / fixture **12c**; [execution](execution.md) and
[F09](F09.md) govern evidence and cleanup ordering. Base `62c56ff`,
Alpha 5 `1918f5d`, dependency YNI-07A (`F12-04.json`). This file
authorizes no build, provider, adapter-generator or CI edit. A future
implementation slice needs its own Lead-issued JSON extending the
allowlist named in §12. Tests under this protocol are evidence for the
named paths only; they do not prove provider correctness or contracts
(`docs/CONTRACTS.md`, ADR-002).

## 1. Gap being closed (traced in the pinned inputs)

Today `prepare()` in `native-lab/png/check.py` compiles the upstream,
provider and adapter objects uninstrumented (`compile_archive`,
Linux: upstream `-O2` batch, locals `-Wall -Wextra -Werror`, `ar rcs`,
plain `cc probe.o archive -lm`). The existing Linux ASan run
(`interop`, case 39) compiles **only `probe.c`** with
`-fsanitize=address -g` and links that probe to the normal archive.
Loads/stores inside the 26 archived objects (24 upstream,
`provider.o`, `adapter.o`) are therefore not instrumented, and no provider counter
exists. Structure labels below are for this protocol: oracle-counter
deltas (exact per §7) are marked **O**; recorded-only diagnostics,
whose exact values are libpng-internal (chunking, buffering, warning
choice) and are bound only by twin-root reproducibility (§10), are
marked **R**. Inventing hand-derived values for counted internal
calls would be false precision.

## 2. Gate logic and retention of the normal run

1. The normal qualification is retained unchanged and runs first:
   pinned download/digest checks, generator byte-compare (twice plus
   key-reordered), normal `compile_archive`, raw probe corpus,
   symbol audit, source-free package staging
   (`yom.toml`, `native.json`, archive only), archive-only Yom
   consumer incl. png+zlib coexistence and the contract variant.
   Nothing instrumented is ever staged into that package (assert the
   package listing is exactly those three names afterwards).
2. This protocol then runs **in addition**, in fresh roots (§3), and
   never modifies the normal archive, its flags, or `native.json`.
3. Verdicts compose, never substitute:
   12c **PASS** = normal run PASS **and** instrumented protocol
   complete PASS. Missing/failed per-object logs, a missing sanitizer
   preflight (§4.4), a missing counter record, a short stress count,
   or **zero selected cases** = **INCONCLUSIVE** (blocking; recorded
   separately from the normal result). Selection must be nonzero —
   a nonzero selected count is necessary for any PASS (§7.1, §10) —
   and zero selection is inconclusive in every section and in the
   report summary, never a pass and never a silent fail-by-absence. A sanitizer report, counter/status/publication
   mismatch, or non-zero live delta on a completed case = **FAIL**
   with the case retained. A pass of the partial (probe-only) ASan run
   remains what it was: leak/stress evidence, not 12c evidence.

## 3. Fresh roots, upstream inputs, adapter generation

1. **Roots.** Create two fresh roots `R1`, `R2` per qualification run
   with `tempfile.mkdtemp` (assert each did not exist / is empty
   before use). All instrumented writes go under `<R>/build`,
   `<R>/logs`, `<R>/fixtures`, `<R>/report.json`. No file is reused
   from the normal `work` tree; the two roots are independent twin
   runs (§10), not a retry of a failed root.
2. **Upstream.** In each root call the existing `upstream(build)`
   logic: download libpng 1.6.59 and zlib 1.4 from the pinned URLs,
   verify `LIBPNG_SHA256`/`ZLIB_SHA256` (including the existing
   damaged-archive self-test in `download()`), and check both licence
   texts byte-equal to `native-lab/png/upstream/`. Record sha256 of
   every extracted file, sorted by relative name. Assert the `.c`
   sets are exactly the constants in `check.py`:
   - `LIBPNG_SOURCES` (15): `png pngerror pngget pngmem pngpread
     pngread pngrio pngrtran pngrutil pngset pngtrans pngwio
     pngwrite pngwtran pngwutil`. `pngpread` is compiled and archived
     for parity with the normal recipe even though the sequential API
     does not use it; its per-object log is still required.
   - `ZLIB_SOURCES` (9): `adler32 compress crc32 deflate inflate
     inftrees inffast trees zutil`.
   - Headers are compile inputs and are inventoried by digest:
     libpng `png.h pngconf.h pngpriv.h pngstruct.h pnginfo.h
     pngdebug.h` plus `pnglibconf.h` (from `pnglibconf.h.prebuilt`),
     asserting its `PNG_SETJMP_SUPPORTED` and
     `PNG_USER_WIDTH_MAX 1000000` defines as `upstream()` does today;
     every root `*.h` extracted from the zlib tarball, listed by name
     in the report (the implementation slice pins that name+digest
     set in code after the first Lead-reviewed run; until then the
     twin-root equality in §10 is the oracle for it).
3. **Locals and generation.** Copy `provider.c`, `provider.h`,
   `probe.c` from `native-lab/png/` and assert byte-equality with the
   repository files. Record sha256 of `png.json`,
   `native-lab/sdk/yni/generate.py`, and each copied/generated file.
   Run `generate.py` exactly as `prepare()` does today: into
   `generated/`, again into `generated2/` (byte-compare `adapter.c`,
   `adapter.rs`, `exports.json`), and into `generated3/` from a
   key-reordered `png.json` (byte-compare `adapter.c`, `adapter.rs`).
   Only `generated/adapter.c` is compiled below. Deterministic
   generation is part of the compile-input evidence, not assumed.

## 4. Compile and link evidence (Linux gating build)

### 4.1 Translation-unit inventory (every object logged)

24 upstream TUs from §3.2, plus `provider.c`, `generated/adapter.c`,
`probe.c` — **27 objects including probe, of which 26 are archived**
(all except `probe.o`, §4.3). The adapter-only stub TU of §6 is a
separate diagnostic binary outside this 27-object count and is never
archived into `libyni_png_instr.a`; its own object is logged with the
stub link (§6). No other TU may enter either binary.

### 4.2 Flags (frozen; deviation from normal is diagnostic-only)

Compile **one TU per compiler invocation** (the normal batch compile
cannot produce per-object logs). For every invocation record: full
argv as a list, compiler `--version` output, exit code, combined
stdout/stderr log file, source sha256, object sha256.

- Common: `-std=c11 -fsanitize=address,undefined -fno-sanitize-recover=all
  -g -O1 -fno-omit-frame-pointer -I. -ffile-prefix-map=<build>=.
  -fdebug-prefix-map=<build>=.` (prefix maps make twin-root objects
  byte-comparable; `-O1`+sanitizers are a diagnostic deviation from
  the normal `-O2`/unsanitized recipe, whose evidence §2 retains).
- Upstream TUs only: the normal defines
  `-DZ_PREFIX -DZLIB_CONST -Dz_errmsg=png_z_errmsg` and
  `OPT_DEFS` (`PNG_INTEL_SSE_OPT=0 PNG_ARM_NEON_OPT=0
  PNG_MIPS_MSA_OPT=0 PNG_POWERPC_VSX_OPT=0 PNG_RISCV_RVV_OPT=0`),
  exactly as `compile_archive`. No `-Werror` (parity with normal).
- `provider.c`/`adapter.c`/`probe.c`: `-Wall -Wextra
  -Wstrict-prototypes -Werror` and `-DYOM_PNG_INSTRUMENTED=1`; on
  Linux **no** `Z_PREFIX` (parity with the normal Linux local compile).
- Provider macro preflight: capture `cc -E -dM` for `provider.c` and
  require `PNG_USER_MEM_SUPPORTED` and `PNG_SETJMP_SUPPORTED` defined
  and `YOM_PNG_INSTRUMENTED=1`. If user-memory support is absent the
  §5 allocator cannot route libpng allocations: verdict
  **INCONCLUSIVE**, never a silent pass.

### 4.3 Archive and links (final-link evidence)

- `ar rcsD libyni_png_instr.a` over the 26 archived objects (of the
  27 compiled including probe) in normal `compile_archive` order
  (libpng list, zlib list, `provider`, `adapter`); `probe.o` is not
  archived. Record archive sha256 and
  `nm -g` log; assert: `yni3_png_v1_decode/dimensions/encode` present
  exactly once, no unprefixed zlib symbols (`inflate`, `deflate`,
  `compress`, `compress2`, `crc32`, `adler32`, `zlibVersion`,
  `z_errmsg` — the `Z_PREFIX`/`png_z_errmsg` handling of §4.2), and
  the §5 `yom_png_instr_*` symbols present.
- Full-stack link: `cc -fsanitize=address,undefined -g -O1 probe.o
  libyni_png_instr.a -lm -o probe_instr`, recording link argv/log,
  output sha256, `nm` log (assert `__asan` runtime symbols present —
  necessary, not sufficient; §4.2 logs are the instrumentation proof).
- Negative cross-check: assert **no** `yom_png_instr` symbol in the
  normal archive from `compile_archive` (macro-off parity, §5.1).

### 4.4 Sanitizer preflights (per root, before any fixture)

Compile three intentionally defective mini-programs in-root with the
§4.2 sanitizer flags (sources and digests recorded): heap overflow
(write past a 16-byte allocation), unreachable leak (16 bytes,
pointer dropped), signed-overflow (volatile `INT_MAX + 1`). Require
non-zero exit and respectively `AddressSanitizer`,
`LeakSanitizer` (run with `ASAN_OPTIONS=detect_leaks=1`), and
`runtime error:` in stderr. Any preflight miss = **INCONCLUSIVE**
for every memory-error claim of that run. Fixture runs use
`ASAN_OPTIONS=detect_leaks=1:halt_on_error=1:abort_on_error=1:allocator_may_return_null=0`
and `UBSAN_OPTIONS=halt_on_error=1:print_stacktrace=1`; the harness
fails a case on any `ERROR: AddressSanitizer`, `ERROR:
LeakSanitizer`, `runtime error:` or `SUMMARY:` line in stderr even
if the exit code were 0. No suppression file is permitted; a
suppressed finding is inconclusive by definition.

## 5. Instrumented provider and allocator (future-slice spec)

### 5.1 Containment

All additions live under `#ifdef YOM_PNG_INSTRUMENTED` in
`provider.c`/`provider.h` (and probe modes under the same macro in
`probe.c`). With the macro undefined the normal objects keep their
current sources, flags and symbol set (§4.3 cross-check). No
upstream source is patched; no global state is added to the normal
build (per-call `io_state` remains the only provider state).

### 5.2 Allocator routing (no `LD_PRELOAD`, no `--wrap`)

`LD_PRELOAD`/`--wrap malloc` interposition is rejected: under ASan
the allocator is already intercepted, and global ordinals cannot
attribute a failure to a provider stage. Instead, in the instrumented
TU only:

- `io_state` allocation goes through an instrumented calloc wrapper
  and every `free(state)` site through the matching wrapper
  (same NULL semantics as `calloc(1, sizeof *state)`).
- Struct creation calls libpng's existing user-memory entry points
  `png_create_read_struct_2` / `png_create_write_struct_2` with
  `mem_ptr=NULL` and instrumented malloc/free function pointers of
  signatures `png_malloc_ptr`/`png_free_ptr`, delegating to real
  `malloc`/`free`. libpng then routes `png_create_info_struct`
  (`png_malloc_base` → `png_ptr->malloc_fn`), all later `png_malloc`
  calls, `png_zalloc` (zlib streams owned by libpng) and
  `png_free` through these pointers. This is the pinned
  1.6.59 `pngmem.c`/`png.c` behaviour; §4.2 preflight proves the
  build has `PNG_USER_MEM_SUPPORTED` to use it.

### 5.3 Stages and arming (frozen semantics)

Stage enum `yom_png_instr_stage`: `NONE=0, STATE=1, CREATE=2,
INFO=3, ACTIVE=4`. Provider (instrumented sections only) enters
`STATE` before the state calloc, `CREATE` before
`png_create_*_struct_2`, `INFO` before `png_create_info_struct`,
`NONE` after info creation (covering the `setjmp` line), `DESTROY`
is never armed (stage stays `NONE` through cleanup/destroy), and
`ACTIVE` only at the two §7.2 re-arm points after `setjmp` has
succeeded. Entering a stage resets that stage's allocation sequence
to 0. API (declared in `provider.h` under the macro):
`yom_png_instr_arm(stage, nth)` (nth ≥ 1; -1 on invalid/already
armed), `yom_png_instr_disarm()`, `yom_png_instr_snapshot(out)`,
`yom_png_instr_reset()` (-1 and no reset if `live_blocks != 0`, so a
reset can never hide a leak). An armed allocator returns NULL for
the nth allocation in the armed stage **without calling malloc**,
increments the stage failure counter, then auto-disarms (fires
once). All other allocations delegate normally.

### 5.4 Counters (frozen field list, `yom_png_instr_counts`)

Per-process `uint64_t` fields; probe reports **deltas** by snapshot
diff. Oracle **O**: `calls_decode, calls_dimensions, calls_encode`
(wrapper entry, before provider prechecks), `state_attempt,
state_ok, state_fail, state_free, create_attempt, create_ok,
create_fail, info_attempt, info_ok, info_fail, destroy_calls`
(provider destroy call sites, incl. the info-failure early destroys),
`cleanup_exits` (reaching the shared `cleanup:` label only),
`error_calls, error_longjmp_active, error_return_inactive,
warn_calls` (only where §7 marks O), `longjmp_contained`
(`setjmp` second return in provider), `written_published` (provider
writes `*written`), `png_alloc_ok, png_alloc_fail,
png_free_nonnull, active_alloc_fail`, and computed
`live_blocks = (state_ok − state_free) + (png_alloc_ok −
png_free_nonnull)`. Recorded **R**: `read_fn_calls,
read_fn_eof_errors, write_fn_calls, write_overflow_calls,
warn_calls` where not marked O.

## 6. Adapter boundary and stub binary

Generated `adapter.c` (`generate.py:c_adapter`) is in scope as
compiled code, not edited. Its frozen trace per call: null/capacity/
length guards return 1/2 **before** the provider is called; local
`_value` starts at `UINT64_MAX`; provider is called once; finish
maps provider status `1|2` unchanged, everything else nonzero to 3,
rejects `_value > _cap` with 3, and writes `*_out = _value` **only**
on status 0 with `_value ≤ _cap`. Two distinct slots matter: the
provider's `written` is the adapter-local `_value`; the caller's
slot is `*_out`. Provider failure therefore leaves both untouched
(probe sentinel `UINT64_MAX` survives) even before the adapter map.

Invalid-conversion paths unreachable through the real provider
(`_value > _cap` after provider success, unknown provider status)
are exercised by a separate stub binary: `adapter.o` linked only
with a scripted fake provider implementing
`package_png_decode/dimensions/encode` (call counts, scratch bytes
written, scripted status/`_value`), compiled with the same §4.2
sanitizer flags. This binary proves adapter behaviour only; it is
never evidence about libpng/provider memory behaviour and its
counters are namespaced `stub_*`.

Probe additions (macro-guarded, frozen modes): existing
`decode/dimensions/encode/stress` modes unchanged in behaviour,
plus a trailing stderr record `YOMINSTR1 {…json…}` carrying the
counter delta(s) (`delta1`, and `delta2` for fault mode), op, stage,
return code and sentinel-preserved flag; `stress` gains an `N`
argument (existing 200-iteration behaviour at N=200) and checks
`live_blocks == 0` after every leg (internal failure code 36);
`fault <stage> <op> <in> <followin> <out> <w> <h>` arms once, calls
once (never creates `<out>`), snapshots, disarms, calls the same op
on `<followin>` expecting success, writes `<out>` with that result,
snapshots again (arm `NONE` = no injection, used for the
longjmp-then-valid repeat). A missing `YOMINSTR1` record makes the
case inconclusive. The harness, not the probe, holds the expected
tables of §7 (probe internal checks stay limited to the existing
sentinel protocol, codes 94/95, and its mode codes).

## 7. Fixtures (Linux: all under ASan/LSan/UBSan env of §4.4; Windows per §9)

Status/publication/release shorthand: provider status maps through
§6 (0→publish, 1→1, 2→2, 3/other→3, no publish). "Unpublished" =
provider `written_published` delta 0 **and** caller sentinel still
`UINT64_MAX` **and** no output file created/read by the harness.
Every case also requires `live_blocks` delta 0 quiescent and a
sanitizer-clean stderr. Unless stated, per-call oracle delta is the
block shown; `png_alloc_ok == png_free_nonnull` (equality O, counts
R) and R fields are twin-compared only.

Common success delta (per op, valid input, after wrapper prechecks
pass — decode/dimensions: len ≥ 8, signature ok; encode: §7.3
validation precedence passed): `calls_op=1, state 1/1/0/1,
create 1/1/0, info 1/1/0, destroy=1, cleanup=1, error_calls=0,
longjmp=0, published=1`. Values published: decode `w*h*4` exact
bytes; dimensions 8 LE bytes; encode `state->used` (exact length is
zlib-dependent, F2/A5 in `INTERFACE.md`: harness oracle is
decode-back == input pixels through a second `probe_instr decode`,
plus `used ≤ cap`, `used` recorded R).

### 7.1 Corpus (12c-CORPUS)

Run every `build_cases()` entry through `probe_instr` (per-call
process): `decode` with the case's expected status/bytes (2048²
solid by sha256 as today), `dimensions` wherever the case carries a
dimensions expectation. Expected statuses are the existing case
tuples — no new vectors are invented here. Per-call deltas follow
the path classes: precheck rejection (`bad_sig`, `empty`):
`calls=1, state_attempt=0`, status 1, unpublished; capacity
rejection (`huge100000`, `maxdim` decode): success-prefix delta with
`published=0, cleanup=1, destroy=1, error_calls=0`, status 2;
all other failures: §7.3 class. The harness records the selected
case count; selection must be nonzero, and **zero selected =
INCONCLUSIVE** (blocking, §2/§10) — the same verdict in this
section, §2 and the report summary, never a pass.

### 7.2 Allocation injection (12c-ALLOC-*)

One `fault` invocation per case (fault delta, then follow-up valid
call whose delta must equal the common success delta and whose
output bytes are exact). Inputs: valid `rgb2x1` PNG for
decode/dimensions; 2×1 RGBA pixels (8 bytes), w=2,h=1 for encode.

- **STATE** (decode/dimensions/encode): `state 1/0/1/0, create=0,
  info=0, destroy=0, cleanup=0, warn=0, error=0, published=0`,
  provider 3 → adapter 3. Trace: instrumented calloc returns NULL →
  `decode_impl`/`dimensions_impl`/`encode_impl` return `FAILURE`
  before any libpng call; nothing to destroy; `free(state)` not
  reached (no state).
- **CREATE** (decode/dimensions = read struct; encode = write
  struct): `state 1/1/0/1, create 1/0/1, info=0, destroy=0,
  cleanup=0, published=0`, provider 3 → adapter 3. Trace: first
  CREATE allocation is the `png_struct` (`png_create_png_struct`
  allocates it via `png_malloc_warn` on the temporary create struct,
  pinned `png.c`); injected NULL makes `png_malloc_warn` warn
  (`warn_calls=1` O, via the no-op `provider_warn`) and return NULL,
  so create returns NULL with **no** `png_error`/`longjmp`;
  provider frees state and returns 3. No destroy is called (no
  struct exists) — the oracle asserts exactly that.
- **INFO** (all ops): `state 1/1/0/1, create 1/1/0, info 1/0/1,
  destroy=1, cleanup=0, warn=0, error=0, published=0`, provider 3 →
  adapter 3. Trace: `png_create_info_struct` allocates via
  `png_malloc_base` → installed `malloc_fn` returns NULL → returns
  NULL (pinned `png.c`: no warn/error on this path). Provider takes
  its early branch: decode/dimensions
  `png_destroy_read_struct(&png_ptr, NULL, NULL)`, encode
  `png_destroy_write_struct(&png_ptr, NULL)` (destroy=1 owns the
  struct release), then `free(state)`, return 3. This early destroy
  is **not** a `cleanup:` exit — the delta distinguishes them.
- **ACTIVE-decode**: stage armed immediately before
  `png_read_update_info`. Expected: prefix-INFO ok, `destroy=1,
  cleanup=1, active_alloc_fail=1, error_calls=1,
  error_longjmp_active=1, longjmp_contained=1, published=0`,
  provider 1 → adapter 1. Trace: first ACTIVE allocation is a
  `png_malloc` allocation in update-info (row machinery);
  `png_malloc` on NULL calls `png_error` → `provider_error` with
  `active=1` → `png_longjmp` to the provider `setjmp` → status 1 →
  shared cleanup (active=0, destroy once, free state, no publish).
- **ACTIVE-encode**: stage armed immediately before
  `png_write_info`. Expected: same open, status 3 (setjmp branch:
  `overflow ? LIMIT : FAILURE`, overflow still 0 — no write callback
  has run). Trace: deflate/row allocation via `png_malloc_warn`
  returns NULL to zlib/libpng, which raise `png_error` → contained
  longjmp → cleanup as above.
  The two ACTIVE cases are desk-traced expectations, not
  observations: the report must show `active_alloc_fail=1` and the
  failed-allocation size. If a run instead shows the targeted
  allocation tolerated (warn-and-continue, success), the case is
  **INCONCLUSIVE** and the Lead amends this section before any
  re-run is credited — the outcome is never reinterpreted as a pass.

Dimensions has no ACTIVE case (its work ends at `png_read_info`);
its contained-longjmp cleanup is covered in §7.3.

### 7.3 Contained longjmp and provider-detected failures (12c-LJ/DET)

- **LJ-decode-truncated**: corpus `truncated` via `fault NONE`
  (delta1 fault, delta2 valid success). Delta1: prefix ok,
  `destroy=1, cleanup=1, error_calls=1, error_longjmp_active=1,
  longjmp_contained=1, published=0`, status 1. Exactly one active
  error is forced by construction (first active `png_error`
  longjmps). `read_fn_eof_errors` is R (expected ≥1 path recorded
  by the run, not hand-oracled).
- **LJ-dimensions-badIHDRcrc**: `bad_ihdr_crc` dimensions: same
  delta1 shape, status 1 (error inside `png_read_info`, contained
  by the dimensions `setjmp`, same shared cleanup shape).
- **LJ-encode-overflow** (provider-detected, *not* a longjmp):
  existing seeded incompressible 2048×2048 encode (generator reused,
  `random.Random(99)`), status 2; delta: `destroy=1, cleanup=1,
  error_calls=0, longjmp=0, published=0`, `write_overflow_calls ≥ 1`
  (exact count R). Trace: `memory_write` discards past capacity and
  only flags `overflow` (never `png_error`es from the callback);
  `png_write_end` completes; status = LIMIT at cleanup; scratch
  filled to cap is unpublished.
- **DET-decode-capacity**: `huge100000` decode (corpus §7.1): status
  2, `error_calls=0, longjmp=0, cleanup=1, destroy=1, published=0`
  (IHDR capacity check after `png_read_info`, before update-info).
- **DET-decode-trailing**: corpus `trailing` decode: status 1,
  `error_calls=0, longjmp=0, cleanup=1, published=0` (offset≠len
  after `png_read_end`). Dimensions on the same file succeeds in
  corpus (documented asymmetry retained).
- Unreachable defensive branches are recorded as such, **not**
  fixtured: `png_get_IHDR()==0`, rowbytes mismatch (decode),
  provider wrapper `len > INT64_MAX` and dimensions `cap != 8`
  checks (the generated adapter rejects both first, §6). Claiming
  coverage for them from this protocol would be false.

### 7.4 Invalid conversion (12c-CONV-*, stub binary §6)

Positive control first — **CONV-SUCCESS**: stub status 0,
`_value=16`, exact scratch bytes ⇒ adapter 0, `*_out=16`, stub
calls=1. Then, each a separate invocation with sentinel preset:

- **CONV-VALUE-GT-CAP**: stub 0 with `_value=cap+1` (decode
  16777217) ⇒ adapter 3, sentinel preserved, stub calls=1. Scratch
  bytes the stub wrote are unpublished garbage by definition; the
  harness asserts the sentinel, never the scratch.
- **CONV-STATUS-UNKNOWN**: stub returns 99 ⇒ adapter 3, sentinel
  preserved. **CONV-STATUS-PASS**: stub 1 ⇒ 1, stub 2 ⇒ 2 (two IDs),
  sentinel preserved.
- **CONV-GUARD-\*** (stub calls must stay 0): `_out=NULL`⇒1;
  `_dst=NULL`⇒1; `_cap≠capacity` (decode 16777215; dimensions 7 as
  a second ID)⇒2; input `len=UINT64_MAX`⇒2 (fixture-40 pattern);
  `src=NULL, len>0`⇒1.
- **UTF-8 conversion: explicit non-applicability.** `png.json`
  exports are buffer/int only with buffer results, so
  `generate.py:render` emits no `yni_utf8` branch; assert
  `yni_utf8` absent from the generated `adapter.c` digest-checked in
  §3.3 and record N/A — no fixture is owed for a branch that does
  not exist in this package.

### 7.5 Repeated cleanup (12c-REPEAT-*)

No double-destroy API exists at provider/adapter level (libpng
destroy nulls the caller's pointers; the provider exposes no second
cleanup entry), so "repeated cleanup" means repeated
create/destroy cycles with exact accounting — a fixture must not
invent a double-free call.

- **REPEAT-200**: `faultstress`-style loop N=200 (report actual N;
  formulas scale linearly), per iteration: decode(valid `rgb2x1`)
  success, decode(corrupt `truncated`) contained INVALID, encode
  (2×1 pixels) success — the existing case-39 tuple in one
  instrumented process. Cumulative O deltas: `calls_decode=400,
  calls_encode=200, calls_dimensions=0, state_attempt=state_ok=
  state_free=600, create_attempt=create_ok=600, info_attempt=
  info_ok=600, destroy=600, cleanup=600, longjmp_contained=200,
  error_longjmp_active=200, written_published=400,
  active_alloc_fail=0, live_blocks=0` at every leg boundary (§6)
  and at exit. Early exit (probe codes 15/16/17/36) fails the case;
  a partial count is never rounded up to a pass.
- **REPEAT-AFTER-FAULT**: delta2 of every §7.2/§7.3 `fault` case is
  this fixture (same process, immediate valid call, success delta,
  exact bytes). It proves a faulted call leaves no poisoned global
  or allocator state behind.

## 8. Global publication/release invariants (apply to every case)

Provider: `*written` written iff provider status 0 (only in
cleanup, after destroy). Adapter: `*_out` written iff adapter
status 0 (§6). Released exactly once iff acquired: on every path
that allocated state, `state_free` fires once after destroy (or
instead of it, CREATE path); every path that created a struct calls
destroy exactly once (cleanup **or** the INFO early branch, never
both — `cleanup_exits` at most 1 per call, exactly 1 iff the shared
cleanup was entered). `live_blocks==0` quiescent, checked by
snapshot, by LSan at process exit (Linux; Windows per §9), and (stub binary) by ASan alone
with stub counters — three statements, three scopes; none is
substituted for another. Zero Yom-level
`live_allocations` delta in the normal consumer (§2) is retained
evidence about the correct (non-instrumented) build and is not
re-asserted for instrumented objects, which no Yom code links.

## 9. Windows diagnostics: supported set and limitations

Linux (§4) is the gating sanitizer build. On Windows the required
evidence is: the unchanged normal `/MT` run (§2), plus the §5
allocator/counter protocol compiled with MSVC per TU
(`/std:c11 /MT`, per-object `/c /Fo` logs mirroring §4, defining
`YOM_PNG_INSTRUMENTED`, archive via `lib`, symbols via
`dumpbin /symbols` in the report) running tables §7.1–7.5 counter,
status, publication and `live_blocks` oracles. Counter evidence is
portable C and does not depend on sanitizer availability.

Memory-error instrumentation on Windows is preflight-gated, never
assumed, and the gate is narrow: the **only supported Windows ASan
preflight control is the heap-overflow mini-program** (write past a
16-byte allocation, §4.4 style) compiled with `/fsanitize=address`
— require a nonzero exit and an `AddressSanitizer` report. Only if
that single control is accepted and caught may the same tables run
in an MSVC-ASan build, recording the CRT mode actually used as a
diagnostic deviation (normal evidence stays `/MT` per F12-01 lane
E, whose CRT decisions this protocol does not pre-empt). The other
two §4.4 controls are **NOT RUN on Windows** and must be recorded
as NOT RUN, not omitted and not passed: the unreachable-leak
control is unsupported because MSVC ASan has no LSan-equivalent
leak verdict, and the signed-overflow control is unsupported
because MSVC has no UBSan. No Windows claim may cite LSan or UBSan
evidence.

Leak/release evidence on Windows is therefore independent of ASan:
the instrumented allocator's `live_blocks==0` at every quiescent
snapshot (§5.4, §8) is the required Windows oracle, applies
whether or not the ASan preflight passes, and is never replaced by
a sanitizer claim. CRT leak evidence is **optional and
supplementary** only: a `_DEBUG` CRT diagnostic build may dump
`_CrtDumpMemoryLeaks` at exit (its CRT differs from `/MT` and must
be labelled as such); if run, a leak report fails that
supplementary evidence and a clean dump credits only the
supplement, and if not run it is recorded `crt_leak=NOT_RUN`
(optional) without by itself making the Windows verdict
inconclusive. PageHeap/Application Verifier are **not** required
(runner setup cost); crashes are detected only as unexpected exit
codes.

Missing **supported** checks are **INCONCLUSIVE** (blocking for
that sub-verdict): (i) incomplete or missing §7 counter/status/
publication/`live_blocks` tables make the Windows counter
sub-verdict INCONCLUSIVE; (ii) a missing or failed heap-overflow
preflight makes any Windows ASan memory-error sub-verdict
**INCONCLUSIVE/NOT RUN**. LSan, UBSan and the optional CRT check
are NOT RUN by design above and are not "missing supported
checks" — they neither pass nor block, they limit the scope of
any Windows claim. A Windows counter or ASan result never upgrades
into a Linux sanitizer pass, and no Windows sub-verdict blocks the
Linux gate.

## 10. Report format and twin-root rule

One canonical JSON report per root (UTF-8, sorted keys, LF):
`protocol_version=1, host, compiler{version_text}, roots{normalized},
sources[]` (§3 digests), `objects[]` §4.2 fields per TU,
`archive{path,sha256,symbol_log}`, `links[]`,
`preflight{linux:{heap_overflow,leak,ubsan}, windows:{heap_overflow,
lsan:NOT_RUN, ubsan:NOT_RUN, crt_leak:OPTIONAL}}` (§9),
`cases[]` = `{id, op, stage, argv, exit, sanitizer_clean,
delta1…, delta2…, expected{status,published}, result}` for every
§7 case, and
`summary{selected, pass, fail, inconclusive, verdict}`.
Summary rule (same in §2, §7.1 and here): selection must be
nonzero; **zero cases selected = verdict INCONCLUSIVE**
(blocking), regardless of the fail count. For a nonempty selection,
any failed case yields FAIL; otherwise an incomplete inventory, missing
required evidence or any inconclusive case yields INCONCLUSIVE.
PASS requires all required checks and `pass=selected>0`, with
`fail=inconclusive=0`. Exit 0 for PASS, 1 for FAIL, 2 for INCONCLUSIVE.
Normalization for comparison replaces the root path with
`<ROOT>` and host separators; nothing else is normalized away.
Twin rule: on Linux the two roots' reports must be byte-equal after
normalization including object/archive sha256 (prefix maps §4.2);
on Windows object/archive hashes are excluded (PDB paths) and
sources/flags/counters/cases must match. Any unexplained difference
= inconclusive until explained. Retention of the report (CI
artifact/log) is a Lead-owned workflow decision; this protocol
defines its bytes, and the report must never be staged into the
source-free package.

## 11. Implementation-slice validation (future, not run here)

```text
rbuild python3 native-lab/png/check.py        # normal + instrumented, Linux
rbuild --profile check                        # workspace, provider/probe touched
GitHub ni-png workflow both hosts (same SHA; Windows per §9)
```
Entry-point wiring (flag vs integrated call in `check.py`) is frozen
by the implementation JSON, not left to the builder.

## 12. Rollback and unresolved semantics

Rollback: withdraw this protocol before any instrumentation change;
in implementation, revert the macro-guarded provider/probe sections
and the `check.py` instrumented function together — the normal
archive recipe is untouched by construction (§5.1) and must be
re-proven by §2 after any rollback. Unresolved, explicitly deferred
to run evidence: (a) UBSan cleanliness of the pinned upstream under
§4.2 flags (gate will reveal; no waiver by suppression); (b) the
two ACTIVE first-allocation traces of §7.2 (mismatch = inconclusive
+ Lead amendment, §7.2); (c) exact R-field values (twin rule only);
(d) Windows ASan heap-overflow preflight availability — LSan and
UBSan are NOT RUN on Windows by design, CRT leak evidence optional (§9);
(e) extracted zlib header set pinning (§3.2); (f) report retention
mechanism (§10). The implementation JSON must allowlist at minimum:
`native-lab/png/check.py`, `native-lab/png/provider.c`,
`native-lab/png/provider.h`, `native-lab/png/probe.c`, the new stub
source, and its tests — Lead to confirm exact paths before dispatch.

## Appendix — handoff record (execution.md format)

```text
ID / parent / base / branch: F12-04 / F12 (12c) / 62c56ff (alpha 1918f5d) / ni/yni
Prerequisites: YNI-07A; accepted interface c3d4fc7; specs execution.md, F12.md, F09.md
Rule restored: sanitizer evidence covers every object that executes, not only the probe
Smallest failing example: probe-only ASan (§1) cannot observe an invalid access in provider/adapter/upstream
Inputs -> outputs: pinned tarballs + png.json + provider/probe -> instrumented archive/binaries -> canonical report (§10)
Modes/effects: diagnostic-only build; no package staging, no network beyond pinned downloads, no commits in this slice
Decisions frozen: §4 flags/TUs, §5.3 stages+API, §5.4 counters, §6 modes/stub, §7 tables+IDs, §9 Windows split
Forbidden: normal-recipe changes, upstream patches, LD_PRELOAD/--wrap, suppressions, double-destroy fixtures
Case map: 12c-CORPUS §7.1; 12c-ALLOC-{STATE,CREATE,INFO,ACTIVE}-* §7.2; 12c-LJ/DET §7.3; 12c-CONV-* §7.4; 12c-REPEAT-{200,AFTER-FAULT} §7.5
Observed result: none — desk design only; no command was run for this slice
Compatibility delta: none (macro-off parity is itself a §4.3 case)
Rollback: §12. Reviewer: independent desk review against §1 inputs; Lead gate after verdict
```
