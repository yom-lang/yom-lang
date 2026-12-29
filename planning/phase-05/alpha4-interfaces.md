# Alpha 4: OS and JSON interface proposals

Design only, pending independent review. See [delivery dependencies](../phase-04/acceleration.md#alpha-4--practical-applications),
[stdlib](../../docs/STDLIB.md) and [trusted operations](../../docs/ADR-027.md).
P5.11–15 retain their dependencies and P4 gate. Names below describe proposed
types, not signatures the current module loader accepts.

## F-A4-OS (P5.11–14)

Today the application must embed configuration text. The first target is
`fs.read_text("settings.json")` returning an ordinary `Result`: the caller can
use defaults on `NotFound` without treating corrupt settings as absent.
Use existing `match` and ownership rules. Reads borrow inputs for the call;
results own their storage. No borrowed OS handle, global last error or integer
sentinel crosses the boundary.

| Proposed call | Success | Recoverable failures |
|---|---|---|
| `fs.read_text(path)` | UTF-8 string, preserving BOM and line endings | InvalidPath, NotFound, PermissionDenied, InvalidText, Io |
| `fs.write_text(path, text)` | void after create/truncate, complete write and flush | InvalidPath, NotFound, PermissionDenied, Io |
| `env.get(name)` | `Option[string]`: unset is absent, empty is present | InvalidName, InvalidText, Io |
| `env.args()` | owned `Arguments` in order, excluding executable | InvalidText, Io |
| `process.run(executable, args)` | owned `Output` containing separate stdout/stderr byte buffers and termination | InvalidPath, InvalidArgument, Launch, Capture, Wait |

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
  tail before `crates/yom-cli/src/main.rs` converts options lossily. Test the
  built executable separately; confirm runtime startup can actually supply
  arguments on both hosts.
- `Arguments` needs empty construction, append of an owned string, length and
  checked indexed access returning an owned string or absence. Do not split
  a command line. Require an absolute native executable path, no implicit
  shell or PATH search; exclude Windows batch scripts. Reject NUL arguments.
  Use closed stdin, inherited environment and working directory. Drain both
  pipes concurrently; reap the child even after capture errors. Termination
  is `Exited(code)` (including nonzero) or `Signaled(signal)` on Unix. Preserve
  Windows unsigned exit codes losslessly. Decide capture limits and overflow
  cleanup before implementation.

### Shared prerequisites and parallel fixtures

The bundled catalog, canonical type translation in `yom-driver/src/modules.rs`,
MIR verifier, interpreter, codegen and runtime must agree on error tags,
payloads, owned drop/clone behavior and private operation identities. Review
these together before exposing calls. Reuse existing buffers and outcomes;
do not grant capabilities to similarly named project modules. Decide whether
`Arguments` can reuse planned list storage and how `Output` crosses modules.

After review, split fixtures by row below. Run in unique temporary directories
on Windows x64 and Linux x64, with equivalent interpreter/native results where
supported. Keep one integration owner for the catalog and ABI.

| Track | Required observations |
|---|---|
| Paths/files | `data 雪/a b.json` round-trips exact CRLF bytes; missing vs malformed UTF-8; rename/delete after early return and failed decode; verify handle counts as well as deletion |
| Environment | Child-specific unset vs empty variable, invalid name, non-Unicode native data; compare `-- "" "a b" 雪 --flag` with direct execution |
| Process | Helper echoes exact arguments including quotes and trailing backslashes, emits binary data on both pipes larger than pipe capacity, exits 7; absent executable fails launch; Unix signal and Windows high-bit status |
| Integration | Local library supplies defaults; CLI picks settings path from arguments, persists settings, reads them on a second invocation and reports malformed settings without overwriting them |

## D-A4-3 (P5.15)

Prefer one privately owned JSON tree over waiting for public generic lists
and maps, **if** the compiler can carry an opaque owned value across a bundled
call with verified cleanup. Existing [scalar serialization](../../docs/stdlib/json.md)
remains usable. A string-only API that reparses the document at every lookup
would avoid a type but repeat validation and confuse JSON strings with source
text. A private tree avoids that ambiguity but still needs dynamic storage.

Proposed `json.parse(text) -> Result[Value, JsonError]`, `json.serialize(value)
-> string`, `json.field(value, key)` and `json.at(value, index)` returning
owned optional subvalues on a matching container, with a typed wrong-kind
error. Include checked scalar accessors for configuration. Missing differs
from present JSON null. Preserve object order and exact number tokens; reject
duplicate decoded keys, unpaired surrogates, trailing data and invalid syntax
with a zero-based UTF-8 byte offset. Bound nesting before descending; cover
parse, traversal, clone, serialization and destruction at the agreed limit.

Round-trip `{"name":"雪","items":[null,true,{"n":1.20e+3}]}` by value.
Reject `{"a":1,"\u0061":2}`, `[1,]` and `{"雪":}` (error at byte 7).
Review storage, type transport, limits and dependency cost before selecting
an implementation. If owned transport needs the collections work, leave
P5.15 pending rather than promising full JSON from scalar serializers.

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
