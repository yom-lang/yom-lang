# F02-01A · Alpha 5 delta onto the reviewed identity design

Desk overlay for [F02-01A](../F02-01A.json) on
[identity](identity.md). Worktree base `770a387`. Alpha pins:
`1918f5d` (identity baseline) → `2d0743d` ("Harden cross-package
checking and bound proof limits") → `859ec98` ("Report visible concrete
and generic trait method ambiguity"). Native pin: `4d6cc12`.
Specifications: [execution](execution.md), [F02](F02.md), [F03](F03.md),
[F05](F05.md), [ADR-032](../../../docs/ADR-032.md),
[ADR-039](../../../docs/ADR-039.md), [CONTRACTS](../../../docs/CONTRACTS.md).

No builds, tests, merges or commits were run for this note. Evidence
vocabulary, used strictly below:

- **Fixture oracle** — assertion text present at the named pin
  (desk-inspected, not re-run here).
- **Desk trace** — code reading at the named pin; a prediction about
  behavior for which no fixture at that pin is asserted.
- **Absent** — no fixture at that pin; absence is never reported as
  observed behavior.

## 0. Observed desk commands

```text
git merge-tree --write-tree --name-only 2d0743d 4d6cc12
  -> tree c59a0d32d0624865ed3e165b47ad67b2d04bcd77, exit 1,
     only crates/yom-driver/src/pipeline.rs named
git merge-tree --write-tree --name-only 859ec98 4d6cc12
  -> tree 55622e4f2c29297393f89b5e46d47b21cd712340, exit 1,
     only crates/yom-driver/src/pipeline.rs named
git diff --stat 1918f5d 2d0743d   -> 11 files, +829/-150
git diff --stat 2d0743d 859ec98   -> 3 files, +98/-70
```

Transition 1 files: `yom-driver/src/{pipeline,program}.rs`,
`yom-driver/tests/{project_traits,traits}.rs`,
`yom-types/src/{lib,check,check/generics,check/generics/implementations,check/traits}.rs`,
`docs/{TOOLCHAIN,TYPE_SYSTEM}.md`.
Transition 2 files: `yom-driver/tests/traits.rs`,
`yom-types/src/check/generics/implementations.rs`, `docs/TYPE_SYSTEM.md`
(line rewrap only; no semantic text change).

Both merge simulations contain exactly one conflict hunk, in
`public_exports` (`pipeline.rs` line 456 in both simulated trees) —
the same hunk identity §1 already located. Files that auto-merge
textually (`code.rs`, driver `lib.rs`, `modules.rs`, `yom-hir/lower.rs`,
`GRAMMAR.md`, `CURRENT.md` per merge-tree output) are **not** thereby
semantically compatible; §6 separates the two. Neither transition
touches `yom-mir`, `yom-hir` lowering of clauses, `modules.rs`
(`remap_hir_module`, loader bodies), or the canonical signature
whitelist function. Those identity assumptions are therefore
unchanged by the delta (§5).

## 1. Transition 1: `1918f5d → 2d0743d`

### 1.1 Merged-graph pipeline (`pipeline.rs`, `analyze_merged_project_graph`)

Three changes, all inside the merged branch:

1. **Bundled modules: validation-only external signatures, then plain
   check.** At `1918f5d` a bundled module in a merged graph was checked
   with `check_module_with_external_canonical` whenever its external
   signatures or materialized enums were non-empty. At `2d0743d`
   (`pipeline.rs:1015`) `build_external_signatures` is still called
   and its error still aborts (internal for bundled unsupported
   shapes; `E2024` UNKNOWN_MODULE for a project exporter), but the
   result is discarded and the bundled module is checked with plain
   `check_module`. External-canonical materialization now happens
   only for the merged module itself
   (`check_module_with_external_canonical` on `merged.module`).
   Fixture oracle: `merged_project_graphs_keep_bundled_std_modules_working`
   (new at `2d0743d`) — dependency and entry both `import std.math`,
   `arithmetic.add` calls `math.min`, native run prints `100\n3\n`.
   Desk risk, not a fixture: `std.math` exercises no canonical enum
   or sealed owner imported from another bundled module, so this
   fixture does not prove the plain check for bundled leaves such as
   `std.process`/`std.env` in a merged graph (§7, G3/G5).
2. **Merge diagnostics fail closed before checking.** `merge_project`
   now returns `diagnostics` (§1.2); the pipeline returns them
   immediately with `verified: None`, `internal: false`, before
   building external signatures or checking the merged module.
3. **Dependency tests are checked, then truncated.**
   `merged.module.tests.truncate(merged.entry_test_count)`
   (`pipeline.rs:1157`), after external-target computation and
   before `lower_hir`. §1.2 gives the counting invariant.

The separate-check branch and `canonical_external_signature` are
untouched: at all three Alpha pins the whitelist lacks native's
`is_concrete_result` (`Result[int|string|buffer,int]` in both
positions, ADR-039). The §2.2 step-A freeze in [identity](identity.md)
therefore stands unchanged (§4, §5).

### 1.2 `program.rs`: reserved names, private exposure, test merging

`merge_project` (`program.rs:52`) gains a pre-check pass over every
**non-entry** input, before bases/canonicalization, appending to
`MergedProject.diagnostics`:

- **Reserved declaration names.** Every struct/enum in a dependency
  whose name satisfies new `yom_types::is_reserved_type_name`
  (`check.rs:976`: `Self`, `InputError`, `JsonError`, OS enums,
  sealed types, protocol trait names, primitives) is `E2023`
  (BUILTIN_TYPE_REDEFINED) at the name span; every trait so named is
  `E2028` (INVALID_TRAIT). Entry-module declarations are exempt here
  (the entry is separately resolved and checked by the checker
  passes that already know these names). This compensates for
  dependency modules not being type-checked before the merge.
- **Public exposure of private types** (`check_public_exposure`,
  `program.rs:275`). Per dependency module: declared minus `pub`
  struct/enum/trait bare names form the private set. Every `pub`
  function (bound lists, parameter types, return type), every `pub`
  struct (bounds, field types, `pub` methods), every `pub` enum
  (bounds, variant payloads) and every `pub` trait (bounds,
  supertraits, method parameter/return types) is walked; an
  **unqualified** type reference (`qualifier.is_none()`), not shadowed
  by an in-scope type parameter, whose bare name is in the private
  set recurses through arrays and type arguments and emits `E2024`
  (UNKNOWN_MODULE) `"public declaration exposes private type \`X\`"`
  at the type span. The check is name-based (strings, per declaring
  module, before canonical renaming), not symbol/key-based — see
  §7. Qualified references are not handled here; they fail through
  export resolution (`no public export`, §3).
- **Tests.** `merged_module.tests` now extends tests from **all**
  inputs (was entry-only), and `Canonicalizer` rewrites test bodies
  for all inputs (was entry-only). `entry_test_count` is the entry
  input's test count; because the pipeline builds `inputs` with the
  entry first (`analyze_merged_project_graph`, `pipeline.rs:981` ff.),
  truncating to `entry_test_count` after checking keeps exactly the
  entry tests for HIR/MIR. Dependency test bodies are thus
  type-checked by the merged checker (a bad dependency test fails the
  whole check, §3) but never lowered or run by the entry.

Identity key form is **not** changed: bases are still cumulative
symbol counts, canonical names are still dotted strings from
`path.join(".")`, entry functions still keep bare names. F02
declaration keys (§2.1 of identity) remain missing at `2d0743d`.

### 1.3 `check.rs`: reserved-name predicate, overlap headers, predicate provenance

- `is_reserved_type_name` (above), re-exported from `yom-types/lib.rs`.
- `generic_overlap_headers` field added beside `generic_impls`
  (§1.5).
- **Predicate-helper provenance.** `is_checked_predicate_helper_call`
  (`check.rs:3893`) now additionally requires the resolved
  declaration's span file to equal the callee call-site file:
  `entry.span.file() == callee.span.file()`. Eligibility is still by
  resolved symbol in `predicate_helpers` (never by spelling; a
  shadowing user `buffer_len` remains an ordinary `Function`), but
  in a merged program an *imported project* function — same checker,
  different defining file — is no longer a checked predicate helper.
  Fixture oracle (§3): imported helper in `requires` is exactly
  `[E2013]`. This does not admit `buffer_len`/`string_len`; 05a/05b
  remain missing (§5).

### 1.4 `generics.rs` + `traits.rs`: three-valued proof propagation

Two different limits share `MAX_EXPANSION_DEPTH = 64`
(`generics.rs:12`) and code `E2032` (INVALID_GENERIC); they must not
be conflated (this distinction was the `8aae500` interface-review
correction):

- **(A) Implementation-proof depth** (`ImplProof.depth`,
  `implementations.rs`). `prove_impl` increments depth per nested
  generic-impl application; `applies` (`implementations.rs:540`)
  emits `E2032` `"generic implementation proof exceeds 64 levels"`
  when `depth > 64` *after* target/argument binding succeeds (a probe
  that fails to bind a concrete leaf is `Missing`, not an expansion)
  and returns `Limit`. `ImplProof.proven` is a cache cleared when
  depth returns to 0.
- **(B) Monomorphization expansion depth** (`request_instance`,
  `generics.rs:2693`). The instance worklist carries `depth`,
  incremented per nested template/method call; at `depth == 64` expansion emits
  `E2032` `"generic expansion depth exceeds 64; shorten the generic
  call chain"` and returns. The separate `MAX_GENERIC_INSTANCES = 4096`
  count limit emits `E2032` `"generic instance limit exceeded; reduce
  distinct type arguments"`. These limits bound *instance expansion of
  checked bodies*, not bound proof.

At `1918f5d` both(A)-failure and genuine absence collapsed to
`None`/`false`: `applies` emitted `E2032` and returned `None`, and
callers variously treated that as missing bound (`E2030`), fell
through to declaration-level trait symbols, or used a
diagnostics-count heuristic (`before = diagnostics.len()` in old
`attach_impl_method`). At `2d0743d` the result is three-valued —
`Proof::{Proven,Missing,Limit}`, `Apply::{Matched,Missing,Limit}`,
`MatchImpl::{Matched,Missing,Limit}`,
`MethodInstance::{Found,Missing,Limit}` (`implementations.rs:120`
ff.) — and `Limit` propagates without inventing a missing-bound
diagnostic at each site:

| Site (`2d0743d`) | On `Limit` |
|---|---|
| `bound_is_proven` (`generics.rs:2255`) | returns `Proof::Limit` (was `false`) |
| `check_bound_patterns` (`generics.rs:2326`) | returns immediately; no `E2030` for remaining bounds |
| `check_bounds_for` wrapper (`traits.rs:625` ff., `693`) | returns `false` immediately; no `E2030`. `check_type_parameter_bounds` (`traits.rs:613`) now returns that `bool` (was `()`) |
| supertrait requirement (`traits.rs:1153`) | marks the header invalid, no missing-supertrait error |
| `require_impl_bound` (`implementations.rs:477`) | returns silently |
| `request_instance` method-call loop (`generics.rs:2766`) | `MethodInstance::Limit` → return from expansion; no `E2030` fallback to `trait_method_symbols` |
| `request_instance` body-call loop | `!check_type_parameter_bounds(...)` → return (new bool use) |
| generic-call inference (`generics.rs:3181`) | result ignored (`let _ =`), but see gate below |
| `attach_impl_method` (`implementations.rs:701`) | sets `failed = true`, continues scanning other headers; the call site then suppresses the `E2010` "has no method" error because `attach_failed` is true |

The exact-count mechanism for `measure(b65)`/`forward(b65)` (§3) is
the diagnostics gate in generic-call inference: after
`check_type_parameter_bounds` emits the single `E2032`,
`diagnostics[before..]` contains an error, so `request_instance` is
**not** called for that instantiation — no second concrete proof of
the same bound is attempted, and the proof cache clearing at depth 0
cannot produce a duplicate. Template bodies themselves were checked
once against declared bounds during generic checking (a type
parameter's own bound is `Proven` from `caller_bound_keys`, the
`Pattern::Parameter` arm of `bound_is_proven`), so `forward → measure`
adds no per-layer diagnostic.

### 1.5 `implementations.rs`: locality/overlap split, visibility filter

- **Locality split.** `collect_impl_patterns` (`implementations.rs:146`):
  a generic impl failing locality previously hit `continue` after its
  `E2029` and vanished from both dispatch and overlap detection. Now
  every generic header is pushed to `generic_overlap_headers`; only
  locality-ok headers enter `generic_impls` (proof, dispatch,
  pattern validation). `check_impl_overlaps` (`:295`) builds its
  header list from `generic_overlap_headers` for generic decls
  (concrete headers unchanged). Consequence: an orphan generic impl
  still participates in structural overlap (`E2029`, both sites,
  related span) even though it can never satisfy a bound or be
  dispatched to. Overlap remains bound-insensitive structural
  unification (ADR-032), unchanged.
- **Visibility filter in attach.** `attach_impl_method` now skips
  headers whose trait is not visible to the caller file
  (`trait_visible_to`, §1.6) *before* any proof attempt, and handles
  `Apply::Limit` by value instead of the diagnostics-count heuristic.
  `visible_existing` is now the first *visible* entry of
  `trait_method_candidates` (concrete candidates), not merely the
  struct's method map.

### 1.6 `traits.rs`: canonical trait visibility

`trait_visible_to` (`traits.rs:725`) gains one clause, after the
same-file arm:

```text
declaration.name.span.file() == caller        -> visible
!declaration.is_pub                           -> invisible   (new)
canonical module prefix in file_imports[caller] -> visible
otherwise                                     -> invisible
```

"Canonical" here means the merged program's renamed declaration
name (`arithmetic.Secret`): the module path is `rsplit_once('.')` of
that name. A **private trait in a dependency is therefore invisible
to every other file even when the caller imports the dependency
module**, while the same file always sees its own private traits.
This is a *lookup* gate only: bound satisfaction remains
program-wide (`generic_implements`/`match_impl` never consult
visibility), preserving the pre-existing rule that a generic
function may be satisfied by an impl whose trait the caller does not
import (§3, transitive fixture).

### 1.7 Docs (Transition 1)

`TOOLCHAIN.md`: merged project graphs use the full type language;
the reviewed-shape restriction applies to the separate per-module
path (function-only graphs and bundled modules). `TYPE_SYSTEM.md`:
private qualified references and private types in public dependency
signatures are `E2024`; dependency tests are type-checked but not
run by the entry; imported project functions are ineligible as
checked predicate helpers. Both statements match the code above;
neither widens the separate-branch whitelist.

## 2. Transition 2: `2d0743d → 859ec98` (ambiguity)

Only `attach_impl_method` (`implementations.rs:701`) changes
behavior; the call-site dispatch in `check.rs` (filter
`trait_method_candidates` by `trait_visible_to`; `>1` visible →
`E2031`) is identical at all three pins, as is the
`ambiguous_methods` fallback used when the candidate list is empty.

**At `2d0743d` (desk trace; fixture absent).** Attach kept a single
`candidate`. A second generic candidate inserted into
`ambiguous_methods` and returned `true` before attaching anything.
Then:

- *generic + generic* (two visible generic traits, same method):
  `trait_method_candidates` stays empty, so the call site takes the
  `ambiguous_methods` fallback → `E2031`. Correct outcome, fragile
  mechanism.
- *concrete + generic* (mixed): the concrete impl was already in
  `trait_method_candidates` from impl collection. Attach found the
  single generic candidate, saw `visible_existing` with a different
  trait, inserted into `ambiguous_methods` and returned — but the
  call site sees a **non-empty** candidate list with exactly one
  visible entry (the concrete one) and resolves to it silently.
  `ambiguous_methods` is never consulted on that path. No diagnostic.

**At `859ec98`.** Attach collects a `candidates` **vector** of all
visible, proven generic headers, then attaches *each*: requests its
instance (deduped by an `already_attached` check against
`trait_method_candidates` + `instance_symbols`), pushes
`(trait_id, MethodInfo)` onto `trait_method_candidates`, and records
`attached_new`. `visible_existing` becomes a boolean `any(visible)`;
the missing-bound `E2030` fires only if `!attached_new &&
!visible_existing && missing_bound`. The call site then sees both
candidates, filters by visibility, and emits exactly one `E2031`
when more than one is visible. Fixture oracle (§3): mixed and
generic-generic each exactly `[E2031]`.

Side effects to note for integration (desk trace): both candidate
instances are reserved before the ambiguity error, and
`struct_info.methods[name]` is overwritten per candidate (last
wins). Trait dispatch never reads that map when the candidate list
is non-empty — it reads the filtered candidate list — but any other
consumer of the method map (editor queries) inherits last-wins
order (§7).

### Visibility vs ambiguity vs coherence (related-site rules)

| Class | Question asked | Decided by | Diagnostic |
|---|---|---|---|
| Visibility | May this caller file name/use this trait's methods on a concrete receiver? | `trait_visible_to` (same file, else `pub` + imported canonical module) | Invisible ⇒ treated as absent: `E2010` "has no method" (exact `[E2010]` fixtures, §3) |
| Ambiguity | Do ≥2 *visible* candidates provide this method for this concrete receiver at this call? | filtered `trait_method_candidates` (`>1`), or `ambiguous_methods` fallback when the list is empty (e.g. inherent collision recorded at impl collection) | `E2031`, exactly one at the call span; no instance is called |
| Coherence | Are two impl *declarations* the same key, overlapping, or non-local, anywhere in the program? | duplicate key `(trait, trait args, target)`, structural overlap unification, `impl_locality_ok` (same file as trait or target declaration) | `E2029` at both sites with related span; decided at declaration time regardless of any call or caller visibility |

Consequences that must survive overlay: two impls of *different*
traits (`A`, `B`) for `Box[int]` do not overlap coherently — they
coexist legally and only a concrete call seeing both is ambiguous.
An invisible trait's impl never counts toward ambiguity (attach
filters before proof; the call-site filter drops concrete
candidates), and never rescues a missing visible method. A
locality-failing generic impl counts for overlap but never for
proof or dispatch (§1.5). Bound satisfaction (`E2030` on `Missing`,
silence/`false` on `Limit`) is a fourth, separate outcome and is
not visibility-gated.

