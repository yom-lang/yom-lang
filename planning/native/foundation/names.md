# F08-01 · Public names, provider spelling, and editor query parity

Status: design matrix for lane D (F08 step 1 + F10 editor expectations).
Desk review only. This file freezes the *required* outcomes below; it does
not implement them, change a descriptor version, or rename any public API.
Production fixes belong to the owning F08/F10 implementation slices.

Bases traced:

- `62c56ff` (ni/yni native baseline): `crates/yom-lexer/src/token.rs`,
  `crates/yom-driver/src/{modules,editor,pipeline,native}.rs`,
  `crates/yom-driver/tests/{editor,project_modules,native_packages}.rs`,
  `native-lab/sdk/yni/{generate,check}.py`.
- `1918f5d` (Alpha 5): the same lexer/driver files. Within
  `token.rs`, the keyword-table delta is exactly three new hard keywords
  (§2); no broader lexer-equivalence claim is made — `lexer.rs` also
  differs between the bases (the `\0` string escape was removed), which
  is outside the keyword policy. Alpha 5 has no native packages, so the
  SDK/descriptor policy is defined once, against the integrated
  keyword table, and must hold identically on both branches after merge.

References: [F08](F08.md) step 1 and acceptance 08a,
[F10](F10.md) steps 1–3 and acceptance 10a–10c,
[execution rules](execution.md) (interface freeze before implementation).

## 1. The five name layers (keep them separate)

A native export name passes through five distinct namespaces. Agreement
between them is a validation obligation, not an assumption that one
string works everywhere.

| Layer | Example for public name `ok`, schema 2 | Governing rule |
|---|---|---|
| Public Yom name | `ok` in descriptor `exports` key; called as `pkg.ok(...)` | Yom lexer/parser: an `Identifier` token in qualifier-member position |
| Provider function (author-written) | C: `int32_t ok(...)`; Rust: `pub fn ok(...)` in crate `provider` | Valid identifier in **both** C and Rust, not a keyword in either |
| Link symbol (generated adapter export) | `yni_<package>_v1_ok` (schema 3: `yni3_...`) | Exact deterministic derivation, §4; schema 1 keeps `yom_<pkg>_v1_count` unchanged |
| Package name | `pkg` segment of the symbol; manifest `[package] name`; `import pkg` | Same policy as public names (callable, §3) plus equality with manifest |
| Editor synthetic names | `input`, `input2`, … for unnamed descriptor parameters | Positional placeholders until a versioned descriptor carries declaration names (§7) |

Two current drifts this design closes:

1. The SDK generator (`generate.py: identifier()`) rejects C/Rust keyword
   provider names but **accepts Yom hard keywords**, emitting adapters
   for exports no Yom program can call (`requires`, `test`, `import`, …).
   The descriptor reader (`native.rs: is_ascii_identifier`) accepts even
   more: only the shape `[a-z][a-z0-9_]*`, no keyword or reserved-prefix
   check at all. Generator, descriptor, and lexer therefore disagree on
   the same corpus.
2. Conversely, historically at `62c56ff` the descriptor and Yom both
   accept `trait` and `impl` as ordinary identifiers, but the Rust
   provider spelling is a Rust keyword, so a package the descriptor
   accepts cannot be implemented in Rust. Alpha 5 then makes all three
   of `trait`/`impl`/`extends` Yom hard keywords in the token table
   (§2.1); the future normative policy rejects all three, Yom reason
   first, on every branch (§2.2).

## 2. Hard Yom keywords: historical record vs future normative policy

`Keyword::lookup` in `token.rs` is the per-branch source of truth for
what lexes as `TokenKind::Keyword`. A public or package name that
lexes as a keyword can never appear after `import` or after a module
qualifier dot, so it is uncallable. The historical per-base tables and
the future normative rejection set are different statements and are
recorded separately so neither is misread as the other.

### 2.1 Historical observed policy (per base)

