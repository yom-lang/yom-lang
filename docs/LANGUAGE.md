# Language

## Source and execution
UTF-8 files use `.yom`; four spaces per indentation level, no tabs. Newline terminates statements except inside delimiters. `#` starts a comment. Identifiers initially ASCII letters, digits and underscore, not starting with a digit. Modules have explicit imports; no implicit global initialization with side effects. Entry point `fn main()` or `async fn main()`; return void or int exit status (0–255 on Linux). Evaluation order left to right; short circuit `and`, `or`. Integer overflow traps in all build modes unless explicit wrapping operation. Division by zero and invalid indexing trap. No implicit numeric narrowing or truthiness.

```yom
fn add(a: int, b: int) -> int:
    return a + b

fn main():
    let name = "Yom"
    var count = 0
    while count < 3:
        print(name)
        count += 1

test "addition":
    assert add(2, 3) == 5
```
`let` immutable, `var` mutable. Bare local assignment requires existing mutable binding. Shadowing in same scope forbidden. Functions require parameter and return annotations (omitted return means void). Blocks introduce scopes. `if/else`, `while`, `for x in iterable`, `break`, `continue`, `return`, `match` supported by phases. Match on closed enums must be exhaustive. Struct construction uses named fields; explicit initializers evaluate once, left to right as written, then only omitted fields' defaults evaluate once each in declaration order per construction, before the constructed value's invariants are checked (for example, `Example { d: mark(40), b: mark(20) }` prints `40`, `20`, then the omitted `a` and `c` defaults). No implicit null; Option and Result are tagged enums. `?` unwraps Ok or returns Err of compatible type; cleanup runs. `with` binds a uniquely owned resource and guarantees scope cleanup. `unsafe` marks operations requiring programmer proof, not disabling type checking. `parallel` is defined in CONCURRENCY. Public exports use `pub`. No implicit exceptions; panic aborts in initial releases. User-visible strings use UTF-8; indexing by byte is explicit, iteration yields Unicode scalar values. Interpolation, closures, generics and async are staged, not foundation features.

Native requires, ensures, invariant and assert follow CONTRACTS.md; contract violations follow the abort-only initial panic policy. A predicate may call a checked predicate helper (P3.19): a same-module function like `fn positive(x: int) -> bool: return x > 0` whose whole body is that one comparison return — so `requires positive(x)` replaces repeating `x > 0` — while every other call (builtins, methods, imports, or helpers with extra statements, arithmetic or effects) stays `E2013` in contracts and `E2020` in invariants.

## Explicit integer conversions (ADR-043)

Import `std.convert`. Use `to_T` when **every** value of the source
type fits in `T`. Otherwise use `try_T` and handle the `Result` with
`match` or `?`. Both operations read the argument once and leave the
original available. There is no implicit cast.

Before, widening a byte by counting meant writing a loop:

```yom
var number = 0
var current: u8 = 0
while current < byte:
    current += 1
    number += 1
```

After, the destination is visible at the call:

```yom
import std.convert

fn main():
    let byte: u8 = 255
    let number = convert.to_int(byte)
    print(number)
    match convert.try_u8(number):
        case Result.Ok(value):
            print(value)
        case Result.Err(error):
            print("Out of range")
```

The [example](../examples/integer_conversions.yom) prints `255` twice.
`convert.try_u8(-1)` and `convert.try_u8(256)` return
`Result.Err(ConversionError.OutOfRange)` instead of wrapping.
This uses existing import, call and result-handling rules, not new syntax.

## Exact conversions involving floats (ADR-047)

The same rule applies to `f32`, `f64` and `float`: `to_T` must work
exactly for every value of the source type. Otherwise use `try_T`.
For example, `convert.to_f32(byte)` is exact for every `u8`. An `int`
may lose precision, even if it is well within the range of `f32`.

Before, `convert.try_f32(16777217)` was not available. Now it returns
`Result.Err(FloatConversionError.Inexact)`. The [example](../examples/float_conversions.yom)
prints `Precision loss`. There is no implicit rounding. For a `u8`
destination, `0.5` is inexact but `-0.5` and `255.5` are out of range.
NaN and infinities produce `NonFinite` on checked conversions.

## String ordering

Where you previously wrote `a.less_than(b)` for two strings, you can now
write `a < b`. The operators `<`, `<=`, `>` and `>=` return `bool` and
leave both strings available for reuse.

```yom
fn main():
    print("apple" < "banana")  # true
    print("a" < "a\0")        # true
    print("a\0b" < "a\0c")    # true
```

Yom compares unsigned UTF-8 bytes from left to right, including zero bytes.
The first differing byte decides the order. If one string is a prefix of
the other, the shorter comes first. Equal strings satisfy `<=` and `>=`
but not `<` or `>`. There is no locale sorting, case folding or Unicode
normalization.

## Parameter ownership modes (P3.01)

Every parameter declares how the call borrows or takes its value, and the
call site spells the same mode explicitly for `mut` and `take`:

```yom
struct Account:
    balance: int

fn deposit(mut account: Account, amount: int):
    account.balance += amount

fn increment(mut n: int):
    n += 1

fn consume(take message: string):
    print(message)

fn main():
    var account = Account { balance: 100 }
    deposit(mut account, 50)
    print(account.balance)
    var n = 2
    increment(mut n)
    print(n)
    let message = "Yom"
    consume(move message)
```

This prints `150`, `3`, then `Yom`.

- `x: T` (ordinary) reads for the call (`f(x)`); the caller keeps the value.
  Copy scalars are passed by value.
- `mut x: T` is an exclusive borrow for the call (`f(mut x)`). Inside the
  callee the parameter is an assignable binding: fields, elements, buffer
  contents and the binding itself (`n = 5`, `n += 1`) may change, and the
  final value is visible to the caller on normal return. Replacing a
  handle value drops the old value exactly once. A `mut` argument must
  name a `var` binding or a `mut` parameter; anything else — including
  forwarding a `mut self` receiver — is rejected (`E2004`).