## 3. Fixture inventory at the pins (exact inputs and oracles)

### 3.1 `project_traits.rs` at `2d0743d` (12 tests; unchanged at `859ec98`)

Harness: `arithmetic` library + `app` (`arithmetic = { path =
"../arithmetic" }`), `check_file` for diagnostics, `run_native`
(build + execute) for outputs. Pre-existing at `1918f5d` unless
marked new.

1. `imported_types_traits_and_generic_bounds_run_natively` — `pub
   Point{x,y}`, `pub enum Color`, `pub trait Shape`, `impl Shape for
   Point`, `pub fn scale`, `pub fn measure[T: Shape]`, `pub struct
   Box[T]`, `pub enum Maybe[T]`, `impl[T: Shape] Shape for Box[T]`,
   plus (added at `2d0743d`) a dependency
   `test "dependency test is checked but not run": assert false`.
   App exercises qualified types, generic bounds, `Box`, `Maybe`,
   `Color`, a local `Square` implementing `arithmetic.Shape`, and a
   local trait for `arithmetic.Point`. Oracle: no errors;
   stdout `6\n6\n10\n16\n16\n102\n16\n16\n6\n2\n1\n`. The
   dependency `assert false` test proves check-before-truncation
   (§1.2): it type-checks, and does not run.
