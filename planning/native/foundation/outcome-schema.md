# F09-01 · Logical structured-result schema proposal (09a–c)

**Status: proposal only.** Base `efc386c` on `ni/wave-F09`; Lead-recorded
binding design `dcd9c8c` accepted, P3 approved, INT-01 and F08-02A
predecessors confirmed. Sources: [F09 steps 1–3](F09.md),
[ADR-038](../../../docs/ADR-038.md), and the G4/G5 rows in
[dispatch](dispatch.md). This document adopts no physical layout, ABI,
descriptor version, numeric status/tag/code repertoire, compiler semantics,
validator, or executable fixture. Schemas 1–3 are unchanged. Rollback is
withdrawal of this file only.

## 1. Logical schema

A proposed structured export is described only by abstract named slots in
declaration order. Nested records flatten in declaration order. Logical
position is the trace identity in this proposal; any numeric field-ID
encoding is unresolved (§6). Admission of a future schema must reject
recursion, duplicate fields, overlapping slots, and budget overflow; those
are schema-freeze rejects, not runtime reads. No user struct crosses by
layout. Input records, if described later, are read-only projections.

Slot kinds used below:

- scalar slot: one abstract `int`/`bool`/`f64` logical value (no width,
  alignment, endian, or bit pattern is asserted);
- bounded slot: a separate length slot plus a byte sequence, bounded by a
  symbolic declared `Bound(field)` whose numeric value is not chosen here;
- text slot: a bounded slot whose bytes are counted UTF-8; the length
  governs, so U+0000 is ordinary text and is never a terminator (ADR-037);
- optional slot: a separate presence token, `Absent` or `Present`, before
  any subordinate slot. Absent, present-empty (length 0), and present
  bytes containing `00` are three distinct states; none uses a magic empty
  value.

Before the single call, scratch `S0` is privately acquired for bounded
payloads and slots/sentinels are initialized to the abstract token
`Unset`. Each case below is a separate invocation with exactly one provider
call: no sizing call, retry, probe, or replay (the ADR-038 one-call rule,
generalized logically only). Inputs to the traces are the named slot values,
status/tag tokens, `Poison` tokens placed in inactive slots, and, for
09c rollback, an injected recoverable conversion rejection point.

### Transport outcome and active branch

F09 calls the permitting transport value “status zero” and the outcome tags
0/1. Here they are written `PermitsTagRead`, `SuccessTag`, and
`DomainTag`; no repertoire is assigned.

| Gate | Active reads after gate | Abstract outcome |
|---|---|---|
| `PermitsTagRead`, then `SuccessTag` | success branch, §2 | validated success slots |
| `PermitsTagRead`, then `DomainTag` | domain code, then detail only if present | `DomainError(code, detail)` for wrapper mapping |
| `PermitsTagRead`, then tag `Unset` | none | `ProtocolFailure(MissingTag)` |
| `PermitsTagRead`, then any other tag | none | `ProtocolFailure(UnknownTag)` |
| recognized nonzero transport status (set unresolved) | status only; tag and all payload unread | `TransportFailure` |
| unknown status (outside any future recognized set) | status only; tag and all payload unread | `ProtocolFailure(UnknownStatus)` |

A domain code not mapped by a future wrapper is preserved verbatim as
`Unknown(code)`; 987 in 09c is a case input, not a newly assigned meaning.
Unknown status/tag, unset or over-bound length, invalid discriminant,
invalid required text, and overreport are protocol failures, never guessed
payloads. A valid HTTP status is data inside a success response slot, not
a transport status or domain code.

## 2. Ordered reads and private ownership

Checks stop at the first failure in this order. Reads are logical; `Poison`
and subordinate slots of absent/inactive branches are never read.

- **R1 status.** Read transport status only. Non-permitting values end the
  trace per the table (payload discard).
- **R2 tag.** Only if R1 permits: read the outcome tag.
- **R3 presence.** In the active branch, declaration order (nested
  depth-first): read presence tokens of optional fields. Required fields
  have no presence token. Absent subtrees are skipped entirely. On the
  domain branch the domain-code scalar is read immediately after R2,
  before detail presence is evaluated.