- `take x: T` owns the value (`f(move x)`). The caller's binding is
  invalidated exactly once — including Copy bindings — and may be
  reinitialised afterwards if it is a `var`. Inside the callee the value
  is owned: it may be read, moved onward, stored or returned, and it is
  dropped exactly once on every normal exit (after postconditions). Its
  binding is immutable like a `let`; move it into a mutable local first
  if it must be mutated (`var q = p` inside the callee).

Modes are checked against the callee signature at every call, functions
and methods alike, including forward calls and forwarding a parameter on
under its own mode. A missing, extra or wrong modifier is `E2010`; P3.01
supports only plain named bindings as explicit arguments, so partial
moves/borrows and arbitrary `move`/`mut` expressions are rejected
(`E2001`/`E2010`) rather than copied or aliased. Within one call, a
live exclusive operand (explicit `mut`/`move`, or a mutating receiver)
conflicts with any other access to the same root binding in that call —
directly, wrapped in an expression such as `x + 0`, or as a nested
read-only call argument such as `g(n)` — in either order (`E2021`);
reads may repeat freely when no exclusive operand is live. General
borrow lifetimes, partial moves and borrow escape analysis remain later
Phase 3 work (P3.02–P3.05).

Evaluation is left-to-right, and a completed scalar read keeps the value
it read: in `pair(n, bump(mut n))` the first argument is `1` and the
second is `2` (the read completes before the nested call runs). But an
operand that is still needed later — a handle, an explicit `mut`
argument, or a receiver — may not overlap a later nested call that
mutates or moves the same binding, and a wrapped read may not overlap a
direct exclusive operand in the same call (`pair(mut n, bump(mut n))`,
`pair(s, replace(mut s))`, `pair(mut x, x + 0)` are `E2021`); use
separate statements and store the nested result first. `mut self`
methods may change the
receiver's contents (including through fields and array elements) but
may never replace `self` itself, so forwarding it as `f(mut self)` is
rejected (`E2004`) — call a mutating method on it instead.

## Enums (P3.06)

An `enum` declaration (ADR-012) names a closed set of variants, each
with optional positional payload types and an optional explicit
discriminant:

```yom
enum Color:
    Red
    Green
    Blue

enum Shape:
    Circle(float)
    Rect(float, float)
    Empty

enum Status:
    Pending = 0
    Active = 2
    Done
```

Construct a variant as `Color.Red` (unit variants also accept
`Color.Red()`), `Shape.Circle(1.5)` or `Shape.Rect(2.0, 3.0)`. Payload
arguments are positional, evaluate left to right exactly once, and
have no defaults — like struct literal fields, each value is stored
before the next argument evaluates. Discriminants are unsigned 32-bit
values: the first variant defaults to `0`, each later implicit variant
is the previous discriminant plus one, and explicit values may have
gaps. Duplicate variants or discriminants, an explicit discriminant
above `4294967295`, and implicit overflow past it are `E2022`; a
negative or non-integer discriminant is `E1101`. An unknown variant is
`E2022`, the wrong number of payload arguments is `E2010`, and a
payload type mismatch is `E2005`.

Enum values are nominal heap handles like structs. An enum is Copy
exactly when every payload field of every variant is Copy (a unit-only
enum is Copy); otherwise values move by default and `clone(...)` makes
a deep copy. Read, `mut` and `take` parameter modes apply unchanged,
and enums nest in struct fields with the usual ownership rules. For
P3.06 there is deliberately no way to inspect a tag or extract a
payload in source, and no `match`, equality, printing or casts for
enums: pattern matching arrives in P3.07, and `Option`/`Result` build
on this foundation in P3.08–P3.09.

## Pattern matching (P3.07)

Before P3.07 a `Shape` could be constructed but its dimensions could
not be read: there was no source spelling that inspected a tag or
extracted a payload, and `if` cannot do either safely. `match` is that
one spelling (ADR-013):

```yom
fn area(s: Shape) -> float:
    match s:
        case Shape.Rect(w, h):
            return w * h
        case Shape.Circle(r):
            return 3.14 * r * r
        case Shape.Empty:
            return 0.0
```

`match` and `case` are reserved keywords. The scrutinee is evaluated
exactly once into a fresh value, as for `let tmp = expression`: a Copy
scrutinee leaves the source binding usable, while an owned non-Copy
value (a `var`/`let` local, an arm binding, or a `take` parameter)
moves — including when the selected variant is empty. A non-Copy
borrowed (read/`mut`) parameter or a field/element projection cannot
be consumed (`E2001`); take ownership (`take` parameter, passed with
`move` by the caller) or match `clone(...)` instead. There are no
partial moves and no implicit deep copies of non-Copy data: the whole
temporary is destructured into immutable, arm-local bindings in
payload order, with the ordinary scope and cleanup rules (bindings
drop on early returns, `break`/`continue` and loop exits; a `var`
scrutinee may be reinitialised after the match). Unit parentheses are
optional. `_` is an ordinary identifier, not a wildcard.

Every arm must name its variant with the exact enum qualifier, in any
order, exactly once: a missing, repeated, wrong-enum or unknown
variant is `E2022`, a wrong binding count is `E2010`, and matching a
non-enum value is `E2005`. A `match` definitely returns when every arm
does. There are no guards, wildcards, fallthrough, nested patterns,
expression forms or contract extensions. The one new rule a beginner
must learn is the exhaustiveness list itself — the compiler names the
missing variant so the fix stays local — and the constructor spelling
`Enum.Variant` is reused deliberately so no second variant vocabulary
is needed.

## Option: absence as a value (P3.08)

Before P3.08 a search that found nothing had to return `-1` and rely on
every caller remembering to check it; the invalid index itself remained
a perfectly usable `int`. With `Option` (ADR-016) absence is a variant,
and there is no value to extract from it:

