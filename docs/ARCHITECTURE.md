# Yom compiler architecture (Phase 0 freeze, P0.04)

Status: accepted as the Phase 0 crate-interface and dependency freeze
(2026-12-25), amended for Phase 1 by `docs/ADR-004.md` (resolver/type-checker
ordering and the Phase 1 crates). It elaborates `docs/COMPILER.md`,
`docs/IR.md` and `docs/DIAGNOSTICS.md` without changing language semantics.
Adding crates, reversing an edge, or allowing a layer to skip a safety pass
requires an ADR that updates this document first.

## Native library integration

Rust and C reuse is a design priority across the toolchain. Keep the
compiler's private runtime ABI separate from the proposed package boundary
in [ADR-033](ADR-033.md). Library adapters must pass through the same type,
ownership, contract and verification rules as other calls. The proposal
introduces no new crate edges.

## Pipeline

```text
source files
  -> yom-source          SourceMap, SourceId, Span/SourceSpan, line/column
  -> yom-lexer           tokens with spans, INDENT/DEDENT, lexical diagnostics
  -> yom-parser/yom-ast  AST with spans, parse diagnostics + recovery
  -> yom-resolve         symbols, scopes, name resolution
  -> yom-types           type checking, inference, primitive/generic types
  -> yom-hir             typed HIR with SymbolId and ownership category
  -> yom-mir             CFG MIR: locals, basic blocks, instructions, terminators
  -> yom-ownership       borrow validation, drop elaboration, RC insertion
  -> verification        MIR verifier + ownership invariants (VerifiedMir token)
  -> yom-codegen         Cranelift object emission from VerifiedMir only
  -> system linker       object + yom-runtime static archive -> executable
```

Rules fixed by `docs/COMPILER.md` and `docs/IR.md`:

- Every stage carries source spans; no stage discards or rewrites byte
  offsets. Diagnostics always render through `yom-diagnostics`.
- No backend may bypass safety passes. `yom-codegen` accepts only the opaque
  `VerifiedMir` value produced after MIR and ownership verification; there is
  no public `Mir -> object` API.
- Contracts are preserved through AST/HIR and lowered to validated MIR checks
  (`docs/CONTRACTS.md`, `docs/ADR-002.md`): explicit branches, failure
  terminators and shared return-check paths, with `old` captures as ordinary
  initialized locals. No option may silently disable checks.
- A failed compilation never produces an executable; only `yom-driver`
  coordinates object emission and linking, and only after every earlier stage
  succeeds with no error diagnostics.
- The reference MIR interpreter is an independent oracle inside `yom-mir`
  (data model + verifier + interpreter) and has no codegen or runtime
  dependency.
- Cranelift IR is a backend detail and must not appear in MIR, HIR or public
  crate interfaces.

## Crates and interfaces

`Phase` is the roadmap phase that introduces the production crate. Phase 0
creates only the crates marked "exists".

