# Alpha 5 trait directive review (F-A5-GEN)

Review of the owner's "Alpha 5 Trait Design Review and Implementation
Directive" against the repository as of 2026-12-29. Design only: no compiler
behavior is changed. The companion draft ADR is
[docs/ADR-032.md](../../docs/ADR-032.md); the original deliberation is
[alpha5-traits.md](alpha5-traits.md).

## 1. Verdict

The directive is sound and matches Yom's direction: it keeps the six owner
decisions, insists on explicit implementations, static monomorphization and
runtime-enforced contracts, separates documented protocol laws from compiler
proof, and asks for evidence before claiming anything.

I would adopt it almost entirely, with three cautions:

1. **Scope is very large.** Generics + traits + contracts + invariants + seven
   protocols + collections + iteration in one milestone should be delivered as
   the directive's Stages 1–7, keeping a working compiler after each stage.
   The owner's follow-up decisions (U-5 scoped borrow references, U-6 generic
   enums/impls, U-7 cross-package transport) expand Alpha 5 further; each
   needs its own bounded implementation step.
2. **Two directive details change earlier proposals or existing documented
   behavior:** supertrait spelling (`extends` vs the earlier `:` proposal),
   and extending `Display` through `to_string` (currently documented as `int`
   only). Both are now decided by the owner (U-1, U-8).
3. **`Iterator[T]` cannot express borrowed iteration under the current type
   system.** Yom has no reference type or lifetime parameters, and the memory
   model forbids storing borrowed values in aggregates. The owner approved
   adding scoped borrow references (U-5); the F-A5-ITER ADR must define them
   before Stage 6 implementation.

## 2. Repository evidence reviewed

- Five principles and readability: `docs/CORE.md` lines 10–40.
- Existing type-system commitments (monomorphized generic functions, explicit
  trait bounds, local-trait-or-local-type coherence, no specialization,
  compiler-checked `Copy`/`Clone`/`Transfer`/`ShareSafe`, no implicit boxing or
  dynamic dispatch): `docs/TYPE_SYSTEM.md` line 19.
- Trait contracts (inherited clauses, no strengthened preconditions or weakened
  postconditions, generic predicates for every permitted type): `docs/CONTRACTS.md`
  line 72 and the P4 table at line 285.
- Invariant boundaries: `docs/ADR-028.md` and `docs/CONTRACTS.md` lines 58–66.
  Concrete code: `crates/yom-mir/src/lower.rs` `lower_function` lines 127–299;
  regression `crates/yom-driver/tests/phase2.rs:508`
  `function_parameter_invariants_trap_at_callee_entry`.
- Compiler pipeline and crate layers: `docs/ARCHITECTURE.md` lines 12–45;
  actual order in `crates/yom-driver/src/pipeline.rs` lines 758–901
  (`check_module_with_external_canonical` → `lower_hir` → `merge_hir_modules`
  → `lower_mir` → `validate_ownership` → `validate_result_handling` →
  `verify_module` → codegen).
- Current type representation has no type variables or trait bounds:
  `crates/yom-types/src/primitive.rs:254` (`Type`), `crates/yom-ast/src/lib.rs:32`
  (`TypeExpr`, with only `Option`/`Result` accepted today), `crates/yom-ast/src/lib.rs:198`
  (`ReceiverMode`: `self` or `mut self` only).
- Current lexer keywords: `crates/yom-lexer/src/token.rs:9` (`trait`, `impl`,
  `extends`, `Self` are not keywords yet; `resource` is contextual).
- Current HIR: `crates/yom-hir/src/lib.rs:193` (`HirFunction`, methods are
  flattened functions with `owner_struct`), `HirContractClause` at line 173.
- MIR borrows are temporary call borrows (`crates/yom-mir/src/ir.rs:68`,
  `Borrow`/`BorrowMut`/`EndBorrow` at lines 281–307), not storable references.