- At `62c56ff` the table has 28 words: `import pub fn test let var
  return assert if else while break continue and or not true false
  requires ensures invariant old struct enum mut self match case`.
  `trait`, `impl`, and `extends` lex as ordinary `Identifier` tokens
  there, and the observed downstream behaviour is: the descriptor
  reader accepts all three by shape, the SDK generator rejects
  `trait`/`impl` (Rust reserved set, §5) and accepts `extends`.
- At `1918f5d` the **token.rs keyword table** adds exactly three words
  (+12 lines, ADR-032 trait support): `trait`, `impl`, `extends` — 31
  total. This claim is limited to the keyword table in `token.rs`;
  `lexer.rs` differs in other respects between the bases (e.g. the
  `\0` escape removal noted at the top), which are not keyword policy
  and are not claimed here.

### 2.2 Future normative policy (this matrix, all branches)

**The 31-word integrated set is the rejection set for new native
names on every branch, checked first** — before shape-adjacent
provider checks (§5) and before any provider spelling is emitted —
**including `extends`, `impl`, and `trait`**. It applies to the
generator, the descriptor reader, and package names alike, and on a
standalone pre-merge branch the frozen corpus above, not the local
`Keyword::lookup` result alone, is the authority (so `extends` is
rejected with the Yom-keyword reason even where the local lexer still
tokenises it as an identifier). Rationale: a package authored against
the narrower historical table breaks the moment Alpha 5 merges, which
is exactly the legacy-incompatibility failure F08 step 1 requires to
be diagnosed explicitly instead of silently.

Fixtures must run against the integrated candidate to evidence the
Yom-keyword reason for `extends`/`trait`/`impl`; a `62c56ff`-only run
can evidence only the historical column (where `trait`/`impl` reject
for the Rust-provider reason and `extends` passes historically).

## 3. Contextual identifiers: callable, with stated positions

These lex as `Identifier` and are recognised by the parser only in a
specific position. In qualifier-member position (`pkg.<name>(...)`)
none of them is special, so each is a **callable** public name; several
are rejected anyway by the provider layer (§5), which must be reported
as the provider reason, never misreported as a Yom keyword.

| Name | Contextual position (parser) | Native public-name policy |
|---|---|---|
| `resource` | Declaration head only when followed by `Identifier :` (`parser.rs` `at_resource_declaration`); ordinary identifier elsewhere | Accept, subject to provider layer (passes) |
| `take` | Parameter mode only when followed by an identifier in a parameter list | Accept (passes provider layer) |
| `with` | Statement head of a `with` block when followed by an identifier | Accept (passes provider layer) |
| `move` | Call-argument modifier when followed by a name/`self` | Callable in member position, but **reject**: Rust keyword (§5) |
| `for` | Alpha 5 only: `impl <T> for <S>` head separator (identifier token) | Callable in member position, but **reject**: C keyword (§5) |
| `Result`, `Option` | Capitalised type/selector spellings in type position | Reject by shape: native names are `[a-z][a-z0-9_]*` |

Predeclared and fallback builtins (`print`, `clone`, `buffer_new`,
`buffer_push`, `buffer_get`, `buffer_len`, `string_len`, `alloc_count`,
`free_count`, `live_allocations`; fallback `len`, `to_string`,
`discard_result` — `yom-resolve/src/resolve.rs`) are identifiers, not
keywords. A *qualified* call `pkg.print(...)` resolves through the
external module and does not shadow the bare builtin, so builtin
spellings are **acceptable** public names (provider layer permitting).
Bare editor completions must still never offer native exports (§7).

## 4. Deterministic provider and symbol spelling

Derivation is a pure function of `(schema, package, public name)`,
sorted by public name, LF-terminated, with no host, clock, or random
input. Reordering JSON object keys (top level, `exports`, per-export
spec) must not change any output byte (§6); the `profile` array order
is semantic and is never reordered.

- Provider function spelling: the public name **verbatim**, in both C
  and Rust. This preserves every existing handwritten provider
  (`offset`, `text`, `count`, … in the SDK/`native_packages` fixtures).
  No silent renaming is permitted: the generator must never emit
  `requires_`, `match_`, `r#match`, or any escaped variant in place of
  a rejected name. If a future schema version wants escaped provider
  identifiers, it requires a new descriptor version with golden
  vectors and an explicit legacy diagnostic; that is out of scope here
  (F08 step 2 owns versioning).
