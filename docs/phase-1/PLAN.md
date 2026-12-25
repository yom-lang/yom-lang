# Phase 1 refinement plan (P1.01-P1.24, P1.25-P1.30)

Status: Phase 1 work orders refined by Lead for implementation on branch
`phase-1` under the owner's instruction to proceed (2026-12-25). Decisions that
resolve foundation gaps are recorded in `docs/ADR-004.md`. P1.25-P1.30 add
native Design by Contract per `docs/CONTRACTS.md` and `docs/ADR-002.md`; all 30
Phase 1 tasks were implemented, independently reviewed, and are `completed`
after the owner approved the Phase 1 gate on 2026-12-25. All validation is run
through `rbuild` only (`.rbuild.json`), never with a local toolchain.

## Inputs and invariants

- Normative specs: `docs/GRAMMAR.md`, `docs/LANGUAGE.md`,
  `docs/TYPE_SYSTEM.md`, `docs/IR.md`, `docs/COMPILER.md`,
  `docs/DIAGNOSTICS.md`, `docs/TOOLCHAIN.md`, `docs/RUNTIME.md`,
  `docs/TESTING.md`, `docs/CONTRACTS.md`, `docs/ADR-002.md`,
  `docs/ADR-003.md`, `docs/ADR-004.md`, `docs/ADR-005.md`,
  `docs/ARCHITECTURE.md`, `fixtures/grammar/manifest.json`.
- Existing fixture corpus: the 16 files under `fixtures/grammar/` must be
  accepted or rejected by the Phase 1 lexer/parser as declared. These fixtures
  are grammar fixtures, not type-correct programs, so semantic tests use the
  new fixtures under `fixtures/phase-1/`.
- Every task has positive and negative tests and keeps spans intact. No
  `unsafe`; workspace lints stay `unsafe_code = "forbid"` and
  `missing_docs = "warn"`.
- External dependencies are added only when needed and pinned exactly:
  `cranelift-codegen`, `cranelift-frontend`, `cranelift-module`,
  `cranelift-object` at `=0.139.1` for P1.16; `serde_json` is already pinned for
  CLI JSON rendering/tests. All other crates stay dependency-free apart from
  workspace path dependencies.
- Ledger policy: a finished task moves to `review` with evidence and is not
  self-approved to `completed`; dependent tasks proceed from `review` because
  `completed` requires independent review. All Phase 1 tasks were independently
  reviewed/re-reviewed and the owner approved the Phase 1 gate on 2026-12-25.

## Crate creation order

| Task | Crate(s) touched/created |
|---|---|
| P1.01-P1.02 | `yom-lexer` |
| P1.03 | `yom-ast` (new) |
| P1.04-P1.07 | `yom-parser` (new) |
| P1.08-P1.09 | `yom-resolve` (new) |
| P1.10-P1.11 | `yom-types` (new) |
| P1.12 | `yom-hir` (new) |
| P1.13-P1.15 | `yom-mir` (new) |
| P1.16-P1.19 | `yom-codegen` (new) |
| P1.20 | `yom-runtime` (new) |
| P1.21-P1.24 | `yom-driver` (new), `yom-cli` |
| P1.25-P1.30 | `yom-lexer`, `yom-ast`, `yom-parser`, `yom-types`, `yom-hir`, `yom-mir`, `yom-codegen`, `yom-runtime`, `yom-driver` (contract clauses per `docs/CONTRACTS.md`) |

`docs/ADR-004.md` D1 records the allowed edges. Each new crate is added to the
workspace members and workspace dependencies and gets a pinned
`Cargo.lock` entry (regenerated on the builder, downloaded, and reviewed).

## Fixture corpus for semantic/native tests

New files live under `fixtures/phase-1/`:

- `valid/arith_control.yom` — arithmetic, precedence, `if/else`, `while`,
  `break`, `continue`, mutable updates and return.
- `valid/factorial.yom` — recursive `factorial` and `main` returning `int`.
- `valid/hello.yom` — printing strings, bools and integers from a loop.
- `valid/print_builtins.yom` — printing every Phase 1 printable category.
- `valid/tests.yom` — functions plus passing and failing `test` declarations.
- `invalid/type_mismatch.yom` — `let x: int = true`.
- `invalid/immutable_assign.yom` — assignment to a `let` binding.
- `invalid/undefined_name.yom` — reference to an undefined binding.
- `invalid/duplicate_name.yom` — duplicate binding in the same scope.
- `invalid/overflow_literal.yom` — literal outside its annotated range.
- `invalid/missing_return.yom` — non-void function that can fall through.
- `invalid/member_index.yom` — member/index expressions rejected in Phase 1.
- `invalid/div_zero.yom` — runtime trap fixture for differential tests.
- `invalid/overflow_runtime.yom` — checked arithmetic trap fixture.

