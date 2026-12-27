# Diagnostics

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

Codes added by P3.26 (ADR-015): `E2024` (error) — an import cannot be
resolved from the bundled catalog (unknown module or unsupported path,
reported at the whole import), a qualified name is not a public export
of its module (missing or private, reported at the member name), or a
bundled source uses an unsupported shape. Each bundled file keeps its
own source identity, so spans in bundled code render against the
bundled file name (`std/math.yom`) and spans in user code against the
user file; `E2024` fails the command like other errors (no artifact).

Codes reused by P3.08 (ADR-016; no new code is allocated): `E2006`
(unknown/invalid type) — `Option` used alone or with the wrong number
of type arguments, a `void` or unresolved payload, a type application
of any other name (including `Result[...]` spellings, not yet
implemented), a user type named `Option` given type arguments, an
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

Add contracts query and versioned verification/enforcement fields per CONTRACTS.md. Never report a passing test as proof.
