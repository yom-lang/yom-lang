# Runtime

The [argument operation ABI](ADR-029.md#native-and-interpreter-execution)
separates raw startup units from validated owned strings.

Small Rust runtime linked as static archive where possible. Expose versioned internal C ABI for allocation, RC, weak upgrade, strings, panic, IO and scheduler. Allocator uses platform allocator initially; alignment and overflow checked. No hidden tracing GC. Runtime metadata records payload layout and drop function. Panic prints span and terminates immediately (Linux `abort()`, MSVC `_exit(1)`; see the abort-only section below). Debug instrumentation tracks allocation counts and leaks; release checks retain memory safety. Async runtime may wrap proven Rust libraries rather than custom reactor; evaluate Tokio versus smaller executor at phase gate. Runtime ABI internal, compiler/runtime versions must match.

Contract failure reports clause metadata and terminates immediately; no cleanup guarantee on a fatal exit. Structure, function-parameter and loop invariant failures use the `invariant failed` category with the invariant clause span and the name of the function whose check failed (ADR-028 covers parameter entry, `mut` parameter exit and method return-value checks; test bodies without a function symbol keep the unnamed form).

## Owned native outputs (ADR-038)

`yom_buffer_data` borrows the private backing bytes only until the call
returns. Pair it with `yom_buffer_len`; empty buffers may have a null data
pointer. A null handle also gives null/zero. Neither transfers ownership.
Generated code uses a tracked, zero-filled `yom_alloc(capacity, 1, line,
column)` scratch block, and frees it once after constructing either result.
Only on status zero, `yom_foreign_copy(data, length, capacity, text, line,
column)` checks the unsigned length before any byte access. It returns
null for a null source, excess length or invalid UTF-8 in text mode.
Otherwise it copies exactly the prefix, preserving embedded NUL, into a
fresh counted string or tracked buffer with its own storage. Empty success
is a non-null owner. Normal allocation traps and active-variant drops apply.

## Phase 2 runtime implementation

The C ABI runtime shim (`crates/yom-runtime/src/runtime.c`) provides:

- Checked allocation (`yom_alloc`/`yom_free`) with zeroing, alignment/size
  validation, allocation-failure traps and allocation/deallocation/live
  counters (`yom_alloc_count`, `yom_free_count`, `yom_live_allocations`).
  The aligned pair is `_aligned_malloc`/`_aligned_free` on MSVC and
  `aligned_alloc`/`free` elsewhere; both use the size rounded up to a
  multiple of the alignment, and every allocation path goes through the
  pair, so deallocation always matches allocation.
- `yom_runtime_init(void)` (P3.21, ADR-026): generated Windows
  main/test wrappers and native Windows C probes call it first, before
  any I/O. On MSVC it sets the three CRT streams (`stdin`, `stdout`,
  `stderr`) to binary mode once at startup, so explicit LF output is
  never translated to CRLF and input bytes (lone CR, byte 0x1A) reach
  `yom_read_line` untranslated. Invalid streams and failed mode
  changes are handled explicitly before any translated I/O: `stderr`
  is switched first so a later stdin/stdout failure can be reported on
  it as `fatal error: runtime initialization failed` and exit 1
  through the shared fatal helper; if `stderr` itself is invalid or
  its mode change fails, termination is silent with status 1 rather
  than writing to an untrusted stream. On Linux the symbol exists and
  performs only the non-NULL stream validation.
- `yom_check_leaks`, invoked by generated `main`/test entry wrappers before a
  normal exit; any live allocation prints `fatal error: memory leak: N
  allocation(s) still live` to stderr and terminates through the shared
  fatal helper (never a normal return).
- Owned UTF-8 string helpers (`yom_string_new`, `yom_string_drop`,
  `yom_string_clone`, `yom_string_concat`, `yom_string_len`). Strings are
  counted UTF-8 ([ADR-037](ADR-037.md)). One handle points into one
  allocation: eight private length bytes, payload, trailing zero.
  The count excludes the terminator and includes embedded NUL. Only
  managed handles support length lookup and `yom_string_drop`. Generated
  code uses counted `_string` wrappers for JSON and OS calls. Native
  names reject embedded NUL before host calls. Rebuild objects and runtime together.
  Primitive hash helpers `yom_hash_int` (value-preserving 64-bit integer hash)
  and `yom_hash_string` (FNV-1a 64-bit over the counted UTF-8 payload:
  exactly `yom_string_len` bytes, including embedded NUL bytes and
  excluding the trailing terminator) implement the compiler-synthesized
  `Hashable.hash` functions.
- `yom_read_line(char **out, line, column)` for the trusted
  `__read_line` operation (P3.23, ADR-020): flushes stdout first
  (a sticky prior flush failure, not just a failed flush now, is
  `Io` before anything is read), then reads one stdin line into
  bounded stack scratch (65,537 retained bytes maximum; excess
  latches while draining through LF/EOF, stream failure anywhere is
  `Io`, and an interrupted read retries after `clearerr` with the
  errno captured fresh per attempt). On
  success it returns −1 and stores an ordinary owned string through
  `yom_string_new` (the only tracked allocation) in `*out`; otherwise
  it returns the `InputError` tag (0 `EndOfInput`, 1 `Io`,
  2 `InvalidText`, 3 `LineTooLong`) with `*out` NULL and never
  returns partial data. Length is judged before encoding; payloads
  are validated as strict Unicode-scalar UTF-8, including U+0000.
  `yom_string_byte_at(string, index, line, column)` is the checked
  byte access behind `__byte_at`: the byte at a byte index against
  the string's stored byte count, or the bounds-check trap (kind 5)
  like `yom_buffer_get`. The MIR interpreter models the same line
  and byte rules over an injectable `Read` stream (deterministic
  empty EOF by default), allocating the result string only on
  validated success, so interpreter/native allocation counts agree.
  On Windows this relies on `yom_runtime_init` having set stdin to
  binary mode first, so CRLF arrives as data for the rule above and
  byte 0x1A is not translated to EOF by the CRT; the Windows C probes
  in `crates/yom-runtime/tests/windows.rs` pin the raw byte cases
  (CRLF, lone CR, 0x1A, malformed UTF-8, NUL preserved as text, unterminated
  final line, clean EOF), a write-only stdin reported as `Io`, and a
  failed prompt flush that reports `Io` without consuming stdin.
- `yom_int_to_string(value, line, column)` for the `to_string(int)`
  fallback builtin (P3.22): formats the signed 64-bit value as minimal
  ASCII decimal into a stack buffer using unsigned magnitude arithmetic
  (so `-9223372036854775808` converts without overflow), then returns an
  ordinary owned string through `yom_string_new`, so allocation counting,
  failure traps and drop conventions are exactly those of other strings.
  `len` needs no runtime helper: native code materializes the count from
  the operand's static array type.
- Dynamic byte buffers (`yom_buffer_new`, `yom_buffer_push`, `yom_buffer_get`,
  `yom_buffer_len`, `yom_buffer_clone`, `yom_buffer_drop`, `yom_buffer_reserve`)
  with geometric capacity growth, checked capacity arithmetic, bounds-checked
  `get`, matching deallocation and allocation-failure traps.
- [ADR-029](ADR-029.md) sealed owners use 8-byte handle slots and 16-byte
  leaf descriptors: kind `6` owns the argument vector and its strings;
  kind `7` owns two distinct byte buffers plus an exit or signal tag and
  signed 64-bit status. Clones and accessor results own independent storage.
  The startup snapshot is separate: it preserves native units after argv[0]
  until release before leak checking. Test entries capture an empty list.
- [ADR-030](ADR-030.md) adds sealed `JsonValue` descriptor leaf kind `8`:
  one tracked container owns compact immutable UTF-8 bytes and a private
  preorder node table (three tracked allocations; clone and present
  extraction copy all three, drop frees them once). Native JSON operations
  `yom_json_parse`, `yom_json_serialize`, `yom_json_field`, `yom_json_at`,
  `yom_json_as_string`, `yom_json_as_int`, `yom_json_as_bool`,
  `yom_json_is_null`, `yom_json_clone` and `yom_json_drop` match the
  interpreter's parser, canonical serializer, error tags/offsets, bounds
  and allocation counts. `JsonError` is a compiler-known 16-byte Copy enum
  (u32 tag at 0, optional int payload at 8); `JsonValue` is never
  user-constructible and holds no host resources.
- Self-contained type descriptors emitted by codegen for recursive
  `yom_clone_value` and `yom_drop_value`. Descriptor struct field offsets and
  array strides use the checked physical handle-slot storage layout from
  `yom-types` (struct/array/string/buffer slots are 8-byte handles; scalar
  elements keep their target size). Struct fields and array elements are
  cloned/dropped recursively in reverse declaration/element order; zeroed
  uninitialized owned slots are skipped, supporting partial initialization and
  partial drops. Copies of Copy-typed structs/arrays deep-copy their payloads
  through these descriptors.
- Stage 5 collections (ADR-040): `yom_list_new`/`push`/`pop`/`remove_at`/
  `insert`/`get_copy`/`set_copy`/`contains`/`clear`/`drop`/`clone` and the
  corresponding `yom_map_*`/`yom_set_*` helpers store slots in one tracked
  allocation per collection with checked growth. Lists start at capacity 4;
  maps and sets are open-addressed tables of capacity 8 starting at 75%
  occupancy, with linear probing and tombstones. Descriptor kinds `10`
  (List), `11` (Map) and `12` (Set) carry slot layout plus recursive child
  descriptors for element/key/value clone and drop; primitive collection
  contents need no child descriptor. Hash/equality callbacks are generated
  thunks around resolved `Hashable.hash`/`Equatable.equals` functions.
- Stage 6 iteration (ADR-041) adds no new runtime descriptor kind or ABI for
  user types. Codegen emits direct range branches and calls
  `yom_array_iter_next`/`yom_list_iter_next`/`yom_map_iter_next`/
  `yom_set_iter_next` for array/List/Map/Set steps and
  `yom_array_write_back`/`yom_list_write_back` for mutable element write-back,
  using existing collection descriptors (kinds 10-12) for recursive drop.
  Array writeback receives the verified static array length and rejects
  negative lengths or out-of-range slot indices before touching the slot
  (List writeback bounds-checks against the live list length); both helpers
  are no-ops for such malformed inputs. Read/Mut steps copy the slot into the
  borrowed loop client without cloning
  a handle; Take zeroes/deletes the taken slot (Map also drops its value once
  and clears the slot; Map/Set decrement length), so the hidden loop owner is
  released by the ordinary guarded drop path at loop exit without double
  drops or per-element allocation. Writeback compares slot bytes, is a no-op
  for an unchanged shared handle, and otherwise drops the replaced stored
  value once before storing the new owned value. Custom `Iterator[E]` loops use
  the ordinary verified call ABI for `next(mut it)` and `Option` dispatch;
  the interpreter models the same slot clear, write-back drop and allocation
  counts so both backends agree on normal and early exits.
- Enum descriptors (P3.06, ADR-012) use descriptor kind `5` with the same
  16-byte header (`size`, `align`, `kind=5`, `reserved=0`, `a =
  variant_count`, `b=0`). Variants follow in declaration order as `u32
  discriminant`, `u32 child_count`, then child records `(u32 offset, u32
  descriptor_length, descriptor bytes)` in reverse payload order — the
  struct child encoding, with child descriptors only for heap-handle
  fields. `yom_drop_value` and `yom_clone_value` read the active `u32` tag
  at payload offset 0, select that variant's record, and drop/clone only
  its active payload children before freeing/copying the enum allocation;
  inactive union slots are never inspected, and unit variants have no
  children. No new runtime symbols and no ABI signature changes: kind 5 is
  handled inside the existing `yom_drop_value`/`yom_clone_value` entry
  points, and allocation counting is unchanged (one allocation per enum
  value, plus one per deep-cloned heap child).
- Pattern matching (P3.07) needs no new runtime entry point either: native
  dispatch loads the `u32` tag at offset 0 and compares it against each
  edge's discriminant in generated code, and `EnumUnpack` loads each
  active payload field at its checked offset, then retires the shell with
  the existing `yom_free` (one deallocation, fields transferred without
  dropping or cloning). The interpreter models the same events, so
  allocation counters and leak checks agree on both backends.
- `crates/yom-driver/tests/aggregate_sanitizers.sh` runs a reproducible Linux
  ASan+UBSan smoke against `target/debug/yom`. It sets `YOM_CC` to a temporary
  wrapper that links the current `crates/yom-runtime/src/runtime.c` with
  sanitizers instead of the embedded runtime archive, and checks aggregate
  clone/drop cleanup. Coverage is limited to the C runtime and its descriptor
  recursion; Cranelift-generated instructions are not instrumented.

The MIR interpreter models the same allocation events (including buffer
capacity storage allocations/frees) so allocation counters agree between
interpreter and native runs, and performs the same normal-exit leak check.
Bounds checks, allocation-failure checks and invariant checks remain enabled in
debug and release builds; no option disables them.

Resources (P3.11, ADR-021) need no new runtime entry point and no ABI
change: the destruction hook is ordinary generated code invoked
through the existing mutable-receiver ABI immediately before the
self-contained descriptor drop releases the fields. Native code
passes the address of the owner's stack slot (the same slot-pointer
convention as every `mut self` call) and calls the verified hook
function; the interpreter invokes the same verified hook symbol with
the live owner handle before its modelled `drop_value` releases
fields in reverse declaration order. Because the hook runs before
either release path frees anything, allocations made by the hook
itself and the owner's own shell plus owned fields are all still
live inside `close` — `live_allocations()` observed there counts the
shell and its string fields above any pre-construction baseline, and
the delta returns to zero once the drop completes. Hook identity
comes from the verified MIR metadata (`MirStruct::destruction_hook`),
never from a runtime callback registry or the `close` spelling, and
the C descriptor recursion is unchanged (resources cannot be stored
nested, so `yom_drop_value` never meets one inside a container).

