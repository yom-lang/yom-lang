# Alpha 5: trait deliberation (F-A5-GEN)

Design only. This is the proposal stage for P4.04–P4.06 and P4.19–P4.20 (and
the trait foundation used by P4.14–P4.16). Owner decisions were recorded on
2026-12-29 (see [Decisions](#decisions-owner-2026-12-29)); the next step is
the F-A5-GEN ADR. Nothing here is implemented or accepted as final syntax yet.
Follow-up: [ADR-032 draft](../../docs/ADR-032.md) and the
[directive review](alpha5-traits-review.md), which record the owner's
2026-12-29 decisions on the directive questions (U-1 to U-9).

The question: how do we combine Rust's traits, Go's interfaces and Python's
protocols so that traits stay **simple, safe, easy to read and easy to use**
in Yom?

## Fixed commitments in the existing documents

| Commitment | Source |
|---|---|
| Generic functions are monomorphized; explicit trait bounds; coherence: trait or implementing type must be local; no specialization initially. | [docs/TYPE_SYSTEM.md](../../docs/TYPE_SYSTEM.md) |
| `Copy`, `Clone`, `Transfer`, `ShareSafe` are compiler-checked traits; unsafe foreign implementations require audit. | [docs/TYPE_SYSTEM.md](../../docs/TYPE_SYSTEM.md) |
| No implicit boxing, dynamic dispatch or subtype inheritance. | [docs/TYPE_SYSTEM.md](../../docs/TYPE_SYSTEM.md) |
| Trait contracts are inherited; implementations cannot strengthen preconditions or weaken postconditions. Initially require identical inherited clauses or additive postconditions; generic predicates must type-check for all permitted type arguments. | [docs/CONTRACTS.md](../../docs/CONTRACTS.md) |
| Prioritize the smallest useful application over advanced traits. Alpha 5 acceptance is a task manager with collections, iteration, text processing and reproducible dependencies. | [docs/WORKING_PLAN.md](../../docs/WORKING_PLAN.md) |
| Five principles (simplicity, safety, correctness, performance, agent friendliness) and Python-like readability. | [docs/CORE.md](../../docs/CORE.md) |

## What each language gives us

| Source | Keep | Reject or defer |
|---|---|---|
| **Rust** | `trait` declarations, explicit `impl Trait for Type:` blocks, coherence (local trait or local type), static dispatch through monomorphization, bounds on type parameters, traits as the vocabulary for protocols (`Copy`, `Clone`, `Iterator`, `Ord`, `Hash`). | Dynamic `dyn Trait` objects, associated types, blanket implementations, specialization, operator-overload traits, complex `where` clauses. |
| **Go** | Small interfaces (one or two methods), capability names (`Shape`, `Reader`), composition by embedding rather than inheritance, and no ceremony beyond the methods a type really has. | Implicit satisfaction: a type quietly becoming a trait member without an `impl` site. Yom's style is no implicit conversions or boxing, and contracts need a visible implementation site. |
| **Python** | Protocol-style readability: built-in behavior is named by a small set of methods (`__iter__`, `__len__`, `__eq__`, `__lt__`, `__str__`), plus plain, uncluttered syntax. | Unchecked duck typing and runtime-only conformance. Every protocol is statically checked. |

The resulting shape: **Rust's explicit structure, Go's small interfaces,
Python's protocol readability.**

## Proposed model

### 1. Trait declaration

```yom
trait Shape:
    fn area(self) -> float
    fn name(self) -> string
```

- `trait` is a top-level declaration, like `struct`/`enum`; `pub trait` exports
  it from a module.
- A trait body lists method signatures only. Receiver rules are the existing
  method rules: `self` reads, `mut self` mutates. No `take self` (Yom has none
  today).
- No method bodies in the first slice. Default methods (Rust/Python mixins) are
  deferred; see D-TR-3.
- Trait contracts are ordinary `requires`/`ensures` clauses on the signature
  (see section 5).

### 2. Implementation

```yom
impl Shape for Circle:
    fn area(self) -> float:
        return 3.14 * self.radius * self.radius

    fn name(self) -> string:
        return "circle"
```

- One obvious spelling: `impl Trait for Type:`.
- The block must define exactly every method declared by the trait, with the
  same name, receiver mode, parameter types/modes and return type (`Self` in
  the trait means the implementing type). Missing, extra or mismatched methods
  are errors at the implementation.
- Methods in an `impl` block are trait methods only; inherent methods stay
  declared inside the `struct`, exactly as today. No second kind of method
  body or inheritance is introduced.
- Coherence follows the documented rule: the trait or the type must be local
  to the implementation. You can implement a bundled or imported trait for your
  own type, or your own trait for `int`/`string`, but not a foreign trait for a
  foreign type. A second `impl` of the same trait for the same type anywhere in
  the program is rejected.
- Implementations may be placed in the trait's module or the type's module,
  matching where the local side lives.

### 3. Bounds and generic functions

Square brackets match the existing `Option[T]` / `Result[T, E]` syntax.

```yom
fn total_area[T: Shape](shapes: [T; 3]) -> float:
    var total = 0.0
    var i = 0
    while i < 3:
        total += shapes[i].area()
        i += 1
    return total

fn main():
    var circles: [Circle; 3] = [Circle { radius: 1.0 }, Circle { radius: 2.0 }, Circle { radius: 3.0 }]
    print(total_area(circles))
```

- `[T]` declares a type parameter; `[T: Shape]` requires the bound; `[T:
  Shape + Named]` lists several bounds.
- Generic structs use the same list: `struct Box[T]: value: T`. A struct bound
  (`struct Sorted[T: Ordered]:`) applies to its methods.
- Type arguments are inferred from arguments and expected types, as Yom
  already infers local types. Explicit `total_area[Circle](circles)` may be
  allowed for clarity; no `where` clause in the first slice.
- A trait is not a type: `let shape: Shape = circle` is rejected with a
  message to use a type parameter (`[T: Shape]`) or an enum. This is what
  "no implicit boxing or dynamic dispatch" means in practice.
- Generic code may only use operations available to every `T` (ownership,
  assignment, method calls declared by its bounds). `T: Copy` enables implicit
  copy; `T: Clone` enables `clone(x)`. Everything else needs a bound. The same
  code is type-checked once against the bound, then monomorphized per concrete
  type, so interpreter and native keep agreeing by construction.

### 4. Protocol traits for built-in behavior

Python names behavior with `__iter__`, `__eq__`, `__lt__`; Rust does it with
`Iterator`, `PartialEq`, `Ord`, `Display`; Go with `io.Reader`,
`fmt.Stringer`. Yom should use the same idea with a deliberately small
compiler-known set:

| Protocol | Methods (proposed) | Used by |
|---|---|---|
| `Copy` (existing, compiler-derived) | marker | copy/move rules |
| `Clone` (existing compiler-known) | marker; `clone(x)` | explicit duplication |
| `Equatable` | `fn equals(self, other: Self) -> bool` | `List` search, `Map`/`Set` keys |
| `Hashable` (supertrait `Equatable`) | `fn hash(self) -> int` | `Map`/`Set` keys |
| `Ordered` (supertrait `Equatable`) | `fn less_than(self, other: Self) -> bool` | sorting, ordered search |
| `Iterator[T]` | `fn next(mut self) -> Option[T]` | `for` over collections |
| `Display` | `fn to_text(self) -> string` | `print`/`to_string` for user types |

- Primitives (`int`, `string`, `bool`, ...) implement the built-in protocols
  directly in the compiler.
- User types opt in with an ordinary `impl` block, e.g.
  `impl Equatable for Task:`.
- `Copy`/`Clone` remain compiler-derived and cannot be written by hand; the
  other protocols are compiler-known and/or implemented in Yom once generic
  traits work.
- `Self` in a trait signature means "this implementing type"; that is the one
  new built-in type name the design needs.
- **Alpha 5 scope (owner decision D-TR-5):** `Copy`, `Clone`, `Equatable`,
  `Hashable`, `Ordered`, `Iterator[T]` and `Display` are all in scope for
  Alpha 5.
- [Owner-confirmed iteration syntax](../../docs/ADR-032.md#collection-iteration-owner-decision-u-5-spelling-confirmed-2026-12-29):
  `for task in tasks:` reads, `for mut task in tasks:` mutates the current
  element, and `for task in move tasks:` consumes the collection. The compiler
  tracks borrows. F-A5-ITER must define borrowed yields and cleanup.
- `Display` extends `to_string`/`print` to user types. This is a deliberate
  user-facing change to the existing `to_string(int)` and `print` behavior and
  needs an ADR entry, updated docs and the standard readability review before
  release.

### 5. Contracts on traits

Reuses [docs/CONTRACTS.md](../../docs/CONTRACTS.md) without a new rule set:

```yom
trait Scored:
    fn score(self) -> int
        ensures result >= 0
        ensures result <= 100

impl Scored for Exam:
    fn score(self) -> int:
        return (self.correct * 100) / self.total
```

- Each implementation checks inherited clauses once per applicable invocation,
  direct or generic. An implementation may add `ensures` (additive postconditions)
  but may not add or strengthen `requires`, nor drop or weaken inherited
  `ensures`.
- Generic predicates must type-check for every permitted type argument,
  exactly as the contract document already requires.
- Contract failure remains the existing abort-only behavior with the usual
  category, clause span and function name.

### 6. Resolution, visibility and diagnostics

- Reject inherent/trait name collisions at `impl`. Concrete calls use visible
  traits; calls on type parameters use declared bounds and their transitive
  supertraits. Monomorphization preserves that choice.
- Two visible traits offering the same method for one type is an error at the
  call site. The first slice has no qualification syntax; rename or use a
  bounded helper.
- Missing implementation, wrong signature, orphan/duplicate implementation and
  strengthened/weakened contracts each get a stable diagnostic naming the
  type, trait, method and the exact `impl Trait for Type:` fix.
- Existing `E2001`–`E2027` codes stay; new trait codes start at `E2028`
  (exact numbers in the ADR).

### 7. Before/after readability

Before, the same total needs one function per concrete type, or a closed enum
plus `match`:

```yom
fn total_circle_area(circles: [Circle; 3]) -> float:
    ...
fn total_rect_area(rects: [Rect; 3]) -> float:
    ...
```

After, one generic function works for every type that implements `Shape`:

```yom
trait Shape:
    fn area(self) -> float

fn total_area[T: Shape](shapes: [T; 3]) -> float:
    ...

impl Shape for Circle:
    fn area(self) -> float:
        return 3.14 * self.radius * self.radius
```

A beginner needs only three spellings: `trait Name:`, `impl Trait for Type:`
and `[T: Trait]`. All other rules (methods, ownership, contracts, imports,
`match`) are unchanged. For a closed set of shapes, `enum AnyShape:` plus
`match` remains the recommended style; traits are for reusable, open
algorithms and containers.

### 8. Explicitly deferred (Rust features not in Alpha 5)

- Dynamic dispatch / trait objects (`dyn Trait` or `any Trait`): later ADR;
  no implicit boxing.
- Associated types/projections and generic associated types: later.
- Default method bodies (mixins): later; design in D-TR-3.
- Blanket implementations (`impl[T: A] B for T`): defer; they complicate
  coherence and method resolution.
- Specialization: not initially, per TYPE_SYSTEM.md.
- Operator-overload traits: keep fixed scalar operators in Alpha 5.
- Negative bounds, auto-trait opt-out, variance: not needed.

## Decisions (owner, 2026-12-29)

| ID | Decision | Owner decision |
|---|---|---|
| **D-TR-1** | Explicit `impl Shape for Circle:` (Rust) or implicit method-set satisfaction (Go/Python Protocol)? | **Explicit `impl Trait for Type:` blocks.** |
| **D-TR-2** | Dynamic dispatch now or later? | **Static monomorphization only in Alpha 5**; no trait objects; use `enum` + `match` for closed sets. |
| **D-TR-3** | Default method bodies in the first slice? | **Deferred.** Trait declarations stay signatures + contracts; every impl defines every method. |
| **D-TR-4** | Trait inheritance (`trait Hashable: Equatable:`)? | **Include supertraits.** |
| **D-TR-5** | Which protocol traits ship for Alpha 5? | **Ship all of: `Copy`/`Clone` (existing), `Equatable`, `Hashable`, `Ordered`, `Iterator[T]` and `Display`.** |
| **D-TR-6** | Generic traits (`trait Iterator[T]:`)? | **Allow trait generics** using the same `[T]` syntax as generic structs/functions. |

Next: F-A5-GEN ADR from this document, then P4.01 (generic type parameters)
and the dependent F-A5-COLL / F-A5-ITER ADRs. P5.13/P5.14/P5.15 and the P4
gate remain separate ledger items.

## Proposed first acceptance fixtures

- Positive: trait + impl + monomorphized generic call on interpreter and native;
  multiple bounds; generic struct; local trait for `int`; imported trait for a
  local type; inherited trait contract; additive `ensures`.
- Negative: missing impl; wrong arity/type/mode/return; `mut self` method on a
  `let`; orphan impl; duplicate impl; extra or missing method; strengthened
  `requires`; dropped `ensures`; bare trait as a value type; ambiguous method
  between two visible traits; using an operation not in the bound; generic
  move/borrow/cleanup with non-Copy `T`; supertrait not implemented; missing or
  malformed `Iterator[T]`/`Display` method.
- Both hosts, debug and release, interpreter and native.
