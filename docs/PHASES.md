# Yom implementation roadmap

For priorities, use the [working plan](WORKING_PLAN.md) and
[current work](../planning/CURRENT.md). This detailed roadmap defines phase
requirements; the [ledger](../planning/roadmap.json) and
[progress record](../planning/progress.json) hold task and gate information.
No dates promised. ODARC and confirmed language features remain unchanged.

## Governance
Every task requires applicable positive and negative tests, green CI, examples, updated specifications and independent review. Lead resolves contradictions through ADRs before implementation. No placeholder success. Advanced optimizations follow correctness. Dependencies below are conservative sequential defaults; Lead may parallelize independent work after documenting interface and dependency changes. Phase gates require explicit approval.

Status: pending → ready → in_progress → testing → review → completed; blocked, failed and changes_requested do not unlock dependents.

Scope related tasks together by default, including in future phases.
Design may precede dependency completion. Record shared rules, interfaces,
file ownership, fixtures and dependency analysis once; refine each work
order and independently review the combined design before dispatch.
Keep individual validation and acceptance records, then review the
integrated revision. Use isolated worktrees for independent parallel
changes. Reconcile dependencies and review any changed interface first.

Validation: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`, `cargo build --workspace`, plus applicable conformance, differential, sanitizer and benchmark checks. Record actual results; no unverified claims.

## Phase 0 — Engineering foundation

| ID | Work package | Acceptance target |
|---|---|---|
| P0.01 | Specification audit | Review contradictions and record resolutions |
| P0.02 | Core grammar freeze | Validate valid and invalid indentation and expression fixtures |
| P0.03 | Memory semantics freeze | Approve copy move borrow and drop invariants |
| P0.04 | Compiler architecture | Document crate interfaces and acyclic dependencies |
| P0.05 | Repository initialization | Build workspace from clean checkout |
| P0.06 | Source management | Verify Unicode byte spans and line mapping |
| P0.07 | Diagnostics foundation | Snapshot human and JSON errors with stable codes |
| P0.08 | CLI foundation | Check help version and nonzero unsupported command exits |
| P0.09 | Test infrastructure | Run positive and negative fixtures in CI |
| P0.10 | CI infrastructure | Run fmt clippy build and tests automatically |
| P0.11 | Agent workflow | Require independent review and blocked dependency handling |
| P0.12 | Contract semantics and specification | Approve syntax, purity, abort policy, old capture and phase boundaries |

**Exit gate:** Approved grammar, ownership ADR, workspace and green CI; CLI help/version work. Contract gate: Approve syntax, purity, abort policy, old capture and phase boundaries.

## Phase 1 — Native compiler

| ID | Work package | Acceptance target |
|---|---|---|
| P1.01 | Token definitions | Snapshot token kinds and spans |
| P1.02 | Indentation-aware lexer | Test nested indentation blank lines and invalid dedents |
| P1.03 | AST definitions | Represent all foundation constructs with spans |
| P1.04 | Expression parser | Verify precedence associativity and malformed expressions |
| P1.05 | Statement parser | Parse declarations assignments branches and loops |
| P1.06 | Function parser | Parse signatures bodies and returns |
| P1.07 | Parser error recovery | Recover from malformed input without hanging |
| P1.08 | Symbol tables and scopes | Test nested scopes and shadowing |
| P1.09 | Name resolution | Reject undefined and duplicate names |
| P1.10 | Primitive type system | Check primitive representation and overflow rules |
| P1.11 | Type inference and checking | Reject mismatched types and immutable assignment |
| P1.12 | Typed HIR lowering | Preserve resolved types and spans |
| P1.13 | MIR and control-flow graph | Validate branches locals and terminators |
| P1.14 | MIR validation | Reject malformed MIR before execution |
| P1.15 | Reference MIR interpreter | Execute arithmetic control flow and calls |
| P1.16 | Cranelift integration | Emit minimal native function using pinned Cranelift |
| P1.17 | Arithmetic code generation | Compare checked arithmetic and overflow behavior |
| P1.18 | Control-flow code generation | Compile loops and branches |
| P1.19 | Function calls and ABI | Verify argument return and recursive calls |
| P1.20 | Minimal runtime | Provide entry point printing and fatal errors |
| P1.21 | Object emission and linking | Link object and execute on Linux |
| P1.22 | CLI build/check/run | Check build run and check exit codes |
| P1.23 | Built-in test runner | Discover tests and report failed assertions |
| P1.24 | Differential compiler testing | Compare native and interpreter output and failures |
| P1.25 | Contract keywords and grammar | Parse requires and ensures prefix; reject misplaced clauses |
| P1.26 | Contract AST and HIR representation | Preserve clause spans and owner IDs through lowering |
| P1.27 | Contract expression type checking | Reject non-bool, effectful and out-of-scope result expressions |
| P1.28 | Runtime precondition checking | Check once before body effects in interpreter and native builds |
| P1.29 | Runtime postcondition checking | Check every normal return once, including void; preserve return value |
| P1.30 | Contract violation diagnostics | Compare failure code, span and release/debug behavior |

**Exit gate:** Native factorial and hello programs, loops, functions and tests; interpreter/native equivalence. Contract gate: Compare failure code, span and release/debug behavior.

## Phase 2 — Owned memory

| ID | Work package | Acceptance target |
|---|---|---|
| P2.01 | Target data layout | Verify sizes alignment and offsets |
| P2.02 | Allocator interface | Track allocation failure and matching deallocation |
| P2.03 | Owned heap values | Represent unique heap ownership |
| P2.04 | Copyability analysis | Reject implicit copies of noncopyable values |
| P2.05 | Move semantics | Reject use after move |
| P2.06 | Initialization analysis | Reject uninitialized reads on all paths |
| P2.07 | Drop elaboration | Insert exactly one drop per live owner |
| P2.08 | Partial initialization | Drop only initialized fields |
| P2.09 | Struct declarations | Validate field construction and access |
| P2.10 | Struct methods | Resolve receiver modes and methods |
| P2.11 | String implementation | Validate UTF-8 and owned string destruction |
| P2.12 | Fixed-size arrays | Check array layout and indexing |
| P2.13 | Dynamic buffers | Grow buffers without leaks or overflow |
| P2.14 | Bounds checking | Reject or trap invalid indices |
| P2.15 | Memory instrumentation | Count allocations and drops in fixtures |
| P2.16 | Ownership conformance | Stress moves branches and destruction |
| P2.17 | Structure and loop invariants | Test construction, allowed mutation boundaries, loop entry/back edges and exits |
| P2.18 | Old-value capture and ownership semantics | Capture scalar projections once; reject owned snapshots and moved reads |
| P2.19 | Protect build inputs | Reject aliased outputs without changing source bytes |
| P2.20 | Aggregate storage consistency | Validate handle slots, offsets, strides, clone and drop across backends |
| P2.21 | Effective predicate purity | Reject implicit effects in defaults used by contracts and invariants |
| P2.22 | Protected mutation paths | Enforce invariants through nested fields, indices and mutating calls |
| P2.23 | Read-only buffer parameters | Reject mutation through ordinary borrowed parameters |
| P2.24 | Bounded frontend recursion | Guard block/type recursion and recursive default expansion |
| P2.25 | Evaluation order and frontend conformance | Preserve explicit initializer order, spans and independent parser budgets; reject raw NUL in comments |
| P2.26 | Close borrow overlap and verifier gaps | Reject overlapping root mutation and invalid Move/Drop/string-constant MIR |

The owner-authorized stabilization track P2.19–P2.26 starts from completed
P1.30 and the approved P1 gate, not from acceptance of P2.01–P2.18.
It corrects the existing checkout so those reviews can finish; it does not
unlock dependents of unaccepted work. Require both tracks before P2 approval.

**Exit gate:** Owned strings and structs; use-after-move rejected; no double drops in instrumented tests. Contract gate: Capture scalar projections once; reject owned snapshots and moved reads.

## Phase 3 — Borrowing and resources

| ID | Work package | Acceptance target |
|---|---|---|
| P3.01 | Parameter ownership modes | Check read mut and take calls |
| P3.22 | Everyday simplicity | Fixed-array `len`, integer `to_string`, `else if` and updated Core examples |
| P3.24 | Basic VS Code support | Start alongside P3.22 after P3.01; editor-only files and stable CLI. Verify highlighting, indentation, snippets, commands and diagnostics on save against accepted P3.22 before review |
| P3.02 | Borrow representation | Represent borrow start and end in MIR |
| P3.03 | Borrow lifetime analysis | Reject access beyond borrow scope |
| P3.04 | Exclusive mutation | Reject conflicting mutable and read aliases |
| P3.05 | Borrow escape analysis | Reject returning or storing restricted borrows |
| P3.06 | Enum foundation | Validate discriminants and payload layout |
| P3.07 | Pattern matching | Check exhaustive matching and safe extraction |
| P3.25 | Built-in name protection | Reject primitive type redefinitions and warn on function shadowing; parallel worktree after P3.06, combined review with P3.07 before integration |
| P3.26 | Bundled standard module imports and loading | After P3.07 and P3.25, load bundled Yom source deterministically, enforce visibility and verify qualified calls before proceeding to P3.08 |
| P3.27 | std.math integer clamp | Inclusive bounds and contracts in debug and release |
| P3.28 | std.testing assertions | Integer equality and inequality through native test runner |
| P3.29 | std.string basics | UTF-8 byte count, emptiness and owned concatenation |
| P3.08 | Option type | Test Some and None |
| P3.09 | Result type | Test Ok and Err payload ownership |
| P3.10 | Error propagation | Propagate errors with cleanup |
| P3.30 | Mandatory Result handling | Reject accidental error loss with actionable text and JSON diagnostics |
| P3.23 | Interactive applications | Test `read_line` and `parse_int` with recoverable errors and scripted input |
| P3.11 | Resource declarations | Reject resource copying |
| P3.12 | Scoped resource blocks | Acquire and release scoped resources |
| P3.13 | Cleanup control flow | Test return break continue and error cleanup; [P3.13–19 batch design](ADR-024.md) |
| P3.14 | Panic behavior | Specify abort versus supported unwind behavior |
| P3.15 | Destructor validation | Reject fallible destructor signatures |
| P3.16 | Resource test fixtures | Verify mock resource cleanup order |
| P3.17 | Resource contracts | Check resource boundaries without double drop or invalid access |
| P3.18 | Contracts during error propagation | Check Err returns and verify normal cleanup; distinguish abort |
| P3.19 | Contract expression purity enforcement | Reject effects, unsafe calls, suspension and unknown termination |
| P3.20 | Target abstraction (formerly P8.04) | Separate layout and ABI selection; preserve Linux x86-64 behavior |
| P3.21 | Windows x86-64 (formerly P8.06) | Build and run native Windows executables; compare conformance with Linux x86-64 |
| P3.31 | Multiline contracts | [Transfer findings](ADR-025.md): preserve expression semantics, indentation and spans |
| P3.32 | Result-aware postconditions | Check selected clauses on explicit and propagated outcomes without consuming them |
| P3.33 | Contract failure details | Explain failed comparisons without re-evaluation or default value disclosure |
| P3.34 | External benchmark harness | [Baseline protocol](../planning/benchmarks.md) after P3.17–19 |
| P3.35 | Equivalent workloads | Check identical results across Yom, C, Rust, Go and Python |
| P3.36 | Native performance baseline | Compare within each Linux and Windows x86-64 host after P3.21 |
| P3.37 | Performance analysis | Prioritize measured bottlenecks and follow-up experiments |
| P3.38 | Alpha 1 native optimization | Validate Cranelift `speed` on both hosts; investigate Result copies separately |
| P3.39 | Alpha 1 Result optimization | Transfer fresh enum temporaries and verify ownership, contracts and allocation counts |
| P3.40 | Bundled library expansion | Implement safe Core subsets, caller diagnostics and combined conformance |

After P2 approval, P3.20 can proceed independently of the borrowing work.
P3.17–19 share one implementation and review after P3.16 under
[ADR-024](ADR-024.md), with separate acceptance evidence. P3.21 requires
all three plus P3.20 and must complete before Phase 4.
It also gates [Yom v0.1.0-alpha.1](../planning/releases/v0.1.0-alpha.1.md):
the first preview requires native Windows and Linux x86-64 together.

**Exit gate:** Scoped cleanup on all supported exits; alias and escape violations rejected. Contract gate: Reject effects, unsafe calls, suspension and unknown termination.

## Phase 3.5 — Developer experience

Owner-approved 2026-12-29. This is the opening milestone of ledger Phase 4,
using the approved P3 gate. The milestone name adds no fractional gate.
P3.24 supplies the development extension; release acceptance requires the
installed product. Follow the [working plan](WORKING_PLAN.md) for delivery order.

Use the [parallel dispatch plan](../planning/phase-04/parallel.md). Start
dependencies and additional acceptance dependencies are distinct. All require
P3 approval. A draft or prototype cannot satisfy an acceptance dependency.

| Work order | Start after / also accept after | Acceptance target |
|---|---|---|
| [DX.01](../planning/phase-04/DX.01.json) Editor audit | P3.24, P3.40, P3.37 | Account for Alpha 1 syntax, setup and delivery gaps |
| [DX.02](../planning/phase-04/DX.02.json) Language support | DX.01 | Highlight and indent supported syntax; validate snippets |
| [DX.03](../planning/phase-04/DX.03.json) CLI integration | DX.01 | Discover installed CLI, respect trust and saved state, locate errors |
| [DX.04](../planning/phase-04/DX.04.json) VSIX | P3.24 / DX.02 + DX.03 | Produce versioned, checksummed, installable package |
| [DX.05](../planning/phase-04/DX.05.json) Clean installs | P3.21, P3.24 / DX.04 | Exercise packaged CLI and VSIX on Windows and Linux |
| [DX.06](../planning/phase-04/DX.06.json) Onboarding | P3.24, P3.40 / DX.05 | Follow shipped guide from installation through error recovery |
| [DX.07](../planning/phase-04/DX.07.json) Usability baseline | P3.37 / DX.06 | Report timings, friction, independent verdict and distribution readiness |

DX.07 is required before P4.01. Publication requires a separate owner decision.

## Phase 4 — Developer experience, shared memory and generics

The owner approved [native integration](../planning/native-integration.md)
as a parallel Phase 4 track on 2026-12-30. NI-01–04 have separate acceptance
records and do not block language tasks or phase exit. The later P5/P6
orders own production integration and completion credit.

| ID | Work package | Acceptance target |
|---|---|---|
| P4.01 | Generic type parameters | Parse generic declarations |
| P4.02 | Generic type inference | Infer or reject ambiguous type arguments |
| P4.03 | Monomorphization | Generate correct specializations |
| P4.04 | Trait declarations | Define trait signatures |
| P4.05 | Trait implementations | Resolve implementations and reject conflicts |
| P4.06 | Generic constraints | Reject unsatisfied bounds |
| P4.07 | Shared object representation | Define strong weak control block layout |
| P4.08 | Retain/release operations | Balance retain and release on all paths |
| P4.09 | Weak references | Reject upgrade after last strong release |
| P4.10 | Shared immutability | Reject unsynchronized shared mutation |
| P4.11 | Atomic RC implementation | Stress atomic retain release and upgrade |
| P4.12 | RC overflow protection | Test overflow policy without wraparound |
| P4.13 | Closure implementation | Validate capture moves and escapes |
| P4.14 | Generic list | Test generic list ownership and bounds |
| P4.15 | Hash map and set | Test hashing equality and destruction |
| P4.16 | Iteration protocols | Validate iteration and mutation restrictions |
| P4.17 | Cycle diagnostics | Document leaks and warn on detectable cycles |
| P4.18 | Memory stress testing | Stress RC and weak races using host runtime tests |
| P4.19 | Generic and trait contracts | Type-check predicates for permitted type arguments |
| P4.20 | Contract inheritance and refinement | Reject stronger preconditions and unproved weakening |

**Exit gate:** Reviewed DX.01–07 with clean Windows and Linux editor installations and usability baseline. Generic collections, weak invalidation, RC overflow and race stress tests; cycles documented. Contract gate: Reject stronger preconditions and unproved weakening.

## Phase 5 — Practical applications

| ID | Work package | Acceptance target |
|---|---|---|
| P5.01 | C primitive types | Verify C scalar sizes |
| P5.02 | External declarations | Parse extern signatures |
| P5.03 | Unsafe blocks | Reject unsafe calls outside unsafe blocks |
| P5.04 | Raw pointers | Validate pointer operations and null contracts |
| P5.05 | C-compatible structures | Compare C fixture field offsets |
| P5.06 | Foreign function calls | Call C fixtures with correct ABI |
| P5.07 | Foreign callbacks | Test callback lifetime and thread contracts |
| P5.08 | Foreign resource wrappers | Match foreign allocator and release functions |
| P5.09 | Module system | Extend P3.26 resolution to general imports, visibility and cycles |
| P5.10 | Standard library loading | Extend P3.26 to deterministic loading across the module graph |
| P5.11 | Filesystem | Test file errors and cleanup |
| P5.12 | Paths | Test path handling |
| P5.13 | Environment and arguments | Read args and environment safely |
| P5.14 | Process execution | Capture output and exit status |
| P5.15 | JSON support | Round-trip JSON and reject malformed input |
| P5.16 | Time utilities | Test durations and timestamps |
| P5.17 | Package manifest | Validate manifest schema |
| P5.18 | Local dependencies | Build local dependency graph |
| P5.19 | Git dependencies | Pin Git revisions |
| P5.20 | Lockfile | Verify lockfile reproducibility |
| P5.21 | SQLite integration | Run SQLite create query close fixture |
| P5.22 | First dogfood application | Read config execute build and propagate status |

**Exit gate:** SQLite fixture and usable local remote-build CLI subset; reproducible dependencies.

## Phase 6 — Concurrency and networking

[ADR-022](ADR-022.md) and the [supervised tasks proposal](../planning/phase-06/supervised-tasks.md)
map background task ownership and observability to the work below.
Detailed scheduling is pending review.

| ID | Work package | Acceptance target |
|---|---|---|
| P6.01 | Thread-safety type rules | Reject nontransferable captures |
| P6.02 | Cross-thread ownership | Invalidate moved values across threads |
| P6.03 | Runtime threads | Join threads and handle failures |
| P6.04 | Atomics | Test atomic ordering contracts |
| P6.05 | Mutexes | Prevent unguarded mutation |
| P6.06 | Channels | Test channel close and ownership transfer |
| P6.07 | Async type semantics | Define task and future ownership |
| P6.08 | Async lowering | Lower suspension and resumption |
| P6.09 | Async executor | Schedule tasks and report failures |
| P6.10 | Async suspension safety | Reject prohibited borrows across await |
| P6.11 | Task spawning | Validate owned captures |
| P6.12 | Structured task scopes | Join children before scope exit |
| P6.13 | Parallel blocks | Test branch results and failure policy |
| P6.14 | Cancellation | Test cooperative cancellation |
| P6.15 | Cancellation cleanup | Drop suspended resources exactly once |
| P6.16 | Timers and deadlines | Test deadlines and timer cancellation |
| P6.17 | Async I/O | Exercise readiness and shutdown |
| P6.18 | TCP networking | Test TCP connect accept and close |
| P6.19 | UDP networking | Test UDP send receive |
| P6.20 | TLS integration | Validate certificates using audited library |
| P6.21 | HTTP client | Test HTTP errors and timeouts |
| P6.22 | HTTP server | Serve concurrent requests |
| P6.23 | Concurrency stress tests | Stress cancellation and race invariants |
| P6.24 | Dogfood HTTP service | Run load fixture and verify shutdown |
| P6.25 | Async function contracts | Test first-poll checks, normal completion and cancellation distinction |
| P6.26 | Concurrency-aware invariants | Reject unguarded shared mutable reads and escaping borrows |

**Exit gate:** HTTP service, structured task joining, cancellation cleanup and race tests. Contract gate: Reject unguarded shared mutable reads and escaping borrows.

## Phase 7 — Tooling and optimization

| ID | Work package | Acceptance target |
|---|---|---|
| P7.01 | Concrete syntax preservation | Preserve comments and trivia |
| P7.02 | Formatter | Verify formatter idempotence |
| P7.03 | Semantic database | Expose resolved semantic facts |
| P7.04 | Incremental analysis | Invalidate dependent queries after edits |
| P7.05 | Public query schema | Validate versioned JSON schema |
| P7.06 | Symbol inspection | Return symbol IDs and spans |
| P7.07 | Type inspection | Return inferred and declared types |
| P7.08 | Ownership inspection | Report moves borrows and drops |
| P7.09 | Dependency inspection | Return module and package edges |
| P7.10 | Call graph inspection | Distinguish static and unresolved calls |
| P7.11 | Structured fix suggestions | Validate suggested source edits |
| P7.12 | Language server | Implement LSP lifecycle |
| P7.13 | IDE navigation | Test hover references and definitions |
| P7.14 | Completion | Test completion in incomplete source |
| P7.15 | VS Code language server integration | Extend P3.24 with LSP and run editor smoke tests |
| P7.16 | Documentation generator | Generate API documentation |
| P7.17 | Benchmark runner | Measure repeatable workloads |
| P7.18 | Coverage support | Verify coverage mapping |
| P7.19 | Memory profiler | Report allocation and retention counts |
| P7.20 | Constant folding | Preserve overflow and error semantics |
| P7.21 | Dead-code elimination | Preserve side effects and drops |
| P7.22 | Escape analysis | Prove nonescaping allocation candidates |
| P7.23 | RC elimination | Preserve RC and weak semantics |
| P7.24 | Allocation reuse | Reuse only uniquely owned compatible allocations |
| P7.25 | Incremental compilation | Invalidate cache on changed inputs |
| P7.26 | Performance regression suite | Compare reproducible baseline and optimized runs |
| P7.27 | Public contract inspection API | Validate versioned JSON clause IDs, spans and enforcement status |
| P7.28 | Static contract analysis | Report proven, violated, unknown and unsupported without false proofs |
| P7.29 | Proven redundant-check elimination | Preserve traps and semantics; differential tests and proof evidence |
| P7.30 | Contract-aware property testing | Generate valid inputs and negative fixtures; never equate tests with proofs |

**Exit gate:** Formatter idempotence, LSP integration, versioned JSON queries and measured optimizations. Contract gate: Generate valid inputs and negative fixtures; never equate tests with proofs.

## Phase 8 — Production hardening

| ID | Work package | Acceptance target |
|---|---|---|
| P8.01 | Arena allocator | Release arena storage safely |
| P8.02 | Generational handles | Reject stale and wrong-arena handles |
| P8.03 | Graph collections | Test graph traversal and deletion |
| P8.05 | Linux ARM64 | Run ARM64 conformance |
| P8.07 | macOS ARM64 | Run macOS conformance |
| P8.08 | Cross-compilation | Validate target linker and sysroot |
| P8.09 | Runtime portability | Test platform runtime services |
| P8.10 | Debug information | Map native debug info to source |
| P8.11 | Stack traces | Report source locations on failures |
| P8.12 | Lexer and parser fuzzing | Fuzz malformed source |
| P8.13 | Semantic analyzer fuzzing | Fuzz types and ownership |
| P8.14 | MIR fuzzing | Fuzz invalid MIR |
| P8.15 | Differential fuzzing | Compare interpreter and native executions |
| P8.16 | Runtime sanitizer testing | Run supported sanitizers and document gaps |
| P8.17 | Dependency security | Verify dependency integrity |
| P8.18 | Reproducible builds | Compare clean build artifacts |
| P8.19 | Long-running stress tests | Measure memory under sustained load |
| P8.20 | Real industrial workload | Run bounded edge connector workload |
| P8.21 | Performance characterization | Publish methodology and results |
| P8.22 | Release distribution | Verify installation and uninstall |
| P8.23 | Optional SMT solver integration | Bound solver time; unknown retains checks; ordinary builds need no solver |
| P8.24 | Contract verification fuzzing | Fuzz predicates and proof/backend equivalence; reject false proof claims |

**Exit gate:** Target conformance, fuzzing, long-running workload and documented benchmarks. Contract gate: Fuzz predicates and proof/backend equivalence; reject false proof claims.

## Phase 9 — Stable release

| ID | Work package | Acceptance target |
|---|---|---|
| P9.01 | Specification completeness | Resolve normative specification gaps |
| P9.02 | Grammar stabilization | Freeze versioned grammar |
| P9.03 | Memory safety audit | Obtain independent memory soundness review |
| P9.04 | Concurrency safety audit | Obtain independent concurrency review |
| P9.05 | Unsafe runtime audit | Audit unsafe invariants and FFI |
| P9.06 | Standard library freeze | Freeze public library APIs |
| P9.07 | Compatibility policy | Publish source compatibility policy |
| P9.08 | Package compatibility | Define dependency version rules |
| P9.09 | Compiler query compatibility | Freeze query schema compatibility |
| P9.10 | Migration tooling | Test migration fixtures |
| P9.11 | Contract semantics stabilization | Freeze normative grammar, enforcement and compatibility policy |
| P9.12 | Contract soundness review | Independent review of runtime checks, proof assumptions and ownership interaction |
| P9.13 | Release candidate | Build feature-frozen candidate |
| P9.14 | Regression validation | Run full target regression matrix |
| P9.15 | Learning documentation | Publish tutorials with executable examples |
| P9.16 | Security response policy | Publish vulnerability reporting process |
| P9.17 | Final dogfood validation | Run representative production-like application |
| P9.18 | Stable release | Approve release only after all gates pass |

**Exit gate:** Independent safety review, compatibility policy, release matrix and signed-off release. Contract gate: Independent review of runtime checks, proof assumptions and ownership interaction.

## Dogfood and constraints
First dogfood: small local remote-build CLI subset, not a full rewrite. Later: HTTP service, semantic API integration, bounded industrial edge workload. No mandatory tracing GC or cycle collector. Atomic RC initially; restricted borrows; no asynchronous destructors initially. Generic monomorphization and Linux-first are proposed implementation choices. Resolve Option/Result representation before P3 (generic built-ins or concrete specialization); full user generics arrive P4. Preserve source trivia early for later formatter. Runtime race tests precede language concurrency. Git dependencies must be pinned before use. Independent safety review is a release blocker, not a claim of proven soundness.

## Task execution
Before implementation, Lead must refine allowed files, exact fixtures, task-specific commands and unresolved semantics. JSON task files are starter work orders, not evidence of implementation. CI commands apply once workspace exists; early design tasks require document review instead.
