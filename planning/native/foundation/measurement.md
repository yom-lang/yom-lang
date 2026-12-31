# F01-03 · Paired verifier and output-memory measurement protocol

**Status:** design slice for independent desk review. No code, workflow,
timing claim or production counter is introduced by this document.
**Task:** `planning/native/F01-03.json` (lane B; dependency YNI-07A).
**Pinned references:** task base `62c56ff`; Alpha 5 `1918f5d` (merge context
only — it is not automatically the benchmark baseline, see §1).
**Specifications:** [execution.md](execution.md), [F01.md](F01.md),
[F11.md](F11.md). F01 step 4 and the F01 investigation gate govern timing;
F11 steps 1–3 govern the byte ledger.

Every number below is either (a) traced from a named input file, (b) the
synthetic desk fixture in the task JSON, replayed by hand in §5, or
(c) a proposed rule marked as such for Lead acceptance. Synthetic fixture
values are arithmetic checks of the protocol, never measured results.

## 1. Legacy trace: `verifier_scaling` → `verifier.json`

The existing pipeline is labelled **LEGACY-VERIFIER-1** everywhere it
appears. It is never pooled with the protocol in §2.

| Stage | Source | What happens | What is (not) recorded |
|---|---|---|---|
| Trigger / matrix | `.github/workflows/yni-verifier.yml` | Push to `ni/yni` touching `crates/yom-mir/**`, `benchmarks/yni_verifier.py` or the workflow. Matrix `ubuntu-24.04`, `windows-2025`; `fail-fast: false`; 30 min timeout; `persist-credentials: false` | Runner image version, job ID and attempt are Actions metadata, not in the JSON |
| Checkouts | workflow `env.BASELINE_SHA=b50e5cd6ee8525909d26294ff14cab6877a5759b`; candidate is `GITHUB_SHA` | Two sibling roots, `baseline/` and `candidate/` | `b50e5cd…` is the *benchmark* baseline; it differs from the F01-03 task base and from Alpha 5 `1918f5d` |
| Fixture splice | `benchmarks/yni_verifier.py:37-43` | The `verifier_scaling()` body is sliced out of the *candidate* `crates/yom-mir/tests/foreign_calls.rs` (from `fn verifier_scaling()` to the next `\n}`) and appended to the *baseline* file as `paired_verifier.rs`, so both SHAs compile the same legacy workload | Fixture byte hash is not recorded; splice correctness is by construction only |
| Build (outside timing) | `yni_verifier.py:14-25` | `cargo test --locked --release -p yom-mir --test paired_verifier --no-run --message-format=json` per root; the single `paired_verifier` executable is selected | Build command and target triple are not stored (partially recoverable from `rustc -vV`) |
| Inner samples | `foreign_calls.rs:211-234` | For calls ∈ {100, 1000, 10000}: replicate the canonical foreign call (Borrow/Call/EndBorrow) in one block along with 3 fixed locals; **one untimed warm-up** `drop(verify())`; then 9 samples of `Instant::now()` around `verify_module_with_grants`, each `as_nanos()`, `black_box`ed; sort 9, print `samples[4]` | The 9 raw samples and the warm-up result are discarded; only the median of 9 survives |
| Outer runs | `yni_verifier.py:44-49` | Binary run 10 times per host, `--exact verifier_scaling --ignored --nocapture`; order alternates baseline-first on even indices, candidate-first on odd | Execution order is only inferable from the loop index / JSON key order; not a stored field |
| Parse | `yni_verifier.py:28-34` | Regex `(\d+) calls: median (\d+) ns`; counts must equal `[100, 1000, 10000]` in order or the run raises | Any extra/missing line fails the whole job; no per-sample fault isolation |
| Summary | `yni_verifier.py:51-63` | Per count: `median(before)/1e6` and `median(after)/1e6` ms (4 dp); "Median paired ratio" = `statistics.median` of the 10 per-run ratios `candidate_run/baseline_run` (3 dp). For an even count of 10, Python's median averages ranks 5 and 6 — it is **not** a nearest-rank median and **not** a ratio of medians | No p95, no MAD, no threshold ("No timing pass/fail threshold") |
| Report | `yni_verifier.py:64-70`, workflow upload | `verifier.json`: `baseline`, `candidate`, `os` (`RUNNER_OS`), `arch` (`RUNNER_ARCH`), `rustc` (full `rustc -vV` string), `calls`, `paired_medians_ns` (10×2×3 inner medians, ns), `summary`. Uploaded as `verifier-<os>-<sha>` | **No** peak memory, **no** output bytes, **no** fixture hash, **no** process elapsed, **no** job/toolchain beyond `rustc -vV` |

