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

Add contracts query and versioned verification/enforcement fields per CONTRACTS.md. Never report a passing test as proof.
