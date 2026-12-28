# Phase 2 fixtures

`valid/` programs are type-correct, ownership-clean and leak-free; tests run
them through both the reference interpreter and the native Cranelift pipeline
and compare stdout, exit status and allocation counters.

`invalid/` contains compile-time rejection fixtures (`E2001`, `E2015`–`E2021`)
plus two type-correct runtime-trap fixtures (`bounds_trap.yom` and
`invariant_fail.yom`).
