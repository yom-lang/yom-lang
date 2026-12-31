# Memory Model

## Normative ODARC semantics
Value-oriented, unique ownership by default for non-Copy values, explicit Shared[T] for shared ownership. No mandatory tracing GC or cycle collector; no alternate semantic memory modes. Stack/register/heap placement is an optimization, not a language guarantee. Strings and collections initially uniquely owned, clone explicitly; small values may be copied. Shared assignment retains, drop releases. `shared expr` consumes an owned value; `move x` explicitly invalidates x; ordinary assignment of non-Copy values also moves. Compiler tracks initialized/moved state on every CFG path, rejects partial moves initially. Drop exactly once for each initialized owned value, reverse declaration order at scope exit; temporary cleanup at full-expression end. Panic abort and process termination do not guarantee cleanup.

## Borrowing
Parameters `x: T` borrow read-only for call duration (Copy scalars passed by value); `mut x: T` exclusive borrow, call `f(mut x)`; `take x: T` consumes, call `f(move x)`. Borrowed values cannot be returned, stored in aggregates, captured by escaping closures, or held across await. Copy/clone into owned return values. Reject overlapping mutable and read accesses; initially conservatively treat entire root binding as alias unit. No user lifetime parameters. Compiler must reject use after move, uninitialized access and invalid aliases at joins and loops. Bounds checks mandatory unless proven redundant.

## Collections

`List[T]`, `Map[K, V]` and `Set[T]` (ADR-040) are compiler-known, uniquely
owned non-Copy handles. Their elements/keys/values are dropped in reverse
storage order or stored order as appropriate, on `clear`, replacement,
removal, collection drop and normal function cleanup; no collection allocation
or element may escape its owner. `clone(collection)` is an explicit deep clone
of the handle, storage and owned contents; dropping the copy is independent.
`Copy` elements/keys/values are read and cloned into storage using their
runtime descriptors. Non-Copy elements/keys/values require explicit `move`
transfer; if an operation does not retain the value (duplicate set insert,
map replacement, missing remove, invalid list insert), the moved value is
consumed and dropped exactly once by that operation. `pop`, `remove_at` and
`remove` transfer the stored value out in the returned `Option`. Resource
types cannot be stored in collections because collection cleanup cannot run
resource destruction hooks. A collection containing `Child` cannot be cloned,
following the general `Child` rule. Nested collections are owned handles like
any other non-Copy element. Generic collection operations resolve their Copy
slot modes per specialization; a generic body cannot leave a non-Copy value
implicitly copied or unconsumed.

## Iteration and scoped borrows (Stage 6; ADR-041)

A `for` loop's loop binding is the only source-level name that denotes a
scoped borrow; there is no source reference type, lifetime annotation or
dereference syntax. Read iteration (`for x in src`) and mutable iteration
(`for mut x in src`) hold a loop-wide shared or exclusive borrow of the source
root binding (the whole binding is the alias unit): read allows nested read
loops and root reads; mut rejects every other root access. The borrowed loop
binding is a borrowed local with no drop flag: it is never dropped by the
loop, cannot be moved, taken, returned, stored in an aggregate/collection or
dropped, and has no independent owner; its storage belongs to the source
collection/array. Mutating through a mutable binding (`for mut`) is write-back
on replacement or call copy-out; in-place handle-backed mutation already
targets the stored payload. A for-mut loop over an array/List does not allocate
per element: hidden `int` cursor/slot locals and a borrowed binding local
suffice. Read/mut iteration leaves the source owned by its caller, unchanged
in length and usable after the loop.

Consuming iteration (`for x in move src`) transfers the moved array,
List/Map/Set or owned Iterator into a hidden loop-owned local at entry and
zeroes/deletes each taken slot as it is yielded; the ordinary flagged drop
path releases that owner at loop exit (normal exhaustion, `break`, `return`,
`?`) after current body-scope and owned-binding cleanup, releasing every
not-yet-taken element/key (and untaken Map values) exactly once and freeing
storage once. The source binding stays moved/unavailable after the loop even
when the collection is empty or the loop breaks before its first element.
Owned consuming bindings are ordinary owned locals with normal `let`/`var`
mutability and drop behavior; `for mut x in move ...` is accepted for arrays,
List, Map/Set and iterators (not ranges) and yields a mutable owned binding.
Map/Set iteration order is deterministic table slot order for the run and not
a stable API guarantee. Custom `Iterator[E]` loops move the iterator into a
hidden owned local, call `next(mut it)` once per iteration at the head, yield
an owned `Option[E]` payload on `Some`, and drop the iterator once at loop
exit; no cloning or reference value is produced. Loop invariants run after
source acquisition/borrow entry, after each iteration's cleanup/write-back and
once on exit; ordinary pure-predicate and failure rules apply.

## Shared objects
Shared[T] requires deep immutability except approved synchronization primitives. Initial implementation uses atomic strong/weak counters for all Shared allocations; thread-local non-atomic optimization only after proof, never change representation while aliased. Strong count zero destroys payload once; allocation freed after final weak reference and implicit control-block weak reference are released. Weak upgrade atomically increments only a nonzero strong count; returns Option[Shared[T]]. Counter overflow traps before wrap. Acquire/release ordering and race tests required. Strong cycles may leak; use weak links or arenas. No claim of leak freedom.

