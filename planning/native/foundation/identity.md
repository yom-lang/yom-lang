# F02-01 · Project identity, grants, loans, drops and clauses — one integration path

Desk design for [F02-01](../../../planning/native/F02-01.json). No code is
changed by this note. Pins: native `62c56ff` (`ni/yni` base), Alpha 5
`1918f5d`. Specifications: [execution](execution.md), [F02](F02.md),
[F03](F03.md), [F05](F05.md), [ADR-032](../../../docs/ADR-032.md),
[ADR-039](../../../docs/ADR-039.md). This note traces both pins and freezes
one integration path; it does not claim either pin already satisfies it.

## 1. The `public_exports` conflict, located

`git merge-tree --write-tree --name-only 1918f5d 62c56ff` (desk simulation
only) reports one content conflict: `crates/yom-driver/src/pipeline.rs`.
The conflict is not cosmetic. Both pins define `fn public_exports` over
incompatible module representations:

| | `62c56ff` (native) | `1918f5d` (Alpha 5) |
|---|---|---|
| `LoadedModule` (`modules.rs`) | `body: LoadedBody::{Source(ParseResult), Native(NativePackage)}`; `parsed()` returns `Option` | `parsed: ParseResult` directly; no native body |
| `PreparedModule` (`pipeline.rs:208` / `:204`) | `{ loaded, body: PreparedBody::{Source{resolution,info,enum_keys}, Native(_)} }` | `{ loaded, resolution, info, enum_keys }` flat |
| `ModuleExport` (`yom-resolve/symbol.rs`) | `{ name, symbol, span }` — functions only | `{ name, symbol, span, kind }`, `kind: ModuleExportKind::{Function,Struct,Enum,Trait}` |
| `public_exports` (`pipeline.rs:455` / `:398`) | Matches the body: native exports enumerated by descriptor index (`symbol = index`, span = virtual symbol span); source exports = `pub fn` only via `resolution.symbol_at(name.span)` | Assumes source body: enumerates `pub` functions **and** structs, enums, traits with their `kind`; direct field access `prepared.loaded.parsed.module`, `prepared.resolution` |

Consequences that a textual resolution would miss:

- Alpha's body dereferences fields that do not exist on a native module
  (no resolution, no parse). Native modules must never reach it.
- Native's body drops struct/enum/trait exports entirely, and its resolver
  stamps every placeholder `SymbolKind::Function`. Alpha's qualified types
  (`resolve_type_expr`, `yom-resolve/src/resolve.rs:802`, absent at
  `62c56ff`) depend on `kind`.
- The same function name therefore has two different contracts: "serve
  descriptor exports plus source functions" (native) vs "serve all public
  declarations of a source module" (Alpha).

### Resolution (design)

Keep the `62c56ff` body enum as the single representation — it is a strict
superset — and give it Alpha's accessors:

```text
PreparedModule { loaded, body }
  LoadedBody::Source(ParseResult) | LoadedBody::Native(NativePackage)
  PreparedBody::Source { resolution, info, enum_keys } | Native(NativePackage)

public_exports(prepared):
  Native(package)  -> enumerate descriptor order; ModuleExport { name,
                      symbol: from_index(index), span: export.symbol_span,
                      kind: Function }
  Source{..}       -> pub fn/struct/enum/trait, kind per declaration,
                      symbol via resolution.symbol_at(name.span)
```

`ModuleExportKind` (Alpha) is retained; native exports are always
`Function`, matching the native resolver stamp at `62c56ff`
(`external_placeholder` always records an `ExternalFunction`). The
Alpha-side direct-field accesses (`prepared.resolution`, `module.info`,
`module.loaded.parsed`) become body accessors that fail closed (internal
diagnostic) on a native body, as `source_info()` already does at `62c56ff`.

## 2. The one integration path

One dispatcher, one verification tail, three external-target kinds that
never mix. A placeholder symbol resolves to exactly one kind, decided by
the defining body's kind — never by name or layout.

```text
analyze_graph (dispatcher, Alpha shape)
  |-- any non-bundled SOURCE module declares user items
  |     (module_declares_user_items, pipeline.rs:618)
  |     -> analyze_merged_project_graph (Alpha, extended below)
  '-- otherwise
        -> separate-check path (62c56ff shape)
  both branches:
    bundled modules   : checked separately, merged by merge_hir_modules
    native modules    : never AST-merged, never BundledHir; foreign leaves
    project modules   : merged-check (branch 1) or separate-check (branch 2)
    tail (single)     : monomorphize -> lower_mir -> validate_ownership
                        -> validate_result_handling
                        -> verify_module_with_grants(env, foreign)
                        -> VerifiedMir (+ native_inputs)
```

### 2.1 Project source modules: Alpha timing, F02 keys

Branch 1 adopts Alpha's timing — merge project ASTs **after** per-module
resolution, **before** type checking, then check once
(`analyze_merged_project_graph`), because ADR-032 coherence, trait
selection and generic specialization are whole-program decisions
(U-7) and clauses/invariants then relocate by construction (same AST
nodes, defining-file spans preserved). Native modules are excluded from
`merge_project` inputs and contribute zero merge symbols (as at
`62c56ff`); the dispatcher trigger is evaluated over source bodies only.

