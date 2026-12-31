# F04-01 · Integer conversion matrix and independent oracle — design proposal

**Status: proposal only. No semantics are approved by this document.**
Executable conversions require an owner ADR decision on §11, accepted
F02/F03 interfaces, and a separate implementation slice. This note changes
no code, syntax, runtime, fixture or bundled module, and approves no
interface adoption.

**Correction carry:** `fafafb9` was carried onto INT-01 `efc386c` as
`e92c5b6` (branch `ni/wave-F04`). The three review findings are corrected
in place below: declaration-wide `E2023` versus the legal different-owner
control N7a/N7b (§3.3, §3.6), unbound call qualifier `E2002` versus bound
missing-export `E2024` (§3.1, §7), and ADR-012 unit-only layout 4/4
(§3.3). Original `91cb6aa`/`81ebe5b` references and the 41/59 matrix are
retained; §1 records the recheck at `efc386c`.

| Item | Value |
|---|---|
| Task | F04-01, phase 4, `required_phase_gate: P3` (P3 confirmed by Lead) |
| Parent order | [F04](F04.md), steps 1–2 only |
| Task file | `planning/native/F04-01.json` |
| Base pin | `91cb6aa63183fd28c74b060fba1c62171c9ed990` |
| Alpha pin | `81ebe5b03c7f44d014c1b91d6c2f0a51b6efff18` |
| Worktree / branch | original `ni/f04-01` at `a9732e18cfadb000460f81a14c3369420cbc5df1`; carried `ni/wave-F04` at `e92c5b6` onto `efc386c` |
| Prerequisites | F01-01, F02-01, F02-01A (confirmed by Lead) |
| Order review | `1361df2` CHANGES_REQUESTED B1/B3; revised order **ACCEPT `643f74c`** |
| Allowed file | this document only |
| Validation | independent document review only; no builds or tests |

## 0. What is being proposed, in one paragraph

Add explicit integer conversions in the existing bundled module
`std.convert` (`import std.convert`, qualifier `convert`): for an integer
source type `S` and destination type `T`, use `convert.to_T(x)` returning
`T` when every `S` value is representable in `T` (interval containment),
and `convert.try_T(x)` returning `Result[T, ConversionError]` otherwise.
There are 100 ordered pairs over
`i8, i16, i32, i64, int, u8, u16, u32, u64, usize` (identity included);
41 are total and 59 are partial under §2. `int`/`i64` and (in the deferred
float slice) `float`/`f64` stay nominally distinct types even where their
ranges coincide. No implicit conversion is introduced: the four F01
`E2005` audit cases remain byte-for-byte the same diagnostics (§9.3).
Range failure in a checked conversion is the recoverable typed error
`ConversionError.OutOfRange` — the only variant in this integer slice,
layout 4/4 (§3.3) —
never a trap, never a truncation, and never distinguishable only by
message text. Floats (04b), parsing/formatting and every other F04 step
are deferred (§9.6, §11 D10).

## 1. Pins and inputs examined

Inputs required by F04-01 were read at both pins. Desk finding:
`git diff 91cb6aa 81ebe5b` over the three required source files is
**empty** — the pins do not diverge on type/target facts, so the matrix
below is identical on the native base and the Alpha pin.

| Input | At `91cb6aa` | At `81ebe5b` | Finding used here |
|---|---|---|---|
| `crates/yom-types/src/primitive.rs` | `Primitive` enum; `layout()` documented "for the Linux x86-64 target" (`Usize` 8/8); `integer_range()`: `Int|I64` → i64 range, `U64|Usize` → `0..u64::MAX`; `bit_width()`: `Int|I64|U64|Usize` → 64 | identical | Fixed widths for sized types; `Usize` hard-coded 64-bit (see gap G-T1) |
| `crates/yom-types/src/layout.rs` | Linux x86-64 aggregate layout rules; `HANDLE_LAYOUT` 8/8 "on the Linux x86-64 target" | identical | Aggregate layout is Linux-labelled; not used as width evidence for Windows |
| `crates/yom-codegen/src/target.rs` | `Target::{LinuxX86_64, WindowsX86_64}`; `pointer_bytes() == 8` for **both**; `host()`/`native_emission_supported()` (ADR-026 host-only emission); closed triple set | identical | Both supported targets are 64-bit; emission target = host target |
| `native-lab/foundation/cases/F01/{sources,expected}.json` (91cb6aa only) | 31 audit cases; four `E2005` conversion probes: `float-f64`, `i64-int`, `int-u8`, `u8-int` | n/a | §9.3 pins these four unchanged, with spans |
| `native-lab/png/main.yom` (91cb6aa only) | `byte_value(b: u8) -> int` counts up from 0 in a `while` loop | n/a | §8.3 proposed test-copy replacement only; the file itself is not edited |

Recheck at the integrated base (`efc386c`, INT-01): the three required
source files in the table above, `docs/ADR-012.md`, the F01 case files
and `native-lab/png/main.yom` are unchanged from `91cb6aa`
(`git diff 91cb6aa efc386c` over those paths is empty), so the original
pin evidence below is retained rather than re-pinned. The
correction-relevant behaviour at `efc386c` is as applied in §3.3 and §7:
struct/enum `E2023` reservation by declaration name, bound-module
missing-export `E2024` at the member, unbound member-receiver `E2002`,
and unit-only enum layout size 4 / align 4.

Specifications consulted (all at base `91cb6aa` unless noted): root
`AGENTS.md`; `docs/AGENTS.md`, `docs/PHASES.md`, `docs/CORE.md`,
`docs/CONTRACTS.md`, `docs/ADR-002.md`, `docs/ADR-021.md`,
`docs/ADR-032.md` … `docs/ADR-039.md`, `docs/TYPE_SYSTEM.md`,
`docs/LANGUAGE.md`, `docs/STDLIB.md`, `docs/stdlib/convert.md`;
`planning/native-integration.md`;
`planning/native/foundation/{execution,dispatch,F04,identity}.md`;
`planning/phase-04/P4.20.json`. Governing consequences, stated once here
and applied throughout:

- **No silent semantic change** (`docs/AGENTS.md`): every new rule below
  is a proposal for an owner ADR (§11), not a description of current
  behaviour. Current behaviour is: no implicit numeric conversions
  (`docs/TYPE_SYSTEM.md`, `docs/LANGUAGE.md` §"No implicit numeric
  narrowing"), `std.convert` exposes only `parse_int`
  (`docs/stdlib/convert.md`), and there is no `Convert` MIR instruction.
- **Remote only** (root `AGENTS.md`): this slice runs no build, test or
  formatter, locally or remotely. Evidence is desk inspection only.
- **Contracts stay unproven-checked** (`docs/CONTRACTS.md`, ADR-002,
  P4.20): a conversion is an ordinary call for purity purposes — impure
  in predicates (§7) — and no claim is made that tests prove ranges.
  Interval containment is a mathematical property of the fixed type
  ranges in §2, recomputed by the verifier (§6), not a test outcome.
- **Ownership unchanged** (ADR-021, `docs/CORE.md`): integer operands are
  `Copy` scalars taken by plain read; conversions create/destroy no
  owner, consume nothing, and never accept booleans, enums, pointers
  (there are none) or owners (§3.4).
- **Identity by resolution, never by spelling** (`identity.md`,
  `docs/TYPE_SYSTEM.md` fallback-builtin and `InputError` rules,
  `docs/LANGUAGE.md` module-member rule): §3.5 is built on this.
- **Gating** (`dispatch.md` G1/G2, `execution.md`): design may proceed in
  parallel, but executable integration joins only after F02/F03
  acceptance; floats proceed beside other work only as their own slice.

## 2. Target widths and integer ranges (both hosts)

### 2.1 Proposed width sources

| Type | Width | Source of width (proposal, not host inference) |
|---|---|---|
| `i8`/`u8` | 8 | Fixed by `Primitive::bit_width` at both pins |
| `i16`/`u16` | 16 | Fixed |
| `i32`/`u32` | 32 | Fixed |
| `i64`/`u64` | 64 | Fixed |
| `int` | 64, signed | Fixed signed-64 definition (`Primitive::Int` doc; `docs/TYPE_SYSTEM.md` "int (signed 64)"); **not** target-derived |
| `usize` | 64, unsigned | Proposed: `8 × pointer_bytes(selected Target)`. Both described targets (`x86_64-unknown-linux-gnu`, `x86_64-pc-windows-msvc`) give 8-byte pointers in `target.rs` at both pins, and ADR-026 host-only emission means the selected target is a described x86-64 target. Hence range `0 ..= 18446744073709551615` on **both** hosts |

Explicitly forbidden derivations: the compiler build host's Rust
`usize`, and C `long` (LP64 on Linux is 64-bit, LLP64 on Windows is
32-bit — exactly the divergence a shared Yom semantics must not import).
Endianness is irrelevant here: conversion is numeric value conversion,
never byte reinterpretation/bitcast.

### 2.2 Gaps and discrepancies flagged (not silently resolved)

- **G-T1 (width API gap).** At both pins there is no
  target-parameterized primitive width/range API. `integer_range()` and
  `bit_width()` hard-code `Usize` → 64-bit/`u64::MAX` unconditionally,
  which *coincides* with both described targets but is not evidence
  derived from a selected `Target`. The owner ADR (§11 D2) must either
  freeze "on every supported target `usize` is 64-bit" (the supported
  set is closed to the two x86-64 targets) or require a future
  target-parameterized width source. Until then, verification must not
  read the running compiler's `usize` (testable via the factored
  `host_from_parts` pattern in `target.rs`).
- **G-T2 (Linux-labelled layout).** `Primitive::layout()` and
  `layout.rs` are documented for Linux x86-64 only. Integer sizes/
  alignments happen to agree on Windows x64, but `layout()` must not be
  cited as Windows evidence. Windows width evidence is
  `Target::pointer_bytes` (8) plus the closed target set.
- **G-T3 (no numeric discrepancy).** With the §2.1 proposal, the range
  table is identical on Linux x86-64 GNU and Windows x64 MSVC; the
  100-row matrix in §4 therefore needs no per-host variant. Any future
  target making `usize` 32-bit would change rows involving `usize`
  (rows 10, 20, …, 100 column) and would invalidate this matrix —
  recorded as a compatibility risk, §12 R3.

### 2.3 Range table (the only ranges the oracle and matrix use)

| Type | Interval (inclusive) |
|---|---|
| `i8` | `[-128, 127]` |
| `i16` | `[-32768, 32767]` |
| `i32` | `[-2147483648, 2147483647]` |
| `i64` | `[-9223372036854775808, 9223372036854775807]` |
| `int` | `[-9223372036854775808, 9223372036854775807]` (same interval as `i64`, distinct type) |
| `u8` | `[0, 255]` |
| `u16` | `[0, 65535]` |
| `u32` | `[0, 4294967295]` |
| `u64` | `[0, 18446744073709551615]` |
| `usize` | `[0, 18446744073709551615]` on both described targets (§2.1) |

**Totality rule (F04 step 2):** pair `(S,T)` is *total* iff
`interval(S) ⊆ interval(T)`, equivalently
`lo(T) ≤ lo(S)` and `hi(S) ≤ hi(T)`. Otherwise it is *partial* and every
value outside `interval(T)` is a checked failure. Negative-to-unsigned
is an ordinary below-range failure (`OutOfRange`), not a distinct error
class.

## 3. Proposed public interface

### 3.1 Defining module and spelling

