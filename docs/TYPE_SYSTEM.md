# Type System

[ADR-032](ADR-032.md) defines the Alpha 5 generics and `trait` design.
P4.02 checks calls to same-module generic functions from concrete code.
For `fn identity[T](x: T) -> T`, `identity(1)` defaults to `int`, but
`let n: u8 = identity(1)` supplies enough information to infer `u8`.
Writing `identity[u8](1)` explicitly has the same effect. For a repeated
parameter, a typed `u8` binding constrains a numeric literal in either
argument order. Two already typed arguments must agree exactly, including
nominal identity, integer type and fixed array length.

The checker matches nested `Option`, `Result` and fixed array patterns,
keeps declaration-ordered substitutions by call span, and uses ordinary
range and argument-mode checks. It does not search implementations.
For a parameter `x: Result[T, string]`, `Result.Ok(1)` supplies `T = int`
while the signature supplies `string`. A nested constructor contributes
only its active payload; other slots can be fixed by sibling arguments.
The completed type still goes through ordinary resource storage checks.

### Integer conversions (ADR-043)

The bundled `std.convert` families classify ordered pairs of `i8`,
`i16`, `i32`, `i64`, `int`, `u8`, `u16`, `u32`, `u64` and `usize`.
On supported x64 targets `int` and `usize` have the ranges of `i64`
and `u64` respectively, but retain distinct type identities. Range
containment selects `to_T(S) -> T` (41 pairs, including identity);
all other pairs select `try_T(S) -> Result[T, ConversionError]` (59).
Only the selected spelling is legal. The argument receives no destination
context: `convert.to_u8(255)` is E2007 because the literal is `int`.
Nonnumeric arguments are E2005, incorrect arity or explicit modes E2010.
A generic body must know a concrete numeric source at definition
time (E2032 for an unconstrained type parameter).

`ConversionError` is a compiler-defined nominal enum with one unit
variant `OutOfRange` (tag 0, size/alignment 4/4). It needs no import.
Struct and enum declarations cannot reuse the name (E2023); ordinary
value bindings still shadow fallback names. Identical layout is not
identical type. Checked calls use ordinary Result transport, propagation,
ownership and mandatory handling. Neither family is pure in contracts,
and neither grants a foreign ABI or permits implicit casts.

### Exact floating conversions (ADR-047)

The 69 additional ordered pairs involve `f32` (24 bits of precision),
`f64` or `float` (both 53 bits, distinct identities). Equal or wider
float formats use `to_T`, preserving signed zero, infinities and NaN
class but not promising a NaN payload. Integer sources use `to_T` if
their width, excluding any sign bit, fits the destination precision.
All other pairs, including every float-to-integer pair, require
`try_T` and return `Result[T, FloatConversionError]`.

`FloatConversionError` has the same reservation, shadowing and 4/4
layout rules as `ConversionError`, but is a distinct nominal enum.
Check in tag order: `NonFinite` (0) for NaN or infinity, `OutOfRange`
(1) outside the exact closed finite destination interval, `Inexact`
(2) if the value cannot be represented without rounding. For example,
`convert.try_i32(1.5)` was rejected before and now returns `Inexact`.
Negative zero becomes integer zero; floating results preserve its sign.
Subnormal values are not flushed. The ordinary handling, ownership,
contract and ABI rules above apply unchanged.

### First executable specializations (P4.03, in progress)

Instead of declaring separate `NumberPair` and `LabelPair` structs,
declare the fields once and let the values determine their types:

```yom
struct Pair[A, B]:
    left: A
    right: B

fn main():
    let numbers: Pair[u8, int] = Pair { left: 2, right: 42 }
    let label = Pair { left: "open", right: true }
    print(numbers.right)
    print(label.left)
```

The field names determine which values supply `A` and `B`. The order of
the type arguments matters: `Pair[u8, int]` and `Pair[int, u8]` are
different types. As with ordinary structs, `let other = numbers` copies
the value, while `let other = label` moves it because it owns a string.
After that move, read `other.left` instead of `label.left`.

Private generic structs and enums accept value types, including structs,
enums and fixed arrays. For example, `Pair[Point, Option[int]]` uses the
layout and ownership rules of its two fields. A declaration like
`struct Node:` with a field `next: Pair[Node, int]` would need infinite
space and is rejected. Resource types cannot be stored inside a wrapper.

Declare each generic field or variant payload as a type parameter or
primitive. Annotate the binding if a parameter cannot be inferred from
the fields. Generic resources, defaults, methods and public declarations
are rejected in this subset.

A private generic function can name these types in its parameters,
result and local annotations. The brackets may contain type parameters,
primitives, compiler `Option`/`Result` types or other private generic
types, as in `Box[Option[T]]`. For example, one function can replace
separate `int` and `u8` accessors:

```yom
struct Box[T]:
    value: T

fn unwrap[T](box: Box[T]) -> T:
    return box.value
```

`unwrap(Box { value: 42 })` returns `42`. A different struct with a
`value` field does not match `Box[T]`. For `Box[string]`, returning
`box.value` would move a borrowed field. Keep the box and read
`print(box.value)` at the call site, or transfer the entire box with
`take` and `move` when the next function needs ownership.

When one helper passes a box to another, the compiler matches arguments
by their positions in the declared type. For example, `second[X, Y]`
with a parameter `p: Pair[Y, X]` infers `X` as `int` and `Y` as `bool`
from `Pair[bool, int]`. Write `second(p)` inside a generic function
just as you would at a concrete call site.

To store an owned input, construct the box inside the function:

```yom
fn wrap[T](take x: T) -> Box[T]:
    return Box { value: x }
```

Instead of repeating a struct literal at every call site, use
`let b = wrap(move text)`. The function transfers the string into
`b.value`. Initializers run in written order, followed by the struct's
invariant checks.

An invariant can check a field with a fixed primitive type:

```yom
struct Tagged[T]:
    item: T
    tag: int
    invariant self.tag >= 0
```

Both `Tagged[string]` and `Tagged[int]` check the same condition when
constructed. Write `self.tag >= 0` rather than `self.item >= 0`: the
compiler knows `tag` is an integer, but `T` could be a type with no ordering.
As for ordinary structs with invariants, direct field updates are protected.

Instead of repeating `NumberChoice` and `TextChoice`, use one private
enum with a parameter for the payload:

```yom
enum Choice[T]:
    Empty
    Value(T)

fn main():
    let number = Choice.Value(42)
    let text: Choice[string] = Choice.Empty
    match number:
        case Choice.Empty:
            print(0)
        case Choice.Value(n):
            print(n)
```

`Choice.Value(42)` supplies `int`. `Choice.Empty` supplies no type
information, so write the type on the binding when the surrounding code
cannot supply it. For example, `first(Choice.Empty, Choice.Value(7))`
needs no annotation if `first[T]` takes two values of the same type.
Inside a generic function, the declared result can provide the same
context. For example, one helper covers both numbers and owned strings:

```yom
fn choose[T](take item: T, keep: bool) -> Choice[T]:
    if keep:
        return Choice.Value(item)
    return Choice.Empty
```

Call `choose(move text, true)` to transfer ownership. Write the plain
payload `Choice.Value(item)` inside the helper. On the empty path the
helper drops the owned input.

