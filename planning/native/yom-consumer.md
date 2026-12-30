# First Yom consumer — integration proposal

The user-facing milestone is a single Yom application calling either native
provider. The NI-01 C harness and NI-02 checked bindings are inputs, not
evidence that Yom can already import a native package.

## Acceptance program

Before: `import std.string` and `print(string.byte_len("café"))` already
print `5`. After: an ordinary package import can source the operation from a
native library. The learner needs no pointer, linker or ownership syntax.
Use a checked result so the example also demonstrates a provider error.

```yom
import bytecount

fn main():
    match bytecount.count("café"):
        case Result.Ok(n):
            print(n)
        case Result.Err(error):
            print("count failed")
```

The source in ADR-033 sketches a direct return. This proposal uses a
recoverable `Result` instead; finalize the error type and any amendment
through independent review before changing the language boundary.

## What counts as success

1. Compile identical source with the normal Yom parser, type checker,
   ownership analysis, MIR verifier and native backend. Vary only the
   selected provider. Retain all unproven contract checks in release builds.
2. Link the checked bridge and exactly one provider into the application's
   process on Windows MSVC and Linux GNU x64. Both runs print `5`. Neither
   a child process nor source substitution counts as a native call.
3. Prove the call actually reaches the selected artifact: a test provider
   returning status 1 for the same input must print `count failed`. Omitting
   the required symbol must fail the build. Never silently fall back to
   `string.byte_len` or report a stubbed interpreter result as parity.
4. Cover an empty string and a borrowed variable used again after the call.
   Reject an untrusted module claiming the binding. Check that validation,
   editor queries and importing code never execute provider code.

This is an isolated integration target. A public FFI, arbitrary imports,
SQLite packages and asynchronous callbacks retain their separate gates.

## Required compiler join (not part of the NI-02 SDK)

[ADR-034](../../docs/ADR-034.md) is the proposed design. At `ee9b6bb` the
driver resolves source packages only and links a single generated object plus
its own runtime. No external package can add a new verified call target. A
linker override alone cannot establish a typed call.

**Current scheduling boundary:** the active `dx/alpha5` worktree at
`280796c` has uncommitted changes in `crates/yom-hir/src/lower.rs`,
`crates/yom-types/src/check/generics.rs`, and related language tests. Shared
compiler changes must be coordinated after that owner is clear, or performed
only in an isolated branch with an explicit integration reconciliation. Do
not modify the active worktree or revert its changes.

The isolated `ni/phase4` branch is based on `280796c` after merging
`dx/alpha5` and keeps all native laboratory work under `native-lab/` plus the
ADR/planning documents.

### Bounded implementation order

1. **Driver package metadata.**
   - `crates/yom-driver/src/project.rs`: add optional `[native] descriptor`;
     allow optional `[package] entry` only when native is present.
   - New `crates/yom-driver/src/native.rs`: strict `native.json` validation
     with duplicate-key rejection and artifact SHA-256 verification.
     `LoadedModule` gets an explicit `LoadedBody::Source`/`Native`;
     `PreparedModule` gets an explicit `PreparedBody::Source`/`Native`.
   - `crates/yom-driver/src/modules.rs`: load a native dependency as a module
     with validated exports; keep NI-01–04 directories read-only. The trusted
     editor graph returns `E2024` for native dependencies instead of loading
     an absent source entry.
   - `crates/yom-driver/src/pipeline.rs`: expose the native signature directly
     through `build_external_signatures` (never through the restricted
     `canonical_external_signature`), map calls to foreign targets, and keep
     native modules out of HIR merge bases and `BundledHir`.
   - `crates/yom-driver/src/linker.rs`: stage re-verified bytes in unique
     temporary files, append only those paths to linker argv, clean every
     path on every exit, and thread the same inputs through `test_runner`.
2. **Compiler representation.**
   - `crates/yom-hir/src/lib.rs` and `lower.rs`: add
     `CallTarget::Foreign(SourceSpan)` and
     `lower_module_with_foreign(..., foreign_targets)`.
   - `crates/yom-mir/src/verify.rs`: add driver-only `ForeignGrants` and
     `verify_module_with_env_and_foreign`; default/env-only verification
     rejects every foreign target as `E9000`; verify exact argument, Result
     shape and initialized/borrow state.
   - `crates/yom-ownership/src/lib.rs`: treat the argument as read-only.
   - `crates/yom-mir/src/interpret.rs` and `crates/yom-diagnostics/src/code.rs`:
     add `ExecutionOutcome::Unsupported` with
     `DiagnosticCode::UNSUPPORTED_EXECUTION` (`E0003`), preflighted before any
     instruction executes.
   - `crates/yom-codegen/src/emit.rs`: emit the C-convention call, use
     `yom_string_len` for the byte length, check status before reading the
     private output slot, reject counts above `INT64_MAX`, and construct the
     ordinary `Result[int, int]` enum shell.
3. **Acceptance fixtures and gates.**
   - An ordinary program producing `5` from `"café"` with both C and Rust
     providers, `count failed` from a status-1 controlled provider, empty
     string, borrowed variable reuse, and a link failure when the symbol is
     absent.
   - Positive/negative driver tests for bad target, ABI, digest, path,
     malformed descriptor, duplicate keys, and forged MIR; `yom check` and
     editor validation must not execute provider code; `yom test` links the
     native input.
   - Branch-only native compiler CI plus isolated `YomNative` rbuild. No
     local builds or tests; use only the `ni/phase4` worktree.

Each stage is independently reviewed before the next stage starts. The first
producer target is only the reviewed `borrowed_bytes_to_int_v1` profile;
general FFI remains P5.01–P5.08.

| Owner | Proposed change | Evidence required |
|---|---|---|
| Project loader and driver | Extend `project.rs::load_manifest`, `modules.rs` and `pipeline.rs::build_file` to resolve an explicit local package with a reviewed descriptor. | Reject target, ABI and digest mismatches before linking. No build scripts or implicit discovery. |
| Compiler | Resolve the approved signature through normal type, ownership and MIR verification. Reject forged or unbound targets, including calls in pure contracts. | No bytecount-specific syntax or intrinsic. Raw foreign calls remain gated. |
| Backend and runtime | Lower the verified binding using the target C convention. Borrow UTF-8 for the call, check status before conversion and map errors into `Result`. | Keep storage alive throughout the call. The existing `yom_string_len` uses `strlen`; do not infer arbitrary binary-buffer support from the raw embedded-zero fixture. |
| Linker | Supply only verified native inputs to `link_entry_inner` and `linker_args`. | No runtime-symbol substitution, executable search-path changes or provider code execution during checking. |
| Interpreter and tools | Require a reviewed host adapter or an explicit unsupported-execution diagnostic. | No fallback value. Retain source diagnostics and contract locations. |

Review this scope against P5.02–06, P5.17–20 and ADR-010/033 before dispatch.
Use the existing Alpha 5 integration owner for shared changes. This proposal
does not claim completion of those orders.
