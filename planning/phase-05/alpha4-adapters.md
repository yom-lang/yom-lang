# Alpha 4 parallel implementation order — 2026-12-29

Owner authorized early parallel implementation on `dx/alpha3`. Keep phase
and task acceptance dependencies. [Interfaces](alpha4-interfaces.md) govern
inputs, outputs, errors and fixtures. Each row is a bounded first checkpoint.

| Track | Files | Validation and boundary |
|---|---|---|
| P5.13 | Existing files plus `stdlib/std/env.yom`, CLI template, catalog expectations and docs. | Promote the accepted five wrappers into the only production catalog. Retire feature switches. Run `os_env` on both hosts. Lookup is separate. |
| P5.11 | `crates/yom-mir/src/interpret/fs.rs` | Private Rust file adapter with real temporary files, missing parent, directory, UTF-8/BOM/NUL, exact/over limit, truncation and partial failure. |
| P5.13 lookup | `crates/yom-mir/src/interpret/env.rs` | Private Rust lookup adapter, invalid names, empty vs absent, child-only environment, native text and host case. |
| P5.14 | `crates/yom-mir/tests/process_host.rs`, `planning/phase-05/process-host.md` | Native child fixture and cancellation design for review before dispatch. Binary streams, large simultaneous output, nonzero exit, argv, inherited pipe. No shell. |
| P5.15 | `crates/yom-mir/src/interpret/json.rs` and `interpret/json/**` | Private Rust JSON value engine per ADR-030. All D-A4-3 boundaries and malformed cases. No unsafe Rust. |
| DX.09/10 project support | `crates/yom-driver/src/editor/project.rs`, `planning/phase-05/editor-project.md` | First implement pure per-source snapshot/overlay and UTF-16 mapping fixtures for already authorized local files. Design explicit trusted-root loader, resolver, CLI and VS Code integration before disk reads. Cover the project editor matrix in alpha4-interfaces. |

Lead wires private modules in `interpret.rs` and `editor.rs`. No host effects
in analysis. Run `rbuild cargo test --locked -p yom-mir -p yom-driver --lib`,
`rbuild cargo test --locked -p yom-mir --test process_host`, `rbuild --profile check`
and dual-host Actions alpha3.yml; add `rbuild --profile editor` for client
integration. Review native parity before publishing additional operations.
First application uses decimal settings across two invocations, then JSON.

## First checkpoint validation