Lexer/parser tests also consume the existing 16 `fixtures/grammar/` files by
loading `fixtures/grammar/manifest.json` (accept: no lexical/parse
diagnostics; reject: at least one `E1xxx` diagnostic in the declared category).

## Task refinements

### P1.01 Token definitions

- Allowed files: `crates/yom-lexer/Cargo.toml`, `crates/yom-lexer/src/**`,
  `crates/yom-lexer/tests/**`, `Cargo.lock`.
- Inputs: `SourceSpan` from `yom-source`; grammar keyword/operator/escape rules.
- Outputs: `yom_lexer::Token`, `TokenKind`, `Keyword`, `Literal`, `LexResult`
  with stable `Debug` formatting and spans; snapshots of token kinds/spans.
- Fixtures/tests: unit/integration token snapshots for every keyword,
  operator, literal, string escape, comment, newline/INDENT/DEDENT and EOF;
  snapshots under `crates/yom-lexer/tests/snapshots/`.
- Unresolved semantics: token snapshot format is test-internal; token kinds
  are the complete Phase 1 set in ADR-004 D3 (no speculative override/async/
  generic tokens).

### P1.02 Indentation-aware lexer

- Allowed files: `crates/yom-lexer/src/**`, `crates/yom-lexer/tests/**`,
  `crates/yom-diagnostics/src/code.rs`, `fixtures/grammar/**` (read-only),
  `crates/yom-lexer/tests/snapshots/**`.
- Inputs: `SourceFile`; source text.
- Outputs: `yom_lexer::lex(&SourceFile) -> LexResult { tokens, diagnostics }`;
  indentation stack, INDENT/DEDENT, blank/comment-line skipping, newline
  suppression inside `()`/`[]`, EOF DEDENTs and lexical diagnostics E1001-E1008.
- Fixtures/tests: all 16 grammar fixtures (accept/reject split), nested
  indentation, blank and comment-only lines, CRLF, EOF dedent, invalid dedent,
  two-space indent, tab indentation, unterminated string, invalid escape,
  digit-led identifier, unclosed delimiter, missing final newline.
- Unresolved semantics: tabs are forbidden in leading indentation and token
  whitespace (not inside string literals); indentation levels are multiples of
  four spaces; newlines inside delimiters are ignored; raw NUL is rejected.

### P1.03 AST definitions

- Allowed files: `crates/yom-ast/Cargo.toml`, `crates/yom-ast/src/**`,
  `crates/yom-ast/tests/**`, `Cargo.toml`, `Cargo.lock`.
- Inputs: `yom-source` span types; core EBNF.
- Outputs: pure syntax data for module/import/function/test/param/type/block/
  statement/expression/identifier with a span on every node and sub-identifier.
- Fixtures/tests: construction/span-preservation unit tests covering every
  foundation construct; AST does not depend on lexer/parser/resolve/types.
- Unresolved semantics: AST stores raw literal values (`u128` digits, `f64`
  floats, decoded strings) and no symbols/types; extended syntax is absent.

### P1.04 Expression parser

- Allowed files: `crates/yom-parser/Cargo.toml`, `crates/yom-parser/src/**`,
  `crates/yom-parser/tests/**`, `Cargo.toml`, `Cargo.lock`.
- Inputs: `yom_lexer::LexResult` tokens; AST types.
- Outputs: `yom_parser::parse(&[Token]) -> ParseResult { module, diagnostics }`
  with Pratt expression parsing (or/and/equality/comparison/additive/
  multiplicative/prefix `not`/`-`/postfix call/member/index), bounded nesting
  (`E1108` at the 128-level expression/block or expression-node limit), and a
  synthetic trailing EOF when a library token slice lacks `TokenKind::Eof`.
- Fixtures/tests: precedence/associativity snapshot trees; malformed
  expressions (missing operand, chained comparison, assignment in expression,
  missing call/index close, unary misuse); `fixtures/grammar/invalid/
  chained_comparison.yom`, `missing_operand.yom`, `assignment_expression.yom`.
- Unresolved semantics: comparisons/equality chain rejection is E1103;
  assignment in expression context E1105; grouping parentheses allowed;
  member/index parse only (semantic rejection in P1.11).

### P1.05 Statement parser

- Allowed files: `crates/yom-parser/src/**`, `crates/yom-parser/tests/**`,
  `fixtures/grammar/**` (read-only).