Consequences that §2 must repair: inner samples are collapsed before
publication; the statistic is an even-count averaged median of ratios of
medians; order, peaks and outputs are missing; and nothing distinguishes a
legacy row from a proposed-protocol row. Legacy rows remain valid
historical evidence under their own label and are never recomputed into
§2 statistics.

## 2. Proposed protocol `F01-03-PAIRED21-v1` (for Lead acceptance)

### 2.1 Identity recorded with every job

A job is one independent execution of a case on one host class. Each raw
record (§2.4) carries, or joins by `job_id` to a job manifest carrying:

- `protocol`: `F01-03-PAIRED21-v1`; `case_id` (e.g. `01c`, `11a`);
- `baseline_sha`, `candidate_sha`: full 40-hex SHAs actually built
  (for §1-style jobs these are `BASELINE_SHA` and `GITHUB_SHA`);
- `fixture_sha256`: hash of the exact fixture bytes compiled on both
  sides (for a splice, of the generated `paired_verifier.rs`);
- `host`: `os`, `arch`, runner label/image (e.g. `ubuntu-24.04`,
  `windows-2025`, or the rbuild container + job ID for Linux jobs);
- `toolchain`: verbatim `rustc -vV`, `cargo --version`, target triple,
  profile (`release`), and the exact build command; for runtime cases
  also the C compiler / MSVC version used for the runtime and provider;
- `job_id`, `run_attempt`, and the evidence URL/ID (Actions run + job,
  or rbuild job ID) joining the published raw records to the run.

Records from different SHAs, hosts, toolchains, fixtures or protocol
versions are never pooled.

### 2.2 Case axes and batch

- Axes are varied **one at a time**; all other axes stay at the case
  manifest's fixed values, which are recorded in every record
  (`axes{...}`). The F01 axes are: calls 100/1000/10000; locals and
  blocks 8/64/512; exports 1/32/256; dependency depth 1/8/32 and shared
  diamonds. Loops, owned error/success, matches, contracts and
  specializations are added only when supported; an unsupported axis is
  recorded as `unsupported:<reason>`, never as zero.
- **Batch** = the number of work units in one timed sample
  (`batch_work_units`; for the verifier case, the calls axis value).
  Pairs are only ever formed within one batch size.
- Verifier-only, whole-compiler and runtime executions are separate
  cases with separate baselines; new cases establish a fresh baseline
  (F01 step 4).

### 2.3 Execution model: warm-up, 21 alternating pairs, inversion

Builds and fixture creation happen outside timing in separate build
roots; release binaries are built once per side before sampling.

1. **Warm-up (untimed, excluded):** one warm-up process execution per
   side per case, and inside a timed child one warm-up batch before the
   inner timer starts. A failed warm-up invalidates the job; it is
   recorded, not silently repeated.
2. **21 pairs** `i = 1..21` per case per job. A pair is one baseline and
   one candidate timed sample on the same host, executed adjacently.
   First-runner inversion: odd pairs run baseline→candidate, even pairs
   candidate→baseline. A global execution sequence number is recorded.
3. Each timed sample runs in a **fresh child process** that performs one
   batch. The child reports its inner elapsed (§2.4); the runner
   measures the enclosing process. This keeps peaks attributable to one
   execution instead of to a process containing many samples (the §1
   shape, which therefore has no per-sample peak).
4. **Two independent jobs** (distinct `job_id`s, same protocol, SHAs,
   host class, toolchain and axes) are required before any gate in §2.5
   can fire or pass. A single job is descriptive only.

### 2.4 Raw record (one per timed sample; immutable, published in full)

