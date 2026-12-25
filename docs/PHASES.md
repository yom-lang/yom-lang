# Phases

Each phase requires green CI, examples, negative tests and updated spec; no dates promised.
| Phase | Deliverable | Exit gate |
|---|---|---|
| 0 | Freeze core grammar, ADR, workspace | review examples and ownership rules |
| 1 | Lexer/parser/types/MIR/Cranelift/CLI | native hello, arithmetic, loops, functions, tests |
| 2 | Owned heap, strings, structs, drops | differential tests, no double drop |
| 3 | Borrows, resources, Result/Option | cleanup and alias negative tests |
| 4 | Shared/Weak, generics, collections | RC race/overflow tests, cycle documentation |
| 5 | C ABI, filesystem, JSON, packages | SQLite fixture and usable CLI utility |
| 6 | Async/parallel, sync, networking | cancellation and data-race tests, HTTP service |
| 7 | LSP, formatter, semantic API, optimizations | stable JSON schema and measured improvements |
| 8 | Arenas, cross targets, hardening | fuzzing, portability, real workload |
| 9 | v1 stabilization | compatibility policy, independent safety review |
First dogfood project: small remote-build CLI subset, not full rewrite. Later edge connector or agent runtime. Advanced optimizations cannot precede correctness.