- **R4 lengths.** Active bounded fields, declaration order: read each
  length once. `Unset`, or a value `> Bound(field)`, is
  `ProtocolFailure(UnsetLength/LengthOverBound)` before any bytes of that
  field are read.
- **R5 discriminants.** Active `bool`/enum slots, declaration order: the
  value must be a member of its abstract value set; otherwise
  `ProtocolFailure(InvalidDiscriminant)`.
- **R6 encoding.** Active text fields, declaration order: read exactly the
  validated length of bytes and require strict UTF-8. Buffer/detail bytes
  are opaque here. Failure is `ProtocolFailure(InvalidEncoding)`.
- **R7 transport cross-field rules.** Only rules declared by the future
  schema; none is declared for the 09a–c records at transport level.
  Wrapper semantic checks are separate (§2, Stage W).

**Stage C, private conversion.** After R1–R7 pass, copy each active owned
payload (text/buffer, and detail bytes if present and published owned) in
declaration order into fresh private owners `A1…An`. Scalars are copied by
value and are not owners. Owner `Ai` is acquired only after `A(i−1)`;
conversion temporaries are never the published record.

**Stage W, wrapper.** A source wrapper may then apply checked semantic
arithmetic before constructing an invariant-bearing value. This is not
transport validation and not compiler logic. The Image invariant is
`pixels.length == 4 · width · height`, checked division-first (quotient
and zero remainder); its smallest
violating case is 09a width 3, height 1, eight pixel bytes. Rejection
publishes no Image and invents no caller error code here.

**Stage P, publication.** Only after C and W succeed are `A1…An` moved into
exactly one published result and `S0` dropped. On any recoverable failure
after acquisitions `A1…Ak`, drop `Ak…A1` in exact reverse order, then
`S0`; scalars have no drop. Before `A1`, drop `S0` only. Published success
is then none. Allocation traps keep existing abort semantics and are not
the recoverable injections in 09c. These validation/conversion steps are
not contract-clause evaluations, add no hidden effects to
`requires`/`ensures`/invariant expressions, and construct no
invariant-bearing value before its checks pass.

## 3. Case traces

### 09a — RGBA and Measurement

Slots, declaration order: `width:int`, `height:int`,
`pixels:buffer` (length+bytes).

**09a-pass.** Input `width=2`, `height=1`, `pixels.length=8`, bytes
`ff0000ff00ff00ff`. Reads: R1 permits; R2 `SuccessTag`; R3 none; R4
`8 ≤ Bound(pixels)`; R5/R6/R7 none (opaque bytes). Acquire `A1`=pixels copy
(8 bytes). Stage W: `8/4 = 2 = 2·1`, checked. Publish
`Success{width:2, height:1, pixels:A1}`; drop `S0`. One call; after the
caller drops the result, live delta is zero.

**09a-width3.** Same input except `width=3`. Transport reads and `A1`
acquisition are identical and pass. Stage W: `8/4 = 2 ≠ 3·1 = 3`; reject
before Image construction. Cleanup: drop `A1`, then `S0`.
Outcome: transport-valid slots plus wrapper rejection
(`RGBACountMismatch`); published success none. This is not a protocol
failure.

Repeat shape `Measurement{valid:bool, value:f64, label:text}` with case
inputs `valid=true`, `value` carried as the abstract f64 slot value 1.5
(no bit pattern asserted), `label.length=2`, bytes `6f 6b`. Reads: permits,
success, no presence, `2 ≤ Bound(label)`, discriminant `valid=true`,
label bytes valid UTF-8. Acquire `A1`=label only (scalars own nothing).
Stage W: none proposed. Publish
`Success{valid:true, value:1.5, label:A1}`; drop `S0`; one call.

### 09b — optional text, poison, protocol rejects

Probe slots, declaration order: `flag:bool`, `first:text`,
`second:text`, `maybe:optional text`. Canonical base:
`flag=true`, `first` length 1 byte `41`, `second` length 1 byte `42`,
`maybe` present length 1 byte `43`. Each variant mutates only the named
slot. The success variants below share R1 permits and R2 `SuccessTag`.
In the absent variant, `maybe` length/bytes are `Poison`.

