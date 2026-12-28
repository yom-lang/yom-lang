# External benchmark harness (P3.34)

`benchmarks/runner/run.py` is a portable Python 3.11+ runner using only the
standard library. It implements the owner-approved protocol in
[planning/benchmarks.md](../planning/benchmarks.md):

- External monotonic whole-process timing with `time.perf_counter_ns()`.
- No Yom clock API is used or required, and no Yom safety/contract check is
  ever disabled by the runner.
- Build time, warmups, startup (control workloads) and measured runs are
  kept separate. Control time is reported, never subtracted.
- Raw samples are preserved. Failed executions are never turned into
  timing samples.

Running the self-test or its unit tests makes **no performance claim**;
their durations are fixtures, not measurements of Yom.

> Trusted commands only: the runner executes the argv arrays in the
> manifest directly (`shell=False`, no shell expansion of any kind).
> Never point it at an untrusted manifest.

## Commands

Run from the repository root. Exactly one mode is required.

| Command | Behaviour |
|---|---|
| `python3 -B benchmarks/runner/run.py --verify [--manifest PATH]` | For each workload in manifest order: run `build_argv` once if present, then run `argv` once. Exit 0, exact stdout and exit code are checked. Prints `ok <id>` or `FAIL <id>: <reason> (<phase>)` per workload and continues past failures. |
| `python3 -B benchmarks/runner/run.py --baseline --output PATH [--manifest PATH] [--revision REV]` | Build each workload once (manifest order), run validated warmups (manifest order), then measured repetitions interleaved with the fixed seed. Writes the versioned raw report described below and exits 0 only if every build, warmup and measured run succeeded. |
| `python3 -B benchmarks/runner/run.py --summarize PATH` | Read one raw report file, or every `*.json` file in a directory (sorted by file name, non-recursive), and print a JSON summary to stdout. Executes nothing. |
| `python3 -B benchmarks/runner/run.py --self-test` | Deterministic fixtures only (see below). Exits 0 when every check passes. |

`--manifest` defaults to `benchmarks/workloads/manifest.json` (the P3.35
baseline manifest; it is not part of P3.34). `--output` is required with
`--baseline` and invalid elsewhere; `--revision` is valid only with
`--baseline`. Parent directories of `--output` are created.

Exit codes:

| Code | Meaning |
|---|---|
| 0 | Success (for `--baseline`: a complete `ok` report was written). |
| 1 | An executed build/warmup/run failed (nonzero exit, timeout, missing tool, output mismatch) or a self-test check failed. For `--baseline` a `status: "failed"` report preserving the samples and failures collected so far is still written. |
| 2 | Usage error, unreadable/invalid manifest, unreadable/invalid/failed/incomparable report, or unwritable output. |

## Timing boundary

For each execution the runner encodes stdin, then reads the monotonic
clock immediately before launching the child and again after the child
has completed and its stdout/stderr have been collected. Decoding and
comparing stdout happens afterwards, outside the interval. The measured
interval therefore includes process startup, the work itself and
shutdown; it is **not** a function-level timing.

- All durations are integer nanoseconds (`*_ns`, `"unit": "ns"`).
- A clock reading that moves backwards is an error, never a sample.
- On timeout the direct child is killed and reaped; the execution is a
  failure, not a sample. Grandchildren of a trusted command are not
  managed (no process-group kill), so manifests must only name commands
  whose whole process tree is trusted and bounded.
- `build_argv` runs once per workload before everything else and its
  single duration is reported under that workload's `build` object. It
  is not interleaved with runs and never enters `samples_ns`.
- Warmups run in manifest order, are validated exactly like measured
  runs, and are excluded from `samples_ns`; `warmup_observed` records
  how many were attempted.
- Measured repetitions are interleaved round by round: with
  `random.Random(interleaving_seed)`, each round shuffles the workloads
  that still have repetitions left (a workload drops out when its count
  is exhausted). The seed is recorded in the report, so the order is
  reproducible from the manifest alone.
- `--baseline` is fail-fast: the first failed build, warmup or measured
  run stops execution. The failed report keeps the raw samples collected
  before the failure plus a `failures` list; it must not be summarized
  or quoted as a measurement.
- Statistics per workload: `count`, `median_ns`, `min_ns`, `max_ns`,
  `spread_ns` (`max - min`), all integer ns. For an even sample count
  the median is the floor of the mean of the two middle values.

## Manifest schema (version 1)

A JSON object with exactly these fields:

| Field | Type | Meaning |
|---|---|---|
| `schema` | integer `1` | Only version 1 is accepted. |
| `interleaving_seed` | integer `>= 0` | Fixed seed for the measured-round shuffle. |
| `cache_policy` | non-empty string | Operator-declared cache state, e.g. `"warm"` or `"cold-after-clear"`. Recorded verbatim; the runner does not clear caches and cannot enforce the policy. |
| `toolchain_versions` | object string→non-empty string | Exact declared version of every tool used, recorded verbatim (the runner does not probe tools; the operator owns accuracy). |
| `workloads` | non-empty array | Workload objects below; at least one `workload` and at least one `control` are required. |

