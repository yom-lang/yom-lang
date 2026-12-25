# Runtime

Small Rust runtime linked as static archive where possible. Expose versioned internal C ABI for allocation, RC, weak upgrade, strings, panic, IO and scheduler. Allocator uses platform allocator initially; alignment and overflow checked. No hidden tracing GC. Runtime metadata records payload layout and drop function. Panic prints span and aborts initially. Debug instrumentation tracks allocation counts and leaks; release checks retain memory safety. Async runtime may wrap proven Rust libraries rather than custom reactor; evaluate Tokio versus smaller executor at phase gate. Runtime ABI internal, compiler/runtime versions must match.

Contract failure reports clause metadata and aborts initially; no cleanup guarantee on abort.