- Cross-module transport is limited to primitives, compiler OS enums, sealed
  owners, `JsonError` and reviewed `Option`/`Result` forms: `docs/TOOLCHAIN.md`
  lines 67–78 and `CanonicalType` at `crates/yom-types/src/check.rs:234`.
- Existing test fixture named `Ordered`: `crates/yom-driver/tests/phase2.rs:2175`.
- Existing float behavior: IEEE `==`/ordering in `crates/yom-mir/src/interpret.rs:5409–5422`
  and `crates/yom-codegen/src/emit.rs:1309`; division by zero traps
  (`emit.rs:1245–1265`, `interpret.rs:5333–5360`), while overflow yields `inf`
  (`docs/ADR-004.md` lines 145–152), so `NaN` is reachable.

## 3. Confirmed design decisions

These are already approved by the owner (D-TR-1 to D-TR-6) and are preserved
unchanged:

| ID | Decision |
|---|---|
| D-TR-1 | Explicit `impl Trait for Type:` blocks. |
| D-TR-2 | Static dispatch through monomorphization only in Alpha 5; no trait objects. |
| D-TR-3 | Default trait method bodies deferred. |
| D-TR-4 | Supertraits supported. |
| D-TR-5 | `Copy`, `Clone`, `Equatable`, `Hashable`, `Ordered`, `Iterator[T]`, `Display` all in Alpha 5 scope. |
| D-TR-6 | Generic traits supported with the same `[T]` syntax. |

## 4. Proposed refinements (from the directive)

These are refinements the directive asks for; they do not reverse D-TR-1..6.

### 4.1 Supertraits use `extends`

```yom
trait Hashable extends Equatable:
    fn hash(self) -> int

trait Serializable extends Display + Equatable:
    fn serialize(self) -> string
```

This replaces the earlier `trait Hashable: Equatable:` draft spelling. It reads
naturally in English, avoids two colons in one declaration head, and matches
the existing `Name:` block style once the keyword has been consumed.

Required semantics (all adopted):

- Supertraits are capability requirements, not object-oriented inheritance.
- Implementing a trait requires explicit implementations of all supertraits,
  transitively.
- Duplicate inherited requirements are normalized.
- Cycles are rejected.
- Conflicting inherited method signatures are rejected at the child trait.
- Generic code with `[T: Hashable]` can call `a.equals(b)` from `Equatable`.

### 4.2 Deterministic method resolution

The earlier draft said inherent methods win (Rust behavior). The directive's
stricter rule is better for Yom's "no silent surprise" style:

- Reject an `impl` when the type already declares an inherent method with the
  same name as a trait method (regardless of whether the trait is imported at
  a later call site). Example: `struct Account { fn score(self) -> int }` plus
  `impl Scored for Account` is an error at the `impl`, not a silent choice.
- Reject a call when two visible applicable traits provide the same method
  name for a concrete receiver.
- In generic code, resolve only against declared bounds and their transitive
  supertraits; two matching bound methods are an ambiguity error.
- Never use declaration or import order. Freeze the resolved identity in HIR
  and MIR; monomorphization must not re-resolve by name.
- Explicit qualification `Scored.score(account)` is deferred; do not implement
  without owner approval.

### 4.3 Trait contract enforcement

The directive's architecture is accepted:
trait declaration → implementation → effective contract construction → typed
HIR → MIR contract checks → ownership verification → `VerifiedMir` →
interpreter/native.

- Effective contract of `impl Trait for Type`: trait's `requires` (substituted)
  + trait's `ensures` (substituted) + implementation's additional `ensures`.
- An implementation cannot add or strengthen `requires`; it cannot remove or
  weaken inherited `ensures`. Repeating an inherited clause identically is
  accepted and deduplicated.
- Enforcement lives on the concrete implementation's ordinary MIR entry/exit
  path, so both `exam.score()` and `item.score()` in `[T: Scored]` pass the
  same checks exactly once per invocation.
