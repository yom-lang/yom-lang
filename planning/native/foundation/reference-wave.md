# Parallel executable references: F04-02A, F06-02A, F09-02A

Base `e84a943efb87e8d3a4d10f89cce4055c4c9ce2f8` (INT-02, Alpha Stage 6
`cb6af3e`). P3 approved. Read `execution.md`, `dispatch.md`, `value-wave.md`,
each parent Fnn.md, ADR-002/012/034–039 and CONTRACTS. These are new
suborders of existing 04a, 06b/c and 09a–c, not changes to completed work.
Use `conversions.md` and `outcome-schema.md` from the base, not the ledger
checkout. One builder per `../Yom-ref-Fnn` on `ni/ref-Fnn`, only its named
files. No shared imports, no other branch changes. No dependence on pending
F03-05A or each other. Revert by removing that slice's additions.

Executable test references only, not production, ABI, public semantics,
SDK, runtime or G1 approval. No compiler diagnostics, artifacts, real owner
counters or backend claims. No actual C/Rust wire layout or new provider
until G4; F09 production also requires F06/F08. F04 adoption needs G1
and owner ADR decisions D1–D12. F06 public join needs F04/F05. Revisit
vectors if decisions change. STR-02 requires a separate owner decision.

Each entry runs with Python 3.11 stdlib, no network, external dependencies,
clock assertions, generated source or files outside temporary directories.
Use separate input and expected data (separate constants acceptable);
never derive expected results with the code being tested. Compare exact
inventory and values, fail nonzero also under `-O`, no `assert` for gates.
Emit one deterministic sorted-key JSON report on stdout (LF, version 1,
host/platform, applicability, individual stable case IDs, outcomes and
mutation-control results); no timestamps or temp paths. Reject duplicate,
missing or extra IDs and explicit wrong answers. Name missing/failed case
on stderr. Use lowercase hex for bytes. Keep each implementation small.

Lead alone validates after YomYNI01 is free. Review individual diffs;
join disjoint additions on an isolated candidate from the pinned base.
Clean checkout-index with dedicated config, `rbuild --print-config` and
`rbuild --dry-run`, then `rbuild`, each exact task command and
`rbuild python3 -O native-lab/foundation/cases/F06/check.py`,
`rbuild cargo build --locked -p yom-cli`, `rbuild python3 native-lab/sdk/yni/check.py`,
`rbuild --profile check` (use `--no-sync` after first sync).
Require `windows-native.yml` Linux/Windows/comparison on joined SHA;
it does not run Python references on Windows. Record individual results,
combined evidence and independent verdicts. No shared-lane advancement
without reconciling and qualifying any changed base.

Integration record: `e84a943` fast-forwarded to independently accepted
`33ceeb9` (MIR only) before joining `06a9ba0`, `b608bc1`, `856ecb3`
unchanged at `3bcaafd`. Run focused references first. For consolidated
qualification, join the disjoint STR-02 checker, tests and docs after its
separate red checkpoint. Rerun every task command on the exact combined SHA
including the references; one workspace and dual-host run, fresh independent
individual and combined verdicts. No dependency on unaccepted functionality.

Candidate `f055a1aded41574859a685b0eddc72e29c4ee63e` joins the three
reference commits and STR-02 `3354fa9` (test-only correction to `9f3803c`).
Clean checkout-index on YomYNI01, only dedicated config substituted.
[Dual-host run](https://github.com/yom-lang/yom-lang/actions/runs/53088536711)
passed on `f055a1aded41574859a685b0eddc72e29c4ee63e`: Windows
164394480428, Linux 164394480698, comparison 164399934808. Main-only
164394482298 skipped by design. Independent ACCEPT for all four orders
and combined diff from `33ceeb9`, no blockers. Shared lane fast-forwarded
to the exact candidate. Optional generic negative test, contextual span
comment, richer F06 report and F09 release-order validator deferred.

## Remote evidence

All 14 jobs passed on clean `f055a1aded41574859a685b0eddc72e29c4ee63e`
in YomYNI01. Commands below follow `rbuild` (add `--no-sync` after the
first). Counts overlap. Python references ran on Linux only.

| Arguments | Job | Result |
|---|---|---|
| default | 20270101T042837Z-ef3212f635c4 | workspace check |
| `--profile fmt` | 20270101T042932Z-17a5668f2da6 | formatting |
| `cargo test --locked -p yom-types --test checking string_ordering_concrete -- --exact` | 20270101T042939Z-cda83d851707 | 1, formerly four E2007 |
| `cargo test --locked -p yom-types` | 20270101T042946Z-75c816311e74 | 268 incl. corrected negative spans |
| `cargo test --locked -p yom-driver --test protocols` | 20270101T043009Z-7a6c6c851f71 | 23 incl. direct and counted parity |
| `cargo test --locked --release -p yom-driver --test protocols` | 20270101T043019Z-bd4aa94b4b2b | 23 incl. both parity tests |
| `cargo test --locked -p yom-mir -p yom-codegen` | 20270101T043133Z-0a71d9e29790 | 543 |
| `python3 -O native-lab/foundation/cases/F04/check.py` | 20270101T043206Z-bb9c9df1eda6 | 3103 cases, 6 controls |
| `python3 -O native-lab/foundation/cases/F06/bulk_io.py` | 20270101T043211Z-0a65ea6fa662 | 25 cases, 7 controls |
| `python3 -B -O native-lab/foundation/cases/F09/check.py` | 20270101T043216Z-7a9baf80338f | 21 cases, 9 controls |
| `python3 -O native-lab/foundation/cases/F06/check.py` | 20270101T043220Z-224bcd126415 | 80 cases, 4 controls |
| `cargo build --locked -p yom-cli` | 20270101T043225Z-681f304f6f91 | CLI |
| `python3 native-lab/sdk/yni/check.py` | 20270101T043231Z-4cdb7389061b | SDK |
| `--profile check` | 20270101T043300Z-18fefe863c58 | fmt, Clippy, build, 2193 workspace tests |
