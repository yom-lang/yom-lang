# Native Design by Contract

[ADR-032](ADR-032.md#contracts-on-traits) defines the P4 effective contract:
direct and generic calls share the implementation's checks. The current
[P4.03 subset](TYPE_SYSTEM.md#first-executable-specializations-p403-in-progress)
checks predicates over concrete primitive parameters and results, including
fixed primitive fields of private generic structs. A postcondition such as
`ensures result.tag == old(input.tag)` captures only the entry scalar.
Each binding uses its own concrete layout, even when the input and result
specialize the same declaration differently. Generic struct invariants
can also read fixed primitive fields. The checker
validates the predicate even for an unused declaration. Each specialization
binds `self` to its own layout and preserves the original clause location.
Using an unconstrained field or the whole generic receiver in an invariant
is rejected before lowering (`E2032`).

Trait contracts (P4.19–P4.20) are type-checked in the declaration's universal
context and inherited effectively: trait `requires`, trait `ensures`, then
additive implementation `ensures`. Matching implementation clauses are not
duplicated, added or nonmatching `requires` are rejected (`E2029`), and
inherited clauses retain their trait spans while the failing function is the
concrete implementation method. Direct, generic-bound and cross-package calls
run the same lowered implementation clauses.

Status: adopted design direction; staged implementation, subject to phase-gate review. ADR-002 governs contracts; ADR-001 remains authoritative for ownership.

## Function contracts (P1)
```yom
fn withdraw(balance: int, amount: int) -> int:
    requires amount > 0
    requires amount <= balance
    ensures result >= 0
    ensures result == balance - amount
    return balance - amount
```
Contracts form a contiguous prefix of the function body, requires before ensures. Each expression MUST have type bool; clauses are evaluated in source order, short-circuiting on failure. Preconditions execute once after argument binding and before body effects. Postconditions execute once on every normal return, including implicit void return, after evaluating the return value and before transferring it to the caller. `result` is a read-only pseudo-binding only in ensures of non-void functions. Return value evaluation must not be duplicated. Contract references cannot extend lifetimes. Initially only primitive expressions and explicitly permitted pure intrinsics are supported. Reject other calls until purity analysis is available. Assertions are ordinary statement-level checks, including in tests.

## Multiline contract clauses (P3.31, ADR-025)

A `requires`, `ensures` or `invariant` predicate may continue onto a
more deeply indented physical line after a trailing infix binary
operator (`+`, `-`, `*`, `/`, `%`, `<`, `<=`, `>`, `>=`, `==`, `!=`,
`and`, `or`) at delimiter depth zero; a unary minus does not continue
a clause. The continuation must be indented beyond the clause
keyword's line by one or more four-space units (measured from that
first line throughout) and pushes no suite level. Trailing comments
and intervening blank/comment lines are ignored, a completed
expression ends the clause, and lines inside delimiters keep the
existing rules. Continuation is purely syntactic: evaluation,
short-circuiting, purity and `old(...)` capture are unchanged, and
the interpreter and native backends see the same clause. The clause
span covers every physical line from the keyword through the
predicate end, so a false clause still fails at the keyword line,
while a trap keeps the trapping subexpression's own span on whichever
line it starts. A missing operand at EOF, at a dedent, or before the
next clause reports `E1104` at the missing expression and leaves the
following logical line intact; a clause keyword is never absorbed as
an operand. Misaligned continuation indentation reports `E1003` and
tabs `E1002`, preserving the ordinary lexical diagnostics. Ordinary
statements have no continuation. See GRAMMAR for the syntax rule.

## Purity and failure
Contract expressions MUST NOT mutate observable state, perform IO, allocate externally visible resources, consume values, suspend, spawn, use unsafe operations or invoke unverified foreign code. P1 uses a conservative syntactic whitelist; P3 extends this to checked pure calls, rejecting unknown effects and recursive/nonterminating calls unless a termination rule is approved. Arithmetic and bounds checks remain active inside contracts. A trap during evaluation is a contract evaluation failure, not success. Violations are programming errors, not Result errors. Checks remain enabled in debug and release. Initial panic policy is abort-only: emit a diagnostic and terminate nonzero; no destructor guarantee on abort. If supported unwinding is introduced, it MUST use normal drop elaboration and never run a destructor twice. Normal return and `?` retain their existing cleanup guarantees. No option may silently disable checks. A verifier may remove a check only after proving equivalence including evaluation traps and observable behavior.

Effective purity (P2.21): a predicate is impure not only when it calls a function directly, but also when evaluating it would evaluate such a call through a field default selected by a struct literal in the predicate. Only defaults actually selected are inspected: an omitted field expands its default (recursively, so a nested struct literal default brings in its own selected defaults), while a field supplied explicitly selects the given value and its overridden default is not evaluated or inspected. Reading a field of an already-constructed value (a parameter, `self`, or a local) selects no default and remains allowed. An impure call found this way is reported at the call's span in the default declaration, with `E2013` in `requires`/`ensures` clauses and `E2020` in structure/loop invariants, before lowering, so no default-effect output occurs. Pure defaults (including literal defaults) still evaluate normally. Default expansion is visited by field identity within each predicate: distinct fields — including distinct fields of the same struct reached through another field's default — each expand once, while revisiting the same field default stops that branch, so cyclic defaults terminate rather than recursing without limit and each distinct call site is diagnosed once per predicate; general default-cycle diagnostics belong to P2.24. Subtrees inside `old(...)` remain governed by the `E2019` capture rules and are not converted to purity errors.

Everyday fallback calls (P3.22): `len` and `to_string` do not extend the purity whitelist in any way. They are ordinary calls for contract purposes, so a `requires`/`ensures` use reports `E2013` at the call span and a structure/loop invariant use reports `E2020`, and a field default that calls either operation and is selected by a struct literal in a predicate is impure under the effective-purity rule above (the call in the default declaration is reported) — including the signed-minimum conversion, which is not special-cased as pure. The same calls in ordinary code and in defaults evaluated by ordinary construction are unaffected.

## Length observations (ADR-045, F05-04A)

The resolved builtin length operations — never a user, local, method or
imported declaration spelled the same way — are admitted in `requires`,
`ensures` and structure, resource and loop invariants: `buffer_len` on a
readable live `buffer` and `string_len` on a readable live `string`, each
returning the `int` byte count (including embedded NUL). The observation
borrows for the read only: it allocates nothing, mutates nothing, moves
nothing and retains nothing, on either backend. Arguments are recursively
purity-checked, including defaults selected by a struct literal in the
predicate, and ordinary type, mode and ownership rules still apply (a
wrong-typed argument is `E2005`, an explicit `mut`/`move` argument is
`E2010` — inside `old(...)` the same wrapper instead makes the capture
place invalid, so it remains `E2019` like every other invalid capture).
Checked predicate helper eligibility is unchanged — a helper
whose body calls a length builtin is not thereby eligible — and every
other call (an impostor or foreign call, allocation such as `buffer_new`
or `clone`, mutation such as `buffer_push`, `len`, `to_string`,
conversions, resource construction) remains `E2013` in function contracts
and `E2020` in invariants at the call's span, while an unavailable owner
remains `E2001`.

In `ensures`, `old(buffer_len(b))` and `old(string_len(p.text))` extend
the scalar capture rule to the entry byte count: each occurrence is
evaluated once after the preconditions and before body effects, including
for guarded clauses, and only the resulting `int` is kept — never the
owner or an outstanding loan, and no contract-detail label is produced
for it. Whole-owner, `result`, nested-`old`, computed-path and
unrelated-call captures remain `E2019`, as does any other invalid place
inside `old(...)`; a post-state length read independently requires the
owner to be live at the exit check (reading a `take` parameter after it
was moved into the result is `E2001`, while an `old(...)`-only reference
stays valid). The same rules apply to imported, inherited (with renamed
parameters) and generic clauses where the operation and operand type are
established at the definition; defining-clause spans, cleanup,
single evaluation of the return expression, actual-tag guards (including
propagated `Err`) and debug/release checks are preserved. The MIR
verifier binds the expected capture and guard obligations from the
checked HIR before lowering and rejects candidate MIR in which a
capture is missing, bypassed or redirected to another source, or a
guard is bypassed, inverted or retagged (`E9000`), before execution on
either backend. No payload binding, native permission or proof inference
is added, and a passing check is never proof.

## Old values and invariants (P2 onward)
```yom
struct BankAccount:
    balance: int
    invariant self.balance >= 0

    fn deposit(mut self, amount: int):
        requires amount > 0
        ensures self.balance == old(self.balance) + amount
        self.balance += amount
```
`old(expr)` is permitted only in ensures; evaluate once at entry after preconditions and before body effects. Initially capture only copyable scalar projections, not entire owned values, resources, references or mutable shared graphs. Reject moved/unavailable post-state references. No implicit deep copy. Capture slots participate in ordinary drop analysis. The full example requires P3 mutable receivers. Structure invariants initially apply to supported value structs at completed construction and public method entry/normal exit, and since ADR-028 also at function entry/exit boundaries as described below; mutation may temporarily break an invariant only under exclusive access. P2 must resolve field visibility and direct mutation rules: invariant-bearing fields cannot be externally mutated except via checked operations. Destruction of partially initialized objects must not evaluate invariants. Loop invariants appear at the start of a loop body and are checked before the first condition evaluation and at each back edge, including continue; check on break/normal loop exit where state remains in scope. Loop invariant implementation is part of P2.17. No guarantee of loop termination follows from an invariant.

Function parameter invariants (ADR-028): every function parameter whose checked type is, or contains by value, an invariant-bearing struct or resource is checked at callee entry before `requires`, for read, `mut` and `take` modes alike. Direct invariant-bearing structs/resources are checked first, then invariant-bearing structs nested in by-value struct fields and fixed-array elements (arrays through a bounded index loop). Ordering is receiver invariants first (the existing method boundary), then non-receiver parameters in source order, then `requires`, `old(...)` captures and body. Invariant-bearing enum/`Option`/`Result` payloads are checked when stored into the enum (and `?` error payload stores), so no enum can carry an invalid invariant-bearing payload to a boundary. Failure uses the `invariant failed` category with the invariant clause span and the function's name (no opt-in detail line). The check is emitted from the type's declared invariants, not from a synthesized `requires` clause. A destruction hook keeps its verified-identity receiver exemption; another function that receives the owner as an invariant-bearing parameter still checks it at entry. On normal exit, after `ensures` and receiver invariants, non-receiver `mut` parameters are rechecked in source order and a method with owner invariants checks its return value before handing it to the caller; this prevents a temporarily invalid receiver from escaping through `other = self` or an aggregate return copy.

Overlapping borrows (P2.26, ADR-005 INV-BORROW-2): the entire root binding is the alias unit. Within one expression, a field/element projection of handle type (struct, array, string or buffer) evaluated into a borrowed temporary stays live until its enclosing operation consumes it — an assignment store, a call (as receiver or earlier argument), an index load/store, or a binary operation. If a later-evaluated sibling mutates the same root (a `mut self` call or `buffer_push`), the pair is rejected before lowering with `E2021` at the mutating access, related to the still-live projection; the safe correction is to finish using the borrowed value first, or evaluate the mutating call in a separate statement and store its result. The mutating call itself is also a mutation point for its other operands: in `o.replace_with(o.inner)` and `o.inner.set_s_len(o.inner.s)` the projection argument is still borrowed when the callee replaces part of the root, so the pair is rejected at the call with the projection argument as the related location (the receiver or `buffer_push` target itself is excluded). Completed reads are not holds: scalar projections copy their value at load, `clone(...)` and call results are fresh owned values, disjoint roots never conflict, and sequential statements complete before later ones run — so `o.inner.n = o.inner.n + 1`, compound assignments, receiver-only mutating calls such as `o.inner.checked()`, and `buffer_push` with a scalar read of the same root remain valid on both backends. The same whole-root rule applies inside methods with `self` as the root.

Parameter modes and evaluation order (P3.01, ADR-009): left-to-right evaluation snapshots completed scalar reads (plain scalar names included) into temporaries at their evaluation point, so `pair(n, bump(mut n))` observes the earlier `n` (`1`, then `2`) on both backends. A still-live earlier operand — a handle-typed plain name or receiver, a handle projection, or an explicit `mut` operand — still conflicts with a later nested `mut`/`move` of the same root (`pair(mut n, bump(mut n))`, `pair(s, replace(mut s))`, `o.read_method(bump(mut o))`), reported `E2021` at the nested mutating call with the earlier operand as the related location; likewise a live exclusive operand conflicts with any wrapped read of the same root anywhere in the call's other operands (`pair(mut x, x + 0)`, `pair(x + 0, move x)`, `f(mut n, g(n))`, `f(mut i, a[i])` — index computations inside projection chains and receiver places are reads too), in either order. One boundary is the completed place snapshot: `buffer_push(buffers[i], bump_i(mut i))` is legal because the target place and its index are evaluated (and the buffer handle loaded) before the nested call runs, exactly like a completed scalar read; a nested effect on the buffers root itself still conflicts via the held rule. The safe correction is separate statements, storing the nested result first, not an unnecessary clone. Contracts observe parameters in their declared modes: `old(mut_param)`/`ensures` see entry/final values on normal returns; a `take` parameter may be read by `ensures` only while still owned — reading it after it was moved into the result is a use-after-move (`E2001`) at the exit check. Forwarding `mut self` as an explicit `mut` argument is rejected (`E2004`): `mut self` permits checked changes to contents through mutating methods (including on fields/elements), never replacement of the receiver binding.

Protected mutation paths (P2.22): a mutation path is an assignment target (including compound assignment), the receiver of a `mut self` call, or the first argument of `buffer_push`. Every field step in such a path whose object type is an invariant-bearing struct is protected, and may be traversed only when that step's object is exactly `self` inside a method of that struct, so the method's entry/exit invariant checks bound the mutation. Traversing a protected step otherwise is `E2018` at that field access, instead of the ordinary immutability diagnostic for the same path. For example, with `Outer` declaring `invariant self.inner.value >= 0`, the external writes `outer.inner.value = -1`, `outer.inner.value -= 2`, `outer.inner.set(-1)`, `outer.values[0] = -1` and `buffer_push(outer.bytes, 9)` are rejected with `E2018`, while `outer.checked()` — a `mut self` method assigning through `self.inner` — and the same nested writes on a struct without invariants are accepted. Calling a `mut self` method directly on a value is the checked boundary itself, not a protected traversal, and reads or read-only method calls through protected fields remain ordinary reads. Inside a method, directly mutating a field of another value is still `E2018` even when that value has the same invariant-bearing type as `self`; call that type's checked methods, or mutate `self` and let the method boundary check the invariant.

## Errors, resources, traits and concurrency
Resource declarations (P3.11, ADR-021): the destruction hook `fn close(mut self)` itself must carry no contract clauses (`E2026` at the hook name), and its body is otherwise type-checked normally — ordinary purity rules inside its own clauses-free body, with mandatory `Result` handling (`E2025`) applying to ignored outcomes there exactly as elsewhere. Constructing a resource inside a predicate is an effect with cleanup consequences, so it is impure like a call: `E2013` in `requires`/`ensures` and `E2020` in structure/loop invariants, including a resource literal reached through a field default selected by a struct literal in the predicate (an explicitly supplied field selects its given value instead). A whole-resource `old(...)` capture remains `E2019` (only copyable scalar projections capture), while scalar field projections of a resource parameter keep the ordinary capture rules. Resource `invariant` clauses are checked like ordinary struct invariants (P3.17, ADR-024 section B): after the last contiguous initialization store (immediately after allocation for a zero-field resource) before the owner is exposed, at ordinary receiver entry before `requires`, and at normal exit after `ensures`, including `Err` returns and `?` propagation. The verified destruction-hook identity (never the `close` spelling) excludes destruction from both checks, so a hook may clear fields the invariant would reject; ordinary calls made by a hook keep their own checks. A partial shell is never checked (a `?` during initializer evaluation allocates nothing); a move or transfer itself adds no check beyond a callee's parameter-entry check (ADR-028), and external field mutation through a protected path is `E2018` exactly as for invariant-bearing structs — change such a resource's fields through its checked methods. Resources without invariants keep ordinary field mutation. Unchanged: an ordinary struct's `close` method is not a hook and its invariants still check at its boundaries. Destruction of partially initialized resources cannot occur because construction either completes contiguously or never allocates a shell. Cleanup on error propagation, normal returns and `?` is unchanged: hooks run exactly once through the ordinary drop path, after the return value is evaluated and before postconditions on the shared exit path observe the caller-visible state. Scoped owners (P3.12, ADR-023) close on that same shared exit path before postconditions observe state: the return value is snapshotted first, suite locals and then the scoped owner drop, `ensures` runs, and a still-owned `take` parameter drops only afterwards (owner invariants likewise after `ensures`, as before), so a postcondition in a function that returns from inside a `with` suite observes the scoped owner already cleaned up while a still-owned `take` parameter remains readable; a failing postcondition therefore aborts after the scoped close on both success and propagated-`Err` returns, identically on both backends. A `with` statement itself cannot appear in a predicate (statements are not contract expressions), and its acquisition and transfer rejections (`E2026`, borrowed-acquisition `E2001`) apply unchanged inside contract-bearing functions.
P3: `ensures` observes every normal return, including `Err` returned by `?`. A propagated `Err` (P3.10, ADR-018) follows the shared exit path: cleanup runs, then each unconditional and `Result.Err` clause runs once in source order until failure. No pending effect of the enclosing expression runs first. A failing postcondition aborts at the clause span, with no cleanup guarantee beyond that point. Propagation itself is never pure: `?` in a predicate is `E2013` (`E2020` in invariants, `E2019` inside `old(...)`). Preconditions run before body resource acquisition; postconditions must not access dropped locals. Resource invariant boundaries exclude destruction and partially initialized state. Do not introduce fallible destructors.

P4: trait contracts are inherited; implementations cannot strengthen preconditions or weaken postconditions. Initially require identical inherited clauses or additive postconditions; richer refinement requires proof or a later ADR. Generic predicates must type-check for all permitted type arguments. P6: async preconditions run at first execution (not future creation), postconditions at successful task completion including normal Err; cancellation is not a normal return. Cancellation cleanup follows CONCURRENCY. No borrow across await introduced by a contract. Concurrent invariant checks require an exclusive guard or immutable snapshot; never inspect unsynchronized mutable state.

Outcome-specific postconditions (P3.32, ADR-025): an `ensures` clause may carry a `Result.Ok:` or `Result.Err:` selector guarding its predicate by the enclosing function's actual return tag. This is allowed only for a compiler-known `Result[T, E]` return (including `Result[void, E]`), never for a user enum named `Result` or any other type, and the selector binds no payload: nothing is extracted, moved or consumed, so the return value still reaches the caller exactly once and the caller's own `E2025` obligation is a fresh one. On the shared exit path the snapshotted return tag is inspected by borrow after ordinary body cleanup (including scoped-owner closes and `?` cleanup) and before exit invariants and still-owned `take` drops; the selected predicate runs exactly once, in source order among unconditional and guarded clauses, and a non-matching predicate is skipped without evaluating it, while `old(...)` captures for all clauses are still taken eagerly at entry after preconditions and every clause is still statically checked (purity, types, captures), so an unselected clause hides no static error. `?` `Err` exits are normal returns for this purpose, like explicit `Err` returns. Selector metadata preserves the clause's existing owner, ordinal and keyword-to-expression span through AST, HIR and module merging. Diagnostic precedence: a missing predicate is `E1104` even for a bad tag, and selector syntax in `requires`/invariants or a payload pattern `Result.Ok(value):` is `E1101`; for a syntactically valid `ensures`, an unknown tag is rejected first and then a non-`Result` return, each with one `E2027` spanning `Result` through the tag (excluding the colon), suppressing that clause's secondary predicate checks while other clauses are checked independently; if the return type already failed resolution, the dependent return-type rejection is suppressed instead. These clauses alone do not forbid an incorrect refusal with unchanged balances; the required success/error outcome must be required separately.

Checked predicate helpers (P3.19, ADR-024 section C): a predicate may call a same-module ordinary free function over read-only `int`/`bool` parameters returning `bool`, with no contracts of its own, whose entire body is a single `return` of an expression built only from its own parameter reads, `int`/`bool` literals, scalar comparisons, `not`, `and` and `or`. Eligibility is inferred from the resolved declaration by symbol identity — never the name, an annotation, declaration order, or a passing test — and the body must also type-check under the normal rules (silently, so ordinary body checking still reports any defect exactly once). Any additional statement (even after the `return`, even if unreachable), nested call, recursion, loop, mutation, allocation, projection, arithmetic, float/string form, `mut`/`take` parameter, contract clause or unknown operation disqualifies the helper, including in unreachable operands; methods, imports (qualified calls), builtins and enum constructions are never eligible. This applies uniformly to `requires`/`ensures`, structure/resource invariants and loop invariants, including calls reached through a field default selected by a struct literal in the predicate (an overridden default is not inspected); caller arguments are recursively purity-checked and evaluated normally, so short-circuiting and trap category/span are preserved, and `old(...)` subtrees keep their `E2019` capture rules (a helper call inside `old(...)` is still `E2019`, while `old(x)` as a helper argument remains an ordinary scalar capture). Every other call keeps `E2013` (`E2020` in invariants) at the whole call span: builtin calls keep their existing wording exactly, and other ineligible calls retain "calls are not allowed" while naming the checked-helper exception. Runtime checks stay enabled in every build; eligibility is a syntactic termination/effect argument, never a proof, and no check is elided.

Error exits (P3.18): the shared exit path runs each unconditional and matching guarded `ensures` clause exactly once on `Ok`, explicit `Err` and propagated-`Err` (`?`) returns alike, after exited-scope cleanup (including scoped owners) and before still-owned `take` parameters drop; a receiver invariant then checks after the clauses, so a failing clause wins over a false exit invariant and a trapping clause keeps its trap category and sub-span. No pending operand of the enclosing expression runs on the `Err` edge. Reading a `take` parameter in `ensures` after it was moved into the result remains `E2001`.

## Compiler and verification
Preserve clause kind, source span, owner symbol and stable clause ID in AST/HIR. Lower checks to explicit MIR branches and failure terminators, with capture locals and a shared return-check path. MIR validator checks dominance, initialization, ownership and cleanup. Interpreter and native backend must agree on check order, output and failure category. Runtime diagnostics include clause kind, span and function, without dumping sensitive argument values by default.

P7 exposes `yom inspect --contracts --json`, `yom verify [--function NAME]`, and `yom test --contracts`. Inspection never executes user code. JSON records clause ID, kind, span, expression, verification status and enforcement separately. Status: proven, violated, unknown, unsupported; runtime_checked may be exposed as an enforcement status or compatibility display label, never a proof. A passing test is not proof. Static verification must model checked arithmetic and actual language semantics. P8 optional SMT integration (e.g. Z3) is isolated, version-pinned and bounded by timeout; unknown/timeout retains runtime checks. No solver required for ordinary builds. Unsupported expressions remain runtime checked. Proof-based elimination requires independently reviewed soundness assumptions and differential tests.

### Failure details for failed equalities (P3.33, ADR-025)

A failed `requires`/`ensures` clause keeps its existing fatal line, category, function, clause span and abort behavior byte for byte in debug and release. Opt-in detail may add exactly one further line, only for a failed **top-level integer equality** (`left == right` as the whole predicate, with matching integer operand types) in a `requires` or `ensures` clause. Non-integer comparisons, inequalities and range comparisons, equalities nested inside `and`/`or` or arithmetic, `assert`, and structure/loop invariants get no detail. Detail never changes evaluation: it uses only the already-evaluated comparison operands and scalar snapshots, never re-evaluates an expression, reloads a field after cleanup, computes a difference, or rereads a moved/dropped owner; where a snapshot is unavailable the detail falls back to the original fatal line alone. A trap while evaluating the predicate (overflow, division by zero, bounds) keeps its own trap category and span and is never reported as a contract-clause detail.

Native selection is the exact runtime environment value `YOM_CONTRACT_DETAILS=text` or `YOM_CONTRACT_DETAILS=json`; every other value (including unset, empty or differently-cased spellings) means off, so default output leaks no values and no compiler or CLI option can disable the underlying checks. Interpreter callers opt in explicitly per run through `Interpreter::run_main_with_details(&VerifiedMir, DetailMode)` (modes `Off`/`Text`/`Json`), which returns the unchanged `ExecutionResult` plus `Option<ContractDetail>`; existing entry points are the `Off` behavior and no process environment is read or mutated by the interpreter.

The text line is exactly `contract details: left=L right=R`, followed by ` LABEL=VALUE` for each input, single spaces, one final LF. The JSON line is one version-1 object `{"v":1,"kind":"precondition"|"postcondition","function":NAME,"line":L,"column":C,"left":"...","right":"...","inputs":[{"label":"...","value":"..."},...]}` with the 1-based clause-start line/column and decimal-string values. All numbers are canonical base 10 at the operand's declared width and signedness (no leading zeros or `+`, zero as `0`; unsigned values encode losslessly through `18446744073709551615`, signed minimum through `-9223372036854775808`). At most four inputs are reported: the first four distinct eligible labels in left-to-right predicate use order, where eligible inputs are direct integer parameter reads and uses of integer `old(...)` captures of parameters or dot-separated field paths of parameters. Current field projections, `result`, indexing loads, constants and synthetic temporaries are not inputs (labels are the parameter identifier or `old(path)`; unsupported labels and labels over 128 bytes are omitted, never truncated). Raw source text, string values and aggregate contents are never included in either mode. Either encoded line, including its LF, is limited to 2048 bytes and preformatted in a bounded buffer; on formatting failure or excess no second line is emitted (the fatal line still stands). Public static inspection of contracts remains P7.27; a passing check or a detail line is never proof of correctness.

## Phase 1 normative profile (P0.12)

This profile freezes the subset implemented by P1.25-P1.30 so the syntax,
scope, purity, diagnostics, failure behavior and phase boundaries are
unambiguous. It refines, and does not weaken, the sections above.

### Syntax and placement

- `requires` and `ensures` are reserved keywords together with `invariant` and
  `old`. `result` is contextual (an ordinary identifier outside the scope rule
  below). The function-body grammar is:

  ```ebnf
  function = [ "pub" ] "fn" IDENT "(" [ params ] ")" [ "->" type ] ":" function_body ;
  function_body = NEWLINE INDENT
                  [ requires { requires } ]
                  [ ensures { ensures } ]
                  { statement }
                  DEDENT ;
  requires = "requires" expr NEWLINE ;
  ensures = "ensures" expr NEWLINE ;
  ```

  A `function_body` block contains at least one clause or statement (the lexer
  only produces `INDENT` for a non-blank line). `block` for `if`, `while` and
  `test` declarations is unchanged and never accepts contract clauses.
- Contract clauses form a contiguous prefix of a function body: zero or more
  `requires` followed by zero or more `ensures`. A clause after any statement,
  a `requires` after an `ensures`, or a clause in a test, nested block or
  module top level is rejected with `E1106`.
- A clause is one logical line (`expr` may span physical lines inside `()` /
  `[]`, as elsewhere, and under P3.31 also after a trailing binary operator
  at delimiter depth zero; see "Multiline contract clauses" above). A clause
  without an expression is an ordinary syntax error (`E1104`).
- `invariant` and `old` are reserved for P2.17/P2.18. Any use in Phase 1 is
  rejected with `E1107`, including `old(...)` in a contract expression.

### Scope and `result`

- Contract expressions may refer only to the function's parameters and, in an
  `ensures` clause of a non-void function, the read-only `result`
  pseudo-binding. Body locals are not in scope in the prefix; a reference to
  one is an undefined name (`E2002`).
- In `ensures` of a non-void function, `result` always denotes the return value
  (type: the declared return type), shadowing any parameter named `result`.
  It cannot be written (clauses contain expressions only; no assignment).
- In `requires`, in `ensures` of a `void` function, and in the body, `result`
  is an ordinary identifier: a parameter/local with that name may be
  referenced normally, otherwise an unbound `result` in a contract clause is
  reported as out-of-scope with `E2014`. An unbound `result` in the body is an
  ordinary undefined name (`E2002`).
- A parameter named `result` is allowed; the shadowing rule above applies only
  inside non-void `ensures`.

### Purity whitelist

Phase 1 uses a conservative syntactic whitelist for contract expressions:

- Allowed: bool/int/float/string literals; reads of parameters and of
  `result`; unary `not`/`-`; binary `+ - * / % == != < <= > >= and or`;
  grouping parentheses.
- Forbidden: every call expression (including `print`, `old(...)`, and calls to
  otherwise pure-looking user functions) is rejected with `E2013`. There are
  no permitted pure intrinsics in Phase 1. Member/index expressions remain
  unsupported operations (`E2007`). Assignments are not expressions.
- Normal type rules, contextual literal typing and checked arithmetic apply
  inside contracts. Each clause expression must have type `bool`; otherwise the
  checker reports `E2012` on the expression. Evaluation traps remain active.

### Evaluation order and failure semantics

- Call arguments are evaluated by the caller as usual before the callee starts.
  Inside the callee, parameter binding completes, then every `requires` clause
  is evaluated once in source order. When a clause evaluates to `false`, no
  later clause and no body statement executes. After all preconditions pass,
  the body executes.
- On every normal return, unconditional and matching guarded `ensures` clauses run once in source order
  before control transfers to the caller. For a value-returning function the
  return expression (explicit `return`; non-void functions cannot fall through)
  is evaluated exactly once into a temporary value before any `ensures` clause
  runs, with `result` referring to that temporary; only then is the value
  transferred to the caller. For a `void` function there is no value temporary:
  explicit `return` and implicit fallthrough at the end of the body run every
  `ensures` clause once and then return void. A postcondition failure therefore
  aborts before returning to the caller, after body effects already performed.
- Clause evaluation short-circuits on the first false clause. Within one
  predicate, `and`/`or` retain their normal left-to-right short-circuit
  behavior.
- A clause that evaluates to `false` is a contract failure with the stable
  failure category `precondition failed` or `postcondition failed`, at the
  clause span (from the `requires`/`ensures` keyword through the end of the
  expression, excluding the newline). The reported line and column are the
  1-based position of the start of that clause span (the keyword). The native
  fatal line has exactly this shape:

  ```text
  fatal error: precondition failed in function `withdraw` at line 2, column 5
  fatal error: postcondition failed in function `withdraw` at line 4, column 5
  ```

  The owning function name is the declared Yom function name. The interpreter
  reports the same failure category (`precondition failed`/`postcondition
  failed`) and clause span to its caller.
- If evaluating a predicate traps (for example integer overflow or division by
  zero), the trap's own stable failure category (`integer overflow`,
  `division by zero`, etc.) and expression span are reported and the contract
  evaluation fails by aborting; a trap is never treated as `true` or as a
  normal predicate false. The trapping span is the span of the innermost
  checked expression whose evaluation traps (for example the `a / zero` binary
  expression, not the enclosing clause). Postconditions do not run when
  return-expression evaluation traps. Native evaluation-trap lines keep the
  existing `fatal error: <category> at line L, column C` shape (using the
  trapping expression's start position); no contract-clause wording replaces
  the underlying trap category.
- The initial panic policy is abort-only: the native process flushes stdout,
  emits the fatal diagnostic and any opted-in comparison details, flushes
  stderr and terminates immediately without Yom cleanup. Linux uses
  `abort()`; the MSVC port uses `_exit(1)` under ADR-026. Require nonzero
  termination, not the same host signal or status across platforms. Normal
  returns keep existing cleanup guarantees. The interpreter reports the same
  trap category and span to its caller without aborting the host process.
- Checks are unconditional: no compiler/runtime option may disable them.
  Release and debug builds execute the same checks in the same order and
  produce the same failure category/span. Passing tests are not proof.

### Clause identity and representation

- Each clause has a stable identity within its owning function: the owning
  function's resolved symbol plus a zero-based ordinal assigned in source order
  across the function's contract prefix (`requires` clauses first, then
  `ensures`). AST preserves clause kind, expression and span; HIR additionally
  preserves the owner `SymbolId`, stable ordinal and resolved types/spans.
