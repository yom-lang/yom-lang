# F08 production join: 04A SDK and 04B compiler

Base `941d9076a93e76ca7befd4daff417f64bd17caa5` on dx/alpha5. Phase 4,
P3 approved. Owner-approved ADR-048, F08 steps 2–5 and 08a–d govern.
ADR-047 and both independent ABI directions qualified. Two independent
worktrees, one joined review and qualification. Neither writer changes
the other side, CI, manifests, shared oracles or the ledger. Lead owns
integration. Roll back the join, never fall back to another schema.

## Reader/writer agreement

Use the complete ADR-048 grammar and budgets on both sides. Preserve schema
1–3 behavior, generators and fixtures. Sorted export keys, declaration
order inside each export. For schema 4 use the current Yom lexer keywords,
not a provider-language keyword blacklist (positional provider identifiers).
Package/export `[a-z][a-z0-9_]*`; input/field/record ASCII Yom identifiers;
reject reserved type collisions, `NativeFailure` and `NativeFailureKind`
record declarations. No naming special cases for examples. Every type
position must be callable; reject invalid descriptors before publishing.
Retain strict duplicate detection before object materialization. A root
container counts as level one; the root type counts as one type node.

Explicit `generate.py INPUT NEW_DIR` publishes adapter.c, adapter.rs,
exports.json and documented provider declarations/helpers atomically.
exports.json = canonical compact sorted ASCII JSON + LF of exactly
abi_major, exports, package, schema. Native preparation adds target, artifact,
system_libraries as before. No implicit tool execution. Cross-check signature
before linking as follows (implementation of ADR-048's prepared-plan check):
both generated adapters embed one retained byte array consisting of ASCII
`YNI4-PLAN:` followed by 64 lowercase hex characters (SHA-256 of canonical
SDK document including ownership, panic and LF), then a NUL. Keep it
outside debug-only data, unique external symbol scoped by package. Compiler
reconstructs that document from validated descriptor plus the fixed SDK
policies, requires the matching marker in digest-verified artifact bytes
before publishing plans. Reject absent, malformed or conflicting plan
markers at artifact.path (E2024); no CLI tools. Check against prepared
object and archive, including after staging digest revalidation. This
detects accidental drift, not dishonest foreign code; it is not a signature
of trust or a substitute for independent ABI checks and artifact identity.

At explicit preparation bind every provider function to its generated
typed declaration (C typed function pointer plus matching prototype,
Rust typed `fn` assignment). Deliberately omit a declaration or alter a
parameter width in each language: preparation must fail, not produce a
usable package. No provider invocation for this check.

The marker is not a grant. Intern a trusted operation by resolved package
instance, target, schema and ABI major, exact symbol and normalized signature;
retain its artifact digest and package plan digest. Resolve a call to this
ID once before HIR and bind its expected operation independently of the
candidate MIR. Two same-signature calls to distinct exports are not
interchangeable, even when both are granted. A diagnostic span cannot
authorize a call. Verify against immutable facts, not a second copy supplied
by the candidate. Exercise both plan substitution and call-target swapping.

NativeFailureKind (Transport, Protocol, Domain in declaration order) and
NativeFailure (fields in ADR-048 order) are public declarations of the
defining native module, not global compiler nominals. Reserve type ordinals
0 and 1 respectively in that module's type namespace before user records.
Use G1 identity and importer-side layout/ownership, not the legacy
`CanonicalType::Nominal(CompilerNominal)` shortcut. Test two packages `a`
and `b` with identical `version()` signatures: forwarding `a`'s error
through a source relay retains identity, substituting `b`'s error must
fail type checking and forged MIR verification. Both must coexist.

## Fixtures and sequencing

`native-lab/foundation/cases/F08/` is read-only. `scalar.json` canonical
digest `142a185051f49abf7cb4f1a7c7b6d610e4f7f0ed38a451c64dc7e989104e57ac`;
`image.json` digest `1a41846bc523b4929d637ca425a89774280cfff80b5446dc27bf8b8c2b7ef492`.
Use `oracle.c`, `oracle.rs` and `expected.json` independently, never
generate expectations from the implementation. SDK builder supplies
`native-lab/sdk/yni/fixtures/v4/scalar/{provider.h,provider.c,provider.rs}`
with the same six scalar semantics as the accepted probes. Compiler tests
use handwritten providers and a fixture marker independently; Lead adds
the joined consumer check with the generated providers before validation.
No implementation relies on the other writer's working copy.

G4 enables scalar and void successes, read primitive, string and buffer
inputs, and **full** ADR-048 NativeFailure including owned optional detail.
Check, test and build through ordinary packages. Under ADR-048's current
descriptor grammar, inputs are fixed-width scalars, bool, string or buffer
only. SDK and compiler must reject record, optional, bounded-slice object
and void inputs at `exports.<name>.inputs[i].type` with no partial output
or plan. The ABI flattening notes do not authorize a new input grammar;
any future compound inputs require an ADR decision. SDK and descriptor
planner cover structured outputs. Non-scalar, non-void success on the
compiler must fail closed at import until F09 activation (E2024 with export
path and unsupported structured transport, no partial declarations).
F09 reuses the same plans, completed G4 and public F06; no PNG exceptions.

### G4 rejection and lifetime gates (04B)

In `crates/yom-driver/tests/f08_transport.rs` require a native
`f08_recoverable_cleanup` test on both hosts and profiles. Use a test-only
instrumented runtime or emission harness, not a user-visible flag, emitted
production failpoint or alternate mock transport. For a provider returning
Domain(987) with present detail 00ff and again with present empty detail,
inject recoverable **conversion** rejection after each acquisition:

* S0 is initialized scratch. At conversion entry after the single call,
  before acquiring any owner, reject: acquire S0, call, reject, drop S0.
* A1 is the fresh detail buffer. Reject immediately after acquiring A1:
  acquire S0, call, acquire A1, reject, drop A1, drop S0.

Both produce only Err(Protocol,0,None), zero partial success/domain
publication, one invocation, no double free and zero live delta after the
consumer exits. Without injection transfer A1 once, drop once before S0
on local handling; absent detail acquires no A1. Check loop backedges,
forwarding and `?` exits separately, distinguishing moved owners from
locals. For scalar/void success repeat S0-only rejection. Cover any extra
private conversion owner with its own injection and exact reverse-prefix
cleanup. Allocation aborts are not recoverable injections. Interpreter
must reject foreign execution before acquiring anything.

### Joined consumer (Lead, not either builder)

Lead owns `native-lab/foundation/cases/F08/consumer.py`,
`native-lab/foundation/cases/F08/consumer.yom` and the qualification step
in `.github/workflows/windows-native.yml`. After `cargo build --workspace
--locked`, run `python3 -B native-lab/foundation/cases/F08/consumer.py
target/debug/yom` (Windows: `python -B native-lab/foundation/cases/F08/consumer.py
target/debug/yom.exe` in the x64 MSVC environment). Repeat with release
CLI in release CI. The script alone explicitly generates and compiles the
scalar fixtures, C then Rust, into separate temporary archives and prepares
native.json with verified digest and target. Delete preparation trees.
For each run a fresh consumer root contains only Yom application source,
manifests, descriptor and archive. Use the same `import picture` source;
check, test, build and run with ordinary CLI and execute the built artifact.
Require exits 0, actual version/length/boolean/flush assertions, stdout
`1\n0\n3\n` for both execution paths, no truncation or relinking a provider.

For consumption only, block network egress for CLI and descendants with
inherited Linux socket restrictions or equivalent isolated hosted Windows
policy covering the temporary binaries and permitted tools; never change
shared host policy. Require a negative network control, not proxy settings.
Prepend failing logging shims for cargo, rustc, provider builders, Python
and build scripts; keep native linker tools available. Exercise recorders
as positive controls, clear logs, then require zero recorded invocations.
Missing isolation, tools or controls fail qualification. No provider
preparation in check/build/test/run, no downloads or runtime library search.

Shared negative fixtures: reorder keys; reject duplicate nested mode, unknown
key, missing result, schema 5, boolean/negative capacities, `take`, `mut`,
`requires/test/import`, wrong symbol, int/float aliases, duplicate inputs
and fields, recursive record, conflicting same-name records, nested void.
Accept `ok`. Test exact and one over each ADR-048 bound (including 31 vs
32 one-word inputs plus frame; a slice uses two). No partial files or
declarations. Existing malformed schema 4 legacy-shaped fixtures must
still reject; update obsolete version-only anchors to schema 5.

Lead on clean joined revision: cargo fmt --all -- --check, cargo check
--workspace --all-targets --locked, cargo clippy --workspace --all-targets
--locked -- -D warnings, cargo build --workspace --locked, cargo test
--workspace --locked --no-fail-fast, cargo test --release --locked
--workspace f08_, python3 -B native-lab/sdk/yni/check.py, python3 -B
native-lab/foundation/check.py --all and dual-host windows-native.yml.
The last Python command is a historical comparison only, not a current
acceptance oracle (see value-wave.md). Preserve its 62c56ff expectations.
Compare all 31 inputs against the accepted pre-F08-production baseline:
use check.exercise for the 27 CLI cases and compare validate return values
or ValueError messages for the four SDK inputs. Require no new differences.
Require integrated generated C/Rust consumer on Linux and MSVC, unchanged
legacy tests and individual and combined acceptance before F09.
