# Early native baseline

Owner-approved Phase 3 work after joint P3.17–19 acceptance. P3.34–35 can
run alongside P3.21. P3.36 needs native Windows support. None of these
tasks blocks Alpha 1. Retain the later benchmarking tools (P7.17, P7.26)
and published characterization (P8.21).

## What does the clock measure?

Have one external runner use a monotonic clock (e.g. Python
`time.perf_counter_ns()`) from just before launching each child through
completion and output collection. Validate the output outside the interval.
This includes process startup, interpreter startup for Python, work and
shutdown. Measure a minimal program separately. Do not subtract its time
or report whole-process measurements as individual function timings.
Batch many iterations per process for short workloads. Separate compiler
invocation from execution and record cache state.

No Yom clock API is needed. If a later experiment must isolate one operation
from setup, use [std.time](milestone-2/LIBRARY-01.md) after its own review,
with equivalent boundaries in each language. Never time elapsed work by
subtracting calendar timestamps.

## Comparison protocol

- Compare Yom native, C, Rust, Go and Python on the same host within a run.
  Use optimized builds and record exact flags, safety settings, versions,
  revision, OS, CPU, runner limits and inputs. Keep Yom contracts enabled.
- Use the same algorithm, iteration count, runtime inputs and observable
  output. Check known answers on small and measured cases. Keep arithmetic
  in range and document differences in checking, memory and error semantics.
  For contract costs compare equivalent explicit checks and distinguish
  estimates from measured totals. Never disable required checks.
- Predeclare warmups, repetition count, interleaved order and workload
  sizes before collecting results. Retain raw samples, median and spread.
  Reject failed exits and output mismatches; explain missing data.
- Report elapsed time, startup, compilation, artifact size, peak memory
  and allocations where comparable. Label units, collection method and
  unavailable metrics. Separate instrumentation runs from timings. Do not
  compare script size with linked binary size or rank across different hosts.
- Linux via rbuild; native Windows via approved GitHub Actions. Record
  revision and job IDs, Actions URLs and raw evidence. Report runner noise
  and repeat before attributing changes to the compiler.