- Inputs: tokens/AST.
- Outputs: statement parsing for `let`/`var`, assignments `=`/`+=`/`-=`,
  expression statements, `return`, `assert`, `if`/`else`, `while`,
  `break`, `continue`; block INDENT/DEDENT handling.
- Fixtures/tests: `valid_statement_forms.yom`, `valid_indentation_and_blocks.
  yom`; negative missing indent (`E1102`), misplaced else, malformed binding,
  missing block colon.
- Unresolved semantics: bindings always have an initializer; no `for`, `match`,
  `with`, `resource` or `unsafe` until later phases/fixtures.

### P1.06 Function parser

- Allowed files: `crates/yom-parser/src/**`, `crates/yom-parser/tests/**`.
- Inputs: tokens/AST.
- Outputs: module parsing of `import`, optional `pub`, `fn`, parameter list,
  optional return type, body, and `test "name"` blocks; `parse_module`.
- Fixtures/tests: `valid_statement_forms.yom`, `valid_comments_blank_lines.yom`,
  signatures with/without return, multiple params, empty module, `test`
  bodies, syntax errors in signatures.
- Unresolved semantics: imports are paths only (no module loading); `test`
  names are decoded strings; `async fn` is not foundation grammar.

### P1.07 Parser error recovery

- Allowed files: `crates/yom-parser/src/**`, `crates/yom-parser/tests/**`.
- Inputs: malformed token streams.
- Outputs: synchronization at statement/declaration boundaries, bounded
  progress (every loop consumes or terminates), multiple diagnostics, partial
  module recovery without panic/hang.
- Fixtures/tests: malformed fixture corpus plus adversarial inputs (truncated
  signatures, stray closing delimiters, repeated junk tokens, empty token
  stream, deep nesting); each parser test completes normally and reports
  `E11xx` diagnostics.
- Unresolved semantics: recovery need not produce type-correct ASTs; driver
  stops before resolve/types/MIR when any lexical/parse diagnostic exists.

### P1.08 Symbol tables and scopes

- Allowed files: `crates/yom-resolve/Cargo.toml`, `crates/yom-resolve/src/**`,
  `crates/yom-resolve/tests/**`, `Cargo.toml`, `Cargo.lock`.
- Inputs: AST.
- Outputs: `SymbolId`, `Symbol`, `SymbolKind`, `SymbolTable`, `ScopeStack`,
  scope push/pop, declare/lookup, duplicate detection, shadowing.
- Fixtures/tests: nested scope lookup, same-scope duplicate rejection,
  shadowing allowed in nested blocks, function scope parameters versus locals,
  builtin `print` scope.
- Unresolved semantics: symbols are map-local within one module; function
  scope and top-level body share a scope; nested blocks create child scopes.

### P1.09 Name resolution

- Allowed files: `crates/yom-resolve/src/**`, `crates/yom-resolve/tests/**`,
  `fixtures/phase-1/**`.
- Inputs: AST module; symbol table/scope implementation.
- Outputs: `resolve_module(&Module) -> ResolveResult` with resolved name spans
  (declarations and uses), diagnostics E2002/E2003, duplicate function/test
  rejection, declaration-before-use within blocks, all module functions visible
  for recursion.
- Fixtures/tests: undefined and duplicate fixtures; nested shadowing; undefined
  call; parameter/local duplicate; duplicate function and test names; recursive
  call resolves; `print` resolves as builtin and cannot be redeclared.
- Unresolved semantics: imports do not introduce names; field/member names are
  not resolved in Phase 1; tests are separate scopes.

### P1.10 Primitive type system

- Allowed files: `crates/yom-types/Cargo.toml`, `crates/yom-types/src/**`,
  `crates/yom-types/tests/**`, `Cargo.toml`, `Cargo.lock`.
- Inputs: `yom-source`, `yom-diagnostics`.
- Outputs: `Type`, `Primitive`, layout/size/alignment for x86-64 Linux,
  integer ranges/checked arithmetic helpers, Copy/ownership classification,
  literal range validation, `TypeInfo`/`TypeCheckResult`.
- Fixtures/tests: every primitive layout; signed/unsigned limits; overflow
  trap helpers; unknown type names; `void` restrictions; literal boundary
  cases (`i8` -128/127, `u64` max, negative on unsigned).
- Unresolved semantics: `int`=`i64` representation but distinct name; `float`
  =`f64`; `usize` target width 8; generic/struct/enum types are later phases.

### P1.11 Type inference and checking

- Allowed files: `crates/yom-types/src/**`, `crates/yom-types/tests/**`,
  `fixtures/phase-1/**`.