## Abort-only traps (P3.14, ADR-024)

A trap is a terminal abort, not an unwind. It covers the safety traps
(assertion, bounds, arithmetic, allocation and unreachable) and the
contract failures (precondition, postcondition and invariant): on either
backend the failing check preserves exactly the stdout emitted before
it, reports the stable category and source line/column, and stops the
program. There is no conversion to `Err`, no resumed execution and no
guaranteed further cleanup: live owners are not dropped after the trap
point, a destruction hook that traps is not retried, owners whose drops
were still pending (including an outer owner behind a failing inner
hook) do not close, and caller continuation does not run. The
normal-exit leak check is skipped on this path, so an abort prints no
leak diagnostic.

Native code implements the boundary in the trap entry points above: the
runtime flushes stdout, writes the single
`fatal error: <category> at line <line>, column <column>` line to stderr
(contract clause failures and invariant failures in named functions name the
function; for example ``fatal error: invariant failed in function `inspect` at
line 3, column 5``), and terminates immediately through the one shared fatal helper used by
every fatal path including leak failures: `abort()` on Linux and
`_exit(1)` on MSVC (ADR-026), which avoids UCRT abort dialogs, extra
messages and status 3 while a normal `return 3` still exits 3. The
Linux host termination (signal) is not part of conformance and is never
compared; the differential contract is stdout, trap category and source
position. The Windows probes pin the MSVC status as exactly 1 with the
diagnostic on stderr and prior stdout flushed. The interpreter
models the same boundary without aborting its host: it returns the trap
kind and span together with the stdout prefix emitted before the check.
Normal exits keep the existing guarantees: guarded drops and hooks run
exactly once on fallthrough, return, `?`, `break` and `continue`; on
return paths they run before postconditions on the shared exit path.
The boundary is pinned by `fixtures/phase-3/resource-abort/`
(`body.yom`, `hook.yom`, `bounds.yom`) through subprocess differential
tests in `crates/yom-driver/tests/resource_abort.rs`, in debug and
release builds.