- MIR lowers each check to explicit branches with failure trap terminators and
  a shared return-check path; return values are held in an ordinary MIR local
  and evaluated once. Contract `result` is not an implicitly duplicated
  expression.
- Runtime diagnostics include clause kind, owning function, line and column;
  argument values are not dumped.

### Diagnostic precedence and fixtures

The compiler reports errors in deterministic precedence order:

1. Lexical errors (`E1xxx`) stop the pipeline before parsing.
2. Parsing reports reserved-keyword `E1107` (`old`/`invariant`, before any
   call/purity/type analysis) and placement `E1106` (misplaced/out-of-order
   clauses) or `E1104` (missing clause expression); parser recovery consumes
   the malformed clause line without inventing unrelated type errors.
3. Name resolution reports `E2014` (unbound `result` outside non-void
   `ensures`) and `E2002` (unbound names, including body locals referenced from
   the prefix) and stops before type checking.
4. Type checking of a contract predicate first applies the purity whitelist:
   every call expression is `E2013`, and a predicate containing a call is not
   additionally checked for `E2012`/operand type errors from that call
   (non-call operand errors elsewhere in the predicate may still be reported).
   Pure predicates are type-checked normally; if the root type is non-bool
   (and no operand error already made it the error recovery type), the clause
   reports `E2012`. Member/index expressions use `E2007`. Normal operand type
   errors remain `E2005`.