```json
{
  "protocol": "F01-03-PAIRED21-v1",
  "case_id": "01c", "job_id": "…", "pair_index": 1,
  "execution_seq": 3, "side": "baseline",
  "baseline_sha": "…", "candidate_sha": "…", "fixture_sha256": "…",
  "host": {"os": "…", "arch": "…", "image": "…"},
  "toolchain": {"rustc_vv": "…", "cargo": "…", "target": "…", "profile": "release"},
  "axes": {"calls": 100}, "batch_work_units": 100,
  "warmup": false,
  "elapsed_inner_ns": 100, "elapsed_process_ns": 123000,
  "timer_source": "std::time::Instant (in-child)",
  "process_peak_bytes": 4096,
  "process_peak_source": "getrusage.ru_maxrss_kib*1024 | windows_peak_working_set",
  "process_peak_scope": "enclosing_process",
  "output_bytes": 0, "output_artifact": "none",
  "stdout_bytes": 0, "exit_status": 0,
  "missing_reason": null
}
```

Units and sources:

- `elapsed_inner_ns`, `elapsed_process_ns`: integer nanoseconds from a
  monotonic clock (in-child `Instant` for the timed unit; runner
  monotonic for the whole child). The primary paired statistic for a
  verifier case uses `elapsed_inner_ns`; whole-process elapsed is
  reported alongside so verifier-only and whole-compiler costs stay
  split (F01 step 3). "ns" is the only elapsed unit; ms conversions in a
  human summary are derived, never stored.
- `process_peak_bytes`: peak memory of the enclosing child, in bytes.
  Linux source: `getrusage(RUSAGE_CHILDREN).ru_maxrss` (KiB) × 1024.
  Windows source: `PeakWorkingSetSize` from
  `GetProcessMemoryInfo` (labelled as working-set peak, not commit).
  It is a process total: it is **not** an attribution to Yom, adapter or
  upstream (§3), and it is not usable from §1 records at all.
- `output_bytes`: byte size of the case's designated output artifact
  (object/report file) as stored, with `output_artifact` naming its
  kind; `0` with `"none"` when the case produces no artifact (as the
  verifier case does). `stdout_bytes` is captured separately and never
  substituted for `output_bytes`.
- `null` values require `missing_reason` from
  {`unsupported_platform`, `unavailable_instrumentation`, `timeout`,
  `killed`, `build_failed`, `output_mismatch`, `timer_unsupported`}.
  No imputation and no outlier deletion: all 21 pairs are published,
  including failed ones, which then make the verdict inconclusive (§2.5).

### 2.5 Statistics, gates, inconclusive cases, growth gate

All statistics are computed **per case, per job, per axis value**, from
the 21 complete pairs only, and published with the raw records so a
reviewer can recompute them.

- Pair ratio `r_i = candidate_elapsed_inner_ns / baseline_elapsed_inner_ns`
  as an exact rational. Sorted ascending `r_(1) ≤ … ≤ r_(21)`:
  - **median** = rank 11 (`(21+1)/2`);
  - **nearest-rank p95** = rank `ceil(0.95 × 21) = 20`. No interpolation;
  - **MAD** (median absolute deviation of the raw ratios):
    `m = median(r)`, `d_i = |r_i − m|`, `MAD = median(d)` = rank 11 of
    the sorted `d_i`. MAD is in ratio points.
- Peak ratio `p_i` is defined identically from paired
  `process_peak_bytes` and summarised with the same ranks, when both
  sides are present.
- **Investigation gate (proposed, from the F01 proposal):** if, in
  **each of two independent jobs**, median time ratio > 1.10, **or**
  p95 time ratio > 1.10, **or** median peak ratio > 1.10, acceptance is
  blocked pending root cause and a Lead decision. A single-job
  exceedance is "suspect — repeat", not a pass and not yet a trigger.
  Inconsistent jobs (one above, one at/below 1.10) are inconclusive.
- **Inconclusive (never a pass)** when any of these holds:
  - fewer than 21 complete pairs, a failed warm-up, a timeout/kill,
    non-alternating order, exit-status or output mismatch within a
    pair, or any SHA/host/toolchain/fixture mismatch inside the job;
  - a baseline elapsed or peak of 0 (ratio undefined — never replaced
    by 1), or a missing value needed for the verdict being claimed
    (e.g. missing peaks make the *memory* verdict inconclusive while
    a time-only verdict may stand, labelled as such);
  - noise dominates: `MAD > 0.05`, or the recorded clock resolution is
    unavailable while the median baseline elapsed is < 100 000 ns.
    Remedy: enlarge the batch (raise `batch_work_units`, e.g. ×10 calls)
    and re-baseline under a new batch label; never pool batches;
  - only one independent job exists, or the two jobs disagree across
    the 1.10 line.