A generic helper can also use `match` to read its enum input, for example:

```yom
fn unwrap_or[T](take value: Choice[T], take fallback: T) -> T:
    match value:
        case Choice.Empty:
            return fallback
        case Choice.Value(item):
            return item
```

Use `take` and `move` when the match needs ownership of a non-Copy enum.
Matching a borrowed enum is allowed when its concrete type is Copy, such
as `Choice[int]`, and rejected with `E2001` for `Choice[string]`.
Duplicate, missing, wrong-qualifier and non-exhaustive arms are rejected
even if the generic function has no callers.

Match arms use the same qualifier as construction. The
whole enum copies only if **every** possible payload copies. For example,
matching `text` consumes it even when it holds `Empty`. If a function
needs to consume a caller's `Choice[string]`, declare `take` and pass
`move text`. User enums named
`Option` or `Result` shadow the built-ins and retain their own identity.

Compiler `Option[T]` and `Result[T, E]` work the same way in generic
parameters, results, constructors and `match`:

```yom
fn wrap[T](take x: T) -> Option[T]:
    return Option.Some(x)

fn unwrap_or[T](take x: Option[T], take fallback: T) -> T:
    match x:
        case Option.Some(v):
            return v
        case Option.None:
            return fallback
```

`Option.None`, `Result.Ok` and `Result.Err` use the expected type from a
binding annotation, a return type, or a call argument whose type is already
known. For example, `Result.Ok(x)` inside a function returning
`Result[T, string]` needs no annotation on the call. If that context cannot
determine the type, add an annotation such as
`let empty: Option[T] = Option.None`. Generic struct fields and variant
payloads in this subset still accept only type parameters or primitives.
A user enum named `Option` or `Result` is never confused with the compiler
type.

Private generic functions can also omit the return type. Use a bare
`return` for an early exit or let the body finish. Both paths check
postconditions. For example, instead of returning a dummy integer to
signal completion, call `report` as a statement:

```yom
fn report[T](item: T, count: int):
    requires count >= 0
    if count == 0:
        return
    print(count)
```

Here `count` has a known printable type. Printing `item` needs a `Display`
bound (`[T: Display]`); a concrete receiver with `Display` also provides
`.to_text()`.

Private module functions can return one parameter directly. Parameters
and results can use declared type parameters and concrete primitives. For example:

```yom
fn identity[T](x: T) -> T:
    return x

fn transfer[T](take x: T) -> T:
    return x

fn main():
    let n: u8 = identity(7)
    print(identity(n))
    let text = "owned"
    let result_text = transfer(move text)
    print(result_text)
```

The two `identity` calls share one `u8` function. Returning a move-only
value requires ownership: use `take` and pass `move` as in `transfer`.
The compiler checks the returned parameter's symbolic type before considering
calls. It reserves one target per declaration and ordered type tuple, then
substitutes concrete types after module merge. The limit is 4,096 distinct
instances per program across user functions, structs and enums, and
64 active expansions. A recursive call to an
already reserved instance reuses it even at the limit. This bounds compiler
work, not runtime recursion. All emitted bodies pass through ordinary MIR
lowering, ownership checking and verification.

Instead of repeating a helper's body (`return x`), a private generic
function can now forward its parameters to a generic helper:

```yom
fn wrap[T](x: T) -> T:
    return identity(x)
```

The helper may be declared later. Helper parameters may use read, `mut` or
`take` modes; the call uses the same modifiers and overlap rules as a
concrete call. The ordinary call spelling infers `T`; `identity[T](x)` is
also valid. A wrapper declaring a different result slot `U` cannot return
`identity(x)` when `x` has type `T`, even if all current callers happen to
use `int` for both.

When a read-only generic helper accepts a value of any type and returns
a fixed type such as `int`, a wrapper can pass `Option.Some(x)` directly.
This infers `Option[T]` for the helper. Constructing the option stores
`x`, so a move-only payload must be owned by the wrapper.

In a recursive call, `grow(x)` reuses the existing specialization, but
`grow(Option.Some(x))` asks for `Option[T]`, then `Option[Option[T]]`,
and so on. The compiler reports `E2032` before expanding level 65.
Pass the same type on each recursive call to avoid that growth.

Instead of `let y = identity(x)` followed by `return identity(y)`, a
wrapper can write `return identity(identity(x))`. Each call keeps its
own result type and contract checks. In `first(identity(1), n)` with
`first[T](a: T, b: T) -> T` and `n: u8`, the literal is checked as `u8`.
Writing `identity[u8](1)` is also valid. Arguments still run once, left
to right, regardless of where the compiler finds the type information.

Instead of writing a separate selection function for each type, use
ordinary branches and return a parameter on each path:

```yom
fn choose[T](take a: T, take b: T, first: bool) -> T:
    if first:
        return a
    return b
```

`choose(move a, move b, false)` transfers **both** owned inputs. It returns
the second and drops the first. Nested `if`/`else`, `assert` and early
returns use the same spelling as in concrete functions. A `while` loop can
use `break`, `continue` and loop invariants. For example, a loop that
increments `i` can check `invariant i >= 0` on every entry, including
after `continue`. An `if`, `while` or `assert` can call a read-only
generic helper that returns `bool` directly, as in `while below(x, i):`.
Each evaluation runs the helper's contract checks. Moving an owned input
on one iteration makes it unavailable on the next unless it has been
replaced. Conditions and
computed return expressions currently use concrete primitive types. The
checker verifies every branch before specialization, even in an unused
function. An early return still runs the function's postconditions.

Each branch can also return a generic call. For example:

```yom
fn walk[T](x: T, n: int) -> T:
    requires n >= 0
    if n == 0:
        return x
    let remaining = n - 1
    return walk(x, remaining)
```

`walk(7, 5)` reuses one `walk[int]` specialization. The counter changes
at runtime; it is a value, not a type argument.

Generic bodies can use initialized `let` and `var` bindings for concrete
primitive expressions. Each specialization has its own local bindings.
As in concrete functions, use `var` for a local that will be reassigned.

The initializer can also be a parameter or local of type `T`. For example:

```yom
fn select[T](take x: T, take y: T, replace: bool) -> T:
    var item = x
    if replace:
        item = y
    let saved: T = item
    return saved
```

`item` has type `T` even without an annotation. For `string`, initializing
`item` moves `x`; using `x` again would be an ownership error. An `int`
can be copied. A binding of type `T` cannot receive a different type
parameter `U`, even if one call happens to use `int` for both.

A generic call can initialize a binding or supply
a new value for a mutable binding. For example, `let next: T = walk(x, n)`
stores the result of one call. The callee's contracts run at that call,
before the caller uses `next`.

To replace a caller's value, pass the destination as `mut` and transfer
the replacement with `move`. The same spelling works inside a generic
helper:

```yom
fn replace[T](mut dst: T, take src: T):
    dst = src

fn relay[T](mut dst: T, take src: T):
    replace(mut dst, move src)
```

`replace(dst, src)` would pass two reads. With the explicit modifiers,
the caller sees the new `dst` and `src` is consumed, even for `int`.
Keep the arguments distinct: `replace(mut x, move x)` would transfer
the very binding being updated.

