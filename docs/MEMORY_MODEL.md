# Memory Model

## Normative ODARC semantics
Value-oriented, unique ownership by default for non-Copy values, explicit Shared[T] for shared ownership. No mandatory tracing GC or cycle collector; no alternate semantic memory modes. Stack/register/heap placement is an optimization, not a language guarantee. Strings and collections initially uniquely owned, clone explicitly; small values may be copied. Shared assignment retains, drop releases. `shared expr` consumes an owned value; `move x` explicitly invalidates x; ordinary assignment of non-Copy values also moves. Compiler tracks initialized/moved state on every CFG path, rejects partial moves initially. Drop exactly once for each initialized owned value, reverse declaration order at scope exit; temporary cleanup at full-expression end. Panic abort and process termination do not guarantee cleanup.

## Borrowing
Parameters `x: T` borrow read-only for call duration (Copy scalars passed by value); `mut x: T` exclusive borrow, call `f(mut x)`; `take x: T` consumes, call `f(move x)`. Borrowed values cannot be returned, stored in aggregates, captured by escaping closures, or held across await. Copy/clone into owned return values. Reject overlapping mutable and read accesses; initially conservatively treat entire root binding as alias unit. No user lifetime parameters. Compiler must reject use after move, uninitialized access and invalid aliases at joins and loops. Bounds checks mandatory unless proven redundant.

## Shared objects
Shared[T] requires deep immutability except approved synchronization primitives. Initial implementation uses atomic strong/weak counters for all Shared allocations; thread-local non-atomic optimization only after proof, never change representation while aliased. Strong count zero destroys payload once; allocation freed after final weak reference and implicit control-block weak reference are released. Weak upgrade atomically increments only a nonzero strong count; returns Option[Shared[T]]. Counter overflow traps before wrap. Acquire/release ordering and race tests required. Strong cycles may leak; use weak links or arenas. No claim of leak freedom.

## Resources
`resource` declares non-Copy, non-Clone type with nonthrowing `fn close(mut self)` destruction hook. Compiler invokes once; explicit fallible flush/commit methods separate. `with x = expr:` owns x in block; cannot move x out; cleanup on return, ?, break, continue and cooperative cancellation. No async destructor in initial model; async close is explicit. Destructors cannot suspend or propagate errors; panic aborts. Resource fields drop after hook in reverse order. Partially initialized aggregates drop only initialized fields. FFI wrappers must track foreign allocator and handle ownership.

Error propagation (P3.10, ADR-018) follows the same normal-exit rules: on `Err` the transferred error payload moves into the return value exactly once and is never dropped by the early return, earlier temporaries of the enclosing expression and partially built aggregates drop exactly once (stored fields only — unstored zeroed slots are skipped, never dropped), and live scope owners drop in reverse declaration order before `ensures` runs on the shared exit path. A skipped operand or argument was never evaluated, so it owns nothing to drop.

## Arenas
Arena[T] owns elements; handles include arena identity, slot and generation. get returns scoped access or None; stale handles rejected; generation exhaustion retires slot. No references escape arena scope. Exact API deferred.

## Validation
MIR ownership analysis precedes drop/retain insertion. Optimizations must preserve observable destruction order and alias semantics. Differential interpreter, fuzzing, negative tests and sanitizers required. Memory safety conditional on correct compiler/runtime and unsafe code contracts.

Contract predicates and old captures obey ODARC; no implicit ownership duplication or escaping borrows. See CONTRACTS.md.