- **Growth gate (proposed):** for an ordered axis `x_1 < x_2 < …` with
  other axes fixed, let `C_k`, `B_k` be the per-size candidate and
  baseline median elapsed, and define normalised growth
  `g_k = (C_k / C_{k−1}) / (x_k / x_{k−1})` (likewise for peaks).
  Investigation is triggered when `g_k > 1.10`, or the candidate's
  `g_k` exceeds the baseline's by a factor > 1.10, in each of two
  independent jobs — unless the case manifest records a known
  superlinear semantics for that axis. Unexplained growth between
  adjacent sizes therefore blocks acceptance exactly as F01 requires;
  it is not averaged away across sizes.

Legacy separation: LEGACY-VERIFIER-1 rows (§1) keep their own label,
their even-count averaged median-of-medians statistic, and their
missing peak/output fields. They may be displayed beside PAIRED21 rows
for continuity but are never inputs to PAIRED21 medians, p95, MAD or
gates, and PAIRED21 baselines are established fresh.

## 3. Output-memory attribution (F11.1–3)

### 3.1 Owners and byte fields

Every allocation event in a case is attributed to exactly one owner:

- **Yom** — storage created by the runtime on behalf of Yom values
  (counted strings, buffers, published results, writer storage).
- **Adapter** — the generated/runtime shim between provider and Yom:
  the legacy scratch allocation, the success copy in `yom_foreign_copy`,
  and any future writer's private storage control structures.
- **Upstream** — allocations inside the provider library itself.
  Reportable only when the provider is instrumented; otherwise
  `unavailable` with reason `unavailable_instrumentation`. A process
  peak (§2.4) never substitutes for upstream attribution, and no output
  cap is claimed to bound upstream work, inputs or process memory.

Per owner, per case, record cumulative and live byte fields, each with
its source (allocation-site counter, memcpy-site counter, struct field)
or an explicit unavailable reason:

| Field | Definition |
|---|---|
| `requested_bytes` | Sum of allocator size arguments (pre-rounding) for attributed allocations |
| `initialized_bytes` | Bytes whose contents are defined in scope: for `yom_alloc` allocations the allocator zeroes the rounded size; for writer storage, bytes copied in and growth-copied. The source must be stated per site |
| `reserved_bytes` | Capacity held: sum of live allocation capacities; peak reserved is the maximum live sum (see `peak_live_bytes`) |
| `copied_bytes` | Cumulative bytes copied by attributed `memcpy`/`memmove` (chunk appends and growth copies counted separately; publication copy counted separately again if the handoff path copies) |
| `peak_live_bytes` | Maximum simultaneous live reserved bytes attributed to the owner, metadata included in the total and also broken out (below) |
| `final_live_bytes` | Live reserved bytes after the case completes and values are dropped. Post-drop live delta vs before the case must be 0 |

Metadata is never hidden inside payload: counted-string prefix (8 bytes)
and NUL terminator (1 byte), buffer container (24 bytes on x86-64:
pointer + length + capacity), and allocator rounding padding are
reported in a `metadata_bytes` subtotal with the same requested/
reserved/peak/final treatment. Payload gates (§5) apply to payload
bytes; physical peaks include metadata and are reported beside them.

**Current availability (traced).** `crates/yom-runtime/src/runtime.c`
`yom_alloc`/`yom_free` (lines 164–165, 658–709) maintain only
`yom_allocation_count`/`yom_deallocation_count`: one increment per
successful allocation regardless of size, a `memset` of the
alignment-rounded size, and `yom_live_allocations()` as a *count*
difference feeding `yom_check_leaks`. No per-owner byte ledger exists
today, so all six byte fields above are currently
`unavailable: runtime exposes only aggregate allocation counts`.
Allocation-count ratios cannot substitute for byte ratios: a 16-byte
legacy success and a 16 MiB legacy success both cost 3 counted
allocations (scratch, container, data) while differing by ~16 MiB of
requested and initialized bytes. Counts may be published as a
supplementary field only.

### 3.2 Legacy strategy (unchanged semantics, measured)

