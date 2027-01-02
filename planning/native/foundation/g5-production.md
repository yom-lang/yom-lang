# F09 executable join — ADR-048

F08-03A handoff, F09 steps 1–4 and 09a–c. Unified base
`b19ff007cb549977f86b77e913e4a6f1808b312e`, P3 approved. No new syntax,
ABI, dependency, contract exception or release. Read F09.md, execution.md,
outcome-schema.md, ADR-048 (controlling), ADR-044–047, CONTRACTS and ADR-002.
Use the F08 descriptor grammar: **outputs** only gain structure; inputs
remain read-only fixed-width scalar, bool, string or buffer. Preserve
schemas 1–3, scalar/void, marker, digest and staging checks. No implicit
provider build, foreign execution in interpreter or library-specific logic.

## Shared boundary and failing case

`native-lab/foundation/cases/F08/image.json` plus the generated C adapter
and SDK v4 image provider packaged as picture.a (provider source removed):
server baseline `yom check main.yom` on `g5-image.yom` exited 1, E2024
at 1:1, `exports.decode.result: unsupported structured transport`.
After: `Result[picture.RawImage, picture.NativeFailure]`, ordinary import,
one call for bytes 00ff00, exit 0 stdout `2\n1\n8\n`, pixels exactly
ff0000ff00ff00ff. Use existing independent F08 expected.json frame, not
the SDK to generate expectations. Repeat with Rust. Existing F09
vectors.py and check.py remain read-only independent logical expectations.

## 03A — plan, verification, conversion and rollback

Replace the structured rejection only after all budgets, names, references,
required keys and declaration collisions validate. Keep descriptor E2024 at
import with field path. Use one immutable bounded tree of ordered field
IDs, active parent, scalar width/type, slice kind/capacity, optional and
slot offsets derived per ADR-048; no serialized user offsets. Keep plan
outside Copy hot-path handles. Intern public package-local records once
per identical definition, in first encounter order (sorted exports,
depth-first fields), after reserved F08 type ordinals 0/1. Repeated records
share type identity, not wire offsets. Nested optionals map to ordinary
Option; slice leaves to owned buffer/string; support legal root slice,
optional and record, including repeated/nested records and scalar-only
records. Do not assign new primitive stand-ins. Project checker facts via
G1 across source relays and both compiler production paths.

Bind exact resolved operation, target, layouts, type/field identities,
Copy properties, Result and all Option specializations before lowering.
Verify independently against trusted facts including unreachable calls.
Reject missing/conflicting operations, swapped equal-layout records across
packages, changed field order, forged offsets/capacities or success/option
symbols and cleanup substitution (E9000, no emission). No span authority.

One initialized, off-stack bounded frame, one provider call. Follow
ADR-048 byte layout and outcome-schema R1–R7, C, W and P. Validate active
payloads completely before conversion. Stage all owned leaves privately
in declaration order; only construct shells after fallible leaf work,
or cover each extra private acquisition with rollback. Use established
counted UTF-8 and allocation/trap semantics. Rejection after S0 or any Ai
publishes Protocol(0,None) only, reverse prefix drop then S0; require
zero live delta. Success transfers each active owner once. Keep scratch
through source wrapper checks in calling scope and release after local
owners on normal, `?`, return, match, loop/continue/break exits. Never
read inactive tags, lengths, text or padding. Do not suppress contracts.

`crates/yom-driver/tests/f09_transport.rs` tests `f09_` with independent
handwritten provider and instrumented production runtime/emission like
F08, no shipped failpoint. Cover all 21 named F09 vectors (use fixed u32
dimensions, u16 HTTP status, i32 codes), exact active reads, single call,
owner counts and reverse cleanup including S0/A1/A2/A3; poison inactive
subtrees, test unset and 2 at each active marker, invalid second text,
overclaim, zero capacity, present-empty, absent, NUL, invalid UTF-8,
and nonsuccess status with poisoned frame. Test root slice, optional
record with optional child, reused records, two packages, forwarding and
failure-path scopes. Keep exact/one-over limits and negative descriptors.
`crates/yom-mir/tests/f09_transport.rs` exercises the verifier negatives.
No reliance on 03B files; use a minimal ordinary wrapper to check that
width 3 rejects before publication and scratch is released last.

## 03B — independent source consumers and generated integration

