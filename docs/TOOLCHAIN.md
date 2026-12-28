# Toolchain

Commands: yom new, run, build, check, test, fmt, inspect; later add/update/doc/bench/lint. `yom.json` manifest example:
```json
{"schema_version":1,"name":"hello","version":"0.1.0","entry":"src/main.yom","dependencies":{}}
```
Lockfile `yom.lock.json` pins versions and hashes; local path dependencies first, registry later. No network during locked/offline builds. Exit 0 success, 1 user compilation/test error, 2 CLI usage, 3 internal failure. Build rejects an output path that identifies the loaded source file (same path, `./` or `..` alias, symlink or hard link) with `E0104` and exit 1 before linking or creating output directories, leaving the source bytes and links unchanged; distinct outputs with the same basename remain valid. Existing prefixes use kernel lookup (preserving relative cwd and kernel-resolved prefixes such as `/proc/self/cwd`), symlink text is only expanded after a missing-component lookup, and definitive lookup errors keep their normal build error or successful distinct replacement. JSON output stdout only, logs stderr. Formatter deterministic/idempotent, preserves comments. LSP uses same semantic database, supports diagnostics, hover, definition, references, completion and rename in phases. Native binaries under target/<triple>/<profile>/; build --release optimizes without disabling safety. Cross-target support gated on linker/sysroot availability.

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
development with C++, x64 MSVC tools and the Windows SDK. Use an **x64
Native Tools Command Prompt** and stable `x86_64-pc-windows-msvc` Rust.
Keep the developer environment active when building or running Yom programs:
the embedded runtime includes the library, not the system linker. `YOM_CC`
can name a single compatible link driver (`cc` or `cl.exe` respectively).

From a checkout on a build host, run `cargo build --locked --release -p
yom-cli` and `cargo test --workspace --locked`. Add the checkout's
`target/release` directory to PATH. Try `yom check examples/hello.yom`,
`yom run examples/hello.yom` and `yom test examples/hello.yom`. See
[ADR-026](ADR-026.md) for the native conformance gates and failure behavior.

Bundled standard modules (P3.26, ADR-015): `import std.NAME` resolves against the compiler's explicit bundled catalog only (`std.math`, `std.testing`, `std.string`, `std.io`, `std.convert` in this slice) — requested modules load once in first-appearance order, each as its own source-map entry with its own file identity, and no current-directory, environment, network or package fallback is ever consulted (a conflicting `std/math.yom` in the working directory is ignored). `check`, `run`, `build` and `test` all load the same catalog, so a bundled call behaves identically on every command and backend; an unknown module or export is `E2024` with no artifact.

Interactive stdin routing (P3.23, ADR-020): the real `yom run` passes inherited stdin/stdout/stderr to the built program and waits for its status, so a prompt printed before `read_line` is visible before input is needed (the native read flushes stdout first); warning/JSON diagnostic routing, exit mapping (0–255 from the program, 1 on signal death) and temporary-executable cleanup are unchanged, and library callers of `yom_cli::run` keep the previous capture behavior. `yom test` stays noninteractive: test children are launched with null stdin, so `read_line` in a test sees clean EOF (`EndOfInput`) regardless of the caller's terminal.

Stage yom inspect --contracts --json, yom verify and yom test --contracts in P7.
