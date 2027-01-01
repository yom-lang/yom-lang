# Agents

Start with [current work](../planning/CURRENT.md), [Core](CORE.md) and the
[working plan](WORKING_PLAN.md). Use them for priorities, then verify the
task, dependencies and gate in the ledger before implementation.

Alpha 5 and YNI leads must follow the [cross-session coordination protocol](../AGENTS.md#alpha-5-and-yni-coordination).
At each handoff exchange accepted revisions, overlapping files, validation
evidence and unresolved requests through the separate shared ledger. Keep
task status and approvals in their owning ledgers. Builders and reviewers
report cross-team blockers to their lead rather than contacting peers directly.

Lead owns spec and phase gates; Explorer investigates libraries and design alternatives; Builder implements bounded tasks; Reviewer independently checks correctness and safety. Each task includes spec references, inputs/outputs, allowed files, acceptance tests and dependencies. Never silently change semantics; submit ADR proposal. No unsafe Rust without documented invariant and review. No unverified benchmark claims. Run cargo fmt/check/test/clippy and conformance suite; use existing remote build workflow if available. Commit small changes; report commands, failures and remaining risks. Reviewer blocks unsafe or incomplete work; Lead resolves conflicting changes. Maintain deterministic fixtures and avoid speculative features.

Agents MUST preserve contracts and never remove unproven checks or claim proof from tests. Review ADR-002 and CONTRACTS.md.

## Simple solutions to fundamental problems

State the rule that must hold and the smallest example that breaks it. Fix
the root cause where that rule belongs. Prefer existing APIs and one shared
implementation over parallel logic or a growing list of exceptions.

If a fix keeps accumulating special cases, pause and compare simpler designs
before adding more. Keep regression tests focused on distinct behaviors.
Review broadly, but separate required corrections from speculative extensions.
Never simplify by weakening safety checks, contracts or acceptance criteria.

Keep ordinary ownership easy to use for people and coding agents. Explain
each rule with a small example and a safe correction. Prefer diagnostics
that identify the affected value, the relevant source locations and the
next action, with stable codes for tools. Do not suggest cloning by default.
Before proposing advanced memory machinery, show a real application case,
why the core rules fall short, and the simplest safe alternative considered.
If a planned task conflicts with this priority, ask the owner before starting
it; do not silently skip dependencies or change semantics.

## Independent review

For user-facing Core changes, include a before/after example and assess
the [Core readability criteria](CORE.md#python-like-readability). Identify
any new rule a beginner must learn and why a simpler spelling or existing
feature would not suffice. The full seven-program comparison is required
at release, not for every patch.

Review the whole change before returning a verdict. Do not stop at the first
defect. Map the acceptance criteria to the implementation, callers, tests and
validation evidence. Check positive, negative and boundary cases together,
including interactions and variants of each defect. Consider whether a simpler
design would remove a whole class of errors.

Return one consolidated report grouped by root cause and ordered by severity.
For each finding give the location, expected versus observed behavior,
reproduction or code evidence, and the regression coverage needed. Separate
blocking defects from optional improvements. State what was checked and what
remains unverified. If prerequisites prevent review, list all known gaps.

### Correction reviews

The Lead sends all blocking findings to the builder together. Preserve the
initial review in the task record: the reviewed revision, finding IDs,
acceptance criteria already checked, and any remaining gaps.

After validation, give one fresh independent reviewer the prior report,
the correction diff from the last reviewed revision, affected callers and
dependencies, regression results, and the complete base-to-candidate diff.
Start with the corrections. Check every prior finding and the complete
revised change, but reuse the existing fixture inventory and evidence for
unchanged behavior. Do not commission a second parallel review or repeat
test runs merely to recreate context. Required validation for the exact
candidate still applies.

Report each finding as resolved or open, identify any new blockers, and
summarize the remaining coverage without restating unchanged analysis.
If architecture, scope or assumptions changed, or evidence conflicts,
reassess the affected conclusions explicitly. Keep optional suggestions
separate; they do not trigger another correction cycle.
