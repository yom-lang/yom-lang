# Parallel value and transport preparation

Owner requested F04/F06/F08/F09 together. Base efc386c1bbb905839068befabf4f603af9340687
(INT-01, Alpha Stage 5 replay a53f01d5fd72bae81eef6a1b83f0a53ea4bcf991).
P3 approved. Read execution.md, dispatch.md, corresponding Fnn.md, ADR-002,
012, 034–039 and CONTRACTS. Lead owns ledger and qualification; one writer
per isolated ../Yom-wave-Fnn checkout, branch ni/wave-Fnn. No production,
ABI, SDK generator, workflow, dependency, Alpha or shared runner edits.
Each slice can be reverted by removing its added files/tests. No slice
consumes another's unaccepted output. Report execution.md handoff per slice.

* F04-01: carry only fafafb9's conversions.md onto base. Fix all findings:
  distinguish declaration-wide E2023 from a legal negative control,
  unbound convert is E2002 not E2024, and ADR-012 unit enum size/alignment
  4/4. Recheck evidence at base, retain original references and 41/59 matrix.
  Desk review alongside F12-03 (carry only archive-symbols.md from 25dd3ed).
* F06-01: independent reference corpus, **not** a Yom API or F01 runner
  input. Encode deterministic UTF-8 sorted-key LF JSON, version 1, cases
  keyed by unique stable IDs, separate inputs and expected results. Hex
  lowercase, decimal integers, no floats. Python stdlib oracle verifies
  full exact inventory and expected bytes via independent struct packing,
  unpacking and real temporary binary file round trips. Reject duplicates,
  missing/extra rows, wrong versions or values, report each ID and fail
  nonzero on discrepancies even under -O. Record host and applicability
  (no compiler diagnostics, allocation counters or runtime guarantees).
  Derive checked-in answers by arithmetic/byte ordering, not the checker.
* F08-02B: regression only against accepted F08-02A. Real existing
  descriptor validation, not a new reader or plan format. No grant widening.
* F09-01: paper schema only. Use abstract named slots, not offsets or
  target layout; explicitly list unresolved G4/ADR decisions. No validator.

F01 baseline and F02 identity contracts suffice for reference vectors,
not runtime. G1 stays open. F04 executable needs F02/F03 and approved ADR;
F06 public join needs F04/F05; G4 transport requires identity, conversions,
effects and independent oracles; G5 implementation waits for G4 and joins
F06/F08. Revisit dependent vectors on any contract change.

Lead validates clean combined SHA only on YomYNI01 (inspect config/dry-run,
sync once, --no-sync subsequently): rbuild, task commands, rbuild cargo
build --locked -p yom-cli, rbuild python3 native-lab/sdk/yni/check.py,
rbuild --profile check. The F01-only `check.py --all` is historical
evidence on 62c56ff, not a candidate oracle after accepted keyword changes
(F08-01A); preserve historical files and run current SDK and driver cases.
Require applicable Linux/Windows conformance and comparison on exact SHA,
individual and combined independent acceptance. No Alpha merge before
INT-02 accepted PIN, declaration agreement and fresh combined qualification.