2. `orphan_trait_implementation_is_rejected_across_packages` —
   `impl arithmetic.Shape for arithmetic.Point` in app (neither
   trait nor type local). Oracle (unchanged): exactly `[E2029]`,
   message contains "same package as the trait or implementing type".
3. `duplicate_implementations_across_packages_report_both_sites` —
   app repeats `impl arithmetic.Shape for arithmetic.Point`.
   Oracle at `2d0743d` (strengthened from `1918f5d`): exactly
   `[E2029, E2029]` (locality + duplicate), one message contains
   "duplicate implementation" with exactly one related span.
4. `implementations_are_available_program_wide_but_concrete_methods_need_the_trait_import`
   — `shapes` (`Point`/`Shape`) → `tools` (`make`, `measure[T:
   shapes.Shape]`) → app. `tools.measure(p)` succeeds (stdout `6\n`)
   despite app not importing `shapes`; rewriting the call as
   `p.area()` yields a diagnostic containing `E2010` "has no method
   `area`" (any-match oracle, not exact list).
5. `unbound_public_generic_functions_cross_packages` —
   `pub fn identity[T](value: T) -> T`; stdout `7\n`.
6. `generic_implementation_overlap_is_whole_program` — dep
   `impl[T] Marker for Box[T]`; app `impl arithmetic.Marker for
   arithmetic.Box[int]`, then (added at `2d0743d`) `impl[U]
   arithmetic.Marker for arithmetic.Box[U]`. Each variant: exactly
   `[E2029, E2029]` and an overlapping implementations message.
   Only the first variant asserts one related span on the overlap.