- `Self` and trait type arguments are substituted before MIR lowering.
  Inherited clauses retain their original trait source span and source file;
  the runtime function name is the concrete `Type.method` name.
- Existing `old(...)`, `result`, purity (`E2013`/`E2020`/`E2019`), and
  debug/release enforcement are reused unchanged.

### 4.4 Invariant integration

The answers required by the directive:

- **Direct trait method invocation:** lowered as a method with
  `owner_struct = Some(ConcreteType)`, so receiver invariants check at entry
  before `requires` and at normal exit after `ensures` (existing
  `lower_function` behavior).
- **Generic trait method invocation:** identical after monomorphization. No
  check is added or removed because the call is generic.
- **Calls between trait methods (or trait and inherent):** an ordinary method
  call on `self`; the callee's entry check applies. A temporarily invalid
  receiver traps at the callee boundary (existing ADR-028 behavior).
- **Passing a temporarily invalid `self` to a standalone
  function/helper:** the callee's parameter entry check applies (ADR-028). This
  is existing tested behavior (`function_parameter_invariants_trap_at_callee_entry`).
- **Mutable receivers, temporarily invalid state:** allowed only under the
  method's exclusive receiver borrow, restored before normal exit.
- **Returning or exposing an invalid object:** method exit checks the return
  value after `ensures`, and external mutation of protected fields remains
  `E2018`.
- **Early returns and `?`:** every normal exit uses the shared exit path:
  cleanup, `ensures`, receiver invariants, non-receiver `mut` params, return
  value, `take` drops.
- **No semantic change required:** if monomorphization precedes MIR lowering,
  all of the above falls out of ADR-028 without changing it. If a step needs a
  semantic change, stop and propose a separate ADR as the directive requires.

### 4.5 Protocol laws and enforcement levels

Adopted from the directive:

- `Equatable`: reflexive, symmetric, transitive, stable.
- `Hashable` extends `Equatable`: equal values hash equally; unequal values may
  collide; key state stable while used as key; collisions do not corrupt
  collections. Hash stability is process-local, not promised across processes.
- `Ordered` extends `Equatable`: irreflexive, asymmetric, transitive, total,
  consistent with equality.
- `Iterator[T]`: ownership/exhaustion/invalidation defined by F-A5-ITER.
- `Display`: must not consume the receiver; returns an owned string; explicit
  integration with `print`/`to_string`; no implicit conversion.
- `Copy`/`Clone`: compiler-derived only; manual `impl Copy`/`impl Clone` is
  rejected; resources and `Child` keep their existing non-cloneable rules.
- Enforcement honesty: compiler-enforced signatures/ownership; runtime-enforced
  written contracts; documented behavioral laws checked by tests. The
  compiler does not prove the laws.

### 4.6 Coherence and visibility

- Locality is measured per package. Today each project package has one entry
  source (`yom.toml` `[package] entry`), so module and package locality
  coincide.
- Impls are available program-wide once their package is loaded (bound
  satisfaction). Importing a trait only controls method lookup for concrete
  receivers.
- Implementation identity and duplicate detection key:
  `(trait identity, trait type arguments, implementing type)`. Duplicate
  implementations anywhere in the program are errors.
- Cross-package limitation and owner decision: user-defined types and traits do
  not cross project module boundaries today (TOOLCHAIN.md lines 67–78,
  `CanonicalType`). The owner approved extending module transport now (U-7) so
  user structs, enums, traits, impls and generic signatures with bounds can
  cross packages; coherence and duplicate detection then run whole-program in
  deterministic dependency-first load order.

### 4.7 Generic architecture

- Type parameters on functions, structs, enums and traits; inference from
  arguments and expected types; explicit type application allowed.
- Generic impls over named nominal types or primitives (owner decision U-6);
  bare blanket impls remain rejected; structural overlap rejection.