- Link symbol: schema 2 `yni_<package>_v1_<name>`; schema 3
  `yni3_<package>_v1_<name>`; schema 1 unchanged
  (`yom_<middle>_v1_count`, usable only with the legacy
  `borrowed_bytes_to_int_v1` profile). Within one package the mapping
  is injective. Cross-package symbol collisions (e.g. package
  `a_v1_b` + name `c` vs package `a` + name `b_v1_c` — both derive
  `yni_a_v1_b_v1_c`) remain a loader-level duplicate-symbol rejection
  (`E2024`, both CLI and
  editor graph), exactly as the CLI loader does today; editor
  projection must apply the same check (§7).
- Generated-namespace protection: public and package names must not
  start with `yni_`, `yni3_`, or `yom_`, and must not match the stdint
  typedef pattern `u?int(_fast|_least)?[0-9]+_t` (this includes the
  explicitly reserved `intptr_t`, `uintptr_t`, `intmax_t`,
  `uintmax_t`). `uint32_t` is rejected for this reserved-typedef
  reason, **not** as a C/Rust provider keyword. Today only the
  generator enforces this; the descriptor
  reader must enforce the identical set so the two readers cannot
  drift again (one checked corpus, §6).
- Accepted boundary shapes (all layers agree): `ok`, `a1`, `ok_`,
  `a__b`, `int32` (no `_t` suffix; not a typedef), and the §3
  contextual names `resource`, `take`, `with`.
- Rejected boundary shapes, both stages, with the stated reason:
  empty; `_ok` (leading underscore); `Ok`, `OK` (uppercase); `1a`,
  `a-b`, `a b`, non-ASCII such as `café` (descriptor keys are bytes in
  JSON but the name policy is ASCII `[a-z][a-z0-9_]*`).

Provider names colliding with ordinary library functions (e.g. a C
provider function literally named `open`) are **not** renamed and not
this layer's concern: the author's own declaration/link error is the
diagnostic. Only keyword/prefix/typedef collisions are policy.

## 5. Provider keyword sets (C ∩ Rust)

A name is a usable provider spelling only if it is an identifier in
both languages. The generator's current `RESERVED` set in
`generate.py` is the starting corpus; the descriptor reader must adopt
the same corpus. Rejection reason must name the layer:

- **C keywords** (also mostly Yom/Rust identifiers): `auto break case
  char const continue default do double else enum extern float for
  goto if inline int long register restrict return short signed
  sizeof static struct switch typedef union unsigned void volatile
  while`. Reject reason: `C provider keyword`.
- **Rust keywords**: `as async await crate dyn false fn impl in let
  loop match mod move mut pub ref self super trait true type unsafe
  use where`, plus the reserved-for-future set `abstract become box
  final macro override priv typeof unsized virtual yield try`, plus
  `main`. Reject reason: `Rust provider keyword`.
- Overlaps with Yom hard keywords (`pub fn let if else while break
  continue return true false struct enum mut self match case trait
  impl`) report the **Yom** reason first (precedence in §6); the
  provider sets still matter for Yom-callable words such as `int`
  (C), `char` (C), `move` (Rust), `crate` (Rust), `type` (Rust),
  `loop` (Rust), `auto` (C), `main` (Rust-reserved).

The full Yom-hard set (§2) is checked **before** the provider sets at
both stages, so the 08a vectors `requires`, `test`, `import` report
the Yom-callable reason, matching the fixture wording.

## 6. Generator and descriptor policy (fixture 08a)

Both stages validate the complete name against §§2–5 before producing
anything, in this precedence order (first failure wins; export-name
failures iterate in sorted public-name order so key reordering cannot
change which error is reported):

1. JSON structure: duplicate/unknown/missing keys, wrong top-level
   shape, non-integer or unknown `schema`/`abi_major`.
