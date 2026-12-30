# YNI authoring skill usability report (PNG-01)

Independent evaluation by the PNG package author, who had no contact
with the Yom compiler authors during this work. Entries are appended as
the work proceeds; the final version accompanies the
implementation-review submission. "Defect" = a place where following
the skill as written fails, misleads, or cannot be completed.
"Improvement" = optional polish that would have saved time.

## Instructions that were sufficient

- SKILL.md §1 decision tree worked: schema 3 selection (ADR-038),
  "stop on unbounded/retained/handle" correctly forced the dimensions
  problem into the open instead of an invented ABI.
- mapping.md field list forced the right questions (ownership, cleanup,
  error map, oracle) and its worked zlib mapping was directly reusable
  for provider shape, error codes and the `provider.h` name-mapping
  trick.
- qualification.md preparation steps 2-5 (generate twice and diff,
  compile one adapter, merge generated exports with target/digest,
  delete the build tree, archive-only consumer) were executable as
  written for the native layer.
- The deterministic generator (native-lab/sdk/yni/generate.py) was
  sufficient unchanged for a 3-export C package, including a
  3-argument profile (`buffer,int,int`) that neither worked example
  exercises.
- The zlib reference (YNI-05) answered most C-provider questions:
  strict prototypes, sentinel handling, `/W4 /w14255 /WX` vs
  `-Wall -Wextra -Werror`, archive assembly, descriptor merging.

## Missing, ambiguous or wrong instructions (defects)

- D1 (ambiguity, qualification.md §"Run the references"): the guide
  says to add the new package to the shared `ni-compiler.yml` trigger
  and both host step lists, but the assignment forbids modifying
  shared CI without Lead approval and that workflow only triggers on
  branches `ni/phase4`, `ni/http-package`, `ni/yni`. An isolated author
  cannot satisfy both; the skill gives no branch-scoped-workflow
  fallback. (Worked around with a new dedicated workflow; see gap G3.)
- D2 (missing, SKILL.md §1 / ADR-038): nothing in the skill or SDK
  README addresses operations that need *two* outputs (pixels +
  dimensions). Schema 3's single-buffer result is stated, but the
  composed workaround (schema-3 dimensions buffer + Yom wrapper
  package importing a native package, ADR-034 transitive imports) is
  nowhere documented; it had to be assembled from ADR-034 line
  "Transitive Yom source modules may import native packages" plus the
  local-package manifest rules in examples/restock. A new author
  cannot discover this path from the skill alone.
- D3 (missing): no guidance on composing a second native package
  *inside* the same process (symbol collisions between archives). The
  zlib YNI-05 mapping never mentions that its unprefixed symbols
  constrain any future libpng integration. zlib's own `-DZ_PREFIX`
  switch (zconf.h) solved it, but that required reading zlib and
  libpng build documentation outside the skill.
- D4 (ambiguity, SKILL.md §1 "Stop for a ... callback"): libpng's
  normal in-memory use is callback-based (read/write function
  pointers inside the provider). The skill does not distinguish
  provider-internal callbacks (safe, never cross YNI) from YNI-visible
  callbacks (unsupported), so a literal reading forbids the canonical
  libpng integration pattern.
- D5 (missing): which rbuild configuration an isolated YNI author
  should use is unclear. planning/native-integration.md describes a
  `native-lab/.rbuild.json` replacement ritual for the NI-01 track
  (project YomNI04), while YNI-05/YNI-06 evidence used the root
  `.rbuild.json` (project Yom). The skill only says "inspect
  rbuild --print-config ... in the assigned isolated staging project"
  without naming which config the qualification commands expect.