Each workload object:

| Field | Required | Meaning |
|---|---|---|
| `id` | yes | Unique, matching `[A-Za-z0-9][A-Za-z0-9._-]*` in full (a trailing newline is rejected). |
| `tool` | yes | Key into `toolchain_versions`; must be declared there. |
| `role` | no (default `"workload"`) | `"workload"` or `"control"`. A control is a minimal program measured separately to characterise process startup (one per tool chain as needed); its samples are reported under `controls`, never pooled with workloads and never subtracted. |
| `flags` | no (default `[]`) | Descriptive flag/safety-setting labels copied to the report. Informational only: `argv`/`build_argv` are authoritative. |
| `argv` | yes | Non-empty array of strings executed directly without a shell. `argv[0]` must be non-empty. |
| `build_argv` | no (`null` default) | Optional argv array run once, timed separately, before warmups. Its stdin is empty and its stdout is not compared. |
| `stdin` | no (`null` default) | Exact stdin text (UTF-8) for run executions, or `null` for immediate EOF. |
| `expected_stdout` | yes | Exact expected stdout text (UTF-8) for every run/warmup execution. |
| `timeout_seconds` | yes | Finite number in `(0, 86400]` (shared sane bound for manifest and report; huge integers such as `10**400` are rejected, not overflowed). Applied per build and per run execution. |
| `warmups` | yes | Integer `>= 0`; validated but unmeasured executions per workload. |
| `repetitions` | yes | Integer `>= 1`; measured samples per workload. Predeclare counts before collecting results. |

Unknown fields, booleans where integers/numbers are required, duplicate
ids, undeclared tools, malformed argv arrays, out-of-range timeouts and
strings containing lone-surrogate escapes (e.g. `"\ud800"`, which cannot
be encoded as UTF-8) are all rejected. Invalid UTF-8 bytes in the file
itself are likewise a clean error (exit 2), never a traceback.
Example (illustrative; the real baseline manifest belongs to P3.35):

```json
{
  "schema": 1,
  "interleaving_seed": 20261228,
  "cache_policy": "warm",
  "toolchain_versions": {"python3": "3.11.2"},
  "workloads": [
    {
      "id": "control-python3",
      "tool": "python3",
      "role": "control",
      "argv": ["python3", "-c", ""],
      "expected_stdout": "",
      "timeout_seconds": 10,
      "warmups": 1,
      "repetitions": 5
    },
    {
      "id": "echo-python3",
      "tool": "python3",
      "argv": ["python3", "-c", "import sys; sys.stdout.buffer.write(sys.stdin.buffer.read())"],
      "stdin": "hello\n",
      "expected_stdout": "hello\n",
      "timeout_seconds": 10,
      "warmups": 1,
      "repetitions": 5
    }
  ]
}
```

## Raw report schema (version 1)

`--baseline` writes `<output>` as JSON (sorted keys, 2-space indent):

- `report_schema: 1`, `status: "ok" | "failed"`, `manifest_schema: 1`.
- `manifest_path` (as given on the command line), `interleaving_seed`,
  `cache_policy`.
- `revision`, `revision_source` (`"explicit" | "git" | "unavailable"`),
  `revision_failure_reason`. `--revision REV` is recorded verbatim;
  otherwise the runner tries `git rev-parse HEAD` in the manifest's
  directory and, if git is absent or fails, records `null` plus the
  reason instead of guessing.
- `environment`: `system`, `release`, `machine`, `cpu`, `host_id`
  (`platform.node()`), `python_version` — captured from the runner host.
  `cpu` is the actual CPU model where the platform exposes one (Linux:
  first `model name` in `/proc/cpuinfo`; otherwise
  `platform.processor()`), or the literal `"unavailable"` when it cannot
  be determined — the architecture is never passed off as a model.
- `toolchain_versions`: copied verbatim from the manifest.
- `unavailable_metrics`: every metric the runner cannot measure
  comparably, each with its reason — currently `peak_memory`,
  `allocations`, `artifact_size` (the manifest names no artifact) and
  `cpu_time` (only whole-process elapsed time is reported). A schema-1
  report must carry this list exactly; the summarizer rejects any other
  `unavailable_metrics` value.
- `controls` / `workloads`: per-workload entries in manifest order with
  `id`, `tool`, `role`, `flags`, `argv`, `build_argv`, `stdin`,
  `expected_stdout`, `timeout_seconds`, `warmups`, `repetitions`,
  `warmup_observed`, `build` (`null` or `{duration_ns, exit_code,
  status}`), `samples_ns` (raw integer ns in execution order),
  `statistics` (`null` until a workload completes), and `status`.
