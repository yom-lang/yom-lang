# Agents

Lead owns spec and phase gates; Explorer investigates libraries and design alternatives; Builder implements bounded tasks; Reviewer independently checks correctness and safety. Each task includes spec references, inputs/outputs, allowed files, acceptance tests and dependencies. Never silently change semantics; submit ADR proposal. No unsafe Rust without documented invariant and review. No unverified benchmark claims. Run cargo fmt/check/test/clippy and conformance suite; use existing remote build workflow if available. Commit small changes; report commands, failures and remaining risks. Reviewer blocks unsafe or incomplete work; Lead resolves conflicting changes. Maintain deterministic fixtures and avoid speculative features.

Agents MUST preserve contracts and never remove unproven checks or claim proof from tests. Review ADR-002 and CONTRACTS.md.
