# Diagnostics

Stable diagnostic codes, human message and structured JSON. UTF-8 byte offsets half-open; line/column 1-based Unicode scalar positions; LSP adapter converts negotiated encoding. Example:
```json
{"schema_version":1,"diagnostics":[{"code":"E2001","severity":"error","message":"use after move","span":{"file":"src/main.yom","start":42,"end":46},"related":[],"fixes":[]}]}
```
Fixes contain replacement span/text and applicability; never claim speculative repair is safe. Query commands `yom inspect --symbols|--types|--callgraph|--dependencies|--ownership|--allocations --json`; output envelope schema_version, compiler_version, query, data, diagnostics. Symbol IDs stable within snapshot, not across arbitrary edits. Allocation query reports static sites, not measured counts; dynamic call graph marked incomplete. No execution of user code for inspection. Version breaking changes explicitly.

Add contracts query and versioned verification/enforcement fields per CONTRACTS.md. Never report a passing test as proof.
