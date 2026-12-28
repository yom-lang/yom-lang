# Phase 6 proposal — Supervised background tasks

Owner-approved direction, 2026-12-28. [ADR-022](../../docs/ADR-022.md)
proposes the semantics. This is a planning proposal, not a dispatched
work order. Keep the [existing dependencies and gates](../roadmap.json).
Propose a dedicated `std.task` integration work order after P6.17 and
before the P6.22 server example. It owns `Supervisor`, `TaskClient`,
admission, handles, ID history, failure delivery and the shutdown boundary.
Review scope and dependencies before assigning a ledger ID.

## Integration points

| Existing work | Proposed evidence |
|---|---|
| P6.01–06: transfer, threads, shared state and channels | Reject non-transferable captures, borrowed escapes and unguarded mutation. Verify ownership transfer, channel close, backpressure and cross-thread reference counts. |
| P6.07–10: futures and executor | Demonstrate lazy creation, first poll, suspension, resumption and no guard across `await`. Share one scheduler with structured work. |
| P6.11–13: spawn, scopes and `parallel:` | Verify no orphan tasks, typed admission, handle and ID lookup, result visibility only after join, sibling cancellation and independent background failures. |
| P6.14–17: cancellation, time and I/O | Use a controlled clock and explicit checkpoints to check grace periods, deadlines, stalled tasks and cleanup. |
| P6.22–24: server, stress and application | Submit a report, return its ID before completion, query status from a second request and shut down with outstanding work. |
| P6.25–26: contracts and invariants | Count pre/postcondition executions; reject unsafe shared reads and escaping borrows, including through predicates. |

## Acceptance scenarios to turn into fixtures

Use a controlled scheduler, barriers and virtual time rather than sleep-based
assertions. Exercise interpreter and native behavior where supported, debug
and release on Linux and Windows x86-64.

| Scenario | Expected observation |
|---|---|
| Concurrent requests | Two owned clients await input, submit and query safely. Reject capturing a borrowed supervisor or keeping a borrow across `await`. Retained clients report `Closed` after shutdown. |
| Configuration and identity limits | Reject zero active or failure limits, negative and overflowing values. Zero queue rejects excess work; zero history retains no terminal metadata. Seed the final ID, admit once, then reject with `IdExhausted` without wrapping or polling. |
| One active slot, one queue slot, three submissions | Hold A in `Waiting`, B stays `Queued`, C returns a typed capacity error, no ID or first poll for C. Release rejected captures once. |
| Task identity and metadata | `handle.id()` matches `info` and `list`; names may repeat. No ID reuse after expiry. Foreign, unknown and expired IDs cannot select live work. |
| Completion and retention | Observe `Queued`, `Running`, `Waiting` and a single terminal state. Evict history, then join a retained handle once. Second consumption is invalid. Bound snapshots and retained metadata. |
| Failure delivery | Force failure before/after handle drop, join before/after completion, cancellation during join and shutdown with an unused handle. One error recipient, no silent loss or duplicate payload. Status inspection alone is insufficient. |
| Failure capacity | Keep a failed handle through history eviction. Exhaust the failure budget, observe typed rejection, then join and verify capacity returns. |
| Abandoned delivery | Drop before/after success or cancel a pending join. Count one payload drop for success, one handler call for failure and no user payload for cancellation. After delivery reject pending results across a checkpoint; match first and verify ordinary cancellation cleanup. |
| Live handles after shutdown | Handler consumes a retained failure once, outside locks. Late join reports already-reported failure. Success still transfers once or drops on abandonment; cancellation remains observable. |
| Owner exit | Return early, propagate `Err` with `?` or cancel the owner during shutdown. No child outlives the boundary; cancellation cannot interrupt outstanding cleanup. |
| Scoped vs supervised failure | `parallel:` cancels siblings and joins before propagating. Independent supervised jobs continue unless an explicit policy stops them. |
| Shutdown | Stop admission, drain until grace expiry, request cancellation, report overdue IDs, wait for checkpoints, join all. Check repeated cancel and completion races; never mark still-running work cancelled. |
| Contracts and resources | Queued cancellation: no body or contracts. Running cancellation: no postconditions. `Ok`/`Err`: postconditions once. Release live resources once in reverse order on supported exits. Check traps in isolated processes. |
| HTTP example | `POST /reports` returns an application job ID; authorized `GET /reports/{id}` reads status. A different user cannot look up or cancel it. No persistence implied by the runtime ID. |

Compare CPU speedup, I/O responsiveness under CPU load, task creation,
memory, cancellation latency and throughput against sequential baselines
and comparable Go and Rust programs per the [working plan](../../docs/WORKING_PLAN.md#phase-6-direction-stackless-structured-concurrency).
Report measurements and workload conditions; no assumed performance advantage.

Future work: opt-in progress, retry/restart policies, supervisor trees and
durable jobs each need their own scope and failure semantics.