```yom
fn show(value: Option[int]) -> int:
    match value:
        case Option.Some(n):
            return n
        case Option.None:
            return 0

fn main():
    let found = Option.Some(7)
    let missing: Option[int] = Option.None
    print(show(found))
    print(show(missing))
    print(show(found))
```

This prints `7`, `0`, then `7` again. The rules a reader needs are the
ones already learned for enums, plus the bracket payload spelling:

- `Option[T]` is a compiler-known concrete type, not general generics:
  write exactly one storable payload type (`Option[int]`,
  `Option[string]`, `Option[SomeStruct]`, even `Option[Option[int]]`).
  `Option` alone is not a type (`E2006`), `void` cannot be a payload
  (`E2006`), a payload that would recurse by value (`struct Node:
  next: Option[Node]`) is rejected like other layout cycles, and
  `[Option[int]; 2]` keeps the existing enum-array-element rejection
  (`E2006`). There are no implicit conversions in either direction:
  `Some` never wraps silently into other types and nothing unwraps an
  option except `match`.
- `Option.Some(expr)` needs no annotation: its type is inferred from
  the one argument (wrong argument count is `E2010`). `Option.None`
  carries no payload to infer from, so it needs a concrete expected
  `Option[T]` — an annotated binding, an assignment, a return, an
  ordinary call argument, a struct field initializer, or a `Some(...)`
  whose own expected type supplies the nested payload. Missing context
  is `E2006` and shows the annotated spelling as the fix. With an
  expected type present, a mismatched `Some` payload is `E2005` exactly
  like an enum payload. `Option.None()` is the same value as
  `Option.None`.
- Ownership follows the payload: `Option[T]` is Copy exactly when `T`
  is Copy, so the example above reuses `found` after `show(found)`.
  Matching a non-Copy option (for example `Option[string]`) consumes
  the whole owned value through a `take` parameter — including the
  `None` case — and a borrowed read/`mut` parameter or a field
  projection cannot be consumed (`E2001`); match `clone(...)` or take
  ownership instead. `clone(...)` deep-copies a non-Copy option.
  Patterns name the matched specialization: in `match` over an
  `Option[T]`, `case Option.Some(n):` binds the payload and
  `case Option.None:` covers absence; missing an arm is the usual
  exhaustive-match `E2022`.
- Nothing is reserved: an existing declaration named `Option` (enum,
  struct or function) or a local/parameter named `Option` takes lexical
  precedence and keeps its meaning — its members are never reinterpreted
  as options, and `Option[int]` next to a user `Option` type is `E2006`.
  `?` propagation arrives in P3.10 (below); user-written generic
  declarations are not part of this step.

## Result: success or reason as a value (P3.09)

Before `Result`, a failed calculation had to return a dummy number or a
separate success flag, and the reason for failure was lost. With
`Result` (ADR-016) both outcomes are variants of one value, and `match`
forces the caller to handle each:

```yom
fn quantity(n: int) -> Result[int, string]:
    if n < 0:
        return Result.Err("negative quantity")
    return Result.Ok(n)

fn main():
    match quantity(-1):
        case Result.Ok(n):
            print(n)
        case Result.Err(reason):
            print(reason)
```

This prints `negative quantity`. The rules extend the enum/`Option`
ones with one payload-order fact:

- `Result[T, E]` is a compiler-known concrete type, not general
  generics: write the success type first and the error type second,
  exactly two payload types (`Result[int, string]` versus
  `Result[string, int]` are different types). Only the success side may
  be `void` — `Result[void, string]` has a unit `Result.Ok()` success —
  while a `void` error, any other argument count and bare `Result` are
  `E2006`. Recursive layouts are rejected like other layout cycles, and
  `[Result[int, int]; 2]` keeps the enum-array-element rejection.
  Nothing is converted implicitly between the sides or into any other
  type: nothing unwraps implicitly (postfix `?` propagation is
  P3.10, below), and an explicit `Result.Err(...)` return
  is an ordinary return with the usual cleanup and postconditions.
- Both payload types must be known, so neither constructor works
  alone: `Result.Ok(7)` and `Result.Err("bad")` each need a concrete
  expected `Result[T, E]` from an annotated binding, an assignment, a
  return, an ordinary call argument, a struct field initializer or a
  nested constructor. The compiler never guesses the other side, never
  assumes an error type and never infers from later uses; missing
  context is `E2006` and shows the annotated spelling as the fix. With
  a context, a payload of the wrong type is `E2005`, the wrong number
  of constructor arguments (including `Ok(expr)` for a `void` success
  or `Ok()` for a payload success) is `E2010`, and an unknown variant
  is `E2022`.
- Ownership follows both payloads: a result is Copy exactly when every
  actual payload is Copy, regardless of which variant is active — a
  `Result[int, string]` holding `Ok(7)` is still non-Copy, matching it
  consumes the whole owned value, and reusing it afterwards is
  `E2001`. `Result[void, int]` is Copy and stays reusable. Matching a
  result through a borrowed read/`mut` parameter or a field projection
  of a non-Copy result is `E2001`; take ownership or match
  `clone(...)` instead. Only the active payload is cloned or dropped.
  Patterns name the matched specialization (`case Result.Ok(n):` /
  `case Result.Err(reason):`), and a missing arm is the usual
  exhaustive-match `E2022`.
- Nothing is reserved: an existing declaration named `Result` or a
  local/parameter named `Result` takes lexical precedence and keeps
  its meaning in type, expression and pattern positions (its members
  are never reinterpreted), and lowercase contract `result` is a
  different name and is unaffected.

## Error propagation: `?` (P3.10)

When the caller has no local recovery to perform, `match` repeats the
same two arms in every function. Postfix `?` (ADR-018) writes the one
rule directly — get the success value, or immediately return the
error:

```yom
fn increment(n: int) -> Result[int, string]:
    let value = quantity(n)?
    return Result.Ok(value + 1)
```

The `?` is visible at the call site as a possible exit; there are no
hidden exceptions. `quantity(-1)?` returns `Result.Err("negative
quantity")` from `increment` at once, after the ordinary cleanup and
postconditions; `quantity(6)?` yields `6` and execution continues.
Use `match` when the error needs handling or translation instead.

- Only the compiler-known `Result[T, E]` specialization propagates,
  and only with an exactly matching error type: a function returning
  `Result[U, E]` may propagate any `Result[T, E]` (success types may
  differ). `Option`, lookalike user enums and every other operand are
  `E2005`, as are a non-`Result` enclosing function, a mismatched
  error type and a test, field default or contract context. There is
  no error conversion and no implicit unwrapping anywhere else. The
  operand is typed on its own first, so `Result.Ok(7)?` without an
  annotation still needs its concrete expected type (`E2006`); `?`
  invents no constructor context.
- `?` joins the postfix chain: `value??` unwraps nested Results, and
  `value?.field` reads the success payload. The operand evaluates
  exactly once, left to right, and is consumed exactly like a `match`
  scrutinee — a Copy result stays reusable, an owned non-Copy result
  moves (borrowed parameters and field/element projections are
  `E2001`, reuse after the move is `E2001`), and the active payload
  transfers with no copying.
- On `Err`, no later argument, initializer, assignment or other
  pending effect of the enclosing expression runs (a skipped `and`/`or`
  operand cannot trigger a return either). Earlier temporaries and
  partially built aggregates are released safely — stored fields drop
  exactly once, unstored zeroed slots are never dropped — live locals
  drop in the usual scope order, and the error payload itself is
  transferred, never dropped. Cleanup and `ensures` then run exactly
  as for an explicit `return Result.Err(...)`; a failing postcondition
  is the usual contract abort, not a recoverable error.
- A `void` success (`Result[void, E]`) may be propagated as a
  statement (`perform()?`), never stored or passed as a value.

One new rule for a beginner is that `?` can leave the function from
the middle of an expression — the marker at the site is the warning,
and nothing after it on that path runs. The payoff is that the common
"return the error unchanged" case needs no repeated `match` arms and
no manual cleanup bookkeeping at each call site.

## Outcome-specific postconditions (P3.32)

A function returning a `Result` can state different postconditions for
success and failure instead of predicting the return tag inside one
clause:

```yom
ensures Result.Ok: sender.balance == old(sender.balance) - amount
ensures Result.Ok: receiver.balance == old(receiver.balance) + amount
ensures Result.Err: sender.balance == old(sender.balance)
ensures Result.Err: receiver.balance == old(receiver.balance)
```

Only canonical `Result[T, E]` returns qualify (including
`Result[void, E]`); a user enum named `Result` does not. The selector
binds no payload and never moves or consumes the result — it only
observes the returned tag, after ordinary cleanup, in source order
among the other `ensures` clauses, on explicit returns and on `?`
`Err` exits alike. A non-matching predicate is not evaluated (even if
evaluating it would trap), but it is still fully type-checked and its
`old(...)` captures are still taken at entry, exactly like every
other clause. Unconditional clauses keep running on every normal
return, and a guard never discharges the caller's own obligation to
handle the returned `Result` (`E2025` still applies at the call site).
An unknown tag or a non-`Result` return is `E2027`; a selector in
`requires`/`invariant` or with a payload pattern is `E1101`. The one
new beginner rule is that `Result.Ok:`/`Result.Err:` at the head of an
`ensures` clause is a guard on the clause, not a constructor call —
the colon is what makes it a selector. Note the guards alone do not
forbid an incorrect refusal with unchanged balances; require the
success/error outcome itself separately when that matters.

## Mandatory Result handling (P3.30)

A `Result` describes a recoverable outcome, so the compiler rejects
silently losing one (`E2025`): a bare `save_file(path)` statement, a
`let r = save_file(path)` that is never used further, an overwrite
`r = retry()` of a still-pending outcome, a temporary passed only by
borrow, and a pending value on any path that returns, breaks, or
propagates an `Err` are all errors with no artifact. Before:

```yom
fn main():
    let outcome = quantity(-1)
    print("done")
```

This is rejected: `outcome` is bound but never handled. Handle the
outcome on every path — exhaustive `match`, compatible `?`
propagation, returning it, passing it to a `take` consumer (or a
read-only consumer when the `Result` is Copy), storing it in an
aggregate, or, when discarding is truly intended, the explicit
opt-out:

```yom
fn main():
    let outcome = quantity(-1)
    match outcome:
        case Result.Ok(value):
            print(value)
        case Result.Err(reason):
            print(reason)
    perform_void()
    discard_result(traced_void())
```

`discard_result(expr)` evaluates its `Result` argument once as a
read and acknowledges that outcome; it returns `void`, has no
runtime effect, and is a shadowable fallback builtin — a user
declaration named `discard_result` keeps its ordinary meaning and
confers no special handling. One plain direct `Result[T, E]`
argument (including `void` success) is required: arity and
`mut`/`move` argument modes are `E2010`, other types (including
`Option` and lookalikes) are `E2005`, and it is impure in contracts
(`E2013`/`E2020`, `E2019` in `old(...)`) like every call.