Required correction to Alpha's `merge_project` before F02 acceptance:
its identity is a dotted **string** (`path.join(".")` prefix, entry
unprefixed). F02 step 1 requires one interned declaration key —
resolved package instance + defining module + declaration index in
deterministic declaration order, generic instances qualified by ordered
canonical arguments — not serialized paths and not hash iteration. The
merged resolution's deterministic bases (dependency-first load order)
are where keys are reserved; string renaming inside `Canonicalizer`
is an implementation detail to be replaced by key interning, not the
identity itself. Until that lands, 02b/02e below are only partially met.

Bundled modules stay on the separate-check + `merge_hir_modules` path
(the merge itself is identical at both pins): exporter-local symbols are
never copied into importers; only `CanonicalType` keys coalesce enums via
`ensure_merged_enum`, exactly as ADR-039 requires. The separate-check
*signature whitelist*, however, differs at the pins (§2.2 freeze).

### 2.2 External targets: three kinds, one tail

| Defining body | Placeholder becomes | Signature source | Merge contribution |
|---|---|---|---|
| Project source (branch 1) | internal merged symbol (remapped in `merge_project`/`Resolution::merge_parts`) | the single whole-program checker | merged AST declarations |
| Bundled / separately-checked source | merged global symbol `base + export_symbol.index()` via `external_targets` (`merge_hir_modules`) | `build_external_signatures` → `canonical_external_signature` whitelist over `CanonicalType` (**differs at the pins**, see freeze below; `Type::Struct(_) → None` in `canonical_type_of` at both pins) | `BundledHir` with `symbol_count = resolution + synthetic` |
| Native descriptor | `CallTarget::Foreign(span)` via `lower_module_with_foreign` + `foreign_targets_for` (62c56ff `pipeline.rs:634`) | validated `ForeignSignature` from the descriptor (schemas 1–3); `build_external_signatures` native branch synthesizes `Result[T,int]`, all-`Read` modes | zero symbols, no `BundledHir`; `native_inputs` recorded on success only |

**Branch-2 whitelist freeze (preservation first, general projection
second).** The pins do not agree here, and the integration must not
average them:

- `62c56ff` `canonical_external_signature` has `is_concrete_result`:
  `Result[int|string|buffer, int]` is admitted in **both** parameter
  and return positions (ADR-039, accepted on `ni/yni`), on top of the
  shared OS/JSON/InputError shapes.
