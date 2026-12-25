# Compiler

Rust workspace: lexer, parser, ast, resolve, types, hir, mir, ownership, codegen, diagnostics, driver, runtime, tools. Pipeline source -> tokens -> AST -> resolved typed HIR -> CFG MIR -> ownership/borrow validation -> drop elaboration -> RC insertion -> verification -> Cranelift object emission -> system linker. No backend may bypass safety passes. Source spans retained throughout. Linux x86-64 ELF first, system C linker and runtime static archive; external libraries may remain dynamic. Cross compilation requires target sysroot/linker, not promised initially. Use pinned dependency versions and reproducible build metadata. Compiler errors never emit executable; internal errors distinct. Reference MIR interpreter is independent oracle. Incremental query cache later, keyed by source/dependency/compiler version/target. No LLVM until measured need.

Preserve contracts through AST/HIR and lower to validated MIR checks; see CONTRACTS.md.