## Opt-in contract failure details (P3.33, ADR-025)

`yom_contract_trap` is retained unchanged for every contract
failure that is not an eligible top-level integer equality in a
`requires`/`ensures` clause. Eligible failures instead call the
additive C entry point
`void yom_contract_trap_details(int64_t kind, const char *function, int64_t line, int64_t column, const char *labels, uint64_t unsigned_mask, uint64_t left, uint64_t right, uint64_t v0, uint64_t v1, uint64_t v2, uint64_t v3)`
declared by codegen through the selected target's C calling
convention (SystemV on Linux; the same signature on Windows x64,
where the trailing arguments travel on the stack — pinned directly
by `contract_trap_details_uses_full_c_abi_and_extrema` in
`crates/yom-runtime/tests/phase2.rs`, which checks signed/unsigned
extrema in exact text and JSON on both hosts).
`kind` is the existing clause code (0 precondition, 1
postcondition); `labels` is a static NUL-terminated
comma-separated label list (empty for no inputs); bits 0–5 of
`unsigned_mask` mark the left, right and v0–v3 slots as unsigned;
unused value slots are zero. Codegen sign/zero-extends each
operand to 64 bits at its declared width, so signed bit patterns
(including signed minimum) and unsigned maxima reach the runtime
losslessly with no recomputation in generated code.