- Type-check generic bodies once against bounds.
- Monomorphize after module merge and before MIR lowering; each concrete
  instance goes through normal MIR lowering, ownership validation, verifier,
  interpreter and codegen.
- Deterministic expansion limit for recursive generic instantiation, with a
  clear diagnostic (mirrors `MAX_DEFAULT_EXPANSION_PATH`/`MAX_DEFAULT_EXPANSION_NODES`
  at `crates/yom-types/src/check.rs:1337`).
- Share identical instances by canonical `(symbol, type arguments)`.
- No codegen path bypasses `VerifiedMir`.

## 5. Conflicts and gaps found

| ID | Finding | Evidence | Resolution proposed |
|---|---|---|---|
| C-1 | Supertrait syntax `extends` differs from the earlier deliberation's `trait A: B:` spelling. Nothing is implemented or accepted yet. | [alpha5-traits.md](alpha5-traits.md) §4 | **Decided (U-1):** adopt `extends` with `+`. |
| C-2 | Earlier deliberation allowed inherent methods to win; the directive requires rejecting collisions. | [alpha5-traits.md](alpha5-traits.md) §6 | **Decided (U-2):** reject collisions and ambiguous calls. |
| C-3 | Reserving the protocol name `Ordered` conflicts with an existing test fixture declaring `struct Ordered:`. | `crates/yom-driver/tests/phase2.rs:2175` | **Decided (U-9):** reserve all names; rename that test fixture. |
| C-4 | Extending `Display` to `to_string`/`print` changes documented behavior: `to_string(n)` only accepts `int`, and other types including other integer widths are `E2005`. | `docs/LANGUAGE.md` lines 669–672, `docs/TYPE_SYSTEM.md` line 80, `crates/yom-types/src/check.rs:9015,9216` | **Decided (U-8):** `print` and `to_string` accept `Display`; update LANGUAGE/TYPE_SYSTEM/CLI docs and add tests. Preserve P3.25 fallback-builtin shadowing. |
| C-5 | IEEE float equality is not reflexive for `NaN`, and ordering with `NaN` is not a total order. | `docs/ADR-004.md` lines 145–152; `crates/yom-mir/src/interpret.rs:5409–5422`; `crates/yom-codegen/src/emit.rs:1309` | **Decided (U-3):** exclude `float`/`f32`/`f64` from `Equatable`/`Hashable`/`Ordered`; allow `Display` only; leave scalar operators unchanged. |
| C-6 | Borrowed iteration (`for task in tasks:` over a non-Copy collection without consuming or cloning) cannot be represented: no reference type, no user lifetimes, borrowed values cannot be stored in aggregates or returned. | `docs/MEMORY_MODEL.md` line 7; `crates/yom-types/src/primitive.rs:254`; `crates/yom-mir/src/ir.rs:68,281–307`; `crates/yom-ast/src/lib.rs:371` (no `for` yet) | **Decided (U-5):** add scoped borrow references now; F-A5-ITER ADR must specify them before Stage 6. |
| C-7 | Coherence/visibility across dependencies requires user-defined types, traits and impls to cross package boundaries, which current module transport does not support. | `docs/TOOLCHAIN.md` lines 67–78; `crates/yom-types/src/check.rs:234`; `crates/yom-driver/src/modules.rs:2245` | **Decided (U-7):** extend module transport now for user types, traits, impls and generic signatures. |
| C-8 | Protocol method calls on primitives (`a.equals(b)` with `T = int`) are not supported by today's method-call checker: methods exist only on structs/resources. | `crates/yom-types/src/check.rs:8765` method-call rejection; `StructInfo.methods` at `check.rs:971` | Extend call resolution to trait methods on primitive receivers (part of Stage 4); covered in architecture impact. |
| C-9 | Directive Stage 1 lists generic structs but not generic enums; order of generic impls (e.g. `impl[T: Equatable] Equatable for List[T]`) is not stated. | Directive §13; `docs/PHASES.md` P4.01–P4.03 | **Decided (U-6):** include generic enums and generic impls now. |
| C-10 | `Transfer` and `ShareSafe` are named as compiler-checked traits in the type system doc but have no implementation in the compiler yet. | `docs/TYPE_SYSTEM.md` line 19; no matches in `crates/` | Out of Alpha 5 scope; reserve names only. |

