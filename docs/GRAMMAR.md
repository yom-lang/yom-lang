# Grammar

## Alpha 5 declaration headers (P4.01)

After the name of a module-level `fn`, `struct`, `enum`, `trait` or `impl`,
the parser accepts an optional `type_params` list. Each parameter may list
trait bounds after `:` separated by `+`:

```ebnf
type_params = "[" type_param { "," type_param } "]" ;
type_param = identifier [ ":" type { "+" type } ] ;
```
For example, `struct IntPair:` can generalize to `struct Pair[A, B]:`
with field types `A` and `B`. Square brackets match `Option[T]`; here
they introduce names rather than supply arguments. No empty list, trailing
comma, method-level parameters or generic resources.

P4.02 recognizes explicit arguments on a named call:
`identifier "[" type { "," type } "]" "(" ... ")"`. For example,
`identity[u8](1)` supplies one type. Without the following call, `a[i]`
is still indexing. See [inference and the execution gate](TYPE_SYSTEM.md).

## Alpha 5 trait declarations (P4.04)

`trait`, `impl` and `extends` are reserved keywords (ADR-032).
`Self` is a compiler-known type name inside trait signatures; it is reserved
against struct, resource, enum and type-parameter declarations (`E2023`).

```ebnf
trait_decl = [ "pub" ] "trait" IDENT [ type_params ] [ "extends" type { "+" type } ] ":" NEWLINE INDENT
              { trait_method } DEDENT ;
trait_method = "fn" IDENT "(" ( "self" | "mut self" )
                { "," param } ")" [ "->" type ] NEWLINE
                [ NEWLINE INDENT { contract_clause } DEDENT ] ;
```

A trait body contains signatures only: no method body and no trailing colon.
Contracts under a signature are indented one level further and use the same
`requires`/`ensures` syntax as functions. Supertrait references use
`extends` with `+` separators.

Trait implementations use the same keyword and ordinary method bodies:

```ebnf
impl_decl = "impl" [ type_params ] type "for" type ":" NEWLINE INDENT
            { "fn" IDENT "(" ( "self" | "mut self" )
              { "," param } ")" [ "->" type ] ":" block } DEDENT ;
```

`for` is contextual in this position (an identifier token), not a reserved
keyword yet.

## Core EBNF (foundation subset)
```ebnf
module = { import | function | test } EOF ;
import = "import" path NEWLINE ;
path = IDENT { "." IDENT } ;
function = [ "pub" ] "fn" IDENT "(" [ params ] ")" [ "->" type ] ":" block ;
params = param { "," param } ;
param = IDENT ":" type ;
type = IDENT ;
test = "test" STRING ":" block ;
block = NEWLINE INDENT statement { statement } DEDENT ;
statement = binding NEWLINE | assignment NEWLINE | expr NEWLINE
          | "return" [ expr ] NEWLINE | "assert" expr NEWLINE
          | "if" expr ":" block [ "else" ":" block ]
          | "while" expr ":" block | ("break" | "continue") NEWLINE ;
binding = ("let" | "var") IDENT [ ":" type ] "=" expr ;
assignment = IDENT ("=" | "+=" | "-=") expr ;
expr = PrattExpression ;
```
Pratt precedence low to high: or; and; equality; comparison; addition/subtraction; multiplication/division/remainder; prefix not/minus; postfix call/member/index. Binary operators left associative; chained comparisons rejected initially. Assignment is a statement, not expression. Lexer emits INDENT/DEDENT using stack, ignores blank/comment-only lines, emits pending DEDENT at EOF.

Strings support escaped quote, backslash, newline, tab and NUL (`\0`). Invalid escapes and raw NUL bytes in source are rejected. Later grammar extensions require positive and negative parser fixtures before adoption. Extended syntax in other specifications is normative intent but not yet a complete formal grammar.

## Phase 2 syntax additions (P2.09-P2.18)

The Phase 2 language extends the foundation grammar (and supersedes the Phase 1
reserved-keyword rule for `invariant`/`old` where noted):

