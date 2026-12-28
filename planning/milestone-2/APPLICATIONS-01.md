# Core Applications 01

Owner-approved Milestone 2 sequence from `docs/WORKING_PLAN.md`. This is a
planning label, not a new ledger task. Implement with existing Yom features
only; do not change compiler or language semantics.

## Deliverables

Seven single-file, deterministic programs with fixed inputs and no stdin,
arguments, network or external files:

1. `examples/core/calculator.yom` - fixed arithmetic calculations, guarded
   division and an invalid-operation path.
2. `examples/core/bank_account.yom` - account state, deposit, guarded
   withdrawal, balance and a failed-withdrawal case.
3. `examples/core/student_grades.yom` - fixed student scores, total, average,
   highest, lowest and grade classification.
4. `examples/core/inventory_tracker.yom` - fixed inventory records, stock
   updates, total units/value and low-stock reporting.
5. `examples/core/shopping_cart.yom` - fixed cart lines, subtotal, tax,
   discount/guard and total in integer cents.
6. `examples/core/sorting_searching.yom` - fixed integers, visible
   sorting/searching, found and not-found cases.
7. `examples/core/loan_repayment.yom` - fixed principal, rate and term;
   integer-arithmetic interest/repayment summary with invalid-input guard.

Also:

- `examples/core/README.md`: for every program, the exact command, exact
  expected output, representative failure cases and current workarounds or
  limitations (for example integer arithmetic in cents, manual zero-entry
  guards before division, no recoverable `Result` yet, no interpolation).
- `crates/yom-driver/tests/core_applications.rs`: automated tests that read
  every program, run it through the reference MIR interpreter and the native
  Cranelift pipeline, assert identical stdout and exit status, and assert the
  documented expected output. Use existing test helpers and temp-directory
  patterns; do not leak files or processes.

Allowed files: `examples/core/**`, `crates/yom-driver/tests/core_applications.rs`,
`planning/milestone-2/APPLICATIONS-01.md` (only if notes are needed). Do not edit
the compiler, runtime, language specs, ADR files, ledger or other crates.
No commits.

## Constraints

- Use four spaces per indentation level and valid current Yom syntax.
- Keep programs readable for a beginner and for a coding agent.
- Use structs, methods, arrays, strings, loops, functions and native contracts
  where they make the example clearer; do not invent unsupported features.
- Prefer integer cents/basis points over floating point where exact output
  matters.
- Each program must be deterministic and terminate quickly.
- Failure cases must distinguish expected handled application errors from
  contract/trap failures that currently abort.
- Do not weaken or remove checks.

## Validation

Run all validation through `rbuild` only (never local cargo/rustc/fmt):

```text
rbuild cargo test --locked -p yom-driver --test core_applications
rbuild --profile fmt
rbuild --profile clippy
rbuild cargo test --locked -p yom-driver
```

For each program, also capture native CLI output with:

```text
rbuild cargo run --locked -p yom-cli -- check examples/core/<name>.yom
rbuild cargo run --locked -p yom-cli -- run examples/core/<name>.yom
```

Report exact commands, outputs/counts and rbuild job IDs. Note any language
friction or missing standard-library operations discovered while writing the
programs; do not implement library or compiler changes in this task.

## Completion and evidence

Status: **complete**. Seven programs, README and interpreter/native parity
tests were delivered without compiler or language changes.

Builder validation:
- `rbuild cargo test --locked -p yom-driver --test core_applications` - 7 passed (`20261226T150010Z-7cf027b52f8a`)
- `rbuild --profile fmt`, after fixing one line join - passed (`20261226T150055Z-1339d94e3f9c`)
- `rbuild --profile clippy` - passed (`20261226T150115Z-d5c017fa498c`)
- `rbuild cargo test --locked -p yom-driver` - 107 passed (`20261226T150135Z-f49a5d8a2e7c`)
- All seven `yom-cli check` and `run` commands passed; outputs matched
  `examples/core/README.md`.

Lead validation:
- `rbuild cargo test --locked -p yom-driver --test core_applications` - 7 passed (`20261226T150249Z-b30e0b31c69b`)
- `rbuild --profile check` - formatting, lint, build and 476 tests passed (`20261226T150303Z-f073665bb070`)
- `rbuild cargo test --workspace --release --locked` - 476 passed (`20261226T150345Z-1de1c91768e8`)

Friction identified for Core Library 01: no interpolation or int-to-string
formatting; no stdin/arguments/text parsing; no Result/Option (guards and -1
sentinel used); fixed array sizes repeated in types and loops; truncating
integer division for money; no date/time or amortisation support.