- **Defining module:** `std.convert` (bundled). Users write
  `import std.convert` and call `convert.to_T(x)` / `convert.try_T(x)`,
  the ordinary qualified-call form (`docs/LANGUAGE.md`). The existing
  `convert.parse_int` is unchanged and remains a separate concern
  (F04 step 4: parsing is not conversion; `InputError` is not reused
  for range failure — §3.3).
- **No new syntax:** `<name>` is an ordinary identifier
  (`to_i8` … `try_usize`); `T` in prose stands for one of the ten
  destination spellings `i8 i16 i32 i64 int u8 u16 u32 u64 usize`.
  No generics syntax (`to[T]`, `try_from[S,T]`) is introduced and no
  trait bound is required (F04 step 1; ADR-032 public generics must not
  become a prerequisite — §3.5).
- A call requires the import: there is **no unqualified fallback**
  (contrast `len`/`to_string`). Bare `to_u8(x)` with no user declaration
  is an ordinary undefined name (`E2002`); with a user declaration it is
  that user function, checked against its own signature (§3.6). The
  qualified form is likewise import-bound: `convert.to_u8(x)` with
  `convert` **unbound** (no import and no lexical/module binding of that
  name) is `E2002` at the `convert` qualifier, not `E2024` — `E2024` is
  the bound-module missing/private-export diagnostic at the member name
  (§7 rows 1–2). A bound lexical `convert` resolves as that receiver
  first (N1–N3), never as the catalog module.

### 3.2 Signature schema (per ordered pair)

For source `S`, destination `T` (both integer primitives):

| Class | Proposed call | Result type |
|---|---|---|
| Total (`interval(S) ⊆ interval(T)`, identity included) | `convert.to_T(x: S) -> T` | `T` (Copy) |
| Partial | `convert.try_T(x: S) -> Result[T, ConversionError]` | compiler `Result`, Copy (both payloads Copy) |

Identity pairs use `to_T` (`to_int(x: int) -> int` is a value-preserving
conversion, operand evaluated once; §6.4). `to_T` on a partial pair and
`try_T` on a total pair are compile-time invalid operations (§7) — the
prefix is part of the contract, not a runtime choice. The operand is
typed with **no expected type**: neither the destination in the name nor
any surrounding annotation context supplies the source type (the
`discard_result` precedent). Hence `convert.try_u8(255)` types the
literal as `int` (the default integer literal type) and succeeds at
runtime with `Ok(255)`; `convert.try_u8(256)` is a runtime
`Err(OutOfRange)`, not a literal-range diagnostic, while
`let v: u8 = 300` keeps its existing literal diagnostic outside any
conversion call.

### 3.3 `ConversionError` — nominal representation and error mapping

Proposed: a compiler-provided **nominal unit enum** `ConversionError`
with exactly one variant in this slice:

```text
ConversionError.OutOfRange    (tag 0, no payload, Copy, layout 4/4)
```

- **Precedent:** `InputError` (ADR-020), synthesized by the checker on
  demand alongside `Option`/`Result` specializations, available in type
  position everywhere without import, materialized canonically per
  importer. The same treatment is proposed here (§11 D4), including
  the ordinary lexical-shadowing rule for value/pattern qualifiers
  (a field, method, local or function named `ConversionError` keeps its
  ordinary meaning and wins in value/pattern position; it creates no
  user type of that name).
  The type-name reservation is **declaration-wide for struct/enum
  declarations**: any user `struct` or `enum` declaration named
  `ConversionError`, in any module (entry, an imported project module
  such as `other`, or any other module a checker reaches), `pub` or
  not, is rejected `E2023` at the declaration name before ordinary
  type lookup, and that module is rejected (never lowered) — exactly
  the `InputError` rule. Qualification does not smuggle such a type
  in: there is no legal source `other.ConversionError` user type to
  transport, because the declaration in `other` fails first. Only the
  compiler-provided synthesized enum bears the name. (This is why the
  legal different-owner negative control N7b uses a distinct,
  non-reserved enum name — §3.6.)
  Across a module boundary it transports as an ordinary nominal leaf
  under the general composition of §3.7.2 — there is no
  `ConversionError`-specific variant in signature transport.
- **Error mapping (exactly one mapping in this slice):** a checked
  integer conversion whose mathematical value lies outside
  `interval(T)` — below `lo(T)` (including every negative-to-unsigned
  case) or above `hi(T)` — returns `Err(ConversionError.OutOfRange)`.
  Nothing else maps to `OutOfRange`: wrong source *type*, wrong
  prefix, wrong arity/mode, unknown export and contract impurity are
  compile-time diagnostics (§7), not runtime errors; operand traps
  keep existing trap behaviour and never reach the conversion (§6).
- **Not reused:** `InputError.Overflow` (text-parsing failure, a
  different domain; reusing it would force `?`-composition with I/O
  errors and misname the failure) and `Result[T, int]` (an `int` code
  cannot be distinguished by the caller without inspecting the value —
  contrary to the typed-error rule). `Option[T]` is rejected: it
  discards the reason and cannot grow the float-slice variants.
- **Extensibility risk (flagged, §11 D4):** the deferred float slice
  needs distinct outcomes (F04 step 3 order `NonFinite`, `OutOfRange`,
  `Inexact`). Adding variants to `ConversionError` later would break
  today's exhaustive one-arm matches. The owner must choose then:
  grow this enum (pre-1.0 evolution), or a separate float error type.
  This document assigns no tags beyond `OutOfRange = 0` and reserves
  none.
- Layout is the ADR-012 unit-only layout, stated exactly: a 4-byte tag
  at offset 0 (`OutOfRange` = 0), `payload_offset = 4`, payload size 0,
  total alignment `max(4, …) = 4`, and total size
  `align_up(4 + 0, 4) = 4` — **size 4 / alignment 4 (4/4)**, the same
  values ADR-012 gives for its unit-only `Color` example and the values
  the checker's `enum_layout_from_payloads` recomputes at `efc386c`.
  The future slice must assert `Layout { size: 4, align: 4 }` for
  `ConversionError` (and recompute it importer-side under §3.7.2);
  size/alignment are not left to be recorded from fixture output.

### 3.4 Operand mode, ownership, effects

One plain-read argument, exactly one argument: `mut`/`move` modifiers
are `E2010` as for other fixed-signature builtins. The operand is
evaluated **exactly once**, left-to-right (single argument), on success
and on failure alike (§6, §9.2 C1–C4). Integer sources are `Copy`: the
caller's binding stays usable afterwards, no owner is moved, cloned,
created or destroyed inside the conversion, and no allocation occurs
(the `Result` is the ordinary inline compiler enum). Live owners at the
call site keep their existing exactly-once cleanup on `?`/early-return/
normal exits; a checked failure is a normal `Err` return, so cleanup
runs by the ordinary edges. Conversions never accept `bool`, floats
(this slice), `string`, `buffer`, structs, enums, arrays, `Result`/
`Option`, sealed owners or `void` as source (§7, `E2005`).

### 3.5 Checked standard declaration identity (no generics, no spelling dispatch)

Resolution is by **declaration identity**, in three layers:

1. **Export lookup (name → catalog entry).** The qualifier is resolved
   first as a module member (existing rule: receiver resolution before
   any name capture). `convert.<name>` resolves only when `convert`
   denotes the bundled `std.convert` catalog module; the member name
   selects that module's conversion-family entry for `to_T`/`try_T`.
   That entry is **classification data** (§3.7.4): compiler data, not a
   string re-parsed later, carrying the destination primitive `T` and
   the family identity. It admits nothing across a module boundary —
   signature transport is the general mechanism of §3.7, never this
   catalog.
   (Looking an export up by name is ordinary module resolution; what
   is forbidden is *dispatching later stages by spelling*, below.)
   An unbound `convert` qualifier never reaches this lookup
   (§7 row 1: `E2002` at the qualifier).
2. **Concrete declaration interning (source type → pair).** The operand
   is checked with no expected type; its primitive type `S` plus the
   entry's `T` select, via the §4 classification table (100 rows of
   `(S, T, total/partial)` data derived from §2.3 ranges), one of 100
   concrete declarations keyed by
   `(std.convert catalog identity, S, T)`, with mode (total/checked)
   *derived* from §2.3 containment and then checked against the
   `to_`/`try_` prefix the user wrote. Each concrete declaration has
   the fixed concrete signature of §3.2 — there is no public generic
   function, no type parameter in any user-visible signature, and no
   trait bound. The key is canonical across importers (one declaration
   per pair per compilation, materialized with the importer's own
   interners exactly as `InputError`/`Result` specializations are —
  never by exporter-local symbol number), so `?` across modules sees
   one `Result[T, ConversionError]` identity.
3. **Lowering/codegen dispatch (identity, not spelling).** HIR/MIR
   carry the interned declaration identity (equivalently, a typed
   conversion operation storing `S`, `T`, mode as data — §6.1).
   Neither MIR verification nor codegen re-reads the source spelling
   `to_u8`/`try_u8`. A user function that happens to share a spelling
   has a different identity and is never lowered as a conversion.

Physical home is a future integration decision (§11 D5): synthesized
declarations (the `Option`/`Result` specialization precedent) backed
by a MIR conversion operation, versus 100 concrete declarations in
bundled `stdlib/std/convert.yom`. Either way the identity rules above
are the contract, and F06 coordination owns public exposure.

**Module-boundary transport is not proposed here as a whitelist
change.** At the pins, the separate-check branch admits only
enumerated signature shapes and rejects others at the export — that
is a historical limitation, described in §3.7.1 for context only.
This proposal adds no entry to any signature whitelist, adds no
library-specific exception, and assumes no descriptor variant exists
for `ConversionError`. Cross-module `try_T` results, if an executable
slice exposes them across a separate-check boundary, ride the
general F02/F03 structural composition of §3.7 (§11 D12) — a
mechanism that must replace the historical whitelist wholesale, not
grow it one shape at a time.

### 3.6 Negative shadowing control (declaration identity)

Same spelling, different declaration → **no conversion semantics**.
Each control must be a fixture in the future slice (§9.4):

