# Yom: start here

**Current priority: Phase 2 gate approval.** Phase 2 tasks P2.01-P2.26 are completed after independent review. Phase 3 is on hold pending explicit owner approval of the Phase 2 gate.

After approval, keep the application-first sequence. The owner moved
[shared target support](phase-03/P3.20.json) and [native Windows x86-64](phase-03/P3.21.json)
into Phase 3, before advanced memory work. Both are currently blocked.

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

**Phase 2 gate: pending explicit owner approval.** The
[consolidated review](../docs/phase-2/REVIEW-CONSOLIDATED.md) initially
requested changes R1-R3; [P2.26](phase-02/P2.26.json) resolved them and a
fresh independent re-review returned **ACCEPT**. P2.01-P2.18 were then accepted
in dependency order. Completing the tasks does not approve the phase gate.
[ADR-006](../docs/ADR-006.md) remains a proposal, not an approved decision.

## Before starting work

Read the task JSON, confirm its dependencies and gate, and check the working
tree. If this summary differs from the ledger, follow the ledger and correct
this page. Follow [root instructions](../AGENTS.md) and
[review rules](../docs/AGENTS.md). Use `rbuild` only for builds and tests.

The Lead updates this page when the active task, blocker or milestone changes.
Keep detailed commands, evidence and verdicts in the task JSON rather than
copying logs or totals here.