7. **New** `private_traits_do_not_leak_into_imported_concrete_method_lookup`
   — three subcases, each exactly `[E2010]`:
   (a) dep `pub struct Point`, private `trait Secret`, `impl Secret
   for Point`, `pub fn make() -> Point`; app `p.value()` → `[E2010]`
   "has no method `value`".
   (b) dep `pub struct Box[T]`, private traits `First`/`Second` both
   `fn tag`, generic impls for `Box[T]`, `pub fn make() -> Box[int]`;
   app `b.tag()` → `[E2010]` (invisible candidates do not become
   ambiguity).
   (c) dep private `trait Required`, private `trait Hidden`,
   `impl[T: Required] Hidden for Box[T]` defines `mark`, but only
   the dependency is rewritten. The app still calls `b.tag()` →
   `[E2010]` (missing `tag`; only the code is asserted). This cannot
   demonstrate filtering before bound proof. **Additional G1 control:**
   replace only `b.tag()` with `b.mark()` in (c); expect exactly
   `[E2010]` for missing `mark`, with no bound diagnostic. Check the
   filter order separately in source; the output alone cannot prove it.
8. **New** `dependency_reserved_names_and_test_bodies_are_checked` —
   dependency-only declarations, app imports `arithmetic` and prints `0`:
   `pub struct InputError` → exactly `[E2023]`; `pub struct float`
   → `[E2023]`; `pub enum Arguments` → `[E2023]`; `pub trait
   Iterator` → exactly `[E2028]`. Then a dependency with
   `pub struct Marker` (field `value: int`, forcing merged branch 1),
   `pub fn add(a: int, b: int) -> int` returning `a + b` and
   `test "bad": let x: int = "not an int"`. App imports `arithmetic`
   and runs `print(arithmetic.add(1, 2))`: oracle is
   *includes* `E2005` (TYPE_MISMATCH) — any-match, not an exact list.
9. **New** `imported_project_function_is_not_a_checked_predicate_helper`
   — dep `pub struct Marker` (field `value: int`, forcing merged branch 1)
   and `pub fn is_zero(n: int) -> bool: return n == 0`; app imports
   `arithmetic`, defines `fn check(n: int) -> int` with
   `requires arithmetic.is_zero(n)` returning `n`, and prints `check(0)`.
   Oracle: exactly `[E2013]`.
10. **New** `merged_project_graphs_keep_bundled_std_modules_working`
    — dep and app import `std.math`; stdout `100\n3\n` (§1.1).
11. **New** `public_signatures_cannot_expose_private_types` — dep
    private `struct Hidden`, uncalled `pub fn leak() -> Hidden`;
    app `print(0)` only. Oracle: exactly `[E2024]`, message
    contains "public declaration exposes private type `Hidden`".
12. `private_imported_types_are_rejected_in_qualified_positions`
    (pre-existing) — dep private `struct Hidden`, `pub fn zero`;
    app annotates `arithmetic.Hidden`. Oracle: any diagnostic
    `E2024` UNKNOWN_MODULE containing "no public export `Hidden`"
    (any-match; not exact list).

