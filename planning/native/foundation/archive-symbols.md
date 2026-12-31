# F12-03 · Offline archive symbol inventory and collision controls (lane E)

**Status: design supplement for independent document review. No provider,
linker, ABI, schema, workflow or CI change is made or implied. No build,
test, archive inspection or execution was run for this slice.**
[`portability.md`](portability.md) remains the authority for F12-01/F12-03
gates; this document only operationalizes the per-member symbol inventory
behind its §§3–5.

```text
ID / parent: F12-03 / F12 step 3 (inventory half)
Base / Alpha context / worktree / branch:
  91cb6aa / 81ebe5b context only, no native inputs expected there /
  ../Yom-yni-f12 / ni/f12-03
Order review: 1361df2 CHANGES_REQUESTED B2/B3/B4; combined design-order
  ACCEPT 643f74c; P3 and F12-01/F12-01A prerequisites confirmed
Inputs (91cb6aa only): native-lab/{png,zlib,http_body,bytecount}/check.py,
  native-lab/{png,zlib,bytecount}/provider.c,
  native-lab/http_body/{Cargo.toml,Cargo.lock,src/lib.rs,src/provider.rs},
  native-lab/bytecount/provider.rs, native-lab/sdk/yni/generate.py,
  crates/yom-driver/src/{native,linker}.rs,
  .agents/skills/yom-yni/qualification.md
Output (only allowed file): planning/native/foundation/archive-symbols.md
Remote namespace: none. Validation: independent document review only.
Rollback: withdraw only this design document.
```

## 0. Reliability invariant and smallest failing example

**Invariant.** For one named target and one exact set of package identities,
the canonical symbol inventory, duplicate-definition conflict report, closure
verdict and attribution are pure functions of the measured archive bytes.
They are independent of manifest order, declaration order, archive member
order, extraction/needed-member order and actual link argv order. Any required
fact that is missing, ambiguous, unparseable or unsupported makes the result
**inconclusive**, which blocks acceptance; it is never a pass and never
silently ignored.

**Smallest failing example (12b).** Unrelated owners `left` and `right` each
define external strong data `z_errmsg`; neither exports it. Expected after this
design: preparation rejects before any link, in either manifest order, naming
both owners and members, `z_errmsg`, kind `data`, with byte-identical sorted
conflict report bytes. Before this design, the driver checks declared exports
and the link result; if the linker resolves or masks the private definition by
order/extraction, no deterministic preparation gate names both owners
([`portability.md`](portability.md) §3.3
and §6.1). The symmetric code example is duplicate external strong code
`png_read_info`. Negative boundaries: two local-only definitions of the same
spelling are not global definitions (count only, no conflict); one external
definition plus another owner's unresolved reference is a reference explained
by closure, not a duplicate definition.

**History note — `/MT` correction already landed.** F12-01A landed in the base
at `4d6cc12` (ancestor of `91cb6aa`): `native-lab/zlib/check.py` now compiles
Windows zlib with `/MT` and validates every object's default-library directives
with `dumpbin /nologo /directives`; `native-lab/png/check.py`'s stale comment
and `.agents/skills/yom-yni/qualification.md` were corrected. That is recipe
and directive-rule evidence only. It is **not** an A1/A2/A4 §3.0 measured
archive inventory, not a §4 dependency record, not an execution result and not
a full symbol-closure claim. The B3 gate, the requirement for measured `/MT`
directives, and all other non-symbol gates below are unchanged. Portability
§2.2/§5 wording that calls the current zlib recipe `/MD` describes the
pre-correction recipe; the authority's policy and gates are unchanged, and the
correction removes only that known recipe defect. No current archive is
claimed to pass this design.

## 1. Authority, evidence boundary and pinned inputs

### 1.1 Authority and non-replacement

Portability.md §§1–7 remain authoritative:

- evidence layers A (recipe flags), B (expected directives/norms) and C
  (measured final archive bytes) are never conflated;
- target policy (§2), consumer baseline (§2.1), Windows C `/MT` (§2.2), Rust
  measured compatibility and pinned rustc note (§2.3), allocator boundary
  (§2.4), panic/unwind (§2.5) and declared system libraries with measured need
  limited to declared entries (§2.6) are unchanged;
- explicit preparation inspects final shipped archive bytes and only measured
  §3.0 baselines may pass; no symbol list, toolchain version, system library
  list or directive set is fabricated or copied from a recipe flag;
- §3.2 set algebra, §4 dependency record/link plan/notices and §5 A1–A4/B1–B8
  gates and failure semantics are unchanged; this document only fixes the
  per-member inventory record, canonical ordering, identity ties and exact
  classification rules needed to compute §3.2 from ELF and COFF members.

**No relaxation of §3.2(2).** Cross-owner definition overlap rejects for
strong, weak, common and COMDAT definitions alike. The only overlap exception
is exact-identity deduplication (§4; same package, target and artifact digest
staged once). There is no weak-override, common-coalescing or COMDAT-selection
exception. Revisiting any class requires measured evidence and an explicit ADR
approval.

Out of scope: provider, linker, ABI, schema, driver, workflow or CI edits;
symbol rewriting/hijacking; implicit preparation on the consumer path;
order-dependent conflict resolution; stage/commit. No published diagnostic
code is invented or changed here; the future preparation gate fails with a
nonzero exit and deterministic report, and consumer load/link diagnostics stay
as ADR-034/035/036 specify.

### 1.2 Pinned inputs and content digests

Read only from `91cb6aa` (identical bytes at the assigned worktree `a9732e1`);
Alpha 5 `81ebe5b` is context only. The SHA-256 values below are content
digests of the pinned input files, not archive measurements and not
acceptance evidence for any archive:

| Pinned input at `91cb6aa` | SHA-256 of file bytes |
|---|---|
| `native-lab/http_body/Cargo.toml` | `0f808bc931f9fb1b1f0a420cb91d9b21612a8c4b20585a19a0bbbc48b260e94a` |
| `native-lab/http_body/Cargo.lock` | `c3173d96770784e3980a07eeec75b5c06175396e700cbe3d9ff08e34efa39db8` |
| `native-lab/http_body/src/lib.rs` | `5f89f272f5d3b64a777e18f9eaa4c20e74e062ecba6f23d4fb31ab25dbd0aa73` |
| `native-lab/http_body/src/provider.rs` | `08dab68fcea7ae854c24a7104f9e5bd60f31b7125409a3c530897ed5b7021c41` |
| `native-lab/png/provider.c` | `780624fcf65ac945f1867c86dac07f0764d1922683e7e77157f8655f119b7b6e` |
| `native-lab/zlib/provider.c` | `86d17e5d8acfadd4023e28ab48f7f25407cd2ed60eac75eeba311974f33f5297` |
| `native-lab/sdk/yni/generate.py` | `f3fe260571c4810b1a9531c70c12322bc3cc5c4f74fe8a90b60fd84135e8ad3b` |
| `.agents/skills/yom-yni/qualification.md` | `9c30173f8d27f8ad56863ed1fbc3af6f76ed936e59859b98b61c0d01dcd61b08` |
| `crates/yom-driver/src/native.rs` | `d82b21a18ba7e133a37ed4ae5d0815b4b453399141ebe440ffff34702e26e5e3` |
| `crates/yom-driver/src/linker.rs` | `a1825c8d5e17c22ce156397fce0dcacf5db2d5348eb3af54afaabf61cc397028` |

Traced layer-A facts (not measurements): `http_body/Cargo.toml` isolates a
standalone workspace, sets `crate-type = ["staticlib"]`, pins
`ureq = { version = "=3.6.1", default-features = false }`, and sets release
`panic = "abort"`. `Cargo.lock` version 4 pins `ureq 3.6.1` and its transitive
registry crates with checksums. The exact target/machine pairs in scope are
`x86_64-unknown-linux-gnu` → ELF64 `EM_X86_64` (`62`) and
`x86_64-pc-windows-msvc` → COFF `IMAGE_FILE_MACHINE_AMD64` (`0x8664`). These
two file digests, target, machine and artifact digest participate in canonical
identity/tie rules (§2.3). No compiler pin is implied by the lockfile.

### 1.3 Acceptance ID map (unchanged IDs)

| Portability ID | Kind | This supplement's role | Gate outcome |
|---|---|---|---|
| A1 | 12a symbol/consumer gates | §5.1: per-member ELF/COFF inventory, `Z_PREFIX`, `z_errmsg`, `png_*`, R2 runtime symbols, §3.2(1)–(4), canonical records | **Unverified today**: no §3.0 inventories exist; `/MT` correction is not evidence. Future both hosts must execute in both orders after all gates pass |
| A2 | 12a reversed manifest order | §2.3, §5.1: byte-identical canonical inventory/report/outcome under reversal | Same as A1; any order difference is design failure |
| A3 | 12a two Rust staticlibs | §5.1: both inventories over mangled std/no_std symbols, panic/unwind and allocator groups; §3.2 collision check | Future measured deterministic run in both orders **or** explicit pre-link reject naming every colliding symbol and both owners (`http`, `bytecount`). Open; not prejudged |
| A4 | 12a single-package controls | §5.1: E_i⊆G_i, closure, canonical records; existing stdout/live-delta controls preserved | png/http subject to §3.0 passing; zlib Linux unchanged; zlib Windows recipe corrected but needs measured B3 + inventory; historical success is not a pass |
| B1 | 12b symbol collision | §3.2/§5.2: unprefixed zlib code definitions collide `png` embedded zlib vs `zlib` | Preparation reject naming both owners/members, kind `code` |
| B2 | 12b symbol collision | §3.2/§5.2: `z_errmsg` data definition collision | Preparation reject naming both owners/members, kind `data` |
| B3 | 12b non-symbol CRT gate | Unchanged directives/allocator/CRT-class rules; `/MT` recipe correction noted, measured evidence still required | Preparation reject on measured wrong CRT; Rust not judged by this C flag rule |
| B4 | 12b non-symbol plan gate | Unchanged: dependency cycle rejected at load/plan | Load/plan reject; no artifact |
| B5 | 12b non-symbol target gate | Unchanged: (i) descriptor target mismatch at load; (ii) measured machine mismatch at preparation; inventory records target/machine/format | L reject for (i); P reject for measured machine mismatch (ii); unparseable machine = inconclusive |
| B6 | 12b non-symbol integrity gate | Unchanged: link re-reads/re-digests staged bytes; descriptor+artifact joint tamper only caught at distribution by record comparison | K reject before linker, temps cleaned; stated limit preserved |
| B7 | 12b non-symbol path gate | Unchanged: artifact/descriptor canonical containment and regular file | Load E2024; no bytes outside package read |
| B8 | 12b non-symbol notice gate | Unchanged distribution gate; notices/licences/provenance distinct from integrity/inventory (§5.3) | Distribution reject naming package and missing notice ID |

## 2. Exact identity, deduplication, canonical records and ordering

### 2.1 Exact identity and single-owner sets

Package dedup identity is exactly
`(package, target, artifact SHA-256)`, unchanged from portability §4. The
resolved graph must be acyclic; a diamond collapses only on that exact tuple
and stages the artifact once; the same package name with a different artifact
digest rejects naming both digests before inventory. A descriptor SHA-256 is
recorded provenance/integrity (§4 record), not a dedup key. The same bytes
under a different package name are different owners, not a dedup. Each
deduplicated owner contributes one set `G_i` of external defined symbols and
one multiset of provenance records; local symbols never enter `G_i`.

Actual link order is **not** an input: the driver's existing argv order
(runtime archive, staged natives in load order, then deduplicated system
libraries in first-occurrence order) is recorded as link plan/argv provenance
only. Preparation examines every archive member regardless of extraction
(portability §3.2(4)); the canonical inventory and conflict report are sorted
independently of that order. No outcome may depend on first/last definition,
member extraction or archive member order.

### 2.2 Set algebra and measured need (restated boundary)

For owner `i`: `G_i` = external defined symbols (code ∪ data, all binding
classes), `U_i` = unresolved references (strong, weak and COFF weak-external
refs), `E_i` = descriptor declared exports, `D_i` = descriptor declared
`system_libraries`, `N_i` = pinned rustc `native-static-libs` note set for R2.
`R` (consumer runtime archive), `S` (toolchain default) and `X_L` (declared
library `L` only) are measured baselines per portability §3.0/§3.2.

- Check 1: `E_i ⊆ G_i`.
- Check 2: for `i ≠ j`, `G_i ∩ G_j = ∅`; code and data count equally; all
  strong/weak/common/COMDAT definition classes reject. Exact-identity
  deduplication is the sole exception.