- Inputs: AST + `yom_resolve::Resolution`.
- Outputs: `check_module(&Module, &Resolution) -> TypeCheckResult` with
  expression/symbol type tables, contextual literal typing, local inference,
  function signatures/calls, `print` overload, assignment/mutability checks,
  all-path return, loop control checks, E2002-E2011 diagnostics.
- Fixtures/tests: valid arithmetic/control/factorial fixtures; type mismatch,
  immutable assignment, unknown type, invalid operator, literal range,
  missing return, wrong arity, non-callable, bad `main`, misplaced break,
  member/index rejection; negative fixtures.
- Unresolved semantics: no implicit numeric conversion; local inference only;
  no member/index semantics; strings support equality/print only; imports
  ignored semantically.

### P1.12 Typed HIR lowering

- Allowed files: `crates/yom-hir/Cargo.toml`, `crates/yom-hir/src/**`,
  `crates/yom-hir/tests/**`, `Cargo.toml`, `Cargo.lock`.
- Inputs: AST, `Resolution`, `TypeInfo`.
- Outputs: `lower_module(...) -> Result<HirModule, Diagnostic>` with typed
  expressions, resolved `SymbolId`, `CallTarget::{Function,Print}`, typed
  bindings/assignments/control flow and preserved spans; literal lowering to
  typed `ConstValue`.
- Fixtures/tests: HIR shape/type/symbol/span assertions for functions, tests,
  closures of control flow, negative literals, calls and print; lowering never
  runs when diagnostics exist.
- Unresolved semantics: HIR has no CFG/backend types; ownership category is
  recorded as Phase 1 Copy scalar/literal classification; member/index HIR
  variants exist but are not reachable from accepted Phase 1 programs.

### P1.13 MIR and control-flow graph

- Allowed files: `crates/yom-mir/Cargo.toml`, `crates/yom-mir/src/**`,
  `crates/yom-mir/tests/**`, `Cargo.toml`, `Cargo.lock`.
- Inputs: `HirModule`.
- Outputs: MIR data model (functions, tests, typed locals, blocks,
  instructions, terminators, operands, `ConstValue`, traps), HIR->MIR lowering
  for branches, loops, short-circuit logic, assertions, calls, returns and
  locals; spans on instructions/terminators.
- Fixtures/tests: CFG snapshots/structural tests for if/else, while with
  break/continue, `and`/`or` short-circuit, asserts, recursion, shadowed
  locals, print calls; local types and span preservation.
- Unresolved semantics: non-SSA locals; call instruction (not terminator) in
  Phase 1; no ownership instructions yet; function bodies lowered for
  functions and tests.

### P1.14 MIR validation

- Allowed files: `crates/yom-mir/src/**`, `crates/yom-mir/tests/**`.
- Inputs: arbitrary `MirModule`.
- Outputs: `verify_module(&MirModule) -> Result<VerifiedMir, Vec<Diagnostic>>`
  (opaque token, read-only module accessor), E9000 diagnostics, CFG target/local/
  type/constant/call/initialization/return validation.
- Fixtures/tests: every valid lowered fixture verifies; malformed MIR cases:
  bad block target, branch condition non-bool, undefined local, type mismatch,
  out-of-range constant, bad call arity/target, missing return, uninitialized
  read on one path/loop, duplicate functions, unconditional trap allowed,
  verified-only interpreter/codegen gate.
- Unresolved semantics: unreachable blocks are allowed only if structurally
  well-formed; dominance is definite-assignment on all paths; MIR JSON dump is
  not required until later debugging work.

### P1.15 Reference MIR interpreter

- Allowed files: `crates/yom-mir/src/**`, `crates/yom-mir/tests/**`,
  `fixtures/phase-1/**`.
- Inputs: `&VerifiedMir`, entry/test selection.
- Outputs: `Interpreter`/`interpret_main`/`interpret_test` with captured stdout,
  exit status or trap kind/span, step and recursion limits, checked arithmetic,
  short-circuit control flow, direct calls, print formatting, string equality.
- Fixtures/tests: arithmetic/control fixture, factorial (recursion), hello
  print output, print builtins, overflow/divide-by-zero/assertion traps, step
  limit infinite loop, recursion limit, test execution, invalid entry errors.
- Unresolved semantics: executed only after verification; traps return to the
  caller in-process for tests; runtime/native aborts instead; exit status low
  8 bits of `int` main result.

### P1.16 Cranelift integration

- Allowed files: `crates/yom-codegen/Cargo.toml`, `crates/yom-codegen/src/**`,
  `crates/yom-codegen/tests/**`, `Cargo.toml`, `Cargo.lock`.
