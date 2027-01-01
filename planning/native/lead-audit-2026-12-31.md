# Yom Native Interface: Lead readiness audit

31 December 2026 · `ni/yni` at `1d95d19` (implementation `427dac4`) ·
Alpha 5 comparison `dx/alpha5` at `7b5a7ec`. Conducted by the Lead directly.
This is a technical assessment and proposed sequence, not an ABI specification,
phase approval, release decision or authorization to start implementation.

## Decision

Pause new library integrations. Keep HTTP, zlib, PNG and the SQLite harness
as regression cases. **YNI is ready for a narrow class of synchronous value
calls, not as a general library platform.** The next milestone is an ordinary
Yom package that can publish and consume rich, checked types without a native
dependency. Build the corresponding native transport only after that works.

We currently conflate three questions:

1. Can a programmer express the API in Yom and import it elsewhere?
2. Can a trusted adapter transport the necessary values, failures and lifetimes?
3. Has a particular provider implemented and qualified that operation?

For example, `Result[Image, ImageError]` needs language work. Receiving
dimensions and pixels atomically needs transport work. Selecting a zlib
compression level is largely provider work. Adding operations now would
multiply private conventions for all three.

**Definition of success:** ordinary imports, documented types and meaningful
errors, no application-side byte unpacking, no integer handles, no duplicate
effects, predictable memory and cleanup, and consistent CLI/editor behavior.
Package authors should not have to read the compiler or write ABI glue.
Do not remove bounds, purity checks or ownership restrictions simply to make
more APIs compile. Replace each artificial limit with a verified capability.

## Evidence and limits

I traced source resolution through import checking, HIR relocation and
specialization, MIR lowering, ownership, verification, native emission,
runtime, linker and interpreter. I also inspected the SDK, provider recipes,
standard modules, editor path, CI and task dependencies. Paths below refer
to `1d95d19` unless marked otherwise. This is a focused architectural audit,
not exhaustive validation of every compiler pass, target or upstream library.

**New Linux probes.** Isolated `YomYNI01`, staged CLI from the accepted
07A work, `rbuild python3 lead_audit.py`, jobs
`20261231T045800Z-fdb208e0162e` and `20261231T045920Z-967e34adf936`.
The temporary harness used `yom check` on small sources and the SDK's
`validate` function; it did not execute providers. The table records the
individual outcomes, including expected rejections, not merely job success.
These probes were not repeated on Windows.

| Experiment | Observed | Interpretation |
|---|---|---|
| Local struct with `width: int`, `pixels: buffer` returned in `Result[Image,int]`; local enum `Error` in `Result[void,Error]` | Both check | Local representations exist. |
| Source library `pub fn get()` called as `lib.get()` | `Result[buffer,int]` checks; `Size`, `Result[Size,int]`, `Result[bool,int]`, `Result[void,int]`, `Result[int,string]`, `Option[buffer]` all E2024 | Package transport, not simply ABI or local syntax. `Size` was public. |
| `fn use_size(s: lib.Size) -> int` | E1101 at `.` | Inference alone cannot support annotations or republishing. |
| Return `x` directly in `fn conv(x: A) -> B` for `u8 → int`, `i64 → int`, `int → u8`, `float → f64` | E2005 in all four | Distinct types, including equal-width names. Implicit rejection is desirable. |
| `resource Token` with private close, `open() -> Result[Token,int]` | E2026 | A general fallible owner factory is blocked inside Yom. |
| `ensures result == buffer_len(b)` in a function returning the length | E2013 | Useful observations need reviewed purity rules. |
| `List[string]`; public `identity[T]` | E2006; E2032 | No usable generic collection/export path on this branch. Do not extrapolate to all Alpha 5 work. |
| `std.fs` then `fs.read_bytes("a")` | E2024 | The first step of a file-based PNG app already lacks a standard operation. |
| SDK schema 2 export `requires`, `test` or `import`, valid matching symbol and `["int"]` | Validator accepts all; `lib.requires(1)` gives E1101 | Confirmed tooling inconsistency: generated names need to be usable in source. |

