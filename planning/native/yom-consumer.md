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

At `ee9b6bb` the driver resolves source packages only and links a single
generated object plus its own runtime. No external package can add a new
verified call target. A linker override alone cannot establish a typed call.

Propose a bounded, independently reviewed Phase 4 integration order before
changing shared files. Isolate it from ongoing language edits; defer the
join when an owner of a shared file is active.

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
