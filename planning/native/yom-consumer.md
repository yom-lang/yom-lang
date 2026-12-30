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