For an owned foreign output the compiler emits, before the call, a
scratch allocation of exactly the signature capacity
`size ∈ 1..=16_777_216` (`crates/yom-codegen/src/emit.rs:1532-1546`,
capacity validated in `crates/yom-mir/src/verify.rs:79-90`; the
untouched-count sentinel −1 is stored in the out slot). The provider
writes `L ≤ capacity` bytes into scratch. On status 0 only,
`yom_foreign_copy` (`runtime.c:1190-1203`) **never adopts the scratch**:
text is re-validated and copied into a fresh counted string
(requested `8 + L + 1`, reserved rounded up to 8-byte alignment);
binary is copied into a fresh `YomBuffer` (container 24 requested;
data reserve starts at 8 and doubles to the smallest capacity ≥ L,
0 for `L = 0`). The scratch is freed on every continuation path
(`emit.rs:1686-1691`). Ledger for a successful binary copy of length L
with capacity B: adapter requested/initialized scratch = B (B =
16 777 216 is a multiple of 8, so rounding adds 0); copied = L;
peak payload live during the copy = B + final-reserve(L); after the
scratch free, final live payload = final-reserve(L); after the value
is dropped, 0. Baseline measurement is reported **by capacity and by
actual size** (F11.1), keeping scratch, sentinel, copy and free
semantics exactly as above. For L = 16, B = 16 777 216: initialized
scratch 16 777 216 bytes to deliver 16 copied bytes — the waste the
writer strategy exists to remove.

### 3.3 New append-only writer strategy (specification for F11 implementation)

Fixed outputs use fixed slots. Variable outputs use a caller-budgeted
append-only writer with a non-retainable runtime sink, separate from
arbitrary Yom callbacks: the provider sends borrowed chunks, the
runtime copies them into private storage, and the provider never owns
Yom memory and never writes into it directly.

Rules (each is a ledger transition a reviewer can replay):

1. **Budget check before allocation.** For a chunk of `c` bytes with
   `used` payload bytes already copied and budget `B`: if
   `c > B − used` (overflow-safe), reject **before any append
   allocation** — no allocation, no copy for this chunk — and latch
   the writer failed. Later writes cannot restore success; a failed
   or aborted writer publishes nothing.
2. **First allocation.** The first nonempty allocation reserves
   `min(4096, B)` payload bytes for a small chunk (`used + c ≤ 4096`),
   i.e. ≤ 4096 payload bytes requested initially; a larger first chunk
   reserves exactly `used + c` (≤ B by rule 1). A zero-length chunk
   allocates nothing.
3. **Growth.** When `used + c > reserved`, allocate
   `new_reserved = min(B, max(used + c, 2 × reserved))` (geometric,
   capped by budget, direct-to-required when a single chunk jumps
   further), copy the `used` live bytes old→new (counted in copied),
   then free the old storage. During the copy both storages are live,
   so peak payload = `reserved + new_reserved`; since growth only
   happens when `reserved < used + c ≤ B`, the old storage is < B, the
   new is ≤ B, hence the single-writer payload peak ≤ 2B.
4. **Copy in.** After any growth, copy the `c` borrowed bytes
   (counted in copied), `used += c`. Logically initialized payload is
   now `used`; reserved slack is not initialized payload (allocator
   zeroing, if the site uses `yom_alloc`, is reported as its own
   source-labelled initialized figure, never merged silently).