### 3.2 `traits.rs`: recursion vs expansion (distinct fixtures)

**`recursive_generic_bounds_report_without_overflow`** — identical
text and oracle at all three pins: `trait Show[U]`, `struct Box[T:
Show[Box[T]]] { value: T }`, annotation `Box[int]`, `print(0)`.
Oracle: diagnostics non-empty; **no code asserted**. Desk trace:
`Show` has no impls and no supertraits, so no proof recursion ever
descends — `bound_is_proven` on the concrete pattern `int` finds no
header (`Missing`), the finite syntactic `Box[int]` pattern is
substituted once, and the `Parameter`-arm ancestor expansion is
guarded by a visited set with a pre-existing 4096-state cap
(`caller_bound_keys`, `E2032` only past the cap). The fixture is a
termination/overflow guard for a self-referential bound argument;
it is *not* evidence about the 64-level proof limit, and its
diagnostic code/count must not be pinned beyond "non-empty"
without a Lead decision (§7).

**`generic_impl_expansion_reuses_targets_and_respects_depth`** —
exact construction: `trait Value { fn get(self) -> int }`;
`struct Leaf { n: int }`; `struct Box[T] { value: T }`;
`impl Value for Leaf`; `impl[T: Value] Value for Box[T]` returning
`self.value.get()`; `b0 = Leaf { n: 5 }`, then `b1..b64` each
`Box { value: b{i-1} }`. **Preserved at all three Alpha pins:**

- Two `print(b64.get())` calls: no errors, and
  `generic_instances().len() == 64` exactly (reuse: the second call
  hits the existing instance; not 128).
- Append `b65 = Box { value: b64 }`, `print(b65.get())`: diagnostics
  non-empty, **all** `E2032`, count not asserted.

**Added at `2d0743d`, retained at `859ec98`:** `struct Tagged[T: Value]
{ value: T }`, `fn measure[T: Value](x: T) -> int { return x.get() }`,
`fn forward[T: Value](x: T) -> int { return measure(x) }`, and these
independent replacements of the `b65.get()` print:

- Replace that print with `print(measure(b65))`: exactly one
  diagnostic, `E2032` (§1.4 gate).
- Replace with `print(forward(b65))`: exactly one `E2032`. The
  two-layer chain adds nothing: forward's bound proof is the single
  concrete proof attempt; its template body call to `measure` was
  proven against declared bounds at generic-check time.
- Replace with `let tagged = Tagged { value: b65 }` +
  `print(tagged.value.get())`: non-empty, all `E2032`, count not
  asserted. Desk trace: two independent proof entry points
  (constructor nominal-bound validation and concrete method attach)
  can each emit after the depth-0 cache clear, so only the code set
  is pinned.

All three `traits.rs` fixtures are single-module checker fixtures
(`checked(...)`): they exercise checker/proof/expansion semantics
and instance counting, not native execution, MIR, or grants.

**`visible_concrete_and_generic_trait_impls_are_ambiguous`**
(`859ec98` only): `trait A`/`trait B` both `fn m(self) -> int`,
`struct Box[T]`; mixed case `impl A for Box[int]` + `impl[T] B for
Box[T]`; generic case `impl[T] A for Box[T]` + `impl[T] B for
Box[T]`; call `b.m()` with `b = Box { value: 5 }` in both. Oracle:
each case exactly `[E2031]`. Absent at `1918f5d`/`2d0743d`; §2
traces why the mixed case resolved silently to the concrete impl
at `2d0743d` (and, by the same code shape, at `1918f5d`).

### 3.3 Native pin `4d6cc12` fixtures to preserve

- `project_modules.rs::concrete_results_preserve_values_and_ownership_across_packages`:
  relay library `pub fn number(value: Result[int,int]) ->
  Result[int,int]`, `pub fn text(take value: Result[string,int])`,
  `pub fn bytes(take value: Result[buffer,int])` (identity relays);
  app matches `Ok(-7)`, `Ok("a\0é")` (embedded NUL + UTF-8), empty
  buffer `Ok` with `buffer_len == 0`, `Err(1)` buffer, and a
  `discard_result` path; prints `live_allocations()` delta `0`.
  This is a **functions-only, separate-branch** graph (no user
  types/traits), admitted at `4d6cc12` by `is_concrete_result` in
  `canonical_external_signature` (`pipeline.rs:1809` ff.). At all
  Alpha pins the same graph fails `E2024` on the separate branch
  (no such helper) — the §2.2 freeze, unchanged by both transitions.
- `foreign_calls.rs` (MIR-level, `4d6cc12` only): valid module =
  string local 0 read-arg, `Result[int,int]` local 1 destination,
  int local 2; `Borrow{0→0}`, `Call Foreign(span(10,32))`
  args `[local 0]` dest `local 1` at `span(40,55)`, `EndBorrow`.
  Oracles: default and env-only verification reject every foreign
  call (`E9000` containing "foreign"); typed grants accept the exact
  canonical call; forged grant span `span(500,510)` rejects
  `E9000` "ungranted foreign"; wrong arity/type/destination reject
  with "foreign call expects"/"foreign call argument"/"foreign call
  destination"; missing borrow marker, bad layout, non-copyable
  payload mutations all `E9000`; interpreter preflight returns
  `E0003` unsupported before any output. None of this exists at any
  Alpha pin (`CallTarget::Foreign` absent).

## 4. Overlay onto the identity design (what changes, what does not)

Unchanged from [identity](identity.md) (neither transition touches
the relevant code): §1 `PreparedModule`/`public_exports` resolution
(native exports `kind: Function`, `symbol = from_index(index)`);
§2.1 string-key identity and its required F02-key replacement;
§2.2 step-A whitelist freeze including `is_concrete_result`;
§2.3 typed-grant tail design; §2.4 loan/drop/clause rules including
the `pending.contracts` selector gap (`modules.rs` untouched);
all of §5's MIR/verifier statements.

Changed assumptions the integrated candidate must now embody:

1. **Merged branch gains definition-site gates.** Reserved-name and
   private-exposure diagnostics from `merge_project` abort before
   merged checking (§1.1–1.2). In overlay these run over source
   inputs only (native bodies excluded); bundled modules keep their
   separate checker treatment. 02d's "uncalled public signature"
   gap is closed for the unqualified-name case by fixture 11;
   cycle, field-access, and qualified cases remain as identity §5
   states.
2. **Bundled leaves in merged graphs are validation-only +
   plain-checked** (§1.1). Overlay must keep the
   `build_external_signatures` error (partitioned, §6) but not
   reintroduce `check_module_with_external_canonical` for bundled
   modules in the merged branch — while the *separate* branch keeps
   native `4d6cc12` behavior verbatim (bundled plain check there
   too; non-bundled with canonical signatures/materializations uses
   the canonical checker).
3. **Dependency tests checked-then-truncated** (§1.2). Overlay:
   truncation point stays after merged checking and after
   external-target computation, before HIR lowering, in the merged
   branch only. Separate branch already checks each module's tests
   in its own check; no truncation concept there.
4. **Canonical visibility is now three mechanisms** (§§1.3, 1.6, 3.1):
   trait lookup (`pub` + imported canonical module, or same file),
   signature exposure (definition-site, bare-name), and qualified
   export resolution (`no public export`). Overlay must not collapse
   them into one "private" flag.
5. **Proof outcomes are three-valued** (§1.4). Overlay carries
   `Proof`/`Apply`/`MatchImpl`/`MethodInstance` and both `E2032`
   sites (proof depth, expansion depth) separately; `Limit` must
   never be downgraded to `Missing`/`E2030` at any call site in the
   §1.4 table.
6. **Concrete trait dispatch attaches all visible generic
   candidates** (§2). Overlay takes the `859ec98` vector form, not
   the `2d0743d` single-candidate form. `E2031` is a *source*
   diagnostic from the call site; it must never appear from the
   verifier, and a call that resolves ambiguously emits no MIR call.
7. **Predicate provenance is per-file** (§1.3). Overlay keeps the
   same-file clause in `is_checked_predicate_helper_call` for merged
   programs; bundled eligibility is unchanged (already excluded).

## 5. Per-fixture impact (02a–e, 03a–e, 05a–d) and gates G1–G5

"Evidence changes" = a fixture oracle at `859ec98` differs from what
identity §5 recorded at `1918f5d`/`62c56ff`, or a new fixture now
pins behavior identity marked missing. Desk-trace-only predictions
are labeled.

- **02a** (`Result[Image,ImageError]` two-hop): no change. Neither
  transition adds a canonical key for `Type::Struct`; merged-branch
  preservation and branch-2 `E2024` are as identity states.
  Exposure pre-check (§1.2) only fires if `Image` is private in a
  `pub` signature — 02a's `Image` is `pub`, so no new behavior.
  No 02a-shaped fixture (drop count, bytes) exists at any pin.
  → G1/G3 outstanding, unchanged.
- **02b** (two paths to `model.Size`; equal-shaped `other.Size`):
  no identity change (dotted-string canonicalization untouched).
  New visibility rules (§1.6) can change *method lookup* across
  facade paths but not type interchangeability. Both-origins
  diagnostic assertion still absent. → G1 outstanding, unchanged.
  (Desk note: at `859ec98` a facade path exposing two visible
  same-name trait methods on `Size` now yields `E2031` where
  `2d0743d` silently picked the concrete impl — §2. This is 02b-
  adjacent dispatch evidence, not 02b identity evidence.)
- **02c** (all F01 shapes): whitelist unchanged at all Alpha pins;
  merged full-language checking unchanged. Only new risk is §1.1's
  bundled plain check for shapes crossing bundled boundaries in
  merged graphs (fixture 10 covers `std.math` only). → G3 step-A
  fixtures still owed; add a merged-graph bundled-owner variant
  before claiming §1.1 safe (§7).
- **02d** (private/uncalled/cycle/etc.): **evidence changes.**
  Uncalled `pub` signature exposing a private type: fixture 11
  exactly `[E2024]` at `2d0743d`/`859ec98` (absent at `1918f5d`;
  desk trace there: merged checker accepts the internal return,
  app never calls `leak`, so no diagnostic). Reserved names in
  dependencies: fixture 8 exact `[E2023]`×3/`[E2028]` (absent at
  `1918f5d`). Private-trait concrete lookup: fixture 7 exact
  `[E2010]`×3 (desk trace at `1918f5d`: no `is_pub` gate and no
  attach visibility filter, so canonical-name import made private
  traits visible — a leak; not observed). Still missing, unchanged:
  `pub`-field freeze, cycle diagnostics, and any field-access
  distinction. → G1/G3 gain fixtures 7, 8, 11 as regression gates;
  02d remains partial.
- **02e** (order/relocation/shadowing identity): no change. Bases,
  load order, and span preservation untouched; exposure shadowing by
  type parameter and file-based predicate/trait visibility are
  order-independent but add no 02e fixture. Test truncation relies
  on entry-first input order (§1.2) — pin with a multi-dependency
  test-ordering fixture at integration (§7). → G1 outstanding.
- **03a** (nominal substitution, forged facts): no change. No
  MIR/verifier/layout file in either transition; nominal-key-in-MIR
  still missing; same-shape foreign `Result` substitution still
  untested at `4d6cc12`. Checker `E2032`/`E2031` are not 03a
  evidence. → G4 outstanding, unchanged.
- **G1 supplemental source regressions** (no dedicated 02–05 row):
  T1 §1.5 keeps locality-failing generic headers for structural overlap
  checks without making them selectable. Rerun §3.1 fixtures 3 and 6
  for duplicate and overlap diagnostics, including the generic variant
  and their distinct related-site assertions. T2 adds §3.2 mixed and
  generic visible-method selection (`[E2031]` each at `859ec98`).
  These change G1 and G5 source evidence, not MIR grant checks.
- **03b** (grants/markers/overlap): unchanged at both transitions.
  The hand-MIR foreign-overlap control
  (alias check ignores `Foreign`; structural marker check is the
  enforcement) is still absent. → G2 must rerun `foreign_calls.rs`
  on the candidate and add the foreign-overlap control; G4
  unchanged otherwise.