2. Package identity: shape, §2–§5 policy, equality with the manifest
   `[package] name`; `target` equality with the host (CLI and editor
   share this for the queried host). Descriptor only: `artifact.path`
   spelling and containment (§7) — an escaping path is invalid
   metadata here, before any export is projected.
3. Per export, in sorted name order: name shape → Yom hard keyword →
   reserved prefix/typedef → C provider keyword → Rust provider
   keyword → symbol must equal the §4 derivation (schema 1: the
   legacy pattern) → profile/result/capacity validity for the schema.

Fixed outcomes:

| Vector | Generator (`generate.py`) | Descriptor/CLI (`native.rs` + loader) |
|---|---|---|
| `ok` plus §4 accepted shapes | Exit 0; `adapter.c`, `adapter.rs`, `exports.json` written; provider functions declared for C and Rust under the verbatim name; callable as `pkg.ok(...)` | `yom check` clean; native build/run executes the provider once per dynamic call |
| Each §2.2 normative hard keyword, **including** `requires`, `test`, `import`, `trait`, `impl`, `extends` (checked first, all branches) | Exit 1, stderr names the export and the Yom-keyword reason; **no files published** | `E2024` at the import span naming `exports.<name>` and the keyword; no module registered, no link input, build produces no artifact in an empty destination |
| Each §5 provider-only keyword (`int`, `char`, `move`, `crate`, `type`, `main`, …) | Exit 1 with the C- or Rust-provider reason; no files | Same `E2024` package-level rejection (one bad export invalidates the whole package, as today) |
| Reserved-prefix / typedef-pattern names (`yni_ok`, `yni3_ok`, `yom_ok`, `uint32_t`, `intptr_t`) | Exit 1, reserved-prefix/typedef reason (`uint32_t` is a typedef-pattern rejection, not a provider keyword) | Same rejection |
| Shape violations (`_ok`, `Ok`, `1a`, `a-b`, `café`, empty) | Exit 1, shape reason | Same rejection |
| Reordered keys (deep reversal of objects; profile arrays untouched) | All three output files **byte-identical** to the unreordered run (existing `check.py` generation property, extended to every 08a vector, accepted and rejected) | Identical projection and identical first-error outcome |
| Invalid input, destination absent / empty / holding a sentinel | Destination left exactly as found; no partial staging files (validate before `publish`) | No output artifact; package files unmodified by `check` |

Legacy incompatibility is explicit, never silently repaired. A
schema 1–3 descriptor written under the old regex-only reader that
contains e.g. `requires` must now fail at load with a message of the
form: *export `requires` is not a callable Yom name (keyword
`requires`); publish a new descriptor with a renamed export, a
regenerated provider symbol and provider function; no alias was
created*. The compiler must not invent `requires_`, must not accept
the call site by treating the keyword token as an identifier, and
must not strip the export. The migration path is a breaking,
author-visible rename under a new symbol; the old package continues
to work only on the old compiler. There are no such exports in the
current fixtures, so this is a forward-looking rejection rule, not a
breakage of shipped packages.

## 7. Editor projection (fixture family 10a–10c)

F10 splits two concerns the current CLI validator fuses:

- **Pure metadata projection** — parse the descriptor, apply §§2–6,
  and project each export to a signature. Used identically by CLI
  checking and by editor queries. It must record, for each export,
  the byte span of its key in the `native.json` file (plus the
  `artifact.path` value span), because the current CLI projection
  mints a virtual source file per export whose text is the link
  symbol (`__native_<pkg>_<name>_<i>` in `native.rs`); that span
  cannot serve editor definition lookup or CLI related spans, which
  must point at the real descriptor declaration (F10 step 2).
