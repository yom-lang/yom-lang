# Owner-requested P3 exploratory codegen comparison

Isolated from Alpha 1 and the formal P3.36/37 baseline. Use the P3.35
inputs, answers, startup controls and runner per planning/benchmarks.md,
ADR-002 and ADR-026. Scope: this note, yom-codegen src/{lib,emit}.rs,
benchmarks/workloads/codegen.py and .github/workflows/benchmarks.yml.
Compare default vs Cranelift speed and independently omit only redundant
parameter zero stores. Preserve contracts, traps, cleanup and ABI.
Use rbuild fmt, Clippy and locked workspace tests with both changes;
hosted Linux and Windows must verify both sizes for all four variants,
then interleave eleven repetitions after two warmups. Record raw reports
and medians separately. No promotion without review and full conformance.