Separate worktree. Only accepted SDK and F08 harness needed for preparation;
no dependency on 03A internals. Reuse F08 isolation and preparation by
extracting parameterized helpers in its consumer.py; retain default command,
controls and outputs. F09 consumer.py runs separate fresh roots per
language and fixture, same Yom source for both. Do not combine Rust static
archives. Delete preparation trees before consuming. Keep network denial,
recorder controls, check/test/build/run and built executable checks on
both hosts. No mock success on the baseline: provide `--prepare-only`
to check digest/marker/package inventory and stop before CLI invocation.

Use SDK v4 image and nested providers unmodified. Image root runs the
shared failing case plus tests, and a source `png` wrapper over `picture`
with `pub fn decode(data: buffer) -> Result[Image, ImageError]`. Image
has width/height `int` and pixels `buffer`. Only `picture.RawImage` keeps
wire `u32` dimensions. Both 03A and 03B widen using `convert.to_int` in
ordinary wrapper code, validate in the calling scope with ADR-048's
division-first guards before construction and store the widened values.
Keep this short-circuiting invariant on the public Image declaration:

```yom
    invariant self.width > 0 and self.height > 0 and buffer_len(self.pixels) % 4 == 0 and (buffer_len(self.pixels) / 4) % self.width == 0 and (buffer_len(self.pixels) / 4) / self.width == self.height
```

No conversion calls in predicates or changes to purity. Check all six
ADR-048 arithmetic cases: (2,1,8) publishes with exact pixel contents;
(3,1,8), (0,1,8), (2,0,8), (4294967295,4294967295,8), (2,1,7)
return InvalidResponse without constructing Image or trapping. Separately
exercise direct construction with the same cases in isolated programs:
valid passes, each invalid exits 1 with `invariant failed`, not a division
trap. These direct controls were reproduced with the accepted F08 CLI.
03A tests actual malformed provider responses with one call and balanced
cleanup; 03B may feed synthetic raw values to the same validation code.

Error records expose kind enum, i32 code and Option[buffer] detail,
preserving unknown code and owned detail. Map Transport, Protocol,
InvalidResponse, Domain 1 InvalidImage, 2 TooLarge, other Unknown with
original code. No width/height replay or application packet unpacking.
Nested root prints `AB\n` and checks Measurement true/1.5/AB, Pair A/B,
ids 0/1/2 absent/empty/a-NUL-b, 14–16 domain detail, 18–20 transport,
21 protocol. Add independent synthetic `web` SDK description and C/Rust
providers `fetch(id:i32)` returning Response(status:u16,body:buffer
capacity 1), detail capacity 2. Source wrapper maps 1 Timeout and
987 Unknown with bytes 00ff. Cases 0..5 respectively 404+empty success,
Timeout, unknown, transport 3, status 99 and 600 InvalidResponse. Print
`404\n` and assert remaining cases. Both wrappers must assert all three fields:
wrapper-generated InvalidResponse (including HTTP 99/600) is `(0,None)`,
Protocol `(0,None)`, Transport `(original status,None)`, and every mapped
or unknown Domain preserves the original signed code and exact optional
detail (including Some(empty)). HTTP 1 Timeout has None; 987 Unknown
has Some(00ff). Add web id 6 returning unknown status -1 for Protocol.
Test PNG 1/2/987 mappings with None/Some(empty)/Some(00ff) respectively
and Transport 3 and Protocol via wrapper mapping tests. No retries,
reclassification of provider status or leaked detail on rejection.
All stdout checks apply to run and
built binary; nonzero exit, missing tests or preparation during consumption
fail. 03B full execution gated on joined compiler; neither task unlocks
dependents before combined acceptance.

## Lead join

Lead owns `.github/workflows/windows-native.yml` and ledger. Run 03B
consumer beside F08 debug/release in Linux and x64 MSVC jobs, `python`
and `.exe` on Windows. Clean joined server: cargo fmt --all -- --check;
cargo check --workspace --all-targets --locked; cargo clippy --workspace
--all-targets --locked -- -D warnings; cargo build --workspace --locked;
cargo test --workspace --locked --no-fail-fast; cargo test --release --locked
--workspace f09_; python3 -B native-lab/sdk/yni/check.py; python3 -B
native-lab/foundation/cases/F09/check.py; both offline consumer commands.
Keep historical F01 baselines untouched. Require independent implementation
review and dual-host comparison. Roll back joined activation together, no
fallback. Real pinned libpng application follows F09 acceptance, separate
from synthetic 09a. PNG-01 stays unchanged.
