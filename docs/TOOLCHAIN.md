# Toolchain

Use `yom run app.yom -- "a b" --flag` to pass two arguments to
[std.env](stdlib/env.md). `yom test` supplies an empty argument list.
This preview also provides environment lookup through
`env.get`, bounded text-file reads/writes through [std.fs](stdlib/fs.md),
owned JSON parsing and serialization through [std.json](stdlib/json.md),
and direct and interactive child execution through
[std.process](stdlib/process.md).

Commands: `yom new`, `run`, `build`, `check`, `test`, `fmt`, `lsp`; later add/update/doc/bench/lint. `yom new <DIRECTORY>` creates a non-existing starter project folder containing `src/main.yom`, `README.md` and `AGENTS.md`; the generated `AGENTS.md` and `README.md` reference the documentation bundled with the installed compiler. Existing paths are rejected with `E0105` (exit 1) without overwriting anything. `inspect` remains recognized but unimplemented (`E0001`, exit 2).

Run `yom fmt src/main.yom` to format one file in place. For example, `add(2,3)` becomes `add(2, 3)`. Use `yom fmt --check src/main.yom` to detect differences without writing. Syntax errors leave the file untouched.

`yom lsp` serves editors over standard input and output. By default it analyzes
each open document separately. In Alpha 4, a trusted client can supply local
folder URIs in `initialize.initializationOptions.yom.trustedRoots`. `rootUri`
alone grants nothing. Open the application and any sibling dependency folders
in the trusted workspace to enable cross-file queries. Restart with fresh
grants when folders or trust change. Manifests come from disk; unsaved source
text overrides selected files. Canonical paths are checked before reading;
this does not isolate a concurrent filesystem change between check and open.

The client sends full replacements with increasing versions and discards
obsolete replies when dependencies change. Positions are UTF-16; compiler
spans remain UTF-8 bytes. Features include diagnostics, completion, hover,
go to definition, signature help and document formatting. Editor queries
do not save or run programs.

### Project manifests and local modules (Alpha 4 preview)

Single-file programs still need no manifest. To import another Yom project, place
`yom.toml` at the project root:

```toml
schema_version = 1

[package]
name = "calculator"
version = "0.1.0"
entry = "src/main.yom"

[dependencies]
arithmetic = { path = "../arithmetic" }
```

The dependency folder is another Yom project whose `yom.toml` has
`name = "arithmetic"` (the dependency name must match) and an `entry` naming
its exported source file, for example `src/lib.yom`. The importing source uses
the dependency name as its qualifier:

```yom
import arithmetic

fn main():
    print(arithmetic.add(2, 3))
```

`import std.NAME` remains the bundled standard-library catalog. Local imports
are resolved only from the nearest ancestor `yom.toml`, with paths relative to
the manifest that declares them (absolute paths are also accepted); there is no
working-directory or environment fallback. Dependencies are loaded
deterministically, `pub fn` exports are visible across modules, and private
exports, undeclared dependencies, ambiguous same-named packages, `std`
shadowing and import cycles fail with `E2024`. Transitive local dependencies are
supported. Tests declared in an imported module are not run by `yom test` on
the entry file; run `yom test` on the library entry directly. Public project
structs, enums, traits, implementations and generic signatures cross module
boundaries with qualified names such as `arithmetic.Point`, `arithmetic.Shape`
and `arithmetic.Color.Red`; see [TYPE_SYSTEM.md](TYPE_SYSTEM.md). Project
modules with user types or traits are checked as one merged program, so
coherence and generic bound satisfaction are whole-program and concrete method
lookup still follows trait imports. Cross-module signatures also accept
primitives, the four [OS enums](ADR-029.md), sealed
`Arguments`, `ProcessOutput`, `Child` and `JsonValue` owners, `JsonError`
and reviewed `Option`/`Result` forms. Project graphs containing user types,
traits, implementations or generic declarations use the merged whole-program
type checker and its full type language; the reviewed-shape restriction
applies to the separate per-module path used by function-only graphs and
bundled modules. `Child`, `Option[Child]` and
`Result[Child, ProcessError]` can cross module boundaries without cloning.
Local functions can return
`Result[string, FileError]`, `Result[void, FileError]`,
`Result[Option[string], EnvError]`, `Result[Arguments, EnvError]` and
`Result[ProcessOutput, ProcessError]`. Process results also support `int`,
`void` and `Termination` successes. JSON results with `JsonError` support
`JsonValue`, `Option[JsonValue]`, `string`, `int` and `bool` successes.
Only the runtime can create these
owners. In trusted workspaces that grant `trustedRoots`, editor/LSP queries
resolve the same project graph (including unsaved dependency buffers);
otherwise they operate on the single open in-memory buffer. Use
`yom check`, `yom build`, `yom run` or `yom test` for multi-file projects.
The older `yom.json` shape below is still not loaded.