- Inputs: `&VerifiedMir`; pinned Cranelift `0.139.1`; x86-64 Linux ISA.
- Outputs: `emit_object(&VerifiedMir, EntryPoint) -> Result<ObjectArtifact,
  CodegenError>`; object emission with C ABI for a minimal Yom function and
  entry wrapper; no raw-MIR API.
- Fixtures/tests: codegen object bytes/inspection tests for minimal functions
  (return constant, call ABI, main wrapper); reject invalid entry; API compile-
  fails if raw MIR is passed (documented via type design).
- Unresolved semantics: only x86-64 Linux System V target; no optimization
  levels or debug info; object is ELF via `cranelift-object`; codegen errors
  are internal diagnostics mapped by driver.

### P1.17 Arithmetic code generation

- Allowed files: `crates/yom-codegen/src/**`, `crates/yom-codegen/tests/**`,
  `fixtures/phase-1/**`.
- Inputs: `&VerifiedMir` arithmetic operators/constants/locals.
- Outputs: native lowering for constants, copies, checked integer add/sub/mul/
  neg/div/rem, float arithmetic, comparisons, string equality, unary not;
  overflow/divide-by-zero trap calls with trap kind and line/column.
- Fixtures/tests: differential arithmetic/overflow/division-by-zero cases
  against the interpreter (executed in P1.21, unit-level IR trace/emission here);
  all integer widths and boundaries; signed `MIN / -1`, unsigned underflow,
  float division by zero, string equality, bool/comparison ops.
- Unresolved semantics: instruction lowering only; actual process execution is
  verified in P1.21/P1.24; runtime trap aborts with stderr category.

### P1.18 Control-flow code generation

- Allowed files: `crates/yom-codegen/src/**`, `crates/yom-codegen/tests/**`,
  `fixtures/phase-1/**`.
- Inputs: MIR blocks/terminators for branches, loops, short-circuit, asserts,
  returns and traps.
- Outputs: Cranelift block/branch/jump lowering with stack-slot locals, correct
  join handling, trap blocks, return wrappers.
- Fixtures/tests: if/else, nested loops, break/continue, short-circuit `and`/
  `or`, assertion failure, factorial and control fixtures compile and match
  interpreter (execution in P1.21+).
- Unresolved semantics: locals lowered as stack slots (no SSA construction
  required); unreachable blocks emit trap blocks; no phi/ownership lowering.

### P1.19 Function calls and ABI

- Allowed files: `crates/yom-codegen/src/**`, `crates/yom-codegen/tests/**`,
  `fixtures/phase-1/**`.
- Inputs: typed MIR functions with parameters/returns and direct calls.
- Outputs: internal function symbols (`yom_fn_<name>`), System V signatures
  for all primitive parameter/return types, argument evaluation/order, return
  handling, recursive and mutually recursive calls, `main` wrapper.
- Fixtures/tests: add/sub/mul/factorial recursion, void functions, multi-arg
  functions, argument evaluation order with side-effecting print calls,
  string/bool/float argument/return ABI.
- Unresolved semantics: no closures/first-class functions/extern ABI yet;
  runtime ABI is internal and compiler/runtime versions must match.

### P1.20 Minimal runtime

- Allowed files: `crates/yom-runtime/Cargo.toml`, `crates/yom-runtime/src/**`,
  `crates/yom-runtime/tests/**`, `Cargo.toml`, `Cargo.lock`.
- Inputs: runtime ABI calls generated by codegen.
- Outputs: `yom-runtime` embeds the C ABI shim `src/runtime.c` as
  `libyom_runtime.a` built by `build.rs`; exported C-ABI helpers
  `yom_print_bool`, `yom_print_int`, `yom_print_uint`, `yom_print_f32`,
  `yom_print_f64`, `yom_trap`, `yom_contract_trap`; canonical float printing
  (`printf("%g")`, precision 6, shared with the interpreter); trap messages
  `fatal error: <category> at line L, column C` and contract messages
  `fatal error: <precondition|postcondition> failed in function \`<name>\` at
  line L, column C` on stderr, flushing stdout/stderr then calling C `abort()`;
  version constant; zero `unsafe` Rust.
- Fixtures/tests: host tests for formatting helpers and trap message text (without
  aborting the test process), ABI symbol presence in built archive, no unsafe.
- Unresolved semantics: no allocator/RC/string ownership yet (Phase 2);
  strings in generated code use libc `puts`/`strcmp`; trap line/column is
  source position, no stack trace yet; `build.rs` uses system `cc`/`ar` from
  `PATH` (`-std=c11 -O2 -fPIC -Wall -Wextra`, no `-Werror` or `CC`/`AR`
  override in Phase 1).

