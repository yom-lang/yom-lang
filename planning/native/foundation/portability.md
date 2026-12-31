# F12-01 · CRT and multi-archive qualification design (lane E)

**Status: design proposal for independent desk review. No flags changed, no
archive built or published, no schema amended.** This slice specifies what a
later implementation must measure and enforce; it does not implement it.

```text
ID / parent / base: F12-01 / F12 (steps 1 and 3, inventory half) / task base
  62c56ff, Alpha 5 1918f5d; recipes read at ni/yni e54c463
Rule being restored: multi-archive compatibility is a property of measured
  objects for a named target, never of a recipe flag string or of one
  successful link in one manifest order
Inputs: native-lab/{png,zlib,http_body,bytecount}/check.py,
  native-lab/http_body/{Cargo.toml,Cargo.lock,src/*},
  native-lab/bytecount/provider.rs, native-lab/sdk/yni/generate.py,
  crates/yom-driver/src/{native,linker}.rs,
  .agents/skills/yom-yni/qualification.md
Outputs: this document only (allowed file). Acceptance vectors 12a/12b are
  mapped to gates below for the follow-on implementation slices.
Rollback: withdraw this design before any flag change (F12-01.json).
```

Specifications: [execution rules](execution.md), [F12](F12.md),
[ADR-034](../../../docs/ADR-034.md) (descriptor, digest, staging),
[ADR-035](../../../docs/ADR-035.md) (`system_libraries`),
[ADR-036](../../../docs/ADR-036.md) (declared-symbol uniqueness),
[ADR-037](../../../docs/ADR-037.md), [ADR-038](../../../docs/ADR-038.md)
(no provider allocation crosses the boundary).

## 1. Three evidence layers — never conflated

| Layer | What it is | Examples today | Evidentiary value |
|---|---|---|---|
| **A. Recipe flags** | Intent recorded in `check.py`, `Cargo.toml`, the skill guide | zlib Windows `/MD`; PNG Windows `/MT`; `panic = "abort"`; skill says MSVC `/MD` | A claim by the packager. May be stale, wrong, or describe a probe link instead of the Yom consumer link. Never sufficient. |
| **B. Expected directives** | What a correct archive for this target *should* contain | COFF machine `AMD64`; static-CRT `/DEFAULTLIB` set; ELF `ET_REL` x86-64 | The norm the measurement is compared against. Fixed by §2 policy per target and package class. |
| **C. Measured objects** | Per-member facts extracted from the final `.lib`/`.a` bytes | `dumpbin /directives /symbols`, `nm -g`, member list, recorded symbol sets | The only layer that can pass or fail the preparation gate. Recorded in the dependency record (§4). |

Two failure modes this separation exists to prevent, both already observed:

- **Flag satisfied, consumer link failed.** PNG built `/MD` linked in its own
  probe but left unresolved `__imp_` CRT imports in the `/MT` Yom consumer
  (CI run 52850776799, recorded in `native-lab/png/check.py` `compile_archive`).
  The probe link matched the recipe; the consumer link did not.
