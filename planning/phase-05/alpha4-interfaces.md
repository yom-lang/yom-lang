# Alpha 4: OS and JSON interface proposals

Design only. Independent re-review accepted the revised F-A4-OS direction
on 2026-12-29. [ADR-029](../../docs/ADR-029.md) records owner authorization
for the early OS foundation and its first implementation checkpoint.
See [delivery dependencies](../phase-04/acceleration.md#alpha-4--practical-applications),
[stdlib](../../docs/STDLIB.md) and [trusted operations](../../docs/ADR-027.md).
P5.11–15 retain their dependencies and P4 gate. Names below describe proposed
types, not signatures the current module loader accepts.

## F-A4-OS (P5.11–14)

Today the application must embed configuration text. The first target is
`fs.read_text("settings.txt")` returning an ordinary `Result`: the caller can
use defaults on `NotFound` without treating corrupt settings as absent.
Use existing `match` and ownership rules. Reads borrow inputs for the call;
results own their storage. No borrowed OS handle, global last error or integer
sentinel crosses the boundary.

| Proposed call | Success | Recoverable failures |
|---|---|---|
| `fs.read_text(path)` | UTF-8 string, preserving BOM and line endings | InvalidPath, NotFound, PermissionDenied, InvalidText, TooLarge, Io |
| `fs.write_text(path, text)` | void after create/truncate, complete write and flush | InvalidPath, NotFound, PermissionDenied, Io |
| `env.get(name)` | `Option[string]`: unset is absent, empty is present | InvalidName, InvalidText, Io |
| `env.args()` | owned `Arguments` in order, excluding executable | InvalidText (in-memory snapshot, no I/O) |
| `process.run(executable, args)` | owned `ProcessOutput` containing separate stdout/stderr byte buffers and termination | InvalidPath, InvalidArgument, Launch, Capture, Wait |

### Proposed compiler-known boundary

Allow only these new catalog exports, with default read parameters unless
marked otherwise. The module prefixes identify the catalog, not source syntax.

```text
fs.read_text(path: string) -> Result[string, FileError]
fs.write_text(path: string, text: string) -> Result[void, FileError]
env.get(name: string) -> Result[Option[string], EnvError]
env.args() -> Result[Arguments, EnvError]
env.empty_args() -> Arguments
env.append(mut args: Arguments, take value: string) -> void
env.count(args: Arguments) -> int
env.at(args: Arguments, index: int) -> Option[string]
process.run(executable: string, args: Arguments) -> Result[ProcessOutput, ProcessError]
process.run_streamed(executable: string, args: Arguments) -> Result[ProcessOutput, ProcessError]
process.run_with_limit(executable: string, args: Arguments, max_bytes: int) -> Result[ProcessOutput, ProcessError]
process.stdout(output: ProcessOutput) -> buffer
process.stderr(output: ProcessOutput) -> buffer
process.status(output: ProcessOutput) -> Termination
```

Each row below defines a distinct compiler-known Copy enum. Tags start at 0
in listed order; only termination variants have a payload. Resolve variants
by enum identity, never by spelling alone.

| Canonical identity | Variants in tag order |
|---|---|
| FileError | InvalidPath, NotFound, PermissionDenied, InvalidText, TooLarge, Io |
| EnvError | InvalidName, InvalidText, Io |
| ProcessError | InvalidPath, InvalidArgument, Launch, Capture, Wait |
| Termination | Exited(int), Signaled(int) |

Reserve the six type names above (four enums plus `Arguments` and
`ProcessOutput`) in the type namespace, rejecting redeclaration. This is a
compatibility change requiring explicit ADR approval. No general nominal
export mechanism. The two non-Copy types are sealed owners, each represented
by one non-null native pointer to a runtime allocation, never an integer or
a user-constructible buffer. `Arguments` owns an ordered growable vector of
owned string handles; `ProcessOutput` owns two buffer handles and a termination
tag and integer payload. No live child or OS handle remains in either.
Interpreter values own equivalent vectors and records. Move invalidates the
source; explicit clone deep-copies; drop releases each initialized child and
the container once. Accessors return independent copies; `at` returns absence
for negative or past-end indices. Empty arguments and strings are valid.
Keep existing allocation failure policy. Verify exact owner kinds, mutability,
transfer, result layout and cleanup on all MIR edges before code generation.

Use closed error variants per operation family, independent of localized OS
messages. A failed write can leave partial content; no atomicity or durability
promise. Use scoped host objects and release them on success, errors and early
returns. Existing fatal trap policy still applies. Never perform host effects
in contracts, compilation or editor analysis.

- Keep [std.path](../../docs/stdlib/path.md) singular and lexical. Convert
  strings once at the host boundary (UTF-8 Linux bytes, Windows wide strings);
  reject NUL and empty paths. Preserve spaces, case and separators. Resolve
  relative file paths against the running program's working directory, not
  its manifest. No lossy conversion of native data back to text.
- Reject empty environment names and names containing NUL or `=`. Preserve
  host case rules. `yom run file.yom -- ...` must forward the native argument
  tail before `crates/yom-cli/src/main.rs` converts options lossily.
- `Arguments` needs empty construction, append of an owned string, length and
  checked indexed access returning an owned string or absence. Do not split
  a command line. Require an absolute native executable path, no implicit
  shell or PATH search; exclude Windows batch scripts. Reject NUL arguments.
  Use closed stdin, inherited environment and working directory. Drain both
  pipes concurrently; reap the child even after capture errors. Termination
  is `Exited(code)` (including nonzero) or `Signaled(signal)` on Unix. Preserve
  Windows unsigned exit codes losslessly.

Map missing file or parent to `NotFound`, directories and invalid path syntax
to `InvalidPath`, access denial to `PermissionDenied`, all remaining file
errors to `Io`. Read at most 8 MiB plus one probe byte; overflow yields
`TooLarge` before decoding. Reject malformed UTF-8 or NUL as `InvalidText`.
Flush means hand-off to the OS, not durability. Missing environment name
returns absence; invalid native value returns `InvalidText`. NUL inputs
are defensive adapter tests only: Yom strings already exclude NUL.

Reject nonabsolute executable paths as `InvalidPath`, Windows `.bat`/`.cmd`
case-insensitively as `InvalidArgument`; invoke only native executables on
Windows with an explicit application path. Spawn failure is `Launch`.
No fixed output ceiling. `run_streamed` inherits live stdout and stderr
and returns empty buffers; `run` captures both in memory. `run_with_limit`
applies a caller-selected inclusive per-stream budget. On overflow or pipe failure
cancel both readers, terminate the direct child if running, close pipes,
join workers and wait for the child, returning `Capture`. Readers must be
cancellable even if a descendant retains a pipe. Retry interrupted waits;
unrecoverable wait failure is `Wait` and takes precedence over `Capture`.
Close all owned handles on every path. No timeout or descendant management
is promised for normal synchronous execution.

### Argument startup (P5.13, original baseline)

At `d4478bf` the CLI starts a native child without arguments. The generated
wrapper (`yom-codegen/src/{lib,emit}.rs`) exports zero-parameter C `main`;
it links `yom-runtime/src/runtime.c`, not Rust's process startup. The MIR
interpreter has an input channel but no argument channel.

1. Keep the CLI tail as `OsString` values through `Command::args`. Split at
   `--` **after** the source; retain the existing end-of-options meaning
   before it, including `yom run -- -name.yom`. Preserve later `--` literally.
2. Keep user-facing Yom `main()` unchanged. Propose `argc/argv` on Linux and
   wide CRT startup on Windows (verify `wmain` and linker selection first).
   Preserve binary stream initialization and leak checks. Snapshot native
   units without argv[0], release startup storage before normal leak checks,
   and give the interpreter an explicit equivalent input with an empty default.
   `yom test` children receive no program arguments.
3. Decode strictly on `env.args()`; any invalid element yields `InvalidText`
   before allocating the list. No startup failure solely for invalid text.
   Each successful call yields independently owned values.

Test direct execution and `yom run` with no arguments, an empty argument,
literal `--`, embedded quotes, trailing backslashes, Unicode, invalid Linux
bytes and unpaired Windows surrogates. Check repeated calls and early exits.
Test embedded NUL at the process API, since OS argv cannot represent it.

### Next binding review: arguments only

The [ADR-029 amendment](../../docs/ADR-029.md#argument-bindings-checkpoint)
defines the exact catalog, test build, shared call modes, verifier context,
ABI, fixture matrix and validation. Independent design re-review accepted
the five operations at `57e2e75` for a test-only compiler build.

First vertical fixture: `yom run show.yom -- "" "a b" 雪 --flag`
prints `4`, an empty line, `a b`, `雪`, `--flag`, each LF-terminated.
The same compiled executable and injected interpreter input must agree.
Use a test-only trusted catalog fixture until the real adapter is approved.

| Only in bundled `std.env` | Parameter modes and result |
|---|---|
| `__env_args` | `() -> Result[Arguments, EnvError]` |
| `__env_empty_args` | `() -> Arguments` |
| `__env_append` | `(mut Arguments, take string) -> void` |
| `__env_count` | `(read Arguments) -> int` |
| `__env_at` | `(read Arguments, int) -> Option[string]` |

Resolve capabilities from the trusted catalog entry, never a source filename
or user-supplied module name. Verify exact target, parameter modes and result
identity including payload order. Reject forged targets and substituted owner
kinds before execution. Keep all five calls out of contract predicates.
`__env_args` strictly converts the full snapshot before returning success;
an invalid last argument after valid entries must leave no partial owner.
Check independent repeated snapshots by appending to only one, dropping it
and reading the other. `__env_at` returns an independent owned string on
a hit; test empty string versus absent, including indices -1 and count.
Require early-return cleanup through `?` and zero live allocations after
startup release. Production catalog permissions remain deferred.

### Shared prerequisites and parallel fixtures

The bundled catalog, canonical type translation in `yom-driver/src/modules.rs`,
MIR verifier, interpreter, codegen and runtime must agree on error tags,
payloads, owned drop/clone behavior and private operation identities. Review
these together before exposing calls. Reuse existing buffers and outcomes;
do not grant capabilities to similarly named project modules.

Before dispatch: independent design acceptance, explicit owner authorization
for early scope, ADR and stdlib amendments, then refined ledger orders with
exact allowed files, validation and acceptance dependencies. The Lead owns
shared compiler changes (`yom-resolve`, `yom-types`, `yom-hir`, `yom-mir`,
`yom-codegen`, `yom-runtime`, driver catalog/pipeline), CLI startup and runners.
Land canonical recognition, external signature validation, importer enum
materialization, HIR remapping, descriptors, verified ownership and both
backends together before adapter work. Separate adapter owners may then
write only their assigned `stdlib/std/{fs,env,process}.yom` and corresponding
`crates/yom-driver/tests/os_{fs,env,process}.rs`; path cases belong to fs.
No P5 implementation or phase approval follows from this document.

After review, split fixtures by row below. Run in unique temporary directories
on Windows x64 and Linux x64. Require interpreter/native parity for every
deterministic case on each host. Inject argv, environment and cwd into the
interpreter; isolate native children without changing test-runner globals.
Require `rbuild --profile check` and both Actions hosts. Test private-op
isolation (`E2002`), argument types/modes, contract exclusions including
wrappers (`E2013/E2020/E2019`), unhandled results (`E2025`) vs explicit
discard, unsupported shapes (`E2024`), type collisions, import permutations
and single enum materialization. Check no effects during check/editor/failed
builds. Exercise move rejection, clone independence and live allocation
counts on normal, failure and early returns.

| Track | Required observations |
|---|---|
| Paths/files | `data 雪/a b.json` round-trips exact CRLF bytes; missing vs malformed UTF-8; rename/delete after early return and failed decode; verify handle counts as well as deletion |
| Arguments | Compare `-- "" "a b" 雪 --flag` with direct execution and interpreter injection; see ADR-029 for invalid native units and ownership fixtures |
| Environment lookup (deferred to `env.get`) | Child-specific unset vs empty variable, invalid name, non-Unicode native data and host case rules |
| Process | Helper echoes exact arguments including quotes and trailing backslashes, emits binary data on both pipes larger than pipe capacity, exits 7; absent executable fails launch; Unix signal and Windows high-bit status |
| Boundaries | Files: BOM, NUL, missing parent, directory, denied access, shorter overwrite, injected partial write/flush failure. Args: negative/first/last/past-end index. Process: relative path, batch rejection, EOF stdin, inherited cwd/env, failed wait. Test each byte cap at limit and limit+1, repeated handle counts and child reaping. |
| Integration | Local library supplies a default integer; CLI picks settings path from arguments, persists decimal text, reads it on a second invocation and reports malformed settings without overwriting them. Match each result explicitly. |

## D-A4-3 (P5.15)

Independent re-review accepted this design direction at `e3ab9aa`.
No JSON parser is required by the first OS fixture. The following are research
options only, not part of the proposed OS type set. Target known-schema
configuration and round-trip by value. Enumeration and float conversion
are outside this slice.

Preferred research option: reuse the proposed sealed-owner mechanism, not a
public `buffer`. A caller could build a fake buffer or mutate one after
validation. A `JsonValue` instead owns immutable bytes and a private index of
nodes. No integer conversion, exposed backing store or borrowed subviews.
Only the catalog-bound parser creates a value from text after complete
validation. Store compact serialized UTF-8 with a preorder table of value
spans, optional member-key spans and exclusive subtree ends. Direct children
are scanned in order, skipping descendants via subtree ends; `field` also
compares decoded key bytes. Lookup is linear in siblings visited plus key
bytes examined. Clone and extraction copy only the selected subtree's bytes
and rows, rebasing offsets and indices and clearing the root's incoming key.
Serialization copies just the stored bytes; scalar reads inspect only that
token. Drop frees table and bytes once without recursion. During parsing
use a balanced search tree per object keyed by decoded bytes, bounding
duplicate detection by O((members + decoded key bytes) × log(members + 1)).
Free scratch storage on every exit. Existing [scalar serialization](../../docs/stdlib/json.md)
remains usable. This avoids parsing text on each lookup and does not require
public generic lists/maps.

Proposed read parameters and owned returns:

```text
json.parse(text: string) -> Result[JsonValue, JsonError]
json.serialize(value: JsonValue) -> string
json.field(value: JsonValue, key: string) -> Result[Option[JsonValue], JsonError]
json.at(value: JsonValue, index: int) -> Result[Option[JsonValue], JsonError]
json.as_string(value: JsonValue) -> Result[string, JsonError]
json.as_int(value: JsonValue) -> Result[int, JsonError]
json.as_bool(value: JsonValue) -> Result[bool, JsonError]
json.is_null(value: JsonValue) -> bool
```

Wrong container or scalar kind returns `WrongKind`. Missing key, negative
index or past-end index on the right container returns absence. Present null
is a value. Proposed canonical Copy `JsonError` (u32 tag at 0, int payload
at 8 when present, size 16, alignment 8; exhaustive matching):

| Tag | Variant | Operation and trigger |
|---|---|---|
| 0 | InvalidSyntax(int) | parse: unexpected byte, bad escape, initial BOM at 0 or EOF |
| 1 | TrailingData(int) | parse: first non-whitespace after root |
| 2 | DuplicateKey(int) | parse: opening quote of second decoded occurrence |
| 3 | InvalidUnicode(int) | parse: unpaired surrogate at its backslash |
| 4 | LimitExceeded(int) | parse: first excess byte, container or value |
| 5 | InvalidText(int) | parse: decoded NUL at its backslash, including keys |
| 6 | WrongKind | field, at or as_* on wrong kind |
| 7 | NotInteger | as_int on a decimal or exponent token, including 1.0 and 1e0 |
| 8 | OutOfRange | as_int on integer outside signed 64-bit range |

Offsets are zero-based UTF-8 bytes in the original input, EOF = length.
First reject length above 8,388,608 at offset 8,388,608. Otherwise parse
left to right; check legal value starts before limits, then check limits
before allocation or descent. Reject the 65th simultaneous open container
at its delimiter and the 262,145th value at its first byte (root and every
scalar/container count, keys excluded). Accept RFC 8259 escapes including
`\/`, combining valid surrogate pairs. Compare decoded scalars without
normalization: `é` equals `\u00e9` but differs from `e\u0301`. Preserve
order and exact numeric tokens. Emit no whitespace outside strings; use
`json.quote_string` escapes (short forms, lowercase `\u00xx` for remaining
controls, raw UTF-8 otherwise). Output cannot exceed input length. A BOM
preserved by `fs.read_text` is intentionally rejected.

Proposed future ADR: reserve both names against type declarations, using
ADR-029 shadowing and ownership rules. Allow locals, fields, read/mut/take
parameters, returns and Option/Result payloads; exclude direct array
elements. Merge by canonical identity. Across local modules allow direct
types and exactly the JSON-bearing result shapes above; otherwise E2024.
Bundled calls require exact catalog signatures and verifier bindings;
private operations remain unavailable to user code and contracts.

Round-trip `{"name":"雪","items":[null,true,{"n":1.20e+3}]}` by value.
Reject `{"a":1,"\u0061":2}`, `[1,]` and `{"雪":}` (error at byte 7).
Require rejected forged owners, wrong-kind verifier cases, private-op isolation,
move/clone and allocation parity across both hosts and backends. Test each
limit and limit+1, a maximal common-prefix key set, repeated extraction after
parent drop, and cleanup after partial failure. ADR-029 does not reserve
either JSON name. Require separate ADR approval, refined P5.15 scope and
dependency/gate authorization before implementation.

## Project editor follow-up (design only)

Build on P5.18 native path identity. Keep the existing buffer-only editor API
for untitled files and clients without explicit project trust. For trusted
local files, use the compiler's manifest loader and substitute unsaved text
only for already selected canonical source paths. Read manifests from disk.
Resolve workspace authorization for sibling dependencies, symlinks and network
paths before enabling reads; rejecting remote URI authorities alone does not
constrain paths in manifests. No writes, subprocesses or program execution.

Keep source IDs paired with their own snapshot, native path and text. Resolve
imported calls to exporter declarations, not importer placeholders. Exclude
placeholders from bare completion. Convert UTF-8 spans to UTF-16 using the
target text. Publish only to open documents at their current version; anchor
closed dependency errors on the import with a related location. Refresh
importers when overlays change or close. Invalidate stale queries on dependency
changes even when the importer's own version stays constant.

Before implementation refine a separate work order for driver, resolver,
CLI and VS Code. Cover sibling projects with spaces, CRLF and emoji, unsaved
signature changes, close-to-disk fallback, trust revocation, denied paths,
private exports, shadowing and stale replies. Run `rbuild --profile check`,
`rbuild --profile editor` and native Windows/Linux host checks.