In `fixtures/contracts/manifest.json`, `expected_codes` is the **complete
diagnostic-code multiset** expected for that fixture, in the order the
diagnostics are reported (each fixture currently has exactly one code). Phase 1
tests assert equality with the reported error codes, so recovery must not add
cascade diagnostics for these fixtures. `diagnostic_codes` is the authoritative
code legend for the corpus.

### Phase 1 diagnostic codes

| Code | Meaning |
|---|---|
| `E1104` | Expected an expression (for example a contract keyword followed immediately by a newline) — existing parser code |
| `E1106` | Misplaced or out-of-order contract clause (`requires`/`ensures` outside the valid function prefix) |
| `E1107` | Reserved contract keyword `old`/`invariant` used before its phase |
| `E2002` | Undefined name, including a body local referenced from the contract prefix — existing resolution code |
| `E2007` | Invalid/unsupported operation for the type, including member access or indexing in a contract predicate — existing type code |
| `E2012` | Contract expression does not have type `bool` |
| `E2013` | Contract expression is not pure / calls are not allowed in Phase 1 contracts |
| `E2014` | `result` used outside `ensures` of a non-void function |
| `E2019` | Invalid `old(...)` capture placement or expression (Phase 2 P2.18; the Phase 1 corpus fixture now exercises out-of-`ensures` rejection) |