| ID | Program shape | Required outcome |
|---|---|---|
| N1 | Project module `convert` imported as `convert`, exporting `pub fn to_int(x: string) -> int`; app calls `convert.to_int("hi")` | Ordinary user call against the user signature; result is the user's; no `Convert` MIR, no pair logic. Stdlib spelling never "wins" by text |
| N2 | Local/parameter binding `convert` of a struct type with method `to_int`; call `convert.to_int()` | Receiver resolves to the binding first (existing module-member rule); ordinary method call |
| N3 | `let convert = 3` (an `int`); `convert.to_int()` | Ordinary member access on `int`; existing invalid-operation/`E2010`-class diagnostic, never a conversion |
| N4 | Undefined-name controls: (a) unqualified `to_u8(x)` with a user-declared `fn to_u8` in scope; and without one. (b) Qualified `convert.to_u8(x)` (and `convert.try_u8(x)`) with **no** `import std.convert` and no other binding/import of the name `convert` in scope | (a) With: user function. Without: `E2002` undefined name — no unqualified conversion fallback (§3.1). (b) `E2002` at the `convert` qualifier (§7 row 1) — **not** `E2024`: there is no bound module and no member lookup. A user declaration of `to_u8` does not rescue (b): the qualifier is the undefined name |
| N5 | Both a project `convert` and `std.convert` imported under qualifier `convert` | Existing duplicate-qualifier/loader ambiguity rejection **before** any catalog or member dispatch — duplicate import of one qualifier in a module is `E2003` at the second qualifier, and a loader-ambiguous local package is `E2024` at the import (both rechecked at `efc386c`; `identity.md` same-qualifier rule). This is the bound-but-ambiguous case, distinct from unbound `convert` (N4b, `E2002`); the compiler must not pick by spelling priority |
| N6 | Unrelated nominal error, same variant spelling and layout: user `enum RangeProblem: OutOfRange` (unit-only, tag 0, layout 4/4 — a legal, non-reserved name, §3.3); a `Result[u8, RangeProblem]` value used where `Result[u8, ConversionError]` is required, or propagated with `?` inside a function returning `Result[_, ConversionError]` | Rejected as a type mismatch (`E2005`, same-canonical-error rule). Equal 4/4 layout and the shared `OutOfRange` spelling never unify distinct defining identities (§3.7) |
| N7 | Different-owner control, in two distinguishable parts. (a) *Illegal same-name declaration (not a legal fixture program):* module `other` attempts `pub enum ConversionError: OutOfRange` (unit-only, tag 0). (b) *Legal version:* module `other` instead exports the non-reserved `pub enum RangeProblem: OutOfRange` (unit-only, tag 0, layout 4/4) and `pub fn try_u8(x: int) -> Result[u8, other.RangeProblem]`; app assigns/returns `other.try_u8(n)` where `Result[u8, ConversionError]` (the compiler-provided type, unqualified) is required | (a) The declaration in `other` is rejected declaration-wide: `E2023` at the `ConversionError` declaration name, module rejected (§3.3) — no source `other.ConversionError` type ever exists to compare, so (a) is a reservation control, **not** an owner-identity control. (b) Rejected by defining owner only (`E2005` at source level). The error-type spelling cannot coincide — `ConversionError` is reserved, hence the legal distinct name `RangeProblem` — but the `OutOfRange` variant spelling/tag 0, the 4/4 layout, and the `try_u8` function name in `other` all coincide with std's; the sole remaining distinction is the defining owner of the error leaf (`other.RangeProblem` vs compiler-provided `ConversionError`), and that is decisive. The legal control (b) is specified at defining-identity level and does not depend on the §3.3 reservation (which only explains why (a) cannot be used instead) |
| N8 | Transport-level swap: a transported `Result[u8, ConversionError]` descriptor whose error leaf key is replaced by an unrelated unit-enum key of identical 4/4 layout (hand-MIR analogue: the other enum's `Result` specialization forged into a `ConversionError` destination) | Importer materializes a *different* nominal type; source-level coercion is `E2005`, hand-MIR forgery is `E9000` under verifier key/layout recomputation. Never coalesced by spelling or layout (§3.7.3) |

Positive identity control (companion): two modules each
`import std.convert` and call `convert.try_u8(n: int)`; both calls
resolve to the one canonical `(S=int, T=u8, Checked)` declaration, and a
`Result[u8, ConversionError]` produced in one is accepted by `?` /
`match` in the other with no translation.

Unresolved integration point (flagged §12 R5): a conversion call inside
a *generic* function whose source type is a type parameter has no
concrete `S` at declaration-checking time. This slice's fixtures use
concrete primitive sources only; whether such calls are rejected at the
generic definition or deferred to specialization is an F02/ADR-032
integration decision the owner must pin before any generic use.

### 3.7 Module-boundary type composition (general mechanism; no whitelist extension)

#### 3.7.1 Historical limitation at the pins (context only, not a proposal)

At `91cb6aa`/`81ebe5b` the separate-check branch transports a bundled
or separately-checked exporter's signatures through
`canonical_external_signature`: an enumerated whitelist of shapes
(OS/JSON shapes, `ResultOfInput` for `InputError`, and — on the
native pin — ADR-039 concrete `Result[int|string|buffer, int]`).
Other shapes, including user nominal types and any
`Result[T, ConversionError]`, fail at the export span. The merged
project-graph branch has no such list because it checks the whole
program once. Both facts are history: this proposal neither extends
the whitelist nor relies on it. Incremental, per-library signature
exceptions are explicitly rejected (§10); the executable prerequisite
is the general composition below, which under the F02 freeze
(`identity.md` §2.2 step B) replaces the whitelist wholesale.

#### 3.7.2 General structural composition for `Result[T, E]` (and every type)

A signature crossing a Yom source-module boundary is transported as a
recursive canonical descriptor — structural composition over two leaf
kinds, with **no per-library variants**:

```text
TypeDesc ::= Primitive(Primitive)                    // closed language primitives
           | Nominal(definingKey)                    // user struct/enum/trait declaration
           | Option(TypeDesc)
           | Result(TypeDesc, TypeDesc)              // payload, error — uniform for all T, E
           | Array(element: TypeDesc, length)        // under existing array restrictions
definingKey ::= (resolved package instance, defining module,
                 declaration index)                  // F02 key, identity.md 2.1
                 [+ ordered canonical arguments]     // for generic instances
```

- **Nominal defining identity is the leaf.** `ConversionError`
  transports as `Nominal(compiler-specialization identity for
  ConversionError)` — the same node kind as `InputError` and as any
  user enum. No user enum can claim this leaf by redeclaring the name:
  §3.3 `E2023` is declaration-wide, so a different-owner leaf must carry
  a legal distinct name and a different defining key (N7b). There is no
  `ResultOfConversion` (and, under this general
  mechanism, `ResultOfInput` would be just `Result(_, Nominal(InputError))`
  like everything else; that historical special shape is not a
  precedent to copy). No special `ConversionError` variant exists in
  signature transport, and adding a future error type needs no
  descriptor change at all.
- **Materialization is by key, never by spelling or layout.** The
  importer resolves each `definingKey` to its own canonical/interned
  declaration (one per key per compilation; never exporter-local
  symbol numbers), recursively interns `Result[T, E]` for the
  materialized payload/error pair, and only then checks the signature.
  Unknown key, kind mismatch, or two instances claiming one key is an
  export rejection at the defining span under the existing boundary
  diagnostic rules (exact code is F02's freeze to state; no code is
  invented here), with no emission. The same key reached by different
  import paths coalesces (02b/02e); different keys never coalesce,
  however identical the spelling or layout (N6–N8).
- **Layout and ownership are recomputed importer-side, never trusted
  from the exporter.** The descriptor carries identity and structure
  only — no exporter sizes, offsets or copy bits are authority. The
  importer's layout/verifier recomputes struct/enum layout from the
  declaration facts for each key (ADR-012/016 enum rules: tag,
  payload offset/union, alignment; integer payload slots from
  `Primitive` + selected `Target`), recomputes `copyable` (a `Result`
  is Copy exactly when both payloads are Copy), and applies the
  ordinary active-payload ownership/drop rules to the materialized
  type. For this proposal's cases (`T` integer, `ConversionError`
  unit enum — itself size 4 / alignment 4 per §3.3, as is a legal
  different-owner unit enum in N6/N7b) both sides are `Copy`, so the
  transported `Result` is
  `Copy` with no drop logic — a consequence of the general rule, not
  a conversion special case.
- **Independent verification (F03).** The verifier on the importing
  candidate checks every transported specialization structurally in
  all blocks: nominal key equality against trusted declaration facts,
  recomputed layout/copyability equality, variant/tag agreement. A
  key or layout mismatch is `E9000` with no `VerifiedMir` — including
  the equal-layout unrelated-enum substitution of N8. The exporter
  checker having accepted a signature is not evidence for the
  importer; each side verifies from defining identity.
- **No native ABI change.** This composition is compile-time canonical
  data between Yom source modules. Native-package descriptor schemas
  and foreign signatures are untouched (primitives only, ADR-034/036
  as at the pins): a rich `Result[T, E]` still never crosses as a
  foreign/native signature, only as a Yom source signature (the
  ADR-039 wrapper pattern, generalized). No runtime marshaling,
  calling-convention or object-format change is proposed or needed.
- **No public generics dependency preserved.** Composition runs over
  concrete canonical types whose generic instances, where they exist,
  are already qualified by ordered canonical arguments in their keys.
  Users write no generic signature to call `convert.try_T`, and
  `ConversionError` needs no type parameters. (The unresolved
  generic-*source* question of §3.6 is about writing conversion calls
  inside generic bodies, orthogonal to transporting concrete results.)

#### 3.7.3 Negative controls for composition

N6 (unrelated-name nominal error `RangeProblem`, same
`OutOfRange` variant and 4/4 layout), N7b (legal different-owner
`other.RangeProblem`/`other.try_u8` with identical `OutOfRange`
variant, 4/4 layout and `try_u8` name; N7a's attempted
`other.ConversionError` declaration is the separate declaration-wide
`E2023` reservation control, §3.3 — it never reaches transport), and
N8 (transport leaf swap / forged specialization) in §3.6 are the
acceptance witnesses for this subsection: each must fail at the level
stated there in the future slice (A15, §9.1). A transport mechanism
that coalesces any of them by spelling or layout fails review,
however the conversions themselves behave in a single module.

#### 3.7.4 The conversion catalog is classification data, not transport admission

The §4 table (100 rows) and the §3.5 family entry are *classification
data*: `(S, T) ↦ total/partial`, derived mechanically from §2.3
intervals, used by the checker (a) to intern the concrete declaration
for a call, (b) to validate the `to_`/`try_` prefix, and (c) by the
verifier/oracle independently. The catalog contains no signature
shapes, admits or rejects no user type at any module boundary, and is
never consulted during signature transport — §3.7.2 does that,
uniformly for every library and user type. (The bundled-source
integrity validation at the pins, e.g. the exact `parse_int` signature
string, is likewise historical: this proposal adds no signatures to
any such list, and §11 D5 decides only where classification data and
the concrete declarations physically live.)

## 4. The complete 100-row matrix

Rows are in listed **source order, then destination order**
(`i8, i16, i32, i64, int, u8, u16, u32, u64, usize`); row numbers are
1–100 source-major. "Inclusion" compares §2.3 intervals: `⊆` = total,
`⊄` = partial. Every row's call is the §3.2 schema instantiated.