`c6f2076c0503a504884df470afdbf5b46adef41e` passed `rbuild --profile check`
(`20261229T113806Z-00bde23fd887`) and [Actions](https://github.com/yom-lang/yom-lang/actions/runs/52512592077)
(Windows `162461820101`, Linux `162461819760`). This covers the production
argument catalog, private adapter tests, process fixtures and editor snapshots.
The [Restock run](https://github.com/yom-lang/yom-lang/actions/runs/52513318944)
at `6617fe1a8481139ec46983f397c9b33e3830c246` passed on Windows `162464227711`
and Linux `162464227189` with the target supplied on the command line.

Independent review accepted production arguments and requested corrections
on the private rows. Extend the above files to `crates/yom-cli/src/lsp.rs`
and `crates/yom-driver/src/editor.rs` for shared LF, CRLF and CR positions.
Check invalid filename errors, injected host case and first match, JSON
prefix-chain capacity and duplicate offsets, Windows DWORD status, and
document mandatory wait-error injection and snapshot-only graph analysis.
Re-run the workspace and editor profiles and dual-host CI before acceptance.

Corrections at `81c9e64bbda5229a8921b20b473995d8e1a8bdb5` passed
`rbuild --profile check` (`20261229T115939Z-a365f1fed08d`),
`rbuild --profile editor` (`20261229T120132Z-68e79af57fe1`) and
[Actions](https://github.com/yom-lang/yom-lang/actions/runs/52515918046)
(Windows `162472998116`, Linux `162472997240`). These runs exercise
internal file and lookup adapters, not calls from Yom programs.

Independent re-review **ACCEPT** through `81c9e64`: production arguments,
Restock, private file/lookup/JSON engines, child fixtures and cancellation
design, editor snapshots and integration design. At native integration,
compare Windows injected name matching with OS Unicode case tables.
Process dispatch at that checkpoint awaited cancellable reader approval.
Full task acceptance dependencies still apply.

## Parallel process and project editor integration

Owner directed implementation of both tracks in parallel. Use
[Option B](process-host.md) with the narrow polling boundary documented
in ADR-029. In addition to P5.14 files, synchronize the CLI starter
`AGENTS.md`, `docs/{AI_AGENTS,GETTING_STARTED,RELEASE_README}.md` and
the [project editor work order](editor-project.md). Validate Windows and
Linux before acceptance. Before: `import std.process` failed with E2024.
After: `process.run(path, args)` uses existing `Result` matching. Beginners
need to distinguish launch failure from nonzero exit, not learn new syntax.

## P5.11/P5.13 production integration

Extend allowed files to `crates/yom-{resolve,types,hir,mir,ownership,runtime,codegen,driver,cli}/**`,
`stdlib/std/{env,fs}.yom`, `docs/stdlib/{env,fs}.md`, `docs/STDLIB.md`,
`docs/ADR-029.md`, `examples/restock/**`. Use the exact three signatures
and errors from alpha4-interfaces. Reuse the EnvOp descriptor pipeline:
Get, ReadText, WriteText, read-only string parameters. Grant only the
validated module's operations; verify nested canonical shapes, ownership,
and contract exclusions. C ABI `int64_t yom_env_get(name,out,line,column)`,
`yom_fs_read_text(path,out,line,column)`, `yom_fs_write_text(path,text,line,column)`
with borrowed UTF-8 strings, `char **out` for newly owned successes and
`int64_t` coordinates. Private status -1 success, -2 absent (lookup only),
otherwise the exact nonnegative error tag. Clear out on absence/error.
No sentinel is observable from Yom. Interpreter uses injected environment
and real scoped files. Validate CLI/driver `os_host` fixtures for absent,
empty, Unicode, invalid names, missing, invalid text/path, limits, truncation,
no effects during check, propagation and Restock across two invocations.
Run focused tests, workspace check and dual-host CI, then independent review.

Working-tree validation before the integration commit: native runtime 3 tests
(`20261229T122211Z-092d9eba4e99`), MIR env verification 32 tests
(`20261229T123032Z-af1607aa1b08`) and full workspace check including
formatting, clippy, build and all tests (`20261229T123908Z-00eb73fccd8b`,
`build_exit=0`).

Integration review first requested no-effects check/editor coverage, native
invalid-text and Windows non-ASCII case parity, template catalog limits and
comment cleanup. `6765d99` adds these; targeted driver tests passed
(`20261229T131254Z-958c02022f41`, `20261229T131321Z-2a4ea150e5a3`), final
workspace check passed (`20261229T131447Z-555a76bc6202`) and
[dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/52528366578)
passed (Windows `162515136394`, Linux `162515136751`). Independent re-review
**ACCEPTED** production host integration through `6765d99`.

## P5.15 production JSON integration

ADR-030 accepts the JSON representation and D-A4-3 operation contract. Extend
the existing shared trusted-operation descriptor pipeline with eight JSON
operations (`parse`, `serialize`, `field`, `at`, `as_string`, `as_int`,
`as_bool`, `is_null`), all with read-only parameters. Public wrappers live in
`stdlib/std/json.yom` alongside the existing scalar helpers; private names are
`__json_parse`, `__json_serialize`, `__json_field`, `__json_at`,
`__json_as_string`, `__json_as_int`, `__json_as_bool`, `__json_is_null`.
The catalog grants `std.json` exactly its existing `__byte_at`/`__slice` plus
these eight operations; no other module receives JSON capacity. Preserve the
existing `quote_string`, `serialize_int`, `serialize_bool`, `serialize_null`
behavior and private `hex_pair` helper; exact catalog validation covers the
full export set and rejects extras, duplicates and changed signatures.

`JsonValue` is a new sealed non-Copy owner (handle slot, no literal or user
constructor, clone deep-copies, drop releases once, usable in locals, fields,
read/mut/take parameters, returns, Option/Result payloads, never direct array
elements). `JsonError` is a reserved Copy canonical enum with tags 0–8:
`InvalidSyntax(int)`, `TrailingData(int)`, `DuplicateKey(int)`,
`InvalidUnicode(int)`, `LimitExceeded(int)`, `InvalidText(int)`, `WrongKind`,
`NotInteger`, `OutOfRange`; tag/payload layout is u32 tag at offset 0 and int
payload at offset 8 when present, size 16, alignment 8. Preserve reservation,
shadowing, canonical transport, module merge and importer materialization.
Across local module boundaries allow direct JSON types and exactly
`Result[JsonValue, JsonError]`, `Result[Option[JsonValue], JsonError]`,
`Result[string, JsonError]`, `Result[int, JsonError]`,
`Result[bool, JsonError]`; reject unreviewed shapes with E2024.

Native C ABI (all parameters borrowed validated UTF-8 strings/handles):
`int64_t yom_json_parse(const char *text, YomJsonValue **out, int64_t *out_detail, int64_t line, int64_t column)`,
`char *yom_json_serialize(const YomJsonValue *value, int64_t line, int64_t column)`,
`int64_t yom_json_field(const YomJsonValue *value, const char *key, YomJsonValue **out, int64_t *out_present, int64_t line, int64_t column)`,
`int64_t yom_json_at(const YomJsonValue *value, int64_t index, YomJsonValue **out, int64_t *out_present, int64_t line, int64_t column)`,
`int64_t yom_json_as_string(const YomJsonValue *value, char **out, int64_t line, int64_t column)`,
`int64_t yom_json_as_int(const YomJsonValue *value, int64_t *out, int64_t line, int64_t column)`,
`int64_t yom_json_as_bool(const YomJsonValue *value, int64_t *out, int64_t line, int64_t column)`,
`int64_t yom_json_is_null(const YomJsonValue *value)`.
`serialize` returns a fresh owned string and can fail only by allocation trap.
The remaining fallible functions return `-1` on success and otherwise the
exact nonnegative `JsonError` tag; on error clear output pointers, and for
parse write the offset for tags 0–5 into `out_detail`. `field`/`at` report presence through
`out_present` and return a fresh independent subtree owner only when present.
Add `yom_json_clone`/`yom_json_drop` and descriptor leaf 8. Parse and
serialize must match the private Rust engine byte-for-byte on valid input,
error tag and offset, canonical serialization, limits, surrogate handling,
duplicate detection and extraction independence. `JsonValue` handles own
three tracked allocations (container, compact bytes, node table); clone and
present extraction allocate three, drop releases three, absent/error paths
leave tracked counts unchanged, and returned strings own one tracked
allocation. Interpreter and native layouts/cleanup must agree.

Validation: focused MIR JSON unit tests, new runtime JSON C probes, new
driver/CLI `os_json` fixtures for parse/round-trip/wrong-kind/typed errors,
forged MIR, move/clone/drop and allocation parity on interpreter and native,
8 MiB/depth/value boundaries and maximal common-prefix keys, no effects in
check/editor/failed builds, then `rbuild --profile check` and dual-host CI.
After the core passes, migrate `examples/restock` configuration to JSON with
typed recovery across invocations while preserving the existing decimal-use
fixture where still meaningful.

Implementation checkpoint: integrated types/descriptor/ordering, native C
engine, interpreter allocation parity, codegen shells, strict verifier and
catalog grants; Restock writes/reads `{"target":N}` with typed recovery.
`rbuild --profile check` passed `20261229T142801Z-05c9bd9a18b6` (runtime
`json_production` 6 tests, MIR `env_verify` 45 tests, native/interpreter
`os_json` fixture, CLI os_env Restock test) at `7e543e3`.
[CI](https://github.com/yom-lang/yom-lang/actions/runs/52542459215) passed on
both hosts (Windows `162563493550`, Linux `162563493974`). Independent review
accepted the implementation without blocking findings. P5.14 and P4 remain
prerequisites for formal P5.15 acceptance.
