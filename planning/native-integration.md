# Native integration workstream

**Design stage · Lead owns interfaces and dependency reconciliation.**
[ADR-033](../docs/ADR-033.md) sets the direction. NI labels below identify
design milestones, not additional completed or authorized ledger tasks.
Alpha 5 continues with P4.03. P5.01 requires P4.20 and the approved P4 gate.

## Delivery order

| Milestone | Existing work to coordinate | Deliverable and acceptance |
|---|---|---|
| NI-01 · Common boundary | P5.01–06 | Specify a target ABI, declaration format and checked wrapper. One application produces identical results with C and Rust providers. |
| NI-02 · Adapter SDKs and generation | NI-01, P5.03–06 | Generate matching C and Rust declarations and Yom conversions from one description. Repeated generation is byte-identical. Reject unsupported layouts and ambiguous ownership. |
| NI-03 · Resource integration | NI-02, P5.08, P5.21 | Open, create, insert, query and close a native SQLite database. Verify error cleanup without a helper process. |
| NI-04 · Distribution | NI-02, P5.17–20, P8.17–18 | Resolve a local native package, verify its artifact and rebuild offline from locked inputs. Demonstrate a clean consumer install on both hosts. |
| NI-05 · Callbacks and tasks | P5.07, P6.01–17, P6.25–26 | Establish callback context lifetime and thread affinity first. Then test shutdown during a pending completion, with no callback after release. |

These are integration checkpoints, not a new dependency chain. P5.07 still
precedes P5.08. Before dispatch, independently review the combined design,
map each deliverable to a refined or new JSON work order, and obtain approval
for changed dependencies. Track SDK and generator effort separately from
acceptance of the existing C fixtures.

## First work order to refine: NI-01

**Inputs:** the `bytecount` application in ADR-033, a local package, a C
header and provider, and a Rust static library exposing the same symbol.
Proposed fixture paths: `tests/native/bytecount/{app,package,c,rust}/`.
Design scope is this plan and ADR-033; select compiler files only after
review of the wrapper and linker interfaces.

Proposed C fixture signature:

```c
int32_t yom_bytecount_v1_count(const uint8_t *data, uint64_t len, uint64_t *out);
```

`out` must point to writable, aligned, non-overlapping storage. For a nonzero
length, `data` must cover that many readable bytes. Null input is permitted
only at length zero. Neither pointer escapes. Return 0 and write the byte
count on success; return 1 for a null output or null nonempty input, writing
nothing. Reject lengths outside the Yom result range before conversion.

| Case | Required observation |
|---|---|
| Empty, ASCII `abc`, UTF-8 `café` | Both providers return 0, 3 and 5 respectively as counts. |
| Native harness: bytes `61 00 62` | Count 3; no implicit C-string truncation. |
| Native harness: null data/zero length, null data/nonzero length, null output | First succeeds with count 0. Others return status 1; a supplied output sentinel remains unchanged. |
| Inject provider failure or out-of-range count | Checked wrapper reports failure without reading unwritten output or narrowing an invalid count. |
| Wrong ABI major, target or missing symbol | Build fails with package and incompatible input identified. |
| Raw call outside unsafe; borrowed pointer retained by declared interface | Reject the raw call and refuse safe-wrapper generation respectively. |
| Consumer switches provider | Identical application source and imports. No provider-specific compiler branch. |

**Validation for implementation:** `rbuild --profile check` plus the focused
fixture command to be pinned in the work order before dispatch. Run native
Windows x64 MSVC and Linux x86-64 fixtures in approved Actions; compare
output, status and cleanup evidence. Record SHA, job IDs, run URLs, rbuild
job and independent verdict. Test the interpreter path or its explicit
unsupported diagnostic separately.

## Application priorities after the first integrations

- **Remote builds:** evaluate system OpenSSH via `std.process` first. Keep
  keys with the agent, verify host identity and distinguish transport errors
  from remote exit status. Start with the [process API](../docs/stdlib/process.md).
- **Secure services:** use operating-system randomness and established
  cryptographic and TLS providers. Keep key material out of diagnostics.
  Network API scheduling remains subject to the Phase 6 concurrency design.
- **Desktop:** evaluate an optional WebView package once event-loop ownership,
  thread affinity, restricted IPC and platform packaging have acceptance cases.
