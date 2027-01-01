# Prepare and qualify a native package

## Explicit preparation

Use only approved remote builders. In this checkout inspect `rbuild --print-config`
and `rbuild --dry-run` in the assigned isolated staging project before sync.
Verify the source, container, Cargo home and target are separate from language
work. Include `.agents/skills/yom-yni/` when staging examples. Stop if isolation
or the builder is unavailable; follow root `AGENTS.md` diagnostics.

1. Pin and verify upstream inputs before extraction or compilation. Review
   build scripts and transitive licenses. Keep preparation separate from
   checking, building, running, testing and editor operations in Yom. None
   may implicitly invoke Cargo, fetch dependencies or run provider builds.
2. In a trusted single-writer temporary directory, run the generator with
   an absent destination. For example, from the staged root on Linux:

   ```text
   rbuild python3 native-lab/sdk/yni/generate.py native-lab/zlib/zlib.json /tmp/yni-zlib-first
   rbuild python3 native-lab/sdk/yni/generate.py native-lab/zlib/zlib.json /tmp/yni-zlib-second
   rbuild diff -r /tmp/yni-zlib-first /tmp/yni-zlib-second
   ```

   Use fresh paths for each run and substitute your declaration. Compare
   `adapter.c`, `adapter.rs` and `exports.json` byte for byte. Also reorder
   JSON keys as in [the SDK check](../../../native-lab/sdk/yni/check.py).
   Compile only one adapter. Deterministic glue does not imply reproducible
   archive bytes across toolchains.
3. **C:** provide exact prototypes in `provider.h`. Compile the adapter and
   provider as C11 with `-Wall -Wextra -Wstrict-prototypes -Werror` or MSVC
   `/W4 /w14255 /WX /MT`. Reject unspecified prototypes and function pointer
   casts. On Windows use `/MT` for upstream units and the probe too. Inspect
   each object with `dumpbin /directives` before archiving: require `LIBCMT`
   and reject dynamic or debug CRT directives, including mixed directives.
   Combine objects and required upstream units with `ar` or `lib`.
   Follow [compile_archive](../../../native-lab/zlib/check.py).
   **Rust:** expose the safe functions under `provider`, include generated
   `adapter.rs` at crate root and use a standalone locked `staticlib` with
   release `panic = "abort"`. In the explicit host preparation step run
   `cargo rustc --release --locked --target <host> -- --print native-static-libs`.
   Follow [prepare](../../../native-lab/http_body/check.py); validate the
   reported libraries, never forward arbitrary flags.
4. Merge the **generated** `schema`, `abi_major`, `package` and `exports`
   with the exact host `target`, `artifact` (`path` and lowercase `sha256`
   of final bytes) and optional `system_libraries`. Use at most 64 unique
   bare names matching `^[A-Za-z][A-Za-z0-9_]*$`; reject paths and flags.
   Use strict JSON with no duplicate/unknown keys. Both descriptor and
   artifact must be regular files resolved inside the package, with relative
   paths and no `..` or symlink escape. See [ADR-034](../../../docs/ADR-034.md)
   and [ADR-035](../../../docs/ADR-035.md).
5. Remove the preparation tree before consumer checks. Test a dependency
   containing just `native.json`, the archive and this `yom.toml` (replace
   name/version together with the declaration):

   ```toml
   schema_version = 1
   [package]
   name = "zlib"
   version = "0.1.0"
   [native]
   descriptor = "native.json"
   ```

   No native package `entry`. In the neighboring app manifest set
   `[package]` with its own name, version and `entry = "main.yom"`, and
   `[dependencies]` with `zlib = { path = "../zlib" }`. From the app run
   `yom check main.yom`, `yom build main.yom -o consumer` (use `consumer.exe`
   on Windows), then the binary. Require offline checking and linking; only
   the running application may perform its documented effects. Fail on a
   missing artifact rather than rebuilding. No interpreter fallback.

## Run the references

From isolated Linux staging, with Python 3.11, stable Rust, `cc` and `ar`:

```text
rbuild cargo build --locked -p yom-cli
rbuild python3 native-lab/sdk/yni/check.py
rbuild python3 native-lab/http_body/check.py
rbuild python3 native-lab/zlib/check.py
rbuild python3 .agents/skills/yom-yni/check.py
```

For both hosts use the approved [NI workflow](../../../.github/workflows/ni-compiler.yml)
on a reviewed branch push matching its paths. It sets up Ubuntu x64 GNU
(`x86_64-unknown-linux-gnu`) and Windows x64 MSVC (`x86_64-pc-windows-msvc`,
VS x64 developer shell with `cl` and `lib`). The runner uses the commands
above without `rbuild`, spelling Python `python`. Keep the targeted Cargo
tests including `yom-driver`'s `http_package.rs` and the `native-lab/http_demo/**`
trigger. Add your own package path and explicit check on **both** hosts.
An old reference run is not a qualification of a new revision.

The [example harness](check.py) explicitly prepares temporary archives and
checks each consumer's stdout separately from preparation logs. Expect
`http passed` (one loopback GET after build, exact `a\0é`, no HTTPS request)
and `zlib passed` (`ff 00 80` round trip, malformed stream rejected).
Both have zero net live Yom allocations. A second zlib build passes 65537
to `remaining`; require a nonzero exit and its precondition diagnostic.

## Independent review checklist

- Compare upstream declarations, actual compiled types and generated exports.
  Reject wrong profiles, duplicate symbols, mismatched prototypes, target
  or digest, missing files and undeclared linker inputs. A hash identifies
  bytes; it does not establish trust or sandbox native writes.
- Exercise raw ABI and Yom separately. Include empty, embedded NUL, malformed
  UTF-8 versus binary, signed and narrowing limits, wrong capacities, exact
  fit, one byte over, missing/invalid output length, unchanged failure
  sentinel and provider errors. Use an independent oracle, not only round trips.
- Trace every allocation and release on success and failure. Check input
  reuse, matched, forwarded and discarded results. Measure `live_allocations()`
  after cleanup; this does not count foreign allocations. Inspect native
  cleanup independently. Bound subprocesses and verify actual effect counts,
  timeout and no retry or truncation.
- Check both hosts at the same implementation revision. Review all changes,
  list unresolved assumptions and rerun affected cases after corrections.
  Keep evidence with the work order per [ADR-033](../../../docs/ADR-033.md).

```text
Package and provider commit / upstream pin / dependency lock digest:
Host triple / compiler, SDK and toolchain versions / features and flags:
Generated file digests and repeat comparison / final artifact SHA-256:
Descriptor / system_libraries / redistributable files and notices:
Commands / remote job IDs / Actions URL, job ID and tested SHA:
Oracle / raw and archive-only outcomes / negative diagnostics:
Effect counts / live Yom delta / native cleanup evidence:
Failures, fixes and reruns / unsupported cases:
Independent interface and implementation verdicts / Lead decision:
```