```ebnf
module = { import | pub_struct | struct | function | test } EOF ;
pub_struct = "pub" struct ;
struct = "struct" IDENT ":" NEWLINE INDENT
         { field | invariant | method } DEDENT ;
field = IDENT ":" type [ "=" expr ] NEWLINE ;
invariant = "invariant" expr NEWLINE ;   (* struct invariants may appear in struct bodies; loop invariants must precede loop statements *)
method = [ "pub" ] "fn" IDENT "(" receiver [ "," params_tail ] ")" [ "->" type ] ":" function_body ;
receiver = "self" | "mut" "self" ;
type = IDENT | "[" type ";" usize "]" ;
binding = ("let" | "var") IDENT [ ":" type ] [ "=" expr ] ;  (* uninitialized var requires type *)
while = "while" expr ":" NEWLINE INDENT { invariant } statement { statement } DEDENT ;
expression additions:
  struct_literal = IDENT "{" [ IDENT ":" expr { "," IDENT ":" expr } ] "}" ;
  array_literal  = "[" [ expr { "," expr } ] "]" ;
  array_repeat   = "[" expr ";" usize "]" ;
  old_capture    = "old" "(" expr ")" ;   (* valid only in ensures *)
assignment target = IDENT | postfix_member | postfix_index ;
```

## Phase 3 syntax additions (P3.01 parameter ownership modes)

```ebnf
param = [ "mut" | "take" ] IDENT ":" type ;
call_argument = [ "mut" | "move" ] expr ;   (* only directly inside a call argument list *)
```

`mut` is the existing keyword; `take` (in declarations) and `move` (in
arguments) are contextual identifiers, preserved for compatibility: a
parameter named `take` is written `take: T` (read) or `take take: T`
(take), and a variable named `move` passed plainly (`f(move)`,
`f(move, x)`, `f(move + 1)`) is still an ordinary read. A `mut`/`move`
modifier is recognised only in those two positions; anywhere else it is
an ordinary (misplaced) expression and is rejected. The checker (not
the parser) requires the operand of an explicit mode to be a plain
named binding and the written mode to match the parameter, so
unsupported forms such as `f(move x.y)` or `f(mut x + 1)` are diagnosed
instead of being read as different expressions. Method receivers are
unchanged (`self` reads, `mut self` mutates); there is no `take self`.

## Phase 3 syntax additions (P3.22 everyday simplicity)

```ebnf
statement = "if" expr ":" block [ "else" ":" block
                                  | "else" "if" expr ":" block { "else" "if" expr ":" block } [ "else" ":" block ] ] ;
```

`else if condition:` is exactly the existing nested `if` inside the
implicit `else:` block, written without extra indentation: it parses to
the same statement tree as the expanded form, each arm has its own
scope, conditions evaluate once in order until one succeeds, and an
optional final `else:` handles no match. There is no `elif` keyword and
legacy nested `else:` blocks remain valid. Each implicit `else if`
block counts toward the shared 128-level block bound exactly like the
expanded form, including mixed nesting with `while` blocks, so a chain
that would exceed the bound reports `E1108` once and recovers at EOF
instead of recursing without bound. `len` and `to_string` are ordinary
call syntax, not keywords (see LANGUAGE).

## Phase 3 syntax additions (P3.06 enums, ADR-012)

```ebnf
module = { import | pub_struct | struct | pub_enum | enum | function | test } EOF ;
pub_enum = "pub" enum ;
enum = "enum" IDENT ":" NEWLINE INDENT variant { variant } DEDENT ;
variant = IDENT [ "(" [ type { "," type } ] ")" ] [ "=" INT ] NEWLINE ;
enum_construction = IDENT "." IDENT [ "(" [ expr { "," expr } ] ")" ] ;
```

`enum` is a reserved keyword exactly like `struct`. Payload entries are
positional types with no field names and no defaults; a variant with no
payload may omit the parentheses (`Red`) or write `Red()`. `= INT` is an
explicit non-negative decimal discriminant literal: a negative or
non-integer discriminant token reports `E1101` at that token with the
message `expected a non-negative integer discriminant, found \`...\``.
A missing newline or missing indented body after the colon reports
`E1102`; any other malformed body item reports `E1101`
(`expected an enum variant`). The discriminant range, duplicate and
overflow rules are semantic (`E2022`, ADR-012), not parser rules.
Construction is `Enum.Variant` (unit variants; `Enum.Variant()` is
equivalent) or `Enum.Variant(args...)` with positional payload
arguments; `match` is not reserved and pattern matching is not part of
P3.06. Enum array element types (`[Color; 2]`) are not added by the
grammar change and remain `E2006` in checking.