- **09b-absent** (`maybe=Absent`): R3 reads `Absent` and ends that subtree.
  R4 reads `first=1`, `second=1` only. R5 `flag=true`; R6 reads `41`, `42`.
  Acquire `A1=first`, `A2=second`. Publish
  `Success{true, first:A1, second:A2, maybe:Absent}`; drop `S0`.
- **09b-empty** (`maybe=Present`, length 0, no bytes): R4 reads
  `first=1`, `second=1`, `maybe=0`; R6 reads `41`, `42`, then no bytes for
  `maybe`. Acquire `A1`, `A2`, `A3`=empty text. Publish
  `… maybe:Present(empty)`; drop `S0`. Distinct from absent.
- **09b-nul** (`maybe=Present`, length 3, bytes `61 00 62`): R4 reads
  `maybe=3`; R6 validates all three counted bytes as UTF-8 including
  U+0000, with no truncation. Acquire `A3` with exactly `61 00 62`.
  Publish `… maybe:Present(61 00 62)`; drop `S0`.

Protocol variants (one mutation each; failure stops the named phase):

- **09b-invalid-second** (`second` bytes `ff`, length 1): R1–R5 pass on the
  base; R6 passes `first=41`, then reads `second=ff` and fails.
  Acquire none; drop `S0`; published none;
  `ProtocolFailure(InvalidEncoding(second))`.
- **09b-unset-length** (`first.length=Unset`): R3 reads base `maybe`;
  R4 reads `first=Unset` and stops (later lengths/bytes unread).
  Acquire none; drop `S0`; `ProtocolFailure(UnsetLength(first))`.
- **09b-over-capacity** (`second.length=Bound(second)+1`): R4 passes
  `first=1`, reads the over-bound `second` length and stops before its
  bytes (the `maybe` length is unread). Acquire none; drop `S0`;
  `ProtocolFailure(LengthOverBound(second))`.
- **09b-missing-tag** (tag `Unset`): R1 permits, R2 reads `Unset`, stops.
  Acquire none; drop `S0`; `ProtocolFailure(MissingTag)`.
- **09b-unknown-tag** (tag is any other abstract token): as above;
  `ProtocolFailure(UnknownTag)`.
- **09b-invalid-bool** (`flag` outside `{false,true}`): R3/R4 pass on the
  base; R5 reads the invalid discriminant and stops before R6 encoding.
  Acquire none; drop `S0`; `ProtocolFailure(InvalidDiscriminant(flag))`.

Inactive `Poison` is read in none of these traces: in 09b-absent the
`maybe` subtree is skipped at R3, and protocol stops occur before any
inactive-branch read could arise.

### 09c — HTTP status, typed domain codes, transport, rollback

Response probe slots (case-defined here for the synthetic traces):
`http_status:int`, `body:buffer`. Timeout/unknown cases poison both
success slots and `detail` length/bytes when detail is absent.

- **09c-404**: success input `http_status=404`, `body.length=0`. Reads:
  permits, success, no presence, `0 ≤ Bound(body)`, no discriminant or
  encoding check. Acquire `A1`=empty buffer; publish
  `Success{http_status:404, body:A1}`; drop `S0`. The 404 is active success
  data, neither a transport failure nor a domain code.
- **09c-timeout**: domain input with symbolic code token `TimeoutCode`
  (numeric value not assigned here), detail `Absent`. Reads: permits,
  `DomainTag`, domain-code token, detail presence `Absent`; success and
  detail subordinate slots unread. Acquire none; drop `S0`. Transport outcome
  `DomainError(TimeoutCode, Absent)`, preserved for the future wrapper
  mapping to a typed `Timeout` variant (§6); published success none.
- **09c-unknown-987**: as the timeout case but domain code input is
  exactly `987`, detail `Absent`. Outcome `Unknown(987)` exactly;
  `DomainError(987, Absent)` at transport level. It is not remapped to
  timeout, 404, or protocol failure, and no meaning is assigned to 987
  beyond this case input.
