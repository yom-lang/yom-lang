# Binding execution rules for F01–F15

Read [programme](README.md), [current work](../../CURRENT.md),
[governance](../../../docs/AGENTS.md), [native isolation](../../native-integration.md),
[Core](../../../docs/CORE.md), [contracts](../../../docs/CONTRACTS.md),
ADR-002, ADR-021, ADR-032–039 and the order's owning phase files. Resolve any
conflict with the Lead before writing code. These proposals specify the desired
behavior; they do not amend accepted language or ABI rules by themselves.

## Dispatch one slice, not an entire subsystem

Each numbered step in an order is a reviewable slice. Before dispatch the Lead:

1. Pins base and Alpha 5 SHAs, required approved ADRs and ledger predecessors.
   Check if an owning phase has already delivered the behavior. Reuse it.
2. Records a pending native JSON suborder `planning/native/Fnn-ss.json` with
   owner, slice, exact allowed paths within the order's envelope, input/output
   signatures, fixture paths, commands, acceptance IDs, exclusions, dependencies
   and rollback. `crates/` prefixes crate names in envelopes. Include matched
   crate tests only. Shared CI, manifest/dependency and runtime ABI edits need
   explicit Lead ownership. Other files are out of scope.
3. Freezes the interface **before implementation**: syntax, visibility, complete
   type/operation tables, error precedence, diagnostic codes and spans, target
   layouts, budgets and compatibility vectors. Commit the smallest failing
   example and an independently derived expected result. Review the interface
   independently. Missing decisions block dispatch; do not let each builder pick
   a spelling, default, layout, error code or timeout. Examples in orders are
   semantic vectors, not declarations that a proposed syntax already parses.
4. Uses `pending → ready → in_progress → testing → review → completed`.
   Only independently accepted slices unlock dependents. A reviewed interface
   is a separate design slice: it can unlock a parallel fixture or implementation
   branch but cannot substitute for an accepted executable dependency at a join.
   Failed, blocked and
   changes-requested work stays closed. Lead owns integration and ledger changes.
   A changed interface invalidates its dependent evidence until rerun.

### Handoff record (copy into every slice)

```text
ID / parent / base / target branch / prerequisites and approval references:
Rule being restored / smallest failing program / expected before and after:
Inputs / exact output types and bytes / modes / effects / destruction owner:
Approved decisions / file allowlist / forbidden changes / dependent callers:
Case ID → fixture → command → expected exit, output, diagnostic, counters:
Observed result → evidence URL, job, SHA, platform, toolchain and logs:
Compatibility delta / performance comparison / remaining unsupported cases:
Rollback commit or switch point / reviewer / verdict / Lead gate:
```

## Conformance convention

F01 creates `native-lab/foundation/check.py` and `cases/Fnn/` beneath that
directory. This is a **planned test runner**, not an existing tool. Each order
owns only its case directory plus its listed envelope. Case IDs below are
mandatory minimums; expand each parameter combination to an individually
reported case. Store source, metadata and exact expected results separately.
Use canonical UTF-8 JSON with sorted object keys, LF, explicit byte hex, ordered
events and stable relative paths. Normalize temporary roots and host separators
only. Never generate expected results using the implementation under test.

Each case records `id`, `host`, `backend`, `input`, `expected_exit`, `stdout_hex`,
`diagnostics` (code, relative file, start/end, related spans), `events`,
`live_delta`, `artifacts` and `limits`; record explicit non-applicability with a
reason. Require success exit 0, expected source rejection exit 1 where CLI
specifies it, and exact existing trap/internal-error behavior from the approved
fixture. No output artifact on rejected builds in an empty destination. A test
expecting rejection fails on panic, timeout or unrelated earlier diagnostic.
Report every exercised case; zero selected, unexpected skips, stale fixture
versions or missing counters fail the gate. Preserve historical expectations
by baseline SHA; promote a rejection only with the approved new positive and
nearby negative. Don't overwrite snapshots to silence failures.

## Remote validation recipes

Use a separate approved rbuild namespace per writer, worktree and integrated
candidate as in [native isolation](../../native-integration.md). Never run
builds, formatters, probes or tests locally. Check `rbuild --print-config` and
`rbuild --dry-run` for distinct project, source, container and volumes first.
If unavailable follow root AGENTS diagnostics and stop. All examples below are
remote; substitute the order ID and crate names in the order. F01 bootstraps
the runner before invoking it.

```powershell
rbuild cargo build --locked -p yom-cli
rbuild cargo test --locked -p <crate>
rbuild python3 native-lab/foundation/check.py --order Fnn
rbuild --profile check
```

Run the crate command for every changed crate and the order's named suites.
Run all accepted cases (`--all`) and full workspace gate on each integrated
order. Pure Yom cases compare interpreter and native results where supported.
Foreign cases use real native builds/tests; interpreter must reject before
effects. ABI cases use separately compiled C and Rust oracles, generated
adapters and a clean archive-only Yom consumer. Provider preparation runs only
in the explicit qualification step. Keep compiler tools needed to link, remove
provider sources, block network and place failing invocation recorders for
Cargo and provider builders on the consumer path.

Lead runs GitHub-hosted Windows x64 MSVC and Linux x86-64 GNU on the same
candidate SHA, with the applicable `ni-compiler.yml`, `yni-verifier.yml` and
new approved jobs. Attach URL, job IDs, exact SHAs, raw reports and rbuild IDs.
Do not equate existing selected-crate CI with a workspace pass. Before shared
merge, simulate current Alpha 5 merge, then run a separate temporary integrated
candidate through the full gates. A clean merge alone is not evidence.

## Review and rollback

Reviewer maps every ID to code, caller and evidence; adds an unfamiliar
counterexample, checks both sides of each boundary, all exits, compatibility
and Core readability. Require no silent fallback, leaked owners, repeated
effects or removed unproven contracts. Tests do not prove a contract or the
trustworthiness of native code. Give one consolidated verdict. On failure,
stop dependents, keep the reproducer and last accepted compiler, revert the
smallest integrated change with its dependent readers/writers together, rerun
the prior corpus and reopen the failed gate. Never reinterpret a published
format under its old version. No release or publication in these orders.