- **03c** (init/guarded drop/second move): no flow change.
  Check-before-truncation (§1.2) means a dependency test's errors
  (fixture 8, includes `E2005`) fail the whole check, but its
  owners/drops are never lowered — entry-test exactly-once
  mechanics unchanged. → evidence unchanged for 03c proper.
- **03d** (loop stale owner, dead blocks): no change. The
  recursion fixture (§3.2) is a checker-termination guard, not
  loop-flow evidence; expansion depth (A)/(B) are checker limits,
  not verifier flow facts. Dead-block structural-vs-flow split
  stands as identity §5 states. → G4 outstanding, unchanged.
- **03e** (match/`?`/discard exactly-once): no change to clause
  lowering or cleanup. Truncation removes dependency tests before
  HIR, so their clause/drop behavior is checked statically only.
  `pending.contracts` selector gap untouched (`modules.rs` in
  neither diff). → G2/G3 fixtures for 05d-style clauses still owed.
- **05a** (`buffer_len` postcondition): positive case still
  missing — neither transition admits any builtin call in
  predicates. New evidence is negative-only: imported helpers are
  `E2013` (fixture 9), tightening provenance. → G3 still blocked
  on the F05 purity ADR; fixture 9 joins 05c.
- **05b** (`old` captures): unchanged. `old(owner)` rejection and
  scalar capture rules untouched; `old(buffer_len(b))` still
  missing with 05a. No evaluation-count evidence added.
- **05c** (purity negatives, MIR guard): **evidence changes
  (source half).** Same-file provenance (§1.3) adds fixture 9
  exactly `[E2013]` for an imported project helper; resolved-symbol
  shadowing semantics preserved. Verifier-side clause-region
  marking still absent (no MIR change) — hand MIR with a call in a
  clause block remains undistinguished. → G3 gains fixture 9;
  MIR-half still G4/G3 outstanding exactly as identity states.
- **05d** (generic `Ok`/`Err` forwarding, inheritance repeat):
  unchanged. No clause-relocation change; no inheritance fixture
  added by either transition (Transition 2 changes concrete
  dispatch, not guarded-clause dispatch or bound-driven generic
  calls). Desk note: at proof depth >64 a generic forwarder's bound
  now fails with `E2032` only (§1.4), not `E2032`+`E2030` cascades —
  adjacent to, not evidence for, 05d. Cross-module pending-selector
  fixture still owed. → G2 (selector relocation + fixture) and
  P4.19–20 inheritance repeat outstanding, unchanged.

Gate deltas, summarized: **G1** gains fixtures 7, 8, 11 and the
`859ec98` ambiguity fixture as whole-program selection evidence;
declaration keys remain the core missing item. **G2** gains the
partition requirements of §6 (native placeholders must not reach
Alpha's `external_targets` `expect`, the merged tail must use the
combined grant entry point) and the §6.1 controls. **G3** gains
fixtures 9, 10 and the bundled-plain-check variant, and the
check-before-truncation behavior (fixtures 1, 8). **G4** unchanged
in scope; source-level `E2031`/`E2032` must not be counted as MIR
evidence. **G5** must rerun every fixture in §3 on the integrated
candidate on both hosts; nothing in §3 was executed for this note.

## 6. Textual conflicts vs semantic risks; branch routing

**Textual.** Both simulations conflict only in `public_exports`
(one hunk each) — resolved by identity §1 design, with Alpha's
`ModuleExportKind` retained and native exports stamped
`kind: Function`, `symbol: from_index(index)`,
`span: export.symbol_span`. No other file needs textual resolution.

**Semantic risks** (auto-merge would produce plausible but wrong
or non-compiling code; each needs an explicit overlay decision):

1. `PreparedModule` representation: native `body` enum vs Alpha flat
   `{loaded, resolution, info, enum_keys}`. All Alpha merged-branch
   direct accesses (`.loaded.parsed`, `.resolution`, `.info`,
   `.enum_keys`) must become body accessors that fail closed
   (internal diagnostic) on native bodies, as native `source_info()`
   already does.
2. `LoadedModule`: native `body: LoadedBody::{Source,Native}` with
   `parsed()` accessor vs Alpha `parsed` field + `bundled` flag.
   Dispatcher trigger `module_declares_user_items` at `859ec98`
   (`pipeline.rs:637`) dereferences `module.parsed` for every
   non-bundled module — overlay must evaluate it over source bodies
   only.
3. Preparation loops differ: native `analyze_graph` (`4d6cc12`)
   skips resolve/check for native modules and plain-checks bundled;
   Alpha merged preparation resolves all modules, plain-checks
   bundled at `2d0743d` (validation-only signatures), and defers
   project modules to the merge. Overlay preparation: native →
   `PreparedBody::Native` (zero symbols, no resolution/info);
   bundled → resolved + plain-checked + `enum_keys`, in both
   branches; project source → merged inputs (branch 1) or
   separate-checked (branch 2).
4. `build_external_signatures` must partition by defining body:
   native placeholder → synthesized `ForeignSignature`
   (`Result[result,int]`, all-`Read`, param names `input…`) from the
   validated descriptor, never the source whitelist; source/bundled
   placeholder → `canonical_external_signature` (branch-2 freeze
   incl. `is_concrete_result` step A). Alpha's merged call
   (`build_external_signatures(&merged.resolution, &prepared)`)
   assumes every placeholder has source `TypeInfo` — a native body
   there is an internal-error path unless partitioned.
5. `external_targets` in the Alpha merged branch ends in
   `.expect("checked external module has a merged base")` for every
   merged external placeholder. A native placeholder has no base by
   design (0 symbols, no `BundledHir`); overlay must route it to
   `foreign_targets_for` (placeholder → export `symbol_span`) and
   reserve the internal diagnostic for a genuinely unloaded module.
   `bases`/`symbol_count` count bundled modules only.