## 6. Owner decisions on the open questions (2026-12-29)

| ID | Question | Owner decision |
|---|---|---|
| **U-1** | Supertrait spelling: `extends` (`trait A extends B + C:`) or the earlier `trait A: B:`? | **`extends` with `+`.** |
| **U-2** | Inherent/trait method name collision: reject at `impl` or let inherent methods win silently? | **Reject collisions at `impl` and reject ambiguous calls.** No explicit qualification syntax yet. |
| **U-3** | Floating-point protocol conformance for `float`/`f32`/`f64`? | **Excluded from `Equatable`, `Hashable`, `Ordered`; `Display` yes; scalar operators unchanged.** |
| **U-4** | Primitive table for all integer widths, `bool` and `string`? | **All integer widths follow `int`; `string` all four (byte-order); `bool` Equatable/Hashable/Display only; floats Display only.** |
| **U-5** | How do `for` and `Iterator[T]` handle non-Copy collections without consuming or cloning them? | **Add scoped borrow references now.** The F-A5-ITER ADR must specify them (lexical lifetime, no escape, no storage in aggregates, invalid mutation rejected) before Stage 6 implementation. |
| **U-6** | Are generic enums and generic `impl` blocks in Alpha 5? | **Include both now.** Generic impls over named nominal types or primitives only; structural overlap rejection (`impl[T] Equatable for Box[T]` overlaps `impl Equatable for Box[int]`). |
| **U-7** | Package locality and cross-package trait/type availability? | **Extend module transport now** to carry user-defined structs, enums, traits, impls and generic signatures with bounds. |
| **U-8** | `Display` integration: exactly which builtins change? | **`print(x)` and `to_string(x)` accept any `T: Display`**; no implicit conversion; preserve P3.25 shadowing rules. |
| **U-9** | Keyword/name reservation policy? | **Reserve all**: `trait`, `impl`, `extends`, `Self` and the nine compiler-known protocol names; rename the test fixture `struct Ordered`. |

## 7. Architecture impact assessment

Confirmed architecture stage: **monomorphization after HIR module merge and
before MIR lowering** (between `merge_hir_modules` at
`crates/yom-driver/src/pipeline.rs:847` and `lower_mir` at line 854). This is the
smallest place where all modules, traits and implementations are known and
every downstream consumer (`yom-ownership`, verifier, interpreter, codegen,
runtime) receives concrete MIR only.