- `failures`: `[{workload_id, phase, reason, detail}]` with phase
  `build | warmup | run` and reason `timeout | missing_tool |
  spawn_error | build_failure | nonzero_exit | output_mismatch`.
  Actual stdout/stderr are never embedded in a report.

Summarizing validates a report strictly before trusting it: schema
version, `status: "ok"`, no recorded failures, sample counts equal to
`repetitions`, `warmup_observed == warmups`, a successful `build` record
present **iff** `build_argv` is present (both tamper directions are
rejected), the exact `unavailable_metrics` list, timeouts within the
shared `(0, 86400]` bound, no lone-surrogate strings, full-match workload
ids, and statistics that exactly recompute from `samples_ns`. Tampered
or failed reports are rejected.

## Summaries and comparability

`--summarize` never executes a command. Reports may be pooled only when
they are comparable, defined exactly as equality of:

- the whole `environment` object,
- `toolchain_versions`,
- `cache_policy`,
- the revision triple (`revision`, `revision_source`,
  `revision_failure_reason`) — differing revision *or* differing source
  (e.g. `explicit` vs `git` for the same string, or known vs
  `unavailable`) is incomparable, and multiple reports may never be
  pooled when the revision is unknown (`"unavailable"`); a single
  unknown-revision report still summarizes, with its triple preserved, and
- every workload/control definition (`tool`, `role`, `flags`, `argv`,
  `build_argv`, `stdin`, `expected_stdout`, `timeout_seconds`,
  `warmups`, `repetitions`) and the workload id set.

Anything else is rejected as incomparable (this includes runs from a
different host). The summary (`summary_schema: 1`) prints the source
labels, the shared environment/toolchain versions/cache policy, the
preserved revision triple, the per-report interleaving seeds, and
per-workload pooled `samples_ns` with `per_report_median_ns` plus
statistics recomputed over the pool. The summary deliberately excludes
raw build durations and the `unavailable_metrics` reasons — those live
only in the raw reports it was built from. Different hosts' results must
be reported side by side, never ranked against each other.

## Self-test and unit tests

`--self-test` exercises only runner fixtures in a temporary directory:
exact stdout/stdin, wrong answer, nonzero exit, timeout, missing tool,
build failure and a script path containing spaces (all via
`sys.executable` children), plus a scripted fake executor and fake
durations proving warmup exclusion, the seeded interleaving order,
integer median/spread over known samples, schema rejection,
incomparable-host rejection and sample pooling. Child fixtures write
bytes via `sys.stdout.buffer` (never text-mode `print`), so expected
stdout comparisons stay byte-exact on any platform; native Windows
validation of the harness is still pending (P3.21 / GitHub Actions) and
has not been run yet. It asserts nothing about real elapsed times.

Validation commands (run from the repository root through the remote
builder, never locally):

```powershell
rbuild python3 -B -m unittest discover -s benchmarks/runner
rbuild python3 -B benchmarks/runner/run.py --self-test
```

## Limitations

- Whole-process elapsed time only: startup is included in every sample
  and characterised separately by control workloads; nothing is
  subtracted and no sample is a function-level timing.
- One host, one run at a time: runner noise is real. Predeclare
  warmups/repetitions/sizes, keep the raw samples, and repeat a run
  before attributing a change to the compiler.
- Build duration is a single observation per workload (`n = 1`), not a
  median; compilation is never mixed with execution samples.
- Peak memory, allocations, artifact size and CPU time are unavailable
  (see `unavailable_metrics`); no values are estimated.
- Expected stdout must be valid UTF-8 text; binary-output workloads are
  out of scope for this harness. Comparisons are byte-exact after UTF-8
  decoding, so a Windows child using text-mode stdout (which emits
  `\r\n`) will not match an `\n` expectation unless the workload itself
  writes bytes; the runner's own fixtures do. Native Windows validation
  is pending, not yet run.
- CPU identification is best-effort and platform-dependent: Linux reads
  `/proc/cpuinfo`, other platforms fall back to `platform.processor()`,
  and undeterminable models are recorded as the literal `"unavailable"`.
  When `cpu` is `"unavailable"` (or the host is virtualised/shared), record
  the exact CPU manually in the external run evidence before comparing
  results across hosts — the runner cannot do it for you.
- P3.35 must provide one minimal control workload **per tool** being
  compared (e.g. separate Yom/C/Rust/Go/Python controls); a single
  Python control does not characterise another tool chain's startup.
- Cache policy and toolchain versions are operator declarations recorded
  verbatim — the runner cannot clear caches or verify versions without
  executing extra commands.
- Workloads themselves (Yom/C/Rust/Go/Python equivalents) are P3.35;
  this task delivers only the harness, its tests and this guide.
