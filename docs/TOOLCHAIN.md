# Toolchain

Commands: yom new, run, build, check, test, fmt, inspect; later add/update/doc/bench/lint. `yom.json` manifest example:
```json
{"schema_version":1,"name":"hello","version":"0.1.0","entry":"src/main.yom","dependencies":{}}
```
Lockfile `yom.lock.json` pins versions and hashes; local path dependencies first, registry later. No network during locked/offline builds. Exit 0 success, 1 user compilation/test error, 2 CLI usage, 3 internal failure. Build rejects an output path that identifies the loaded source file (same path, `./` or `..` alias, symlink or hard link) with `E0104` and exit 1 before linking or creating output directories, leaving the source bytes and links unchanged; distinct outputs with the same basename remain valid. Existing prefixes use kernel lookup (preserving relative cwd and kernel-resolved prefixes such as `/proc/self/cwd`), symlink text is only expanded after a missing-component lookup, and definitive lookup errors keep their normal build error or successful distinct replacement. JSON output stdout only, logs stderr. Formatter deterministic/idempotent, preserves comments. LSP uses same semantic database, supports diagnostics, hover, definition, references, completion and rename in phases. Native binaries under target/<triple>/<profile>/; build --release optimizes without disabling safety. Cross-target support gated on linker/sysroot availability.

Target selection (P3.20): there is still no target flag or config file entry. `yom build` without `-o` derives its default path from the driver's selected target descriptor as `target/<triple>/debug/<stem><suffix>` — for the default Linux target that is exactly `target/x86_64-unknown-linux-gnu/debug/<stem>` with no suffix, as before; the Windows descriptor would append `.exe` but is not enabled until P3.21. An explicit `-o` path is always used unchanged, and `yom run`/`yom test` temp executables follow the same suffix rule. Unsupported selections and runtime-archive mismatches are rejected before emission/linking; the exit-code contract is unchanged.

Stage yom inspect --contracts --json, yom verify and yom test --contracts in P7.