- **Artifact/link preparation** — digest, target enforcement beyond
  metadata equality, and linking; existence is reported separately
  (below). CLI `check`/`build`/`test` enforce all of it. One part of
  artifact handling is **metadata**, not link preparation: the
  `artifact.path` spelling and package containment checks in
  `native.rs` (`resolve_artifact_path`) run before any export is
  validated, so an escaping artifact path (relative escape,
  drive-prefixed/absolute spelling, or a symlink/junction resolving
  outside the package root) is **invalid metadata** in the pure
  projection too — no signature is projected (§10b). The pure parser
  replicates the spelling checks and, where the path exists, the
  canonical containment check, without opening or reading the artifact
  bytes; only a validly-spelled in-package path whose file is absent
  falls through to the availability state. Editor queries likewise
  enforce containment/trust for the descriptor and manifest, may stat
  (never open, hash, load, or execute) a validly-located artifact to
  report availability, and otherwise forward type facts without it.
  No binary loading to obtain type facts, ever.

Signature label format (one projection function, CLI-proven and
editor-rendered): `<name>(<params>) -> Result[<result>, int]`, params
in descriptor order as `<mode><param>: <type>` with the mode modifier
empty for `read` (source-declaration spelling, matching
`declared_signature`). Until a versioned descriptor carries names,
parameter names are the existing synthetic sequence `input`, `input2`,
…, and modes are those of the legacy profile (all `read` for schemas
1–3). Concrete legacy vector used below (the existing schema-2
`bytecount` fixture in `native_packages.rs:635-640`): package
`bytecount`, export `offset`, symbol `yni_bytecount_v1_offset`,
profile `["string", "int"]` (two parameters) projects to
`offset(input: string, input2: int) -> Result[int, int]`. When F09
freezes its structured-result descriptor, its result type and any
declaration parameter names substitute into the same label shape;
parameter **order** always follows declaration order. Hover text is
the label (native exports have no contracts to append). Definition:
direct native import → descriptor export-key span; call through a
source wrapper → the wrapper's declaration name span (in the
wrapper's unsaved text when open). Bare completions never list native
exports (qualified only, as today); member completion after `pkg.`
lists the valid projected exports, sorted, prefix-filtered. Every
query rebuilds from the current documents snapshot and on-disk
descriptors — there is no cross-query signature cache to go stale
(the workspace analyser already builds one fresh graph per query);
cancellation therefore cannot leak partial facts into the next
request, which is recomputed independently.

### 10a — direct and transitive parity, unsaved text

Fixtures: `bytecount.offset` above (schema 2, profile
`["string", "int"]`, `native_packages.rs:635-640`), called directly
from the app and transitively through a source wrapper library:

```yom
import bytecount

pub fn probe(input: string, extra: int) -> Result[int, int]:
    return bytecount.offset(input, extra)
```

(Wrapper declaration name `probe` = bytes 25..30 of that exact buffer;
the forwarded member name `offset` = bytes 100..106.) The F09
structured fixture substitutes its frozen signature into the same
rows.

The direct app buffer used for the span assertions below is exactly:

```yom
import bytecount

fn main():
    match bytecount.offset("x", "y"):
```

in which the member name `offset` spans bytes 49..55 and the second
argument `"y"` spans bytes 61..64 (half-open ranges; `bytecount` is
9 bytes, and these offsets were recalculated for that spelling).

- Valid call: CLI `check` (disk texts) and editor workspace query
  report **no diagnostics**; hover, signature-help label, ordered
  parameter list, active-parameter index (cursor after the first
  comma ⇒ `active = 1`), and definition target agree exactly between
  surfaces. For the transitive call from the app, the label and
  definition come from the wrapper declaration (`probe(...)`), not
  the descriptor; querying inside the wrapper document gives the
  direct descriptor facts.
- Unsaved wrong second argument: the open app buffer above contains
  `bytecount.offset("x", "y")` (second argument a string where
  `int` is declared) while disk still holds the correct text.
  Required editor outcome: **exactly one** diagnostic — the ordinary
  type-checker diagnostic CLI produces for the identical projected
  signature — primary span = bytes 61..64 (the `"y"` argument) in the
  *unsaved* buffer, related span = the descriptor `offset` key
  (direct) or the wrapper `probe` declaration name, bytes 25..30 of
  the wrapper buffer (transitive). Hover/definition at the member
  name use bytes 49..55 (`offset`, direct) or 100..106 (forwarded
  `offset` in the wrapper). Signature help at that cursor still shows
  the projected label with `active = 1`.
