# Diagnostics

`E2028` (error, ADR-032): invalid trait declaration: a reserved protocol or
compiler type name, a duplicate method, a method without a `self`/`mut self`
receiver, an unknown supertrait, a supertrait cycle, or conflicting inherited
method signatures. Fix the trait header or signature at the reported location.

`E2029` (error, ADR-032): invalid trait implementation: missing, extra or
mismatched method, duplicate implementation, inherent method collision,
unknown trait, missing supertrait implementation, or another unsupported
implementation shape. `E2031` reports an ambiguous method call when more than
one trait implementation provides a method for the concrete receiver; rename or
remove one implementation. `E2030` reports an unsatisfied generic trait bound
at a call site; implement the required trait for the inferred type or adjust
the bound. `E2032` reports unknown bound traits, wrong supertrait/trait type
argument counts and other invalid generic uses.

`E2032` (error, ADR-032): invalid or unsupported generic use. If the checker
cannot infer a parameter, supply the expected result type where applicable
or write all type arguments. If typed arguments disagree, the conflict
points back to the earlier constraint. A duplicate declaration parameter
gives `E2003` at the repeat with the first declaration as a related location.
`E2032` also rejects declarations outside the [current specialization
subset](TYPE_SYSTEM.md#first-executable-specializations-p403-in-progress)
and expansion beyond 4,096 distinct instances. Use a concrete declaration
for unsupported bodies or reduce the number of distinct type argument lists.

`E0105` (error, `yom new`): the target project directory already exists or the starter project files could not be written; the command exits 1 and leaves no partial project behind. No new compiler semantics are attached to this code.

`E0106` (error, `yom test`/`run`/`build`): the host C linker or toolchain could not be found, initialized, or launched. On Windows this covers automatic Visual Studio/Build Tools discovery through `vswhere.exe` and `vcvars64.bat`; on every host it covers a configured `YOM_CC` that cannot be started or a missing default linker such as `cc`, and raw `link.exe` rejection on Windows. The message names the failed executable or setup step and gives Visual Studio Build Tools or `YOM_CC` correction guidance. It exits 1 as a user environment/toolchain error, not internal exit 3, and produces no artifact. Windows MSVC discovery failures are reported after source/output safety checks but before emission, temporary linker files, or output-directory creation; a configured `YOM_CC` that fails to launch is reported after emission with temporary linker files cleaned up and no artifact (an output parent directory may have been created). Genuine linker failures after launch remain `E9002`.

Stable diagnostic codes, human message and structured JSON. UTF-8 byte offsets half-open; line/column 1-based Unicode scalar positions; LSP adapter converts negotiated encoding. Example:
```json
{"schema_version":1,"diagnostics":[{"code":"E2001","severity":"error","message":"use after move","span":{"file":"src/main.yom","start":42,"end":46},"related":[],"fixes":[]}]}
```
Fixes contain replacement span/text and applicability; never claim speculative repair is safe.

Codes added by P3.25 (ADR-014): `E2023` (error) — a struct or enum
declaration redefines a built-in type name, reported at the
declaration name with rename guidance; `W2001` (warning) — a user
declaration hides a built-in function name, reported once at the
declaration name with rename guidance. `E2023` fails the command like
other errors (no artifact); `W2001` never fails it: the command exits
0, artifacts are produced, and the warning renders with severity
`"warning"` in JSON and `warning[W2001]` in human text, alongside any
later real diagnostics rather than instead of them. Query commands `yom inspect --symbols|--types|--callgraph|--dependencies|--ownership|--allocations --json`; output envelope schema_version, compiler_version, query, data, diagnostics. Symbol IDs stable within snapshot, not across arbitrary edits. Allocation query reports static sites, not measured counts; dynamic call graph marked incomplete. No execution of user code for inspection. Version breaking changes explicitly.

Codes added by P3.26 (ADR-015), extended by Alpha 4 project modules: `E2024`
(error) - an import cannot be resolved (unknown bundled module or unsupported
path, reported at the whole import), a qualified name is not a public export
of its module (missing or private, reported at the member name), a bundled
source uses an unsupported shape, or a project `yom.toml` is invalid/missing and
a local dependency is undeclared, ambiguous (same package name resolving to two
projects), cyclic or has an unsupported cross-module signature. Each bundled or
project file keeps its own source identity, so spans render against that file's
name and `E2024` fails the command like other errors (no artifact).

Codes reused by P3.08 (ADR-016; no new code is allocated): `E2006`
(unknown/invalid type) — `Option` used alone or with the wrong number
of type arguments, a `void` or unresolved payload, a type application
of any other name except `Result[T, E]` (P3.09, below), a user type
named `Option` given type arguments, an
enum/option array element, and `Option.None` without a concrete
expected `Option[T]` (the message shows the annotated spelling);
`E2010` (invalid call) — `Option.Some` with other than one argument,
`Option.None` with arguments, `mut`/`move` payload arguments, and a
bare `Option` used as a value or call; `E2005` (type mismatch) — a
`Some` payload that does not match the expected specialization; `E2022`
(enum error) — an unknown option variant and a non-exhaustive option
match; `E2001` (use after move) — matching/consuming a non-Copy option
through a borrowed parameter or projection, and reusing a moved
option; `E2017`/`E2022` layout codes keep their existing meanings for
recursive payloads through user structs/enums. Excessively nested
type applications share the parser `E1108` nesting bound. Rejected
programs produce no artifact and both backends agree that the program
does not check.

Codes reused by P3.09 (ADR-016; still no new code): `E2006` —
`Result` used alone or with other than two type arguments, a `void`
error payload (only the success side may be `void`), an unresolved
payload, a result array element, a user type named `Result` given
type arguments, and `Result.Ok`/`Result.Err` without a concrete
expected `Result[T, E]` (either constructor alone leaves the other
side unknown; the message shows the annotated spelling); `E2010` —
`Result.Ok`/`Result.Err` with the wrong number of arguments (`Ok`
takes zero exactly for a `void` success) or an explicit `mut`/`move`
payload argument, and a bare `Result` used as a value or call;
`E2005` — an `Ok` or `Err` payload that does not match the expected
specialization; `E2022` — an unknown result variant in construction
or pattern position, a non-exhaustive or wrong-enum result match,
and a shadowed non-enum `Result` pattern qualifier; `E2001` —
matching/consuming a non-Copy result through a borrowed parameter or
projection, and reusing a moved result (including when only the
inactive variant's payload is non-Copy); `E2013` — a result
construction call inside a contract; `E2017`/`E2022` layout codes
keep their meanings for recursive payloads through user
structs/enums, and excessively nested applications share `E1108`.
Rejected programs produce no artifact and both backends agree.

Codes reused by P3.10 (ADR-018; still no new code): `E2005` (type
mismatch) — a `?` operand that is not the compiler-known `Result[T, E]`
specialization (`Option[T]` is named specially: it has no error to
return), an operand error type that differs from the enclosing
function's `Result[U, E]` error type, propagation in a non-`Result`
function or in a test/field-default context with no enclosing return,
and storing a `void` success as a value; `E2001` (use after move) —
propagating a non-Copy result through a borrowed parameter or a
field/element projection, and reusing a result after propagation
consumed it; `E2013` (contract not pure) — `?` in a `requires`/
`ensures` predicate, reported at the whole `operand?` span (`E2020`
for structure/loop invariants, including through a selected field
default; `E2019` inside `old(...)`); `E2006` — a constructor operand
with no independently available expected `Result[T, E]` (the operand
is typed first, so `?` invents no context). Malformed chains are
parser codes (`E1104` for a leading `?`, `E1108` once past the shared
128-node expression budget). Rejected programs produce no artifact
and both backends agree. A propagated `Err` whose postcondition
fails is the existing runtime `postcondition failed` trap at the
clause span on both backends, with no subsequent effects.

Codes added by P3.30 (ADR-019): `E2025` (error) — a compiler-known
`Result[T, E]` outcome is lost without handling (bare discarded
call including `Result[void, E]`, lost binding or `_`, overwrite,
branch/loop/scope exit, temporary cleanup, a dropped `take` or
Copy-read parameter, a discarded `Result`-valued projection, or a
pending replacement copied back through a `mut` argument at its
call); the primary span is the outcome's origin, a related span is
the loss site, and the message names the concrete `Result` type and
binding when known, advises exhaustive `match`, and suggests `?`
only for a bare call temporary in an enclosing `Result` function
with the identical error type (never auto-applied; text and JSON
carry the same code, spans and advice). Repeated reports of one
origin at distinct loss sites are retained separately (identical
reports are deduplicated deterministically). Reused codes for
`discard_result` (ADR-019): `E2010` — wrong arity or a `mut`/`move`
argument; `E2005` — a non-`Result` argument (including
`Option[T]`), or binding/propagating its `void` result; `E2013`
(`E2020` for invariants) — use in a `requires`/`ensures` predicate;
`E2019` — use inside `old(...)`. `E2025` fails the command like
other errors (no artifact) on every driver path.

Codes reused/extended by P3.23 (ADR-020; no new code allocated):
`E2023` — a struct/enum declaration named `InputError` (message
states it is a compiler-provided type name); `E2024` — a bundled
`std.io`/`std.convert` source whose public signature deviates from
the reviewed `pub fn read_line() -> Result[string, InputError]` /
`pub fn parse_int(text: string) -> Result[int, InputError]`
(message contains `expected` and that exact signature), or a
bundled function whose parameter or return shape is not primitive
and not a reviewed exact `(module, function, shape)` row
(`take only primitive parameter types` / `return only primitive
types` messages; P3.40 adds per-function `Option`/`Result` rows);
`E2002` — a trusted private operation such as `__read_line` or
`__byte_at` in entry code or a module without its capability, with no
user declaration (the spellings are ordinary names outside their
trusted modules, and a user function of such a name keeps its meaning
with no `W2001` added); `E2010` — private-operation arity/mode failures,
`InputError[...]`-style bare-value and unit-variant-with-arguments
uses; `E2005` — private-operation argument type mismatches
(including `parse_int` on a non-string) and `?` propagation with a
mismatched error type; `E2022` — unknown `InputError` variants and
shadowed pattern qualifiers; `E2013` (`E2020` invariants) —
`read_line`/`parse_int`/private-operation calls in predicates,
`E2019` inside `old(...)`; `E2025` — ignored `read_line`/`parse_int`
outcomes (including a lost Copy parse result), with
`discard_result(...)` the explicit opt-out. Rejected programs
produce no artifact and both backends agree.

Codes added by P3.11 (ADR-021): `E2026` (error) — an invalid resource
declaration or use: a missing destruction hook (at the resource type
name), an invalid hook shape — `pub`, a non-`mut self` or missing
receiver, extra parameters, a non-void return, or contract clauses
(each at the hook name), a resource `invariant` clause (at the clause;
`E2026` only until P3.17 — see the P3.17–19 paragraph below),
unsupported nested storage (a resource as a struct field, fixed-array
element, enum payload, or either `Option`/`Result` slot, at the
offending type, including through forward references), an explicit
call to the hook by resolved identity (direct, recursive, or through
a helper), builtin `clone` of a resource, an uninitialized resource
binding (`var t: Ticket` with no initializer; at the type annotation,
zero-field types included), and whole-owner replacement through a
`mut` borrow (at the target). Messages name the resource and advise
borrowing to read or moving to transfer ownership (never cloning).
Reused codes: `E2003` duplicate top-level name across kinds, `E2017`
later duplicate `close` method (the first hook is validated
independently), `E2001` use-after-move and borrowed-transfer escapes,
`E2013`/`E2020` resource construction in a contract predicate /
invariant (including through a selected field default), `E2019`
whole-resource `old(...)` capture, and `E2025` for an ignored `Result`
inside `close`. Malformed resource MIR (forged copyability, broken
hook correspondence, direct hook calls, borrowed drops, partial
construction) is `E9000` from the verifier. `E2026` fails the command
like other errors (no artifact); human and JSON rendering carry the
same code and spans.

Codes added/extended by P3.12 (ADR-023; no new code allocated):
`E2026` (error) — a scoped-resource violation: a non-resource
`with` initializer (including an ordinary struct with a `close`
method) at the whole initializer, naming the proposed binding and
suggesting `let <name>`; a `void` initializer at the whole
initializer, explaining that it produces no resource and
suggesting calling it separately; and a whole-owner transfer of a
scoped binding (initialized binding, assignment value, return,
nested `with` acquisition, or a correctly-spelled `move` argument
to a function, method or nested call) at the offending owner use
(the whole `move <name>` argument for a consuming call, the
target binding for whole replacement — a self-assignment reports
just the target), naming the binding and advising borrowing to
read or using an ordinary owner. `E2001` (use after move) —
acquiring a `with` binding from a read/`mut` parameter or
receiver (`self` included) at the source name, identifying the
borrowed source and suggesting using it directly without `with`,
and reusing an acquisition source after the transfer. Parser
codes: `E1101` for a missing `=` or `:` in the header, `E1104`
for a missing initializer expression, `E1102` for a missing
indented suite, and `E1108` once past the shared 128 block-level
bound, each with bounded recovery. When checking an initializer
already emitted an error (or inferred the error type), no
acquisition diagnostic is added, so `clone(owner)` and
`owner.close()` initializers report only their original `E2026`.
`E2026`/`E2001` scoped rejections fail the command like other
errors (no artifact); human and JSON rendering carry the same
code, spans and advice, and neither is ever an internal `E9000`.

Codes reused/extended by P3.17–P3.19 (ADR-024 sections B–C; no new code
allocated): a resource `invariant` is no longer `E2026` — it enters the
ordinary invariant machinery (non-bool or impure predicates `E2020` at
the predicate/call, protected external mutation `E2018` at the field
access, whole-owner `old(...)` still `E2019`); `E2013` (`E2020` in
invariants) for a predicate call that is not a checked predicate helper,
at the whole call span, with the existing builtin wording preserved
exactly for builtin callees and "only checked predicate helpers" naming
the exception for every other rejected call — eligibility is by
resolved identity (same-module single-`return` comparison helpers over
read-only `int`/`bool` parameters only), computed before any predicate
is checked, with caller arguments and selected defaults recursively
inspected so hidden impure calls report at their underlying site;
`E2019` inside `old(...)` even for eligible helpers; `E2001` for reading
a `take` parameter in `ensures` after it moved into the result. Runtime
contract failures on `Err`/`?` exits are the existing traps at their
clause spans on both backends. Rejected programs produce no artifact.

Codes reused/extended by P3.31 (ADR-025; no new code allocated):
`E1104` (expected expression) — a contract operand is missing after a
trailing binary operator, at EOF, at a dedent, or before the next
clause (a clause keyword is never absorbed as an operand); reported
at the missing expression (the suppressed logical newline), and the
following logical line is kept intact for the enclosing parser;
`E1003` (invalid indentation) — a continuation line is not indented
by the clause line's indent plus a multiple of four spaces, reported
at the leading whitespace while the operand still joins the clause's
logical line; `E1002` (tab character) — a tab anywhere in a
continuation line's leading whitespace. Valid continuation lines
emit no `NEWLINE`/`INDENT` tokens and push no suite level, so
single-line and parenthesized clauses are unchanged; a false split
clause still fails at its keyword line, a trap keeps its
subexpression span, and the shared `E1108` nesting/node budgets
apply across continuations. Rejected programs produce no artifact
and both backends agree.

Codes added by P3.32 (ADR-025): `E2027` (error) — an invalid
`ensures` outcome selector (`Result.<tag>:`): either the tag is not
`Ok`/`Err` (the message lists the allowed tags) or the enclosing
function does not return a compiler-known `Result[T, E]` — a user enum
named `Result` is called out as a lookalike, and the message suggests
an unconditional `ensures` clause instead. The span is `Result`
through the tag, excluding the colon; exactly one `E2027` is emitted
for the clause and its predicate's secondary checks are suppressed,
while other clauses are checked independently, and no dependent
`E2027` is added when the return type already failed resolution.
Reused codes, in precedence order: `E1104` — a selector (known or
unknown tag) with no predicate expression, reported before any
`E2027`; `E1101` — a selector head in `requires` or a structure/loop
`invariant`, or a payload pattern such as `Result.Ok(value):`
(selectors never bind payloads). Ordinary name resolution still
applies inside every predicate, and valid selectors keep hiding no
static error (`E2013`/`E2012`/`E2005` and friends are still reported
for non-matching clauses). `E2025` is unchanged: a guard discharges
only the callee's outgoing outcome, so an ignored guarded call or an
unrelated pending local at the caller is still rejected with no
artifact, in human and JSON rendering alike.

Runtime contract-detail lines (P3.33, ADR-025; no new diagnostic
code allocated) are not compiler diagnostics: they are emitted by
the native runtime after the unchanged fatal contract line and
abort, only when the exact `YOM_CONTRACT_DETAILS=text|json`
environment value selects them, and only for a failed top-level
integer equality in a `requires`/`ensures` clause. The text line
is `contract details: left=L right=R` plus ` LABEL=VALUE` per
input (at most four inputs, labelled by parameter identifier or
`old(path)`, single spaces, one LF). The structured line is a
version-1 JSON object with fields `v`, `kind`
(`precondition`/`postcondition`), `function`, `line`, `column`
(1-based clause start), decimal-string `left`/`right`, and
`inputs` as `{label, value}` records in predicate use order;
values are canonical base 10 at each operand's declared width and
signedness. Either line, including LF, is limited to 2048 bytes
and is omitted entirely on formatting failure or excess. Default
output (unset, empty, unknown or differently-cased mode values)
is the fatal line alone and leaks no values; raw source, string
values and aggregate contents are never included. The
interpreter returns the same fields structurally through
`run_main_with_details` (explicit `DetailMode` per run, no
environment access), and the Phase 1 native fatal-line shape,
clause span and category above are preserved byte for byte.

Add contracts query and versioned verification/enforcement fields per CONTRACTS.md. Never report a passing test as proof.

Stage 6 iteration (ADR-041; no new diagnostic codes): syntax errors in a
`for` header, malformed `..` range, missing `in`/source/range end or block use
existing parser codes (`E1101`/`E1104`/`E1102`), and a late loop invariant is
`E2020`. Non-iterable sources, `for mut` over a range or `Map`/`Set` keys,
`for mut` over an immutable/read-only source (`E2004`), a custom `Iterator`
source without `move`, a borrowed temporary source or an invalid generic
iterator use report `E2007`/`E2004`/`E2032`; range bound mismatch or literal
width conflicts report `E2005` (adapting literal bounds). Moving,
taking, returning, storing, pushing or otherwise escaping a borrowed loop
binding/root is `E2001`; mutating or assigning a read loop binding is `E2004`
(or `E2010` for a `mut` argument); root conflicts in loop bodies/invariants
and nested loops are `E2021`; a missing symbolic `Iterator[E]` bound is
`E2030`; ambiguous multiple-item iterator bounds are `E2031`. Loop invariants
reuse `E2020` (placement), `E2012` (non-bool predicate), `E2013`/`E2020`
(impure predicate/call) and `E2019` (`old` misuse). Malformed-MIR iteration
instructions and scoped-borrow metadata (wrong source/type/mode/root,
uninitialized array root, live Take destination, found-false-edge or forged
output use, bad/out-of-order/reused writeback pairing or missing writeback,
active slot mutation, aliasing operands, destination replacement or
borrowed-local moves/stores/returns/drops/takes, Read-binding and read-derived
view mutations, `buffer_push` through a Read view and post-loop writebacks)
are `E9000` invalid MIR at the offending instruction/span, before execution
or codegen. Array writeback additionally bounds-checks its verified length
at runtime.