| Crate | Layer | Phase | Inputs -> outputs | Owns / contract | Must not |
|---|---|---|---|---|---|
| `yom-source` (exists) | 0 | 0 | path/text -> `SourceMap`, `SourceId`, `Span`, `SourceSpan`, `LineColumn`, `SourceError` | UTF-8 validation, map-local IDs, half-open byte spans, 1-based scalar columns; leaf crate | Depend on any other Yom crate; parse or diagnose |
| `yom-runtime` | 0 | 1 | runtime configuration/ABI calls -> allocator, RC, weak upgrade, strings, panic, IO, scheduler primitives | Standalone static archive with versioned internal C ABI; compiler/runtime versions must match; no hidden tracing GC; unsafe only with documented invariants | Depend on compiler crates; leak compiler data structures into ABI |
| `yom-diagnostics` (exists) | 1 | 0 | `Diagnostic` + `SourceMap` -> human text / schema-v1 JSON | Stable codes, severities, related notes, fixes, renderers; pure rendering | Lex/parse/type-check; perform CLI I/O; depend on pipeline crates |
| `yom-lexer` | 2 | 1 | `SourceFile`/`SourceMap` -> token stream with spans + lexical diagnostics | Indentation stack, INDENT/DEDENT, escapes, EOF dedent; no parsing | Resolve names, build AST, emit code |
| `yom-ast` | 2 | 1 | none -> AST node types carrying spans | Pure syntax data for foundation constructs; no symbols or types; depends only on `yom-source` | Depend on lexer/parser/resolve/types/diagnostics; resolve names or infer types |
| `yom-parser` | 3 | 1 | token stream -> AST + parse diagnostics | Precedence/associativity, statement/function/test grammar, error recovery without hanging | Type-check, resolve names, emit MIR |
| `yom-resolve` | 3 | 1 | AST -> symbol tables, resolved names (`SymbolId`) + diagnostics | Scopes, shadowing rules, duplicate/undefined name rejection | Type-check, lower to MIR, perform codegen |
| `yom-types` | 4 | 1 | AST + resolution/type annotations -> type representations, inference and checking results + diagnostics | Primitive types, literal range checks, Copy/Clone/Transfer/ShareSafe classification, generic representation later | Parse source; emit MIR; depend on codegen |
| `yom-hir` | 5 | 1 | resolved AST + types -> typed HIR | Typed expressions, resolved `SymbolId`, ownership category and spans; no CFG | Contain backend types; depend on parser/mir/codegen |
| `yom-mir` | 6 | 1 | typed HIR -> CFG MIR; MIR -> verification result / interpreter results | Typed locals, basic blocks, terminators, instructions, verifier, reference interpreter, `VerifiedMir` token | Depend on codegen/runtime; let unverified MIR reach codegen |
| `yom-ownership` | 7 | 2 | MIR -> borrow-checked, drop-elaborated, RC-inserted MIR / `VerifiedMir` + diagnostics | Enforce ADR-005 invariants (copy/move/borrow/drop/init, later Shared/Weak); reject before codegen | Parse; emit machine code; skip verification |
| `yom-codegen` | 8 | 1 | `VerifiedMir` + type layout -> object files | Cranelift lowering, ABI, object emission only; pinned Cranelift dependency | Accept raw MIR; depend on parser/resolve/CLI; bypass ownership/verifier |
| `yom-driver` | 9 | 1 | compile requests (entry, target, profile, mode) -> artifacts/diagnostics/query database | Pipeline orchestration, linking with the embedded `yom-runtime` archive from the same workspace build (`RUNTIME_ABI_VERSION` documents the internal ABI; no runtime lookup), error aggregation, no executable on error | Parse CLI arguments; print human/JSON output; depend on `yom-cli` |
| `yom-cli` (exists) | 10 | 0 | argv + output streams -> stdout/stderr + exit code 0/1/2/3 | Argument parsing, help/version, render diagnostics via `yom-diagnostics`, exit codes; thin wrapper over `yom-driver` | Contain compiler logic; depend on lexer/parser/types/mir/codegen directly |
| `yom-tools` | 10 | 7 | read-only queries / LSP requests -> versioned JSON data | Formatter, `inspect` queries (including `--contracts`), semantic database and LSP adapters sharing driver data; never executes user code for inspection | Mutate compiler state; bypass driver safety passes; write source for read-only queries |
| `yom-test-support` (exists, internal) | dev | 0 | snapshot directory/name/actual text -> assertion or update | Test-only helper, `publish = false`, zero external dependencies | Be a dependency of any production crate |

Notes on `yom-lexer` and `yom-ast`: `yom-ast` is a data-only crate depending on
`yom-source` for span types. `yom-lexer` does not depend on `yom-ast` (tokens
are its own output type), preventing a lexer/AST cycle.

## Dependency graph (allowed edges only)

Edges point from a higher layer to a strictly lower layer; no cycle is
possible.