- D6 (missing, mapping.md/qualification.md): the independent interface
  review found that the first PNG proposal missed (a) mandatory
  interlace pass handling in libpng's sequential API and (b) that
  pre-IDAT ancillary-chunk decompression allocations happen before
  any provider-side cap. Neither the mapping worksheet nor the
  qualification checklist prompts for a hostile-input allocation
  audit or for upstream "semantic trap" reading (transfer functions
  that must be called in a precise sequence). Both had to be fixed
  from upstream source. Recommend two worksheet fields: "Allocation
  sites reachable before provider checks (audit pinned source)" and
  "Upstream sequence/semantics traps checked against pinned headers".
- D7 (ambiguity, qualification.md independent-review checklist): the
  checklist asks to exercise "wrong capacities" and sentinel cases
  but, for a format library, the load-bearing negatives are
  precedence pairs (over-capacity + corrupt payload; invalid
  dimensions + length mismatch). The zlib/YNI-05 precedent does test
  precedence; the skill text does not generalise it. Recommend
  stating the precedence-pair requirement explicitly.

- D8 (missing constraint, SKILL.md §1): see L6. The skill implies a
  Yom-side wrapper/composition layer is available ("Keep generics
  and traits on the Yom side"); in fact source packages cannot
  export native Result shapes or user aggregates, so composition
  must happen inside the native provider or not at all. The spike
  that proved this cost three remote jobs; the skill should state
  the canonical-shape restriction up front.

- D9 (author error caught by fixture, skill-relevant): the first
  proposal asserted a chunk-policy deviation from a partial reading
  of png_handle_unknown (missed its final unhandled-critical
  check). Two review rounds debated ratifying a policy that does
  not exist. Skill implication: mapping.md's "verify against pinned
  declarations" should explicitly include terminal checks at the
  end of upstream dispatch functions, not only entry-point
  semantics. Fixtures, here, were the correction mechanism.

- D10 (misleading precedent, qualification.md recipe): the guide's
  MSVC recipe follows the zlib archive's `/MD`, but the Yom consumer
  links `/MT` (crates/yom-driver/src/linker.rs). zlib's small CRT
  surface links either way; libpng's (stdio, modf, gmtime, atof,
  strerror) left 7 unresolved `__imp_` externals in the Windows
  consumer link (CI run 52850776799) while the raw probe linked
  fine. The png archive compiles `/MT` on Windows. The skill
  should state the consumer's runtime model and warn that probe
  linkage does not prove consumer linkage.

- D11 (environment hazard, AGENTS/skill silent): the default rbuild
  profile syncs every worktree to the SAME remote source dir and
  target volume. A concurrent sync from another worktree (dx/alpha5
  trait work) overwrote sources mid-job and produced phantom
  compile errors referencing code that does not exist at this
  branch's commit (job 3563e6a15a87). Fresh CI builds are the
  unaffected oracle. Authors should either use a per-worktree
  rbuild project (the native-lab/.rbuild.json pattern) for
  qualification runs or treat mixed-source failures accordingly.

## Decisions that required reading beyond the skill

- libpng API selection (low-level vs simplified): required png.h
  1.6.59 text stating the simplified API premultiplies alpha; the
  skill's "thin mapping" advice does not cover semantic traps inside
  the upstream API itself.
- libpng build configuration: copying `scripts/pnglibconf.h.prebuilt`
  verbatim and the 15-object list comes from upstream INSTALL /
  scripts/makefile.std, not from any Yom document.