## Resources
`resource` declares a non-Copy, non-Clone type with a nonthrowing `fn close(mut self)` destruction hook (P3.11, ADR-021). The compiler invokes the hook exactly once, through the ordinary guarded drop path on normal exits (scope exit, early return, `?` error exit, temporary cleanup), before releasing the fields in reverse declaration order; the hook borrows the live owner and never runs on moved owners or partially initialized shells. Construction is deferred: explicit initializers evaluate left to right, then selected defaults, every operand snapshotted at evaluation, and only then is the shell allocated and filled contiguously — an early `?` cleans only the evaluated temporaries, and an untransferred outer resource temporary (created last) closes before the temporaries its initializers created. There is no general change to struct copyability: an ordinary struct of scalars stays Copy, and only the `resource` declaration kind is move-only. Resources may be direct locals, temporaries, borrowed read/`mut` values, `take` parameters and direct returns; they cannot be stored nested (fields, fixed-array elements, enum/`Option`/`Result` payloads) until descriptor cleanup can invoke nested hooks. Explicit fallible flush/commit methods stay separate ordinary methods. A resource may declare `invariant` clauses (P3.17, ADR-024 section B): they check once after the contiguous construction stores complete (immediately after allocation when there are no fields), at ordinary `mut self`/read-receiver method entry and normal exit - after `ensures`, including on `Err` and `?` exits - and, since ADR-028, at the entry of any function for each non-receiver parameter whose checked type is or contains an invariant-bearing resource (read, `mut` or `take`, after the receiver check and before `requires`), with `mut` parameters rechecked on normal exit before copy-out and method return values checked after `ensures`, but never during destruction, so the hook may leave fields cleared; a move or transfer itself adds no check beyond a callee's parameter-entry check. Invariant-bearing resource fields are protected exactly like invariant-bearing struct fields (`E2018` outside the type's own methods); resources without invariants keep ordinary external field mutation. A `?` while evaluating a field initializer still allocates no shell, so neither an invariant check nor the hook can run for the partial object. `with x = expr:` (P3.12, ADR-023) evaluates `expr` once in the enclosing scope into a mutable binding that lives only in its suite and cannot be moved or replaced there (`E2026` at any whole-owner transfer: binding initializer, assignment value or target, return, nested acquisition, or a `take` argument — functions, methods and nested calls alike, checked through parentheses by resolved identity; acquisition from a borrowed read/`mut` parameter or receiver is `E2001` at the source). It is modelled as a lexical block whose first local is that checked owner, using the ordinary guarded drop and shared return paths: initializer temporaries finish before the first suite statement, and on fallthrough, return, `?`, break and continue the live body locals drop in reverse order, then the scoped owner exactly once, then any other exited scopes; an inner loop control does not close an enclosing owner and each iteration acquires anew; a failure before acquisition (for example a `?` in the initializer) releases only live values, never the absent owner. Cooperative-cancellation cleanup remains Phase 6. No async destructor in initial model; async close is explicit. Destructors cannot suspend or propagate errors; panic aborts. Partially initialized aggregates drop only initialized fields. FFI wrappers must track foreign allocator and handle ownership.

Error propagation (P3.10, ADR-018) follows the same normal-exit rules: on `Err` the transferred error payload moves into the return value exactly once and is never dropped by the early return, earlier temporaries of the enclosing expression and partially built aggregates drop exactly once (stored fields only — unstored zeroed slots are skipped, never dropped), and live scope owners drop in reverse declaration order before `ensures` runs on the shared exit path. A skipped operand or argument was never evaluated, so it owns nothing to drop.

Mandatory Result handling (P3.30, ADR-019) adds no ownership transfer: each completed direct `Result` production starts a pending outcome tracked path-sensitively on merged MIR after ordinary ownership; copy/clone add representatives, move transfers the representative, and assignment evaluates the RHS first, then retires the old destination before installing the new value (self-assignment preserves aliases). Successive executions of one production site are distinct outcomes even while an older one survives in an outer binding. A direct `mut` slot replaced by a callee retires the caller's old representative at the completed call (other aliases survive) and installs the pending replacement as a fresh caller obligation; unchanged borrows and `mut` receivers transfer nothing. Aggregate stores end direct tracking (the container's ordinary drop then governs), borrowed views start no obligation, and `discard_result` acknowledges only the compile-time group — the named owner stays live and drops normally at scope exit, and temporaries drop normally at statement end. Losing the last pending representative at overwrite, temporary cleanup, scope exit, or a normal return/`?` Err exit is `E2025`; abort-only traps are not normal returns and report no loss. Ordinary cleanup, drop order, and postconditions are unchanged on every exit.

Interactive input (P3.23, ADR-020) adds no ownership transfer beyond the ordinary `Result` rules: `read_line` returns an owned non-Copy `Result[string, InputError]` (the string is a fresh tracked allocation made only after the line validates; error lines allocate no tracked string, only the enum shells the caller then owns), `parse_int` reads its `string` argument without consuming it and returns a Copy `Result[int, InputError]`, and `InputError` itself is Copy. Losing either outcome — including the last Copy alias — is `E2025`; `discard_result` acknowledges it without dropping the named owner early, and normal error returns drop live owners (including a successfully read line text when a later parse fails) exactly once in the usual order.

## Arenas
Arena[T] owns elements; handles include arena identity, slot and generation. get returns scoped access or None; stale handles rejected; generation exhaustion retires slot. No references escape arena scope. Exact API deferred.

## Validation
MIR ownership analysis precedes drop/retain insertion. Optimizations must preserve observable destruction order and alias semantics. Differential interpreter, fuzzing, negative tests and sanitizers required. Memory safety conditional on correct compiler/runtime and unsafe code contracts.

Contract predicates and old captures obey ODARC; no implicit ownership duplication or escaping borrows. See CONTRACTS.md.
