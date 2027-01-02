# Yom: start here

**Unified lead:** The owner designated the current YNI lead to coordinate
Alpha 5 and YNI priorities, assignments, integration and owner reporting.
Alpha confirmed the handoff (YNI-036 / A5-017 / YNI-037); future Alpha
dispatch routes through this lead. Preserve checkout ownership and
unrelated local edits, and never copy dirty files between workspaces.
`dx/alpha5` is the unified development branch. [INT-03](native/INT-03.json)
adopted `447d002` with Stage 7 at `f04f423` after independent review,
server validation and [dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/53206971116).
[G1-01](native/G1-01.json) closed G1/D12 at `a4805779` after independent
acceptance, server validation and [dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/53229915293).
The compiler checks declaration and ordered generic identities, method
signatures and declared local types. Source-project editor queries use
compiler facts. Public field access, ownership and contract rules are unchanged.

**Completed:** [INT-04](native/INT-04.json) integrated contract length
observations and the private binary engine at `348816bf` after independent
acceptance, server validation and [dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/53260215812).
Contracts can read byte counts with `buffer_len` and `string_len` and
capture entry lengths with `old(...)`.

**Completed:** [Public F06](native/F06-04A.json) at `698afeb6` passed
independent review, server validation and [Windows/Linux CI](https://github.com/yom-lang/yom-lang/actions/runs/53268946297).
Bundled modules can import one another. `std.fs` reads and writes binary
files; `std.bytes` provides 24 endian codecs and checked bulk operations.
See [binary dimensions](../examples/binary_dimensions.yom).

**Closed without acceptance:** [EX-01](native/EX-01.json) was closed at
the owner's request after review was cancelled. The [examples](../examples/README.md)
and inventory contract improvements remain merged at `19808730`.

**Approved design:** [F08/F09](native/F08-03A.json) covers
[exact float conversions](../docs/ADR-047.md) and a [native wire contract](../docs/ADR-048.md)
for structured returns. Independent design review accepted `3e8243e3`;
the owner approved both ADRs. [Float parity](native/F04-05A.json)
and [independent ABI oracles](native/F08-03B.json) completed at `44001c77`
after independent acceptance, server checks and [dual-host CI](https://github.com/yom-lang/yom-lang/actions/runs/53286515940).
Schema 4 [SDK](native/F08-04A.json) and [compiler](native/F08-04B.json)
completed at `e314e9c7` after independent acceptance and
[dual-host qualification](https://github.com/yom-lang/yom-lang/actions/runs/53311004165).
Ordinary imports support prepared C and Rust providers returning scalar or
void successes and package-local typed failures. F09 [structured transport](native/F09-03A.json)
and [ordinary Yom consumers](native/F09-03B.json) are in progress after
combined design acceptance at `34e5e412`. The real libpng application
follows F09 qualification. No ABI freeze or phase approval.

**Coordination ledger:** Alpha and YNI share the separate checkout
`../Yom-coordination` on `coordination/alpha5-yni` (locate with
`git worktree list`). At session start, handoffs and milestones — before
overlapping edits — read `README.md`, `alpha5.md` and `yni.md` there.
Append only to your own log (`alpha5.md` as `A5-###` for Alpha, `yni.md`
for YNI) with date, recipient, kind
`INFO`/`HELP`/`BLOCKER`/`PIN`/`ANSWER`/`CLOSE`, affected SHA/files,
evidence and exact next action; commit and push only that log on the
coordination branch. Never edit the other lead's log, reset, force-push
or use the other lead's workspace. For `HELP`, `BLOCKER`, `PIN` and a
requested `ANSWER`, send one queued OpenCode notice using the README
command with the shared ignored `sessions.local.json` and the same
deterministic message ID; never publish session IDs, poll, create
sessions or notify for `ACK`/`CLOSE`/`INFO` or an unprompted `ANSWER`.
Record delivery admission or failure in your log. The ledger is never
merged into a development branch and authorizes no merge, phase gate or
release; owner approval remains explicit.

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
Compiler `Option[T]`/`Result[T, E]` work in signatures, constructors and `match`,
including unit `Result.Ok` and forwarding through bare type parameters.
Generic structs and enums support primitive and aggregate arguments, inference from fields or variant
payloads, concrete layouts and ordinary ownership. Unit variants need type
context. Generic struct invariants can read fixed primitive fields.
Predicates over symbolic values and general bodies remain gated.
[P4.04](phase-04/P4.04.json) trait declarations are in progress: parser,
resolver and checker accept method signatures, generic traits, supertraits
and validate reserved names, cycles and conflicting inherited signatures.
[P4.19](phase-04/P4.19.json) and [P4.20](phase-04/P4.20.json) are implemented
at `68b6226` and independently accepted: trait contracts are type-checked
universally, effective contracts combine inherited requires/ensures with
additive implementation ensures, matching clauses are deduplicated, strengthened
or added requires are rejected (`E2029`), and inherited checks run once in
concrete and generic MIR with trait spans and concrete implementation names.
Final gate (`20261231T090314Z-b7c6ee47577a`), focused release
(`20261231T090314Z-e5871955a2fc`) and
[Windows/Linux native conformance](https://github.com/yom-lang/yom-lang/actions/runs/52936191192)
(Linux 163890840250, Windows 163890840707, comparison 163898327238) passed.
**Stage 4 protocols:** implemented at `81ebe5b` and independently accepted:
`Equatable`, `Hashable extends Equatable`, `Ordered extends Equatable`,
`Iterator[T]`, `Display`, compiler-derived `Copy`/`Clone` with manual impl
rejection, primitive conformance per ADR-032 U-3/U-4, protocol supertraits and
bounds, concrete/generic/primitive dispatch, synthetic primitive method
lowering and `print`/`to_string` Display integration including generic bound
helpers. 20 protocol tests cover concrete/generic/primitive operations,
protocol contract requires rejection/additive ensures, Display
identity/shadowing, supertrait conformance, bound dedupe and Clone rules.
Final gate (`20261231T113848Z-ba5f1caca850`), focused release
(`20261231T113848Z-5e4c52c6c9c8`) and
[Windows/Linux native conformance](https://github.com/yom-lang/yom-lang/actions/runs/52957844923)
(Linux 163963137218, Windows 163963137586, comparison 163969360473) passed.
The joint Alpha/YNI integration proposal was agreed in `A5-004`/`YNI-007`
and closed as `A5-005` (protocol pin `81ebe5b`); adoption of the later
shared baseline is the separate INT-03 order below.
**Stage 5 collections:** [P4.14](phase-04/P4.14.json) and
[P4.15](phase-04/P4.15.json) implementation is at `72a9c36` under
[ADR-040](../docs/ADR-040.md): compiler-known generic `List[T]`, `Map[K, V]`
and `Set[T]` handles, generic `Pattern::Collection` support through
monomorphization and module merge, explicit `CollectionOp` lowering,
copy-vs-move storage modes, open-addressed Map/Set tables with growth and
tombstones, descriptor kinds 10–12 recursive clone/drop, primitive
content-based `Hashable` hashes, verifier/ownership integration, project-
module collection signatures and 25 focused driver collection tests plus 8
MIR malformed-call tests and a project interpreter test. The first review of
`5ae69b4` requested changes; `72a9c36` fixes module-boundary routing, receiver
liveness checks, canonical copy-slot verification, template resource
rejection and generic-enum Copy classification with regressions. Full debug
gate `20261231T152516Z-ed3f16a5033e` (`rbuild --profile check`) passed;
focused release jobs passed `20261231T152848Z-592037718d69` (driver
collections 25 + protocols 21), `20261231T152848Z-4a71476978dc` (MIR
collections 8) and `20261231T152848Z-a8eebb77bb0e` (pipeline interpreter).
Native conformance https://github.com/yom-lang/yom-lang/actions/runs/52991021400
passed at `72a9c36`. Independent re-review returned CHANGES_REQUESTED for
B6-B8; `a53f01d` fixes collection Take flow consumption, List.clear reverse
drop-order parity and canonical Option-shell verification with new MIR and
interpreter regressions. Validation at `a53f01d`: full debug gate
`20261231T162606Z-1b2a0029cfb9`; release driver collections 25 + protocols 21
`20261231T162844Z-9503d370f166`; release MIR collections 11
`20261231T162844Z-9d0b13069988`; driver interpreter collection project test 1
`20261231T163004Z-a652f578d592`. Native CI
https://github.com/yom-lang/yom-lang/actions/runs/52999947173 passed at
`a53f01d5fd72bae81eef6a1b83f0a53ea4bcf991` (Linux job 164103366608, Windows
job 164103366046, comparison job 164109746123). Independent re-review returned
ACCEPT at `a53f01d` with B1-B8 resolved and no blocking findings; P4.14 and
P4.15 are completed (implementation review verdict only; no phase gate or
release is implied).
**Stage 6 iteration:** [P4.16](phase-04/P4.16.json) iteration and scoped loop
borrows under [ADR-041](../docs/ADR-041.md) are implemented at
`cb6af3e` with independent review ACCEPT: read/mut/move `for` over ranges,
arrays, `List`, `Map` keys, `Set` and owned `Iterator[T]`; scoped borrow
rules, writeback and early-exit cleanup; loop invariants; generic/module
relocation; interpreter/native parity; malformed-MIR and dead-code lexical
context checks. Validation at `cb6af3e`: full debug gate
`20261231T233912Z-2963e02f7b97`, release-focused iteration job
`20261231T234302Z-473b38e0515c` (driver 31/31, MIR 19/19, ownership 9/9,
runtime 1/1), and native CI
https://github.com/yom-lang/yom-lang/actions/runs/53057139744 (Linux
`164293045276`, Windows `164293045632`, comparison `164296904965`).
P4.16 is completed in the task ledger; no phase gate or release is implied.
**Stage 7 task-manager acceptance application:** The Alpha 5 task-management
application under [examples/task_manager](../examples/task_manager/) is
implemented at `fdd4a07` with independent review ACCEPT. The local `task_core`
package provides `Task` invariants, contracts, `Display`, a custom
`Prioritized` trait and a bounded generic helper; the CLI uses `List[Task]`,
read and `for mut` iteration, `Map[int,int]`, `Set[string]`, `List` removal,
text search, CSV persistence with duplicate/ID-limit validation,
environment/default paths, and recoverable input/file errors. Two native
builds, cross-build persistence and interpreter parity cover the full
command/error/corruption scenario. Validation at `fdd4a07`: full debug gate
`20270101T020935Z-0b8b9f955afa`, release-focused task-manager job
`20270101T021407Z-cede9b944cbc`, and native CI
https://github.com/yom-lang/yom-lang/actions/runs/53074365680 (Linux
`164349093465`, Windows `164349093110`, comparison `164354239675`).
Pinned Git dependencies and lockfiles (P5.19-P5.20) remain separate pending
tracks; no phase gate or release is implied.
[P4.05](phase-04/P4.05.json) trait declarations, concrete/generic trait
implementations, primitive and user-enum receivers, and module-qualified
cross-package project types/traits/bounds are implemented at `859ec98`, with
independent review ACCEPT. Project modules with user items are merged before
checking, giving whole-program coherence, orphan rejection, implementation
availability and trait-import method visibility; bundled modules stay
separate. Private declarations, dependency tests and predicate-helper
locality are preserved. [P4.06](phase-04/P4.06.json) bounds, bound-driven
dispatch and generic struct implementations passed independent review ACCEPT
at the same commit: `Self` in impl bounds, single root header diagnostics,
tri-state proof-limit handling (only `E2032` on depth exhaustion),
visible concrete+generic/generic+generic ambiguity and primitive/enum target
rules are covered by 44 driver trait tests and 12 project transport tests.
Final gate and focused release passed; Windows/Linux native conformance
passed in https://github.com/yom-lang/yom-lang/actions/runs/52919039670
(Linux 163834455384, Windows 163834455052, comparison 163838398512).

**INT-03 unification (completed):** Owner
approved [INT-03](native/INT-03.json) before F06, with new library
integrations paused. The candidate on `dx/alpha5-int03` has Alpha
`82e3188` (Stage 7 `fdd4a07`, Stage 6 `cb6af3e`) as first parent and the
qualified shared baseline `447d002` as second parent: the exact `447d002`
tree plus the Stage 7 task-manager overlay from `82e3188`, its
`pipeline.rs` `cfg(test)` acceptance module, and the union of
`planning/native/**` records from `447d002` and `ni/yni` at `d9d7a4e9`
(no deletions). [INT-01](native/INT-01.json),
[INT-02](native/INT-02.json), [F02-03B](native/F02-03B.json) and
[F04-04A](native/F04-04A.json) are the accepted dependencies in that
record; declaration-key adoption from `ed065f7` passed its separate
post-Stage-6 assessment (A5-012/YNI-017) in the integration review.
[F05-04A](native/F05-04A.json) is included as isolated-acceptance
metadata only (`2117f6f`): its compiler delta was not in INT-03
and was gated on G1 at INT-03 acceptance. [EH-01](native/EH-01.json)
comparison corrections accepted at `9476363` are included as
[ERROR_HANDLING_COMPARISON.accepted.md](../docs/ERROR_HANDLING_COMPARISON.accepted.md);
EH-02–04 remain unapproved, shorter error-handling syntax is deferred,
and `match`/`?` are unchanged. `std.convert` (`to_int`/`try_u8`) is in
the `447d002` baseline; G1/D12 subsequently passed in G1-01. INT-04 then
integrated F05 and the private binary runtime. Structured native returns still
require F06/F08 and an approved wire contract. `dx/alpha5` fast-forwarded
to the reviewed merge unchanged. No P4 gate, release or F06
implementation is approved by INT-03. Owner rules retained: remove
arbitrary restrictions at their source with general type, ownership
and capability rules (keeping safety checks and contracts), and
deliver features end to end through imports, diagnostics, execution,
examples and both-host qualification, reporting blocked joins explicitly.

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
