# Native integration workstream

**Owner approved parallel Phase 4 delivery on 2026-12-30.**
[ADR-033](../docs/ADR-033.md) sets the direction. P3 approval unlocks
this isolated track. The [roadmap](roadmap.json) indexes separate suborders;
these are not additional phase-exit tasks or completion credits.

## Phase 4 dispatch and isolation

| Suborder | Start after | Independent acceptance |
|---|---|---|
| [NI-01](native/NI-01.json) | P3 gate; interface review before code | Same native harness against C and Rust |
| [NI-02](native/NI-02.json) | NI-01 | Adapter SDKs and deterministic generation |
| [NI-03](native/NI-03.json) | NI-02 | Native SQLite ownership fixture |
| [NI-04](native/NI-04.json) | NI-02 | Offline package consumer fixture; parallel with NI-03 |

- Base `1d2cac2`, integration branch `ni/phase4`, sibling worktree
  `Yom-native-phase4`. One worktree per writer. Only the Lead integrates
  shared plans, records reviews and changes statuses. Freeze reviewed
  interfaces before dependent work; a change goes back for joint review.
- Use standalone manifests with their own workspace and lockfile under
  `native-lab/`. Do not touch compiler crates, runtime, root Cargo files,
  shared CI, shared tests, editor, Alpha 5 examples or P4 language orders. Route
  necessary shared edits to a separate Lead-owned integration proposal.
- Lead owns the branch-only `ni-bytecount.yml` Actions workflow and
  `native-lab/.rbuild.json`. For NI-01 run rbuild **inside `native-lab/`**,
  never the repository root. Subsequent writers must replace that config
  in their isolated worktree with their assigned namespace before use.
- Before remote sync, inspect `rbuild --print-config` and `rbuild --dry-run`
  with a worktree-local configuration. Require a distinct `YomNI01` project
  (substitute the order number per writer), remote source, container, Cargo
  home and target volume. Never use the default Yom profile for this track.
  If isolation or capacity is unavailable, pause NI; language work goes first.
- Refine each order and independently review its interface before dispatch.
  Apply normal status transitions and record both-host evidence and verdicts
  in the suborder. Only a completed predecessor unlocks the next order.
  A native harness cannot establish Yom safety or interpreter parity.

## Production handoffs (existing gates)

| Milestone | Existing work to coordinate | Deliverable and acceptance |
|---|---|---|
| NI-01 · Common boundary | P5.01–06 | Specify a target ABI, declaration format and checked wrapper. One application produces identical results with C and Rust providers. |
| NI-02 · Adapter SDKs and generation | NI-01, P5.03–06 | Generate matching C and Rust declarations and Yom conversions from one description. Repeated generation is byte-identical. Reject unsupported layouts and ambiguous ownership. |
| NI-03 · Resource integration | NI-02, P5.08, P5.21 | Open, create, insert, query and close a native SQLite database. Verify error cleanup without a helper process. |
| NI-04 · Distribution | NI-02, P5.17–20, P8.17–18 | Resolve a local native package, verify its artifact and rebuild offline from locked inputs. Demonstrate a clean consumer install on both hosts. |
| NI-05 · Callbacks and tasks | P5.07, P6.01–17, P6.25–26 | Establish callback context lifetime and thread affinity first. Then test shutdown during a pending completion, with no callback after release. |

P5.01 still requires P4.20 and P4 approval. P5.07 still precedes P5.08.
NI-05 is reserved for later work. Before a shared merge, the Lead reconciles
the existing orders and reruns integrated checks on the current language base.

## First work order to refine: NI-01

**Inputs:** a C harness and provider and a Rust static library exposing
the same symbol in `native-lab/bytecount/`. Reserve the `bytecount` Yom
application in ADR-033 and checked-wrapper cases below for P5 integration.

Fixture profile: target C ABI on x86_64-pc-windows-msvc and
x86_64-unknown-linux-gnu. Rust `extern "C"` static library, panic=abort;
no unwind across the boundary. No dependencies or Cargo workspace required.

```c
int32_t yom_bytecount_v1_count(const uint8_t *data, uint64_t len, uint64_t *out);
```

`out` must point to writable, aligned, non-overlapping storage. For a nonzero
length, `data` must cover that many readable bytes. Null input is permitted
only at length zero. Neither pointer escapes. Return 0 and write the byte
count on success; return 1 for a null output or null nonempty input, writing
nothing. Neither provider needs to read input or construct a slice. The
later checked Yom wrapper rejects lengths outside its result range before
conversion. Control for link failures by linking the same v1 harness against
each correct provider first, then require the unresolved versioned symbol
in diagnostics when deliberately mismatched.

| Case | Required observation |
|---|---|
| Empty, ASCII `abc`, UTF-8 `café` | Both providers return 0, 3 and 5 respectively as counts. |
| Native harness: bytes `61 00 62` | Count 3; no implicit C-string truncation. |
| Native harness: null data/zero length, null data/nonzero length, null output | First succeeds with count 0. Others return status 1; a supplied output sentinel remains unchanged. |
| Inject provider failure or out-of-range count | Checked wrapper reports failure without reading unwritten output or narrowing an invalid count. |
| Wrong ABI major, target or missing symbol | Build fails with package and incompatible input identified. |
| Raw call outside unsafe; borrowed pointer retained by declared interface | Reject the raw call and refuse safe-wrapper generation respectively. |
| Consumer switches provider | Identical application source and imports. No provider-specific compiler branch. |

**Validation for implementation:** isolated suborder commands first;
`rbuild --profile check` at the Lead-owned production join. Run native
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
