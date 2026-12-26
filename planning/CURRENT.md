# Yom: start here

**Completed:** [P3.01](phase-03/P3.01.json) — read, mutable and consuming parameters accepted after independent review.

**Next:** Refine [P3.22](phase-03/P3.22.json) for fixed-array `len`, integer `to_string` and `else if`.
Then [P3.24](phase-03/P3.24.json) adds basic VS Code support using the CLI.
Schedule [P3.23](phase-03/P3.23.json) after P3.10 and P3.22. These IDs
preserve the existing numbering; use roadmap order, not numeric order.

**Current priority: Phase 3 — P3.22 Everyday simplicity.** The owner approved the Phase 2 gate. Phase 2 tasks P2.01-P2.26 are completed after independent review. Milestone 2 planning is documented: seven core applications in `examples/core/`, minimum library scope in `planning/milestone-2/LIBRARY-01.md`, and the simplicity audit in `planning/milestone-2/SIMPLICITY-01.md`. P3.22 has satisfied dependencies and an approved prior gate; its work order is pending refinement.

The owner moved
[shared target support](phase-03/P3.20.json) and [native Windows x86-64](phase-03/P3.21.json)
into Phase 3, before advanced memory work. These are not part of P3.01.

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
| [P2.26](phase-02/P2.26.json) | Close borrow overlap and verifier gaps | Completed |

**Phase 2 gate: approved by the owner.** The
[consolidated review](../docs/phase-2/REVIEW-CONSOLIDATED.md) initially
requested changes R1-R3; [P2.26](phase-02/P2.26.json) resolved them and a
fresh independent re-review returned **ACCEPT**. P2.01-P2.18 were then accepted
in dependency order. Phase 3 begins only after the application-first
Milestone 2 sequence.
[ADR-006](../docs/ADR-006.md) remains a proposal, not an approved decision.

## Before starting work

Read the task JSON, confirm its dependencies and gate, and check the working
tree. If this summary differs from the ledger, follow the ledger and correct
this page. Follow [root instructions](../AGENTS.md) and
[review rules](../docs/AGENTS.md). Use `rbuild` only for builds and tests.

The Lead updates this page when the active task, blocker or milestone changes.
Keep detailed commands, evidence and verdicts in the task JSON rather than
copying logs or totals here.