The rule tracks outcomes, not copies of their bytes: copy/clone
aliases share one obligation and handling any representative
settles all of them on that path, a named binding (including `_`)
only defers the decision, and a fresh call is a fresh outcome even
at the same span. Successive loop iterations are distinct outcomes
even when an older one is still saved in an outer binding:
`discard_result(saved)` inside the loop handles the saved outcome
from the previous iteration only, never the fresh `cur`, so exiting
(or returning) with `saved` still pending is `E2025` while handling
it after the loop is accepted. A direct `mut` argument is a borrow,
not a disposition — but if the callee replaces the slot
(`fill(mut r)` where `fill` assigns `r = make()`), the call retires
the old representative (losing it if it was still pending) and the
replacement copies back as a new obligation of the caller:
handling `r` after the call handles the replacement, silently
exiting does not, and a replacement the callee already handled
needs no second handling. An unchanged `mut` argument (or a `mut
self` receiver) has no such effect. Each `take` parameter and each Copy-`Result` read
parameter starts its own obligation in the callee (diagnosed there
even with no callers); borrowed non-Copy/`mut` views start none.
Storing a `Result` into a struct field, array element or enum
payload is an explicit responsibility boundary — dropping the
container later is accepted — while an owned `Result` extracted
from an aggregate afterwards is checked afresh, and a discarded
`Result`-valued field-projection statement is itself `E2025`.
`Option` and user enums named `Result` are never obligations. The
diagnostic names the concrete `Result` type and binding (when
known) at the origin, with the loss site as a related location; it
advises exhaustive `match` and suggests `?` only where propagation
is legal (same error type in an enclosing `Result` function).

## Resources: owners that clean up automatically (P3.11)

Some values must be released exactly once even though nothing in their
fields says so — a ticket, a handle, a file. An integer field cannot
say "do not duplicate me", so the declaration says it instead
(ADR-021):

```yom
resource Ticket:
    id: int

    fn close(mut self):
        print(self.id)

fn show(ticket: Ticket):
    print(ticket.id)

fn main():
    let first = Ticket { id: 7 }
    show(first)
    let last = first
    show(last)
```

This prints `7` three times: two reads and one cleanup. The one new
rule a beginner must learn is that a `resource` is always an owner —
borrow it to read (`show(first)`), move it to transfer
(`let last = first`), and it cleans itself up exactly once when the
owner drops. Nothing else changes: the same field and method syntax, no
explicit release, no lifetime annotations.

- A resource declares exactly one private destruction hook,
  `fn close(mut self)` returning void, with no extra parameters or
  contract clauses. The hook runs automatically, before the resource's
  fields are released, on every normal drop — scope exit, early
  return, `?` error exit, temporary cleanup — and it is the only way
  the hook ever runs: calling `owner.close()` (directly, recursively
  from inside the hook, or through a helper) is `E2026`. An ordinary
  struct may still define and call a method named `close`. The hook
  may inspect and mutate fields and create other owners (including
  another owner of the same type, whose own drop runs its own hook);
  keeping that recursion finite is the hook author's job, as with
  recursive functions. Abort-only traps still guarantee no cleanup.
- Resources are move-only, even with only scalar fields: assigning or
  passing one transfers ownership, using it afterwards is the usual
  use-after-move error, and `clone(owner)` is `E2026` (a user-defined
  `clone` function keeps its ordinary meaning). Ordinary read/`mut`/
  `take` parameters, direct returns and temporaries work as usual;
  `take` drops the owner at the callee's normal exit. Replacing a
  whole owner held through a `mut` borrow is rejected (`E2026`) until
  copy-back supports hooks — mutate fields through the borrow, or move
  the owner into a `var` local and replace that (`var t = Ticket { id:
  1 }` then `t = Ticket { id: 2 }` closes the first owner once, after
  the right-hand side evaluates, and the second at scope exit).
- Every resource binding needs an initializer at its declaration —
  including zero-field resources: `var t: Ticket` is `E2026` on the
  type even if an assignment or field writes follow, because there is
  no complete owner to run the hook on. Write `var t = Ticket { id: 7 }`
  instead. Construction evaluates explicit initializers left to right,
  then omitted fields' defaults, snapshotting every operand at its
  evaluation point; only then is the resource allocated and filled, so
  a failing `?` in a later field releases only the already-evaluated
  temporaries and never runs a hook on a partial object.
- For now a resource stores only ordinary fields of non-resource
  types (strings and defaults included): a resource field, a fixed
  array element, or an `Option`/`Result`/enum payload holding one is
  `E2026` however the storage type is reached — annotated
  (`Option[Ticket]`, `[Ticket; 2]`) or inferred (`Option.Some(t)`,
  `[t]`, `[t; 2]`, nested forms alike), each reported once at the
  offending element, payload, or annotation. A resource may also
  declare an `invariant` (P3.17): it is checked after complete
  construction, at ordinary method boundaries (entry before
  `requires`, exit after `ensures`, including on `Err`), and at the
  entry of any function receiving it as an invariant-bearing parameter
  (ADR-028; `mut` parameters are rechecked on normal exit and method
  return values are checked after `ensures`; enum payload stores check
  invariant-bearing payloads), but never while the destruction hook
  runs, so `close` may clear a field the invariant requires; change invariant-guarded fields through
  checked methods instead of `ticket.id = 8` (`E2018` externally).
  Constructing a resource inside a contract predicate is an
  effect `E2013` (structure/loop invariants `E2020`, including through
  a selected field default), and `old(...)` cannot capture a whole
  resource (`E2019`). Losing a `Result` inside `close` is still `E2025`.
  Bundled standard modules stay function-only: a resource declaration
  there is the usual unsupported-shape error.

The before/after difference is exactly the duplicate-ticket defect: with
an ordinary struct, `let b = a` on an integer-field handle silently
aliases the ticket and both copies could release it; with `resource`,
the same program moves (a later `show(first)` is a use-after-move) and
the single cleanup is guaranteed by the declaration the reader can see.

## Scoped resources: releasing at the end of the block (P3.12)

A plain local releases its resource at the end of the enclosing
function, even when the ticket is needed only for the next few
lines. `with` (ADR-023) scopes the owner to one suite instead, so
indentation itself shows when the resource closes:

```yom
resource Ticket:
    id: int

    fn close(mut self):
        print(self.id)

fn main():
    with ticket = Ticket { id: 7 }:
        print(ticket.id)
    print(9)
```

This prints `7`, `7`, `9`: the second `7` is the scoped close at
the end of the suite (a plain `let` in the same program prints
`7`, `9`, `7` instead). The one new rule a beginner must learn is
that a `with` owner is pinned to its block — unlike a plain local
it cannot be moved, returned, passed to a `take` consumer, stored
in another binding or replaced (`E2026` at that use; a
self-assignment reports only its target), even on the last path
out of the block. Borrow it to read it, mutate its fields, call
its `mut` methods, or lend it with a checked `mut` loan; use an
ordinary `let`/`var` owner instead when another function must
take it. Factoring the block into a helper can shorten a
lifetime but cannot enforce that the helper never transfers the
owner; `with` can.

- The initializer evaluates once in the enclosing scope and must
  produce an owned direct resource: a resource literal, a call
  returning one, or a transfer from an ordinary owned name
  (including a `take` parameter) — exactly what an initialized
  local accepts. Acquiring that way invalidates the source name
  as usual. Acquiring from a read or `mut` parameter or receiver
  (`self` included) is `E2001` at the source name — use the
  borrowed value directly inside the block instead — and a
  non-resource initializer (an ordinary struct, `close` method
  or not) is `E2026` suggesting `let`, while a `void` initializer
  explains that it produces no resource and suggests calling it
  separately. An initializer that already failed inside (for
  example `clone(owner)` or `owner.close()`) keeps only that
  original `E2026`.
- The binding is a mutable local visible only in the suite, with
  the ordinary duplicate-name rule in that scope; nested blocks
  may shadow it under their own values, and after the suite the
  name is unbound again (or denotes a distinct outer binding of
  the same spelling). Reads, field updates, mutating methods
  and checked `mut` loans work as for any mutable owner; whole
  replacement is the one `var` operation the binding refuses.
- Cleanup follows the ordinary scope rules with no new runtime
  path: initializer temporaries finish before the first suite
  statement; on fallthrough, `return`, `?` propagation, `break`
  and `continue` the live suite locals drop in reverse order and
  the scoped owner then closes exactly once before any outer
  scope. An inner loop's `break`/`continue` never closes an
  enclosing `with` owner, and each loop iteration acquires a
  fresh one. A `?` inside the initializer exits before
  acquisition, so no hook runs for the absent owner. Return
  values are evaluated (snapshotted) before cleanup, and
  postconditions run after the scoped owner has closed — a
  still-owned `take` parameter remains readable by `ensures`
  until its own later drop.

## Everyday operations (P3.22)

Two ordinary calls make everyday code read directly, without new
keywords, formatting machinery or weaker checks (ADR-011):

```yom
fn main():
    let values: [int; 3] = [10, 20, 30]
    print(len(values))
    print("Total (cents): " + to_string(-42))
    let score = 75
    if score >= 90:
        print("A")
    else if score >= 70:
        print("middle")
    else:
        print("low")
```

This prints `3`, `Total (cents): -42`, then `middle`.

- `len(a) -> int` reads one initialized fixed array (ordinary read
  mode, evaluated exactly once — effects, bounds checks on projections
  such as an out-of-bounds projected index, ownership reads and temporary cleanup are all
  preserved) and returns its outer element count. It neither consumes
  nor clones the array, so the array stays usable afterwards; applied
  to a projected field array such as `len(holder.values)` it returns
  that field array's count. `string_len` and `buffer_len` are unchanged
  and separate.
- `to_string(x) -> string` reads one `Display` value (`int` widths,
  `string`, `bool`, floats and user types implementing `Display`) and
  returns a newly owned string. Integer values use decimal digits without
  grouping, padding or a plus sign (`-9223372036854775808` included);
  `bool` uses `true`/`false`; floats use canonical `%g` formatting;
  `string` is cloned; user `Display` values call `to_text` once. A
  non-`Display` argument is `E2005`. The result follows ordinary ownership
  (concatenation, return, `take` transfer, automatic drop). `print(x)`
  likewise accepts `Display` values, calling `to_text` once for user types,
  with no implicit string conversion anywhere else.
- `else if cond:` is the nested `if` inside `else:` spelled without the
  extra indentation. Conditions evaluate once in order until one
  succeeds; each arm has its own scope; legacy nested `else:` blocks
  remain valid. See GRAMMAR for the shared nesting bound.

Neither name is a keyword. Both are *fallbacks behind user
declarations*: a module function (declared before or after the use), a
struct, a parameter or a local named `len`/`to_string` keeps its
existing meaning and wins over the builtin, and a local of the same
name is not a callable builtin. Dispatch is by resolved identity, not
spelling. Both follow the existing builtin arity (`E2010`), type
(`E2005`) and plain-read argument-mode (`E2010`) diagnostics, and
neither is admitted to contract predicates or to field defaults
selected by a predicate (`E2013`/`E2020`, as for every call).

## Built-in names (P3.25)

Built-in names stay ordinary identifiers — no new keywords (ADR-014):

```yom
struct int:          # error E2023: choose a distinct type name, e.g. Count
    value: int

fn size() -> int:
    let len = 100    # warning W2001: hides len; consider renaming
    return len
```

- A `struct` or `enum` declaration may not redefine a built-in type
  name. Every spelling `Primitive::from_name` accepts is protected,
  including the sized numeric types, `buffer` and `void`: the
  declaration is error `E2023` at its name span, with guidance to
  choose a distinct type name. This protects type *declarations*
  only: a field, method or local named `int` is legal and silent.
- Any unqualified user declaration — module function, struct, enum,
  parameter or local — may hide a built-in function name (`print`,
  `clone`, `buffer_new`, `buffer_push`, `buffer_get`, `buffer_len`,
  `string_len`, `alloc_count`, `free_count`, `live_allocations`,
  `len`, `to_string`). It keeps its user meaning and warns once per
  declaration (`W2001`) at the declaration span, suggesting a rename.
  Uses never warn, a field or method reached through a receiver never
  hides the unqualified name, and duplicate user declarations remain
  errors (`E2003`, with no second warning).
