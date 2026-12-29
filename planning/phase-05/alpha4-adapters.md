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
Process dispatch remains blocked on cancellable reader approval.
Full task acceptance dependencies still apply.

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