For a calculation on known types, reuse an ordinary helper. For example,
`return step(n) + 1` can call a same-module `fn step(n: int) -> int`
from a generic body. Its contracts run at the call. A helper that prints
can run in the body, but cannot be used in a contract or invariant.

Generic functions can use ordinary `requires` and `ensures` on values of
known primitive type. For example, instead of duplicating the same check
for every type of item, keep the check on its concrete quantity:

```yom
fn checked_quantity[T](item: T, quantity: int) -> int:
    requires quantity >= 0
    ensures result == old(quantity)
    return quantity
```

No extra call syntax is needed: `checked_quantity(true, 3)` infers `T`.
If the quantity is already a fixed field on a generic struct, check it
directly instead of passing it separately:

```yom
struct Batch[T]:
    item: T
    quantity: int

fn keep[T](take batch: Batch[T]) -> Batch[T]:
    requires batch.quantity >= 0
    ensures result.quantity == old(batch.quantity)
    return batch
```

`old(batch.quantity)` captures the integer at entry, even when the
batch contains an owned string. It does not copy the batch.
The usual purity and `bool` rules apply, including checked predicate helpers.
Failures point to the original clause and function. A predicate using
`item > 0` cannot assume that every `T` supports ordering, even when the
only caller passes an integer. Predicates using unconstrained values and guarded
outcome clauses remain gated in this slice.

Other generic bodies, public templates and generic `main` still produce
`E2032` even if unused.

### Trait declarations (P4.04, in progress)

Declare a trait with method signatures only; signatures have no body and no
trailing colon:

```yom
trait Shape:
    fn area(self) -> float
    fn rename(mut self, name: string) -> string
        requires name != ""
        ensures result != ""
```

`pub trait` is accepted, and traits can take type parameters and extend
other traits:

```yom
trait Named:
    fn name(self) -> string

trait Fingerprint extends Named + Equatable:
    fn fingerprint(self, weight: int) -> int
        requires weight >= 0
```

`Self` denotes the implementing type inside a trait signature. `Self` is a
compiler-known type name and cannot be declared as a struct, resource, enum or
type parameter (`E2023`). Supertrait
cycles, unknown supertraits, duplicate methods, missing receivers and
conflicting inherited signatures are rejected with `E2028`; wrong supertrait
type argument counts are `E2032`. Trait contract predicates are type-checked
for every implementation; see Trait contracts below. The compiler-known
protocol names (`Copy`, `Clone`,
`Transfer`, `ShareSafe`, `Equatable`, `Hashable`, `Ordered`, `Iterator`,
`Display`) are reserved in the type namespace, while they may be named as
supertraits.

### Trait implementations (P4.05, in progress)

Implement a trait for a concrete struct with `impl Trait for Type:`. The block
defines exactly the trait's method set:

```yom
trait Shape:
    fn area(self) -> int
    fn bump(mut self, delta: int) -> int

struct Circle:
    radius: int

impl Shape for Circle:
    fn area(self) -> int:
        return self.radius * self.radius
    fn bump(mut self, delta: int) -> int:
        self.radius = self.radius + delta
        return self.radius

fn main():
    var c = Circle { radius: 3 }
    print(c.area())
    print(c.bump(2))
```

`c.area()` and `c.bump(2)` resolve to the trait implementation methods and run
through the ordinary MIR path. `Self` may be used anywhere in trait or
implementation signatures, including nested generic types such as
`Pair[Self, int]`, and trait arguments may use `Self` (`impl Trait[Self] for S`).
Generic traits with concrete type arguments (for example
`impl Convert[int] for Counter:`) and receiver/mode/return-type matching are
supported. Missing, extra or mismatched methods, duplicate implementations,
inherent method name collisions, unknown traits, and missing supertrait
implementations are `E2029`. Two trait implementations providing the same
method name for one type make the call ambiguous (`E2031`).

Local traits can also be implemented for primitives and concrete user enums.
For example, instead of wrapping an integer in a struct just to call
`points(Wrapped { value: n })`, implement `Score` directly and call `points(n)`:

```yom
trait Score:
    fn score(self) -> int

impl Score for int:
    fn score(self) -> int:
        return self + 1

fn points[T: Score](x: T) -> int:
    return x.score()
```

`n.score()` selects the same method. Other integer widths need their own
implementation. Resource targets, sealed owners (`Arguments`, `ProcessOutput`,
`JsonValue`, `Child`), compiler-known enums (including `Option[T]` and
`Result[T, E]`) and generic enum specializations are rejected (`E2029` or
`E2032`). Invalid target spellings such as `void` or bare `Option`/`Result`
are rejected first with `E2006`. Protocol trait implementations follow the
rules below.

### Generic bounds (P4.06, in progress)

Type parameters may list trait bounds:

```yom
trait Shape:
    fn area(self) -> int

struct Circle:
    radius: int

impl Shape for Circle:
    fn area(self) -> int:
        return self.radius * self.radius

fn measure[T: Shape](x: T) -> int:
    return 1

fn main():
    let c = Circle { radius: 3 }
    print(measure(c))
```

Multiple bounds use `+`, for example `fn describe[T: Shape + Named](x: T) -> int:`.
Bounds may also name a generic trait instantiation such as `[T: Convert[int]]`.
Calls check every bound after type inference; a missing implementation is
`E2030` at the call. Unknown bound traits and wrong trait argument counts are
`E2032`. Generic template bodies are checked statically before specialization:
a call to a bounded function must be justified by concrete argument types or by
the caller's declared bounds, including transitive supertraits and substituted
trait arguments. This also validates unused generic functions. Bounds declared
on a trait's type parameters (`trait Convert[T: Shape]`) are checked at every
`impl Convert[...]` header.

Inside trait signatures `Self` denotes the implementing type, including in
trait parameter bounds (`T: Base[Self]`) and supertrait arguments
(`extends Base[Option[Self]]`). Using `Self` in bounds on an ordinary
function, struct or enum is rejected at declaration time with `E2006`.
Bounds on generic structs and enums are checked when a concrete type
application or construction is resolved, and statically in generic function
signatures, trait method signatures and local annotations (`struct Box[T: Shape]`
accepts `Box[Circle]` and rejects `Box[Plain]` with `E2030`). Protocol bounds
are checked against primitive conformance and protocol implementations; a
missing capability reports `E2030`. Static proofs match
declared bounds structurally; they do not yet derive a bound on a trait
argument from a bound on the containing trait, so forwarding such a requirement
may conservatively report `E2030`.

When a generic bound names a trait instantiation such as `U: Convert[int]`,
the instantiated trait's non-`Self` parameter bounds are checked through the
same proof rules. `Self`-dependent parameter bounds are enforced at concrete
implementation headers against the actual implementing type and are
conservatively skipped during generic bound entailment.

A bounded type parameter can call methods supplied by its bounds (including
inherited supertrait methods). For example, inside
`fn measure[T: Shape](x: T) -> int:`, write `return x.area()`. Receiver
mutability (`mut self` requires a `mut` parameter or `var` local), argument
modes and types, return types, ambiguity across distinct bound declarations
(`E2031`), and missing bounds (`E2030`) are checked before specialization.
Each concrete specialization resolves the call to the concrete trait
implementation method during monomorphization. Protocol trait methods follow
the same bound-driven and concrete call rules using their compiler-provided
declarations and primitive or explicit implementations.