- **Link succeeded, property unproven.** Standalone zlib's recipe still says
  `/MD` on Windows and its probe link passes no `/MT`
  (`native-lab/zlib/check.py:71,75`), yet the PNG qualification run
  [52858371823](https://github.com/yom-lang/yom-lang/actions/runs/52858371823)
  (success, `ni/png-libpng` workflow, 2 jobs, `0395d4e`) built a Yom consumer
  linking PNG (`/MT`) together with standalone zlib and ran it on both hosts.
  That run contains no per-object directive or import evidence explaining
  *why* the `/MD` archive linked — which CRT the final executable actually
  uses for zlib's allocations is unmeasured. Success here must not be read
  as “`/MD` is compatible”; §2 fixes the policy and §6 lists the gap.

## 2. Target policy (normative for follow-on slices)

### 2.1 Consumer baseline (already implemented, not redesigned here)

- Yom runtime archive: `/MT` on MSVC (`crates/yom-runtime/build.rs`),
  `cc`/`ar` on Linux.
- Consumer link (`crates/yom-driver/src/linker.rs` `linker_args`): Windows
  `cl /MT … /MACHINE:X64 /ENTRY:wmainCRTStartup`, staged native artifacts
  after the runtime archive, then declared `<name>.lib` system libraries
  before `/link`. Linux: `cc -o <out> <obj> <runtime.a> <staged natives…>
  -l<name>…`. No `/LIBPATH`, `-L`, arbitrary flags, or environment injection
  is ever added (ADR-034/035).
- Descriptor `target` must equal the host triple, either
  `x86_64-pc-windows-msvc` or `x86_64-unknown-linux-gnu`
  (`crates/yom-driver/src/native.rs`). Both hosts are x86-64; no other
  architecture is in scope.

### 2.2 Windows C archives: static CRT (`/MT`)

C archives distributed for the Yom consumer **must** be built `/MT` and must
measure as such (§3): CRT references resolve to direct symbols of the one
static CRT; no `__imp_` reference to the dynamic CRT (`msvcrt`/UCRT DLL
imports) may remain to be explained by the consumer. Rationale: one CRT
instance, one heap owner, deterministic resolution independent of which
other archives are present. The PNG recipe already conforms; the zlib
recipe (`/MD`) and the skill guide's `/MD` instruction
(`.agents/skills/yom-yni/qualification.md` §3) **do not** — correcting them
is a separate, Lead-approved flag-change slice, out of scope here. Until
that slice lands, a preparation inventory conforming to this design would
reject the current zlib Windows archive at the preparation gate (§5, B3);
that is the intended, visible outcome, not a silent pass.

### 2.3 Rust archives: measured, never inferred from a C switch

No CRT flag is applied to, or inferred for, a Rust archive. Compatibility
is established only from measured objects:

- **Class R1 — `no_std` staticlib** (`native-lab/bytecount/provider.rs`:
  direct `rustc -C panic=abort`, custom abort panic handler, no std).
  Expected: no std runtime objects, no CRT default-library dependence
  beyond the C `abort` it references. Verified by measurement, not by the
  recipe comment.
- **Class R2 — std staticlib** (`native-lab/http_body`: Cargo `staticlib`,
  `panic = "abort"`, locked `ureq 3.6.1`, `default-features = false`).
  Expected directives and unresolved imports are whatever the recorded
  `rustc` actually emitted; the packager records the *final*
  `--print native-static-libs` note verbatim in the dependency record
  (today `check.py` already transforms it: last note wins, `-l`/`.lib`
  stripped, `/defaultlib:msvcrt` mapped to the bare name `msvcrt`,
  deduplicated, 1–64 valid bare names). The descriptor's
  `system_libraries` is the packager's declared link input derived from
  that measurement (ADR-035); the preparation gate (§3) cross-checks it
  against the measured unresolved set. A measured `/DEFAULTLIB:msvcrt`
  dependence in an R2 archive is neither auto-accepted by analogy with
  C `/MD` nor auto-rejected by analogy with §2.2: it is accepted only for
  the specific qualified package whose allocator boundary has been
  measured (§2.4), and recorded as a fact.

### 2.4 Allocator boundary

- Every allocation is released by the allocator instance that created it,
  inside the same archive, or it does not cross a boundary at all.
- Across the YNI boundary no provider allocation crosses (ADR-038): inputs
  are read-only for the call, the provider writes into caller scratch, and
  the compiler copies the valid prefix into its own allocation. A dangling
  cross-CRT free is therefore structurally impossible for conforming
  adapters; what remains is *internal* consistency — an archive whose
  objects allocate from one Windows CRT instance and free through another
  (e.g. static-CRT `malloc` symbols mixed with `__imp_free` DLL imports)
  is rejected at preparation, because the two heaps are distinct objects
  even when both resolve.
- The preparation inventory records, per archive, the allocator symbol
  group (`malloc/calloc/realloc/free/strdup`, Rust global-allocator entry
  points) and which owner class (§3) defines each. Mixed direct/`__imp_`
  forms for the same allocation family in one C archive = reject. For R2
  Rust archives the measured form is recorded and must be uniform within
  the archive and consistent with its declared `system_libraries`.

### 2.5 Panic and unwind

- C: no unwind crosses the adapter boundary; libpng's internal
  `setjmp`/`longjmp` stays inside C (full-stack instrumentation is F12
  step 4 / lane F, not this slice).
- Rust: `panic = "abort"` is required (SDK descriptions carry
  `"panic": "abort"`, validated by `generate.py`; `http_body` pins it in
  `Cargo.toml`; `bytecount` enforces it with a `compile_error!`).
  This is a recipe claim (layer A). The measured check (§3) lists
  panic/unwind-related symbols (e.g. `rust_eh_personality`,
  `__CxxFrameHandler*`, `_Unwind_*`, panic-runtime symbols) per archive;
  any symbol that would require unwinding through the `extern "C"`
  adapter is a preparation reject. Absence/presence per class is recorded,
  not assumed.

### 2.6 System libraries

Declared `system_libraries` (ADR-035: ≤64 unique bare names matching
`^[A-Za-z][A-Za-z0-9_]*$`, no paths/flags/search paths) must *explain*
measured unresolved references (§3): every unresolved symbol assigned to
the “declared system library” owner class must be covered by a declared
library, and every declared library must be used by some measured
unresolved reference or a recorded default-library directive — an
undeclared dependency (the historical Linux PNG `pow`/`floor` → `-lm`
case, now declared) and a stale declaration are both preparation rejects.
The driver already re-validates the spelling at load and again in the
linker (`collect_system_libraries`); this design adds the cross-check
against measured need, at preparation only. The consumer never discovers
libraries itself.

## 3. Preparation inventory: exact checks

Explicit preparation (packager run, never the consumer) inspects the
**final archive bytes** that will be shipped (i.e. after `lib`/`ar`, and
the exact bytes whose SHA-256 goes into the descriptor), per target, using
host tools already used by the recipes: `dumpbin` (Windows) or `nm`
(Linux), plus the archive member list (`lib /LIST` / `ar t`).

### 3.1 Per-member facts recorded

For every member object: machine/architecture (COFF header / ELF header),
`.drectve` default-library directives and `/DEFAULTLIB` list (Windows),
defined global symbols classified **code** vs **data** (by section:
`.text$…` vs `.data`/`.rdata`/`.bss`; ELF `T` vs `D`/`B`/`R`), undefined
external symbols, weak/COMDAT markers, and panic/allocator symbol groups
(§2.4–2.5). Local (non-global) symbols are recorded only as a count;
collisions are judged on globals, which is what linkers resolve.

### 3.2 Set algebra over one executable's archives

Let each package *i* in the consumer graph have global defined set *Gᵢ*
(code ∪ data), unresolved set *Uᵢ*, declared exports *Eᵢ* (descriptor),
and a member-level provenance map for every symbol. Let *R* be the Yom
runtime archive's defined set and *S* the toolchain-default CRT/libc set
for the target (measured baseline, §2.6). Checks, all **set operations —
commutative, therefore manifest-order independent by construction**:

1. **Descriptor truth:** *Eᵢ ⊆ Gᵢ*. A declared export absent from the
   measured archive is a preparation reject (pre-link form of the
   bytecount v2-only negative link).
2. **Private collisions:** for *i ≠ j*, *Gᵢ ∩ Gⱼ = ∅*. Code and data count
   equally. The sole exception is exact-identity deduplication (§4): the
   same package identity *and* artifact digest staged once. Weak/strong
   and COMDAT duplicates are not exceptions in this design; they are
   recorded and rejected like any other overlap (conservative; revisit
   only with measured evidence that a class needs them).
3. **Unresolved closure:** every *u ∈ Uᵢ* is explained by exactly one
   owner class: another package's *Gⱼ*, *R*, *S*, or a declared system
   library (§2.6). Unexplained symbols reject at preparation, naming the
   referencing package, member, and symbol. This moves today's
   linker-reported undefined references (e.g. PNG `/MD`'s `__imp_` set)
   to a deterministic pre-link gate with both owners named.
4. **No order exploitation:** because both linkers extract only needed
   archive members (and GNU `ld` extraction is order-sensitive), a
   collision that a given order happens to mask is still a reject.
   Preparation examines **all** members regardless of extraction.

On any reject the diagnostic names: symbol, kind (code/data/unresolved/
directive), and **both** owning packages with member names — e.g.
`` `z_errmsg` (data) defined by `png` (zutil.obj, embedded zlib 1.4) and
`zlib` (zutil.obj, zlib 1.4) ``. Link order is never the resolution
mechanism, and there is no symbol hijacking/renaming at consumer time.

### 3.3 Worked private-symbol cases (must be distinguished)

- **PNG's embedded zlib** is built `Z_PREFIX` (functions `inflate` →
  `z_inflate`, …) **plus** `-Dz_errmsg=png_z_errmsg`, because `Z_PREFIX`
  does not rename the `z_errmsg` *data* array
  (`native-lab/png/check.py` `compile_archive`, and its Linux `nm` audit
  already asserts no `[TU] inflate/deflate/…`, no `z_errmsg`, and
  `png_z_errmsg` present). Standalone zlib defines the unprefixed code
  symbols and the `z_errmsg` data symbol. Hence §3.2(2) passes for
  png+zlib only because *both* renames are present; either omission
  collides (§5 B1/B2).
- **`png_*`** remains public-to-linker: a second libpng copy with a
  different build/prefix collides on `png_*` code and data and is
  rejected unless one copy is renamed at its own preparation, recorded
  in its dependency record (§4). Coexistence is a preparation decision,
  never a consumer accident.
- **Declared exports** (`yni3_png_v1_decode`, …) are already checked for
  across-graph duplication at load (`modules.rs` inserts into
  `native_symbols` and rejects duplicates naming both owners). §3.2(2)
  extends the same rule from declared exports to *every* measured global
  — the gap the audit identified ("the graph checks declared exports,
  not every archive member").

## 4. Offline dependency record and link plan (distribution gate)

One record per target per distributed package, frozen at preparation,
stored **separately from the descriptor** (descriptor schemas 1–3 are
unchanged by this design; any driver consumption of the record needs its
own ADR). Fields:

- **Origin:** upstream name/version/source location and source-tarball
  SHA-256 (libpng 1.6.59 `86a3e4…`, zlib 1.4 `02dd15…` — already pinned
  and verified in the recipes), or crate name/version and lockfile digest
  (`ureq 3.6.1` et al. in `native-lab/http_body/Cargo.lock`), features
  (`default-features = false`, PNG SIMD options off, `ZLIB_CONST`).
- **Build:** compiler/toolchain identity, recipe flags (layer A, kept for
  provenance, never used as evidence), member list, measured machine,
  CRT class per §2, panic class per §2.5, allocator owner per §2.4.
- **Composition:** dependency IDs — the png package's internal edge to
  its embedded zlib 1.4 (prefixed identity, distinct from the standalone
  `zlib` package), declared `system_libraries`, exports *Eᵢ*, digests/
  hashes of the sorted private defined-symbol list and of the explained
  unresolved list, artifact SHA-256, descriptor SHA-256.
- **Notices:** licence/notice files (recorded by name and digest) that
  must ship **in the consumer package directory**. Today the recipes
  verify licence bytes only inside the preparation workdir (PNG asserts
  byte-equality against checked-in copies; the shipped package contains
  only archive + `native.json` + `yom.toml`), and `http_body` ships no
  `ureq` notices at all. §5 B8 makes the missing-notice case a
  distribution-gate reject.

**Integrity ≠ provenance.** The descriptor SHA-256 (checked at load and
re-checked on staged bytes at link, `linker.rs`) proves the bytes did not
change since the packager recorded them. The record proves where they
came from and how they were measured. Neither substitutes for the other;
tampering descriptor+artifact together passes today's load checks and is
caught only by record/digest comparison at distribution (§5 B6 note).

**Link plan.** Package identity for deduplication is
`(package, target, artifact SHA-256)`. The resolved graph (today: source
facades may depend on native packages; native packages may not declare
dependencies, `project.rs`) must be acyclic; diamonds collapse only on
exact identity; the same package name with a different digest rejects
naming both digests. The plan is a set (§3.2), so argv order at link time
— currently load order for staged natives and first-occurrence order for
deduplicated system libraries — cannot change the outcome; §5 A2/A3 test
both orders.

## 5. Fixture vectors 12a/12b mapped to gates

Gates: **P** preparation (new inventory in explicit packager step),
**L** load/validate (exists, E2024), **K** link (exists: re-digest, stage,
no search paths), **D** distribution (new: record + notices in package).
“Reject” always means: no executable produced, no linker invocation for
P/L/D failures, staged temps cleaned for K failures.

### 12a — combinations that must run (or reject explicitly)

| ID | Combination | Exact preparation checks | Expected outcome / gate |
|---|---|---|---|
| A1 | png + standalone zlib + http_body, manifest order png, zlib, http | §3.2 all pass: `png_*`/`z_*`/`png_z_errmsg` disjoint from standalone `inflate`/`deflate`/`compress`/`crc32`/`adler32`/`zlibVersion`/`z_errmsg`; unresolved closure assigns libm (png, Linux), `ws2_32`/`bcrypt`/`advapi32`/`msvcrt`-class (http, per measured note) to declared system libraries; Windows C archives measure `/MT` (§2.2 — requires the out-of-scope zlib recipe correction first, §2.2), Rust panic symbols abort-class (§2.5) | Runs on both hosts in clean offline consumer: provider sources removed, network blocked, failing Cargo/builder recorders on PATH, **zero preparation** (execution.md consumer rule). Existing per-package stdout and zero-live-delta assertions retained per package. |
| A2 | Same three, reversed manifest order (http, zlib, png) | Identical §3.2 sets (order-independent by construction); system-library set identical | Byte-identical outcome to A1 (same exit/stdout). Any order dependence = design failure, not a pass. |
| A3 | http_body (R2, std) + bytecount (R1, `no_std`) Rust staticlibs, both orders | §3.2(2) over both inventories including mangled std symbols, `rust_eh_personality`/panic-runtime symbols, allocator symbols; §2.5 abort-class for both | **Either** deterministic run in both orders, **or** explicit preparation reject naming every colliding symbol and both owners (`http`/`bytecount`), before any link. Which outcome holds is a measured fact for the implementation slice to record — this design does not prejudge it, and forbids resolving it by link order. |
| A4 | Each of png, zlib, http alone (regression baseline) | §3.2(1) exports ⊆ defined; closure vs *R*/*S*/declared libs | Unchanged existing qualifications pass on both hosts. |

### 12b — targeted rejections

| ID | Vector | Gate | Exact check → expected outcome |
|---|---|---|---|
| B1 | Private **code** collision: PNG built without `Z_PREFIX` + standalone zlib | P | `inflate`, `deflate`, `compress`, `crc32`, `adler32`, `zlibVersion` (code) in both *G* sets → reject naming `png` (embedded zlib member) and `zlib`. |
| B2 | Private **data** collision incl. `z_errmsg`: PNG with `Z_PREFIX` but without the `z_errmsg` rename + standalone zlib | P | `z_errmsg` (data) in both *G* sets → reject naming both owners and kind=data. This is the historically observed failure the current rename exists to prevent; data must be checked, not only functions. |
| B3 | Wrong CRT: C archive measuring dynamic-CRT dependence (`/DEFAULTLIB:msvcrt` from `/MD`, `_RuntimeLibrary` mismatch, `__imp_` allocation-family refs) presented for the `/MT` consumer | P | Directives + allocator-group measurement (§2.4, §3.1) → reject naming the package. Moves detection before the linker's unresolved-`__imp_` failure seen in run 52850776799. Rust archives are **not** judged by this flag rule (§2.3). |
| B4 | Dependency cycle (`a → b → a` through source facades; native packages declaring `[dependencies]` is already rejected by `project.rs`) | L (plan) | Cycle reported with the full package path, before staging/linking; no artifact. Existing module import-cycle detection is the precedent; the composition graph gets the same treatment. |
| B5 | Wrong target, two sub-cases: (i) descriptor `target` ≠ host triple; (ii) descriptor claims host triple but measured COFF/ELF machine is not x86-64 (digest recomputed to match) | L for (i) — existing E2024; P for (ii) — new | (i) rejects at load today. (ii) rejects at preparation on measured machine (§3.1); today it would slip through load (digest matches the descriptor's lie) to a linker error — named gap, §6. |
| B6 | Post-validation tamper: artifact byte flipped after load, before link | K | Existing: linker re-reads and re-digests staged source bytes (`linker.rs`), mismatch rejects before linker invocation, temps cleaned, no exe. Descriptor+artifact tampered together: caught only at D by record comparison (§4) — stated limit of K. |
| B7 | Path escape: `artifact.path` = `../outside.a`, absolute/drive spelling, or symlink/junction escaping the package; likewise escaping descriptor path | L | Existing canonical containment + regular-file checks (`native.rs` `resolve_artifact_path`, descriptor containment) reject as E2024 at the import span; no bytes read from outside. |
| B8 | Missing notice: package directory without the §4 notices (e.g. libpng/zlib `LICENSE`, `ureq` notices) | D (new) | Distribution reject naming package and missing notice ID, before the package is handed to a consumer. Load/link do not check this today. |

## 6. Unmeasured properties (explicit gaps — not claimed)

1. **No per-object directive/machine/import inventory exists today** for
   any shipped recipe. Windows PNG audit is substring presence
   (`dumpbin /symbols` contains `z_inflate`, `yni3_png_v1_decode`) with
   no negative checks; only the Linux audit asserts absence of bare zlib
   and `z_errmsg` symbols, without code/data classification of the rest
   and with no unresolved-reference audit on either host.
2. **The zlib `/MD` → `/MT` consumer success (run 52858371823) is
   unexplained**: no recorded evidence of zlib objects' directives,
   `__imp_` set, or which CRT the resulting executable uses for zlib
   allocations. It proves a link+run happened at `0395d4e` on both hosts
   for png+zlib; it does not prove CRT compatibility, and run
   52858371823's workflow scope does not include http co-linkage,
   reversed-order runs, or any inventory check.
3. **Rust archives:** the measured `native-static-libs` note is consumed
   but the verbatim tokens, `rustc` version, panic/unwind symbol census,
   and allocator symbol forms are nowhere recorded for http_body;
   bytecount's `no_std` claim is a recipe comment, unmeasured.
4. **http_body + bytecount co-linkage has never been attempted**; their
   symbol inventories are unknown, so A3's run-vs-reject outcome is open.
5. **Linux defaults are implicit**: nothing records which libc/libm
   symbols each archive expects, nor tests whether GNU `ld` extraction
   order masks a private collision (§3.2(4) exists because of this).
6. **Notices/provenance do not ship** (§4): licence bytes are verified
   only inside the preparation workdir; the consumer package has no
   record to check at D, and the driver reads no provenance today.
7. **Reproducibility** of archive bytes across toolchain versions is
   unmeasured (generator output is byte-compared in recipes; archive
   bytes are not claimed reproducible — skill guide already warns of
   this).

## 7. Follow-on slices this design enables (all out of scope here)

1. Preparation inventory tooling in the PNG/zlib/HTTP recipes emitting
   the §3.1 facts + §4 record; Windows audit extended to the Linux
   audit's absence checks plus code/data and unresolved classification.
2. Lead-approved flag alignment: zlib recipe and skill guide to `/MT`
   (§2.2), then re-qualification of zlib alone and png+zlib both hosts —
   with the §3 inventory attached as evidence, replacing inference from
   run 52858371823.
3. The A3 measurement (http+bytecount inventories) and its recorded
   run-or-reject verdict.
4. ADR + driver/distribution changes if the §4 record is to be read by
   the toolchain (B5(ii), B8); until then those gates live in the
   packager's explicit check, and consumer load/link guarantees remain
   exactly ADR-034/035's.

**Desk-review mapping:** layer distinction §1; architecture/runtime/
allocator/panic/libraries §2; provenance §4; private defined/unresolved
code-and-data checks §3; 12a §5 A1–A4 (both orders, clean offline
consumer, zero preparation); 12b §5 B1–B8 (incl. `z_errmsg`, both
collision owners named in B1/B2); unconditional prohibitions honoured —
no reliance on link order, no inference of Rust compatibility from C
flags (§2.3), no flag changes in this slice.
