# Compiler

Alpha 1 sets Cranelift `opt_level=speed` for native output on both hosts,
independent of the compiler's Cargo profile. The backend receives verified
MIR with the same runtime contract, arithmetic and cleanup requirements.

When `?`, `match`, a return or an aggregate store needs an owned enum,
MIR lowering can transfer a direct enum constructor or function result.
For example, `let value = read_count()?` evaluates the call once and
transfers its temporary into the dispatch shell. `let value = saved?`
still copies a Copy Result so `saved` remains usable. Fields, indexes and
explicit clones retain their previous handling. This changes neither
source ownership rules nor the order of postconditions and cleanup.

Rust workspace: lexer, parser, ast, resolve, types, hir, mir, ownership, codegen, diagnostics, driver, runtime, tools. Pipeline source -> tokens -> AST -> resolved typed HIR -> CFG MIR -> ownership/borrow validation -> drop elaboration -> RC insertion -> verification -> Cranelift object emission -> system linker. No backend may bypass safety passes. Source spans retained throughout. Host-native ELF (Linux) / COFF (Windows) objects, system C linker and runtime static archive; external libraries may remain dynamic. Cross compilation is not offered: codegen emits only for the compiling host (see below). Use pinned dependency versions and reproducible build metadata. Compiler errors never emit executable; internal errors distinct. Reference MIR interpreter is independent oracle. Incremental query cache later, keyed by source/dependency/compiler version/target. No LLVM until measured need.

Target facts live in one descriptor (`yom_codegen::Target`): triple, pointer width, endianness, C calling convention, object format, object/runtime-archive/executable suffixes, and whether native emission is supported on this host. The selected descriptor is threaded through `CodegenContext`, every signature codegen builds (Yom functions/tests, the C `main` wrapper, runtime imports: machine types, pointer types and `call_conv`) and all `emit.rs` machine-type lookups — there is no default-target fallback inside codegen.

Emission is host-only under ADR-026 (P3.21): the single selector `Target::host()` derives the host target from the compiler's `target_arch`/`target_os`/`target_env` (`x86_64` Linux GNU or `x86_64` Windows MSVC, otherwise none), `Target::DEFAULT` is derived from that selector, and both the driver (through `native_emission_supported()`) and direct codegen require `Target::host() == Some(selected)` before emission — a foreign descriptor is rejected on a supported host, every descriptor is rejected on an unsupported host (the `DEFAULT` fallback value there never authorizes emission), and a matching injected runtime archive cannot authorize a foreign target. Before object construction, `emit_object_for_target` verifies the finished Cranelift ISA's actual facts (triple — which also pins ELF vs COFF — pointer width, endianness and default calling convention) against the descriptor and rejects a mismatch without emitting, then verifies the emitted bytes carry the descriptor's object format (ELF magic, or COFF AMD64 machine `0x8664`) before returning an artifact.

Linux x86-64 (`x86_64-unknown-linux-gnu`, ELF, System V) remains the Linux-host default. Optimization can change instructions while preserving the ELF format and ABI. The existing `emit_object` entry point delegates to `emit_object_for_target(..., Target::DEFAULT)` (the host target). Windows x86-64 (`x86_64-pc-windows-msvc`, COFF, Windows x64 ABI, `.exe`) emits on a Windows host only, with no cross-compilation. Every generated Windows `main`/test wrapper calls `void yom_runtime_init(void)` (provided by the runtime archive) as its first call, before the callee or any other runtime helper, so the CRT streams are in binary mode before generated I/O; Linux wrappers and library objects carry no such import. The driver's matching-archive gate remains separate: an unsupported selection or mismatched runtime archive is still rejected before emission or linking, and actual linking/execution is driver and runtime conformance work.

Preserve contracts through AST/HIR and lower to validated MIR checks; see CONTRACTS.md.