## Phase 3 syntax additions (P3.07 exhaustive matching, ADR-013)

```ebnf
match_stmt = "match" expression ":" NEWLINE INDENT arm { arm } DEDENT ;
arm = "case" IDENT "." IDENT [ "(" [ IDENT { "," IDENT } ] ")" ] ":" suite ;
```

`match` and `case` are reserved keywords (exactly like `enum` in P3.06).
A suite is the usual indented block. The arm list counts as one block
level and each arm suite as another toward the shared 128-level block
bound, so deeply nested matches report `E1108` once and recover at EOF.
Unit parentheses are optional (`case Shape.Empty:` and
`case Shape.Empty():` are the same arm; the checker still requires the
binding count to match the variant's payload arity, `E2010`). There are
no guards, wildcards, fallthrough, nested patterns or expression forms:
anything else after a pattern (such as `if`) is `E1101`, a stray `case`
outside a `match` is `E1101`, and a trailing comma in the bindings is
`E1101` like other lists. `_` is an ordinary identifier with no special
meaning. Missing or repeated variants, a wrong enum qualifier and
unknown variants are semantic `E2022` diagnostics, not parser rules.

## Phase 3 syntax additions (P3.11 resources, ADR-021)

```ebnf
module = { import | pub_struct | struct | pub_resource | resource | pub_enum | enum | function | test } EOF ;
pub_resource = "pub" resource ;
resource = "resource" IDENT ":" NEWLINE INDENT { field | invariant | method } DEDENT ;
```

`resource` is a contextual identifier, not a keyword: only the
top-level declaration head `resource Name:` (optionally preceded by
`pub`) is special, and the body reuses the struct syntax exactly —
fields with optional defaults and methods, including the mandatory
destruction hook `fn close(mut self)`. Everywhere else `resource`
stays an ordinary identifier (a struct, function, parameter or local
may be named `resource`), and a `struct resource:` declaration is an
ordinary struct. Zero-field resources write the same head with a body
containing only their methods. Resource construction reuses the
struct-literal spelling `Name { field: value }` (including `Name {}`),
and there is no call syntax for the hook: `owner.close()` parses as an
ordinary method call and is rejected semantically with `E2026`
(ADR-021), never by the grammar. A malformed head such as a bare
`resource:` is an ordinary syntax error (`E1101`).

## Phase 3 syntax additions (P3.12 scoped resource blocks, ADR-023)

```ebnf
statement = "with" IDENT "=" expr ":" block ;
```

`with` is a contextual identifier, not a keyword: it is recognised
only at statement start immediately before an identifier (the
binding name). Everywhere else it stays an ordinary identifier —
a variable named `with`, an assignment target `with = ...` (or
`with.field = ...`), a call `with()`, a parameter or a function
named `with` all keep their existing meaning. There is no type
annotation, binding list, optional body or `as` form. The suite is
one ordinary indented block level toward the shared 128-level
block bound, so 128 nested `with` suites parse and the 129th
reports `E1108` once and recovers at EOF. A missing `=` or `:`
after the initializer is `E1101`, a missing initializer
expression is `E1104`, and a missing indented suite is `E1102`;
recovery keeps the suite (when one is present) and the following
statements. Whether the initializer actually produces an owned
direct resource, and whether the scoped owner is moved out of the
suite, are semantic checks (`E2026`/`E2001`), not parser rules.

## Phase 3 syntax additions (P3.26 bundled imports, ADR-015)

No grammar change: `import = "import" path NEWLINE` and member-call
expressions are reused exactly as written before. What changes is
resolution, not syntax — a direct `import std.NAME` binds its final
segment as a module-scope qualifier, and `qualifier.export(args...)`
is the existing member-call form resolving by symbol identity to the
exported function (never a method call with a receiver, and never
recognized by matching the `math.min` spelling). Parsing alone still
accepts any dotted path; `check`/`build`/`run`/`test` report unknown
modules and missing or private exports as `E2024`.

## Phase 3 syntax additions (P3.08 concrete `Option`, ADR-016)

```ebnf
type = IDENT | "[" type ";" usize "]" | IDENT "[" [ type { "," type } ] "]" ;
option_construction = "Option" "." ("Some" "(" expr ")" | "None" [ "(" ")" ]) ;
```

No new keyword is introduced: `Option`, `Some` and `None` are ordinary
identifiers. The bracket application is a *type* form only; the checker
accepts exactly one payload type for the compiler-known name `Option`
(`Option[int]`, `Option[Option[string]]`, `Option[[int; 2]]`) and rejects
every other application (`Option`, `Option[]`, `Option[int, string]`,
`Shape[int]`; `Result[T, E]` is the P3.09 form below) with `E2006`, without treating the
brackets as general generics. Bracket applications share the existing
128-level type-nesting budget with array types: exceeding it reports
`E1108` once and recovers at the matching `]`. A trailing comma in the
argument list is `E1101` like other lists. `Option.Some(expr)` requires
exactly one argument (`E2010` otherwise) and `Option.None` takes none
(bare and `Option.None()` are the same value). An existing declaration
named `Option` keeps its ordinary meaning: `Option.Some(...)` on a user
enum named `Option` is that enum's construction, a local or parameter
named `Option` shadows the fallback in expression position, and neither
is reinterpreted. Enum array elements stay rejected: `[Option[int]; 2]`
is `E2006`. Pattern arms reuse the P3.07 spelling with the `Option`
qualifier resolving to the matched specialization.

## Phase 3 syntax additions (P3.09 concrete `Result`, ADR-016)

No new syntax form and no new keyword are introduced: `Result`, `Ok` and
`Err` are ordinary identifiers, and the bracket application and qualified
construction/pattern forms are the ones above. The checker accepts
exactly two payload types for the compiler-known name `Result`
(`Result[int, string]`, `Result[void, string]`,
`Result[Option[int], string]`), of which only the first may be `void`;
bare `Result`, `Result[]`, any other argument count, a `void` error
payload and applications of any other name are `E2006`, and bracket
applications share the 128-level nesting budget (`E1108`). Construction
is `Result.Ok(...)`/`Result.Err(...)` (a `void` success also writes bare
`Result.Ok` or `Result.Ok()`, exactly like a unit enum variant); with a
concrete expected `Result[T, E]` the arity must be one for `Ok` (zero
when `T` is `void`) and one for `Err` (`E2010` otherwise, including
explicit `mut`/`move` payload arguments), payload types must match
(`E2005`) and unknown variants are `E2022`. Neither constructor infers
the other payload side: without an expected type from an annotated
binding, assignment, return, call argument, field initializer or nested
constructor the construction is `E2006`. An existing declaration named
`Result` keeps its ordinary meaning in type, expression and pattern
positions (a decorated `Result[...]` beside a user `Result` type is
`E2006`), a local or parameter named `Result` shadows the fallback
lexically, and lowercase contract `result` is unaffected. Enum array
elements stay rejected: `[Result[int, int]; 2]` is `E2006`. There is no
`?` operator in this step (propagation is P3.10, below).

## Phase 3 syntax additions (P3.23 interactive input, ADR-020)

No new syntax form and no new keyword are introduced: `InputError`,
the variant names, `io`/`convert` qualifiers and the `Result[...]`
type applications are ordinary identifiers and existing forms
(imports, qualified construction/call, type applications, patterns).
`InputError` in type position is the bare identifier form (any
`InputError[...]` application is `E2006`, like other non-generic
names); in value/pattern position it is the existing
`Enum.Variant` qualified-construction and `case Enum.Variant:`
arm forms, resolving to the synthesized enum only when no lexical
binding of that name is visible. The trusted spellings
`__read_line`/`__byte_at` are ordinary identifiers too: they are
names a bundled source may call only because resolution binds them
under its catalog capability, never a grammar-level privilege, and
no matching filesystem path confers anything.

## Phase 3 syntax additions (P3.10 postfix propagation, ADR-018)

```ebnf
postfix_expr = primary_expr { call | member | index | "?" } ;
```

No new keyword is introduced: `?` is a single-character postfix token
in the existing postfix chain, tighter than every binary operator, so
`quantity(n)? + 1` propagates before the addition and `value?.field`,
`value?[0]` and `make()?.method()` apply the following postfix to the
success payload. Repeated `?` nest (`value??` on a nested `Result`).
Each `?` node counts toward the shared 128-node expression budget, so
a chain of 200 `?` reports `E1108` once and recovers. A leading `?`
with no operand is `E1104`. The parser accepts `?` after any postfix
expression; whether the operand is a `Result`, the enclosing function
may propagate, and a `void` success is being stored are semantic
diagnostics (`docs/TYPE_SYSTEM.md`), not parser rules. `?` is not a
type form and cannot appear in a type annotation or as an assignment
target on its own (an assignment target is still a name, field or
element; `arr[check()?]` keeps `?` inside the index expression).

## Phase 3 syntax additions (P3.31 multiline contract clauses, ADR-025)

```ebnf
requires = "requires" contract_predicate NEWLINE ;
ensures = "ensures" contract_predicate NEWLINE ;
invariant = "invariant" contract_predicate NEWLINE ;
contract_predicate = expr ;   (* one logical line; see continuation rule *)
```

A contract predicate (`requires`, `ensures`, structure/loop
`invariant`) is one logical line that may span physical lines after a
trailing binary operator, at delimiter depth zero only. The logical
newline is suppressed only after an infix arithmetic (`+`, `-`, `*`,
`/`, `%`), comparison (`<`, `<=`, `>`, `>=`) or equality (`==`, `!=`)
operator, or after `and`/`or`. A `-` continues the clause only when it
is infix; a unary minus (and the prefix `not`, member access, `?`,
assignment operators, or an operator leading the next line) never
does. The operand line must be indented more deeply than the clause
keyword's line by one or more four-space units, measured from that
first line throughout the clause; it pushes no suite level and emits
no `INDENT`. A completed expression ends the clause. Trailing
comments and intervening blank/comment lines are ignored. Inside
delimiters the existing suppression rule is unchanged, and ordinary
statements gain no continuation.

A continuation line at or left of the clause indent ends the clause
at the suppressed newline, as does a new clause keyword at any
indent: the operand is missing (parser `E1104` at the missing
expression) and the following logical line is kept intact. A
continuation indent that is not the clause indent plus a multiple of
four spaces reports the lexical `E1003` at the leading whitespace,
and tabs report `E1002`, exactly as elsewhere. The clause span runs
from the keyword through the end of the predicate across every
physical line; subexpression spans are unchanged, and the shared
expression nesting/node budgets apply to the whole logical
expression.

`struct`, `mut`, and `self` are keywords in Phase 2 (`enum` becomes reserved
in P3.06; `match`/`case` in P3.07; see the sections above). Structure invariants may
appear inside struct bodies; loop invariants must precede loop body statements
(late loop invariants report `E2020`). `old(expr)` is valid only in `ensures`
and initially captures only copyable scalar parameter/field projections;
invalid captures report `E2019`. Array type/repeat/aggregate sizes are bounded
by the Phase 2 compiler limits (`MAX_ARRAY_LENGTH`, `MAX_AGGREGATE_BYTES`) and
oversized layouts report `E2008`/`E2017` instead of wrapping or panicking.
Assignment remains a statement, not an expression.

Parser nesting is bounded at 128 levels (P2.24). Nested `if`/`else` and
`while` blocks share one block-depth counter — loop invariants are parsed as
part of their `while` block and add no level of their own, a `test` body
counts as one block level (as it always has), and a function body adds no
level. Exceeding the block limit reports `E1108` and recovers by jumping to
EOF, so enclosing parsers unwind with that single diagnostic. Nested
array-type wrappers (`[T; N]`) are bounded by the same 128-level limit
separately; exceeding it reports `E1108`, skips to the matching `]`, and
parses the rest of the line normally. Both forms recover without unbounded
recursion.

Field-default expansion is bounded before predicate inspection or lowering
(ADR-007). A field default that directly or indirectly selects itself
through omitted struct-literal fields is a cyclic default expansion and
reports `E2017` at the selecting literal, with a short cycle path: supplying
the field explicitly (for example `S { x: 1 }.x` as the default of `S.x`)
terminates the selection, repeatedly selecting an acyclic default is not a
cycle, and ordinary calls are not followed into callee bodies — literals
inside call arguments still select defaults. Acyclic expansion is also
bounded: one expanded path may contain at most 128 expression nodes
(counting the surrounding expression and nested default expressions), and
all implicit substitutions together may introduce at most 100,000
expression nodes per module, counting each occurrence — including those
inside declared defaults and predicates, and unrelated source expressions
not at all. Exceeding either bound reports `E2017` (as a depth or size
failure, at a relevant literal) and fails closed without lowering, rather
than truncating evaluation or skipping a contract check.

P1 extension: function body begins with zero or more `requires expr NEWLINE` clauses followed by zero or more `ensures expr NEWLINE` clauses, then ordinary statements. Reserve requires, ensures, invariant and old; result is contextual. Later invariant and old grammar follows CONTRACTS.md and phase review.

Formal P1 function-body extension (clauses are valid only in this prefix; `if`/`while`/`test` blocks are unchanged):
```ebnf
function = [ "pub" ] "fn" IDENT "(" [ params ] ")" [ "->" type ] ":" function_body ;
function_body = NEWLINE INDENT
                [ requires { requires } ]
                [ ensures { ensures } ]
                { statement }
                DEDENT ;
requires = "requires" expr NEWLINE ;
ensures = "ensures" [ "Result." IDENT ":" ] expr NEWLINE ;
```
The prefix must be contiguous and requires must precede ensures; misplaced or out-of-order clauses are rejected with `E1106`. `invariant` and `old` are reserved keywords rejected in Phase 1 with `E1107`; `result` is not a keyword and is a read-only contextual pseudo-binding only in `ensures` of non-void functions (`E2014` outside that scope). Contract expressions are pure per the Phase 1 whitelist (`CONTRACTS.md`); calls are rejected with `E2013`, non-bool clauses with `E2012`. A `function_body` indented block must contain at least one clause or statement; a `void` body may consist only of clauses and ends with an implicit void return (see `CONTRACTS.md`). `block` for `if`/`while`/`test` is unchanged and accepts no clauses. P3.32 extension (ADR-025): an `ensures` clause may carry an outcome selector `Result.<identifier>:` before its predicate; only that exact head (`Result`, `.`, identifier, `:`) is selector syntax, so an ordinary constructor-headed predicate such as `ensures Result.Ok(1) == result` keeps its expression meaning. A selector binds no payload: `Result.Ok(value):` is `E1101`, as is a selector head in `requires` or in a structure/loop `invariant`; a selector followed by no predicate is `E1104`. The tag name is carried as syntax metadata for the checker, which rejects an unknown tag or a non-`Result` return with `E2027` (see `CONTRACTS.md`).

## Stage 6 iteration syntax (ADR-041)

```ebnf
for_stmt = "for" [ "mut" ] IDENT "in" [ "move" ] iterable ":" NEWLINE
           INDENT invariant_clause* statement* DEDENT ;
iterable = expr ".." expr | expr ;
```

`for`, `in` and `move` stay contextual identifiers: at statement start, `for`
followed by `[mut]` IDENT `in` begins a loop header; elsewhere those words
remain ordinary names (and `for`/`move` may be local variables or function
names). In the source position, `move` is the consuming prefix only when it
starts an iterable operand; a following postfix or infix continuation (`.`,
`?`, a binary operator, or an immediately adjacent `(`/`[`) keeps it as the
binding `move` (`for x in move.items`, `for x in move(xs)`, `for x in move + 1`,
while `for x in move [7, 8]` and `for x in move xs` consume the source).
`..` is one token and is meaningful only as the whole iterable source
of a `for` header: it denotes an exclusive-next integer range `start..end`,
has no value type of its own, and cannot be stored, passed or printed
(`for x in 0..3` is valid; `let r = 0..3` is a syntax error). Inclusive
`..=` is not part of the grammar. The loop binding is scoped to the loop body
and each iteration; it is not in scope in the header's source expression or in
loop invariants. As with `while`, invariants must precede body statements
(a late invariant reports `E2020`), and the shared 128-level block/nesting
budget applies. `break` and `continue` target the nearest loop. The source
expression (both range bounds in left-to-right order, or the single iterable)
is evaluated exactly once before entry invariants run.