### Generic implementations (P4.06, in progress)

Without a `Shape` implementation for `Box`, callers must reach inside it:
`measure(boxed.value)`. To let callers write `measure(boxed)` or `boxed.area()`,
declare when the box itself implements `Shape`:

```yom
struct Box[T]:
    value: T

impl[T: Shape] Shape for Box[T]:
    fn area(self) -> int:
        return self.value.area()
```

The bound belongs on `impl`, so `Box[int]` can still store an integer.
Only a box whose element implements `Shape` gets this method. Each
implementation parameter must occur in the target struct. The compiler
checks the method body even if no call uses it, then specializes it like
a private generic function, preserving receiver mode and invariant checks.

A concrete target such as `impl Shape for Box[Circle]:` is also valid on
its own. It overlaps the generic implementation above (`E2029`), even
if `Circle` does not currently implement `Shape`. The compiler compares
the target and trait arguments together, using the same substitution
for repeated parameters. Bounds never make overlapping headers disjoint.

### Trait contracts (P4.19–P4.20)

A trait method may declare `requires` and `ensures` clauses using the same
contract language as ordinary functions:

```yom
trait Scored:
    fn score(self, bonus: int) -> int
        requires bonus >= 0
        ensures result >= bonus
        ensures result <= 100

struct Exam:
    correct: int

impl Scored for Exam:
    fn score(self, delta: int) -> int:
        ensures result >= 10
        return self.correct + delta
```

Trait declarations are type-checked in their universal declaration context:
only concrete scalar parameters, concrete results, and fixed fields may be
used, so every implementation can satisfy the predicate. Standard purity,
`bool`, `result`, `old(...)`, selector and `Result` rules apply. Invalid trait
predicates report the usual contract errors (`E2012`, `E2013`, `E2019`,
`E2027`) or `E2032` when a predicate depends on a generic or `Self` value.

Every implementation's effective contract is constructed before
specialization:

1. the trait's substituted `requires` clauses,
2. the trait's substituted `ensures` clauses,
3. additive `ensures` clauses written on the implementation.

Trait clauses are compared structurally to implementation clauses after
mapping parameters by position, preserving resolved identities, operand order,
literal values, projections, `old`, `result` and selectors. A matching
implementation clause adds no duplicate check or capture; the inherited clause
keeps its original trait span and order. A nonmatching or added `requires` is
rejected with `E2029` because it strengthens the precondition. A nonmatching
`ensures` is accepted as an additional postcondition; inherited postconditions
remain enforced, so an implementation cannot remove or weaken them.

The effective clauses are lowered into the concrete implementation's MIR, so
direct calls, generic bound calls and cross-package calls all run the same
checks exactly once. Failures keep the trait clause source span while naming
the concrete implementation function, such as `Exam.score`.

### Protocol traits (Stage 4)

Compiler-known protocol traits reuse ordinary trait declarations, bounds,
coherence and static dispatch:

- `Equatable`: `fn equals(self, other: Self) -> bool`
- `Hashable extends Equatable`: `fn hash(self) -> int`
- `Ordered extends Equatable`: `fn less_than(self, other: Self) -> bool`
- `Iterator[T]`: `fn next(mut self) -> Option[T]`
- `Display`: `fn to_text(self) -> string`

`Copy` and `Clone` are compiler-derived markers; manual `impl Copy` or
`impl Clone` is rejected (`E2029`). The other protocol traits may be
implemented explicitly for local user structs, enums and generic structs
with the trait's exact method signatures; `Hashable` and `Ordered`
implementations require an `Equatable` implementation for the same type.
Primitive `Hashable` methods compute deterministic content-based hashes:
integer widths hash their widened raw 64-bit value (signed widths
sign-extended, unsigned widths zero-extended), `bool` hashes `0`/`1`, and
`string` hashes its UTF-8 bytes with FNV-1a 64-bit (offset basis
`14695981039346656037`, prime `1099511628211`). Equal values therefore have
equal hashes, collisions remain legal, and collection tables do not collapse
all primitive keys onto one hash. Floats remain excluded from `Hashable`.
Protocol traits cannot be manually implemented for primitives (package
locality), whose conformance is compiler-provided:

| Type | Equatable | Hashable | Ordered | Display |
|---|---|---|---|---|
| `int` and all integer widths | Yes | Yes | Yes | Yes |
| `string` | Yes | Yes | Yes (byte order) | Yes |
| `bool` | Yes | Yes | No | Yes |
| `float`, `f32`, `f64` | No | No | No | Yes |

For two concrete `string` operands, `<`, `<=`, `>` and `>=` return `bool`
using the same counted UTF-8 byte order as `string.less_than`
([ADR-042](ADR-042.md)). Each operand is evaluated once, left to right,
without consuming either string. Mixed types remain `E2005`; ordering
two `bool` values remains `E2007`. An `Ordered` bound or implementation
does not enable operator overloading: generic code still uses `a.less_than(b)`.

`Copy` and `Clone` bounds follow existing compiler copyability and
cloneability (resources and `Child` remain non-cloneable). Protocol methods
are usable on concrete receivers (`1.equals(1)`, `"a".less_than("b")`) and
through generic bounds (`[T: Display]`, `[I: Iterator[int]]`); inherited
methods from protocol supertraits are available through the derived bound.
`Display` extends `print` and `to_string` with no implicit conversion:
primitive values format canonically (`int` widths decimal, `bool` true/false,
`string` cloned, floats `%g`), and user `Display` values call `to_text` once
per `print`/`to_string` call without consuming the receiver. Contract
purity still rejects these calls inside predicates.

### Generic collections (Stage 5; ADR-040)

`List[T]`, `Map[K, V]` and `Set[T]` are compiler-known generic owned handle
types, available without an import and reserved against user declarations.
They are not user structs or trait objects; operations are compiler-known
collection operations lowered explicitly through HIR/MIR.

```yom
var xs: List[int] = List[int]()
var counts: Map[string, int] = Map[string, int]()
var names: Set[string] = Set[string]()
```

Constructors take no arguments. Type arguments may be given explicitly or
come from an expected collection type (`let xs: List[int] = List()`). In a
generic body, the collection and its type arguments may be symbolic
(`List[T]()`, `Map[K, V]()`), with the same inference, forwarding,
monomorphization and diagnostics as other generic nominals. `Map` and `Set`
require `Hashable` for their key/element type; `List` has no element bound.
Resource types cannot be stored in a collection; nested collections are
allowed.

| Collection | Operations |
|---|---|
| `List[T]` | `len`, `is_empty`, `clear`, `push`, `pop -> Option[T]`, `remove_at(index) -> Option[T]`, `insert(index, value) -> bool`, `get_copy(index) -> Option[T]` (`T: Copy`), `set_copy(index, value) -> bool` (`T: Copy`), `contains(value) -> bool` (`T: Equatable`) |
| `Map[K, V]` | `len`, `is_empty`, `clear`, `insert(key, value) -> Option[V]` (old value), `remove(key) -> Option[V]`, `contains_key(key) -> bool`, `get_copy(key) -> Option[V]` (`V: Copy`) |
| `Set[T]` | `len`, `is_empty`, `clear`, `insert(value) -> bool` (newly inserted), `remove(value) -> Option[T]`, `contains(value) -> bool` |

