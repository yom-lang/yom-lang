# Toolchain

Commands: yom new, run, build, check, test, fmt, inspect; later add/update/doc/bench/lint. `yom.json` manifest example:
```json
{"schema_version":1,"name":"hello","version":"0.1.0","entry":"src/main.yom","dependencies":{}}
```
Lockfile `yom.lock.json` pins versions and hashes; local path dependencies first, registry later. No network during locked/offline builds. Exit 0 success, 1 user compilation/test error, 2 CLI usage, 3 internal failure. JSON output stdout only, logs stderr. Formatter deterministic/idempotent, preserves comments. LSP uses same semantic database, supports diagnostics, hover, definition, references, completion and rename in phases. Native binaries under target/<triple>/<profile>/; build --release optimizes without disabling safety. Cross-target support gated on linker/sysroot availability.

Stage yom inspect --contracts --json, yom verify and yom test --contracts in P7.