- Yom numeric rules: `buffer_get` returns `u8` and Yom has no implicit
  u8->int widening (docs/TYPE_SYSTEM.md "No implicit conversions
  except contextual literal typing"). The wrapper therefore widens
  bytes with a pure-Yom u8-counter loop. Discovering there is *no*
  conversion builtin required reading compiler docs/tests; the skill
  examples (zlib.yom) only ever compare `buffer_get` results with
  literals, which hides the problem.
- Struct-in-Result across packages: precedent had to be found in
  bundled stdlib usage rather than the skill (assumption A4 in
  INTERFACE.md).

## Manual steps and automation opportunities

- Deterministic generation is already automated and byte-compared;
  extending `check.py` generation-twice comparison to every new
  package's own check (as done here) is manual copy-work from the
  zlib reference - a shared harness helper would remove it.
- Upstream tarball download + digest verify + selective extraction is
  hand-copied per package (zlib check.py pattern). A common
  "pinned upstream" helper in the SDK would help.
- PNG fixture construction (chunk/CRC/IDAT builder) is necessarily
  package-specific test code; no change suggested.
- Merging `native.json` (generated exports + target + digest) is
  ~15 lines copied per package; could be a generator subcommand, but
  the manual merge also forces the author to look at the descriptor,
  which has review value.

## Limitations belonging to YNI, not libpng

- L1: one owned buffer (or one int) per export; no multi-value results,
  so `decode -> (pixels, width, height)` cannot be one native call.
  The wrapper workaround was spike-disproved (L6); v3 ships an
  8-byte dimensions buffer instead. (Gap G1: candidate ADR for
  struct/tuple results or schema-4 multi-output.)
- L2: schema 2 cannot accept `buffer` inputs, so there is no scalar
  `width(buffer) -> int` native export to pair with schema 3; schemas
  cannot be mixed in one descriptor (ADR-038). Round-3 review proved
  by exhaustion over schema 3 that no scalar width channel exists
  within spec (length-as-value and header-prefixed decode rejected
  with reasons).
- L3: capacity is a fixed schema constant (16 MiB max) allocated and
  zero-initialized per call by the runtime. `dimensions` declares 8
  bytes but `decode`/`encode` calls always pay 16 MiB scratch. This is
  ADR-038's documented trade-off, felt concretely here.
- L4: no way for a package to declare/verify the *contents* of its
  archive (ADR-036: matching declarations cannot prove archive
  contents). The `png_*` symbol namespace is therefore collision-free
  only by convention (gap G2).
- L6 (spike-proven, jobs d916f2e2ac8e/cb85f1d1f2c1): a Yom SOURCE
  package cannot re-export native-style signatures across a module
  boundary. canonical_external_signature
  (crates/yom-driver/src/pipeline.rs:1814-1909) admits only
  primitives, Option[int|string], and catalog Result shapes whose
  error type is a compiler enum (InputError, FileError, EnvError,
  ProcessError, JsonError); user structs have no canonical form
  (crates/yom-types/src/check.rs canonical_type_of, Type::Struct
  => None). So `Result[buffer,int]`, `Result[int,int]` and any
  user-struct result from a wrapper module all fail with E2024,
  while the identical signatures on a NATIVE package work (the
  descriptor path constructs them directly, ADR-034). The skill's
  advice to "keep generics and traits on the Yom side" (SKILL.md)
  never warns that Yom-side packaging cannot wrap native exports
  at all today. This is the single most likely trap for the next
  author; it belongs in SKILL.md §1 as a hard constraint with the
  native-package-only consequence. (Defect D8.)
- L5 (spike-proven, job 20261230T214634Z-d7e51d14210f): invariant
  expressions reject builtin calls (E2020) and checked predicate
  helpers accept only int/bool parameters with comparison-only
  bodies (CONTRACTS.md). A wrapper struct therefore cannot carry
  `buffer_len(pixels) == width*height*4` as an invariant; the
  property is enforced procedurally in decode/encode instead. This
  is a Yom language limitation encountered through YNI packaging,
  not a libpng issue. Skill implication: mapping.md's Contracts
  paragraph should warn that length invariants over buffers are
  inexpressible today.

## Ordinary Yom API naturalness

Final (v3, after spike): `png.decode(data) -> Result[buffer,int]`
and `png.encode(pixels, w, h) -> Result[buffer,int]` match the
target illustrative API exactly and read identically to the
qualified zlib package. The one wart is `png.dimensions` returning
an 8-byte LE buffer: its type does not say "width and height", and
every app needs the ~15-line unpack helper (canonical copy shipped
in main.yom/README). Round-3 review judged this the maximal
idiomatic API reachable without compiler changes, and the
alternatives (decimal string, length-as-value, header-prefixed
decode, halting for a compiler feature) strictly worse. The
byte-layout knowledge leaking into apps is a real cost against
"keep library-specific behavior inside the package" - recorded
honestly as gaps G1/G7 rather than papered over.

## Reproducibility by another agent

Assessment after implementation: a fresh agent with only this
report, INTERFACE.md and check.py would still have needed three
things that cost remote jobs to discover here: (1) the canonical
cross-module signature restriction (D8/L6 - now documented in this
report, absent from the skill); (2) the Windows /MT-vs-/MD consumer
link interaction (D10); (3) that the rbuild remote source/target is
shared across worktrees, so concurrent syncs can mix sources
mid-job (observed once; the skill/AGENTS do not warn about it).
With D8/D10 folded into the skill and the shared-builder caveat
noted, the remaining path (interface -> spike -> provider ->
check.py -> dual-host CI) is fully scripted in this package and
was executed end-to-end (Linux rbuild job 2db22f34b836; Actions
run 52852668233 both hosts). Verdict: reproducible with the
documented pitfalls; not yet reproducible from the skill alone.

## Recommended improvements (ranked)

Defects (fix in skill/SDK docs):
1. State the canonical-shape restriction (L6/D8) and the resulting
   single-package-only consequence; document the 8-byte dimensions
   pattern as the current multi-output workaround. [D2, L1, L6]
2. Add a "composing packages" note: survey archive symbols
   (`nm`/dumpbin), prefer upstream prefix switches (zlib `-DZ_PREFIX`,
   libpng prefix option), and test coexistence in one consumer. [D3]
3. Clarify callback wording: stop on callbacks *crossing* the YNI
   boundary; provider-internal callbacks are ordinary C. [D4]
4. Resolve the CI instruction conflict: either authorise
   branch-scoped workflows in the skill or route shared-workflow
   edits through the Lead explicitly. [D1]
5. Name the expected rbuild config for YNI qualification work. [D5]

Optional improvements:
6. A `std` widening path for u8->int (or documenting the counter
   idiom) - currently every binary-format package must reinvent it.
7. Shared check.py helpers (pinned download/verify, generate-twice,
   compile_archive) in the SDK to cut per-package boilerplate.
8. A worked multi-argument schema-3 example (encode-like
   `buffer,int,int`) next to zlib/http in the skill.

## Architectural gaps requiring Lead decisions

- G1: Multi-value native results (pixels + dimensions in one call).
- G2: Archive symbol-namespace policy for `png_*` (prefix now or on
  second use).
- G3: Folding this package into shared `ni-compiler.yml` (branch +
  paths + step) vs keeping the branch-scoped workflow.
- G4: (moot under v3 - no wrapper decode exists.)
- G5: Real distribution must bundle libpng + zlib license texts with
  the native package; decide where notices live for archive-only
  packages (currently: repository README only).
- G6 (from interface re-review condition C9): CLOSED BY EVIDENCE
  during implementation. The proposal assumed libpng's
  PNG_HANDLE_CHUNK_NEVER discards unknown critical chunks; the
  fixture proved png_handle_unknown rejects them (Err(1)). No
  semantic deviation exists to ratify. Lesson recorded as D9.
- G7 (round-3 review): extend canonical_external_signature to admit
  Result[T,int] and/or user aggregate types in source-package
  exports, so Yom wrapper packages can re-export native results
  (spike evidence L6). Compiler work for the Lead to dispatch;
  importer-side materialisation is the known cost
  (pipeline.rs:1810-1813 comment).

(No architectural gaps were found in libpng itself for the target
operations; the low-level API covers decode-to-RGBA8 and
encode-from-RGBA8 with bounded memory.)