Collections are non-Copy owned handles; explicit `clone` deep-copies storage
and owned contents, and drop releases storage and contents exactly once.
`clear` drops contents while retaining capacity. Copy elements/keys/values
are passed as read arguments and cloned into storage; non-Copy ones require
explicit `move` ownership transfer. Returning operations (`pop`, `remove_at`,
`remove`) transfer the stored value out. An invalid `List.insert` index
returns `false` and still consumes/drops a moved value. Generic bodies use
`move` for storage arguments whose type is not statically proven Copy; per
specialization the checker uses read+clone for Copy slots and move for
non-Copy slots. `Map.insert` replaces an existing value and returns the old
value; key collisions never affect correctness.

### Iteration and scoped borrows (Stage 6; ADR-041)

A `for [mut] name in [move] source:` statement yields a loop binding whose
checked type is the source element/key/item type; no reference type is added
to `Type`. The source categories and modes are:

| Source | `for x in src` | `for mut x in src` | `for x in move src` |
|---|---|---|---|
| `a..b` (same integer primitive) | immutable owned Copy integer | `E2007` | `E2007` |
| `[T; N]` | read borrow, index order | exclusive borrow, index order | owned element, consumed |
| `List[T]` | read borrow, index order | exclusive borrow, index order | owned element, consumed |
| `Set[T]` | read borrow, table order | `E2007` (hash key) | owned key, consumed |
| `Map[K, V]` | read borrow of keys, table order | `E2007` (hash key) | owned key, consumed; value dropped when key taken |
| `Iterator[E]` value | `E2007` (use `move`) | `E2007` (use `move`) | owned `E` from repeated `next(mut it)` until `None` |

Range bounds must be concrete integer primitives; integer literals adapt
contextually (`0..end` with `end: u8` is `u8`) and mismatches are `E2005`.
`move` over a range is rejected (`E2007`). Read/mut borrowed sources must be a
stable binding or projection rooted at a local/parameter; a fresh temporary is
`E2007` unless consumed with `move`. Mutable iteration requires a mutable
lvalue source (`var` local or `mut` parameter/receiver), otherwise `E2004`.
Borrowed read/mut loops hold the loop-wide shared/exclusive borrow on the root
binding described in MEMORY_MODEL/LANGUAGE (`E2021` conflicts; `E2001` for
moving/escaping a borrowed binding; `E2004`/`E2010` for mutating a read view).
Copy bindings may be read and copied into owned locals; non-Copy borrowed
bindings need `clone(...)` to produce an owned value.

Generic templates check `For` symbolically using their declared collection
and `Iterator[E]` bounds: a collection/array loop records the symbolic item
type and monomorphizes per concrete item; a symbolic iterator loop resolves
`next` per specialization from the declared bound and emits concrete
`Iterator` impl calls. Missing `Iterator` bound is `E2030`; an ambiguous
multiple-item iterator is `E2031`; unsupported/malformed generic iteration is
`E2032`. For-loop invariants use the ordinary pure-predicate rules, run after
source acquisition/borrow entry, after each iteration's cleanup/write-back and
on exit, and may not refer to the loop binding (`E2002`; late placement
`E2020`). Module merging relocates loop bindings, invariants, bodies and
specialized source item/Option/next metadata.

### Cross-package types and traits (Stage 2b)

Public user structs, enums, traits, implementations and generic signatures
cross project module boundaries with module-qualified names, matching the
existing qualified function-call spelling:

```yom
import arithmetic

impl arithmetic.Shape for Square:
    fn area(self) -> int:
        return self.side * self.side

fn main():
    let p: arithmetic.Point = arithmetic.Point { x: 2, y: 3 }
    print(p.area())
    print(arithmetic.measure(p))
    let c = arithmetic.Color.Green
    match c:
        case arithmetic.Color.Red:
            print(0)
        case arithmetic.Color.Green:
            print(1)
```

Qualified names work in type annotations, bounds, `extends`, `impl` headers,
struct literals, enum constructors and `case` patterns. Private declarations
are `E2024` when referenced through a module, and public dependency signatures
cannot expose private types (`E2024`). Imported traits can be implemented for
local types, and local traits for imported types.

Implementations are available program-wide once their package is loaded, so a
generic function can use an implementation from any loaded project module even
when its caller does not import that trait. Concrete method calls still require
the trait to be in scope: either declared in the calling module or exported by
a directly imported module. Otherwise the method is not found (`E2010`).

An implementation must be in the same package as its trait or its implementing
type (`E2029`). Duplicate implementations and overlapping generic
implementations are detected across the whole project in deterministic module
order, with the earlier implementation linked as related evidence. Public
generic functions, structs and enums are checked and specialized in the merged
program; dependency tests are type-checked but not run by the entry module.
Imported project functions remain ineligible as checked predicate helpers,
just like bundled imports.