- Calls dispatch by resolved symbol identity, never by spelling: a
  user `print` never acquires the built-in's void/printing behaviour,
  and remains subject to contract purity (`E2013`) like every call.
- `W2001` is a warning, not an error: `check`, `build`, `run` and
  `test` still succeed with exit code 0, produce artifacts, and run
  both backends identically; the warning is rendered like any other
  diagnostic (human text, or JSON with `severity: "warning"`).

## Bundled modules (P3.26)

Before P3.26 the parser recorded `import` declarations but the
compiler could not load a library, so every useful operation had to be
written by hand in the user's own file. One bundled module now loads
(ADR-015), written in Yom itself:

```yom
import std.math

fn main():
    print(math.min(7, 3))
    print(math.max(-4, -2))
```

This prints `3`, then `-2`. The one new rule a beginner must learn is
intentionally tiny: *import the module, then use its short name (the
final path segment) to call a public function.* The alternative —
writing your own `min`/`max` by comparison in every program, and
re-deriving the extreme-value cases each time — teaches nothing and
risks subtraction overflow the bundled versions avoid by construction.
No new keyword or spelling is introduced: `min` stays available for
the user's own function, and `math.min(...)` reuses the existing
member-call syntax.

The rules that keep this predictable:

- `import std.math` binds the module-scope name `math`. A duplicate
  import, or any top-level declaration named `math`, is `E2003` in
  either source order. Imports never introduce unqualified names, so a
  bare `min(...)` with no user `min` is still the ordinary undefined
  name `E2002`, and your own `min` keeps its meaning next to
  `math.min`.
- Ordinary lexical bindings shadow the qualifier in their scope
  (a parameter, local or match binding named `math` is a value there,
  and `math.value()` on it is an ordinary method call); outside that
  scope the qualifier denotes the module again. The receiver is
  resolved before deciding, so no name is ever captured by spelling.
- A module is not a value or callable: bare `math` or `math()` is
  `E2010`. A missing module, unsupported path, or missing/private
  export (`math.less`, the bundled private helper) is `E2024`.
- A qualified call is an ordinary direct call to the exported
  function through the usual pipeline: argument evaluation is
  left-to-right exactly once, argument types are `E2005`, arity and
  ownership modes are `E2010`, ownership/purity rules apply unchanged,
  and a qualified call inside a contract predicate is still `E2013`.
- Only direct `std.NAME` imports against the bundled catalog resolve
  in this slice; there is no project, package or transitive loading
  yet, and no working-directory fallback (see [stdlib](STDLIB.md)).

## Interactive input and decimal integers (P3.23)

Before P3.23 a score had to be a literal in the program
(`let score = 90`). With `std.io` and `std.convert` the same program
reads the score and parses it, using only the existing import,
`Result`, `?` and `match` rules (ADR-020):

```yom
import std.io
import std.convert

fn read_score() -> Result[int, InputError]:
    print("Score:")
    let text = io.read_line()?
    return convert.parse_int(text)
```

Callers change nothing about how they handle results: `read_score`
propagates the one shared error type, and the caller matches it,
range-checks the score, and only then calls a contract-checked
grading function. The new rules a reader must learn are only these:

- `InputError` is a compiler-provided unit enum (`EndOfInput`, `Io`,
  `InvalidText`, `LineTooLong`, `InvalidInteger`, `Overflow`; tags
  0–5). It is spelled in type position everywhere without an import
  and without a declaration, is `Copy`, and is constructed and
  matched with the ordinary qualified spellings
  (`InputError.Io`, `case InputError.Overflow:`). Declaring a
  struct/enum named `InputError` is `E2023`; a lexical binding
  (local, parameter, match binding or function) named `InputError`
  wins over the fallback in value and pattern positions, exactly as
  for `Option`/`Result`.
- `io.read_line() -> Result[string, InputError]` reads one line
  from stdin: the LF terminator and at most one preceding CR are
  removed, a lone CR and all spaces survive, an empty terminated
  line is `Ok("")`, and clean EOF after bytes returns that final
  line once before `Err(EndOfInput)`. The payload limit is 65,536
  bytes excluding the terminator. Embedded NUL is text, written `\0`
  in literals (`"a\0b"` has three bytes). Raw NUL in source is invalid.
  Over-long or malformed UTF-8 lines return `Err` and reading resumes at
  the next line, while a stream failure is `Err(Io)`. There is no
  implicit prompt — printing a prompt is the program's own `print`,
  and the read flushes stdout before waiting for input.
- `convert.parse_int(text) -> Result[int, InputError]` borrows its
  text and accepts exactly ASCII `[+-]?[0-9]+` over the full signed
  64-bit range (including `-9223372036854775808` and signed zero).
  Empty text, a sign alone, whitespace, non-ASCII digits and any
  trailing garbage are `InvalidInteger` — invalid syntax wins over
  overflow even after a long digit prefix — and a syntactically
  valid value outside the range is `Overflow`. Nothing is trimmed,
  defaulted or silently truncated.
- Both outcomes are ordinary `Result`s under the mandatory handling
  rule (ADR-019): losing one is `E2025`, `?` propagates across them
  because the error type is identical, and translating to another
  error type takes an explicit `match`. Both calls are impure in
  contracts (`E2013`/`E2020`, `E2019` in `old(...)`), like every
  call. The trusted private operations behind them (`__read_line`,
  `__byte_at`) exist only inside their own bundled modules: in entry
  code they are ordinary names (undefined without a declaration, and
  a user declaration keeps its user meaning with no warning added).