- Corrected unsaved text (`"y"` → `2`, still unsaved): the next query
  has zero diagnostics from that call and identical signature facts;
  no stale diagnostic or signature from the previous query survives.
  CLI on the corrected disk text agrees (exit 0); CLI on the wrong
  disk text produces the same code and spans (exit 1; note the
  corrected `2` is one byte, so spans after it shift by −2 relative
  to the wrong-text buffer — each surface reports spans in its own
  buffer's bytes).
- Editing the wrapper's second parameter in its unsaved buffer is
  reflected in the app query immediately (diagnostic at the app call
  if now incompatible, related span = wrapper declaration), proving
  wrapper facts come from the documents snapshot, not disk.

### 10b — metadata states are distinct; no stale signatures

Sequence per row: first a valid query (signature present), then the
mutation, then a fresh query. CLI column is `check`/`build` on disk.

| Mutation | CLI outcome | Editor outcome |
|---|---|---|
| Descriptor result/profile changed to another **valid** signature | Descriptor valid; calls written against the old signature get the ordinary type diagnostic at the call span; build fails only via that diagnostic | New label/hover immediately; definition unchanged (same export key); incompatible call diagnosed as above; previous signature nowhere observable |
| Changed to an **invalid** result/profile, unknown `schema`/`abi_major` (e.g. 99 / 2), duplicate or unknown keys | `E2024` at the import span, field-specific message; no artifact | Invalid-metadata state: **no** signature, hover, definition, or member completion for any export of the package; one `E2024` at the import span with the descriptor span related when resolvable; nothing stale from the valid query |
| Export name made uncallable (`requires`) after a rename in the descriptor | `E2024` per §6 legacy message; no artifact | Same invalid-metadata state; the export is not offered or hoverable under any spelling |
| Artifact file removed (descriptor untouched) | `E2024` at the import span (artifact cannot be resolved); no artifact | Valid-metadata state: full signature facts retained; exactly one separate availability `E2024` at the import span (related: descriptor `artifact.path` span); zero artifact bytes read |
| Artifact bytes changed (digest mismatch, descriptor untouched) | `E2024` sha-mismatch at the import span; **build blocked**, no artifact, even though metadata is otherwise valid | Signature facts retained and unchanged; digest is a build/link check the editor does not perform — no editor diagnostic from the digest alone and no artifact read. (Distinct state, per F10 step 3: builds enforce full digest checks; editor need not hash to supply completions.) |
| Unknown version fields (covered above) | — | — |
| Descriptor escapes the package root (`[native] descriptor` pointing outside, or via symlink/junction — the `native_packages` symlink-escape shape) | `E2024` containment at the import span; descriptor never read | Containment failure: no projection, no signature; `E2024` at the import span. Trust denial for ungranted roots keeps the existing buffer-only fallback (`analyze_workspace` → `None`) with no invented facts |
| `artifact.path` escapes the package root (`../x.a`, drive-prefixed, absolute, or symlink/junction resolving outside) | `E2024` at the import span; no artifact | **Invalid-metadata state** (per `native.rs` `resolve_artifact_path`, §7): no signature, hover, definition, or completion for any export; one `E2024` at the import span, related span = the descriptor `artifact.path` value when resolvable. The escaping path is never opened, and no availability-only facts are retained — this row is distinct from artifact-removed above |
| Manifest absent, or present with neither `[native]` descriptor nor entry | `E2024` at the import span (unknown/unloadable local module); no artifact | With workspace roots granted: one `E2024` at the import span, no signature. Standalone buffer queries (no manifest context) keep existing behaviour: ordinary unknown-module path, never a crash or a guessed signature |

Package-level rule: any invalid-metadata failure — including an
escaping `artifact.path`, which is metadata validation in `native.rs`
— invalidates the whole package's projection (no per-export salvage),
matching the CLI loader's all-or-nothing validation; the availability
state (valid metadata, validly-located artifact absent, or digest not
yet checked by the editor) is the only one that keeps facts.

### 10c — zero invocation, interpreter preflight, cancellation

- Invocation counters: during every editor query above (valid,
  invalid-metadata, unavailable-artifact, digest-mismatch), with
  failing recorder shims for `cargo`, `rustc`, `cc`/`cl`, `ar`/`lib`,
  and a provider artifact that records if executed, placed on the
  path: **zero** invocations, artifact sentinel bytes unchanged, no
  artifact bytes opened by the query path at all (stat for existence
  only, §7). The same holds for CLI `check` (no provider/tool
  invocation; reading the artifact for the digest is CLI-only).
- Interpreter: a program that prints before a foreign call
  (`print("before")` then `pkg.op(...)`) run through the interpreter
  path produces **empty stdout**, the existing interpreter
  foreign-call rejection before any effect (`yom-mir` preflight
  `first_foreign_call_span` already runs before execution — this
  fixture locks it at driver level), provider invocation count 0,
  exit 1. The identical program under native `yom test` links and
  runs: stdout is exactly `before\n<result>\n` in order, and the
  foreign effect count equals the number of dynamic executions of
  the call in the fixture (one), with the test passing.
- Cancellation: dropping/abandoning a query result leaves no state;
  the next query (e.g. with corrected text) is computed wholly from
  its own snapshot and returns independent, complete facts (§7).

## 8. Current gaps this matrix obliges the implementation slices to close

Observed at `62c56ff` (Alpha 5 changes none of the native items below,
apart from the §2.1 token-table delta):

1. `generate.py` accepts every §2.1 historical Yom hard keyword except
   those also in its C/Rust reserved sets (`requires`, `ensures`,
   `invariant`, `old`, `test`, `import`, `var`, `assert`, `and`, `or`,
   `not`, and — historically an identifier at base — `extends` all
   pass), and accepts `trait`/`impl` at the descriptor layer while
   rejecting them at generation. All of these are gaps against the
   §2.2 normative set, which rejects them Yom-first on every branch.
2. `native.rs` `is_ascii_identifier` enforces shape only: hard
   keywords, provider keywords, and reserved prefixes all validate
   as export/package names; the symbol-derivation check is the only
   further guard.
3. `modules.rs` trusted-graph loading rejects every native package
   in editor queries with `E2024` "not supported by editor queries
   yet", although CLI builds accept the same workspace — the false
   rejection F10 exists to remove. Consequently `editor.rs`
   (`declared_signature`, source-only) and `prepare_query_modules`
   (source bodies only) can never project a native signature, and
   the pipeline's existing native branch in
   `build_external_signatures` is unreachable from queries.
4. Descriptor spans do not exist: exports carry only the virtual
   symbol span, so definition/related-span requirements in §7 need
   the pure parser to record descriptor key spans and to stop
   fusing artifact-byte reads/digest checks into metadata
   validation — while keeping `artifact.path` spelling/containment
   (`resolve_artifact_path`) inside metadata validation, where an
   escaping path is invalid metadata with no projected signature.

## 9. Unresolved items handed to the owning slices

- F08 step 2 (versioned descriptor) decides whether declaration
  parameter names/modes replace the synthetic `input…` sequence;
  until then §7 freezes the synthetic names so CLI and editor agree.
  Any such change is a golden-label change in that slice, not a
  silent rename here.
- F09 freezes the structured-result signature substituted into 10a;
  the field/error *type* facts ride the same projection function.
- Recorded descriptor spans (§7) require the descriptor text to be
  present in the CLI `SourceMap` (or an equivalent span carrier) —
  wiring owned by the F10 implementation slice, respecting the
  `pipeline.rs` merge contention with Alpha 5 noted in
  [current work](../../CURRENT.md).
- Whether a future schema version introduces escaped provider
  identifiers (e.g. for provider keywords) is an F08 step-2
  decision; under schemas 1–3 the rule is reject, never rename (§4).

Validation for this slice is the independent source review named in
`F08-01.json`: both lexer tables compared (`62c56ff` vs `1918f5d`)
and every vector above traced through generator, descriptor reader,
CLI projection, and editor query path. No builds or tests are run
for a desk-design slice.