| # | Source → Dest | Inclusion | Proposed call |
|---|---|---|---|
| 1 | i8 → i8 | `[-128,127] ⊆ [-128,127]` | `convert.to_i8(x: i8) -> i8` |
| 2 | i8 → i16 | `[-128,127] ⊆ [-32768,32767]` | `convert.to_i16(x: i8) -> i16` |
| 3 | i8 → i32 | `[-128,127] ⊆ [-2147483648,2147483647]` | `convert.to_i32(x: i8) -> i32` |
| 4 | i8 → i64 | `[-128,127] ⊆ [-9223372036854775808,9223372036854775807]` | `convert.to_i64(x: i8) -> i64` |
| 5 | i8 → int | `[-128,127] ⊆ [-9223372036854775808,9223372036854775807]` | `convert.to_int(x: i8) -> int` |
| 6 | i8 → u8 | `[-128,127] ⊄ [0,255]` | `convert.try_u8(x: i8) -> Result[u8, ConversionError]` |
| 7 | i8 → u16 | `[-128,127] ⊄ [0,65535]` | `convert.try_u16(x: i8) -> Result[u16, ConversionError]` |
| 8 | i8 → u32 | `[-128,127] ⊄ [0,4294967295]` | `convert.try_u32(x: i8) -> Result[u32, ConversionError]` |
| 9 | i8 → u64 | `[-128,127] ⊄ [0,18446744073709551615]` | `convert.try_u64(x: i8) -> Result[u64, ConversionError]` |
| 10 | i8 → usize | `[-128,127] ⊄ [0,18446744073709551615]` | `convert.try_usize(x: i8) -> Result[usize, ConversionError]` |
| 11 | i16 → i8 | `[-32768,32767] ⊄ [-128,127]` | `convert.try_i8(x: i16) -> Result[i8, ConversionError]` |
| 12 | i16 → i16 | `[-32768,32767] ⊆ [-32768,32767]` | `convert.to_i16(x: i16) -> i16` |
| 13 | i16 → i32 | `[-32768,32767] ⊆ [-2147483648,2147483647]` | `convert.to_i32(x: i16) -> i32` |
| 14 | i16 → i64 | `[-32768,32767] ⊆ [-9223372036854775808,9223372036854775807]` | `convert.to_i64(x: i16) -> i64` |
| 15 | i16 → int | `[-32768,32767] ⊆ [-9223372036854775808,9223372036854775807]` | `convert.to_int(x: i16) -> int` |
| 16 | i16 → u8 | `[-32768,32767] ⊄ [0,255]` | `convert.try_u8(x: i16) -> Result[u8, ConversionError]` |
| 17 | i16 → u16 | `[-32768,32767] ⊄ [0,65535]` | `convert.try_u16(x: i16) -> Result[u16, ConversionError]` |
| 18 | i16 → u32 | `[-32768,32767] ⊄ [0,4294967295]` | `convert.try_u32(x: i16) -> Result[u32, ConversionError]` |
| 19 | i16 → u64 | `[-32768,32767] ⊄ [0,18446744073709551615]` | `convert.try_u64(x: i16) -> Result[u64, ConversionError]` |
| 20 | i16 → usize | `[-32768,32767] ⊄ [0,18446744073709551615]` | `convert.try_usize(x: i16) -> Result[usize, ConversionError]` |
| 21 | i32 → i8 | `[-2147483648,2147483647] ⊄ [-128,127]` | `convert.try_i8(x: i32) -> Result[i8, ConversionError]` |
| 22 | i32 → i16 | `[-2147483648,2147483647] ⊄ [-32768,32767]` | `convert.try_i16(x: i32) -> Result[i16, ConversionError]` |
| 23 | i32 → i32 | `[-2147483648,2147483647] ⊆ [-2147483648,2147483647]` | `convert.to_i32(x: i32) -> i32` |
| 24 | i32 → i64 | `[-2147483648,2147483647] ⊆ [-9223372036854775808,9223372036854775807]` | `convert.to_i64(x: i32) -> i64` |
| 25 | i32 → int | `[-2147483648,2147483647] ⊆ [-9223372036854775808,9223372036854775807]` | `convert.to_int(x: i32) -> int` |
| 26 | i32 → u8 | `[-2147483648,2147483647] ⊄ [0,255]` | `convert.try_u8(x: i32) -> Result[u8, ConversionError]` |
| 27 | i32 → u16 | `[-2147483648,2147483647] ⊄ [0,65535]` | `convert.try_u16(x: i32) -> Result[u16, ConversionError]` |
| 28 | i32 → u32 | `[-2147483648,2147483647] ⊄ [0,4294967295]` | `convert.try_u32(x: i32) -> Result[u32, ConversionError]` |
| 29 | i32 → u64 | `[-2147483648,2147483647] ⊄ [0,18446744073709551615]` | `convert.try_u64(x: i32) -> Result[u64, ConversionError]` |
| 30 | i32 → usize | `[-2147483648,2147483647] ⊄ [0,18446744073709551615]` | `convert.try_usize(x: i32) -> Result[usize, ConversionError]` |
| 31 | i64 → i8 | `[-9223372036854775808,9223372036854775807] ⊄ [-128,127]` | `convert.try_i8(x: i64) -> Result[i8, ConversionError]` |
| 32 | i64 → i16 | `[-9223372036854775808,9223372036854775807] ⊄ [-32768,32767]` | `convert.try_i16(x: i64) -> Result[i16, ConversionError]` |
| 33 | i64 → i32 | `[-9223372036854775808,9223372036854775807] ⊄ [-2147483648,2147483647]` | `convert.try_i32(x: i64) -> Result[i32, ConversionError]` |
| 34 | i64 → i64 | `[-9223372036854775808,9223372036854775807] ⊆ [-9223372036854775808,9223372036854775807]` | `convert.to_i64(x: i64) -> i64` |
| 35 | i64 → int | `[-9223372036854775808,9223372036854775807] ⊆ [-9223372036854775808,9223372036854775807]` | `convert.to_int(x: i64) -> int` |
| 36 | i64 → u8 | `[-9223372036854775808,9223372036854775807] ⊄ [0,255]` | `convert.try_u8(x: i64) -> Result[u8, ConversionError]` |
| 37 | i64 → u16 | `[-9223372036854775808,9223372036854775807] ⊄ [0,65535]` | `convert.try_u16(x: i64) -> Result[u16, ConversionError]` |
| 38 | i64 → u32 | `[-9223372036854775808,9223372036854775807] ⊄ [0,4294967295]` | `convert.try_u32(x: i64) -> Result[u32, ConversionError]` |
| 39 | i64 → u64 | `[-9223372036854775808,9223372036854775807] ⊄ [0,18446744073709551615]` | `convert.try_u64(x: i64) -> Result[u64, ConversionError]` |
| 40 | i64 → usize | `[-9223372036854775808,9223372036854775807] ⊄ [0,18446744073709551615]` | `convert.try_usize(x: i64) -> Result[usize, ConversionError]` |
| 41 | int → i8 | `[-9223372036854775808,9223372036854775807] ⊄ [-128,127]` | `convert.try_i8(x: int) -> Result[i8, ConversionError]` |
| 42 | int → i16 | `[-9223372036854775808,9223372036854775807] ⊄ [-32768,32767]` | `convert.try_i16(x: int) -> Result[i16, ConversionError]` |
| 43 | int → i32 | `[-9223372036854775808,9223372036854775807] ⊄ [-2147483648,2147483647]` | `convert.try_i32(x: int) -> Result[i32, ConversionError]` |
| 44 | int → i64 | `[-9223372036854775808,9223372036854775807] ⊆ [-9223372036854775808,9223372036854775807]` | `convert.to_i64(x: int) -> i64` |
| 45 | int → int | `[-9223372036854775808,9223372036854775807] ⊆ [-9223372036854775808,9223372036854775807]` | `convert.to_int(x: int) -> int` |
| 46 | int → u8 | `[-9223372036854775808,9223372036854775807] ⊄ [0,255]` | `convert.try_u8(x: int) -> Result[u8, ConversionError]` |
| 47 | int → u16 | `[-9223372036854775808,9223372036854775807] ⊄ [0,65535]` | `convert.try_u16(x: int) -> Result[u16, ConversionError]` |
| 48 | int → u32 | `[-9223372036854775808,9223372036854775807] ⊄ [0,4294967295]` | `convert.try_u32(x: int) -> Result[u32, ConversionError]` |
| 49 | int → u64 | `[-9223372036854775808,9223372036854775807] ⊄ [0,18446744073709551615]` | `convert.try_u64(x: int) -> Result[u64, ConversionError]` |
| 50 | int → usize | `[-9223372036854775808,9223372036854775807] ⊄ [0,18446744073709551615]` | `convert.try_usize(x: int) -> Result[usize, ConversionError]` |
| 51 | u8 → i8 | `[0,255] ⊄ [-128,127]` | `convert.try_i8(x: u8) -> Result[i8, ConversionError]` |
| 52 | u8 → i16 | `[0,255] ⊆ [-32768,32767]` | `convert.to_i16(x: u8) -> i16` |
| 53 | u8 → i32 | `[0,255] ⊆ [-2147483648,2147483647]` | `convert.to_i32(x: u8) -> i32` |
| 54 | u8 → i64 | `[0,255] ⊆ [-9223372036854775808,9223372036854775807]` | `convert.to_i64(x: u8) -> i64` |
| 55 | u8 → int | `[0,255] ⊆ [-9223372036854775808,9223372036854775807]` | `convert.to_int(x: u8) -> int` |
| 56 | u8 → u8 | `[0,255] ⊆ [0,255]` | `convert.to_u8(x: u8) -> u8` |
| 57 | u8 → u16 | `[0,255] ⊆ [0,65535]` | `convert.to_u16(x: u8) -> u16` |
| 58 | u8 → u32 | `[0,255] ⊆ [0,4294967295]` | `convert.to_u32(x: u8) -> u32` |
| 59 | u8 → u64 | `[0,255] ⊆ [0,18446744073709551615]` | `convert.to_u64(x: u8) -> u64` |
| 60 | u8 → usize | `[0,255] ⊆ [0,18446744073709551615]` | `convert.to_usize(x: u8) -> usize` |
| 61 | u16 → i8 | `[0,65535] ⊄ [-128,127]` | `convert.try_i8(x: u16) -> Result[i8, ConversionError]` |
| 62 | u16 → i16 | `[0,65535] ⊄ [-32768,32767]` | `convert.try_i16(x: u16) -> Result[i16, ConversionError]` |
| 63 | u16 → i32 | `[0,65535] ⊆ [-2147483648,2147483647]` | `convert.to_i32(x: u16) -> i32` |
| 64 | u16 → i64 | `[0,65535] ⊆ [-9223372036854775808,9223372036854775807]` | `convert.to_i64(x: u16) -> i64` |
| 65 | u16 → int | `[0,65535] ⊆ [-9223372036854775808,9223372036854775807]` | `convert.to_int(x: u16) -> int` |
| 66 | u16 → u8 | `[0,65535] ⊄ [0,255]` | `convert.try_u8(x: u16) -> Result[u8, ConversionError]` |
| 67 | u16 → u16 | `[0,65535] ⊆ [0,65535]` | `convert.to_u16(x: u16) -> u16` |
| 68 | u16 → u32 | `[0,65535] ⊆ [0,4294967295]` | `convert.to_u32(x: u16) -> u32` |
| 69 | u16 → u64 | `[0,65535] ⊆ [0,18446744073709551615]` | `convert.to_u64(x: u16) -> u64` |
| 70 | u16 → usize | `[0,65535] ⊆ [0,18446744073709551615]` | `convert.to_usize(x: u16) -> usize` |
| 71 | u32 → i8 | `[0,4294967295] ⊄ [-128,127]` | `convert.try_i8(x: u32) -> Result[i8, ConversionError]` |
| 72 | u32 → i16 | `[0,4294967295] ⊄ [-32768,32767]` | `convert.try_i16(x: u32) -> Result[i16, ConversionError]` |
| 73 | u32 → i32 | `[0,4294967295] ⊄ [-2147483648,2147483647]` | `convert.try_i32(x: u32) -> Result[i32, ConversionError]` |
| 74 | u32 → i64 | `[0,4294967295] ⊆ [-9223372036854775808,9223372036854775807]` | `convert.to_i64(x: u32) -> i64` |
| 75 | u32 → int | `[0,4294967295] ⊆ [-9223372036854775808,9223372036854775807]` | `convert.to_int(x: u32) -> int` |
| 76 | u32 → u8 | `[0,4294967295] ⊄ [0,255]` | `convert.try_u8(x: u32) -> Result[u8, ConversionError]` |
| 77 | u32 → u16 | `[0,4294967295] ⊄ [0,65535]` | `convert.try_u16(x: u32) -> Result[u16, ConversionError]` |
| 78 | u32 → u32 | `[0,4294967295] ⊆ [0,4294967295]` | `convert.to_u32(x: u32) -> u32` |
| 79 | u32 → u64 | `[0,4294967295] ⊆ [0,18446744073709551615]` | `convert.to_u64(x: u32) -> u64` |
| 80 | u32 → usize | `[0,4294967295] ⊆ [0,18446744073709551615]` | `convert.to_usize(x: u32) -> usize` |
| 81 | u64 → i8 | `[0,18446744073709551615] ⊄ [-128,127]` | `convert.try_i8(x: u64) -> Result[i8, ConversionError]` |
| 82 | u64 → i16 | `[0,18446744073709551615] ⊄ [-32768,32767]` | `convert.try_i16(x: u64) -> Result[i16, ConversionError]` |
| 83 | u64 → i32 | `[0,18446744073709551615] ⊄ [-2147483648,2147483647]` | `convert.try_i32(x: u64) -> Result[i32, ConversionError]` |
| 84 | u64 → i64 | `[0,18446744073709551615] ⊄ [-9223372036854775808,9223372036854775807]` | `convert.try_i64(x: u64) -> Result[i64, ConversionError]` |
| 85 | u64 → int | `[0,18446744073709551615] ⊄ [-9223372036854775808,9223372036854775807]` | `convert.try_int(x: u64) -> Result[int, ConversionError]` |
| 86 | u64 → u8 | `[0,18446744073709551615] ⊄ [0,255]` | `convert.try_u8(x: u64) -> Result[u8, ConversionError]` |
| 87 | u64 → u16 | `[0,18446744073709551615] ⊄ [0,65535]` | `convert.try_u16(x: u64) -> Result[u16, ConversionError]` |
| 88 | u64 → u32 | `[0,18446744073709551615] ⊄ [0,4294967295]` | `convert.try_u32(x: u64) -> Result[u32, ConversionError]` |
| 89 | u64 → u64 | `[0,18446744073709551615] ⊆ [0,18446744073709551615]` | `convert.to_u64(x: u64) -> u64` |
| 90 | u64 → usize | `[0,18446744073709551615] ⊆ [0,18446744073709551615]` | `convert.to_usize(x: u64) -> usize` |
| 91 | usize → i8 | `[0,18446744073709551615] ⊄ [-128,127]` | `convert.try_i8(x: usize) -> Result[i8, ConversionError]` |
| 92 | usize → i16 | `[0,18446744073709551615] ⊄ [-32768,32767]` | `convert.try_i16(x: usize) -> Result[i16, ConversionError]` |
| 93 | usize → i32 | `[0,18446744073709551615] ⊄ [-2147483648,2147483647]` | `convert.try_i32(x: usize) -> Result[i32, ConversionError]` |
| 94 | usize → i64 | `[0,18446744073709551615] ⊄ [-9223372036854775808,9223372036854775807]` | `convert.try_i64(x: usize) -> Result[i64, ConversionError]` |
| 95 | usize → int | `[0,18446744073709551615] ⊄ [-9223372036854775808,9223372036854775807]` | `convert.try_int(x: usize) -> Result[int, ConversionError]` |
| 96 | usize → u8 | `[0,18446744073709551615] ⊄ [0,255]` | `convert.try_u8(x: usize) -> Result[u8, ConversionError]` |
| 97 | usize → u16 | `[0,18446744073709551615] ⊄ [0,65535]` | `convert.try_u16(x: usize) -> Result[u16, ConversionError]` |
| 98 | usize → u32 | `[0,18446744073709551615] ⊄ [0,4294967295]` | `convert.try_u32(x: usize) -> Result[u32, ConversionError]` |
| 99 | usize → u64 | `[0,18446744073709551615] ⊆ [0,18446744073709551615]` | `convert.to_u64(x: usize) -> u64` |
| 100 | usize → usize | `[0,18446744073709551615] ⊆ [0,18446744073709551615]` | `convert.to_usize(x: usize) -> usize` |