`yom.json` manifest example (not loaded by this preview):
```json
{"schema_version":1,"name":"hello","version":"0.1.0","entry":"src/main.yom","dependencies":{}}
```
Lockfile `yom.lock.json` pins versions and hashes; local path dependencies first, registry later. No network during locked/offline builds. Exit 0 success, 1 user compilation/test error, 2 CLI usage, 3 internal failure. Build rejects an output path that identifies the loaded source file (same path, `./` or `..` alias, symlink or hard link) with `E0104` and exit 1 before linking or creating output directories, leaving the source bytes and links unchanged; distinct outputs with the same basename remain valid. Existing prefixes use kernel lookup (preserving relative cwd and kernel-resolved prefixes such as `/proc/self/cwd`), symlink text is only expanded after a missing-component lookup, and definitive lookup errors keep their normal build error or successful distinct replacement. JSON output stdout only, logs stderr. Formatter deterministic/idempotent, preserves comments. LSP uses same compiler facts and currently supports diagnostics, completion, hover, definition, signature help and formatting. Native binaries under target/<triple>/<profile>/; build --release optimizes without disabling safety. Cross-target support gated on linker/sysroot availability.

## Native toolchains (P3.20–21)

The compiler chooses its native host without a target flag. `yom build
examples/hello.yom` writes `target/x86_64-unknown-linux-gnu/debug/hello`
on Linux GNU and `target/x86_64-pc-windows-msvc/debug/hello.exe` on Windows.
An explicit `-o` is exact, even without an extension. Use an `.exe` suffix
for Windows executables you want to launch from a shell. Temporary `run`
and `test` executables use the host suffix. Unsupported hosts, foreign
selections and mismatched runtime archives fail before emission or linking.

For Linux x86-64 install stable Rust, a C11 compiler (`cc`) and `ar`.
For native Windows x64 install Visual Studio Build Tools with Desktop
development with C++, x64 MSVC tools and the Windows SDK, plus stable
`x86_64-pc-windows-msvc` Rust when building from source. Building or running
Yom programs links with the system linker: the embedded runtime includes the
library, not `cl.exe`. Released `yom` binaries automatically locate a
standard Visual Studio/Build Tools installation through `vswhere.exe` and
initialize its x64 `vcvars64.bat` environment when `YOM_CC` is unset; an
already-active x64 developer environment is used directly, and a normal
PowerShell or Command Prompt works without opening a developer shell.
Building the compiler or runtime from a source checkout still requires the
x64 developer environment for Cargo/build scripts. `YOM_CC` can name a single
compatible link driver (`cc` or `cl.exe` respectively); setting it disables
Windows auto-discovery. If no linker can be found or started, `yom` reports
user-facing `E0106` (exit 1), while a linker failure after launch remains
internal `E9002` (exit 3).

From a checkout on a build host, run `cargo build --locked --release -p
yom-cli` and `cargo test --workspace --locked`. Add the checkout's
`target/release` directory to PATH. Try `yom check examples/hello.yom`,
`yom run examples/hello.yom` and `yom test examples/hello.yom`. See
[ADR-026](ADR-026.md) for the native conformance gates and failure behavior.

Coding agents and new projects: the installed release archive bundles
`AGENTS.md` (same content as `docs/AI_AGENTS.md`) plus `docs/GETTING_STARTED.md`
and the language/standard-library references. `yom new <DIRECTORY>` writes a
project `AGENTS.md` with the resolved absolute path to those installed docs so
an agent can read the language, ownership, contract, error-handling and bundled
library rules before editing. If the executable is moved away from its `docs/`
directory, the generated guide falls back to the generic `docs/` location.

Bundled standard modules: `import std.NAME` resolves against the compiler's
[explicit catalog](STDLIB.md) only. Modules load once in first-appearance
order with distinct source identities. There is no current-directory,
environment, network or package fallback. `check`, `run`, `build` and
`test` use the same catalog. An unknown module or export is `E2024`
with no artifact.

Program arguments (ADR-029): `yom run app.yom -- "a b" --json` forwards two
arguments to the executable. Everything after the post-source `--` is
program data, including a later `--`. A pre-source `--` still ends CLI
options (`yom run -- -name.yom -- value`). This is the transport layer;
the Yom `env.args()` accessor is available in this preview.

Interactive stdin routing (P3.23, ADR-020): the real `yom run` passes inherited stdin/stdout/stderr to the built program and waits for its status, so a prompt printed before `read_line` is visible before input is needed (the native read flushes stdout first); warning/JSON diagnostic routing, exit mapping (0–255 from the program, 1 on signal death) and temporary-executable cleanup are unchanged, and library callers of `yom_cli::run` keep the previous capture behavior. `yom test` stays noninteractive: test children are launched with null stdin, so `read_line` in a test sees clean EOF (`EndOfInput`) regardless of the caller's terminal.

Stage yom inspect --contracts --json, yom verify and yom test --contracts in P7.