### P1.21 Object emission and linking

- Allowed files: `crates/yom-driver/Cargo.toml`, `crates/yom-driver/src/**`,
  `crates/yom-driver/tests/**`, `crates/yom-codegen/src/**`,
  `Cargo.toml`, `Cargo.lock`, `fixtures/phase-1/**`.
- Inputs: source files through frontend/verifier/codegen; runtime archive.
- Outputs: `yom-driver` build request -> object + executable via `YOM_CC`
  (default `cc`) and the embedded `libyom_runtime.a` archive materialized from
  `yom-runtime::RUNTIME_ARCHIVE`; default output naming; linker diagnostics
  E9002; missing `main` rejected before codegen as user diagnostic `E0103`;
  no executable on any earlier error; cleanup-safe temp files.
- Fixtures/tests: build/link/execute hello and factorial on Linux x86-64;
  inspect exit status/output; failure leaves no executable; missing-main
  E0103 in driver and CLI (human/JSON, exit 1); failing linker reported as
  internal error; object emission leaves no asm dependency.
- Unresolved semantics: Linux x86-64 ELF first; system `cc` required; no
  cross-compilation, packaging/install layout, manifests or release profile;
  no external runtime-library discovery (`YOM_RUNTIME_LIB` is not used);
  driver uses `std::process::Command` for linker only (safe API).

### P1.22 CLI build/check/run

- Allowed files: `crates/yom-cli/Cargo.toml`, `crates/yom-cli/src/**`,
  `crates/yom-cli/tests/**`, `crates/yom-driver/src/**`, `README.md`.
- Inputs: CLI argv, source files; diagnostic renderer; driver results.
- Outputs: real `check`, `build`, `run` commands with `--json`, `-o` for build,
  `--` termination, optional args validation, exit codes 0/1/2/3, stream
  separation (JSON stdout, human diagnostics stderr), unimplemented `new`/
  `fmt`/`inspect` still E0001/exit 2, updated help text/snapshots.
- Fixtures/tests: CLI integration tests for check/build/run success and
  compile errors, source load errors, usage errors, JSON parse-back, run exit
  code propagation, build artifact execution, run trap returns 1, `--` handling.
- Unresolved semantics: explicit source file required (no `yom.json`); no
  `--release`; run preserves program exit 0-255; `build` output envelope for
  `--json` is empty diagnostics.

### P1.23 Built-in test runner

- Allowed files: `crates/yom-driver/src/**`, `crates/yom-driver/tests/**`,
  `crates/yom-cli/src/**`, `crates/yom-cli/tests/**`, `fixtures/phase-1/**`.
- Inputs: source file tests; test filter; codegen/test entry mode; runtime.
- Outputs: test discovery in source order, substring filter, isolated
  subprocess per test, pass/fail status and failure message, human and JSON
  reports, nonzero exit on failure, tests with assertions/abort isolation.
- Fixtures/tests: `fixtures/phase-1/valid/tests.yom` with passing and failing
  tests; filtering; JSON schema parse-back; failure of one test does not stop
  later tests; compile error in test source uses diagnostics; no tests exits 0
  with empty report.
- Unresolved semantics: no coverage/benchmarks/parallel execution/retries; test
  names need not be unique across modules until imports exist, but duplicates
  in one module are rejected (`E2003`).

### P1.24 Differential compiler testing

- Allowed files: `crates/yom-driver/tests/**`, `crates/yom-codegen/tests/**`,
  `fixtures/phase-1/**`, `docs/phase-1/REVIEW.md`.
- Inputs: same fixture sources through interpreter and native pipeline.
- Outputs: differential test harness comparing captured stdout, exit status
  (0-255) and trap category for normal/trapping programs; report of observed
  equivalence; no unverified claims.
- Fixtures/tests: factorial, hello loop, arithmetic/control, break/continue,
  short-circuit side effects, string printing/equality, canonical float
  printing (large/small values, `f32`/`f64`, >6 significant digits), overflow
  and divide-by-zero traps, assertion failure, recursion; both debug/release
  workspace test runs.
- Unresolved semantics: native traps abort via runtime (process signal), so
  differential comparison normalizes native trap runs by trap category/exit
  failure class and compares stdout up to the trap; interpreter reports exact
  trap span/kind. No optimization differentials until later phases.

### P1.25-P1.30 Contract tasks

These tasks implement function contracts (`requires`, `ensures`) per
`docs/CONTRACTS.md` and `docs/ADR-002.md`. The refined work orders are below
and in `planning/phase-01/P1.25.json` … `P1.30.json`; all six were implemented
and are in `review` with the rest of Phase 1.