**Desk-check totals (reviewer recount):** total pairs
5 (i8) + 4 (i16) + 3 (i32) + 2 (i64) + 2 (int) + 9 (u8) + 7 (u16)
+ 5 (u32) + 2 (u64) + 2 (usize) = **41 total, 59 partial**. Column
cross-foot (total sources per destination): i8:1, i16:3, i32:5,
i64:8, int:8, u8:1, u16:2, u32:3, u64:5, usize:5 — sum 41.
Nominal distinctions with identical intervals still occupy separate
rows and separate types: `i64` rows 31–40 vs `int` rows 41–50
(equal-range totals both ways, identity each own row); `u64` rows
81–90 vs `usize` rows 91–100 (mutual totals, never implicit — the F01
`i64-int` probe is the audit witness that equal range ≠ same type).

## 5. Independent Python oracle (specification for the future slice)

The oracle is the *only* source of expected values for 04a/04c. It is
independent of the compiler under test: it re-states §2.3 ranges as
decimal literals and uses Python's arbitrary-precision integers
(comparison only — no fixed-width casts, no `ctypes`, no `struct`
packing, no masking, no numpy). A future implementation of any backend
must never generate expected outputs from its own conversion code
(`execution.md` conformance convention).

```python
# Pseudocode-level specification. Deterministic order is normative:
# sources in TYPES order, destinations in TYPES order, values ascending.
TYPES = ["i8", "i16", "i32", "i64", "int",
         "u8", "u16", "u32", "u64", "usize"]

# Decimal bounds transcribed from section 2.3 (NOT read from compiler
# tables at runtime). int(...) is Python arbitrary precision.
RANGES = {
    "i8":    (int(-128),                 int(127)),
    "i16":   (int(-32768),               int(32767)),
    "i32":   (int(-2147483648),          int(2147483647)),
    "i64":   (int(-9223372036854775808), int(9223372036854775807)),
    "int":   (int(-9223372036854775808), int(9223372036854775807)),
    "u8":    (int(0), int(255)),
    "u16":   (int(0), int(65535)),
    "u32":   (int(0), int(4294967295)),
    "u64":   (int(0), int(18446744073709551615)),
    "usize": (int(0), int(18446744073709551615)),
}

def is_total(src, dst):
    slo, shi = RANGES[src]
    dlo, dhi = RANGES[dst]
    return dlo <= slo and shi <= dhi        # comparison only

def oracle(src, dst, v):
    # Precondition: v is representable in src.
    slo, shi = RANGES[src]
    assert slo <= v <= shi
    dlo, dhi = RANGES[dst]
    if dlo <= v <= dhi:
        return ("Ok", v)                    # exact mathematical value
    return ("Err", "OutOfRange")            # never a wrapped value

def fixture_values(src, dst):
    if src == "u8":
        return list(range(0, 256))          # exhaustive, ascending
    slo, shi = RANGES[src]
    dlo, dhi = RANGES[dst]
    values = {slo, shi}                     # source endpoints
    for c in (-1, 0, 1):                    # representable -1/0/1
        if slo <= c <= shi:
            values.add(c)
    for endpoint in (dlo, dhi):             # destination endpoints ±1,
        for off in (-1, 0, 1):              # restricted to source
            v = endpoint + off
            if slo <= v <= shi:
                values.add(v)
    return sorted(values)                   # deduplicated, ascending

# Emission order: row order = TYPES x TYPES (matrix rows 1..100);
# within a row, values ascending. Canonical record per (row, value):
#   {"src":..., "dst":..., "value": str(v),
#    "total": is_total(...), "outcome": "Ok"/"Err",
#    "result": str(v) if Ok else "OutOfRange"}
# serialized as canonical UTF-8 JSON with sorted keys (execution.md).
for src in TYPES:
    for dst in TYPES:
        for v in fixture_values(src, dst):
            emit(src, dst, v, oracle(src, dst, v))
```

Notes for the implementing slice:

- `is_total` by endpoint comparison is equivalent to checking every
  source value, because intervals are contiguous; the exhaustive `u8`
  fixture (§9.1 A5) additionally enumerates all 256 `u8` values to
  every destination, so the `u8` rows do not rely on that argument.
- Values above 2^63−1 are emitted as decimal **strings** in records so
  no downstream JSON consumer in any language can round them.
- The oracle knows nothing about `to_`/`try_` spelling selection beyond
  `is_total`; spelling-admissibility fixtures (A9/A10, §9.1) derive the
  expected prefix from the same predicate independently.

## 6. Typed MIR safety trace (one evaluation, success and failure)

### 6.1 Proposed operation

A future `Convert` instruction (name/form is an F03-owned decision,
§11 D8) carrying as data: source primitive `S`, destination primitive
`T`, mode `Total | Checked`, operand local, destination local. No other
instruction may produce a value of a different integer type from an
integer operand — widening, narrowing, sign/zero extension and
reinterpretation between equal-range types happen only here.
`Mode` is not trusted input: it is a claim the verifier re-derives.

### 6.2 Verifier recomputation (admissibility, mode, result)

For every `Convert` in **every block, reachable or not** (structural
checks run in dead blocks for all MIR instructions; flow-only checks
are the documented exception elsewhere and do not apply to this
structural recomputation):

1. Operand/destination locals exist, are initialized/live per ordinary
   flow rules, and their types are exactly `S` / expected result type.
2. `S`, `T` are integer primitives; expected result type is derived
   independently: `T` if `interval(S) ⊆ interval(T)`, else
   `Result[T, ConversionError]` (canonical interning, §3.5). A stored
   destination type mismatching the derivation is `E9000`.
3. Stored mode must equal the derived mode. In particular a forged
   `Total` claim for `int → u8` (rows: partial) is rejected `E9000`
   even if the destination local is correctly typed `u8`, the block is
   unreachable, or the operand is a constant. A forged `Checked` claim
   for a total pair (e.g. `u8 → int`) is likewise `E9000`.
4. Operand is consumed as a plain read of a `Copy` local; destination
   write follows ordinary definite-initialization rules. No borrow
   window is opened (conversions are not calls at MIR level).

### 6.3 Execution semantics — compare before truncate

Shared semantics (interpreter, native, and any future constant
evaluation — §6.5), stated as one evaluation of the operand local:

1. **Extend.** Widen the operand's mathematical value before any
   narrowing: sign-extend if `S` is signed, zero-extend if unsigned.
   Conceptually this value lives in an arbitrary-precision domain
   (the interpreter's `i128` comfortably contains every §2.3 value —
   an implementation detail, not the oracle; native code uses
   per-category extend/compare sequences, §6.6).
2. **Compare.** Test `lo(T) ≤ v ≤ hi(T)` in that extended domain,
   *before* any truncation or signedness reinterpretation. For a
   verified `Total` operation this comparison is discharged by the
   verifier's containment proof and need not be emitted; for
   `Checked` it is the runtime branch.
3. **Produce.** If inside: the result value is `v` exactly (any
   narrowing instruction now runs only on a proved-in-range value and
   therefore loses nothing). If outside (`Checked` only):
   `Err(ConversionError.OutOfRange)` — no truncated/wrapped value is
   ever materialized, so `256 → u8` can never alias to `0`, and `-1 →
   u8` never to `255`.

Success trace (`try_u8` on `int` 255, row 46): operand evaluated once →
extend 255 → compare `0 ≤ 255 ≤ 255` passes → `Ok(255)` as `u8`,
effect counter 1. Failure trace (`try_u8` on `int` 256): extend 256 →
compare fails above → `Err(OutOfRange)`, effect counter still 1, no
second operand evaluation on the error path, caller cleanup/writes
exactly as for any `Err` return. Total trace (`to_int` on `u8` 255,
row 55): verifier containment `0..255 ⊆ int` discharges the compare;
native zero-extends; no branch, no `Err` path exists.

