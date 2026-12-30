# Interop

[ADR-033](ADR-033.md) proposes a common adapter boundary for Rust crates
and C libraries. The [native integration workstream](../planning/native-integration.md)
maps that design to the existing FFI requirements below.

`extern "C":` declares foreign functions; calls require unsafe block unless wrapped by audited safe library. Explicit C-compatible scalar types and `repr(C)` structs; no native string, enum, generic or Shared layout crossing ABI. Raw pointers only dereferenced in unsafe. `c_string` is foreign pointer, nullable unless contract states otherwise; copy into owned UTF-8 string with validation. Allocation freed by originating allocator. Callbacks must define context lifetime, thread and unregister protocol; no unwind across ABI. Link manifest lists libraries and search paths; no arbitrary build scripts initially. Test C fixture for layout, calling convention, allocation and callbacks. Example SQLite version wrapper copies borrowed static string; never frees foreign static memory.