| Task | Title | Acceptance target |
|---|---|---|
| P1.25 | Contract keywords and grammar | Parse requires and ensures prefix; reject misplaced clauses |
| P1.26 | Contract AST and HIR representation | Preserve clause spans and owner IDs through lowering |
| P1.27 | Contract expression type checking | Reject non-bool, effectful and out-of-scope result expressions |
| P1.28 | Runtime precondition checking | Check once before body effects in interpreter and native builds |
| P1.29 | Runtime postcondition checking | Check every normal return once, including void; preserve return value |
| P1.30 | Contract violation diagnostics | Compare failure code, span and release/debug behavior |

## Validation and evidence

Task-specific commands in each work order are expressed through `rbuild`:

- Default gate: `rbuild --profile check` (fmt, clippy `-D warnings`, debug
  build, workspace tests).
- Targeted tests during work: `rbuild cargo test -p <crate> --locked`.
- Release tests: `rbuild cargo test --workspace --locked --release`.
- Rustdoc: `rbuild env 'RUSTDOCFLAGS=-D warnings' cargo doc --workspace
  --no-deps --locked`.
- CLI smoke checks: `rbuild cargo run --locked -p yom-cli -- <args>`.

Evidence entries record the fixture/test names and the rbuild job IDs/results.
Snapshot updates, if needed, run through `rbuild env UPDATE_SNAPSHOTS=1 cargo
test --workspace`, followed by downloading and reviewing changed snapshots and
fixing remote ownership as described in `AGENTS.md`. No task is marked
`completed` by the implementing agent; all Phase 1 tasks were reviewed and
re-reviewed, and the owner approved the Phase 1 gate on 2026-12-25.

## Contract work packages (P1.25-P1.30; added by the P0.12 plan update)

The Native Design by Contract profile was refined and approved in P0.12
(`docs/CONTRACTS.md` "Phase 1 normative profile", `docs/ADR-002.md`,
`docs/phase-0/CONTRACTS_REVIEW.md`). The fixture corpus is
`fixtures/contracts/` (24 fixtures: 6 accept, 18 reject; `expected_codes` is
the complete ordered diagnostic multiset). Runtime contract cases are added by
P1.28-P1.30 under `fixtures/phase-1/` and inline tests.

### P1.25 Contract keywords and grammar

- Allowed files: `crates/yom-lexer/src/{token.rs,lexer.rs}`, `crates/yom-ast/src/lib.rs`, `crates/yom-parser/src/{lib.rs,parser.rs,expr.rs}`, `crates/yom-diagnostics/src/code.rs`, lexer/parser tests and snapshots.
- Inputs: `docs/CONTRACTS.md` P1 profile, `docs/GRAMMAR.md` formal P1 function-body grammar, `fixtures/contracts/manifest.json`.
- Outputs: keywords `requires`, `ensures`, `invariant`, `old`; contextual `result` remains an identifier; AST `ContractKind`/`ContractClause` and `Function::contracts`; parser `function_body` prefix (`requires* ensures*` then statements, clauses-only void body allowed); parse diagnostics E1106 for misplaced/out-of-order clauses, E1107 for reserved `old`/`invariant`, E1104 for missing clause expression; existing grammar fixtures unchanged.
- Fixtures/tests: all accepted contract fixtures lex/parse clean; placement/reserved/syntax reject fixtures report exact expected parser codes; contract clause in test/nested block/top-level; token snapshot for contract keywords.
- Unresolved: no HIR/type/runtime semantics in P1.25; `result` scope/purity/type rules are P1.26/P1.27; P2 invariant/old semantics not implemented.

### P1.26 Contract AST and HIR representation

- Allowed files: `crates/yom-ast/src/lib.rs`, `crates/yom-resolve/src/{symbol.rs,resolve.rs,lib.rs}`, `crates/yom-hir/src/{lib.rs,lower.rs}`, tests and fixture tests.
- Inputs: parsed AST with contract clauses, resolution symbol table/scopes, type side tables.
- Outputs: contract-prefix name resolution over parameters plus a lazy read-only `SymbolKind::Result` only in non-void `ensures` (shadows a parameter named `result` there); `E2014` for out-of-scope unbound `result` in requires/void ensures, `E2002` for body locals/undefined names in clauses and unbound `result` in body; HIR `HirContractClause { owner: SymbolId, ordinal, kind, span, expr }`, `HirFunction::contracts` and `result_symbol`, preserving owner IDs, source-order ordinals and clause spans/types.
- Fixtures/tests: scope invalid fixtures (`result_in_requires`, `result_in_void_ensures`, `result_in_body_unbound`, `local_in_requires`); valid fixture owner/ordinal/span assertions; non-void `result` pseudo-binding and parameter shadowing; void/requires ordinary identifier behavior.
- Unresolved: type/purity checking is P1.27; MIR lowering/checks are P1.28/P1.29; result is read-only and never a body binding.

