# Native integration workstream

**Owner approved parallel Phase 4 delivery on 2026-12-30.**
[ADR-033](../docs/ADR-033.md) sets the direction. P3 approval unlocks
this isolated track. The [roadmap](roadmap.json) indexes separate suborders;
these are not additional phase-exit tasks or completion credits.

## Phase 4 dispatch and isolation

Owner priority 2026-12-31: pause new integrations and address foundation
limitations first. See the [Lead readiness audit](native/lead-audit-2026-12-31.md)
for measured gaps, proposed sequencing and qualification criteria.
Use the [foundation programme](native/foundation/README.md) and its
[parallel delivery board](native/foundation/dispatch.md) for proposed work
after YNI-07A. The board supersedes the audit's suggested numeric scheduling.

**Owner-approved priority: Yom Native Interface.** Resume native compiler
work before further packaging or caching. Lead-owned `ni/yni` forks the
accepted PM-01 integration at `b50e5cd`. Its isolated compiler changes
require the same review and both-host checks as YC-01. No Alpha 5 merge.

| YNI sequence | Outcome |
|---|---|
| [YNI-01](native/YNI-01.json) | Concrete signatures, target ABI, ownership and verifier through codegen ([ADR-036](../docs/ADR-036.md)) |
| [YNI-02](native/YNI-02.json) | Derive C and Rust adapters from the same signature. Check actual header/crate bindings; require explicit annotations where ownership cannot be inferred. |
| [YNI-03](native/YNI-03.json) | Bounded caller-owned outputs and validated text ([ADR-038](../docs/ADR-038.md)). Follow with real zlib and HTTP packages. |
| [YNI-04](native/YNI-04.json) | Generated Rust adapter for bounded HTTP response text and bytes with `ureq`. |
| [YNI-05](native/YNI-05.json) | Generated C adapter for bounded zlib streams with pinned upstream sources. |
| [YNI-06](native/YNI-06.json) | AI-assisted native package authoring skill and executable C/Rust consumer examples. |
| [PNG-01](native/PNG-01.json) | Independent author trial accepted on `ni/png-libpng`: libpng with prefixed zlib, archive coexistence and [skill evaluation](../native-lab/png/SKILL-REPORT.md). |
| [YNI-07A](native/YNI-07A.json) | Concrete source-package Result signatures and archive-only PNG wrapper. |
| YNI-07B | After 07A, review nominal struct identity, visibility and contracts for structured wrapper results. |
| Resource handoff | Coordinate SQLite owner/close semantics and failure paths with P5 gates. |
| Language join | Reconcile each step against ADR-032 canonical identities, generic specialization, trait calls and contracts. Never transport a Rust trait object or Yom generic layout directly. |

YNI-01 independently accepted through `70d2858`, YNI-02 through `3e6f6d2`.
[STR-01](native/STR-01.json) counted UTF-8 accepted through `fb2a3c3`
after both hosts and the full workspace passed.
YNI-03 independently accepted through `6d688dd`. YNI-04 plain HTTP bodies
accepted at `d393822` on both hosts. YNI-05 zlib 1.4 round trips accepted at
`1421070` on both hosts. The [YNI-06 authoring skill](../.agents/skills/yom-yni/SKILL.md)
uses both references and passed independent review and both hosts at `8257b98`.

## AI-assisted package authoring

Owner approved this direction on 2026-12-30. Prefer an idiomatic Yom API
over a maintained C library or Rust crate. Use a thin binding when sufficient;
justify full ports individually. Keep library-specific mappings in packages.

After adapter generation and owned outputs, use the first reference packages
to develop a reusable authoring skill. Include upstream API and license review,
version provenance, Yom API and contract examples, ownership and error maps,
templates, and reproducible Windows/Linux qualification instructions. Start
with HTTP and compression; SQLite resource handling still depends on P5.

An AI author can draft the API, mapping, tests, examples and documentation.
Generate ABI glue deterministically from reviewed declarations. Require
independent review of foreign invariants and both-host evidence, including
failure paths and source-free archive consumption. Preserve upstream notices.
Package preparation stays explicit; publication needs owner approval.
No additional package-manager or caching work is dispatched by this decision.

| Suborder | Start after | Independent acceptance |
|---|---|---|
| [NI-01](native/NI-01.json) | P3 gate; interface review before code | Same native harness against C and Rust |
| [NI-02](native/NI-02.json) | NI-01 | Adapter SDKs and deterministic generation |
| [NI-03](native/NI-03.json) | NI-02 | Native SQLite ownership fixture |
| [NI-04](native/NI-04.json) | NI-02 | Offline package consumer fixture; parallel with NI-03 |
| [YC-01](native/YC-01.json) | ADR-034 design review; NI-02 | First unchanged ordinary Yom program importing `bytecount` |
| [PM-01](native/PM-01.json) | YC-01 | Independent `ureq` 3.6.1 request package and validated `system_libraries` metadata (ADR-035) |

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

Neither provider may dereference `data`, construct a slice, read `*out` or
retain either pointer. A non-null `out` must be aligned to 8 bytes, writable
for one `uint64_t` and disjoint from `[data, data + len)`. A non-null input
at positive length must cover `len` readable bytes. Violations are caller
errors outside the ABI, never status 1 tests. Document these invariants at
the Rust unsafe write. Null handling is status-only; it never panics.

| Output | Input | Length | `int32_t` status | Write |
|---|---|---|---|---|
| null | any | any | 1 | none |
| valid | null | positive | 1 | none, preserve sentinel |
| valid | null | zero | 0 | 0 |
| valid | non-null | any valid | 0 | `len`, including zero |

The later checked Yom wrapper rejects lengths outside its result range before
conversion. Control for link failures by linking the same v1 harness against
each correct provider first, then require the unresolved versioned symbol
in diagnostics when deliberately mismatched.

Lead decisions for the standalone exercise (2026-12-30):

- Host-only, plain target C convention, exact v1 symbol with no alias.
  Compile one C harness object for both links. Pass `-C panic=abort` to
  `rustc` for every Rust build; a panic is terminal, not a status code.
- Check null output first, then null data with nonzero length. All non-null
  storage satisfies the alignment, lifetime and access rules above. Borrow
  only for the call; no allocation, callbacks or retention. Limit positive
  fixtures to lengths representable as signed 64-bit counts. Range checks
  on returned counts belong to NI-02, not a third provider status.
- Use explicit byte arrays and a sentinel for unwritten outputs. JSON
  schema 1 records host, provider, named cases (status, count or absent
  output, sentinel preservation where applicable) and link results. Harness
  exit zero means successful checks, including expected error statuses.
  Compare both providers with an independent oracle. For the negative link
  reuse the successful v1 consumer object and flags against **both** C and
  Rust providers rebuilt to export only `yom_bytecount_v2_count` instead.
  Require failure, no executable, and `yom_bytecount_v1_count` on the
  unresolved-symbol line (`LNK2019` on MSVC, `undefined reference` on GNU).
  Log every direct `rustc` invocation (no Cargo profiles), enforce abort
  with a compile-time `cfg(panic)` guard and use each positive link as
  evidence of the exact unmangled v1 export. Use a sentinel control even
  for the null-output test; the caller does not pass that slot.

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
