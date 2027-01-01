# Parallel delivery board

**Schedule by shared decisions, not by F-number.** This board controls timing.
The [orders](README.md) specify scope and acceptance; [execution](execution.md)
controls approval, evidence and handoff. Rows are **independent queues**, not
successive sprints. Start a slice as soon as its own inputs and project approvals
exist. Never wait for an unrelated queue or dispatch an entire wave to one writer.

## First dispatch after approval

| Parallel lane | First bounded assignment | Output handed to others | Forbidden overlap |
|---|---|---|---|
| A · Evidence | F01.1–2 runner and baseline inventory | Versioned case format, immutable audit outcomes | Own runner only; others supply case directories |
| B · Measurement | F01.3–4 paired job design + F11.1 memory counter definitions | Timing protocol, counter units and benchmark inputs | Lead integrates workflow edits; no runtime edits until counter review |
| C · Language | F02.1 + F03.1 + F05 clause identity design | One declaration key, place/loan model, contract provenance | One joint design, separate source and malformed MIR fixtures |
| D · Authoring | F08.1 keyword inventory + F10.1 metadata/error examples | Same input documents and expected compiler, SDK and editor outcomes | No compiler edits in this initial slice |
| E · Portability | F12.1 CRT inventory + F12.3 symbol inventory | Archive compatibility matrix, failing combinations and corrected recipes | One owner for MSVC script changes; no new provider |
| F · Qualification | F12.4 full instrumentation recipe and failure injection | Per-object instrumentation manifest and cleanup oracle | Separate diagnostic build, not changes to normal archive recipes |

The initial lanes can begin from the pinned audit commit after their individual
interface reviews. A records the **old** behavior before D/E corrections are
integrated. D and E may prepare fixes simultaneously on isolated branches.
Land the baseline and corrections in separate commits. B and F may proceed
without A's runner; import their results through the agreed protocol later.

## Subsequent dispatch by shared capability

`Contract` below means a reviewed, versioned interface plus at least one valid
and one invalid fixture. It permits independent development against fixtures,
not acceptance against mocks. An arrow denotes a real prerequisite.

| Bundle | Start trigger | Work that can run concurrently | Must integrate together |
|---|---|---|---|
| **G1 Identity and safe use** | F01 baseline + C contract | F02 parser/resolver and public graph; F03 layout/flow and malformed MIR; F05 defining-clause fixtures; F10 query facts | F02/F03 paired approval on one candidate. Include contract relocation and checker query regression before enabling public aggregates. |
| **G2 Value operations** | G1 contract + F01 | F04 integer oracle and conversions; F05 pure observations; F06 binary file runtime and codec vectors; F07 Alpha 5 interface fixtures | After G1 closes, land F04 and F05 independently. F06 catalog and public I/O join both. Floats can proceed beside binary I/O; F08 scalar closure needs them. |
| **G3 Generic reuse** | G1 identity + approved Alpha 5 owner slices | F07 list/iterator ownership, generic helpers, coherence and contracts; F01 specialization cases | F07 closes on integrated Alpha 5 after F05. Does not block G4 scalar design. |
| **G4 Native call contract** | G1 identities + F04 matrix + F05 effect rules frozen | F08 descriptor reader; SDK generator; independent C/Rust ABI oracles; F03 grant and mode extension; F10 query projection | Same version and golden fixtures across readers, writer, verifier and backend. Enable only after F03–05 and both native oracles pass. |
| **G5 Outcomes and output lifetime** | G4 contract | F09 domain/error mappings and slot validator; F11 writer and allocation experiments; F10 structured editor cases; F12 fault injection | Close F09 with F06 and F08. Then F10 and F11 can close independently. Do not bind an unverified writer to production calls. |
| **G6 Composition** | E/F inventories | F12 dependency records and conflict cases; clean consumer jobs; instrumentation; Alpha 5 merge simulations; F01 paired measurements | Final F12 on one candidate containing F01–11. Preserve independent reports for each failure. |
| **G7 Lifetimes** | G6 + applicable project gates | F15-A scoped callback implementation with P5.07; F13 pure ownership state tables and NI-03 cases; F14 protocol traces | P5.07 and F15-A → F13 with P5.08 → F14. Earlier design traces cannot enable later-phase code. |
| **G8 Runtime** | F13 + P6 thread prerequisites | F14 streaming implementation and F15-B registration/drain work; F15-C deterministic scheduler traces once P6 permits | F14 and F15-B plus P6 prerequisites → F15-C. Qualify cancellation, completion and shutdown together. |

### Example: avoiding a false dependency

If public generics are waiting on Alpha 5, continue conversion, contracts,
binary I/O, scalar ABI, records, editor and memory work. Hold only generic
acceptance and the final integrated gate. If Windows archive qualification
fails, keep Linux diagnostics and unrelated source work running, but do not
close the affected gate. If F04 integer rules change, invalidate codec,
adapter and boundary expectations using that rule, not the CRT investigation.

## Shared-file arbitration and integration

| Shared surface | Single integration owner | Parallel contributions |
|---|---|---|
| Type keys, `check.rs`, `modules.rs`, `pipeline.rs` | Language integrator | Resolver fixtures, conversion tables, editor projection and native plans in separate modules; integrator wires call sites |
| `verify.rs`, MIR instruction set and ownership transfer | Verification integrator | Independent malformed MIR, layout routines, flow tables and emission tests |
| `runtime.c`, runtime ABI and emitter declarations | Runtime integrator | Isolated binary I/O, writer, counter and callback fixtures; one reviewed symbol/ownership table |
| SDK schema, `generate.py`, provider scripts | SDK integrator | Golden vectors, C and Rust oracle code, separate instrumentation recipes |
| Shared workflows, ledger, ADRs and integrated branch | Lead | Job specifications, case directories and evidence from each owner |

Before concurrent edits compare **actual paths** in slice records. If they
intersect, extract a narrow module or queue the second wiring commit. Do not
assign competing versions of a shared file. One isolated worktree and builder
namespace per active writer. If capacity is limited, prioritize A/C and the
earliest blocked interface, keep independent design and fixtures moving, and
queue remote jobs; never substitute local testing.

For each join the Lead records incoming SHAs and contract versions, constructs
one candidate, runs affected suites plus all accepted cases and both hosts,
and gives the complete diff to independent review. A green branch alone never
closes the join. Record paired F02/F03 verdicts before either unlocks downstream
production work. A scoped F15-A acceptance unlocks only its approved successor,
not F15-B/C. Roll back incompatible producer and consumer changes together.