To reproduce the package probes, make sibling `app` and `lib` source
manifests with matching names, `schema_version = 1`, version `0.1.0`,
`entry = "main.yom"` and `lib = { path = "../lib" }` under the app's
`[dependencies]`. Return an appropriate constructor from `pub fn get()`
in `lib`; in `app`, `import lib`, bind `let x = lib.get()` in `main` and
use `discard_result(x)` for Result probes. **Reference the export**: an
unused import alone does not test it. Run only on an approved builder.

**Existing evidence reused.** [07A](YNI-07A.json) workspace job
`20261231T044020Z-bb1813bcd530` and [both NI jobs](https://github.com/yom-lang/yom-lang/actions/runs/52902974315)
at `427dac432657de98abd57e2cf16c82d35d50e199` (Windows `163781944726`,
Linux `163781945014`) passed, including real archive-only PNG through a Yom
wrapper with exact RGBA, malformed input and zero net live Yom allocations.
This is not proof of native memory safety, performance or general composition.
`git merge-tree` for `7b5a7ec` and `1d95d19` produced tree
`0fc1300672fdf4d7741db03dc3f6e82aa0ca2ced` without conflicts. No merged
build, new benchmark or Alpha 5 merge was performed.

### What the existing fixtures should prove next

| Fixture | Current behavior or provider choice | Foundation test before expanding coverage |
|---|---|---|
| [HTTP](../../native-lab/http_body/src/provider.rs) | Plain GET, five-second timeout, no proxy or redirects. Non-success responses and I/O failures both become `3`. HTTPS is a provider configuration and qualification question, not inherently blocked by the ABI. | Return status, repeated headers and body together. Keep a 404 distinct from a timeout. Count requests to detect accidental replay. |
| [zlib](../../native-lab/zlib/provider.c) | One-shot compression at the default level and decompression. A level parameter could already be an `int`. | Check range conversion across hosts, distinguish bad input from output limits, then process more than one output chunk with bounded memory. |
| [PNG](../../native-lab/png/png.json) | Dimensions are a separate eight-byte result. Decode and encode each reserve up to 16 MiB. | Decode once into an owned image. Validate dimensions against pixel length without overflowing; reject inconsistent metadata before publishing the owner. |
| [SQLite](NI-03.md) | The C harness exercises connection and statement lifetimes. It is not a public Yom database API. | Make open and prepare fallible, keep the parent alive while a statement exists, and verify exactly one release on each normal or recoverable exit. |

## 1. Language and compiler

### Public types are the first dependency

`crates/yom-parser/src/parser.rs:326` accepts `pub struct`. That does not
establish a usable imported type. `yom-types/src/check.rs:7313,9574`
materializes selected canonical types; structs have no canonical key and
user enums have no general export path. `yom-driver/src/pipeline.rs:1801`
admits specific signatures, including just three new `Result[T,int]`
families. `modules.rs:2504–2563` coalesces canonical enums while relocating
and appending structs. The source boundary and the native boundary are
different. Expanding the driver's match arms alone will not solve either.

**Proposal:** introduce one checked public interface model, initially
in memory. Key nominal declarations by resolved package/module identity
plus declaration identity, and instances by that key plus ordered type
arguments. Separate user declarations from compiler-defined constructors.
Never identify a type by printed name, field shape, local `SymbolId` or
layout alone. Resolve type paths using existing import qualifiers. Keep
primitive and compiler-defined types explicit. Preserve alias/diamond
identity and make diagnostics show both defining modules.

* First deliver concrete public structs, user enums, field reads, variants,
  patterns, and recursive composition through `Option` and `Result`,
  including unit success and non-integer errors. Define public field,
  construction, mutation, method and default visibility before coding.
  A public read must not grant unchecked mutation or construction. Reject
  private type leakage at the declaration, including nested type arguments.
* Import only the reachable checked interface. Reserve identities before
  resolving fields; reject impossible by-value cycles and overflowing layouts.
  Reuse `yom-types/src/layout.rs` checked arithmetic. Relocate methods,
  field defaults, invariant owners, hook symbols and clause spans with their
  defining declaration. Intern one physical layout per concrete identity.
* Test same name/same fields in distinct modules, diamond re-export, local
  shadowing, owner fields, moved and borrowed values, generic wrappers,
  explicit annotations, match exhaustiveness and invariant failure across
  calls. Require no artifact on invalid input and no internal error.
* Validate a library surface without requiring a downstream caller. Today
  the driver works from referenced external functions. Give authors a
  diagnostic naming the exact unsupported nested component and both spans,
  rather than the generic E2024 instruction to use supported forms.

### Alpha 5 is an active dependency

At `7b5a7ec`, the Alpha 5 changes include `yom-types/src/check/generics*`,
`check/traits.rs`, resolver, parser, HIR specialization and module remapping.
Private specialization, trait bounds and concrete implementations are not
equivalent to exporting templates. Coordinate a common identity model before
editing those sites. Keep trait coherence, inherited contracts and method
selection in the checked defining context; specialize once per concrete key
with deterministic ordering, recursion and work budgets. Do not expose
generic layouts, trait objects or provider types through YNI.

First qualify a concrete public wrapper that uses a private generic helper.
Then qualify public generic signatures and trait implementations separately,
including conflicting implementations and cross-module contract failures.
Run a temporary integrated build and conformance suite before actual merge.

## 2. Conversions, bytes and standard library

Yom already models signed and unsigned widths, `usize`, `int`, `float`,
`f32`, `f64`, `bool`, text and bytes (`yom-types/src/primitive.rs:9–44`).
The gap is a consistent operation on values. `std.convert` currently parses
decimal `int`; contextual literal typing and `to_string(int)` are not a
conversion system. `native-lab/png/main.yom:11–20` counts to each byte,
up to 255 loop iterations per byte, just to read dimensions.

**Proposed policy** (names illustrate semantics, not existing syntax):

| Conversion | Rule |
|---|---|
| Integer → integer | If the entire source range fits, explicit total conversion (`u8 → int`, `u32 → i64`). Otherwise a checked operation returning `Result[T,ConversionError]` (`u64 → int`, signed → unsigned, narrowing). |
| Same representation, different names | Keep `int`/`i64` and `float`/`f64` source distinctions for compatibility; explicit exact conversion. Decide aliases only after checking overload, trait and type identity impact. |
| Target widths | Resolve `usize` against the selected target, not the build machine. Bind C `long`, `size_t` and signedness from actual headers. Windows x64 and Linux x64 do not agree on `long`. |
| Floating point | Separate exact and rounded operations. Specify precision loss, rounding, signed zero, non-finite inputs, overflow and fractional float-to-int. Reject invalid input before a target conversion can trap. |
| Boolean, enums and flags | No truthiness or arbitrary integer-to-enum casts. Define exact wire values, validate discriminants and unknown flag bits, and use checked package mappings. |
| Text and bytes | UTF-8 encode/decode is distinct from numeric parsing and byte reinterpretation. Preserve embedded NUL internally; reject it before terminated OS APIs. Distinguish absent, empty and invalid. |
| Lossy and raw operations | No implicit wrapping, saturation, bit reinterpretation or pointer conversions. Any intentional lossy operation gets a separate explicit policy and tests. |

Use one source/target classification table, one checked lowering path
and verified conversion semantics for constants, runtime expressions and
generated adapters. Start with integer conversions: use type ranges, not
a hand-written list of pair exceptions. Evaluate operands once. Test every
`u8`, min/max and representable neighbors for each target, negative to
unsigned, `2^24`/`2^53` precision boundaries, and interpreter/native parity.
Keep parse errors distinct from range and encoding errors.

**Standard library gaps:**

* `stdlib/std/fs.yom` is text-only. Add owned binary read/write with
  explicit size policy and short I/O errors, then reader/writer abstractions.
  `std.bytes` supplies owned UTF-8 conversion, search, slice and concat;
  slice/concat loop byte by byte. Add checked little/big-endian reads and
  writes, bulk append/copy, reserve and range operations. Check
  `offset <= length` then `width <= length - offset`; malformed input must
  be recoverable. Keep borrowed views scoped; defer escaping slices.
* `std.collections` implements byte-set operations, not general collections.
  Coordinate `List[T]`, maps, sets and iteration with P4.14–16. Start with
  ordered collections of owned records; HTTP headers can repeat and must
  not be collapsed into a one-value map. Specify element moves, drop after
  partial construction, iterator invalidation, capacity overflow and order.
* `std.result` specializes `Result[int,InputError]`; `std.option` specializes
  int and string. Replace duplicated helpers with checked generic versions
  when public generics support them. Preserve existing names during migration,
  mandatory handling, explicit error mapping and `?` cleanup.
* `yom-driver/src/modules.rs:1866` bars bundled imports, type declarations
  and tests. This limits reuse inside the standard library itself. Give
  ordinary standard modules the same checked interfaces as source packages.
  Keep trusted operations separately catalogued by identity; never extend
  compiler privileges to a module by spelling. Use the existing `Child`,
  `Arguments`, `JsonValue` and `ProcessOutput` cases as regression tests,
  not a reason to add a compiler type for each new library.

## 3. Native boundary and error model

| Current path | Inputs | Successful output |
|---|---|---|
| Schema 1 | One counted string | Unsigned count checked for Yom `int` |
| Schema 2 | 1–4 read-only `int`/`string` | Signed `int` |
| Schema 3 | 1–4 read-only `int`/`string`/`buffer` | One owned text or buffer, fixed 1–16,777,216 byte capacity |

One descriptor uses one schema. A package cannot naturally mix `version()`,
`checksum(buffer) -> int`, `decode(buffer) -> Image` and a unit-returning
operation. Even `buffer → int` cannot be expressed by either modern schema.
There is no general optional value, record, typed failure payload, retained
reference, mutable input, owner, callback or asynchronous result.

**Replace growing profiles with a versioned, per-export call description.**
Keep schemas 1–3 as compatibility readers. Separate the public Yom type,
the adapter's wire representation, and the platform calling convention.
Normalize each export once into a checked plan containing identity, ABI
version, ordered modes and types, output validation, ownership, effects,
limits, error mapping and release obligations. Generate equivalent C/Rust
bindings and golden fixtures from the same normative model. The verifier
must still independently enforce admissibility and layout.

1. Allow zero-argument and mixed operation families. Support fixed-width
   scalars, unit, validated bool and counted slices independently of output.
   Keep a reviewed bound on expanded ABI arguments and aggregate complexity.
   Prefer a named options record to enormous positional signatures.
2. Add bounded multi-output descriptions with explicit fields and presence,
   e.g. width, height and bytes. Use checked output slots or a versioned
   C-compatible record with specified widths, alignment, offsets and lengths.
   Never pass a Rust or Yom struct by its private layout. Validate the whole
   active output before publishing any owner. On partial failure, dispose
   already acquired values exactly once. Exercise null/empty, invalid tag,
   stale slot, invalid second field, overreport and mixed ownership.
3. Separate transport failure from domain outcome. Current modern status
   1/2/3 loses details; wrapping `3` cannot reconstruct the cause. Keep
   status for protocol checks and reserve a bounded domain error channel
   with stable code, optional data and unknown-code handling. Map to public
   Yom enums. Preserve an HTTP response status independently of transport
   errors and distinguish database busy, conversion failure and end-of-data.
   Never expose borrowed error strings after the call.
4. Keep deliberate restrictions: no implicit execution, no unchecked pointers,
   no arbitrary layout reflection or silent fallback. Varargs and C macros
   should normally be wrapped by fixed audited adapter functions. ABI
   stability requires version skew fixtures, not a version number alone.

## 4. Verification, ownership and contracts

**Retain the foundation.** `yom-mir/src/verify.rs:40–179,1696–1781`
uses typed grants, rejects ungranted calls, checks arguments and complete
values, and shares an exact result layout check with codegen. The private
`VerifiedMir` token is important. The current result check fixes a 16-byte,
8-aligned shell, payload offset 8, tags 0/1, int error and scalar-only Copy.
It is correct for this profile, not a general aggregate verifier. It checks
shape; it does not prove provider behavior or an arbitrary nominal identity.

**Changes required before extending ownership:**

* Currently grants map virtual `SourceSpan` to signature; `native.rs:735`,
  HIR `lower.rs:1376` and `emit.rs:5070` carry or recover the symbol via
  source text. `ForeignGrants::typed` collects into a map, and the emitter
  caches by symbol. The driver already rejects duplicate declared symbols.
  For the next ABI use a checked export ID bound to exact package, target,
  symbol and plan, keeping spans for diagnostics. Reject conflicting IDs
  and declarations at construction; never infer semantics from operands.
* Read-only mode is repeated in `pipeline.rs:546`, `yom-mir/src/lower.rs:3399`,
  `yom-ownership/src/lib.rs:1372` and `verify.rs:4075`. Make these consume
  the same checked modes. Before enabling `mut` or transfer, model aliasing,
  borrow start/end, partial mutation on error, ownership on both status
  edges, initialization, drop flags and cleanup. Default to read or fresh
  output. No borrowed escape into a callback or suspended operation.
* Verify every new operation on hand-built MIR independent of happy-path
  source tests: missing and mismatched grants, illegal modes, dead blocks,
  wrong nominal identity despite equal layout, bad tags and offsets,
  inactive payloads, duplicate consumption, incomplete construction, loops,
  joins, early returns and error propagation. Require deterministic rejection,
  no compiler panic, no emission and no effect. Recheck after transformations.
* `yom-types/src/check.rs:2737,2803` and `verify.rs:659,786` reject nested
  resources. A safe `open -> Result[Connection,DbError]` needs verified
  active-payload cleanup first. Existing sealed `Child` is a useful precedent,
  not generic permission. Start with a unique, unforgeable, non-cloneable
  owner, provider-specific destructor and scoped reads. Test moves, overwrite,
  failed conversion, `?`, discard, repeated close, and parent/child ordering.
  Separate a fallible `finish`/explicit close operation from an infallible
  destruction hook. Define who retains ownership after a busy close. Never
  rely on cleanup after process abort.
* `docs/CONTRACTS.md:82–95` already defines normal `Err` exits and guarded
  postconditions. Selectors do not bind payloads. Add narrowly reviewed
  read-only length observations and guarded read-only payload projections;
  start with `buffer_len`, not arbitrary pure-by-annotation calls. Preserve
  eager scalar `old` capture, once-only return evaluation, inherited clauses,
  invariant boundaries, no new lifetime extension and no foreign effects in
  predicates. A provider's bad result should be a recoverable failure before
  constructing an invariant-bearing value. An unproven predicate stays checked.

## 5. Runtime cost, streaming and concurrency

`yom-codegen/src/abi.rs:259` declares I64 words and I32 status. That suits
the present x64 signatures, not native floating registers or arbitrary
by-value aggregates. Check emitted ABI against independent C and Rust
fixtures on both hosts for every new class, including register/stack splits.
`emit.rs:1472–1686` makes one call and checks status before reading output.
`runtime.c:658–696,1191–1203` zeroes allocations, validates the length and
text, and copies the successful prefix. Retain these semantics for schema 3.

**Cost model, not a benchmark:** a 16-byte decoded pixel buffer can still request
16 MiB of initialized scratch. At full capacity scratch and the returned
payload alone can approach 32 MiB before input, provider memory and metadata.
HTTP and zlib select 64 KiB; that is package policy, not the YNI maximum.
Output capacity does not bound decompression work, network duration,
ancillary allocations, input size or total process memory.

Offer three distinct strategies: small fixed output; a checked caller budget
with a one-shot writer or validated ownership handoff; and a pull stream
with bounded chunks. A pure sizing operation is acceptable only when
explicitly specified; never replay an effectful operation to discover size.
For streams define progress, partial read/write, EOF versus would-block,
backpressure, total limits, timeout, cancellation and cleanup. Track bytes
copied, reserved and live, plus provider allocations, not just Yom counts.
Use `std.process` pump/finish/cancel as a behavioral reference.

Internal C callbacks confined to the adapter are different from invoking
Yom. Do not let `longjmp`, exceptions or unwinding cross YNI. First specify
same-thread synchronous callback lifetime and reentrancy, then retained
registration, unregister and in-flight completion. Async requires scheduling,
thread attachment, sendability, cancellation races and a completion owner.
`runtime.c:164–165` has ordinary global allocation counters; audit shared
runtime state before foreign-thread entry. A synchronous timeout is not an
async runtime. Coordinate P4.13, P5.07–08 and P6; these are separate gates.

## 6. Packaging, tooling and portability

* `project.rs:357–387` requires source **or** native, and forbids dependencies
  on native manifests. The current source-facade → archive pattern works.
  Preserve it as a default; define internal dependencies, version constraints,
  artifact ownership and a reproducible link plan before allowing complex
  graphs. Prefer one compatible shared version or deliberately isolate
  private copies. Diagnose incompatible unisolated combinations before link.
* `native.rs:594–744` checks containment, regular files, host, digest and
  schema. `linker.rs:241–289` rechecks and stages bytes. Keep that integrity
  property. Give large descriptors, exports, graph depth and expanded
  records documented budgets. Stream archive hashing/staging where needed.
  Hash equality does not establish provenance, native safety or ABI match.
  Record audited origin, toolchain, features, CRT, panic policy, licenses,
  redistribution notices and dependency digests per target. No registry or
  automatic preparation required.
* The graph checks declared exports, not every archive member. PNG required
  `Z_PREFIX` **and** renaming `z_errmsg`; `png_*` remains a composition
  decision. Audit code and data symbols, undefined references, archive order,
  duplicate versions, and multiple Rust static libraries in one executable.
  Test a clean consumer with combined C and Rust packages and both dependency
  orders. Keep the restricted system-library names and no arbitrary flags.
* The Windows driver passes `/MT` (`linker.rs:408`); PNG required `/MT`,
  while zlib and the skill use `/MD`. A working zlib link does not establish
  universal compatibility. Publish a target/CRT policy, verify actual object
  settings, test allocator boundaries, and align the skill with the consumer.
  Current evidence covers x86-64 GNU Linux and x64 MSVC Windows only.
* `generate.py:11–64` and `native.rs` maintain separate policies. Share the
  Yom keyword inventory, distinguish public names from C/Rust provider names,
  and test declarations against generator, compiler and actual call syntax.
  Introduce a deterministic compatibility corpus including legacy profiles,
  invalid keys, name conflicts, reordered keys, limits and version skew.
  Automate the repeated preparation and evidence logic outside the compiler.
* `modules.rs:1269` expressly rejects native editor imports. Add a trusted
  metadata-only graph path using the same checked signature projection as
  `check`, including indirect imports, declaration locations and user-facing
  parameter names instead of `input2`. Report missing binaries separately
  from invalid types. Never load or build providers for completion.
  `interpret.rs:180,870` refuses foreign execution before effects; keep this
  honest policy until a separately qualified adapter exists. Native `yom test`
  already links archives (`pipeline.rs:1741`, `native_packages.rs:1056`).

## 7. Evidence quality and performance

* The [existing paired benchmark](https://github.com/yom-lang/yom-lang/actions/runs/52815068256)
  measures repeated legacy calls in one block with fixed locals
  (`yom-mir/tests/foreign_calls.rs:213`). [YNI-03](YNI-03.json) records
  `f09e4b7` versus `b50e5cd` at 100/1,000/10,000 calls: Windows job
  `163486282325` ratios 1.010/0.808/0.816; Linux job `163486282524`
  0.964/0.961/0.959. It does not establish whole-compiler
  scaling. `verify.rs:5478` clones local state per processed block and outgoing
  edge; `pipeline.rs:510,668` scans prepared modules and collects prior enum
  keys. These are measurement candidates, not demonstrated regressions.
* Use paired GitHub Actions release runs on the same runner per host.
  Vary calls, distinct exports, dependency depth/diamonds, blocks, locals,
  match arms, owned outcomes, loops, contract count and specializations
  independently. Include real callers, not only synthetic MIR. Record
  phase times, peak memory, emitted size, adapter time, copy volume and
  failure-path cost; publish raw samples, median, tail, baseline SHA and
  variance. Establish budgets before optimizing; investigate repeatable
  regressions and unexpected growth. Never skip verification for speed.
* PNG `check.py:149–156,503–520` enables ASan on the probe linked to a
  normally compiled archive. This is useful leak and stress evidence but
  not full instrumentation of provider, adapter and upstream loads/stores.
  Add a separate fully instrumented build, explicit leak settings, boundary
  fixtures and injected acquisition/conversion failures. Use host-appropriate
  Windows memory diagnostics too. Zero live delta can hide transient costs
  and cannot count all foreign resources.
* NI CI runs selected crates, plus SDK and provider checks. Include changes
  in `stdlib/**`, relevant fixtures, type checker, parser and resolver suites
  in readiness CI. Maintain full isolated workspace checks and clean staging
  per writer. Check offline consumption with provider tools unavailable,
  unchanged inputs, exact effects and no silent rebuild.

## 8. Recommended work order and exit conditions

These are proposed work packages, not dispatched tasks. Refine scopes,
fixtures, approval and independent review before code. Preserve existing
P4/P5/P6 gates; move a dependency forward only through a reviewed plan.

| Order | Deliverable | Evidence required to move on |
|---|---|---|
| 0. Baseline and corrections | Commit reproducible capability probes, fix SDK naming and CRT guidance, document evidence limits, establish benchmark baseline | Every accepted fixture callable; rejects agree; both hosts and clean archive consumer |
| 1. Package types (07B) | Qualified names, public identity, concrete structs/enums, nested Option/Result and contract relocation | Pure Yom `Result[Image,ImageError]` through two libraries with field access, same-name isolation, diamond identity, ownership and failing invariant tests |
| 2. Conversion and standard foundations | Exact and checked integers first, byte codecs, binary files, lengths in contracts; then floats and collection interfaces with Alpha 5 | Every byte, width boundaries, invalid text, checked file round trip, owned collections and interpreter/native parity where supported |
| 3. Verified native plans | Shared versioned model, mixed operations, typed scalar ABI, records, typed errors, editor signatures | C/Rust oracle equivalence, one effect, malformed MIR rejection, no half-published owners, prior schemas unchanged |
| 4. Composition and reliability | CRT/link policy, transitive provenance, notices, full instrumentation, integrated Alpha 5 and performance gates | Multi-archive consumers, conflict diagnostics, bounded stress, both-host evidence, reviewed regressions |
| 5. Resource ownership | Nested owner verification, opaque factories, close/finish, parent-child ordering | Existing SQLite fixture as an oracle for busy close, invalid conversion, failure cleanup and exact release counts; no public integer handles |
| 6. Streaming | Pull I/O, limits, progress, interruption, backpressure | Data larger than the old ceiling with bounded peak memory, no duplicate effects and exact cleanup |
| 7. Callbacks and async | Scoped callbacks first; retained callbacks and asynchronous completion only after runtime support | Reentrancy, teardown, thread, cancellation and in-flight races qualified independently |

**Resume criterion:** hold new integrations until the owner reviews the
foundation against this matrix. Use existing fixtures to demonstrate complete
workflows, not more thin demos. Require a capability matrix for each future
package: upstream operation, intended Yom API, implemented behavior, blocked
dependency, intentional exclusion, evidence and supported hosts. An unsupported
operation must be explicit. No package is comprehensive solely because it links.

**Immediate Lead recommendation:** approve the baseline and public interface
design together. Resolve visibility, nominal identity, checked conversion
semantics and the success/error ownership model before designing a new schema.
Treat any stable ABI promise, publication and Alpha 5 integration as separate
decisions.
