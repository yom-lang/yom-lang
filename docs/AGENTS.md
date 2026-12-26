# Agents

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

## Independent review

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

The Lead sends the full set of corrections to the builder together. Fresh
re-review checks every prior finding and the complete revised change, not
just the last reported example.