- **09c-transport**: status is a recognized nonzero transport token.
  Read status only; tag, domain, detail, and success slots (poisoned) are
  unread. Acquire none; drop `S0`; `TransportFailure`; one call.
- **09c-unknown-status**: status is an unknown token. Reads and cleanup
  are identical; outcome is `ProtocolFailure(UnknownStatus)`, distinct
  from transport failure only at the outcome-name level until G4 freezes
  a recognized set.

**Rollback after every acquisition.** Probe slots, declaration order:
`a:text` (length 1, `61`), `b:buffer` (length 1, `62`), `c:text`
(length 1, `63`). All R1–R7 checks pass. Acquisition order is
`S0` (before the call), `A1=a`, `A2=b`, `A3=c`; publication would move
`A1…A3` and drop `S0`. Separate one-call traces inject a recoverable
conversion rejection:

| Injection point | Exact cleanup | Published success |
|---|---|---|
| after `S0`, before `A1` | drop `S0` | none |
| after `A1` | drop `A1`, `S0` | none |
| after `A2` | drop `A2`, `A1`, `S0` | none |
| after `A3`, before publication | drop `A3`, `A2`, `A1`, `S0` | none |

Each outcome is `RecoverableConversionRejected(after=<point>)`; no
partial record is published and no further slot is read after injection.

## 4. What is checked where

Transport (Stage R/C) proves only the status/tag gate, active presence,
length set-and-bound, discriminants, text encoding, and any future declared
transport cross-field rule, then privately converts. Stage W proves
application semantics such as the RGBA count with checked arithmetic.
Neither stage's pass is a proof of provider correctness beyond the slots
read. Legacy ADR-038 normalization (other nonzero to `Err(3)`) is not
reused here: this proposal would preserve status/domain distinctions
instead of collapsing them, subject to §6.

## 5. Acceptance map

09a pass and width-3 rejection, the Measurement repeat, 09b
absent/empty/NUL plus every named protocol reject with poison unread, and
09c 404/timeout/987/transport/unknown-status plus rollback after `S0` and
after each of `A1…A3` are traced above, each with one call, ordered active
reads, exact abstract outcome, reverse cleanup, and publication point.

## 6. Unresolved G4/ADR decisions (no adoption)

G4 (native call contract) and G5 (outcomes/output lifetime) remain open;
this slice closes neither. Before any implementation slice is dispatched,
an approved ADR/G4 contract must decide at least:

1. descriptor/schema version and symbol naming; numeric field-ID, tag,
   presence, sentinel, status, and domain-code assignments and integer
   widths/signedness; the recognized transport-status set defining
   “unknown status”;
2. all physical offsets, alignments, sizes, padding, calling conventions,
   C/Rust representations and target assertions, plus independent ABI
   oracles and golden fixtures shared by descriptor reader, SDK generator,
   verifier/grants, MIR, interpreter, editor projection (F10), and backend;
3. numeric capacities and total budget limits for every field, text,
   buffer, detail, and record, and the budget-overflow rule;
4. the domain-code → public-enum mapping table, including whether and how
   a timeout code is assigned, how `Unknown(code)` is represented in
   source types, the validity range/typing of an in-record HTTP status,
   and whether detail bytes are owned copies (never borrowed lifetimes);
5. which cross-field rules belong to transport versus a source wrapper,
   the caller-visible category of a wrapper rejection such as RGBA count
   mismatch, effect/purity rules for validation and wrapper arithmetic
   (F05), grant/mode extensions and missing-guard/partial-move rejection
   (F03), and public nominal identity/invariant construction for structs
   such as `Image`/`Measurement` across packages (G1/F02, cf. ADR-039);
6. conversion/scratch ownership in runtime/MIR and writer experiments
   (F11), fault-injection and reference-vector evidence (F12/F06), and
   allocation-trap/unwind interaction at the new boundary.

Until those decisions are approved and independently reviewed, the only
claim here is the logical trace discipline above.