5. **Text validation across boundaries** runs incrementally over the
   copied bytes, carrying an incomplete trailing sequence (≤ 3 bytes)
   between chunks, and must pass **before final publication**. Invalid
   bytes fail the writer (rule 1's latch), publish nothing, and free
   all temporary storage on the recoverable exit.
6. **Publication.** Private storage transfers to the Yom value only if
   allocator/layout invariants match (no copy); otherwise an explicit
   bounded copy is made and counted in `copied_bytes` (publication
   component) and in peak. On abort or latched failure at any point:
   no publication, temporaries freed, and after the consumer drops its
   handles the live delta is 0. Exactly **one provider invocation**
   occurs per call — including on limit failure; there is no automatic
   sizing replay (only an explicitly pure sizing function may be
   called separately, per F11.4).

## 4. Desk fixtures (expected values, hand-replayed)

### 4.1 Fixture 01c — 21 alternating pairs, no regression

Setup: after warm-up, 21 pairs `i = 1..21`, baseline 100 ns every pair,
candidate `89 + i` ns (i.e. 90…110 ns), both process peaks 4096 bytes.

- Ratios `r_i = (89+i)/100` = 0.90, 0.91, …, 1.10 (already sorted).
- Median: rank 11 → `r_11 = 100/100 = 1.00`. ✔
- Nearest-rank p95: rank `ceil(0.95·21) = 20` → `r_20 = 109/100 = 1.09`. ✔
- MAD: deviations `|r_i − 1|` are 0.10, 0.09, …, 0.01, 0, 0.01, …, 0.10;
  sorted: 0, .01, .01, .02, .02, .03, .03, .04, .04, **.05 (rank 11)**,
  .05, .06, .06, …, .10, .10 → MAD = 0.05. ✔ (at, not over, the §2.5
  noise boundary)
- Peak ratios: 4096/4096 = 1 every pair → median 1, p95 1, MAD 0. ✔
- Verdict shape: median 1.00 ≤ 1.10 and p95 1.09 ≤ 1.10 in this job;
  with a second agreeing independent job the case passes the gate;
  with only this job it is descriptive/incomplete per §2.5. The
  synthetic ±10% ramp is a desk pattern for rank arithmetic — it
  asserts nothing about real verifier times.

### 4.2 Fixture 01d — doubled candidate, two jobs

Same setup but candidate 200 ns every pair, run as **two independent
jobs**. Every ratio is 2: median (rank 11) = 2, p95 (rank 20) = 2,
MAD = 0 (all deviations 0); peak ratio still 1 (4096/4096).
Expected outcome: 2/2/0 replicated in both jobs trips the §2.5
investigation gate (median and p95 both > 1.10) and blocks acceptance
pending root cause and Lead decision. MAD = 0 (perfectly consistent
slowness) does **not** override the gate, and the unchanged peak does
not rescue the time verdict. A single such job would be
suspect/inconclusive pending the second job.

### 4.3 Fixture 11a — single binary writer vs budget B = 16 777 216

One chunk of length L into a fresh writer (rules §3.3; handoff
publication, publication-copy = 0; metadata = 24-byte buffer container,
reported separately and excluded from payload columns).

| L | Rejected before allocation? | First/reserved payload | Copied (chunk) | Initialized payload | Peak payload | Final live after drop |
|---:|---|---|---:|---:|---:|---:|
| 0 | no (no allocation) | 0 | 0 | 0 | 0 | 0 |
| 16 | no | 4096 | 16 | 16 | 4096 | 0 |
| 4095 | no | 4096 | 4095 | 4095 | 4096 | 0 |
| 4096 | no | 4096 | 4096 | 4096 | 4096 | 0 |
| 4097 | no (direct-to-required) | 4097 | 4097 | 4097 | 4097 | 0 |
| B = 16 777 216 | no (direct) | 16 777 216 | 16 777 216 | 16 777 216 | 16 777 216 | 0 |
| B+1 = 16 777 217 | **yes — 0 allocated** | 0 | 0 | 0 | 0 | 0 |

Legacy comparison at L = 16, capacity B: scratch requested and
allocator-initialized = 16 777 216 bytes, copied 16, peak payload
16 777 216 + 16 (final reserve), final live after scratch free 16,
0 after drop. The writer's first payload reservation (4096) and
initialized payload (16) replace a 16 MiB initialization with a
≤ 4096-byte reservation; overhead (container 24, rounding) is reported
in metadata, per 11a. Success publishes only for L ≤ B; L = B+1
publishes nothing, latches failure, and still counts exactly one
provider invocation.

### 4.4 Fixture 11b — growth peak ≤ 2B, aggregate budget, oversized append

Canonical fill of one writer to exactly B by chunks that fill each
capacity: capacities 4096, 8192, 16384, …, 8 388 608, 16 777 216
(2¹²…2²⁴). Growth copies at each step equal the live bytes copied
old→new: 4096 + 8192 + … + 8 388 608 = 2²⁴ − 4096 = 16 773 120.
Append copies total B = 16 777 216. Cumulative copied = 33 550 336
(growth component 16 773 120 + append component 16 777 216 — churn,
not live bytes). The peak occurs at the last growth:
8 388 608 (old) + 16 777 216 (new) = 25 165 824 = 1.5B ≤ 2B
= 33 554 432, with ownership handoff (old freed after copy, private
storage transferred at publication, publication-copy 0). ✔

Aggregate multi-field budget: two fields share budget B. Field 1
writes B−1 = 16 777 215 bytes in one chunk (direct reservation
16 777 215, copied and initialized 16 777 215), leaving 1 byte.
Field 2 presents a 2-byte chunk: `2 > B − (B−1) = 1`, so it is
rejected **before append allocation** (0 allocated, 0 copied for that
chunk), the writer latches, **nothing is published** (neither field),
temporaries are freed, final live delta after drop is 0, and the
provider invocation count stays 1. The same pre-allocation rejection
is the L = B+1 row of §4.3. ✔

### 4.5 Fixture 11c — split UTF-8, invalid suffix, abort, retry

Payload bytes `E2 82 AC` (U+20AC).

- Split at 1: chunks `[E2]`, `[82 AC]`; split at 2: `[E2 82]`, `[AC]`.
  The incremental validator carries the incomplete 1- or 2-byte prefix
  across the boundary without rejecting it, completes the sequence on
  the final byte, and only then permits publication. Either split:
  chunk-copied = 3, initialized payload = 3, first reservation 4096
  (writer), publication succeeds once; final string metadata reported
  separately (requested 8 + 3 + 1 = 12, reserved 16 after alignment);
  live delta 0 after drop. ✔
- Invalid suffix `[E2 82 FF]` (whether one chunk or split before FF):
  FF is not a continuation byte, validation fails before publication,
  the latch engages, no value is published, temporaries are freed,
  live delta 0 after drop, invocation count 1. Chunk-copied may be 3
  (bytes copied before the failure was detected) — cumulative counters
  are not rolled back; live bytes are. ✔
- Abort: provider aborts after partial chunks. Aborted state latches,
  nothing is published, temporaries freed, live delta 0 after drop.
- Retry: a further write after latched failure/abort returns the same
  latched failure with 0 allocated and 0 copied, `published` stays
  false, and the provider is not invoked again. ✔

In every 11a/11b/11c row: one invocation, excess rejected before
append allocation, no failed publication, zero final live delta after
drop.

## 5. Acceptance mapping

| Task criterion | Where settled | Expected desk result |
|---|---|---|
| Trace `verifier_scaling` through existing JSON; label legacy | §1 | FULL trace incl. splice, inner-median-of-9 collapse, even-count median-of-ratios, missing peaks/outputs; label LEGACY-VERIFIER-1 |
| Specify SHA, host, toolchain, axes, batch, pair, order, elapsed ns, process peak, output bytes | §2.1–2.4 | All fields named with units and sources; null only with a reason |
| Attribute requested/initialized/reserved/copied/peak/final per Yom/adapter/upstream or unavailable-with-reason; counts cannot substitute | §3.1–3.2 | Definitions, owners, current counts-only tracing, count≠bytes example |
| 01c/d fixture | §4.1–4.2 | Median 1, p95 1.09, MAD 0.05; doubled 2/2/0 in two jobs triggers investigation; peak ratio 1 |
| Inconclusive cases and growth gate defined | §2.5 | Incomplete pairs, missing fields, MAD > 0.05, single/disagreeing jobs, adjacent-size normalised growth > 1.10 replicated |
| 11a/b/c fixture; legacy B vs writer ≤ 4096; old+new ≤ 2B | §4.3–4.5, §3.2–3.3 | Full byte ledgers incl. growth (peak 25 165 824 ≤ 2B) and failure rows; overhead in metadata |
| Reject excess before append allocation; one invocation; no failed publication; zero final live delta | §3.3 rules 1, 5, 6; §4.3–4.5 | Holds in every replayed row, success and failure alike |

## 6. Open points for the Lead (do not block desk review)

1. The 1.10 replication gate, MAD > 0.05 noise boundary, 100 µs
   small-batch inconclusive floor and normalised-growth definition in
   §2.5 are *proposals* inherited from the F01 proposal (1.10×, two
   jobs) and made operational here; thresholds need explicit Lead
   acceptance before any workflow encodes them.
2. Per-owner byte counters do not exist yet (§3.1). Their runtime
   instrumentation is separate Lead-owned work (dispatch lane B owns
   definitions only); until it lands, byte fields publish as
   unavailable-with-reason and only count fields are sourcable.
3. Process-peak APIs differ by host (KiB ru_maxrss vs working-set
   peak); cross-host peak comparisons must keep the `source` label —
   ratios are only ever formed within one host/job in §2.5.
4. The growth gate needs each axis's expected scaling model recorded
   in its case manifest (linear for calls; depth/diamond models may
   legitimately differ) before §2.5's normalised growth can fire.
5. Whether caller budget B charges metadata/terminators or payload
   only (this protocol: payload only, metadata reported and included
   in physical peaks) should be frozen with the F11 writer contract.