- Check 3: `u ∈ U_i` is explained iff
  `u ∈ (⋃_{j≠i} G_j) ∪ R ∪ S ∪ (⋃_{L∈D_i} X_L)`. **Measured need is
  limited to declared entries**: only `L ∈ D_i` may contribute `X_L`; do not
  scan or declare other host libraries from inventory, and do not add a
  declaration because a symbol is found. Attribution owner set is recorded
  sorted by class rank (package, runtime, toolchain-default, system library)
  then name, never first-match. Each declared `L ∈ D_i` must satisfy
  portability §2.6 source 1 (measured need from the declared set) or belong to
  `N_i`; stale entries reject; `N_i ⊆ D_i` for R2; default owner `S` needs no
  declaration. Weak undefined/weak-external references stay in `U_i` under
  this unchanged closure rule; this design defines no relaxation for them.
- Check 4: no order exploitation; all members inspected.

### 2.3 Canonical inventory and conflict record (exact fields and order)

One canonical JSON document per target/preparation run (UTF-8, no BOM, sorted
object keys at every level, arrays in the order below, no insignificant
whitespace, LF after the final value; boolean/null/number spelling fixed by
JSON; no timestamps, host names, absolute paths or temp roots). The schema is
conceptual output for the future implementation slice; it is not a descriptor
schema change.

Top-level fields: `schema: 1`, `kind` (`"archive-symbol-inventory"` or
`"archive-symbol-conflicts"`), `target`, `machine`, `archives` (identity and
build/provenance objects), `local_counts` (per owner/member), `records`
(flat symbol/definition/reference rows), and `verdict`
(`"pass"|"reject"|"inconclusive"` with a sorted `reasons` array). The exact
future byte sizing/format is implemented once in the preparation tool; review
compares canonical bytes, never host-formatted text.

Each flat record carries at least:

| Field | Values / meaning |
|---|---|
| `owner` | package name (embedded components such as PNG's embedded zlib stay within owner `png`; member/provenance names the component) |
| `member` | archive member name, normalized to relative `/` separators, no absolute/root/`..`/`.` component; invalid/ambiguous spelling = inconclusive |
| `member_index` | zero-based stored archive member index (tie-break; also disambiguates duplicate member names) |
| `symbol` | exact link symbol name bytes; non-ASCII/undecodable name = inconclusive unsupported |
| `kind` | `code`, `data`, or `unresolved` |
| `binding` | normalized class: `local` (counts only, not emitted as a row), `strong`, `weak`, `common`, `comdat`, `strong-ref`, `weak-ref`, `weak-external-ref` |
| `visibility` | ELF `default/internal/hidden/protected`; COFF `external`; local symbols count only |
| `format` | `elf` or `coff` (member object format; archive container variant is in `archives`) |
| `target` | exact host triple (`x86_64-unknown-linux-gnu` or `x86_64-pc-windows-msvc`) |
| `machine` | exact measured machine (`EM_X86_64:62` or `IMAGE_FILE_MACHINE_AMD64:0x8664`) |
| `artifact_sha256` | 64 lowercase hex SHA-256 of final shipped archive bytes |
| `descriptor_sha256` | 64 lowercase hex when descriptor exists, else empty string |
| `cargo_toml_sha256`, `cargo_lock_sha256` | R2 build inputs (e.g. `http_body`); empty string for C/R1 where not applicable |
| `symbol_index` | raw symbol-table entry index (final deterministic tie-break; not part of the primary sort key) |
| provenance detail (non-sorting) | section/selection/default-target/size/alignment/origin notes as applicable; no host path |

**Stable sort key.** Every `records` row is sorted by the primary tuple, in
this exact order:

1. `owner`
2. `member`
3. `symbol`
4. `kind`
5. `binding`
6. `visibility`
7. `format`

then deterministic ties in this exact order: `target`, `machine`,
`artifact_sha256`, `descriptor_sha256`, `cargo_toml_sha256`,
`cargo_lock_sha256`, `member_index`, `symbol_index`. String comparison is
bytewise unsigned (ASCII tokens; no locale collation); numeric fields ascending.
Tie breaks make rows with identical primary seven fields but different
archive identity/build inputs/index deterministic. `local_counts` rows are
sorted by `(owner, member, target, machine, artifact_sha256, member_index)` with
the same string/numeric bytewise rule. `archives` and `reasons` follow the same
stable rules (name/identity/digest then code). Conflict reports use the same
flat row schema/sort order over all participating definition rows (each row
names its owner/member), so reversing manifest order cannot change bytes.
Human/CI diagnostics additionally name the symbol, kind, and all owners/members
in this sorted order; the portability example shape remains valid.

**Path independence and comparison.** Canonical bytes contain no absolute/temp
path, so two runs over the same archive bytes, target, toolchain and inputs are
byte-identical without path substitution; if a future inspector records a
normalized root in a separate non-canonical log, comparison replaces only that
root with `<ROOT>` and host separators. Both manifest orders, both declaration
orders and both archive extraction directions must yield identical canonical
inventory, conflict report, closure/attribution records and SHA-256 digests.
`inventory_sha256`/`conflict_sha256` may be published beside (not inside the
hashed payload) the canonical bytes; they are comparison aids, not a substitute
for §3.0 measurements.

### 2.4 R2 identity (`http_body`) and provenance tie fields

For R2, archive identity/provenance records the exact pinned inputs:
`Cargo.toml` digest `0f808bc9…e94a`, `Cargo.lock` digest `c3173d96…39db8`, the
lockfile's pinned crates/checksums, exact `rustc --version --verbose` and
`cargo --version` (host and target), exact command line, verbatim all
`native-static-libs:` notes and their §2.3 transform, features and profile
(`release`, `panic=abort`). Those digests are recorded provenance fields and
canonical tie-breakers as listed in §2.3; they do not hash-pin the compiler.
The missing compiler pin is a §3.0/§7.3 blocker for measurement, not something
this design may assume.

## 3. Per-member offline inspection and classification

### 3.1 Archive and member admission

Only final `.a`/`.lib` archive bytes whose SHA-256 is the artifact digest are
inspected, read-only, per target, in the explicit packager preparation step.
The inspector enumerates every member (no extraction-based selection) and
admits only regular relocatable ELF64 x86-64 objects in ELF archives and
regular COFF AMD64 objects in COFF archives. Thin archives, import-library or
short-import members, LLVM bitcode/LTO objects, bigobj headers, fat/universal
archives, malformed/truncated headers, string/symbol indices out of range,
unknown archive variants or undecodable member names are **unsupported /
unparseable → inconclusive**, never skipped or treated as empty. A non-x86-64
or foreign-format measured machine is B5(ii) reject if parseable; if the
machine cannot be parsed it is inconclusive. Duplicate member names are
addressed by stored index (never first-match); if the pinned tool cannot
disambiguate them, inconclusive. Member order is retained as provenance/index,
never used for conflict resolution.

### 3.2 ELF (x86-64, `EM_X86_64`, `ET_REL`)

Parse the ELF header, section headers, symbol table(s) and section groups;
reject/support rules:

- **Local symbols.** `STB_LOCAL` entries never enter `G_i`/`U_i` rows; only
  `local_counts` per member is recorded (count includes all non-null
  `STB_LOCAL` symbol entries, including section/file entries; names are never
  recorded and never collide). Duplicate local names are not collisions.
- **Undefined references.** `st_shndx == SHN_UNDEF`: `STB_GLOBAL` →
  `kind=unresolved, binding=strong-ref`; `STB_WEAK` →
  `kind=unresolved, binding=weak-ref`. These are references (`U_i`), never
  definitions (`G_i`), and never collide with a definition. They remain subject
  to portability §3.2(3) closure.
- **Defined external strong/weak.** `st_shndx` is a normal section index and
  the symbol is `STB_GLOBAL`/`STB_WEAK`: classify `kind=code` iff the section
  has `SHF_ALLOC|SHF_EXECINSTR`; `kind=data` iff `SHF_ALLOC` without
  `SHF_EXECINSTR`; record `visibility` from `STV_DEFAULT/INTERNAL/HIDDEN/
  PROTECTED`; `binding=strong` for `STB_GLOBAL`, `binding=weak` for `STB_WEAK`.
  All such definitions enter `G_i` regardless of visibility (hidden/internal
  globals are conservatively included; no visibility exception). A symbol-type
  contradiction (e.g. `STT_FUNC` in a non-executable section or `STT_OBJECT`
  in an executable section) or missing `SHF_ALLOC` is ambiguous → inconclusive.
- **Common.** `STB_GLOBAL`/`STB_WEAK` with `SHN_COMMON` → `kind=data,
  binding=common`, in `G_i`; record alignment/size provenance. No common
  coalescing exception.
- **COMDAT.** A section listed in an `SHT_GROUP` section with `GRP_COMDAT`
  flag (group data first word; signature from `sh_info` symbol) gives every
  external defined symbol in its member sections `binding=comdat` (overriding
  the raw strong/weak token, which is retained as provenance). Malformed
  groups, multiple COMDAT groups over one section, bad signature indices or
  unknown flags → inconclusive. Legacy `.gnu.linkonce.*` is not silently
  equated to COMDAT → unsupported/inconclusive. Cross-owner COMDAT duplicates
  still reject.
- **Unsupported/ambiguous classes.** `SHN_ABS` external symbols, `SHN_XINDEX`
  unless explicitly resolved through a valid section-index table, `STB_GNU_UNIQUE`,
  `STT_TLS`/`SHF_TLS`, `STT_GNU_IFUNC`, versioned/odd symbol types, symbols in
  non-allocated/debug sections, or unknown binding/visibility values →
  inconclusive. A symbol table/section inconsistency is unparseable →
  inconclusive.

Precedence for external defined classification: unsupported/ambiguous test
first → `common` (`SHN_COMMON`) → `comdat` (COMDAT group member) → `weak`
(`STB_WEAK`) → `strong` (`STB_GLOBAL`).

### 3.3 COFF (x86-64, `IMAGE_FILE_MACHINE_AMD64`)

Parse the COFF file header, section table, symbol table, string table and
auxiliary records; every non-aux symbol entry advances by
`1 + NumberOfAuxSymbols`:

- **Local/non-external symbols.** `STATIC`, `SECTION`, `FILE` entries (and
  other no-link-definition metadata) count only in `local_counts`; names not
  emitted; duplicates never collide. Any unallowlisted storage class is
  unsupported → inconclusive. Section/file auxiliary records are parsed for
  section/COMDAT metadata, never emitted as symbols.
- **External symbol (`IMAGE_SYM_CLASS_EXTERNAL`).** Section number `0`,
  value `0` → `kind=unresolved, binding=strong-ref` (`U_i`). Section number
  `0`, value `> 0` → PE/COFF common symbol (`kind=data, binding=common`), in
  `G_i`; no coalescing exception. Section number `> 0` → defined external
  with `kind=code` iff section has `IMAGE_SCN_CNT_CODE` and
  `IMAGE_SCN_MEM_EXECUTE`, `kind=data` iff it has
  `IMAGE_SCN_CNT_INITIALIZED_DATA` or `IMAGE_SCN_CNT_UNINITIALIZED_DATA` and
  not execute; conflicting/missing flags or `.drectve`/info/debug-only
  sections are ambiguous → inconclusive. If the section has
  `IMAGE_SCN_LNK_COMDAT`, `binding=comdat`; otherwise `binding=strong`.
  Visibility is `external`. Section `-1` (absolute) and `-2` (debug) external
  symbols are unsupported/ambiguous → inconclusive.
- **COMDAT.** For each `IMAGE_SCN_LNK_COMDAT` section, parse its section
  definition auxiliary record (selection and associate symbol when
  `IMAGE_COMDAT_SELECT_ASSOCIATIVE`; known selections
  `NODUPLICATES/ANY/SAME_SIZE/EXACT_MATCH/ASSOCIATIVE/LARGEST/NEWEST`).
  Missing, conflicting, invalid-associate or unknown selection → inconclusive.
  Every external defined symbol in a COMDAT section is `binding=comdat`; all
  cross-owner COMDAT duplicates reject regardless of selection.
- **COFF weak external references (not definitions).**
  `IMAGE_SYM_CLASS_WEAK_EXTERNAL` is a reference record, never a definition:
  it contributes `kind=unresolved, binding=weak-external-ref` to `U_i` and
  never a name to `G_i`; it cannot cause a duplicate-definition collision and
  is explained by a closure source like any unresolved symbol. Require exactly
  one valid auxiliary record with a valid `TagIndex` and known
  `IMAGE_WEAK_EXTERN_SEARCH_{NOLIBRARY,LIBRARY,ALIAS}` characteristics; record
  the default target symbol as provenance. Ignored/ambiguous section fields,
  missing/multiple aux records, bad tag indices or unknown search bits →
  unparseable/unsupported → inconclusive. This explicitly distinguishes it
  from a COMDAT/strong/common **definition** of the same spelling in another
  owner.
- **No other weak definition spelling.** A COFF weak definition outside COMDAT
  is not inferred from a WEAK_EXTERNAL entry or guessed from names; if an
  object's storage class/auxiliary encoding is not one of the rules above it is
  inconclusive until measured and explicitly specified.

Precedence for external defined classification: unsupported/ambiguous test →
`common` (external, section 0, value > 0) → `comdat` (COMDAT section) →
`strong` (normal external). No COFF `weak` definition row is created from
`WEAK_EXTERNAL`; it is `weak-external-ref` with kind `unresolved`.

### 3.4 Positive/negative records per class (ELF and COFF)

These are normative classification outcomes for future measured fixtures;
they are not observations about any current archive.

| Format | Class (encoding) | Normalized row | Positive record (eligible) | Negative/collision record |
|---|---|---|---|---|
| ELF | local (`STB_LOCAL`) | count only in `local_counts` | Same spelling in two owners does not conflict; count increases; no symbol row | Never enters `G_i`/`U_i`; no reject |
| ELF | strong external (`STB_GLOBAL`, normal allocated section) | `kind=code|data`, `binding=strong` | One owner defines symbol; enters `G_i`; eligible only after §3.2(1)–(4) closure/export checks | Two owners define same symbol (code or data) → P reject naming both; identical report under reversal |
| ELF | weak definition (`STB_WEAK`, defined) | `kind=code|data`, `binding=weak` | Unique weak definition recorded/eligible subject to closure | Weak vs strong, weak vs weak, or weak vs common/COMDAT across owners → reject; no weak override |
| ELF | common (`SHN_COMMON`) | `kind=data`, `binding=common` | Unique common definition recorded/eligible subject to closure | Common vs any external definition in another owner → reject; no coalescing |
| ELF | COMDAT (`SHT_GROUP`/`GRP_COMDAT` member) | `kind=code|data`, `binding=comdat` | Unique COMDAT definition recorded/eligible subject to closure | COMDAT vs any external definition (including COMDAT) in another owner → reject; no selection coalescing |
| ELF | undefined strong/weak (`SHN_UNDEF`) | `kind=unresolved`, `binding=strong-ref|weak-ref` | Not in `G_i`; explained by `G_j`/R/S/X_L closure; does not create a duplicate-definition reject | Unexplained reference → P reject naming package/member/symbol per §3.2(3); still never a definition |
| COFF | local (`STATIC`/`SECTION`/`FILE`) | count only | Same spelling in two owners does not conflict; no symbol row | Never enters `G_i`/`U_i`; no reject |
| COFF | strong external (`EXTERNAL`, normal section) | `kind=code|data`, `binding=strong` | Unique external definition recorded/eligible subject to closure | Duplicate external strong definition (`z_errmsg` data, `png_read_info` code) → reject naming both owners/members/kind |
| COFF | common (`EXTERNAL`, section 0, value >0) | `kind=data`, `binding=common` | Unique common definition recorded/eligible subject to closure | Common vs another external definition across owners → reject; no coalescing |
| COFF | COMDAT (`IMAGE_SCN_LNK_COMDAT` external) | `kind=code|data`, `binding=comdat` | Unique COMDAT definition recorded/eligible subject to closure | COMDAT vs any external definition across owners → reject; no selection coalescing |
| COFF | undefined external (`EXTERNAL`, section 0, value 0) | `kind=unresolved`, `binding=strong-ref` | Not a definition; closure explains; no collision with a definition | Unexplained reference → P reject per §3.2(3) |
| COFF | weak external reference (`WEAK_EXTERNAL` + aux) | `kind=unresolved`, `binding=weak-external-ref` | Not a definition; a definition in another owner explains it; no duplicate-definition conflict | Never in `G_i`; malformed/ambiguous aux → inconclusive; unexplained per unchanged closure → reject |

Also record two cross-class boundaries explicitly: (a) one external definition
plus another owner's unresolved reference (strong, weak or COFF weak external)
is **not** a duplicate-definition collision; (b) a local-only duplicate is
**not** a global collision. Within one owner, multiple external definitions of
the same symbol in different members are not collapsed into a set pass: record
all provenance rows and reject/inconclusive before linking (no internal
coalescing exception).

### 3.5 Inconclusive and reject verdicts

Precedence for one inventory run: if any required tool/version, member,
symbol/aux record, section/group/selection, machine/format, baseline
(`R`/`S`/`X_L`) or pinned note measurement is missing, ambiguous, unparseable
or unsupported → **INCONCLUSIVE** (blocks acceptance; known measured conflicts
may be reported as provisional rows but cannot become a pass). Otherwise, any
positive reject condition (§2.2 checks 1–3, same-owner duplicate, B5(ii)
measured machine mismatch, etc.) → **REJECT**. Otherwise **PASS** (for that
inventory gate only; never by itself proof of A1/A2/A3 execution). Missing
or unpinned tools are not a pass and not a reason to skip a member.

## 4. Checks over one executable's archives (mapping to portability §3.2)

- **Descriptor truth (§3.2(1)):** every `E_i` symbol (e.g. expected
  `yni3_png_v1_{decode,dimensions,encode}`, `yni3_zlib_v1_{compress,decompress}`,
  `yni3_http_v1_{get,get_bytes}`, `yom_bytecount_v1_count`) must appear as a
  measured defined external record in `G_i` for that owner; absent → reject.
  Local symbols and unresolved references never satisfy `E_i`.
- **Private collisions (§3.2(2)):** flatten all owners' `G_i`; symbols with
  records from more than one `owner` reject. Report every participating row
  sorted by §2.3; row fields include binding/visibility/format so strong/weak/
  common/COMDAT classes are explicit. Exact-identity dedup (§2.1) is the only
  suppressed overlap. No manifest/declaration/argv order enters.
- **Closure and attribution (§3.2(3)):** compute over unions
  `(⋃_{j≠i} G_j) ∪ R ∪ S ∪ (⋃_{L∈D_i} X_L)` as portability §3.2(3);
  unresolved owners/members are named; attribution records all owner classes
  sorted class-rank/name (no first match). D_i remains strictly the
  descriptor's declared list; do not grow it from symbols discovered or from
  other host libraries; check stale entries and R2 `N_i ⊆ D_i` as before.
- **No order exploitation (§3.2(4)):** all members/all owners are inspected
  before verdict; member extraction/needed-only link behavior cannot mask a
  collision. Actual link argv order is kept separate and cannot change any
  canonical record or outcome.

**12b canonical conflict example (synthetic, not a measurement).** Two
unrelated owners `left`/`right` with COFF members defining external strong
data `z_errmsg` produce two rows sorted `left` then `right`, `symbol=z_errmsg`,
`kind=data`, `binding=strong`, `visibility=external`, `format=coff`, plus
target/machine/artifact-digest tie fields; under manifest reversal the
canonical bytes and `conflict_sha256` are identical. The analogous ELF pair
produces `format=elf`, `visibility=default` (or measured visibility token), the
same owner-sorted rows. Duplicate external code `png_read_info` is the same
shape with `kind=code`. A definition plus a reference is one definition row
plus one unresolved row (no duplicate-definition report); a local-only
duplicate is only a `local_counts` change.

## 5. Fixtures 12a/12b to unchanged gates

### 5.1 12a — combinations that must run (or reject explicitly)

All checks below remain subject to §3.0 measurement and undisturbed
portability gates; no outcome is asserted as observed.

| ID | Combination / exact checks | Required outcome / gate |
|---|---|---|
| **A1** | `png` (with embedded zlib 1.4 built `Z_PREFIX` + `-Dz_errmsg=png_z_errmsg`) + standalone `zlib` 1.4 + `http_body` (R2 std), manifest order `png, zlib, http`. Build measured §3.0 inventories (§2–§4 of this supplement) on both targets. Normative targeted checks (to be confirmed by measured §3.0 records, not claimed here): in `png`, prefixed zlib code has no bare `inflate/deflate/compress/compress2/crc32/adler32/zlibVersion` external definitions, `z_errmsg` is absent as an external definition, and `png_z_errmsg` is present as data; `png_*` (e.g. `png_read_info`) definitions belong only to `png`; standalone `zlib` supplies unprefixed zlib code and `z_errmsg` data; `G_png ∩ G_zlib ∩ G_http = ∅`; `http_body`'s Rust std mangled runtime symbols, panic/abort-class symbols and allocator symbols are inventoried and disjoint from both C archives; each `E_i ⊆ G_i`; closure/attribution per §2.2; R2 `N_i/D_i` and §2.4–2.6 recorded. Non-symbol gates unchanged: Windows CRT `/MT` measured directives (F12-01A recipe correction noted, still needs measurement), panic class, allocator forms; Linux unchanged. | **Blocked today on evidence** (no §3.0 measured inventories/§4 records); once a future slice measures/records all gates and they pass: both hosts execute in clean offline consumer (both manifest orders per A2) with existing per-package stdout and zero-live-delta assertions; no provider preparation on consumer path. `http_body` alone is one Rust provider in this combination. |
| **A2** | Same three archives, reversed order `http, zlib, png`. Recompute inventories, records, conflict report and closure/attribution from the same measured bytes. | Canonical inventory, conflict report, §3.2 sets/attribution, system-library set and outcome byte-identical to A1 (same host/toolchain inputs; no root/path leakage); same exit/stdout. Actual link argv order is recorded separately and must not affect outcome; any order dependence is design failure, not a pass. |
| **A3** | `http_body` (R2 std) + `bytecount` (R1 `no_std`, direct rustc `-C panic=abort`) in both manifest orders. Inventory both archives including Rust mangled std/core symbols, `rust_eh_personality`/panic-runtime/unwind-related symbols, allocator symbols, exports `yni3_http_v1_get/get_bytes` and `yom_bytecount_v1_count`; apply §3.2(2) over both `G` sets and §2.5 abort-class/§2.4 allocator checks. | **Open measured fact, not prejudged**: future result is either a deterministic run in both orders on both hosts, **or** explicit preparation reject before any link naming **every** colliding symbol and both owners `http` and `bytecount` with sorted rows/identical report under reversal. Missing/unpinned inventory → inconclusive, never a pass; no link-order resolution. |
| **A4** | Single-package controls `png` alone, `zlib` alone, `http_body` alone; §3.2(1) `E_i ⊆ G_i`, closure vs measured `R/S/X_L`, canonical single-owner inventory. | Preserve existing per-package stdout and zero-live-delta controls; `png`/`http` remain baseline only subject to §3.0 inventories actually passing. `zlib` Linux unchanged. `zlib` Windows: F12-01A `/MT` recipe correction landed but does not prove A4; B3 measured directives and §3.0 inventory/record are still prerequisites. Historical probe/consumer successes remain layer-A/B evidence, not an A4 pass under this design. |

### 5.2 12b — targeted rejections (IDs unchanged)

| ID | Vector / exact check | Gate and expected outcome |
|---|---|---|
| **B1** | Private code collision: PNG built without `Z_PREFIX` + standalone `zlib`; measured unprefixed code symbols (e.g. `inflate`, `deflate`, `compress`, `compress2`, `crc32`, `adler32`, `zlibVersion`) appear as external definitions in both `G_png` and `G_zlib`. | **P** reject naming `png` (embedded zlib member) and `zlib`, kind `code`, with sorted conflict rows; no linker invocation/executable. Included in synthetic/real report reversal check. |
| **B2** | Private data collision including `z_errmsg`: PNG with `Z_PREFIX` but without `-Dz_errmsg=png_z_errmsg` + standalone `zlib`; `z_errmsg` (data) in both `G` sets. Also synthetic left/right external strong data `z_errmsg` and duplicate external strong code `png_read_info`. | **P** reject naming both owners/members and kind `data` (or `code` for `png_read_info`); identical canonical report under manifest reversal. Local-only duplicate and one definition + unresolved reference are NOT strong collisions (§3.4). |
| **B3** | Wrong CRT: C archive measuring dynamic-CRT dependence (`/DEFAULTLIB:msvcrt` from `/MD`, `_RuntimeLibrary` mismatch, `__imp_` allocation-family refs) presented for `/MT` consumer; current zlib recipe defect corrected by F12-01A but the gate and measured requirement remain. | **P** unchanged directives/allocator-group gate (§2.4/§3.1); reject naming package; Rust archives not judged by C flag rule. Not replaced by symbol inventory. |
| **B4** | Dependency cycle (`a → b → a` through source facades; native `[dependencies]` already rejected by `project.rs`). | **L (plan)** unchanged: full package path reported before staging/linking; no artifact. |
| **B5** | Wrong target: (i) descriptor target ≠ host triple; (ii) descriptor claims host triple but measured COFF/ELF machine ≠ x86-64 (digest recomputed to match). Inventory records format/target/machine; machine mismatch is parsed and rejected, unparseable machine is inconclusive. | **L** unchanged for (i) (existing E2024); **P** unchanged for (ii) measured machine reject. |
| **B6** | Post-validation tamper: artifact byte flipped after load, before link; descriptor+artifact tampered together caught only at D by record comparison. | **K** unchanged: re-read/re-digest rejects before linker, temps cleaned, no exe; D record comparison remains stated limit. Inventory/digests do not replace integrity or provenance. |
| **B7** | Path escape: `artifact.path` `../outside.a`, absolute/drive spelling or symlink/junction escaping package; likewise escaping descriptor path. Archive member names are never extracted to host paths; malformed/absolute/parent member spelling in inventory is inconclusive, not a path read. | **L** unchanged E2024 canonical containment/regular-file rejection; no bytes outside read. |
| **B8** | Missing notice: package directory without §4 notices (e.g. libpng/zlib `LICENSE`, `ureq` notices). | **D** unchanged distribution reject naming package/missing notice ID; inventory/symbol records never certify notices. |

### 5.3 Notices, licences, provenance and integrity (distinct)

Per portability §4, the descriptor SHA-256 and link-time re-digest prove
archive bytes have not changed since the packager recorded them; the
dependency record proves origin/version/how measured; neither substitutes for
the other. Licences/notices are recorded separately by name and digest and
must ship in the consumer package directory (B8); currently `png`/`zlib`
recipes only verify licence bytes inside the preparation workdir, and
`http_body` ships no `ureq` notices (traced recipe limitation, not fixed here).
Canonical inventory records contain provenance/toolchain/digests and symbol
facts, never a claim that notices exist or that a digest proves provenance.
No B8 relaxation is introduced.

## 6. Clean offline consumer trace (execution.md)

For A1/A2/A3 pass and A4 controls, the future qualification slice must trace
the consumer per [`execution.md`](execution.md) "Remote validation recipes"
and F12.md:

1. **Explicit preparation only:** the future packager step builds archives,
   runs §3.0 measurements/inventory/§4 record, and produces a package
   directory containing only the descriptor, final archive and manifest (plus
   required B8 notice files once D exists). Remove the entire preparation
   workdir and provider sources/headers/build files/Cargo trees. No
   preparation code runs in the consumer.
2. **Consumer environment:** retain only tools needed to link (`cc`/`cl` and
   their required internal link components) for `yom check`/`build`/run;
   remove provider source trees; block network egress (the only permitted
   network is a test-owned loopback listener for `http_body`'s documented
   runtime HTTP effect where the fixture exercises it; zero network during
   `yom check`/`build` and zero proxy/external connections); place failing
   invocation recorders on `PATH` for Cargo and provider/build tools
   (`cargo`, `rustc`, `ar`, `lib`, `make`, `cmake`, `nmake`, provider
   preparation scripts) without shadowing the authorized host link driver.
   Record every recorder marker/counter and require **zero invocations**;
   any non-empty marker or generated build artifact fails the case.
3. **Operations/assertions:** for each combination and both manifest orders,
   run `yom check main.yom`, `yom build main.yom -o consumer` (with the
   target executable spelling), then the produced binary; require exit 0,
   expected per-package stdout (e.g. png/zlib/http/bytecount reference
   outputs retained), zero live-allocation delta per package, zero
   preparation/recorder invocations, no staged/temp leftovers and no network
   beyond the documented loopback effect. For A3's reject branch, prepare
   must fail before any link and produce no consumer artifact; it must not
   reach `yom build`/linker. No provider code executes during `check`/`build`.
4. **No execution claimed here:** this design ran no command, built no
   archive and executed no consumer. "Pass" above is a future measured
   obligation, not an observed result.

## 7. Future inspection commands and tool-version pins

### 7.1 Linux target (`x86_64-unknown-linux-gnu`, ELF)

Future explicit preparation invokes, against the final archive bytes:

```text
ar t ARCHIVE
# per member object (extracted read-only by stored member index with the pinned
# tool; duplicate names must be index-addressed or the run is inconclusive):
readelf -hW MEMBER_OBJECT
readelf -SW MEMBER_OBJECT
readelf -sW MEMBER_OBJECT
readelf -gW MEMBER_OBJECT                 # SHT_GROUP / GRP_COMDAT groups
nm -g ARCHIVE                             # cross-check only; canonical facts from readelf
```

Version identity recorded for every run (exact full stdout, paths, versions):
`cc --version`, `ar --version`, `readelf --version`, `nm --version`,
`ld --version`, `python3 --version`, and `rustc --version --verbose` /
`cargo --version` when R1/R2 archives are measured. If `readelf` is absent,
fails, or cannot enumerate a member/group/symbol field required by §3, the
run is **inconclusive**; there is no fallback to `nm` guesses.

### 7.2 Windows target (`x86_64-pc-windows-msvc`, COFF)

Future explicit preparation invokes, against the final archive bytes:

```text
lib /NOLOGO /LIST ARCHIVE
dumpbin /NOLOGO /HEADERS ARCHIVE
dumpbin /NOLOGO /SYMBOLS ARCHIVE
dumpbin /NOLOGO /DIRECTIVES ARCHIVE        # B3 directive evidence (per-object
                                          # validation remains the existing rule)
```

For raw COFF classification records not exposed unambiguously by `dumpbin`
(COMDAT selection/associate aux, weak-external TagIndex/search bits, common
size, exact symbol order), the future implementation must read the COFF member
bytes with the pinned tool/reader and cross-check `dumpbin /SYMBOLS` and
`/HEADERS`; if the pinned tool cannot supply a required field, the run is
**inconclusive** (no guessed classification). Version identity recorded:
`cl.exe` banner and `cl.exe /Bv`, `lib.exe` version output, `link.exe` version
output, `dumpbin.exe` version/path, `vswhere` installation path,
`VCToolsVersion`, `WindowsSDKVersion`, exact paths and SHA-256 of the host
tools, `python --version`, and for R1/R2 `rustc --version --verbose` /
`cargo --version` (host and target). `lib /NOLOGO /EXTRACT:` or an equivalent
pinned index-aware extraction must disambiguate duplicate member names; if it
cannot, inconclusive.

### 7.3 Missing pins are blockers (current base `91cb6aa`)

No exact producer/inspector version pin exists today for:

- MSVC `cl`, `lib`, `link`, `dumpbin` and the Windows SDK/toolset (workflows
  pin only `windows-2025` runner label and discover tools; `VCToolsVersion`
  is not pinned or asserted in the recipes);
- Linux `cc`, `ar`, `nm`, `readelf`, `ld` (workflows pin only
  `ubuntu-24.04`; `readelf` is not currently invoked by the recipes);
- Rust `rustc`/`cargo` (portability §2.3 already records this gap; lockfile
  pins crates, not compiler; `bytecount` uses direct `rustc`);
- Python interpreter version in the preparation commands (workflows select
  3.11, scripts do not record the exact version).

Until a future approved slice records exact version outputs and reproduces
the §3.0 measurements on each host, these omissions are **explicit blockers**:
no archive may be claimed to pass §3.0/§3.2/A1–A4. The commands above are the
required inspection surface; the missing pins are not filled here.

## 8. Remaining unsupported cases, gaps and risks

- No measured archive inventory, directive set, system-library list, baseline
  `R/S/X_L`, Rust note record or A3 outcome exists yet; this document makes no
  measurement claim and does not reopen any B2/B3/B4 relaxation.
- ELF/COFF classes outside the §3 tables (TLS, `SHN_ABS`, `SHN_XINDEX`, GNU
  unique/ifunc, bigobj, bitcode/LTCG, thin/import archives, legacy linkonce,
  unallowlisted COFF storage classes/malformed aux, ambiguous symbol types or
  section flags) are intentionally **inconclusive/unsupported**, blocking
  acceptance until explicitly specified with measured fixtures.
- Weak undefined/COFF weak-external references stay subject to the unchanged
  closure rule; no weak-cleanup/coalescing exception is inferred. Their exact
  measured presence in Rust/C archives remains unknown.
- Tool parsing is the main future risk: `dumpbin` text output may not expose
  every COFF auxiliary detail; the future slice must prove its parser/reader
  on positive/negative fixtures (including COMDAT and weak-external) and fail
  inconclusive otherwise. Linux `readelf`/`ar` behavior on duplicate member
  names must be exercised; no local build/test was run for this design.
- Manifest-order independence is a construction property of the set algebra +
  canonical sort, not a measured claim until A2/A3 are run in both orders.
- Notices/provenance remain separate unfinished gates (B8; http_body notices
  absent; zlib/png licence verification only in prep workdir).
- `/MT` recipe correction F12-01A is landed in base `91cb6aa`; it is not A1
  evidence and does not replace §3.0 directives/inventory measurement.

## 9. Handoff record (execution.md format)

```text
ID / parent / base / target branch / prerequisites and approval references:
  F12-03 / F12 step 3 (archive symbol inventory half) / base 91cb6aa; Alpha 5
  81ebe5b context only; worktree ../Yom-yni-f12 branch ni/f12-03 / P3 and
  prerequisites F12-01 + F12-01A confirmed; order review ACCEPT 643f74c
  (prior 1361df2 CHANGES_REQUESTED B2/B3/B4 reflected in revised order);
  F12-01 design ACCEPT 1e0c8df; F12-01A accepted at 4d6cc12.
Rule being restored / smallest failing program / expected before and after:
  Rule: per-target archive member facts (global definitions/references,
  binding, visibility, format, local counts) determine collision/closure
  independently of manifest/link order. Smallest failing example: left/right
  external strong data z_errmsg (and duplicate code png_read_info). Before:
  declared-export check can miss private definitions and link order can mask/
  select them. After: preparation rejects before link naming both owners/
  members/kind in both manifest orders, byte-identical canonical report;
  local-only duplicate and definition+reference are not collisions.
Inputs / exact output types and bytes / modes / effects / destruction owner:
  Pinned 91cb6aa recipes/inputs + final archive bytes + measured R/S/X_L/
  rustc note; output canonical UTF-8 JSON inventory/conflict records sorted
  §2.3 (or preparation reject/inconclusive); explicit packager preparation
  only, read-only inspection, no provider execution; temp workdir/prep
  removed on normal and error exits (abort not guaranteed); consumer unchanged.
Approved decisions / file allowlist / forbidden changes / dependent callers:
  Design only in planning/native/foundation/archive-symbols.md; portability.md
  §§3-5 authoritative; no provider/linker/ABI/schema/driver/CI/skill edits,
  no symbol rewriting, implicit prep or order resolution; future preparation
  slice and F12-04/A1-A4/B1-B8 consumers depend on this record format.
Case ID → fixture → command → expected exit, output, diagnostic, counters:
  12a A1/A2: png+zlib+http both orders -> future rbuild/python prep + clean
  yom check/build/run; exit 0, exact stdout/live delta 0, recorders 0;
  A3: http+bytecount both orders -> deterministic run exit 0 or prep reject
  before link naming every colliding symbol + both owners; A4 single controls
  preserved. 12b B1/B2 external code/data collisions reject with both owners;
  local-only/reference boundaries pass symbol check; B3-B8 unchanged
  (B3 measured CRT, B4 cycle, B5 target/machine, B6 tamper, B7 path, B8
  notice). Full command/outcome map §5, §6, §7; no command run here.
Observed result → evidence URL, job, SHA, platform, toolchain and logs:
  None — independent document review only; no build/test/measurement. Historical
  F12-01A recipe correction: commit 4d6cc12, Actions run 52917928839 (not A1
  evidence, no archive inventory). No new URLs/job IDs/toolchain pins claimed.
Compatibility delta / performance comparison / remaining unsupported cases:
  None / none claimed and no performance claim; unsupported cases §8,
  missing tool pins §7.3 block §3.0 passes; A3 outcome unmeasured/open;
  no runtime/semantic compatibility delta.
Rollback commit or switch point / reviewer / verdict / Lead gate:
  Withdraw only planning/native/foundation/archive-symbols.md; independent
  document review pending; Lead gate pending; no stage or commit performed.
```

## 10. Desk-review mapping

Authority and layers §1/§5.3; identity/digest/dedup/tie breaks §2.1–2.4
(including `http_body` `Cargo.toml`/`Cargo.lock`, target/machine and digest);
ELF/COFF per-member classification and positive/negative records §3.1–3.5
(locals count only, unresolved not definitions, weak/common/COMDAT/strong,
COFF weak-external distinct, inconclusive precedence); §3.2 set algebra and
measured-need restriction §2.2/§4; actual link order kept separate §2.1/§4;
12a A1–A4 and 12b B1–B8 mapped unchanged §1.3/§5; offline consumer trace §6;
future commands and missing pins §7; risks/coverage §8; handoff record §9.
No relaxation of portability §3.2(2), no invented measurement and no execution
claim.