Bundled [argument bindings](ADR-029.md#one-call-contract) use ordinary
read, mut and take checking for trusted calls, including move diagnostics.
[ADR-030](ADR-030.md) adds the reserved sealed owner `JsonValue` (8-byte
handle slot, move-only, explicit clone, never array element) and the
compiler-provided Copy enum `JsonError` (tags 0–8; `int` payload for tags
0–5; size 16, align 8), with canonical round-trip and reviewed local module
transport.

[ADR-031](ADR-031.md) reserves `Child` as a sealed, move-only owner
with an 8-byte handle slot. It cannot be an array element. Neither a
child nor a value containing one can be copied or cloned: only one
owner can close the pipes and collect the exit status. Pass `mut child`
to pump it in place, or `move child` to a `take` parameter to hand off
ownership. Local modules can exchange `Child`, `Option[Child]` and
`Result[Child, ProcessError]` under the same rules.

Static nominal structs and enums; structural tuple types. Primitive bool, int (signed 64), i8/i16/i32/i64, u8/u16/u32/u64, usize (target width), f32/f64, float (f64), string, void. No implicit conversions except contextual literal typing; range check literals. Local inference from initializer, no whole-program inference. Definite initialization and all-path return checking mandatory. Copy types are scalars and aggregates whose fields are Copy; other values move by default, explicit clone for duplication. Shared[T] handles are implicitly retained on assignment; Weak[T] handles likewise. Generic functions monomorphized; explicit trait bounds, coherence: trait or implementing type must be local; no specialization initially. Option[T] = Some(T)|None; Result[T,E] = Ok(T)|Err(E). `Result[void,E]` uses Ok(). Traits Copy, Clone, Transfer, ShareSafe are compiler checked; unsafe foreign implementations require audit. No implicit boxing, dynamic dispatch or subtype inheritance. Generic layout and ABI are not stable across compiler versions.

Contract expressions are bool and pure; result and old have restricted scope and ownership rules per CONTRACTS.md. The one call form admitted in a predicate is a checked predicate helper (P3.19): a same-module ordinary free function with read-only `int`/`bool` parameters, a `bool` result, no contracts, and a body that is exactly one `return` of its parameters, `int`/`bool` literals, comparisons, `not`, `and` or `or`, type-checked under the normal rules — eligibility is by resolved symbol identity, computed before any predicate is checked, and applies in `requires`/`ensures`, structure/resource/loop invariants and selected defaults alike (arguments recursively checked; `old(...)` keeps `E2019`). All other calls — builtins (wording unchanged), methods, imports, constructions and ineligible user functions — remain `E2013`/`E2020` at the call span.

Buffer borrowing (P2.23, extended by P3.01): `buffer_push` mutates its first argument's contents, so it cannot target a buffer rooted in an ordinary read-only parameter or read-only `self` receiver (`INV-BORROW-1`); projections such as `holder.bytes` and indexed paths such as `holders[0].bytes` share the root's read-only borrow and report `E2004` (the code for assignment to an immutable binding). Reads through the same borrow, such as `buffer_len(b)` and `buffer_get(b, 0)`, remain allowed. An owned local buffer (`let b = buffer_new()`), an explicit `clone` of a borrowed buffer, `self.bytes` inside a `mut self` method, and a buffer rooted in a `mut` or `take` parameter may be pushed to. A protected invariant-bearing traversal still reports `E2018` instead of `E2004` for the same path (P2.22 precedence).

Parameter ownership modes (P3.01; ADR-005 `INV-BORROW-1`, `INV-MOVE-2`): an ordinary parameter `x: T` is a read borrow called `f(x)`; `mut x: T` is an exclusive borrow called `f(mut x)` whose final value is caller-visible on normal return; `take x: T` consumes the value called `f(move x)`, invalidating the caller's binding exactly once (Copy bindings included). The written mode must match the declared parameter at every function and method call: missing, extra or wrong modifiers report `E2010`, a `mut` argument through an immutable or read-only binding reports `E2004`, and moving out of a borrowed (read/`mut`) parameter or a partial move reports `E2001`. Only plain named bindings may carry an explicit mode in P3.01. Within one call, the receiver and arguments are simultaneous operands: a live exclusive operand (explicit `mut`/`move` or a mutating receiver) conflicts with any other access to the same root binding in that call — direct, wrapped in an expression, or as a nested read-only argument — in either order (`E2021`, whole-root alias unit); reads may repeat freely when no exclusive operand is live. Inside the callee a `mut` parameter is a mutable binding (assignment, fields, elements, `buffer_push`), while a `take` parameter is owned but immutable like a `let` — readable, movable, storable and returnable, dropped exactly once on normal exits after postconditions. Forwarding follows the same rules: a `mut` parameter may be passed on as `mut` or read, never moved; a `take` parameter may be moved onward or returned; a read parameter may only be read. A `mut self` receiver is distinct from an ordinary `mut` parameter (ADR-009): it may be the receiver of further mutating method calls, but forwarding it as an explicit `mut` argument is rejected (`E2004`). Completed scalar reads are snapshotted at their evaluation point, while still-live handle, `mut`, or receiver operands conflict with later nested effects on the same root (`E2021`).

Enums (P3.06; ADR-012): the checked type is the nominal `Type::Enum(SymbolId)`, resolved from the enum declaration like `Type::Struct`. Payload types use the existing type grammar (unknown payload types and `void` payloads keep `E2006`); duplicate payload types are allowed as distinct positional fields. Discriminants are `u32` values: implicit values start at `0` and increment by one from the previous variant, explicit values are checked against `0..=4294967295`, and duplicates, out-of-range explicit values and implicit overflow report `E2022` (with the exact messages in ADR-012); duplicate variant names are `E2022`, duplicate enum declarations keep `E2003`. Construction `Enum.Variant`/`Enum.Variant(args...)` checks the variant (`E2022` when unknown), arity (`E2010`) and positional payload types (`E2005`); using the enum name as a value or call is `E2010`, and member access, equality and `print` on enum values remain `E2007`/`E2010`. Layout is a 4-byte tag at offset 0 plus an aligned payload union: `payload_offset = align_up(4, max(1, maximum payload alignment))`, fields use the physical slot rules (scalars keep size/alignment; string, buffer, struct, array and enum fields are 8-byte handles), total alignment is `max(4, maximum payload alignment)` and total size is `align_up(payload_offset + payload_size, alignment)`, bounded by `MAX_AGGREGATE_BYTES` with checked arithmetic. Recursive by-value cycles across structs and enums are rejected. An enum is Copy exactly when every payload field of every variant is Copy (unit-only enums are Copy); read/`mut`/`take` modes and struct-field nesting apply unchanged. Enum array elements remain deferred: `[Color; 2]`, `[Color.Red, Color.Green]` and `[Color.Red; 2]` report `E2006`.

Pattern matching (P3.07; ADR-013): `match` is a statement over an enum-typed scrutinee (any other type is `E2005`). The scrutinee is evaluated once into a fresh temporary with `let`-initializer ownership: Copy enums copy (the source stays usable), owned non-Copy locals/`take` parameters/arm bindings move (a `var` may reinitialise afterwards), borrowed read/`mut` parameters and field/element projections of non-Copy enums are `E2001`, and fresh temporaries (calls, constructions, `clone(...)`) consume normally. Arms must cover every variant of the scrutinee's enum exactly once under that enum's own qualifier — missing, repeated, wrong-enum and unknown variants are `E2022` with the variant named — and bind exactly the payload arity positionally (`E2010`); unit parentheses are optional and `_` is an ordinary binding name. Bindings are immutable arm-local locals typed from the payload in declaration order, scoped exactly to their arm suite (duplicate bindings or a same-name `let` in the suite are `E2003`, assignment is `E2004`). A match definitely returns when every arm does. Dispatch is on the stored `u32` discriminant, never a declaration index, and the whole temporary transfers atomically into the bindings with no partial moves or implicit non-Copy cloning.

Concrete `Option` specializations (P3.08; ADR-016): `Option[T]` is a compiler-known type constructor, not general generics. The checker interns one nominal enum specialization per distinct canonical payload type per compilation (including nested applications such as `Option[Option[int]]`), with variants `None` (tag 0) and `Some(T)` (tag 1), an unforgeable synthetic symbol allocated past the module's resolution table, and the readable name `Option[T]` for diagnostics. Layout, tag dispatch, copyability, clone and active-drop follow ADR-012 exactly (Copy exactly when the payload is Copy); matching follows ADR-013, including consuming a non-Copy option even when it is `None` and rejecting consumption through borrowed parameters or projections (`E2001`). Type applications are accepted only for the fallback name `Option` with exactly one non-`void` storable payload argument; bare `Option`, `Option[]`, multi-argument applications, applications of any other name except `Result[T, E]` (P3.09, below), unresolved payloads and recursive payload layouts are `E2006` (layout cycles through user structs report `E2017`, through user enums `E2022`, as before). Array elements keep their existing restriction, so `[Option[int]; 2]` is `E2006` while an array may be a payload (`Option[[int; 2]]`). An existing module-level struct or enum named `Option` shadows the fallback in type position (a decorated use `Option[int]` beside it is `E2006`, and the plain name keeps the user type), and any resolved lexical binding named `Option` shadows it in expression and pattern positions; user members are never reinterpreted. Construction is `Option.Some(expr)` (inferred from its single payload argument, `E2010` on wrong arity, `E2005` on payload mismatch against an expected specialization, plain-value arguments only) and `Option.None`/`Option.None()` (requires a concrete expected `Option[T]` supplied by an annotated binding, assignment, return, call argument, field initializer or enclosing constructor expectation; absence is `E2006` with annotation guidance). Unknown option variants are `E2022`. No implicit wrapping/unwrapping, sentinel values, `?` or user generic declarations are introduced.

Concrete `Result` specializations (P3.09; ADR-016): `Result[T, E]` uses the same compiler-known machinery, interning one nominal enum specialization per distinct canonical ordered payload pair (including nested applications such as `Result[Option[int], string]` and `Option[Result[int, int]]`), with a synthetic symbol past the resolution table, the readable name `Result[T, E]`, and variants `Ok` (tag 0) and `Err` (tag 1); the pair is order-sensitive and distinct from every `Option[T]` and user enum. Only `T` may be `void`: then `Ok` is a unit variant with no payload fields (bare `Result.Ok` and `Result.Ok()` are the same value), while a `void` error payload, bare `Result`, `Result[]`, any argument count other than two, unresolved payloads, enum array elements (`[Result[int, int]; 2]`) and recursive payload layouts are `E2006` (layout cycles through user structs report `E2017`, through user enums `E2022`, as for `Option`). Layout, tag dispatch, clone and active-payload drop follow ADR-012; a result is Copy exactly when every actual payload is Copy regardless of the active variant (a unit `Ok` contributes none), so `Result[int, string]` holding an `Ok` is still non-Copy, matching consumes the whole owned value, and borrowed-parameter/projection consumption and reuse after a move are `E2001`. Unlike `Option.Some`, neither constructor infers the other side: both `Result.Ok(...)` and `Result.Err(...)` require a concrete expected `Result[T, E]` supplied by an annotated binding, assignment, return, call argument, field initializer or enclosing constructor expectation, and absence is `E2006` with annotation guidance — no error type is assumed, nothing is inferred from later uses, and there is no implicit error conversion. With a context, constructor arity (one argument, except zero for a `void` success) and explicit `mut`/`move` payload arguments are `E2010`, payload mismatches on either side are `E2005`, and unknown construction or pattern variants and non-exhaustive matches are `E2022`. An existing module-level struct or enum named `Result` shadows the fallback in type position (a decorated use `Result[T, E]` beside it is `E2006`, and the plain name keeps the user type), and any resolved lexical binding named `Result` shadows it in expression and pattern positions; lowercase contract `result` is unaffected. No implicit unwrapping/conversion, general generics, erased payload
or new ABI is introduced (`?` propagation is P3.10, below).

Propagation (P3.10; ADR-018): postfix `?` on an independently typed
`Result[T, E]` operand has the success type `T` (possibly `void`) and
is valid only directly inside a function whose checked return type is
some `Result[U, E]` with the *same canonical error type* `E` (success
types may differ). `Option[T]`, user enums (including same-shaped
lookalikes) and all other operand types, a non-`Result` or `void`
enclosing context (tests, field defaults), and an error-type mismatch
are `E2005`; the failure message names the operand and return types.
The operand is inferred with no expected type, so a constructor
operand without context keeps its `E2006` and `?` never invents one.
Consumption mirrors `match` (ADR-013): a Copy result copies (the
source stays usable), an owned non-Copy result moves into the
propagation, and borrowed read/`mut` parameters or field/element
projections of a non-Copy result are `E2001` (reuse after a move is
`E2001` from ownership validation). Propagation inside `requires`/
`ensures` predicates is impure `E2013` (structure/loop invariants
`E2020`, including a `?` selected through a field default in a
predicate), and inside `old(...)` remains `E2019`. A `void` success
may be discarded by an expression statement only; storing or passing
it follows the ordinary void-value mismatches (`E2005`).

Mandatory handling (P3.30; ADR-019): `discard_result` is a shadowable
fallback builtin with the type `discard_result(Result[T, E]) -> void`
for any concrete `T` (including `void`). Resolution follows the
fallback-builtin rule: only a use with no visible user declaration
resolves to the builtin symbol, and later stages dispatch by that
identity, so a user `discard_result` is checked against its own
signature and confers no acknowledgement. The argument is typed with
no expected type (no constructor context is invented), must be one
plain-read argument (`mut`/`move` modes and wrong arity are `E2010`),
and must be the compiler-known `Result[T, E]` specialization — every
other type, including `Option[T]` and lookalike enums, is `E2005`.
Its `void` result follows the ordinary void rules, so binding it or
propagating it with `?` is `E2005`. As an ordinary call it is impure
in `requires`/`ensures` predicates (`E2013`), structure/loop
invariants (`E2020`), field defaults selected by a predicate
(`E2013`/`E2020` at the default call), and `old(...)` (`E2019`).
Losing a `Result` outcome without handling is not a type error: it
is the separate post-ownership MIR obligation pass (`E2025`, see
LANGUAGE.md), keyed on compiler `Result` identity, never spelling,
including per-parameter replacement summaries for direct `mut`
`Result` arguments (a `mut` borrow alone changes no caller type or
obligation).

Everyday fallback builtins (P3.22): `len` and `to_string` are not reserved names or keywords. Resolution first finds any visible user declaration (module function, struct, parameter or local); only an otherwise undefined use resolves to the compiler-provided builtin symbol, and later passes dispatch by that resolved identity. Typing is fixed-signature like the older builtins: `len` takes one plain read of a fixed-size array type `[T; N]` (any representable `N`, with the count taken from the argument's type) and returns `int`; any other argument type is `E2005` at the argument. Array element types keep their existing restriction to primitives and structs, unchanged by P3.22: a direct nested array type such as `[[int; 2]; 3]` is still rejected with `E2006` before `len` ever applies, so projected arrays are reached through struct fields (for example `len(holder.values)`), not nested array types. `to_string` takes one plain read of any `Display` value and returns a newly owned `string`; primitive values format canonically and user `Display` values call `to_text` once. A non-`Display` argument is `E2005` (`to_string` expects a `Display` value). Arity errors are `E2010` at the call and `mut`/`move` argument modifiers are `E2010` at the argument, as for `print`. A shadowed local or parameter named `len`/`to_string` is an ordinary non-callable binding (`E2010`), and a bare fallback name is not a value (`E2010`). No implicit conversion is introduced: `len` on a `string` or `buffer` is rejected rather than aliasing `string_len`/`buffer_len`.

Built-in name protection (P3.25; ADR-014): `Primitive::from_name` is the single authority for built-in type spellings. A `struct` or `enum` declaration using any of those names (`bool`, the sized integers, `usize`, `f32`/`f64`/`float`, `string`, `buffer`, `void`) is rejected with `E2023` at the declaration name, advising a distinct type name; type *uses* keep resolving to the primitive. Fields, methods and locals with primitive names are unaffected. Unqualified declarations hiding built-in function names warn `W2001` once per declaration at resolution (see LANGUAGE.md); type checking then dispatches strictly by the resolved symbol's kind and identity, so a user `print`/`len`/`to_string`/`clone` is checked against its own signature and stays subject to contract purity.

Interactive input types (P3.23; ADR-020): `InputError` is a compiler-provided nominal unit enum synthesized in the checker on demand alongside `Option`/`Result` specialization metadata (variants `EndOfInput`/`Io`/`InvalidText`/`LineTooLong`/`InvalidInteger`/`Overflow`, tags 0–5, no payloads, `Copy`), available in type position everywhere without imports and reserved against struct/enum declarations with `E2023` before ordinary lookup (`InputError[...]` applications are `E2006`, enum array elements stay deferred). In value and pattern qualifiers a lexical binding wins over the fallback (including a function named `InputError`), and no fallback function is introduced for `read_line`, `parse_int`, `io` or `convert`, so none adds `W2001`. The only bundled signatures beyond primitives are the two reviewed shapes `read_line() -> Result[string, InputError]` (owned, non-Copy result) and `parse_int(text: string) -> Result[int, InputError]` (read-borrowed text, Copy result); exported signatures cross from exporter to importer only as canonical semantic descriptors (primitive parameters plus a primitive or `ResultOfInput` return) materialized with the importer's own interners before any use is checked, and the HIR merge keys compiler enums structurally by kind and recursively canonical payloads — never by exporter-local symbol number — allocating one fresh merged definition per missing key beyond the ordinary symbol ranges. The trusted private operations are dedicated resolved builtin targets bound only in their own bundled sources after lexical lookup: `__read_line() -> Result[string, InputError]` and `__byte_at(text: string, index: int) -> int` (both arguments default read mode; arity/mode failures are `E2010`, argument type failures `E2005`), with the same contract-purity rejections as every call and ordinary `E2025` handling for their outcomes.

P3.40 library signatures (ADR-027): per-function reviewed rows extend the bundled shapes beyond that P3.23 baseline. `std.option` may take the Copy `Option[int]` by read or consume `Option[string]` with `take`; `std.result` may take Copy `Result[int, InputError]` by read. Reviewed returns in named catalog functions may be `Option[int]`, `Option[string]` or checked-write `Result[int, InputError]`; unreviewed functions and shapes remain `E2024`. Canonical external descriptors carry the same concrete types across exporter/importer boundaries and materialize with the importer's interners. Additional capability-scoped private builtins (`__slice`, `__decode_utf8`, `__encode_utf8`, `__write_stdout`, `__write_stderr`, `__monotonic_ns`, `__unix_ns`) use the same resolved-identity binding, typing, arity/mode and contract-purity rules as `__read_line`/`__byte_at`.

Resources (P3.11; ADR-021): a `resource` declaration is a nominal struct kind whose checked metadata (`StructInfo::is_resource`, plus the resolved `close_symbol` of its validated hook) makes it always non-Copy — `is_copy_type` is false whatever the fields, so assignment, ordinary parameter passing and `take` keep their usual move/borrow meanings, only never an implicit copy. The declaration must carry exactly one private `fn close(mut self) -> void` with no extra parameters and no contract clauses: a missing hook is `E2026` at the type name, each invalid-hook defect is `E2026` at the hook name, a duplicate `close` is the existing duplicate-method `E2017` on the later name (the first hook is validated independently), and any explicit call resolving to the hook symbol — direct, recursive, or through a helper — is `E2026`, dispatched by identity so an ordinary struct's `close` and a user-defined `clone` keep their ordinary meanings while the builtin `clone` of a resource is `E2026`. Nested storage is rejected at the declaration that introduces it (`E2026` at the field/payload type, including through forward references): resource-typed struct fields (on ordinary structs and on resources), fixed-array elements, enum payloads including either `Option[T]` slot and either `Result[T, E]` slot — direct locals, parameters (all modes) and returns remain the supported positions. The same guard applies at inference-formed storage (inferred `Option.Some(t)`, array literals and repeats of resources, nested forms): it diagnoses `E2026` once at the element/payload (or at the annotation when one already carries the error, with `Error` recovery propagated so no second diagnostic cascades), interns no resource specialization, and never reaches MIR; a resource element against a non-resource expected element type remains the ordinary `E2005` mismatch. Every resource binding requires an initializer (`var t: Ticket` without one is `E2026` on the type annotation, zero-field types included; ordinary uninitialized `var` rules are unchanged), and replacing a whole resource owner through a `mut` parameter binding is `E2026` at the target (field mutation through the same borrow is ordinary; `self` replacement keeps `E2004`). Contract purity treats resource construction as an effect — `E2013` in `requires`/`ensures`, `E2020` in structure/loop invariants, including a resource literal selected through an omitted field's default — `old(...)` still rejects a whole resource with `E2019`, and a resource `invariant` clause enters the ordinary invariant machinery since P3.17 (`has_invariants` covers resources too): checked at complete construction, at ordinary method entry/exit, and at the entry of any function receiving an invariant-bearing parameter (ADR-028; `mut` parameters are also rechecked on normal exit and method return values are checked after `ensures`; enum payload stores check invariant-bearing payloads), but never in the hook, excluded by `close_symbol` identity in MIR, with protected mutation `E2018` outside the type's own methods and scalar `old(...)` projections of a resource parameter keeping the ordinary capture rules. Mandatory `Result` handling is unchanged inside hook bodies (`E2025`). Destructor validation (P3.15; ADR-024): a fallible hook signature is any non-`void` return — `int`, `Result[void, E]`, or any other type — and each of `pub`, a read or missing receiver, an extra parameter, any `requires`/`ensures` clause, and a fallible return is `E2026` at the hook name (a duplicate `close` is `E2017` at the later name, with the first hook still validated independently); a fallible operation inside a valid hook must be handled there (for example by an exhaustive `match` that prints the error code), losing it is `E2025`, and `?` cannot propagate it out of the void hook (`E2005`). Malformed MIR whose claimed hook returns non-`void`, whose struct/function hook identities do not correspond one-to-one, or that calls a hook explicitly (including from another hook) is `E9000` before execution, dispatched by resolved symbol rather than the `close` spelling, so an ordinary struct's `close` — `pub`, contract-bearing, or non-`void` — remains an ordinary callable method.

Scoped resources (P3.12; ADR-023): a `with name = expr:` statement requires `expr` to infer an owned direct resource type, exactly as an initialized local would — a resource literal, a call returning one (including through a `?` success payload), or a transfer from an ordinary owned name, `take` parameters included. A non-resource initializer is `E2026` at the initializer naming the proposed binding (suggesting `let name` for ordinary non-void values, and for `void` explaining that no resource is produced and suggesting calling it separately); acquisition from a read/`mut` parameter or receiver — `self` included — is `E2001` at the source name, suggesting using the borrowed source directly without `with`. When checking the initializer already emitted an error, or it inferred the error type, no acquisition diagnostic is added, so `clone(owner)`/`owner.close()` initializers keep only their original ADR-021 `E2026` even when the recovered type is `void`. The checker registers the resolved scoped symbol before checking the suite and applies one shared whole-owner check (by resolved identity, through parentheses and argument wrappers) at every transfer site: initialized bindings, assignment values and whole-owner targets (a self-assignment reports just the target), returns, nested `with` acquisition, and consuming `take` arguments — plain functions, methods and module calls, including nested calls, all through the single call-argument check; a mode mismatch keeps its single `E2010`. The binding is a mutable local (field updates, `mut` methods and checked `mut` loans are ordinary) whose whole replacement is `E2026` at the target. Rejected transfers never lower; valid scoped owners then follow the ordinary initialized-local ownership, drop and shared-return rules, so source reuse after acquisition transfer remains the ordinary ownership `E2001`, and an all-returning suite counts toward all-path return checking.
