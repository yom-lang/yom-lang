# Concurrency

Phase 6 design direction. These features are planned, not available in
the current compiler.

## Three ways to run work

1. **Structured parallel work.** Each top-level statement in `parallel:`
   is an independent child task. Bindings become visible only after a
   successful join. Reject duplicate names; multi-statement branch syntax
   is deferred. On the first error, request cooperative sibling cancellation,
   join every child, then propagate the first observed error. Ordering of
   simultaneous failures is unspecified.
2. **Explicit suspension.** `async fn` returns an owned future. `await`
   consumes it and suspends the caller when needed. Creating a future
   does not start a background task.
3. **Supervised background work.** A task may outlive its creator but
   never its owner. Use a longer-lived supervisor for work that must
   continue after a request returns. No unowned detached tasks. See
   [ADR-022](ADR-022.md) for the proposed `std.task` API, task IDs,
   handles, status queries, bounded admission, failure and shutdown rules.

## Safety and scheduling

Copy `Copy` values, explicitly move owned `Transfer` values or retain
`ShareSafe` shared handles. No ordinary borrows across suspension or task
boundaries. Mutex guards cannot cross `await`. Channels transfer ownership.
Shared mutation requires checked mutexes or atomics. Data-race freedom
is the target; deadlock freedom is not guaranteed.

Use one built-in scheduler and compiler-generated stackless state machines.
Start with a single-threaded event loop for async I/O, then a bounded
worker pool for multicore computation. Blocking FFI uses a separate
blocking pool. `parallel:` supports both CPU and I/O work; concurrency
alone does not promise simultaneous execution.

Cancellation is cooperative at `await` or explicit checkpoints. Cleanup is
synchronous and in reverse order. Cancellation is not a normal return.
Async contracts and guarded invariants follow [CONTRACTS.md](CONTRACTS.md).
Test joining, cancellation, abort behavior, backpressure and cross-thread
reference counting. See the [Phase 6 proposal and test matrix](../planning/phase-06/supervised-tasks.md).