```text
layer 0:  yom-source            yom-runtime (standalone)
layer 1:  yom-diagnostics -> yom-source
layer 2:  yom-lexer       -> yom-source, yom-diagnostics
          yom-ast         -> yom-source
layer 3:  yom-parser      -> yom-lexer, yom-ast, yom-source, yom-diagnostics
          yom-resolve     -> yom-ast, yom-source, yom-diagnostics
layer 4:  yom-types       -> yom-ast, yom-resolve, yom-source, yom-diagnostics
layer 5:  yom-hir         -> yom-ast, yom-resolve, yom-types, yom-source, yom-diagnostics
layer 6:  yom-mir         -> yom-hir, yom-types, yom-source, yom-diagnostics
layer 7:  yom-ownership   -> yom-mir, yom-hir, yom-types, yom-source, yom-diagnostics
layer 8:  yom-codegen     -> yom-mir, yom-types, yom-source, yom-diagnostics
layer 9:  yom-driver      -> yom-source, yom-lexer, yom-ast, yom-parser, yom-resolve,
                             yom-types, yom-hir, yom-mir, yom-ownership, yom-codegen,
                             yom-runtime, yom-diagnostics
layer 10: yom-cli         -> yom-driver, yom-diagnostics, yom-source
          yom-tools       -> yom-driver, yom-diagnostics, yom-source
dev only: yom-test-support -> (no Yom production crate may depend on it)
```

Phase 1 implements the layer 2-10 edges above for the native pipeline.
Dev-dependencies are `yom-test-support` for test snapshots and `serde_json`
for fixture/JSON assertions; `yom-test-support` is never a production
dependency.

## Dependency and boundary rules

1. **Acyclicity**: every normal dependency edge must point to a lower layer in
   the table above. New crates require updating this document and an ADR; no
   `#[allow]`-style exceptions.
2. **CLI isolation**: only `yom-cli` reads process arguments or performs CLI
   output; `yom-driver` returns structured results and diagnostics. `yom-cli`
   talks to `yom-driver`, never to lexer/parser/types/MIR/codegen directly.
3. **Diagnostics isolation**: `yom-diagnostics` depends only on `yom-source`;
   every other crate reports errors as `Diagnostic` values rather than
   formatting strings for users.
4. **Source spans**: every AST/HIR/MIR/type/ownership node and every diagnostic
   carries `SourceSpan` where a source location exists. `SourceId` is
   map-local and is never used without its `SourceMap`.
5. **Safety gate**: `yom-ownership` and the MIR verifier produce the only
   `VerifiedMir` constructor usable by `yom-codegen`. `yom-driver` refuses to
   emit an executable when any stage produced an error diagnostic or internal
   failure.
6. **Runtime boundary**: `yom-runtime` is a standalone static archive with a
   versioned internal C ABI; compiler and runtime versions must match. It has
   no dependency on compiler crates and no tracing GC.
7. **No unsafe without review**: workspace crates forbid `unsafe_code` until a
   task documents the invariant and an independent reviewer accepts it
   (`docs/AGENTS.md`); runtime/FFI unsafe must carry invariant documentation.
8. **External dependencies**: runtime dependencies are pinned exactly and
   locked in `Cargo.lock`. Planned additions (`cranelift-*` in P1.16, later
   libraries) are pinned and reviewed when their task is refined; no new
   dependency is added speculatively in Phase 0.
9. **Tooling**: `yom-tools` reads the driver's semantic/query data and never
   executes user code for inspection (`docs/DIAGNOSTICS.md`).

## Interfaces by roadmap phase

| Phase | Crates introduced | Interface milestone |
|---|---|---|
| 0 | `yom-source`, `yom-diagnostics`, `yom-lexer` (scaffold), `yom-cli`, `yom-test-support` | Workspace, source model, diagnostic renderers, CLI stubs, CI |
| 1 | `yom-ast`, `yom-parser`, `yom-types`, `yom-resolve`, `yom-hir`, `yom-mir`, `yom-codegen`, `yom-driver`, `yom-runtime` | Native pipeline through object emission and linking; `yom-cli` delegates to driver; contract clauses parsed, represented, type-checked, lowered and runtime-checked (P1.25-P1.30) |
| 2-3 | `yom-ownership` and extended types/MIR | Ownership, borrow, drop, resources behind `VerifiedMir` |
| 4-6 | Generics, Shared/Weak, stdlib, concurrency | Additional MIR/runtime primitives; no layer inversions |
| 7 | `yom-tools`, incremental query cache | Read-only semantic database shared with CLI/LSP |
| 8-9 | Target abstraction, hardening, release | Portability, audits, compatibility policy |
