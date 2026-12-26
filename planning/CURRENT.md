# Yom: start here

**Current priority: stabilize Phase 2.** Fix existing behavior before
expanding the language. Phase 3 is on hold pending explicit owner approval
of the Phase 2 gate.

1. [Core guide](../docs/CORE.md) — what people and coding agents should learn.
2. [Working plan](../docs/WORKING_PLAN.md) — six milestones and what waits.
3. [Progress and gates](progress.json) — authoritative counts and approvals.
4. [Detailed roadmap](../docs/PHASES.md) and [task index](roadmap.json) — dependencies and work orders.

## Stabilization queue

| Work order | Outcome | Position |
|---|---|---|
| [P2.19](phase-02/P2.19.json) | Prevent builds from overwriting source files | Completed |
| [P2.20](phase-02/P2.20.json) | Use consistent storage for nested aggregates | Completed |
| [P2.21](phase-02/P2.21.json) | Reject hidden effects in contracts and invariants | Completed |
| [P2.22](phase-02/P2.22.json) | Protect nested fields from unchecked mutation | Completed |
| [P2.23](phase-02/P2.23.json) | Prevent mutation through read-only buffer parameters | Completed |
| [P2.24](phase-02/P2.24.json) | Bound parser recursion and default expansion | Completed ([ADR-007](../docs/ADR-007.md)) |
| [P2.25](phase-02/P2.25.json) | Correct evaluation order, spans and parser limits | Completed ([ADR-008](../docs/ADR-008.md)) |

**Changes requested: [consolidated review](../docs/phase-2/REVIEW-CONSOLIDATED.md).**
P2.01–P2.02 accepted. P2.03 is the first unresolved dependency. Address
overlapping borrows, moved-from MIR values and unsafe string constants
together before re-review. Later passes do not bypass the dependency chain.
Completing the corrections does not approve the phase.
[ADR-006](../docs/ADR-006.md) remains a proposal, not an approved decision.

## Before starting work

Read the task JSON, confirm its dependencies and gate, and check the working
tree. If this summary differs from the ledger, follow the ledger and correct
this page. Follow [root instructions](../AGENTS.md) and
[review rules](../docs/AGENTS.md). Use `rbuild` only for builds and tests.

The Lead updates this page when the active task, blocker or milestone changes.
Keep detailed commands, evidence and verdicts in the task JSON rather than
copying logs or totals here.