- `1918f5d` has no such helper: the same concrete shapes return `None`
  from the whitelist and fail `E2024` ("a type that cannot cross a
  module boundary") at the export span on the separate-check branch
  (its `project_modules.rs` correspondingly lacks the
  `concrete_results_*` / `imported_result_*` tests).

Freeze: **step A (integration)** — branch 2 preserves the `62c56ff`
whitelist verbatim, including `is_concrete_result`; Alpha's `E2024` for
those shapes is overridden as a regression, not preserved. Branch-2
fixtures for step A are **non-generic, functions-only** exports over
the whitelisted shapes (user types, traits and generic instances never
cross branch 2; they route to branch 1 or fail `E2024`). **Step B
(F02)** — the general nominal projection (declaration keys, §2.1)
replaces the whitelist wholesale; only then do branch-2 fixtures grow
`Size`/`Result[Size,Error]` shapes. 02a/02c below are written against
that order.

Rich values never cross as foreign: `ForeignSignature` parameters are
primitives only (schema 2: int/string; schema 3 adds buffer inputs and a
string/buffer owned result, capacity 1–16777216). A `Result[Image, …]`
from a native adapter must be wrapped by an ordinary Yom source function
(ADR-039) and then crosses as a project-source/bundled signature, not as
a foreign grant.

### 2.3 Typed grants through `VerifiedMir` (preserve native additions)

Adopt `62c56ff`'s combined entry point for **both** branches:

```text
verify_module_with_grants(mir, env_grants: Option<&EnvGrants>,
                          foreign: &ForeignGrants) -> VerifiedMir
VerifiedMir { module, foreign }   // foreign stored; env grants consumed
verify_foreign_call: grant lookup by exact span -> arity -> operand
  type + completeness -> destination is_canonical_result(signature)
  (MirEnum::is_foreign_result: 2 variants, tags 0/1, payload_offset 8,
  size 16, align 8, copyable iff result is int, Ok/Err payload types)
expected_borrows(Foreign) = all-Read markers, checked structurally
  in every block including unreachable ones
ownership: Foreign call arguments are Read (both apply_instruction arms)
default / env-only verification: empty ForeignGrants rejects every
  CallTarget::Foreign as E9000 (fail closed)
```

The branches diverged at `584c513`. Alpha `1918f5d` lacks the native
additions: the `CallTarget::Foreign`
variant (`yom-hir/src/lib.rs`), `lower_module_with_foreign`, the foreign
arm in `yom-mir/src/lower.rs`, both
ownership arms, and foreign verifier grant types/functions.
Preserve these once in the integrated tree. Recheck the dispatcher and
merged bases (§2.1–2.2) and exercise the verifier independently with
malformed grants. `host_grants` (bundled `std.env/fs/json/process`
wrappers, identical at both pins) is unchanged and stays the only env
grant source.

Rejected alternative: extend `CanonicalType` with nominal keys and keep
separate checking everywhere (no AST merge). It satisfies ADR-039's
materialize-and-coalesce shape for functions, but trait coherence,
generic bounds and impl overlap are whole-program (ADR-032), so the
project graph would still need a whole-program pass; the merged-check
branch already provides it. The canonical projection remains mandatory
for the bundled/separate branch and for editor queries either way.

### 2.4 Loans, drops, clauses — the rules the tail must enforce

- **Loans (frozen identity model).** *Place identity* is whole-root,
  not field-path: each local is an owner or a view whose provenance is
  its root set; the alias set is `A(l) = {l} ∪ roots(l)`
  (`crates/yom-mir/src/verify/borrow_lifetimes.rs`, ADR-005
  `INV-BORROW-2`). A handle-typed `FieldLoad`/`IndexLoad` destination
  inherits `roots(object) ∪ {object}`; scalar loads and `Copy`/`Clone`
  destinations are snapshots (empty roots). Provenance is derived from
  the load instructions, never from the trusted `is_borrowed` flag.
  *Loan window*: `Borrow`/`BorrowMut { arg_index, local }` form one
  consecutive run immediately before the call and `EndBorrow` the
  reverse run immediately after (P3.02, structural in **every** block
  including dead ones); markers are not uses and ending a window does
  not end the projection's lifetime. *Joins/loops*: the lifetime
  analysis is a forward may-analysis — joins union roots and OR
  expiry, expiry is sticky per view local, redefinition kills old
  provenance, loops iterate to a fixed point, so a stale back-edge
  view is rejected at its next use (the definite-init flow meet is
  separate: live = AND, consumed = OR, known active variant must
  agree). *Expiry triggers* at whole-root granularity: owner moved /
  `take`-consumed / dropped, any destination write replacing a slot,
  a field/element store into a container, a `mut` call argument whose
  slot the callee may replace, and `mut self`/`buffer_push` contents.
  A derived handle may then only be read: passing it to `take`/`mut`
  or storing it into a container is rejected (`MutReceiver` exempt in
  the expiry rule, exclusive in the same-call rule). *Same-call
  conflicts*: distinct operands whose alias sets intersect with at
  least one exclusive (`Mut`/`MutReceiver`/`Take`, env `mut`/`take`
  slots, `buffer_push` arg 0) are `E9000` on reachable paths.
  *Foreign calls are all-`Read` by construction* (driver synthesis in
  `build_external_signatures`, verifier synthesis in
  `expected_borrows`), and `check_exclusive_aliases` matches only
  `Function | BufferPush | Env` — `Foreign` hits the wildcard return
  and is **ignored by the alias check**. That check therefore never
  covers foreign overlap; enforcement is the structural marker check
  (a `BorrowMut` marker, a missing/reordered `EndBorrow`, or any
  instruction interposed in the window is `E9000` in every block).
  Explicit 03b control: hand MIR granted foreign call whose two handle
  arguments alias one root, with a `BorrowMut` marker on either —
  must reject via the marker check, asserted as such. Move/drop/
  mutation of an owner inside an open window likewise breaks the
  consecutive run (structural `E9000`); before the call it expires
  dependent views (sticky, `E9000` at the reachable use).
  *Diagnostic codes differ by level* — do not conflate: at source
  level an overlapping exclusive/read pair on one root (including a
  projected place) is **`E2021`** and a use after `take`/move is
  **`E2001`**, pinned exactly by `crates/yom-driver/tests/borrows.rs`
  `source_holds_and_moved_use_stay_source_diagnostics`
  (`wrapped-read-vs-mut` and `mutate_read(o.inner.text, mut o)` →
  `E2021`, no artifact, not internal; `use-after-take` → `E2001`).
  The verifier-only MIR equivalents are `E9000` and must never leak
  back into source diagnostics.
- **Drops.** Cleanup is emitted once per owner on every exit edge:
  nested `with` break/continue release only crossed scopes; return and
  `?` from inside loops release every crossed scope; inner-loop break
  leaves outer scopes live; initializer failure releases only live
  owners (earlier field temporaries included). These edges are covered
  by identical `cleanup_edges.rs` tests at both pins and must be
  re-run, not re-derived, on the integrated candidate.
- **Clauses.** `HirContractClause { owner, ordinal, kind, selector,
  expr, span }` relocation is **split** in `remap_hir_module`
  (`crates/yom-driver/src/modules.rs`, identical at both pins):
  `function.contracts` relocates `owner`, the guarded selector's
  `enum_symbol`, and `expr`; `pending.contracts` (template/generic
  instances awaiting monomorphization) relocates only `owner` and
  `expr` — **`selector.enum_symbol` is not relocated**. Consequences,
  marked missing where they bite: cross-module generic guarded clauses
  are **missing at `62c56ff`** (a generic helper defined in a
  separately-checked module and instantiated in the entry carries a
  stale exporter-local `Result` symbol into the merged module); at
  `1918f5d` the merged branch **masks** this for project–project
  graphs (one checker, selector already a merged symbol) but bundled
  generic templates on that branch go through the same
  `merge_hir_modules` pending remap, so the risk is preserved there,
  not fixed. Required integration fix: relocate `selector.enum_symbol`
  in the pending loop with the same map as `function.contracts`, plus
  a concrete fixture — a generic forwarding helper in a
  separately-checked (bundled-shaped) module with **both** guarded
  `Ok` and guarded `Err` clauses, instantiated in the entry for each
  outcome; oracles: matching predicate evaluated exactly once,
  inactive predicate zero times (its bytes never inspected — the
  predicate would trap if evaluated on the wrong outcome), payload
  destroyed exactly once, trap span = defining module. Non-generic
  function clauses relocate correctly at both pins; defining spans
  survive every branch. Guarded
  `ensures` (`Result.Ok:`/`Result.Err:`) dispatch on the stored tag via
  `EnumDispatch` — the predicate runs only on the matching edge, the
  payload is never extracted, so **only the active outcome is checked
  and the payload is destroyed exactly once** by the ordinary owner
  path. This lowering is identical at both pins
  (`yom-mir/src/lower.rs` diff is the foreign arm only).

## 3. `merge_project` remapping trace (Alpha `1918f5d`, `program.rs:46`)

1. Bases: cumulative `resolution.symbols().len()` per input, in input
   order (entry first, then project modules in load order).
2. Per non-entry module: prefix = dotted import path; `local_types`
   maps struct/enum/trait names to `prefix.Name`; `project_exports`
   maps path → name → `ExportInfo { symbol: base + local, canonical }`
   for `pub` declarations only (entry exports are not registered —
   the entry is never imported).
3. `Canonicalizer::module` clones each AST and rewrites: declaration
   names (types/traits always; functions only when `!is_entry`),
   type expressions (qualifier → `project_exports` canonical name, else
   dotted fallback; unqualified → `local_types` unless shadowed by a
   type parameter), struct literals, match arms (`arm.module` →
   remap placeholder to export symbol), and module-member expressions
   (`rewrite_module_member`: placeholder → export symbol in `remap`,
   expression replaced by canonical `Name`, `extra_names` appended).
   Invariants, field defaults, trait/impl bounds and contract clause
   expressions are rewritten in place; spans are never touched.
4. Tests are merged from the entry module only. Non-project imports
   survive in `merged_module.imports`.
5. `Resolution::merge_parts` appends symbols in part order, remaps
   names/imports through each part's map (default `base + local`), and
   appends `extra_names` last so cross-module rewrites win at a span.
   External functions whose `module_path` is a project path are dropped
   (consumed by the merge); the rest (bundled) keep remapped symbols
   and are served by `external_targets` computed from merged bases.

Known asymmetries to fix or explicitly accept at integration: entry
functions keep bare names while others are prefixed; identity is
path-string based (§2.1); two packages bound to the same qualifier are
still rejected by the loader (loader/ambiguity tests identical at both
pins; the `concrete_results_*` tests are `62c56ff`-only, §2.2 freeze),
which is what currently keeps the string key unambiguous.

## 4. Native vs bundled external targets trace (`62c56ff`)

- Loader: `LoadedBody::Native(NativePackage)` after
  `validate_native_package` (descriptor containment, schema 1–3,
  target triple, artifact SHA-256, export symbol/profile rules; virtual
  symbol spans minted into the source map, text = C symbol).
- Preparation: native modules skip resolve/check entirely
  (`PreparedBody::Native`), contribute zero merge symbols, and are
  skipped by `materialize_enums`, the source-identity scan, and
  `BundledHir` construction.
- Signatures: `build_external_signatures` native branch binds each
  placeholder to `ForeignSignature.params()` as primitives, all-`Read`,
  return `Result[result, int]`. Source branch uses the whitelist
  (`canonical_external_signature`, incl. ADR-039 concrete
  `Result[int|string|buffer, int]` at `62c56ff` only).
- Targets: `foreign_targets_for` maps placeholder → virtual span;
  `lower_module_with_foreign` produces `CallTarget::Foreign(span)`;
  source placeholders instead map through `external_targets`.
- Grants: pipeline builds `ForeignGrants::typed((symbol_span,
  signature))` from validated exports only; `VerifiedMir` stores them;
  `native_link_input` is emitted only on verification success.

Alpha has no native loader, body, or target kind; bundled handling is
otherwise identical (catalog, trusted-op grants, `merge_hir_modules`)
**except** the §2.2 whitelist divergence (`is_concrete_result` is
`62c56ff`-only and is preserved by the freeze).

## 5. Fixture matrix (02a–e, 03a–e, 05a–d)

Oracle for every row: the future integrated candidate through the F01
runner cases (exit, stdout bytes, diagnostics with spans, drop/effect
counters — planned tooling, not yet existing), interpreter/native parity
where supported, both hosts. "Preserved" below means present in the
named pin's source/tests by desk inspection; none of it was re-run here.

### F02 — public identity

- **02a** `model → facade → app`, `Result[Image,ImageError]`, width 2,
  bytes unchanged, one drop, `Invalid` matches.
  - `62c56ff`: **missing** — `canonical_type_of(Type::Struct) → None`
    (both `check.rs` and `modules.rs` copies), so the signature
    whitelist returns `None`; caller sees `E2024` at the export.
    ADR-039 admits only `Result[int|string|buffer, int]`.
  - `1918f5d`: **preserved for project graphs** — merged branch checks
    the value once (`project_traits.rs`:
    `imported_types_traits_and_generic_bounds_run_natively`); native
    import of `Image` remains impossible by design (§2.2). On the
    separate branch Alpha also fails this (`E2024`, §2.2 freeze) —
    02a is a branch-1 fixture; branch-2 step-A fixtures stay
    non-generic/functions-only over whitelisted shapes.
  - Adversarial: substitute equal-layout `other.Image` (see 02b);
    drop-count oracle must show exactly one destruction.
- **02b** Two facade paths to `model.Size` interchange; unrelated
  equal-shaped `other.Size` → type error naming both origins.
  - `62c56ff`: **missing** — no qualified-type resolution at all.
  - `1918f5d`: **preserved modulo key form** — `resolve_type_expr`
    kind-checks (Struct/Enum/Trait), `project_exports` canonicalizes
    both paths to the one export symbol; distinct canonical names give
    distinct struct symbols and a checker mismatch. Missing: F02
    declaration keys (§2.1) and a both-origins diagnostic assertion.
- **02c** All F01 shapes: `Option[buffer]`, `Result[void,int]`,
  nested `Result[Option[Size],Error]`.
  - `62c56ff`: **missing on branch 2 for these shapes** — param
    whitelist admits `Option[int|string]` (+`Option[Child]`) only;
    concrete-`Result` requires success `int|string|buffer` (no
    `void`); `Size` unrepresentable. But note the pin split (§2.2):
    `Result[int|string|buffer, int]` **does** cross branch 2 here.
  - `1918f5d`: **preserved inside the merged project graph** (ordinary
    checker types); still **missing across the bundled boundary** and
    across native descriptors (primitives only); on branch 2 even the
    concrete-`Result` shapes above fail `E2024` (no
    `is_concrete_result`). Gate: step-A branch-2 fixtures assert the
    `62c56ff` shapes pass and `Option[buffer]`/`Result[void,int]`/
    nested-`Size` shapes fail closed with `E2024` (no coercion), until
    step-B projection replaces the whitelist.
- **02d** Private nested type in unused public fn, inaccessible field,
  external invalid construction, cycle, missing variant, use-after-move
  → distinct diagnostics, no emission.
  - Both pins: **partial**. Called exports fail closed (`E2024` at the
    export span / "no public export"); Alpha rejects private qualified
    types (`project_traits.rs`). **Missing at both**: validation of
    *uncalled* public signatures at definition (F02 step 4), the
    proposed `pub`-field freeze (F02 step 3, unapproved), and
    cycle diagnostics owed by F02. Use-after-move and missing-variant
    are ordinary checker diagnostics at both pins.
- **02e** Import order, checkout relocation, local shadowing → same
  identity; imported invariant failure cites the defining clause.
  - `62c56ff`: **missing** for types (no qualified identity).
  - `1918f5d`: **preserved modulo key form** — identity follows dotted
    import path and deterministic load order, not filesystem location;
    type parameters shadow `local_types` in `type_expr`; invariant
    spans keep their defining `SourceId` through the clone.
    `contracts.rs` invariant-span tests exist at both pins. Gate:
    reorder imports in a diamond graph; assert identical `Type` +
    identical failing span.

### F03 — independent MIR verification

Verifier layout recomputation (struct/enum size, align, offsets,
`MAX_AGGREGATE_BYTES`, recomputed `copyable` via `mir_copyable`) and
flow/borrow analyses are identical at both pins except the foreign
additions in §2.3. Hand-MIR coverage already exists at both pins and
must not be re-claimed as missing: `crates/yom-mir/tests/verify.rs`
(invalid operands/constants/calls; uninitialized locals and
all-path initialization incl. loops at :735–1004; unreachable blocks
still type-checked :968; move/drop consumption :1007, joins :1141,
borrowed/parameter locals :1226; flag-guarded drops incl. forged/
repeated :1278–1654; mode/aliasing rules :2263–2701 incl. handwritten
borrow windows), `crates/yom-mir/tests/enums.rs` (valid metadata :171;
empty/duplicate variants :238, layout mismatches :262, cycles :337,
invalid instructions :388, derived view into payload :479,
field-store variant mismatch :624, variant propagation through
move/copy/clone :722, branch-join agreement :790, invalidation by
mut call :857, oversized metadata :918, same-call alias :1040,
escapes :1126, stale refinement after join :1265),
`crates/yom-mir/tests/exclusive_borrows.rs` (same-call conflicts in
reachable branch/loop :697/:735, intentionally unchecked in
unreachable blocks :775, valid read/read and sibling cases :814+),
`crates/yom-mir/tests/borrow_lifetimes.rs` (view expiry on owner
drop/move/`take`/store :492–1199, joins :1777, stale loop back-edge
:1970, unreachable stale uses outside the reachable analysis :2236,
malformed locals/blocks :2266), `crates/yom-mir/tests/escape_borrows.rs`
(:899–945, direct and moved derived-view drops), driver `tests/borrows.rs` (marker
windows; `E2021`/`E2001` source codes) and driver `tests/phase2.rs`
(parameter-invariant traps at callee entry, :498–580). Only
`foreign_calls.rs` is `62c56ff`-only. Rows below therefore mark
**narrow** residuals, not whole hand-MIR absence.

- **03a** Exact type → equal-size unrelated type, bad offset/alignment,
  overflowing size, tag, duplicated field, forged `Copy`.
  - Both pins: **preserved in hand MIR** — verifier recomputes layout
    and `copyable` and compares (`E9000`, no `VerifiedMir`); covered by
    `enums.rs` valid metadata :171, empty/duplicate variants :238,
    layout mismatches :262, cycles :337, oversized metadata :918 and
    `verify.rs` operand/constant checks :279/:350. Forged `Copy` dies
    by the same recomputation (`mir_copyable` vs stored bit).
  - **Missing at both (narrow)**: nominal-key check in MIR.
    `MirStruct`/`MirEnum` are keyed by merged `SymbolId`; same-layout
    foreign nominal substitution is indistinguishable in hand MIR.
    Design: trusted declaration facts carry the F02 key (F03 step 2)
    and the verifier rejects key mismatch even with equal layout;
    until then the substitution must already fail at the projection
    (02b). `62c56ff` only: same-shape unrelated `Result` enum with a
    granted span passes `is_foreign_result` — required adversarial
    case, currently untested.
- **03b** Granted read → missing grant, wrong arity/mode/output,
  missing marker, overlapping mutable access.
  - `62c56ff`: **preserved** — `verify_foreign_call` (grant/arity/
    operand/completeness/destination), all-`Read` `expected_borrows`
    arm, structural marker check in all blocks, ownership `Read`
    modes; `foreign_calls.rs` covers default/env-only rejection,
    bad arity/type/destination, later-operand and marker checks.
  - `1918f5d`: **missing** (foreign target inexpressible —
    §2.3 differences). Env-grant half (03b shape for `CallTarget::Env`)
    preserved at both pins via `validate_env_grants`.
  - Overlapping access in hand MIR: **preserved for user/env calls**
    (`exclusive_borrows.rs` same-call conflicts incl. projected,
    container and index views; `verify.rs` conflicting duplicate
    args, mut-through-read-parameter, destination-aliasing-mut,
    borrowed/const mut args :2412–2701). **Missing (narrow)**:
    `check_exclusive_aliases` ignores `Foreign` (§2.4) — the explicit
    `BorrowMut`-overlapping foreign control must be added and is
    expected to fail via the structural marker check only.
  - Move during a live loan: **largely preserved** — owner move/`take`
    expires dependent views stickily (`borrow_lifetimes.rs`
    `owner_move_expires_views...` :711, `take_consumption_expires...
    :771`), an interposed move/drop/mutation inside the marker window
    breaks the consecutive run (structural `E9000`), and use of the
    expired view rejects at the reachable use. Source codes are
    **`E2021`** (live conflict) / **`E2001`** (use-after-take), exact
    fixtures `tests/borrows.rs` :477–539 (§2.4) — not blanket `E2001`.
    **Preserved at both pins:** `escape_borrows.rs` :899–945 rejects
    dropping either the derived view or its moved destination with
    `DROP_ESCAPE` (`cannot drop derived`). This checks provenance,
    distinct from interrupting a consecutive marker run.
- **03c** Both-branches-init → one path skips init; guarded drop →
  unconditional drop; moved payload → second move.
  - Both pins: **preserved in hand MIR** — uninitialized locals and
    all-path initialization (`verify.rs` :735), loops requiring init
    on every path (:798), consumed-on-one-branch rejected at the join
    (:1141), move/drop consuming their source (:1007), move/drop of
    borrowed/parameter locals (:1226), flag-guarded drops verify and
    forged/repeated ones reject (:1278/:1424); enum branch joins
    requiring agreement and stale refinement after a join
    (`enums.rs` :790/:1265). Source cleanup edges identical
    (`cleanup_edges.rs`). Second move of a consumed payload dies by
    the consumed flow state.
  - **Missing (narrow)**: unconditional drop of an **inactive-variant
    payload** in hand MIR is an untested drop (03e) — guarded→
    unconditional is only pinned for flag-guarded scalar/handle drops,
    not for enum payloads selected by tag.
- **03d** Loop reinit → back-edge stale owner; inactive payload read;
  malformed dead block; illegal nested resource.
  - Both pins: **preserved on reachable paths** — loop initialization
    (`verify.rs` :798), reachable-loop exclusive conflict
    (`exclusive_borrows.rs` :735), stale back-edge view expires and
    rejects at next-iteration use (`borrow_lifetimes.rs` :1970),
    view expiry at joins (:1777); source cleanup edges
    (`return/error from inside a loop`, `inner_loop_break_*`).
    **Reachable inactive-variant instructions are already rejected**:
    the verifier requires the known active variant for
    `EnumUnpack`/`EnumFieldStore` (`verify.rs` active-variant checks;
    `enums.rs` `enum_field_store_variant_mismatch_is_rejected` :624,
    `invalid_enum_instructions_are_rejected` :388).
  - **Dead blocks — distinguish structural from flow.** Structural
    checks (types, operands, markers, layout, nominal references) run
    in every block, dead included (`verify.rs`
    `unreachable_blocks_are_allowed_but_still_type_checked` :968;
    malformed locals/blocks reject without panicking,
    `borrow_lifetimes.rs` :2266). Flow checks do **not** run there by
    adopted semantics: init, expiry and same-call alias conflicts in
    unreachable blocks are intentionally unchecked
    (`exclusive_borrows.rs` :775; `borrow_lifetimes.rs` :2236) — this
    split is preserved design, not a gap. Two narrow unknowns for the
    03d fixture to freeze explicitly: inactive-variant
    `EnumUnpack`/`EnumFieldStore` in a dead block (active-variant
    refinement is flow-derived, so dead-block outcome must be pinned,
    not assumed rejected) and illegal nested resource in dead code
    beyond structural type checks.
- **03e** `match`, `?`, discard, early return → every owner destroyed
  exactly once; post-transform invalidation caught.
  - Both pins: **preserved** — mandatory-Result ownership pass runs
    before verification on every driver path; guarded-clause dispatch
    never extracts the payload (§2.4); `result_contracts.rs` and
    `cleanup_edges.rs` identical. Hand-MIR exactly-once mechanics are
    pinned for flag-guarded drops (forged/repeated reject,
    `verify.rs` :1424), handle stores consuming their value (:1654)
    and move/drop consumption (:1007).
  - **Missing (narrow)**: exactly-once *counting* for inactive-variant
    payload drops (03c). Cross-module generic
    guarded clauses additionally carry the `pending.contracts`
    selector gap (§2.4, 05d). An explicit re-verify-after-transform
    rule needs a named owner if any post-lowering pass is added later;
    today the pipeline order (monomorphize → lower → ownership →
    verify → codegen-from-`VerifiedMir` only) is the guarantee.

### F05 — contracts across boundaries

- **05a** `ensures result == buffer_len(b)`; empty and `00 ff` pass,
  wrong return traps at the defining clause through two modules; both
  backends agree.
  - Both pins: clause relocation/spans **preserved** (see §2.4;
    `contracts.rs` identical; parameter-invariant traps cite the
    defining clause at `tests/phase2.rs` :498–580 at both pins).
    `buffer_len` admission **missing at
    both**: `check_predicate`/`collect_contract_calls` reject every
    call in predicates, builtins included (existing wording), so the
    positive case is rejected today. F05 steps 1–2 (admit resolved
    `buffer_len`/`string_len` identities only) need an approved
    `CONTRACTS.md` change first.
- **05b** Append to mutable buffer: entry 2, final 3, capture 2;
  return-expr evaluated once; `old(owner)` rejected.
  - Both: `old()` scalar captures **preserved** for bool/numeric
    (`is_old_capture_scalar`, entry-captured locals in `yom-mir`
    lowering; `old(owner)` rejected). `old(buffer_len(b))` **missing
    at both** with 05a (call inside `old` fails purity today).
    Design: admit by resolved builtin identity, capture the `int`
    snapshot at entry, never the owner; counter asserts one evaluation.
- **05c** Shadowed observation name, foreign call, allocation,
  mutation, resource construction, unguarded payload — rejected;
  missing MIR guard/capture rejected even if source checker bypassed.
  - Both: source rejections **preserved** (purity traversal is by
    resolved symbol: a shadowing user `buffer_len` is a `Function`,
    not the builtin; `62c56ff` native-in-clause test:
    `contract_purity_rejects_native_call_without_execution`).
  - **Missing at both**: verifier-side clause purity. MIR has no
    clause-region marking, so hand MIR with a call inside a clause
    block is not distinguished. Gate: mark clause blocks (or trap-kind
    regions) in lowering and whitelist only
    `BufferLen`/`StringLen` targets there in the verifier.
- **05d** Generic `Ok`/`Err` forwarding; matching clauses run, inactive
  never inspect bytes; repeat with trait inheritance (P4.19–20).
  - Both: **preserved for single-module compiler `Result`** — guarded
    selectors, `EnumDispatch` bypass, source-order execution after
    cleanup (`result_contracts.rs`; generic forwarding / callee-span
    tests in `contracts.rs`, identical at both pins). Alpha adds
    user-`Result` nominal templates (`generics.rs` 1918-only tests).
  - **Cross-module generic guarded clauses: missing at `62c56ff`** —
    `pending.contracts` selector not relocated (§2.4), so an imported
    generic helper's guarded `Ok`/`Err` clauses carry a stale
    exporter-local `Result` symbol across `merge_hir_modules`. At
    `1918f5d` the merged branch masks this for project–project graphs
    but **bundled generic templates keep the risk** (same pending
    remap). Required fixture (both outcomes, in one
    separately-checked-module generic forwarder): Ok-path clause runs
    once, Err guarded clause bypassed with predicate-evaluation count
    0 and payload drop count 1; Err-path symmetric; trap span stays
    in the defining module. This fixture fails at `62c56ff` today.
  - `62c56ff`: forwarding a *user* `Result[Size,Error]` across modules
    **missing** (02a). `1918f5d`: preserved inside merged project
    graphs, incl. traits (`project_traits.rs`); the P4.19–20
    inheritance repeat is still owed before claiming trait coverage.

## 6. Adversarial cases the task names, and where each dies

| Case | At `62c56ff` | At `1918f5d` | Integrated design |
|---|---|---|---|
| Same-layout foreign nominal substitution | Type layer: `Struct → None` canonical ⇒ `E2024` (source diag, no emission). MIR layer: passes `is_foreign_result` if shape matches | Checker: distinct merged symbols ⇒ type error. MIR layer: no nominal key | Reject at projection by declaration key (02b/03a); add key to trusted MIR facts in F03 |
| Forged `Copy` (stored bit set on owner type) | Verifier recomputes `copyable` ⇒ `E9000` | Same | Preserved; pair it with move-after-copy in 03a hand MIR |
| Move during live loan | Source conflict `E2021`; use-after-take `E2001` (`tests/borrows.rs` :477–539). Hand MIR: owner move expires views; window interposition breaks marker run | Same | Preserved mechanisms (§2.4); add narrow controls: drop-of-view, foreign `BorrowMut`-overlap (alias check ignores `Foreign`) |
| Cross-module generic guarded clause | **Missing**: `pending.contracts` selector stale across merge (§2.4) | Project graph masked by merged branch; bundled templates at risk | Relocate `selector.enum_symbol` in pending loop; 05d both-outcome fixture with inactive counters |
| Foreign call, forged/ungranted span | `E9000` (empty grants by default) | Inexpressible (variant absent) | Preserve §2.3; default-empty fail-closed in both branches |
| Inactive outcome clause evaluated / payload double-destroyed | `EnumDispatch` guard; payload never extracted | Same | Preserved; 05d counters: predicate evaluations = 1 on matching edge, 0 on bypass, drops = 1 |

## 7. Future integration gates (in order)

1. **G1 identity**: unified `PreparedModule`/`public_exports` (§1) on an
   integrated candidate; F02 declaration keys reserved in merged
   resolution replacing path-string identity (§2.1); 02b/02e pass with
   both-origin diagnostics.
2. **G2 grants**: preserve foreign variant + arms (§2.3); one
   `verify_module_with_grants` tail for both dispatcher branches;
   `foreign_calls.rs` + env-grant suites green on the candidate;
   default verification rejects forged spans; explicit
   `BorrowMut`-overlapping foreign control rejects via the structural
   marker check (alias check documented as not covering `Foreign`).
   Also in G2: relocate `pending.contracts` selectors (§2.4) with the
   05d cross-module generic guarded fixture (both outcomes).
3. **G3 shapes/clauses**: step-A branch-2 preservation fixtures first
   (§2.2 freeze: `62c56ff` concrete-`Result` shapes pass
   non-generic/functions-only; `Option[buffer]`, `Result[void,int]`,
   user-type shapes fail `E2024`), then 02a/02c/02d positives through
   the merged branch (step B is the general projection), 05a/05b
   after the F05 purity ADR; 05c verifier clause marking;
   uncalled-public-signature validation (02d).
4. **G4 adversarial MIR (narrow residuals only — extend, don't
   duplicate, the suites mapped in §5)**: nominal-key substitution
   (03a), foreign-overlap control (03b), inactive-variant
   payload drop accounting (03c/03e), dead-block
   inactive-variant outcome frozen explicitly (03d: structural
   rejection vs flow non-checking distinguished).
5. **G5 dual-host**: integrated candidate (Alpha merge simulation
   first, then a real temporary candidate) through rbuild + Windows/
   Linux Actions with drop/effect counters (F01 runner); independent
   review of the complete diff. A clean merge alone is not evidence.

## 8. Unresolved semantics for the Lead

- `pub` field freeze (F02 step 3) and uncalled-export validation
  placement (02d) — proposed, not approved; do not encode by default.
- Nominal declaration key inside MIR trusted facts (03a): key form is
  F02's to freeze; verifier comparison must not depend on layout.
- Clause-region marking for verifier purity (05c) and the
  `buffer_len`/`string_len` admission ADR (05a/05b): `docs/CONTRACTS.md`
  changes require an approved ADR per the F05 envelope.
- `merge_project` entry-asymmetry (bare entry function names) and
  string-key replacement (§2.1): confirm key interning subsumes both
  before G1, or record the asymmetry as accepted with a fixture.
- Dead-block inactive-variant instructions (03d): freeze whether the
  structural-only outcome is accepted semantics or must reject —
  pin it with a fixture either way; do not assume reachable-path
  rejection extends into dead blocks.