6. Lowering: Alpha merged uses `lower_hir` + `merge_hir_modules` +
   `lower_mir`; native uses `lower_module_with_foreign`. Overlay:
   foreign targets are spans (not symbols), so they survive
   `merge_hir_modules` remapping and monomorphization unchanged;
   the merged HIR must be lowered with the foreign map from the
   *merged* resolution (`foreign_targets_for(&merged.resolution,
   &prepared)`), partitioned per (5).
7. Verification tail: Alpha merged tail at `859ec98` calls
   `verify_module_with_env`/`verify_module`. Overlay replaces both
   branches' tails with the single
   `verify_module_with_grants(mir, env_grants, foreign_grants)`
   (identity §2.3); `foreign_grants` typed from validated native
   exports only; `native_inputs` recorded only on `Ok`. `Analysis`
   gains the native `native_inputs` field.
8. `materialize_enums`, source-identity scan, and `host_grants`
   must skip native bodies (native has no enum keys, declarations,
   or env wrappers), as at `4d6cc12`.

**Branch routing for the integrated candidate** (identity §2,
unchanged): any non-bundled **source** module declaring user items
→ branch 1 (merged, §1 gates apply); otherwise branch 2 (separate,
native whitelist step A). Single-file programs (no dependency
modules) never enter `merge_project`; §3.2 fixtures exercise the
checker directly and are branch-independent. `TOOLCHAIN.md` at
`2d0743d` states the same routing in user terms.

### 6.1 Required integrated controls (specified, not yet existing)

**Mixed merged-source + native-leaf control.** Reuse exact pieces:
`arithmetic` library from §3.1 fixture 1 (`Point`/`Shape` — triggers
branch 1), `relay` from §3.3 (`number`/`text`/`bytes` concrete-
`Result` relays), `bytecount` native package from
`native_packages.rs` at `4d6cc12` (schema-1 descriptor,
`borrowed_bytes_to_int_v1`, symbol `yom_bytecount_v1_count`,
`count("café")` yields `Ok(5)`). App imports all three; `main` prints
`p.area()` for `p = arithmetic.Point { x: 2, y: 3 }` (expect `6`), matches
`relay.number(Result.Ok(-7))` (print `-7`), matches
`bytecount.count("café")` (print `5`), runs the §3.3 relay exercise
(`text` Ok with embedded NUL/UTF-8, `bytes` Err(1), discard path)
inside a `live_allocations()` bracket, and prints the delta last.
Oracle: exit 0, stdout `6\n-7\n5\n0\n`, no diagnostics, artifact
produced, `native_inputs` contains only `bytecount`. Paired
branch-2 control: remove the `arithmetic` dependency, import, point construction and area line (relay +
bytecount only, functions-only graph) must still succeed via the
step-A whitelist, stdout `-7\n5\n0\n` — proving routing did not
break ADR-039 or native grants. Interpreter parity is explicitly
**not** expected for the native call (preflight `E0003`, §3.3).
A generic project function calling the native leaf is a separate
variant (§7), not part of this control.

**Forged-grant mutation.** Base: §3.3 valid call module + typed
grant `[(span(10,32), signed([String]))]` → `Ok`, and
`verified.foreign_signature(span(10,32)) == Some(signature)`.
Mutation F1 (span): grant key replaced by `span(500,510)`, MIR
unchanged → `Err`, every diagnostic `E9000`, at least one message
contains "ungranted foreign", no `VerifiedMir`. (Existing oracle
shape in `foreign_calls.rs`, here pinned for the integrated tail.)
Mutation F2 (signature): key kept, signature replaced by
`signed([String, Int])` → `Err`, every diagnostic `E9000`, message
contains "foreign call expects". F2 on the exact signed shape is a
new specified case (existing typed tests cover the analogous owned
wrong-arity); both mutations must fail closed with no artifact
when driven through the driver tail.

## 7. Unresolved semantics for the Lead

- **Name-based gates vs declaration keys.** Reserved-name,
  exposure (§1.2), and visibility module-path (§1.6) checks are
  bare-string/canonical-name based. Confirm the F02 key interning
  replaces them at G1 (with a shadowing fixture: imported `pub`
  type sharing a bare name with a private local type), or record
  the name-based behavior as accepted with that fixture.
- **Bundled plain check in merged graphs (§1.1).** Prove or refute
  with a merged-graph fixture importing a bundled module that
  references canonical enums/sealed owners from another bundled
  module (`std.process`/`env`/`json` shaped), before G3/G5 claim
  the `2d0743d` bundled change safe beyond `std.math`.
- **Diagnostic multiplicity deliberately unpinned.** `b65.get()`
  and `Tagged` expansion subcases assert code-set only; the
  recursion fixture asserts non-empty only (§3.2). Integrated
  gates must keep exactly those strengths unless the Lead freezes
  counts/codes after candidate runs.
- **Ambiguity side effects.** Both candidates' instances are
  reserved and `struct_info.methods` is last-wins before `E2031`
  (§2). Confirm no consumer (especially editor queries over the
  frozen baseline) reads the method map for trait dispatch instead
  of the visibility-filtered candidate list.
- **Generic templates calling native leaves.** No pin covers a
  foreign call inside a monomorphized generic body (target span
  through `merge_hir_modules` + monomorphization). The §6.1 control
  calls native code from concrete `main` only; a generic-native
  variant is owed before claiming the combination.
- **Test truncation invariant.** `entry_test_count` correctness
  relies on entry-first input order and input-order test appending
  (§1.2). Pin with two dependencies carrying tests (one bad →
  check fails `E2005`-class; both good → entry `yom test` runs only
  entry tests) on the integrated candidate; §3 fixtures cover only
  check-time behavior via `check_file`/`run_native(main)`.
- **Predicate provenance unit.** Same-file (§1.3) assumes
  module = file, as in the current project model. Confirm this
  matches CONTRACTS' "same-module" helper rule if multi-file
  modules/packages arrive, or restate provenance per module.
- **Orphan generic impl validation.** Locality-failing generic
  headers enter overlap but skip `validate_impl_patterns` (§1.5),
  so signature defects in such impls may be unreported beyond
  locality/overlap `E2029`s. Fail-closed either way (no dispatch);
  confirm the thinner diagnostics are acceptable.