The Phase 1 contract codes are added to the `yom-diagnostics` catalog in
P1.25/P1.27 and to `docs/ADR-004.md` D2 alongside the existing codes listed
above.

### Phase boundaries

| Phase | Contract scope |
|---|---|
| P1 (P1.25-P1.30) | Function `requires`/`ensures` syntax, AST/HIR preservation, pure primitive predicate checking, `result`, runtime checks and diagnostics in interpreter/native; `old`/`invariant` reserved and rejected |
| P2 (P2.17-P2.18) | Structure/loop invariants; `old(...)` capture (copyable scalar projections once at entry after preconditions, before body effects); reject owned snapshots/moved reads |
| P3 (P3.17-P3.19) | Resource contracts at boundaries, `ensures` on `Err`/`?` normal returns with cleanup, checked predicate helpers (single-return comparison subset) with all other calls rejected |
| P4 (P4.19-P4.20) | Trait contract inheritance; reject stronger preconditions or unproved weakening; generic predicates must type-check for all permitted type arguments |
| P5 | No contract work package; contract rules from P1-P4 remain in force |
| P6 (P6.25-P6.26) | Async preconditions at first execution, postconditions on successful completion, cancellation not a normal return; no contract-introduced borrows across `await`; concurrent invariant checks require an exclusive guard or immutable snapshot, rejecting unguarded shared mutable reads and escaping borrows |
| P7 (P7.27-P7.30) | `inspect --contracts`, `verify`, `test --contracts`, proof/enforcement status, valid input generation and negative fixtures; proof-based redundant-check elimination requires evidence and independently reviewed soundness assumptions; tests are never proofs |
| P8 (P8.23-P8.24) | Predicate/proof/backend fuzzing and differential equivalence; optional bounded solver integration with unknown/timeout retaining runtime checks and no solver required for ordinary builds; reject false proof claims |
| P9 (P9.11-P9.12) | Contract semantics stabilization and independent soundness review of runtime checks, proof assumptions and ownership interaction |

## Conformance

Positive and negative fixtures cover entry/exit order, early returns, void, Err, short circuit, failed clauses, release parity, illegal effects, old capture, moved values, invariant boundaries, trait refinement, async cancellation, race-free checks and solver unknown. Tests compare interpreter/native behavior and ensure no false proof claims. P9 independent review is a release gate.
