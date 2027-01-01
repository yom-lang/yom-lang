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
dispatched; acceptance pending.