| Crate | Impact | Concrete changes |
|---|---|---|
| `yom-lexer` | Low | Add `trait`, `impl`, `extends` keywords (`token.rs:9`); later `for`. |
| `yom-ast` | Medium | New declaration nodes for traits and impl blocks; type parameter lists and bounds; `Self` type; trait method signatures with contract clauses (`ast/lib.rs:32`, `:198`). |
| `yom-parser` | Medium | Parse trait/impl headers, `extends TRAIT + TRAIT`, generic parameter lists, `Self`, trait method signatures; error recovery. |
| `yom-resolve` | Medium | Symbols for traits, trait methods, type parameters; separate type/value namespaces; impl registry. |
| `yom-types` | **High** | Extend `Type` (`primitive.rs:254`) for type parameters/instantiated types and (later) scoped references; extend `TypeExpr.type_args` handling (`ast/lib.rs:32`) to all generic declarations; trait table and impl table; coherence and overlap checking; generic bound checking; method resolution (generic, concrete, primitive receivers); generic struct/enum layout per instantiation; trait contract validation and effective contract construction; primitive protocol table; `Display` integration in `print`/`to_string` (`check.rs:9015,9216`); extend `CanonicalType` (`check.rs:234`) with user-defined type/trait identities, generic arguments and bounds for cross-package transport (U-7). |
| `yom-hir` | **High** | Add `HirTrait`, `HirImpl`, type parameters on `HirFunction`/`HirStruct`/`HirEnum`/traits; monomorphization pass (or a dedicated pass in `yom-mir` before lowering) covering generic functions, structs, enums, impls and trait dispatch; inherited clauses materialized into `HirContractClause` with original spans; resolved trait method targets preserved in `CallTarget`. |
| `yom-mir` | Medium | Consume only concrete monomorphized HIR; emit effective contract checks and post-substitution invariant checks through existing `lower_function` (`lower.rs:127–299`); extend invariant emission for generic concrete instances; no new MIR type for traits needed. `verify.rs` only sees concrete functions. |
| `yom-ownership` | None for traits; **Medium for U-5** | Validates each concrete instance. Scoped borrow references need a new borrow-region/borrowed-local mechanism in MIR/ownership (beyond the temporary call borrows at `crates/yom-mir/src/ir.rs:281–307`); specified by the F-A5-ITER ADR. |
| `yom-codegen` | None for traits; revisit if scoped references need representation | Consumes `VerifiedMir` only. |
| `yom-runtime` | None | No new runtime ABI is required for static dispatch. |
| `yom-driver` | Medium | Insert monomorphization in `pipeline.rs`; extend `merge_hir_modules` (`modules.rs:2245`) to merge user structs/enums/traits/impls across packages and remap symbols; extend canonical external signature validation (`TOOLCHAIN.md` lines 67–78); formatter token spacing for new keywords (`formatter.rs:33`). |
| `yom-diagnostics` | Low | Add codes `E2028`–`E2032` (`code.rs:148` is the last used `E2027`). |
| `yom-cli`, `yom-tools` | Low | LSP/formatter inherit parser support; docs/help updates. |

## 8. Implementation dependency graph

```text
Stage 1 (P4.01–P4.03): generic foundation
  AST/parser type params + type args
  -> yom-types Type::Param, generic checking, inference,
     generic struct/enum layout
  -> HIR type-param metadata + instantiation records
  -> monomorphization pass (post-merge, pre-MIR)
  -> ownership/verifier/native/interpreter parity fixtures

Stage 2 (P4.04–P4.06): trait foundation
  trait + supertraits (extends) + impl parsing, Self, generic traits/impls
  -> trait/impl tables, coherence + overlap, bounds, method resolution,
     collision checks
  -> monomorphized trait dispatch preserving resolved identities
  -> diagnostics E2028–E2032
        |
        v
Stage 2b (U-7): cross-package transport
  extend CanonicalType + canonical external signatures + HIR merge to carry
  user structs/enums/traits/impls, generic args and bounds
        |
        v
Stage 3 (P4.19–P4.20): contract + invariant integration
  effective contracts, inherited clause validation, additive ensures,
  span preservation, one runtime evaluation, invariant boundary tests
        |
        v
Stage 4: core protocols
  Copy/Clone (existing) + Equatable + Display
  (print/to_string integration, docs update)

        parallel:
        | Stage 5 (P4.14–P4.15): List[T], then Map[T]/Set[T]
        |   (F-A5-COLL ADR; needs Hashable/Ordered)
        v
Stage 6 (P4.16): iteration
  F-A5-ITER ADR (scoped borrow references, per U-5)
    -> compiler-tracked read and exclusive borrows in type system and ownership/MIR
    -> Iterator[T], for-loop lowering, mutation/invalidation limits
        |
        v
Stage 7: Alpha 5 task-manager acceptance application
  (generic collections, trait-based algorithms, iteration, text, contracts,
   reproducible dependencies)

Independent track (can run in parallel after P5.18):
  P5.19 Git dependencies -> P5.20 Lockfile (F-A5-LOCK ADR per ADR-010)
```