Handled input errors remain recoverable values on normal exits with
ordinary cleanup; contract failures and arithmetic traps from
*unhandled* invalid values (dividing by a parsed zero without
checking, calling a graded function out of range) stay abort-only
traps, exactly as before. See the
[interactive examples](../examples/interactive/README.md) for
transcripts and the before/after readability comparison.

## Multiline contract clauses (P3.31)

A long contract clause no longer has to fit on one physical line (or
be wrapped in parentheses edited around the pasted comparison).
Split it right after an operator and put the rest of the expression
on a more deeply indented line (ADR-025):

```yom
fn transfer(mut sender: Account, mut receiver: Account, amount: int) -> Result[void, TransferError]:
    requires amount > 0
    ensures sender.balance + receiver.balance ==
            old(sender.balance) + old(receiver.balance)
```

This is the one-line clause with a line break after `==`: it runs
identically on the interpreter and natively (transferring 30 from
100 and 20 still prints `Ok`, `70`, `50`). The one new rule a
beginner must learn is small: *contracts only* — `requires`,
`ensures` and `invariant` — may continue after a trailing binary
operator (`+`, `-`, `*`, `/`, `%`, `<`, `<=`, `>`, `>=`, `==`, `!=`,
`and`, `or`), with the next line indented further than the keyword
line by any number of four-space steps; every later continuation is
measured from that first line, a completed expression ends the
clause, and trailing comments and blank/comment lines between the
parts are ignored. A unary minus does not continue a clause,
ordinary statements (`let`, `if`, ...) never continue, and the
parenthesized spelling keeps working exactly as before through the
ordinary delimiter rule.

Nothing about what a clause means changes: same checks, same order,
same failures. A false clause still fails at its keyword line, and a
trap in a part on a later line still points at that part, because
each subexpression keeps its own span. If the operand is missing —
the clause runs into the next clause, a dedent, or the end of the
file — the compiler reports `E1104` where the operand was expected
and leaves the following line alone; a continuation indented by the
wrong amount reports `E1003` (tabs `E1002`) instead of silently
joining. See GRAMMAR and CONTRACTS for the exact rule.

## Safe iteration and scoped borrows (Stage 6; ADR-041)

`for` iterates fixed arrays, `List[T]`, `Set[T]`, `Map[K, V]` keys, exclusive
integer ranges `start..end`, and owned `Iterator[E]` values. The header spells
ownership explicitly:

```yom
for task in tasks:          # read-borrow each element
    print(task)

for mut task in tasks:      # exclusive borrow of each element
    task.complete()

for task in move tasks:     # own and consume each element
    process(move task)
    # A read loop binding and its projections are read-only: field/method
    # mutation and buffer_push through them are rejected.

for i in 0..n:              # owned Copy integer scalar
    total += i
```

A read loop (`for x in src`) holds a shared borrow of the source root binding
for the whole loop: reads, read-only methods, passing the root to a read
parameter and nested read loops over the same root are allowed; assigning,
moving, dropping, mutating the root or calling a `mut`/`take` operation on it
is `E2021`. The loop binding `x` is an immutable borrowed view (`E2004` on
assignment or a mutating call, `E2010`/`E2004` on `mut` arguments): it may be
read, field-accessed, passed to read parameters or to read methods, copied
when `T` is Copy, or explicitly `clone(...)`d into an owned value. Moving the
borrowed binding into a local, return, aggregate, collection, `take` argument
or another `for` source is `E2001`; use `clone(x)` or a consuming loop.

A mutable loop (`for mut x in src`) holds an exclusive borrow of the source
root for the whole loop and rejects any other access to that root in the body
or invariants (`E2021`), including `len()`, nested loops, reads, `clone` and
moves. The binding is an exclusive writable view: reads, fields, read and
`mut` methods, `mut` arguments and whole-element replacement are allowed, and
changes persist after the loop (write-back also happens before `break`,
`continue`, `return` and `?`). The source root must be a mutable lvalue
(`var` local or `mut` parameter/receiver); immutable or read-only sources are
`E2004`. `for mut` is rejected for ranges (`E2007`) and for read/mutable
iteration of `Map` keys or `Set` elements because changing a hashed key would
invalidate lookup (`E2007`); `for mut k in move map`/`set` is allowed because
the key has already been removed and is owned.

A consuming loop (`for x in move src`, optionally `for mut x in move src`)
transfers the source once at entry; the source binding is then moved and
unavailable (`E2001`), even for an empty source or when the loop exits before
the first element. Elements/keys are owned `let`/`var`-like bindings with
ordinary ownership and cleanup; Map iteration drops the associated value when
its key is taken. The array/collection/iterator is owned by the loop and
dropped at loop exit (exhaustion, `break`, `return`, `?`), releasing every
not-yet-taken element/value exactly once. `for x in move it` accepts any type
implementing `Iterator[E]` (`fn next(mut self) -> Option[E]`): `it` is consumed,
`next` is called at the head of each iteration until `None`, and `Some(v)`
transfers owned `v` to the binding; an iterator used without `move` is `E2007`.
Borrowed iteration never uses `Iterator[T]` and produces no reference type.

Every `for` source is evaluated once before entry; borrowed sources must be a
stable binding or projection rooted at one (a temporary/call result needs
`move` or a local binding, `E2007`). Loop invariants follow the ordinary
`while` rules (`E2020`/`E2012`/`E2013`, purity, pre-entry placement) and run
after source acquisition/borrow entry, after each completed iteration's
cleanup/write-back, and once on exit; they may not name the loop binding.
Generic functions check iteration symbolically: `List[T]`/array/`Map[K, V]`/
`Set[T]` loops need only their collection bounds, a symbolic `Iterator[E]`
loop requires the declared `Iterator[E]` bound (missing bound `E2030`), and
monomorphization emits the concrete iterator calls. Range bounds share one
integer primitive with contextual literal adaptation (`E2005` on mismatch).