### 6.4 Identity conversions

Rows 1, 12, 23, 34, 45, 56, 67, 78, 89, 100 lower to the same `Convert`
with `S = T`, mode `Total` (derivation trivially contains). Uniformity
is deliberate: one verifier path, one interpreter path, and hand-MIR
forgeries against identity rows are rejected by the same recomputation
instead of by a special case. Equal-range cross-type totals
(`i64 ↔ int`, rows 34/35/44/45; `u64 ↔ usize`, rows 89/90/99/100) are
also `Convert` operations: the value is copied unchanged, but the
*type* changes, which is exactly why bare `return x` stays `E2005`
(F01 `i64-int`, §9.3) while the explicit call is admitted.

### 6.5 Constants and the interpreter

- **Constants:** a `Convert` whose operand local was initialized by a
  typed `Const` executes §6.3 unchanged — no constant folding is
  proposed in the first executable slice. If a later slice adds
  folding, it must use the identical extend-compare-produce rule, must
  fold a checked out-of-range constant to a runtime `Err` value (never
  to a compile diagnostic, and never by evaluating the destination
  type's literal range check), and must not let the destination in the
  spelling change literal typing (§3.2). Fixture C12 (§9.2) pins the
  no-folding behaviour at the observable level.
- **Interpreter:** executes the same `Convert` instruction from the
  same verified MIR, widening through a signed domain that contains
  all §2.3 values. Interpreter ⟷ oracle agreement is tested, not
  assumed (§9.5); the interpreter is an implementation under test, not
  the oracle's source.

### 6.6 Native emission categories (future slice checklist)

Emission is per signedness/width category, never a per-pair cast table,
and every checked sequence orders extend/compare before narrowing:

| Category | Example rows | Required instruction shape |
|---|---|---|
| Signed → wider signed (total) | i8→int (5) | sign-extend; no compare |
| Unsigned → wider/equal signed (total) | u8→i16 (52), u32→int (75) | zero-extend; no compare |
| Unsigned → wider unsigned (total) | u8→u64 (59) | zero-extend |
| Equal-range (total) | i64→int (35), u64→usize (90), identity | copy |
| Checked signed source | int→u8 (46) | sign-extend to safe domain, compare both bounds, branch `Ok`/`Err` |
| Checked unsigned source | u64→i64 (84) | zero-extend to safe domain, compare, branch |

"No per-pair exceptions, unchecked native casts or C `long`
assumptions" (F04 acceptance) is a review checklist item against this
table in the future slice, on both hosts (§9.5).

## 7. Diagnostics, spans and precedence

No new diagnostic code is proposed; existing codes are applied as
follows (final application of `E2007` to pair-mode mismatch is owner
decision D6). One diagnostic per conversion call site (operand-internal
diagnostics aside); an `Error`-typed operand suppresses secondary
pair/type diagnostics, per existing recovery-type practice.

| # | Situation | Code | Span | Notes |
|---|---|---|---|---|
| 1 | Call qualifier `convert` is **unbound** (no import and no lexical/module binding of that name) | `E2002` | qualifier identifier `convert` | Ordinary undefined name in a member receiver: no module/member lookup, no catalog dispatch, and no `E2024` or row-6 diagnostic (§3.1, N4b). Bound-but-ambiguous qualifier (N5) and bound missing export (row 2) are distinct cases and never reach this row; a bound lexical/user `convert` resolves as that receiver/module first (N1–N3, N5) |
| 2 | Qualifier bound to a module, but the member is not a public export of it — for `std.convert`, an unknown conversion export (`to_i128`, `to_bool`, `try_bool`, `try_string`, `to_f32`/`try_f32` in this slice); for any other bound module, a missing/private member | `E2024` | member identifier e.g. `to_i128` | Presupposes a **bound** qualifier: with no import/binding, row 1 `E2002` at the qualifier governs instead and this row must not fire. Destination names outside the ten integer spellings are not exported in this slice; float names arrive only with the 04b slice. For such destinations **neither** prefix exists, so missing-export `E2024` governs — there is no "wrong prefix" to diagnose, and row 2 precedes row 6 |
| 3 | Bare **bound** module `convert` / `convert(...)` as value or call | `E2010` | existing module-value span | Ordinary module rule, bound module symbol only — unbound bare `convert` is row 1 `E2002` |
| 4 | Arity ≠ 1, or `mut`/`move` modifier on the operand | `E2010` | call span (arity) / argument incl. modifier (mode) | Checked before operand-type/pair validation; no secondary diagnostic |
| 5 | Operand type is not an integer primitive (`bool`, `float`/`f32`/`f64` in this slice, `string`, `buffer`, struct/enum/array/`Result`/`Option`/sealed/`void`) | `E2005` | argument expression; related span = callee | Precedent: fixed-signature builtins reject wrong argument types with `E2005` (`to_string` on other integer widths). No range check is performed |
| 6 | Integer operand, wrong prefix: `to_T` on a partial pair, or `try_T` on a total pair | `E2007` (proposed application) | whole qualified callee `convert.to_u8`; related span = argument | Message must name `S`, `T`, both intervals, and the correct spelling. Value-independent: `to_u8(255)` is still invalid (C12). Alternative considered: a new code — §11 D6. **Scope check:** row 6 applies only where a classification row exists for `(S,T)`. Every integer source × integer destination has exactly one valid prefix (desk-checked in §4: each of the ten destinations has ≥1 total and ≥1 partial source row, so no integer destination is `to_`-only or `try_`-only and the correct alternative always exists). Where no row exists — non-integer source (row 5, `E2005`), nonexported destination on a bound qualifier (row 2, `E2024`), or unbound qualifier (row 1, `E2002`) — `E2007` must not fire |
| 7 | Conversion call inside `requires`/`ensures` / invariant / `old(...)` | `E2013` / `E2020` / `E2019` | call span | Ordinary-call purity; no pure special case for `to_` (the `len`/`to_string` precedent). Applies only when rows 4–6 pass |
| 8 | Checked result discarded/lost (bare statement, overwritten, branch-lost…) | `E2025` | existing origin/loss-site spans | Mandatory-handling rule unchanged; `to_` results are not `Result`s and are unaffected |
| 9 | `?` on a `try_T` result inside a function returning a different error type; or `?` on a `to_T` result | `E2005` | existing propagation spans | No implicit error conversion (`ConversionError` ≠ `InputError` ≠ `int`) |
| 10 | Forged `Convert` in hand MIR (mode, result type, source type lie) | `E9000` | MIR instruction span | Verifier (§6.2); no `VerifiedMir`, no emission. Never leaks to source diagnostics |

**Precedence (proposed freeze, D6):** rows fire in table order for a
single call site — invalid *operation shape* (rows 1–6) before purity
(row 7) before handling obligations (row 8, a later pass); range
checking is runtime-only and therefore after all compile-time rows.
Operand-internal diagnostics (undefined name, operand's own type
errors) occur while typing the operand at row 5's step and suppress
rows 5–6 secondaries via the `Error` type. Combined-defect fixtures
(invalid pair inside a predicate; wrong-mode call to an unknown export)
must pin exactly-one-diagnostic outcomes in the future slice. In
particular, qualifier resolution precedes member lookup, and
missing-export precedence is encoded by row order: with
`import std.convert` in scope (bound qualifier),
`convert.try_bool(1)` produces row 2's `E2024` and never a row-6
`E2007`, because no classification row exists to be "wrong" against;
the same spelling with `convert` unbound produces row 1's `E2002`
at the qualifier and no member diagnostic at all. A bound
`convert.to_u8(true)` produces row 5's `E2005`, likewise never `E2007`.

## 8. Core readability: before / after

`docs/CORE.md` requires, per user-facing change, a before/after example
assessed by: (i) trace the main calculation and a failure case from
source alone; (ii) identify ownership/changes from signatures;
(iii) predict a small change's effect. The seven-program release review
is not claimed here — only these snippets are assessed.

### 8.1 `convert.to_int` (total widening; row 55 shape)

Before (the PNG counting pattern, at `91cb6aa`):

```yom
fn byte_value(b: u8) -> int:
    var candidate: u8 = 0
    var n = 0
    while candidate != b:
        candidate += 1
        n += 1
    return n
```

After (proposed; test-copy snippet only, §8.3):

```yom
import std.convert

fn byte_value(b: u8) -> int:
    return convert.to_int(b)
```

Assessment: (i) the calculation and its (impossible) failure are visible
in the signature — `to_int` on a `u8` cannot fail, so no error handling
is silently missing and none needs inventing; (ii) both values are
`Copy` scalars, `b` remains usable, nothing is owned or mutated;
(iii) changing the destination (`to_i64`) is a one-word edit whose
totality the checker re-proves. Python's `int(b)` is shorter but also
truncates/converts silently in other contexts; the explicit `to_`
spelling buys the range guarantee the counting loop existed to fake.
The deleted loop also deletes its bookkeeping (`candidate`, `n`) and an
extra nesting level — complexity removed, none added beyond the import.

### 8.2 `convert.try_u8` (partial narrowing; row 46 shape)

Before (current workaround pattern: manual guard, untyped error, and a
counting loop to manufacture a `u8`):

```yom
fn checked_byte(n: int) -> Result[u8, int]:
    if n < 0 or n > 255:
        return Result.Err(-1)
    var candidate: u8 = 0
    var count = 0
    while count < n:
        candidate += 1
        count += 1
    return Result.Ok(candidate)

fn use_byte(n: int) -> Result[u8, int]:
    let b = checked_byte(n)?    # error code -1 must be re-explained by caller
    return Result.Ok(b)
```

After (proposed):

```yom
import std.convert

fn checked_byte(n: int) -> Result[u8, ConversionError]:
    return convert.try_u8(n)

fn use_byte(n: int) -> Result[u8, ConversionError]:
    let b = convert.try_u8(n)?
    return Result.Ok(b)

fn report_byte(n: int) -> int:
    match convert.try_u8(n):
        case Result.Ok(b):
            return convert.to_int(b)
        case Result.Err(ConversionError.OutOfRange):
            return -1
```

Assessment: (i) failure is a typed, matched value — a reader can explain
`-1`, `256`, and `255` from the signature and §2.3 alone, with no trap
and no sentinel amounting to a second hidden channel; the error type
travels with `?` exactly like `InputError` does today; (ii) `n` is read,
never consumed; the returned `Result` is `Copy` and still subject to
`E2025` if lost, which the `match`/`?` dispositions make visible;
(iii) widening the accepted range is an explicit spelling change
(`try_u16`) whose type the checker enforces at every consumer. New
rules a reader must learn, honestly counted: the `to_`/`try_` prefix
distinction (total vs checked) and `ConversionError` as a name. Both
are already the shape of `Result`/`?`, and no existing rule changes.

### 8.3 PNG `byte_value` replacement (proposed test copy only)

F04 04c permits replacing the counter **only in a test copy**. Proposed
snippet for that copy (not applied to `native-lab/png/main.yom`):

```yom
import std.convert

fn byte_value(b: u8) -> int:
    return convert.to_int(b)
```

`u32le`'s arithmetic is unchanged. Acceptance for the future fixture
C8 (§9.2): feeding bytes `00 01 7f 80 ff` through `buffer_get` +
`byte_value` yields exactly `0 1 127 128 255` with no counting loop in
the test copy and no other behavioural change to the PNG program.

## 9. Fixture mapping (future slice; IDs are normative)

All cases below are **proposed fixtures**, individually reported per
`execution.md` (id, host, backend, input, exact expected exit/stdout/
diagnostics/counters). None exists yet; this document creates no files
under `native-lab/`. Expected numeric outcomes come only from the §5
oracle. "Oracle row" cites matrix row(s) of §4.

### 9.1 04a — matrix generation

Generation rule per ordered pair `(S,T)` (F04-01 fixtures text):
`fixture_values(S,T)` from §5 — source endpoints; representable
`-1, 0, 1`; destination endpoints with offsets `-1, 0, 1` restricted to
the source interval; deduplicated, ascending — except `S = u8`, which
is exhaustive `0..255`. Boundary classes hit per value: below-range
(`v < lo(T)`), at-low (`v = lo(T)`), inside, at-high (`v = hi(T)`),
above-range (`v > hi(T)`). Total rows generate only inside/at classes
— an `Err` expectation on a total row is itself a fixture-generation
failure.

| ID | Coverage | Expected (all via §5 oracle unless stated) |
|---|---|---|
| A1 | Every pair, `v = lo(S)`, `v = hi(S)` (200 executions values across 100 rows; deduplicated where coincident) | `Ok(v)` iff `v ∈ interval(T)`, else `Err(OutOfRange)`; effect count 1 each |
| A2 | Every pair, representable `-1, 0, 1` (for unsigned `S`, `-1` is not a source value and is skipped — never fed as `u8`) | Oracle outcome; in particular signed→unsigned rows fail `OutOfRange` at `-1` |
| A3 | Every pair, `lo(T)-1, lo(T), lo(T)+1, hi(T)-1, hi(T), hi(T)+1` restricted to `interval(S)` | Oracle outcome; classes at-low/at-high/inside/below/above all exercised where the restricted set permits |
| A4 | Ordering meta-case: emitted fixture values per row strictly ascending, deduplicated (generator assertion, incl. exhaustive `u8`) | Generator output order equals §5 emission order |
| A5 | Exhaustive: `S = u8`, all `v ∈ 0..255`, all 10 destinations (2560 cases, rows 51–60) | `Ok(v)` for rows 52–60 at every `v`; row 51 `Ok` for `v ≤ 127`, `Err(OutOfRange)` for `128..255` |
| A6 | Highlighted boundary (row 46, `int → u8`): `-1, 0, 1, 254, 255, 256` plus `int` endpoints | `-1` → `Err`, `256` → `Err`, `255` → `Ok(255)`, `0/1/254` → `Ok`; endpoints → `Err`. This is the F04 `255 succeeds, 256 and -1 fail checked` case, spelled `try_u8` |
| A7 | Identity rows 1, 12, 23, 34, 45, 56, 67, 78, 89, 100 at endpoints ± classes | Always `Ok(v)` via `to_T`; `try_T` spelling rejected (A10) |
| A8 | Equal-range cross-type totals (rows 34, 35, 44, 45, 89, 90, 99, 100) at endpoints | `Ok(v)` with destination *type* changed; paired with §9.3 bare-return `E2005` controls |
| A9 | `to_T` misused on each of the 59 partial rows (one compile case per row, operand at `lo(S)`) | Single `E2007` (§7 row 6), exit 1, no stdout, no artifact |
| A10 | `try_T` misused on each of the 41 total rows (one compile case per row) | Single `E2007`, exit 1, no stdout, no artifact |
| A11 | Non-integer sources: `bool`, `float`, `string`, `buffer`, struct, enum, array, `Result[...]` operands to `to_int`/`try_u8` (incl. `to_u8(true)`) | Single `E2005` at the argument (§7 row 5) with no `E2007` secondary — no classification row exists for a non-integer source; floats here pin only the deferred-slice boundary |
| A12 | Unknown exports `to_i128`, `to_bool` **and** `try_bool`, `try_string`, `to_f32`/`try_f32`, called with `import std.convert` in scope (bound qualifier) | Single `E2024` at the member name (§7 row 2) for both prefixes — destinations with no valid rows have no wrong-prefix diagnostic; missing export precedes row 6. The same spellings with `convert` unbound are N4b, not A12: `E2002` at the qualifier (§7 row 1) |
| A13 | Arity/mode: zero args, two args, `mut x`, `move x` | Single `E2010` (§7 row 4); operand effects 0 (rejected before lowering) |
| A14 | Shadowing/undefined-qualifier controls N1–N5 (§3.6, incl. N4b unbound `convert` → `E2002` at the qualifier, §7 row 1, and N5 bound-but-ambiguous duplicate qualifier rejected before dispatch) + positive canonical-identity control | Ordinary user semantics / ordinary diagnostics as tabled in §3.6; positive control shares one declaration and Result identity across modules |
| A15 | Composition/reservation controls N6–N8 (§3.6/§3.7.3): unrelated-name nominal error (`RangeProblem`) with same `OutOfRange` variant spelling and 4/4 layout; legal different-owner `other.RangeProblem`/`other.try_u8` with identical variant, 4/4 layout and function name (N7b), with its separate illegal same-name sibling N7a (`enum ConversionError` attempted in `other`); swapped transport leaf / forged specialization | No coalescing by spelling or layout at any level: `E2023` at the declaration name for N7a (declaration-wide, never reaching transport), `E2005` at source level for N6/N7b, `E9000` for hand-MIR forgery; positive transport control (exporter `Result[u8, ConversionError]` wrapper imported intact) materializes by defining key with importer-recomputed layout/copyability (error leaf 4/4, §3.3) |

### 9.2 04c — evaluation, forged MIR, bytes

| ID | Coverage | Expected |
|---|---|---|
| C1 | Effect-once, total success: counter function returning `u8`, `convert.to_int(next())` | Counter = 1, converted value correct, single event in order |
| C2 | Effect-once, checked success: counter returning in-range `int`, `convert.try_u8(next())` | Counter = 1, `Ok` payload correct |
| C3 | Effect-once, checked failure (effect counterexample): counter returning `256` and separately `-1`; `?`-propagated out of a function also holding a live owned `buffer` | Counter = 1 on both `Err(OutOfRange)` paths (no re-evaluation in error handling); owned value destroyed exactly once on the `?` exit (live-owner counter back to baseline) |
| C4 | Nested/effect ordering: `convert.to_int(convert.to_int(b))` (row 55∘45) and an operand that records an event then returns | Inner call evaluated once, outer operand is that single result; event list has exactly the operand's event(s), in order |
| C5 | Forged MIR: `Convert{int→u8, Total}` hand-built (incl. an unreachable-block variant) | Verifier recomputes partial → `E9000`, no `VerifiedMir`, no emission (§6.2) |
| C6 | Forged MIR: `Convert{u8→int, Checked}` claiming `Result[int, ConversionError]` destination | `E9000` (derived mode/result mismatch) |
| C7 | Forged MIR: destination `Result[u8, int]`, and operand-local type lying about `S` | `E9000` each |
| C8 | Byte mapping: buffer bytes `00 01 7f 80 ff`, each `buffer_get` (`u8`) → §8.3 test-copy `byte_value` | Outputs exactly `0 1 127 128 255`; test copy contains no counting loop |
| C9 | Cleanup edges: live owner in scope; success returns normally, failure exits via `?` and via early `return` after `match` | Owner destroyed exactly once on every edge; allocation counter returns to baseline |
| C10 | Discarded checked result: bare `convert.try_u8(n)` statement in a `void` function | `E2025` (§7 row 8); `discard_result(...)` spelling accepted instead, per existing rule |
| C11 | Error-type mismatch: `convert.try_u8(n)?` inside `-> Result[_, InputError]` (and inside `-> Result[_, int]`) | `E2005`; explicit `match` translation accepted |
| C12 | Constants: `try_u8(255)`, `try_u8(256)`, `try_u8(-1)`, `to_int(255)` (literal `int`), `to_u8(255)` | `Ok(255)`, `Err`, `Err`, `255`, and `E2007` respectively — value never rescues wrong prefix; no compile-time range diagnostic for checked constants |

### 9.3 Four unchanged F01 `E2005` cases (must not move)

These audit cases (`91cb6aa` `sources.json`/`expected.json`) are
regression controls: conversions are explicit calls only, so all four
stay exit 1, empty stdout, single diagnostic at the shown span in
`app/main.yom`, no artifact — after any future implementation.

| Case | Source (`app/main.yom`) | Expected |
|---|---|---|
| `float-f64` | `fn conv(x: float) -> f64: return x` | `E2005`, start 37, end 38 (the returned `x`) |
| `i64-int` | `fn conv(x: i64) -> int: return x` | `E2005`, start 35, end 36 |
| `int-u8` | `fn conv(x: int) -> u8: return x` | `E2005`, start 34, end 35 |
| `u8-int` | `fn conv(x: u8) -> int: return x` | `E2005`, start 34, end 35 |

Even the total pairs (`u8→int`, `i64→int`) and the deferred float pair
(`float→f64`, same interval, distinct nominal types) remain `E2005`
when the conversion is implicit. Their explicit counterparts
(`convert.to_int(x)`, rows 44/45/55) are the *only* admitted spelling.

### 9.4 Shadowing fixtures

IDs N1–N5 and the positive control are tabled in §3.6 (A14) —
including N4b, the unbound-`convert` control (`E2002` at the
qualifier, §7 row 1, never `E2024` at the member); N6–N8 add
composition-level identity controls (A15): unrelated nominal error
(`RangeProblem`) with identical `OutOfRange` variant spelling and
4/4 layout, the legal different-owner `other.RangeProblem`/
`other.try_u8` control (N7b; its N7a sibling — declaring
`enum ConversionError` in `other` — is the separate declaration-wide
`E2023` reservation control and never reaches transport), and swapped
transport leaf. Review emphasis for the future slice: N1 must show
the *user's* result value flowing (proving no conversion ran), not
merely "no conversion diagnostic"; N4b must show `E2002` at
`convert` with no member/catalog diagnostic; N5 must fail at
load/qualification, never dispatch; N6, N7b and N8 must fail even
though variant spelling and 4/4 layout coincide at every step (the
error-type spelling in N7b *cannot* coincide: `ConversionError` is
reserved, §3.3).

### 9.5 Cross-backend comparison protocol (future slice)

For every accepted 04a/04c execution case: run interpreter and native
on **both** hosts (Linux x86-64 GNU, Windows x64 MSVC, same candidate
SHA) and compare exit, stdout bytes, and effect/owner counters to the
§5 oracle record for that `(S,T,v)`. Native instruction-shape review
against §6.6 categories is a separate checklist item (disassembly
inspection is a review activity in that slice; no tooling is asserted
here). Any mismatch on either host fails the case; zero selected
cases, skips, or stale oracle records fail the gate (`execution.md`).

### 9.6 04b deferred

Floats (`f32`/`f64`/`float` matrix, `NonFinite`/`OutOfRange`/`Inexact`
precedence, `2^24+1`/`2^53+1` exactness, infinities/NaN classes) are
**out of scope here**, per F04 step 3 and the F04-01 order: separate
reviewed slice, its own matrix/oracle extension (§5's oracle is
integer-only by design), and its own ADR decisions (§11 D10). In this
slice the only float expectations are negative controls A11/A12 and
the unchanged `float-f64` audit case.

## 10. Alternatives considered and rejected

| Alternative | Why rejected (proposal reasoning for owner) |
|---|---|
| Implicit widening/narrowing conversions | Hides range/signedness change; contradicts audit `E2005` cases and `TYPE_SYSTEM`/`LANGUAGE` no-implicit-conversion rules; makes `return x` change meaning by context |
| Public generics `convert.to[T](x)` / trait-bound conversion | F04 step 1 forbids the dependency; forces Alpha-5 generic resolution into a primitive rule and reopens §3.6 generic-source ambiguity for all rows |
| Spelling-based intrinsic (checker string-matches `to_u8`, codegen re-parses) | Breaks declaration identity: N1 user modules would be hijacked, and hand-MIR/symbol renaming could forge conversions. Resolution-time lookup (§3.5) is the only spelling-sensitive step |
| `Result[T, int]` / reuse `InputError.Overflow` | Int codes are not distinguishable error *types*; `InputError` is the text/IO domain and would make conversion failures compose with `read_line` errors for free (`?`), hiding provenance |
| Panic/trap on out-of-range (assert-style) | Range failure of parsed/foreign data is recoverable application data, not a programming error; F01/F04 explicitly require checked failure. Contracts remain for *programmer* preconditions |
| Truncate-then-check / wrapping cast | Aliases `256→0`, `-1→255`; the failure class becomes undetectable. §6.3 extend-compare-produce is mandatory shape |
| Optional-returning `try` (`Option[T]`) | Discards the failure reason the caller must distinguish (below-range vs above-range handling, logging, protocol mapping) |
| Per-pair hand-written exceptions in codegen | 100-way tables drift from the verifier's derivation; §6.6's six categories are exhaustive over signedness/width class |
| Incrementally extending the historical signature whitelist per library/type (e.g. a `ResultOfConversion` mirroring `ResultOfInput`) | Owner-forbidden library-specific exception: every new error type would demand another descriptor variant and another admission decision, and transport would stay spelling/shape-based instead of identity-based. The general composition (§3.7.2) replaces the whitelist wholesale under F02/F03 |

## 11. Decisions required from the owner (ADR)

None of the following is approved by this document. Each needs an
explicit owner decision (an ADR or ADR amendment) before any
executable slice is dispatched:

| ID | Decision |
|---|---|
| D1 | Adopt `std.convert` as defining module and the `convert.to_T` / `convert.try_T` spelling family (§3.1–3.2) |
| D2 | Freeze §2.3 ranges on both described targets, including "`usize` is 64-bit on every supported target", despite gap G-T1; or require a target-parameterized width source first |
| D3 | Identity pairs are admitted as `to_T` conversions (§6.4), rather than rejected as redundant |
| D4 | `ConversionError`: synthesized nominal unit enum, `OutOfRange` tag 0 only, layout size 4 / align 4 (§3.3), declaration-wide `E2023` reservation for any user `struct`/`enum` of that name in any module (non-type bindings keep ordinary meaning), available without import; and the deferred float-variant strategy (§3.3) |
| D5 | Physical home of the classification data and 100 concrete declarations (synthesized vs bundled-source declarations), incl. F06 exposure coordination. The catalog/rows are classification data only (§3.7.4), never transport admission |
| D6 | Diagnostic applications in §7 — notably `E2007` for pair-mode mismatch vs a newly allocated code, incl. unbound-qualifier `E2002` vs bound missing-export `E2024` (§7 rows 1–2) — and the precedence freeze (incl. purity position) |
| D7 | Conversions are ordinary impure calls in contracts (`E2013`/`E2020`/`E2019`), with no pure special case |
| D8 | MIR `Convert` instruction form, verifier recomputation in all blocks, and "no constant folding in slice 1" (§6) |
| D9 | Qualified-call-only surface: requires `import std.convert`, no unqualified fallback; unbound `convert` qualifier is `E2002` (§3.1, §7 row 1) |
| D10 | Defer floats/04b to a separate reviewed slice and decide the shared-vs-separate float error type then |
| D11 | Shadowing stance: user `convert` modules/bindings always win by identity (N1–N5), per existing module-member rules |
| D12 | Make the general F02/F03 structural type composition (§3.7.2 — nominal defining keys, uniform `Result[T,E]`, importer-side layout/ownership recomputation, independent verification) a prerequisite for cross-boundary `try_T` exposure, replacing the historical signature whitelist wholesale. Explicitly **not** an incremental whitelist extension and **not** a `ConversionError`-specific descriptor variant; no native ABI change |

## 12. Risks and unresolved semantics

| ID | Risk / open point | Mitigation in this proposal |
|---|---|---|
| R1 | `i64`/`int` minimum as a *source literal* in future fixtures (`-9223372036854775808` may parse as negation of an out-of-range positive literal under existing literal rules) | Oracle is unaffected (mathematical values). Future slice must generate `S`-typed bindings whose literals the pinned checker accepts, or construct minima arithmetically; §9 fixtures assume a generator solution is proven in that slice, not here |
| R2 | Historical separate-check whitelist rejects `Result[T, ConversionError]` (and most nominal shapes) at the export — context only (§3.7.1); this proposal does not extend it | Risk is *unavailability*, not incorrect admission: cross-module `try_` exposure waits for the general composition (D12, §3.7.2). Single-module and merged-graph programs need no transport. Any per-library whitelist patch instead of the general mechanism is a review failure (§10) |
| R3 | A future supported target with 32-bit `usize` invalidates the `usize` column/rows | Closed target set today (G-T3); D2 freeze makes the assumption explicit and versioned |
| R4 | Adding float variants to `ConversionError` later breaks exhaustive matches written against this slice | D4/D10 force the choice into the float ADR with full knowledge |
| R5 | Conversion calls with generic (type-parameter) sources have no concrete `S` at definition check | Concrete-only fixtures here; generic-definition behaviour is an unresolved F02/ADR-032 integration decision (§3.6) |
| R6 | Fixture volume: A5 alone is 2560 execution cases plus ~200 endpoint cases and 100 diagnostic cases | Individually-reported policy (`execution.md`) accepts this; generator must stay deterministic (§5) and the runner must report every case — volume is a scheduling cost, not a correctness shortcut |
| R7 | Native checked sequences have 10×10 signedness/width combinations | §6.6 collapses them to six categories; per-pair emission tables are a review failure (§10) |
| R8 | `int` literal defaulting interacts with `try_T` on literals (`try_u8(256)` is runtime `Err`, surprising to readers expecting a literal diagnostic) | §3.2 pins no-expected-type typing deliberately; C12 fixtures pin behaviour before users depend on folklore |

## 13. Execution handoff record (`execution.md` format)

```text
ID / parent / base / target branch / prerequisites and approval references:
  F04-01 / F04 steps 1-2 / base 91cb6aa, alpha 81ebe5b (type/target files
  identical) / ni/f04-01 @ a9732e1 / P3 confirmed; F01-01, F02-01, F02-01A
  confirmed; order ACCEPT 643f74c (prior 1361df2 CHANGES_REQUESTED B1/B3).
Rule being restored / smallest failing program / expected before and after:
  No explicit integer conversion exists: bare `fn conv(x: u8) -> int:
  return x` is E2005 (F01 u8-int). After (proposed): `convert.to_int(x)`
  is total row 55; bare form stays E2005 (9.3). Checked: `convert.try_u8(n)`
  returns Err(OutOfRange) for n=256 and n=-1, Ok(255) for n=255.
Inputs / exact output types and bytes / modes / effects / destruction owner:
  One plain-read Copy integer operand, evaluated once; outputs `T` resp.
  `Result[T, ConversionError]` (compiler enum; `ConversionError`
  layout size 4 / align 4 per ADR-012, §3.3, `Result` payload layout
  per ADR-012/016 and `T`); no allocation, no owner created/destroyed
  by the call;
  caller owners keep ordinary cleanup on ?/early/normal exits.
Approved decisions / file allowlist / forbidden changes / dependent callers:
  Approved: design-doc-only slice (this file). NOT approved: D1-D12 (12).
  Allowlist: planning/native/foundation/conversions.md only. Forbidden:
  code, syntax, runtime, fixture, bundled-module and ledger changes.
  Dependents: future F04 executable slice (after F02/F03 + owner ADR);
  F06 public exposure; F08 scalar classification consumes same table later.
Case ID -> fixture -> command -> expected exit, output, diagnostic, counters:
  A1-A15, C1-C12, N1-N8, F01 four E2005 controls mapped in section 9 to
  future individually-reported runner cases on both hosts vs section-5
  oracle. This slice: no fixture files, no commands run (doc review only).
Observed result -> evidence URL, job, SHA, platform, toolchain and logs:
  None. No builds/tests performed per assignment; remote namespace: none.
  Desk evidence: pin diff empty; matrix cross-foot 41/59 (section 4).
Compatibility delta / performance comparison / remaining unsupported cases:
  Delta if adopted: new qualified calls only; implicit forms unchanged;
  cross-boundary Result[T,E] rides the general F02/F03 structural
  composition (3.7.2, D12) replacing the historical whitelist wholesale
  -- no incremental whitelist extension, no ConversionError-specific
  transport variant, no native ABI change. Performance:
  unmeasured (doc slice); checked ops are one extend+compare+branch,
  totals are extends/copies — to be measured in executable slice.
  Unsupported here: floats (04b), generic sources (R5), 32-bit usize (R3).
Rollback commit or switch point / reviewer / verdict / Lead gate:
  Withdraw only this document (single-file rollback). Reviewer: pending
  independent document review. Lead gate: owner ADR on D1-D12 before any
  executable dispatch; F04 steps 3-4 remain separately ordered.
```

## 14. Reviewer desk-check (this slice's only validation)

Independent document review should, without building anything:

1. Recount §4: 100 sequentially numbered rows, source-major then
   destination-major in the listed type order; recompute each row's
   inclusion from §2.3 (spot-check every `⊆` against both endpoints)
   and cross-foot 41 total / 59 partial per source and per destination.
2. Verify §2.1 against both pins (`bit_width`, `integer_range`,
   `pointer_bytes`) and confirm G-T1/G-T2 are stated, not smoothed over.
3. Verify the four F01 spans/exits in §9.3 against
   `91cb6aa:native-lab/foundation/cases/F01/expected.json`.
4. Trace §6.3 once (row 46, `255` and `256`) and the forged-`Total`
   rejection (C5) purely as specification text.
5. Confirm no other file changed (`git status` shows only this
   document), and that §11 lists every semantic choice the proposal
   needs from the owner.
6. Confirm every "whitelist" mention is historical or prohibitory:
   no incremental signature-whitelist extension, library-specific
   exception, `ConversionError` transport variant, or spelling
   intrinsic is proposed anywhere (§3.5, §3.7, §10, D12, R2, §13);
   confirm the §4 catalog is described only as classification data
   (§3.7.4) and the wrong-prefix scope check (§7 row 6) holds —
   destinations with no rows on a bound qualifier yield `E2024`,
   never `E2007`.
7. Confirm the three corrections against `efc386c`: unbound
   `convert` is `E2002` at the qualifier, never `E2024` (§3.1, §7
   rows 1–2, N4b/A14); the `E2023` reservation is declaration-wide
   for struct/enum declarations, so N7a (`enum ConversionError` in
   `other`) fails at its declaration and the legal owner control is
   N7b (`other.RangeProblem`, §3.3, §3.6, A15); and `ConversionError`
   layout is ADR-012 size 4 / alignment 4 (§3.3).

**Rollback:** withdraw only this design document.