## 9. Acceptance-test matrix

All rows run in the interpreter and native executable, debug and release,
on Linux and Windows once implemented. "Diag" means the exact diagnostic code,
span and message are asserted.

| Area | Case | Expected |
|---|---|---|
| Trait resolution | Concrete and generic calls resolve consistently | Same implementation runs; identical output |
| Trait resolution | Inherent/trait method name collision | Diag at `impl`: collision named; no silent choice |
| Trait resolution | Two visible traits provide the same method | Diag at call site: ambiguity; neither chosen |
| Trait resolution | Import order changes neither selection nor diagnostic | Same output/diagnostic in both orders |
| Trait resolution | Monomorphization preserves resolved method identity | Generic call uses the trait impl, never a different concrete method |
| Supertraits | Transitive satisfaction (`C extends B`, `B extends A`) | `[T: C]` can call `A`'s method; implementation requires `A`, `B`, `C` |
| Supertraits | Multiple supertraits (`extends Display + Equatable`) | All methods available; missing one impl rejected |
| Supertraits | Missing supertrait implementation | Diag at `impl`, names the missing supertrait |
| Supertraits | Circular supertraits | Diag at trait declaration; no hang |
| Supertraits | Duplicate inherited requirements | Normalized; one method candidate |
| Supertraits | Conflicting inherited signatures | Diag at child trait declaration |
| Contracts | Direct concrete call enforces inherited `ensures` | Abort with trait clause span |
| Contracts | Generic call enforces inherited `ensures` | Same abort and span |
| Contracts | Additive `ensures` in implementation | Runs after inherited clauses; abort on failure |
| Contracts | Duplicate identical clause | Evaluated once (MIR block-count assertion) |
| Contracts | Renamed parameter and redundant parentheses vs reordered operands | First inherits one check and original span; reordered `requires` rejected, reordered `ensures` additive |
| Inference | Unique, underdetermined and contradictory call constraints | Infer unique type; suggest annotation for ambiguity; diagnose incompatible types separately |
| Coherence | `Pair[T,T]` vs `Pair[int,string]` or `Pair[int,int]` for same trait | First pair of headers disjoint; second overlaps even with different bounds; reverse declaration order and compare diagnostics |
| Diagnostics | Missing `Equatable` on `T` for `x.equals(y)` | Name missing capability; applying suggested bound makes the fixture compile |
| Stage 1 cost | Concrete baseline, generic equivalent, repeated and distinct instances | Record median pass time, instance counts and executable byte deltas per ADR-032; assert repeated instance reuse |
| Contracts | Early return / `?` Err | Postconditions enforced on every normal exit |
| Contracts | Stronger `requires` in impl | Diag; rejected before execution |
| Contracts | Weaker/removed inherited `ensures` | Impossible to remove; any weakening rejected |
| Contracts | `Self` and trait type argument substitution | Checked against concrete type; span preserved |
| Contracts | Invalid expression in trait clause (effects, `?`, `old` misuse) | Existing `E2013`/`E2020`/`E2019` diagnostics |
| Contracts | Trait method returns/accesses invariant-bearing type | Existing ADR-028 checks apply; no double check |
| Invariants | Invalid receiver passed to free function from trait method | Trap at callee entry (existing ADR-028 behavior) |
| Invariants | Direct, generic and cross-trait method calls | Same entry/exit invariant order and traps |
| Invariants | Early return / `?` from trait method | Exit invariants checked; `E2018` external mutation unchanged |
| Protocols | `Equatable` laws | Property tests for reflexivity, symmetry, transitivity |
| Protocols | `Hashable`/`Equatable` consistency and collisions | Equal values hash equal; forced collisions keep Map/Set correct |
| Protocols | `Ordered` laws and equality consistency | Irreflexive, asymmetric, transitive, total; equal values neither less |
| Protocols | Non-Copy collection elements | Moves, cleanup and no implicit clone |
| Protocols | Key mutation while stored | Rejected or safe per collection ownership design |
| Protocols | `Display` does not consume receiver | Receiver usable after `print`/`to_string`; output matches `to_text` |
| Protocols | Float protocol exclusions | `float`/`f32`/`f64` cannot satisfy Equatable/Hashable/Ordered; Display works |
| Protocols | Manual `impl Copy`/`impl Clone` | Diag; rejected |
| Iteration | Empty collection | Zero iterations |
| Iteration | Non-Copy elements | Ownership-safe; no hidden clone |
| Iteration | Nested iteration | Existing aliasing rules enforced |
| Iteration | Early `break`/`return` | Iterator and loop-owned resources released |
| Iteration | Exhaustion | Repeated `next` returns `Option.None` |
| Iteration | Mutation during iteration | Rejected when structurally invalid |
| Iteration | Borrow released after loop | Collection usable after loop per F-A5-ITER |
| Generic safety | Unsupported operation on unconstrained `T` | Diag: add the missing trait bound |
| Generic safety | Generic resource cleanup | Drop exactly once in all exits |
| Generic safety | Recursive generic instantiation | Deterministic expansion-limit diagnostic |
| Generic safety | Generic contract substitution | Concrete checks and spans correct |
| Generic safety | Multiple bounds with overlapping methods | Ambiguity diag; single bound resolves |
| Coherence | Local trait for foreign type, foreign trait for local type | Accepted |
| Coherence | Foreign trait for foreign type | Diag (orphan rule) |
| Coherence | Duplicate impl across dependencies | Diag at both sites; no order dependence |
| Coherence | Impl availability without trait import | Bound satisfied; method call still needs trait in scope |
| Generic enums/impls | Generic enum payloads of `[T]` monomorphize | Correct layout, drop and interpreter/native parity |
| Generic enums/impls | Generic impl `impl[T: Equatable] Equatable for Box[T]:` | Works for concrete `Box[int]`; overlap with `impl Equatable for Box[int]` rejected |
| Generic enums/impls | Bare blanket `impl[T] Equatable for T:` | Rejected |
| Cross-package transport | Dependency exports user struct/enum/trait and impl | Importer uses the type, satisfies bounds and calls methods; coherence is whole-program |
| Cross-package transport | Conflicting impls in two packages | Deterministic duplicate diagnostic regardless of load order |
| Scoped borrows | `for task in tasks:` over non-Copy list | No consume or clone; elements readable through scoped reference |
| Scoped borrows | `for mut task in tasks:` calls `task.complete()` | Changes visible after loop; same call in read mode rejected |
| Consuming iteration | `for task in move tasks:` with `process(move task)` | Collection unavailable afterwards, even if empty; early break drops remaining owners exactly once |
| Scoped borrows | Escape attempts (store ref in field, return it, keep after loop) | Rejected; borrow ends on `break`/`return`/`?`/normal completion |
| Scoped borrows | Structural mutation or replacement while borrowed | Rejected per F-A5-ITER borrow rules |
| Scoped borrows | Nested loops over the same collection | Follows existing aliasing rules; legal read-only nesting works |

## 10. Immediate next step

1. Finalize `docs/ADR-032.md` with the recorded owner answers (U-1 to U-9)
   and obtain owner approval.
2. Draft the F-A5-COLL and F-A5-ITER ADRs from the same decisions; F-A5-ITER
   must define compiler-tracked scoped borrows for the approved loop forms before
   Stage 6.
3. Refine P4.01–P4.06, P4.14–P4.16 and P4.19–P4.20 work orders with the
   exact allowed files, fixtures and validation commands.
4. Begin Stage 1 and keep every stage's compiler green before moving on.
