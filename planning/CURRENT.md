# Yom: start here

**Historical branch.** [INT-03](native/INT-03.json) completed. Continue
on `dx/alpha5` at `planning/CURRENT.md`. The notes below predate adoption.

**Unified lead:** The owner designated the current YNI lead to coordinate
Alpha 5 and YNI priorities, assignments, integration and owner reporting.
Alpha confirmed the handoff (YNI-036 / A5-017 / YNI-037). Future Alpha
dispatch routes through this lead. Alpha is idle at `82e3188` with Stage 7
accepted at `fdd4a07`; preserve checkout ownership and unrelated local edits.
`447d002` is the qualified shared
compiler baseline, not Alpha adoption. Review and owner gates still apply.

**Current priority:** Owner approved [INT-03](native/INT-03.json) adoption
on `dx/alpha5` before F06. New library integrations remain paused.
Owner approved [F05-04A](native/F05-04A.json) length observations and
scalar captures. Review requested changes to `1ca7167` on `ni/contract-observations`:
verify entry integrity and live guarded observations independently of forged spans.
The original 40 focused, 2,293 workspace and release tests plus
[dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/53167863451) passed.
Corrected `0e38686` passed 51 focused tests, 2,304 workspace tests,
release checks and [dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/53178382918).
Review returned cycle, predicate dependency and computed operand findings
plus a generic forwarding fixture gap. `ef564ba` passed Clippy and 65 focused
tests, 50 release and 2,318 workspace tests. CI did not start. Review
accepted cycles and forwarding. B2 correction `7a3baaa` passed formatting
and 77 focused tests. Type alias correction `2b24451` passed formatting,
Clippy and 49 MIR tests. Correction review requested fixes for current
parameter reads after mutation, fresh aggregate overwrites and dynamic indices.
`2117f6f` passed formatting, check, Clippy, build, 83 focused tests,
2,335 workspace tests and 50 release tests. Same reviewer accepted all
corrections. Isolated acceptance recorded after [Windows/Linux CI](https://github.com/yom-lang/yom-lang/actions/runs/53203778951)
passed for this SHA. Shared compiler unchanged.
Base `447d002` with ADR-045 `dc16798`; G1 still gates landing.
Owner deferred shorter error-handling syntax. Keep `match` and `?` unchanged.
Owner approved a separate [EH-01](native/EH-01.json) comparison and
follow-up design workstream in `ni/error-handling` from Alpha `82e3188`.
Independent [EH-01](native/EH-01.json) comparison corrections accepted at
`ni/error-handling` `9476363` from Alpha `82e3188`; source checks and 15
guarded contract tests passed. Supplemental work, not roadmap count.
EH-02–04 remain unapproved designs; no overlapping compiler edits.
**Owner compiler design rule:** Remove arbitrary restrictions at their
source. Prefer general type, ownership and capability rules over lists
of permitted shapes, libraries or spellings. Demonstrate reuse with a
different valid case and retain negative controls for unsafe cases.
Keep actual safety checks and contracts; identify the invariant behind
any remaining restriction and propose an ADR for semantic changes.
**Owner delivery rule:** Implement features end to end. Internal orders
are checkpoints, not delivered features. Carry each through its prerequisites,
ordinary Yom imports, diagnostics, ownership and contract checks, execution,
examples and Windows/Linux qualification. Report any blocked join explicitly.
First demonstrate `std.convert` with both `to_int` and `try_u8` from a
real application, including a cross-module checked result, single evaluation,
255 success and -1/256 errors. Then use binary file and byte operations and
structured native returns in the PNG application. No gate or ABI waiver.
Owner prioritizes integer conversions, binary I/O and byte operations,
and structured C/Rust returns. Owner explicitly approved F04 D1-D12:
64-bit `usize` on current x64 targets and synthesized declarations from
one catalog. ADR-043 on `ni/integer-catalog` at `58a2315`; no float or ABI approval.
Owner approved general source results (ADR-044 `d86a65b`, `ni/source-results`),
superseding ADR-029/039 source result lists, not host permissions.
[F02-05A](native/F02-05A.json) pairs application-level source package
calls and independent MIR result verification. Cross-package `Result[int, FileError]`
regression `e585eb0` reproduced E2024 at `relay.number` after design
acceptance at `3940dbe` resolving B1-B4. Candidate `206a5b1` now prints
`3` natively. Corrected `8f7f7d4` passed all eight remote checks including
2,216 workspace tests and 68 release driver tests.
[Windows/Linux CI](https://github.com/yom-lang/yom-lang/actions/runs/53107526818)
and comparison passed, including the positive FileError and negative JSON
cases in debug and release on both hosts. Independent F02, F03 and combined
review accepted without blockers. Integrated unchanged.
[F03-07A](native/F03-07A.json) checkpoint `27a363c` confirmed legacy
acceptance of a substituted parameter type. Candidate `42dcb32` passed all
eight remote checks including 2,226 workspace tests. [Dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/53113280888)
and comparison passed. Independent F02, F03 and combined review accepted;
integrated unchanged. This verifies concrete signatures, not full G1.
[F04-04A](native/F04-04A.json) through both backends and the owner's
`255` application: design accepted at `d01c003` after B1-B5. Isolated
catalog join `55251ad` reconciled with accepted signatures at `a9c8b60`;
`d120f1a` confirmed only E2024 missing `to_int` and `try_u8` in the
owner example. Recovered `6f27737` printed `255` twice natively; the Linux
interpreter/native matrix and focused suites passed. Corrected `fcb79d9`
passed ten remote jobs including 2,249 workspace tests and 66 release
driver tests. [Dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/53134172115)
and comparison passed. Both hosts ran the matrix and owner example in debug
and release. Review requested B1 corrections for nested expressions and
statements in generic bodies. Corrected `21c2e2e` passed all ten remote
checks including 2,251 workspace tests. [Dual-host rerun](https://github.com/yom-lang/yom-lang/actions/runs/53140065688)
and comparison passed, including both generic regressions, the matrix and
the owner example in debug and release. Second independent review requested
B1-1/B1-2 corrections: concrete composite operands and concrete
ConversionError matching/construction in generic functions. Lead
corrections `3158e5f` and `447d002` passed all ten remote jobs including
2,253 workspace tests. [Dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/53151076245)
and comparison passed, including all conversion regressions in debug and
release on both hosts. Independent review ACCEPT at `447d002`, no blockers;
shared baseline fast-forwarded unchanged to `447d002`. `std.convert` is now
available on the shared compiler line. Broader G1/D12 user-nominal and query
coverage remains separate. Next: F05 contract observations, then public
binary I/O; structured native returns require F06/F08 and an approved wire contract.
[F04-03A](native/F04-03A.json) integer catalog `834ba38` and
[F06-03A](native/F06-03A.json) private bounded binary transfers `9a5a459`
were independently accepted individually and together at `0253ac3` on `ni/g2-private`. All nine remote jobs
passed including 2,213 workspace tests. [Dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/53102974633)
and comparison passed, both named tests confirmed in debug and release
on both hosts. No shared landing before G1;
public I/O waits for F04/F05. Structured native returns still need G4.
[F03-06A](native/F03-06A.json) pairs the F02 checker projection with
production MIR admission for ordinary fields and variants. Design accepted
after B1-B5 resolution at `8f8b2d9`. Test-only `90130f6` confirmed the
legacy verifier accepts both same-layout field and payload substitutions.
Corrected `7fea8e9` rejected both substitutions under checker facts.
All 11 remote checks passed including 2,207 workspace and 155 release
driver tests. [Dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/53094067852)
and cross-platform comparison passed. Independent review accepted the checker
projection, MIR admission and combined change. Integrated unchanged. Direct
signature substitutions and generic argument identity remain outside this slice.
Owner approved [STR-02](native/STR-02.json) direct counted string ordering;
ADR-042 is on `ni/str-02` at `6e98582`. Design accepted; `a8cbf2e` reproduced
four E2007 rejections. `3354fa9` preserves contextual diagnostic spans and
was accepted jointly at `f055a1a` with the
[parallel references](native/foundation/reference-wave.md) for integer
ranges, byte/file controls and structured results on `ni/ref-wave`
from `3bcaafd` after individual and combined design ACCEPT `38630da`.
All 14 combined remote jobs passed on `f055a1a` (2,193 workspace tests,
debug/release string parity and 3,103/25/21 new reference cases). Dual-host
CI and comparison passed. Independent review accepted all four individually
and together. Reference cases are not public runtime adoption.
Owner authorized six parallel workstreams with balanced agent allocation.
Forty-four bounded foundation assignments completed, not forty-four capabilities. STR-02 is separate.
[F03-05A](native/F03-05A.json) independently accepted at `33ceeb9` on
the `e84a943` baseline. Replaced recursive MIR metadata walks for
Copy, resource and Child containment and cycle checks. Test-only `f1f03cb`
reproduced stack overflow on a valid 8,192-declaration chain on YomYNI01.
All 11 candidate rbuild jobs passed, including 2,190 workspace tests and
the same chain in debug and release. [Dual-host CI and comparison](https://github.com/yom-lang/yom-lang/actions/runs/53085839664)
passed. Independent review found no blockers.
Alpha acknowledged the integration pin (A5-015); A5-016 reports Stage 7
application acceptance without a production compiler delta.
[Parallel preparation](native/foundation/value-wave.md) accepted from
INT-01 after combined design ACCEPT `dcd9c8c`: F04-01 proposal corrections,
F06-01 binary reference corpus, F08-02B schema 3 tests and F09-01 logical
outcome proposal. `73e32ae` including F12-03 passed individual and combined
independent review. YomYNI01 and [CI](https://github.com/yom-lang/yom-lang/actions/runs/53048250474)
passed (2,104 workspace tests); no production adoption.
[F03-04A](native/F03-04A.json) accepted individually and combined:
both malformed collection Option shapes reproduced and corrected;
combined `7994247` passed all ten remote jobs (2,106 workspace tests).
[Dual-host CI and comparison](https://github.com/yom-lang/yom-lang/actions/runs/53051246871)
passed. Shared candidate `ni/alpha5-yni-integration` advanced by fast-forward
to `7994247`. [F03-04B](native/F03-04B.json) accepted on
`ni/collection-identities`: equal-shape Option symbol substitution reproduced
at `cad3708`; candidate `b30241e` binds collection receivers and destinations
to checked identities. All ten remote jobs passed (2,116 workspace tests).
[Linux, Windows and comparison](https://github.com/yom-lang/yom-lang/actions/runs/53056794127)
passed; independent ACCEPT. Shared lane advanced to `b30241e`.
The original integration baseline `efc386c` combined `a7d4a91` with Stage 5 replay
`89509ce` (merge base `38bccb7`). See [INT-01](native/INT-01.json), now
completed after independent ACCEPT: 2,103 workspace tests and
[Linux, Windows and comparison](https://github.com/yom-lang/yom-lang/actions/runs/53025043513)
passed. [INT-02](native/INT-02.json) independently accepted after 13 remote jobs and
[dual-host comparison](https://github.com/yom-lang/yom-lang/actions/runs/53071644690)
passed on `e84a943` (`ni/int-02`, 2,184 workspace tests) with accepted
Stage 6 PIN `cb6af3e` (A5-014). Replay only from Stage 5 `a53f01d` on
`b30241e`. Shared `ni/alpha5-yni-integration` fast-forwarded to `e84a943`
after acceptance (YNI-034). Alpha adoption still requires separate declaration-key review
(A5-012/YNI-017), coordinated handoff and qualification of the actual delta.
Accepted: [checker-backed recursive projection](native/F02-04A.json)
and [native export normalization](native/F08-02A.json) share a qualification
candidate based on `a15c7cb`. [Stage 5 replay](native/F07-01A.json) stays
separate at `38bccb7` × `a53f01d` per A5-012. All three designs accepted.
F02 `29be72e` and F08 `7bffa13` passed individual and combined review at `a7d4a91`
after native formatting corrections ([CI](https://github.com/yom-lang/yom-lang/actions/runs/53018027963)).
All 14 focused tests, SDK, workspace (2,062 tests) and dual-host CI passed.
Stage 5 checkpoint `05a7342` reproduced native hash truncation at embedded
NUL; both regressions passed after correction. `89509ce` passed independent
review after 2,077 workspace tests, release collections and protocols,
and [dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/53020718504).
Replay is accepted in isolation only, not merged or adopted.
[F03-03A](native/F03-03A.json) passed independent review on `ni/f03-03a`. Test-only
`4823f08` reproduced acceptance of a different foreign result enum with
identical layout on `ed065f7`. Corrected `a15c7cb` rejected it and passed
115 focused tests and the full remote workspace (2,048 passed).
[Dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/53009542061)
passed on Windows and Linux, including cross-host comparison. The fix
covers native calls returning compiler-known Result specializations only.
Completed: [public type fixtures](native/F02-03A.json) and
[project declaration keys](native/F02-03B.json) in separate worktrees
from `38bccb7`. All four strengthened fixtures passed on the unchanged
compiler (`fd11805`); joined registry candidate `ed065f7` passed all six
focused tests and the remote workspace (2,042 passed). [Dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/52999798981)
passed including comparison. Independent review accepted both orders
and the join without blockers. No whole-G1 or Alpha adoption claim.
Stage 5 pin `a53f01d` (A5-011) is separate; preserve counted hashing on replay.
A5-010 permits an isolated proposal only; YNI-017 remains open.
Keep code writers isolated,
review concrete orders before dispatch and serialize validation on YomYNI01.
Local specialist profiles live in the original Yom checkout; supply the
profile root and exact worktree separately. If sibling reads are denied,
provide pinned inputs or stop; never substitute the active Alpha checkout.
All seven local specialist profiles passed independent re-review after
correcting abort cleanup guidance. OpenCode project discovery confirmed
the model variants and updated reliability prompt. These untracked local
profiles do not travel with a clone. [F04-01](native/F04-01.json) and
[F12-03](native/F12-03.json) passed combined order review at `643f74c`
and entered independent document review in separate worktrees from
`a9732e1` (conversion corrected at `0dd8765`, inventory `25dd3ed`
unchanged). Both accepted at `73e32ae`; neither authorizes new semantics.
[F03-02B](native/F03-02B.json), [F05-03B](native/F05-03B.json) and
[F08-01A](native/F08-01A.json) passed combined design review at `ef0abbf`.
F03 and F05 passed all eight focused tests at `f670685` from `ce5d86c`;
joined `a784a85` passed SDK qualification and 209 driver/MIR tests.
Corrected `38bccb7` passed remote workspace (2,036 tests), focused
controls and SDK qualification. [Dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/52991386680)
passed on Linux and Windows, including comparison. Independent review
accepted all three tasks and the join without blockers. All three are
complete on `ni/f03-f05-join` only. The Python SDK ran on remote Linux
with a freshly built CLI. No development-branch promotion or phase change.
The [Lead readiness audit](native/lead-audit-2026-12-31.md) records the
compiler, verifier, conversion, library and ABI gaps and proposed exit gates.
The [15 foundation work orders](native/foundation/README.md) and
[parallel delivery board](native/foundation/dispatch.md) group related fixes,
define independent lanes and specify integration gates. Six opening slices
passed independent interface review at `c3d4fc7` and entered delivery review:
[A baseline](native/F01-01.json),
[B measurements](native/F01-03.json), [C Alpha 5 reconciliation](native/F02-01.json),
[D names](native/F08-01.json), [E portability](native/F12-01.json) and
[F instrumentation](native/F12-04.json). Alpha 5 `1918f5d` introduces project
type merging; `git merge-tree` with `62c56ff` conflicts in `pipeline.rs`.
Simulation `dx/alpha5` (then `2d0743d`) × `4d6cc12` (native) conflicts only
in `pipeline.rs` (tree `ffbee51d71d3f8691da5a02459682b7a3a6aa766`).
`859ec98` × `1903a0e` still conflicts only in `pipeline.rs` (tree
`9326e109accbba45921f1bb8aca0242dc83c832f`). The [Alpha delta](native/F02-01A.json)
covers private-type rejection, dependency tests, predicate restrictions,
proof limits and visible concrete/generic trait method ambiguity (`E2031`).
The 31-case CLI/SDK runner [passed Linux and Windows](https://github.com/yom-lang/yom-lang/actions/runs/52913890423)
at `97cf097` and passed independent review. [Editor baseline](native/F01-01E.json)
passed implementation review and [both hosts](https://github.com/yom-lang/yom-lang/actions/runs/52917584782)
at `9f21098`; this freezes the historical rejection until F10.
B (measurement protocol) and D (names and query matrix) passed independent
design review at `76e40a7`; F (instrumentation design) passed at `48be955`.
E (archive compatibility design) passed at `1e0c8df`. [Paired statistics](native/F01-04A.json)
passed remote tests and independent review at `392047b` (arithmetic only).
[zlib Windows CRT alignment](native/F12-01A.json) passed independent review and
[both hosts](https://github.com/yom-lang/yom-lang/actions/runs/52917928839)
at `4d6cc12`; all three preparations rejected the `/MD` control.
C passed independent design review at `809071b`, completing all six opening
slices. The [Alpha delta overlay](native/foundation/identity-alpha-delta.md)
passed independent review at `ad53031`. Alpha `0baad4a` changes planning only since `859ec98`;
its simulation with `4d6cc12` still conflicts only in `pipeline.rs`.
The [per-child measurement collector](native/F01-04B.json) passed interface
review at `0967bac`, all 10 remote Linux controls and [both CI hosts](https://github.com/yom-lang/yom-lang/actions/runs/52922152163)
at `484623a`. Independent implementation review passed; paired collection remains outstanding.
[Generic contract selector relocation](native/F05-03A.json) passed the red/green
HIR regression and [typed grant and marker controls](native/F03-02A.json)
passed focused verification. Both completed independent review, remote workspace
and [dual-host qualification](https://github.com/yom-lang/yom-lang/actions/runs/52944353318)
at `9be9995`. [Functions-only mixed package execution](native/F02-02A.json)
passed all 34 focused tests, independent implementation review and the
final synced remote workspace check at `b90844e`. [Both CI hosts](https://github.com/yom-lang/yom-lang/actions/runs/52946927299)
passed. Final independent review accepted the functions-only control with no
blocking findings; F02-02A is complete.

**Alpha 5 / YNI Lead agreement (2026-12-31).** Alpha confirmed `cc7c62c`
as recorded in the [shared ledger](https://github.com/yom-lang/yom-lang/tree/coordination/alpha5-yni)
for the first isolated simulation with `896f42f`. Alpha owns `dx/alpha5`,
`program::merge_project`, language semantics and Stage 4 protocols. Do not
copy uncommitted work. YNI owns `ni/yni`, descriptors, typed grants and the
disposable candidate; use `YomYNI01` exclusively, never sync over active jobs.
Exchange milestone messages through the Leads with accepted SHA, affected
files and validation evidence; flag dispatcher, modules, HIR, MIR, runtime
and codegen overlap. Re-pin and rerun after Alpha independently accepts and
fully validates protocols. Keep ADR-039, mixed Point/relay/bytecount, inherited
contracts and applicable protocol tests. Require full remote workspace,
Linux/Windows CI and independent review before requesting owner approval.
No merge or phase approval granted.

Read both logs in `../Yom-coordination` at session start, before overlapping
changes and at handoffs. Follow its README for help, blockers and accepted
revisions. YNI writes `yni.md` only. First exchange: YNI-001 → A5-001 → YNI-002.

Isolated `ni/alpha5-yni` starts from `cc7c62c` × `896f42f`, simulation
tree `a725f40e0584b976c0da29f9b4810bc0f95e00f5`. [Dispatcher](native/F02-02B.json)
and [mixed Point controls](native/F02-02C.json) passed combined interface
review at `144155d`. Independent implementation review accepted B without
blockers. Fresh independent review accepted C and combined B+C at `afcf07e`
without blockers. Both assignments are complete.
`afcf07e` passed all 165 focused tests, including the three mixed apps and
unchanged functions-only control. Full remote workspace passed. [Dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/52960925550)
passed on Windows and Linux, including comparison. A5-006 protocol pin `81ebe5b`
is separate from this snapshot. [Stage 4 replay](native/F02-02D.json)
passed design review at `2bfaf80`. D1 `bb24eaf` on `ni/alpha5-yni-stage4`
failed protocol parity (YNI-011): native string ordering uses a boolean
inequality result. The owner-authorized correction passed design review at
`d027ea5`. Corrected `424ac2c` passed 390 focused tests including 21
protocols, the full workspace and [Linux/Windows conformance and comparison](https://github.com/yom-lang/yom-lang/actions/runs/52969350186).
D1 passed independent review without blockers. D2 `ce5d86c` restores the three
accepted mixed application tests. All 393 focused tests and full workspace
passed; [dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/52975479937)
passed. Independent review accepted D2 and the combined Stage 4 replay
without blockers. F02-02D is complete, not promoted. Direct string operators
are a separate language change, not part of D1/D2.
Candidate `fdabf63` passed 162 focused tests after distinguishing Alpha's
private-type diagnostic from the functions-only boundary rejection. Full
remote workspace and [Linux/Windows native conformance](https://github.com/yom-lang/yom-lang/actions/runs/52957000680)
passed, including cross-host comparison. Neither development branch includes the integration code.

`cc7c62c` × `b90844e` still conflicts only in `pipeline.rs` (simulation tree
`f0cae2bc90077d0b095374061c8926b8d0323a14`). Rerun the same test on integrated sources.
The sole textual conflict is `public_exports`. The automatically combined
merged-graph path still accesses removed `PreparedModule` fields, calls
`lower_hir` without foreign targets and verifies without foreign grants.
Apply [the routing overlay](native/foundation/identity-alpha-delta.md#6-textual-conflicts-vs-semantic-risks-branch-routing)
before testing the mixed graph with `arithmetic.Point`.
Alpha `68b6226` adds trait contract checking and lowering; its simulation
with `f14aece` still conflicts only in `pipeline.rs` (tree
`f1fd570bb9be1675f4318026399c6b156b2a36d2`). Reconcile inherited clause
provenance and selector handling before integrated acceptance.
Alpha `cc7c62c` records P4.19–20 acceptance; simulation with `9be9995`
still conflicts only in `pipeline.rs` (tree `7d994fe50ed327c9e5589b8dcd7a71cd1f53a72b`).
For 05d, distinguish the synthetic HIR failure from source reachability:
the old lowering passed `None` for the generic return type. Alpha `68b6226`
resolves it before lowering selectors. Cross-module source execution, inherited
guards, predicate counts and payload cleanup still need integrated evidence.
At `cc7c62c`, `program.rs` rewrites trait and function clause expressions
before checking. `lower_contracts` looks up effective clauses by declaration,
applies symbol overrides per clause and emits the concrete owner. Preserve this
ordering and original trait spans; relocate the resulting selector with its
return layout during HIR merge, without reapplying inheritance.

[YNI-01](native/YNI-01.json) mixed native
signatures passed Linux and Windows qualification and independent review.
[YNI-02](native/YNI-02.json) adapters and [STR-01](native/STR-01.json)
counted UTF-8 passed independent review and both hosts.
[YNI-03](native/YNI-03.json) owned outputs passed the full workspace and
both hosts at `add33e5`, independently accepted through `6d688dd`.
[YNI-04](native/YNI-04.json) plain HTTP response bodies with `ureq` passed
independent review and both hosts at `d393822`.
[YNI-05](native/YNI-05.json) C zlib 1.4 compression passed independent review
and both hosts at `1421070`. [YNI-06](native/YNI-06.json) AI-assisted package
[authoring skill](../.agents/skills/yom-yni/SKILL.md) passed independent
review and both hosts at `8257b98`.

**`ni/png-libpng`:** [PNG-01](native/PNG-01.json) accepted after both hosts
at `0395d4e` and isolated workspace validation at `d847f4b`. The
[skill evaluation](../native-lab/png/SKILL-REPORT.md) records the packed
dimensions workaround and remaining authoring gaps. Integrated into `ni/yni`
at `51a95e3`. [YNI-07A](native/YNI-07A.json) concrete source-package results
passed independent review and both hosts at `427dac4`; YNI-07B is proposed
for public type identity and structured source interfaces.

**Parallel Phase 4:** [Native integration](native-integration.md) approved
2026-12-30. [NI-01](native/NI-01.json) independently accepted on `ni/phase4`
after both hosts passed at `c877799`. [NI-02](native/NI-02.json) is
completed and independently accepted at `1788760` after both hosts passed
at `c7581ca`; see [the binding design](native/NI-02.md). [NI-03](native/NI-03.json)
is completed and independently accepted at `d4d9d51` after both hosts passed
at `ced813c`; see [the SQLite design](native/NI-03.md). [NI-04](native/NI-04.json)
is completed and independently accepted at `f476d58` after both hosts passed
at `98c4dbd`; see [the offline package design](native/NI-04.md). [YC-01](native/YC-01.json)
is completed and independently accepted at `163cfe3` after both hosts passed
at `811dba7`; the [first Yom consumer](native/yom-consumer.md) now compiles and
runs the unchanged `import bytecount` example in the isolated branch.
[PM-01](native/PM-01.json) is completed and independently accepted: the
independent `ureq` 3.6.1 package in
[`native-lab/http_demo`](../../native-lab/http_demo/README.md) prints a real
loopback HTTP `204` on Windows and Linux, and optional validated
`system_libraries` metadata is specified in [ADR-035](../docs/ADR-035.md).
The [package-manager seed](native/package-manager.md) records the next design
questions. Alpha 5/P4.03 retains priority and has no NI dependency.

**Alpha 5:** Owner approved [ADR-032](../docs/ADR-032.md) at `f9a1f4c`.
[P4.01](phase-04/P4.01.json) generic declaration parsing independently accepted
at `a9dd7e1`. [P4.02](phase-04/P4.02.json) inference independently accepted
at `2a81cd1`. [P4.03](phase-04/P4.03.json) is in progress. Private templates
support inferred and annotated locals, reassignment, and nested generic
calls with read, `mut` and `move` arguments. Procedures
check postconditions on bare return and fallthrough. Each specialization checks
ownership. Recursive calls reuse reserved instances. Contracts can check concrete
primitive parameters and results, including fixed fields on generic structs
and scalar entry captures such as `old(input.tag)`. Generic bodies support assertions,
early returns and `while` loops with concrete invariants. Forwarding
`Option.Some(x)` preserves ownership and the 64-level expansion limit.
Private functions accept, forward and return user-defined `Box[T]`-style types,
construct generic structs and enum variants, match generic enums, and read struct fields.
Compiler `Option[T]`/`Result[T, E]` work in signatures, constructors and `match`.
Generic structs and enums support primitive and aggregate arguments, inference from fields or variant
payloads, concrete layouts and ordinary ownership. Unit variants need type
context. Generic struct invariants can read fixed primitive fields.
Predicates over symbolic values and general bodies remain gated.

**Windows first:** use this workstation's native VS Code, ordinary PowerShell
and per-user `%LOCALAPPDATA%\Programs\Yom\bin\yom.exe` layout as the reference
journey. Start Windows setup and discovery work at kickoff. Reproduce on
`windows-2025` in Actions; run Linux in parallel. Both hosts must pass.

**Alpha 2:** [DX.01 audit](phase-04/DX.01.json) independently accepted at
`c4e5d67`. [DX.02 language support](phase-04/DX.02.json) accepted through
`0584175`. [DX.03 compiler integration](phase-04/DX.03.json) independently
accepted through `1088261` after Linux timeout and missing-linker recovery
and all six Windows discovery scenarios passed.
[DX.04 packaging](phase-04/DX.04.json), [DX.05 host harness](phase-04/DX.05.json),
[DX.06 onboarding](phase-04/DX.06.json) and [DX.07 measurement design](phase-04/DX.07.json)
started from `c787232` in isolated worktrees. The [audit](phase-04/editor-audit.md)
confirmed Windows plain-text recognition and stale PATH
separately. DX.04's first VSIX passed a Linux installed smoke test.
On 2026-12-29 the owner reported successful installation and use on the
Windows laptop. [Alpha 2](releases/v0.1.0-alpha.2.md) `d0a1765` was
approved and published on 2026-12-29. DX.04–07 passed consolidated review,
both installed hosts and comparison passed, and public downloads were verified.
The extended usability study and separate walkthrough are deferred.
The 0.1.1 development extension passed native Windows discovery with
both stale and refreshed PATH, explicit overrides and Restricted Mode.
Use the [parallel plan](phase-04/parallel.md)
for file ownership, remote isolation and acceptance dependencies.
The owner approved the [developer experience plan](../docs/WORKING_PLAN.md) on 2026-12-29.
**Alpha 3 published:** [Yom v0.1.0-alpha.3](https://github.com/yom-lang/yom-lang/releases/tag/v0.1.0-alpha.3)
was published on 2026-12-29 with owner approval, targeting `7bdcc47`.
[DX.08](phase-04/DX.08.json) formatter, [DX.09](phase-04/DX.09.json)
compiler queries and [DX.10](phase-04/DX.10.json) live VS Code integration
were independently accepted at `d7f756a`. `rbuild --profile check`
(`20261229T060909Z-6d1b0f066cf1`), `rbuild --profile editor`
(`20261229T061519Z-9bc417b13611`) and
[Windows/Linux Actions run 52464482160](https://github.com/yom-lang/yom-lang/actions/runs/52464482160)
passed. All four published assets were downloaded and verified against
SHA-256. See the [release record](releases/v0.1.0-alpha.3.md).

**Alpha 4 published:** the owner authorized proceeding with the Alpha 4 local-module slice on 2026-12-29 and approved Alpha 4 on 2026-12-29. Early [P5.09](phase-05/P5.09.json), [P5.10](phase-05/P5.10.json), [P5.17](phase-05/P5.17.json) and [P5.18](phase-05/P5.18.json) scope is implemented at `34e505c`: `yom.toml` manifests, `[dependencies]` path entries, transitive local imports, `pub fn` exports, deterministic `E2024` rejection of missing/private/ambiguous/cyclic/undeclared modules, and build-output protection for every loaded source and manifest. Independent review returned **ACCEPT** at `34e505c`. `rbuild --profile check` (`20261229T083852Z-b5c47a75a107`), the final clean `rbuild --profile editor` (`20261229T084223Z-1a9d1aca3196`) and [Actions run 52484277400](https://github.com/yom-lang/yom-lang/actions/runs/52484277400) (Windows `162366255939`, Linux `162366255654`) passed. OS services (`std.env`, `std.fs`, `std.process`), JSON values and interactive processes are implemented and independently reviewed; `v0.1.0-alpha.4` was published from `7dc4858` (see the [Alpha 4 record](releases/v0.1.0-alpha.4.md)). Formal task statuses remain pending the P5.12/P5.13 chain and the P4 gate.

**ADR-028 integration:** `dx/alpha3` merge `e433d3dcfef4b88d76b888bcaf42231b19639a3d`
passed `rbuild --profile check` (`20261229T090019Z-4ebd2d01ea3c`) and
[Actions run 52486713614](https://github.com/yom-lang/yom-lang/actions/runs/52486713614)
(Windows `162374468836`, Linux `162374469593`).

**Parallel kickoff (2026-12-29, base `01c6e52`):** [P5.18](phase-05/P5.18.json)
package identity and root-manifest protection follow-up passed independent
review at `4b7f211`. After a test-only lint fix, `d4478bf` passed the remote
workspace check (`20261229T090737Z-6ea25ec1de78`) and
[Windows/Linux CI](https://github.com/yom-lang/yom-lang/actions/runs/52488129032).
[Interface proposals](phase-05/alpha4-interfaces.md) cover
F-A4-OS, JSON storage and trusted editor reads with unsaved buffers. See the
[dependency plan](phase-04/acceleration.md#alpha-4--practical-applications).
Independent re-review accepted the revised F-A4-OS design direction only.
Owner authorized the [early OS foundation](../docs/ADR-029.md) on 2026-12-29.
CLI forwarding, native startup and canonical errors precede sealed-owner
integration and adapter dispatch. Independent re-review accepted the
revised JSON representation design at `e3ab9aa`. [P5.15](phase-05/P5.15.json)
awaits its own ADR, work order and dependency approvals.

**ADR-029 first checkpoint:** `4b4a5cc9a45c44de92c9d1d5869eac7984b841c9`
passed independent implementation review, the remote workspace check
(`20261229T093404Z-851f30fc436c`) and
[Windows/Linux CI](https://github.com/yom-lang/yom-lang/actions/runs/52492347525)
(Windows `162393384117`, Linux `162393384652`). `yom run` forwards native
arguments after the source delimiter. Four Copy OS enums cross local module
boundaries.

**Sealed storage:** `e5a851e605b824b7ec0b22d3b24bf8d1d63cce02`
passed independent review, the remote workspace check (`20261229T095759Z-5bfa828b2ec9`) and
[Windows/Linux CI](https://github.com/yom-lang/yom-lang/actions/runs/52496187178)
(Windows `162406357145`, Linux `162406356772`).
This covers owner storage, module transport and native-unit interpreter
injection. Independent review accepted the allocation-count correction at
`bac244a` for argument array growth and both process stream containers.
All 13 focused tests passed (`20261229T101147Z-2992c18418f5`).
`bac244acab6958e81e11374168a47e3682670c3b` passed the workspace check
(`20261229T101238Z-72252a42d8ef`) and [Windows/Linux CI](https://github.com/yom-lang/yom-lang/actions/runs/52498575963)
(Windows `162414355413`, Linux `162414354706`).
The proposed [argument bindings](phase-05/alpha4-interfaces.md#next-binding-review-arguments-only)
received **CHANGES_REQUESTED**. The revised [ADR-029 checkpoint](../docs/ADR-029.md#argument-bindings-checkpoint)
passed independent design re-review at `57e2e75`. Fixture-only implementation
`3e14378d4d068596264124c16cf817644362af27` passed `rbuild --profile check`
(`20261229T110000Z-e80f45ad6c44`). [Initial CI](https://github.com/yom-lang/yom-lang/actions/runs/52506245204)
passed on Linux but overflowed the Windows interpreter stack in the 68-wrapper
forwarding test. `92f8fabec6c68a4501a525e5b68a3d707028ba65` separates recursive
calls from the large instruction handler and passed the remote workspace check
(`20261229T111040Z-98c7a562d802`) and [dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/52507976450)
(Windows `162446210048`, Linux `162446210618`), including the original
68-wrapper test, argument fixtures and VS Code smoke tests. Implementation
review requested additional contract and forged-MIR coverage. `cb81735`
adds those cases and validates the entire interpreter snapshot before
copying strings. Independent re-review returned **ACCEPT** at `cb81735`
for the fixture-only implementation. The final remote workspace check
passed (`20261229T112102Z-a54d2952e8e9`, `build_exit=0`) as did
[dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/52509706487)
at `cb8173510a82933a3b510692254af8d8b7642278` (Windows `162452086678`, Linux `162452086950`).
The [argument example](../docs/stdlib/env.md) passed on Linux via native
execution, `yom run` and injected interpreter (`20261229T105544Z-1a9093f2d2f1`).
The owner authorized [five parallel Alpha 4 tracks](phase-05/alpha4-adapters.md)
on 2026-12-29: production environment and arguments, filesystem, process,
JSON and project editor support. Implementation is in progress.
`c6f2076c0503a504884df470afdbf5b46adef41e` passed the remote workspace
check (`20261229T113806Z-00bde23fd887`, `build_exit=0`). The default
compiler bundles the five argument operations. File and environment
lookup, JSON values and project snapshots remain test-only; process
fixtures exercise host behavior. The [Restock example](../examples/restock/)
passed seven Linux CLI cases (`20261229T114219Z-d59210bcb617`).
Both [the adapter checkpoint](https://github.com/yom-lang/yom-lang/actions/runs/52512592077)
(Windows `162461820101`, Linux `162461819760`) and
[Restock](https://github.com/yom-lang/yom-lang/actions/runs/52513318944)
at `6617fe1a8481139ec46983f397c9b33e3830c246` (Windows `162464227711`,
Linux `162464227189`) passed compiler tests and VS Code smoke checks.
Independent review accepted production arguments. Corrections to the
private checkpoints at `81c9e64bbda5229a8921b20b473995d8e1a8bdb5` passed
the workspace (`20261229T115939Z-a365f1fed08d`), synchronized editor
(`20261229T120132Z-68e79af57fe1`) and [dual-host checks](https://github.com/yom-lang/yom-lang/actions/runs/52515918046)
(Windows `162472998116`, Linux `162472997240`). `env.get`, `fs.read_text`
and `fs.write_text` still require compiler and native runtime integration.
Independent re-review **accepted** Restock and all bounded checkpoints
through `81c9e64`. See [checkpoint scope](phase-05/alpha4-adapters.md).

**Alpha 4 integration:** Independent review accepted [project editor support](phase-05/editor-project.md)
through `f8273b8`. The Linux editor profile passed (`20261229T155214Z-74595b5138ba`).
[Both hosts](https://github.com/yom-lang/yom-lang/actions/runs/52557790418)
passed after moving watched fixture cleanup to the launcher (`6e03ede`,
Windows `162616736457`, Linux `162616735992`).

Independent review accepted [process execution](phase-05/process-host.md)
and its FFI through `bc153dc`. The implementation passed the Linux workspace
(`20261229T155910Z-4103e732a1ba`, `bc153dc`) and [dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/52558782622)
(Windows `162620158419`, Linux `162620158896`). `process.run` captures without
a fixed byte cutoff, `run_with_limit` opts into a per-stream budget and
`run_streamed` forwards both streams live. [Interactive children](../docs/ADR-031.md)
and the [SQLite report](../examples/sqlite_inventory/README.md) passed
independent review. The report sends three requests to one Python worker
and checks its exit status. [P5.14](phase-05/P5.14.json) tracks process
evidence; the [Alpha 4 record](releases/v0.1.0-alpha.4.md) tracks release checks.
GitHub prerelease
[`v0.1.0-alpha.4`](https://github.com/yom-lang/yom-lang/releases/tag/v0.1.0-alpha.4)
was published on 2026-12-29T18:21:45Z from
`7dc48580c5c3d205961945476c742c90131f89eb` after Windows/Linux compiler CI,
native conformance and installed-editor qualification passed. Formal
P5.14 completion still awaits P5.13 and the P4 gate.

Production `env.get`, `fs.read_text` and `fs.write_text` are implemented across
compiler, interpreter and native runtime and **accepted** by independent review
through `6765d9920f64294bab4f49fd4200257a24600754`. The final workspace gate
passed (`20261229T131447Z-555a76bc6202`, `build_exit=0`), and
[dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/52528366578)
passed at `6765d99` (Windows `162515136394`, Linux `162515136751`). Restock now
persists its target across invocations.

Production JSON integration at `7e543e369bb9833ee9a2e1820ec87cb641036550`
passed `rbuild --profile check` (`20261229T142801Z-05c9bd9a18b6`) and
[dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/52542459215)
(Windows `162563493550`, Linux `162563493974`). Independent integration review
accepted the implementation with no blocking findings. Formal P5.15 acceptance
awaits P5.14 and P4. Next: [project-aware editor support](phase-05/editor-project.md).

**rbuild flagship:** The owner authorized [RB.01–06](phase-04/RB.01-06.json)
as one planning package for Yom v0.1.0. No port, replacement or change to
the P5.22 subset or phase gates is authorized by this design work.

**Progress:** 120/257 tasks completed. The owner approved Phase 3 on 2026-12-29
after all 40 tasks passed. Phase 4 opens with seven [DX work orders](../docs/PHASES.md#phase-35--developer-experience).
The Phase 4 exit gate is pending.

**Completed:** [P3.37](phase-03/P3.37.json) performance analysis and optimization roadmap independently accepted on the P3.36 baseline: [report](../benchmarks/reports/performance-analysis.md) and reproducible [analysis script](../benchmarks/reports/analyze_baseline.py) separate observations from hypotheses and rank measurement upgrade P0 plus experiments E1-E6.

**Completed:** [P3.36](phase-03/P3.36.json) Linux and Windows native performance baseline independently accepted at `7cfcaea`: committed [per-host reports and raw JSON](../benchmarks/reports/README.md) from Linux rbuild and the [Windows GitHub Actions run](https://github.com/yom-lang/yom-lang/actions/runs/52378405306), with 495 measured samples per host, 45-case verification on each host and zero failures.

**Completed:** [P3.40](phase-03/P3.40.json) pre-release bundled library expansion and diagnostics accepted at `ea2b833` after independent review, Linux rbuild gates and [174 matching Linux and Windows observations](https://github.com/yom-lang/yom-lang/actions/runs/52347213260). The catalog now exposes 18 modules and 155 public functions; `std.env`, `std.fs` and `std.process` await cross-platform OS interfaces.

**Core v0.1 requirement:** [21 standard modules](../docs/STDLIB.md#required-for-core-v01)
as early as prerequisites permit.

**First developer preview:** [Yom v0.1.0-alpha.1](releases/v0.1.0-alpha.1.md)
requires Linux x86-64 and native Windows x86-64 together. [P3.21](phase-03/P3.21.json)
passed [native conformance](https://github.com/yom-lang/yom-lang/actions/runs/52326988524) at `8dcb02e`: 174 Linux and Windows observations matched. Integrated Linux checks passed at `5064338`; independent implementation review accepted at `60ba3ee`.

**Alpha 1 published:** [Yom v0.1.0-alpha.1](https://github.com/yom-lang/yom-lang/releases/tag/v0.1.0-alpha.1) at `bc665c8` on 2026-12-28 passed Linux rbuild check/release/sanitizer gates, GitHub CI, [174-case dual-host conformance](https://github.com/yom-lang/yom-lang/actions/runs/52371369471), and [both-host packaging/clean installs](https://github.com/yom-lang/yom-lang/actions/runs/52371360629). PR #3 independently fixed Windows MSVC auto-discovery and `E0106` linker diagnostics. Independent release-readiness review returned **ACCEPT** and the owner approved publication, recorded in the [release checklist](releases/v0.1.0-alpha.1.md).

**Alpha 1:** [P3.38](phase-03/P3.38.json) Cranelift `speed` accepted at `5064338`. [P3.39](phase-03/P3.39.json) fresh Result transfers accepted at `85513f8` after [174 matching Linux and Windows observations](https://github.com/yom-lang/yom-lang/actions/runs/52333881944).

**Completed:** [External benchmark harness](phase-03/P3.34.json) accepted at 0587a98 after 38 Linux unit tests and 12 self-test checks. Go 1.27.5 installed and smoke-tested on the remote builder.
The [cross-language baseline](benchmarks.md) needs no `std.time`;
the benchmark report does not gate Alpha 1.

**Completed:** [P3.35 equivalent workloads](phase-03/P3.35.json) independently accepted at f9d1ce2. [Actions run 52326988510](https://github.com/yom-lang/yom-lang/actions/runs/52326988510) passed for all five languages on both hosts with `speed` at `8dcb02e`.

**Completed:** [P3.26 bundled imports and loading](phase-03/P3.26.json)
under [ADR-015](../docs/ADR-015.md). `std.math` provides integer `min` and `max`.

**Completed:** [P3.08 Option](phase-03/P3.08.json) under [ADR-016](../docs/ADR-016.md) after round 2.

**Completed:** Bundled modules under [ADR-017](../docs/ADR-017.md):
[P3.27 math](phase-03/P3.27.json), [P3.28 testing](phase-03/P3.28.json),
[P3.29 string](phase-03/P3.29.json). Individual and combined independent reviews passed.

**Completed:** [P3.09 Result](phase-03/P3.09.json) under [ADR-016](../docs/ADR-016.md). All five validation gates and independent review passed.

**Completed:** [P3.10 error propagation](phase-03/P3.10.json) — all five validation gates and independent review passed under [ADR-018](../docs/ADR-018.md).

**Completed:** [P3.30 mandatory Result handling](phase-03/P3.30.json) — all five gates and independent re-review passed under [ADR-019](../docs/ADR-019.md).

**Completed:** [P3.01](phase-03/P3.01.json) — read, mutable and consuming parameters accepted after independent review.

**Completed:** [P3.22](phase-03/P3.22.json) — fixed-array `len`, integer `to_string`
and `else if` accepted after all six validation gates and independent review.
**Completed:** [P3.24](phase-03/P3.24.json) — basic VS Code extension accepted in round 2 on Linux VS Code 1.151.1.

**Completed:** [P3.23 interactive applications](phase-03/P3.23.json) — `std.io.read_line` and `std.convert.parse_int` passed all six Linux gates and independent re-review under [ADR-020](../docs/ADR-020.md).

**Completed:** [P3.13 cleanup control flow](phase-03/P3.13.json) and [P3.14 abort behavior](phase-03/P3.14.json) passed combined Linux validation and individual and integrated independent review under [ADR-024](../docs/ADR-024.md).

**Completed:** [P3.15 destructor validation](phase-03/P3.15.json) accepted at 4c3026f after all three Linux checks.

**Completed:** [P3.16 resource lifecycle fixtures](phase-03/P3.16.json) independently accepted at c2b79a2.

**Completed:** [P3.17 resource invariants](phase-03/P3.17.json), [P3.18 error exits](phase-03/P3.18.json) and [P3.19 predicate helpers](phase-03/P3.19.json) passed all 11 Linux checks at 28f3d7a. Independent [ADR-024](../docs/ADR-024.md) review accepted each task and the combined implementation.

**Completed:** [P3.31 multiline clauses](phase-03/P3.31.json) independently accepted at c2b79a2. All 38 focused tests and workspace gates passed.

**Completed:** [P3.32 outcome guards](phase-03/P3.32.json) independently accepted at 7970559. All 41 focused tests and Linux debug and release workspace gates passed.

**Completed:** [P3.33 failure details](phase-03/P3.33.json) and combined [ADR-025](../docs/ADR-025.md) transfer regressions independently accepted at ab42225. The stronger non-Copy fixture at ca04466 passed in debug and release.

**Completed:** [P3.12 scoped resource blocks](phase-03/P3.12.json) — independent review accepted the implementation under [ADR-023](../docs/ADR-023.md). All 27 focused tests and six Linux gates passed.

**Completed:** [P3.11 resource declarations](phase-03/P3.11.json) — all six Linux gates passed and independent review accepted round 3 under [ADR-021](../docs/ADR-021.md).

**Completed:** [P3.02 Borrow representation](phase-03/P3.02.json) — explicit MIR boundaries for existing parameter borrows, without new source syntax. All five validation commands and independent review passed.

**Completed:** [P3.03 Borrow lifetime analysis](phase-03/P3.03.json) — verifier and ownership safety checks for borrowed projections accepted after round 4.

**Completed:** [P3.20 Target abstraction](phase-03/P3.20.json) accepted after round 2 on the P3.02 baseline. Linux x86-64 GNU remains the only enabled target; Windows is metadata only. Integrated with P3.03; combined validation passed.

**Completed:** [P3.04 Exclusive mutation](phase-03/P3.04.json) — same-call exclusive/read alias rejection accepted after independent review.

**Completed:** [P3.05 Borrow escape analysis](phase-03/P3.05.json) — return, out-parameter and drop escapes rejected in MIR verification; independent review returned ACCEPT.

**Completed:** [P3.06 Enum foundation](phase-03/P3.06.json) — enum declarations, discriminants, payload layout and runtime descriptors accepted after round 2 under [ADR-012](../docs/ADR-012.md).

**Completed:** [P3.07 Pattern matching](phase-03/P3.07.json) — the fix for incomplete payload state at control-flow joins passed all five validation gates and fresh independent review.

**Completed:** [P3.25 Built-in name protection](phase-03/P3.25.json) passed isolated and integrated reviews, including match bindings.

The owner moved
[shared target support](phase-03/P3.20.json) and [native Windows x86-64](phase-03/P3.21.json)
into Phase 3, before advanced memory work. These are not part of P3.01.

1. [Core guide](../docs/CORE.md) — what people and coding agents should learn.
2. [Working plan](../docs/WORKING_PLAN.md) — release milestones, benchmarks and what waits.
3. [Progress and gates](progress.json) — authoritative counts and approvals.
4. [Detailed roadmap](../docs/PHASES.md) and [task index](roadmap.json) — dependencies and work orders.

## Stabilization queue

| Work order | Outcome | Position |
|---|---|---|
| [P2.19](phase-02/P2.19.json) | Prevent builds from overwriting source files | Completed |
| [P2.20](phase-02/P2.20.json) | Use consistent storage for nested aggregates | Completed |
| [P2.21](phase-02/P2.21.json) | Reject hidden effects in contracts and invariants | Completed |
| [P2.22](phase-02/P2.22.json) | Protect nested fields from unchecked mutation | Completed |
| [P2.23](phase-02/P2.23.json) | Prevent mutation through read-only buffer parameters | Completed |
| [P2.24](phase-02/P2.24.json) | Bound parser recursion and default expansion | Completed ([ADR-007](../docs/ADR-007.md)) |
| [P2.25](phase-02/P2.25.json) | Correct evaluation order, spans and parser limits | Completed ([ADR-008](../docs/ADR-008.md)) |
| [P2.26](phase-02/P2.26.json) | Close borrow overlap and verifier gaps | Completed |

**Phase 2 gate: approved by the owner.** The
[consolidated review](../docs/phase-2/REVIEW-CONSOLIDATED.md) initially
requested changes R1-R3; [P2.26](phase-02/P2.26.json) resolved them and a
fresh independent re-review returned **ACCEPT**. P2.01-P2.18 were then accepted
in dependency order. Phase 3 begins only after the application-first
Milestone 2 sequence.
[ADR-006](../docs/ADR-006.md) remains a proposal, not an approved decision.

## Before starting work

Read the task JSON, confirm its dependencies and gate, and check the working
tree. If this summary differs from the ledger, follow the ledger and correct
this page. Follow [root instructions](../AGENTS.md) and
[review rules](../docs/AGENTS.md). Use `rbuild` only for builds and tests.

The Lead updates this page when the active task, blocker or milestone changes.
Keep detailed commands, evidence and verdicts in the task JSON rather than
copying logs or totals here.