The runtime prints the identical fatal line first, then — only
when the exact environment value `YOM_CONTRACT_DETAILS` is `text`
or `json` — one detail line preformatted in a bounded stack
buffer (complete line including LF at most 2048 bytes; on
formatting failure or excess no second line), flushes stderr and
terminates through the shared fatal helper. Every other environment
value means off, matching the default no-leak output byte for byte. The text encoding is
`contract details: left=L right=R` plus ` LABEL=VALUE` per input;
the JSON encoding is the version-1 object specified in
[CONTRACTS](CONTRACTS.md). The MIR interpreter mirrors the
structured fields through `run_main_with_details` without
changing any execution outcome.

Bundled `std.testing` integer assertions (ADR-027, P3.40) call
`void yom_assert_int(int64_t actual, int64_t expected, int64_t invert, int64_t line, int64_t column)`
at the caller's site: a passing check returns normally, and a
failing check prints `testing assertion failed: actual A, expected
E` (or `expected different from E` when inverted) to stdout, then
traps through `yom_trap` kind 3 at the caller line/column. The
interpreter prints the identical stdout line before trapping with
the call span, so stdout and trap category agree across backends.

## Bundled library operations (P3.40, ADR-027)

The expanded bundled catalog adds these narrow C ABI helpers, mirrored by
the MIR interpreter with matching allocation and trap behavior:

- `char *yom_string_slice(const char *string, int64_t start, int64_t end,
  int64_t line, int64_t column)` copies `[start, end)` from validated
  string bytes into a fresh owned string. Negative or out-of-range
  offsets, `end < start`, and either offset inside a UTF-8 continuation
  byte trap as bounds checks (kind 5), like `yom_string_byte_at`.
- `char *yom_decode_utf8(const YomBuffer *buffer, line, column)` returns
  a fresh validated string when the buffer is empty or valid UTF-8,
  including embedded NUL. Invalid nonempty input produces an empty private
  sentinel that the `std.bytes.decode_utf8` Yom wrapper turns into
  `Option.None`; valid empty input becomes `Option.Some("")`. A NULL
  buffer or non-null length with NULL data traps as a bounds failure
  (kind 5).
- `YomBuffer *yom_encode_utf8(const char *text, line, column)` copies
  UTF-8 text into a fresh owned buffer with ordinary buffer capacity
  allocation accounting; a NULL text pointer traps as kind 5.
- `int64_t yom_write_stream(const char *text, int64_t diagnostic)` writes
  all bytes and flushes either stdout (`diagnostic == 0`) or stderr
  (otherwise), returning the byte count or `-1` on a stream failure.
  On non-MSVC hosts it ignores `SIGPIPE` only around the single-threaded
  write and restores the inherited disposition; `std.io` and `std.log`
  translate `-1` to `InputError.Io`. Windows streams are binary through
  `yom_runtime_init`.
- `int64_t yom_monotonic_ns(line, column)` and
  `int64_t yom_unix_ns(line, column)` read the monotonic and wall clocks.
  Linux uses `clock_gettime(CLOCK_MONOTONIC/CLOCK_REALTIME)`; MSVC uses
  `GetTickCount64` and `GetSystemTimeAsFileTime` rebased to 1970. Range
  overflow traps as kind 1, and operating-system clock failure traps as
  the new kind 8 (`system clock unavailable`), never a fabricated zero.
  The interpreter uses a process-local `Instant` origin and
  `SystemTime`; only differences of monotonic readings are meaningful.

`crates/yom-driver/tests/aggregate_sanitizers.sh` extends its
ASan+UBSan-private-runtime coverage to the library fixtures (`buffers`,
`paths`, `text`, `data`, `outcomes`, `numeric`, `numeric_edges`, `clock`).
As before, only the C runtime is instrumented, not Cranelift output.

## Target reporting (P3.20)

The runtime reports the triple its embedded archive was built for:
`crates/yom-runtime/build.rs` exports Cargo's `TARGET` verbatim as
`YOM_RUNTIME_TARGET_TRIPLE`, exposed as `yom_runtime::target::BUILD_TARGET_TRIPLE`.
On the supported Linux GNU builder that value is `x86_64-unknown-linux-gnu`
(archive `libyom_runtime.a`); "Linux" alone does not imply GNU — a runtime
built for any other triple (for example a musl target) is reported as-is and
the driver rejects it as unsupported until a descriptor for it exists. The
driver parses that string through the shared codegen descriptors and compares
it with the selected target through its single compatibility gate before
emission or linking (production passes the real reported triple; tests inject
triples through the same gate), so a wrong or unrecognised runtime archive is
rejected with no object, executable or linker invocation. The build script
selects the toolchain from Cargo's `TARGET` (P3.21, ADR-026): Linux GNU
keeps `cc -std=c11 -O2 -fPIC` plus `ar` (`libyom_runtime.a`); a native
`x86_64-pc-windows-msvc` build uses `cl.exe /std:c11 /O2 /MT /W4` and
`lib.exe` to produce `yom_runtime.lib`, embedded under the matching
cfg-gated name in `src/lib.rs`. The MSVC branch therefore requires the
x64 developer environment to be initialized in the step running Cargo
(`cl.exe`/`lib.exe` on `PATH` with `INCLUDE`/`LIB` set, as the Windows
validation workflow does); `/MT` is used consistently for the runtime
archive, generated programs and C probes so one static CRT is linked.