### P1.27 Contract expression type checking

- Allowed files: `crates/yom-types/src/{check.rs,lib.rs}`, `crates/yom-types/tests/contracts.rs`, fixture integration test.
- Inputs: AST contracts, resolution, Phase 1 primitive type system.
- Outputs: purity whitelist (calls, including `print`, rejected with E2013; member/index use E2007); clause root must be bool (E2012 after purity/type-error precedence); `result` typed as function return type in non-void ensures; contract clauses checked before body in each function; body/all-path-return rules unchanged.
- Fixtures/tests: all 6 valid contract fixtures type-check clean through HIR; all contract invalid fixtures produce exactly their manifest `expected_codes` from the appropriate stage; nested-call purity, short-circuit/checked arithmetic allowed, non-bool root, traps not static.
- Unresolved: no pure intrinsics/calls in Phase 1; no proof/SMT; contract-only void body valid; type errors in clauses stop before HIR/MIR in driver.

### P1.28 Runtime precondition checking

- Allowed files: `crates/yom-mir/src/{ir.rs,lower.rs,verify.rs,interpret.rs,lib.rs}`, `crates/yom-codegen/src/{abi.rs,emit.rs,lib.rs}`, `crates/yom-runtime/src/{runtime.c,lib.rs}`, driver tests/fixtures, codegen/interpreter tests.
- Inputs: HIR contract clauses with typed bool expressions and spans; verified MIR; runtime C shim.
- Outputs: `TrapKind::PreconditionFailed`; MIR emits each `requires` check once in source order as explicit Branch + failure Trap blocks before any body instruction; failure stops later clauses/body; interpreter reports Trap with clause span; codegen emits `yom_contract_trap(kind=0, function name pointer, clause line/column)` + trap; runtime fatal line includes clause kind, function name and span; checks unconditional in debug/release.
- Fixtures/tests: runtime precondition fixtures/cases for false precondition (no body output/effects), multiple clauses first-false short-circuit, later clause trap not evaluated after false, argument evaluation before callee precondition, checked-arithmetic trap inside predicate keeps own category/span, interpreter/native parity.
- Unresolved: postconditions P1.29; full clause diagnostics P1.30; no cleanup guarantee on abort; no contract proofs.

### P1.29 Runtime postcondition checking

- Allowed files: `crates/yom-mir/src/{ir.rs,lower.rs,verify.rs,interpret.rs}`, `crates/yom-codegen/src/{abi.rs,emit.rs}`, runtime files if needed, driver/codegen tests, fixtures.
- Inputs: HIR ensures clauses, return types, result pseudo-binding.
- Outputs: `TrapKind::PostconditionFailed`; one shared MIR ensures block; return value evaluated once into a `result` local on every explicit return path before Goto ensures; void explicit return and implicit fallthrough/contract-only bodies Goto ensures; ensures checks run once in source order with `result` bound to that single local, then Return; postcondition failure aborts after body effects and before returning to caller; interpreter/native parity.
- Fixtures/tests: early return paths, void explicit/implicit/clauses-only body, return expression side effect once, ensures reads `result` without re-evaluation, multiple ensures first-false order, postcondition failure span/function/category, differential native/interpreter.
- Unresolved: no Err/`?` cleanup (P3.18); no old/invariant; no static proof; abort-only.

### P1.30 Contract violation diagnostics

- Allowed files: `crates/yom-driver/tests/{differential.rs,contracts.rs}`, `crates/yom-cli/tests/cli.rs`, codegen/runtime tests, `docs/phase-1/REVIEW.md`, fixtures.
- Inputs: interpreter trap outcomes and native fatal stderr for contract failures/evaluation traps.
- Outputs: differential comparison of stable failure category, owning function name, source span (line/column), stdout before failure and debug/release parity; CLI `run`/`test` behavior for contract failures (exit 1, isolated subprocess in runner, failure message/span); review report with evidence and no proof claims.
- Fixtures/tests: precondition/postcondition failure native lines exact, interpreter Trap kind/span; span start at clause keyword; evaluation trap inside contract keeps underlying category/span; crash isolation in test runner; workspace tests pass in debug and release (CI).
- Unresolved: `--contracts` inspect/verify/test flags and proof status belong to P7; resource/error/trait/async contract diagnostics belong to P3-P6; no false proof claims.
