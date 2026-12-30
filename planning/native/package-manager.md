# Native package manager seed

Status: design notes for the first real third-party package fixture
(`native-lab/http_demo`). This is not a production package manager, registry,
version solver or publishing system. The checked native import path is
[ADR-034](../../docs/ADR-034.md); `system_libraries` metadata is
[ADR-035](../../docs/ADR-035.md).

## What the first package needs

```text
native-lab/http_demo/
  adapter/                 # ordinary Cargo crate
    Cargo.toml            # crate-type = ["staticlib"], pinned ureq = "=3.6.1"
    Cargo.lock            # authored dependency resolution
    src/lib.rs            # C ABI adapter: yom_http_status_v1_count
  package/
    yom.toml              # [package] + [native] descriptor = "native.json"
  README.md
```

The built package directory contains the fixed package manifest, the verified
native artifact and the descriptor:

```text
http_demo/
  yom.toml
  native.json
  lib/libhttp_demo.a     # Linux
  lib/http_demo.lib     # Windows
```

The consumer application uses only ordinary Yom syntax:

```yom
import http_demo

fn main():
    match http_demo.get_status("http://127.0.0.1:8080/"):
        case Result.Ok(code):
            print(code)
        case Result.Err(error):
            print("request failed")
```

The application manifest keeps the existing local path form:

```toml
schema_version = 1

[package]
name = "http_demo_app"
version = "0.1.0"
entry = "main.yom"

[dependencies]
http_demo = { path = "../http_demo" }
```

## Current descriptor fields

`native.json` schema 1 has `schema`, `package`, `abi_major`, `target`,
`artifact` (`path` and lowercase-hex `sha256`), `exports` (export name to
`symbol` and `profile`) and optional `system_libraries` (validated names from
the platform linker's `native-static-libs` output). Yom validates all of them
before linking and stages the exact verified bytes.

## First verified package result

The `http_demo` adapter using `ureq` 3.6.1 (`default-features = false`, plain
HTTP; 10 locked Rust packages) was built through Cargo, packaged with a
SHA-256 descriptor and Cargo-derived `system_libraries`, and linked into an
unchanged Yom program on both hosts:

```text
Linux rbuild focused test: 20261230T134515Z-31492c56cc88   passed
Linux rbuild full workspace: 20261230T134740Z-8cd2dbec0986 passed
GitHub Actions run 52764509983:
  Windows MSVC job 163313385338  passed
  Linux GNU job 163313385758     passed
```

The Yom program printed `204` from the loopback server on both hosts, and an
empty URL printed `request failed`. Cargo was run only by the package test to
prepare the prebuilt static library; Yom itself validated and linked the
artifact. TLS/HTTPS is not enabled in this first package.

## Proposed package-manager separation

1. **Declare** application dependencies in `yom.toml` (currently local path
   only).
2. **Resolve and lock** exact source, version and per-target native artifact
   in a future `yom.lock`; locked builds never fetch.
3. **Build/package** native artifacts in an explicit maintainer step (Cargo for
   a Rust adapter, or a C compiler). Cargo is never invoked by `yom check`,
   `yom build`, `yom run` or `yom test`.
4. **Verify** package identity, target, ABI major, artifact path containment,
   SHA-256, export/profile, and system-library names before linking.
5. **Link** only verified staged artifacts with the validated system-library
   list; add no implicit search paths or arbitrary compiler flags.
6. **Distribute** later through a registry or Git source; first milestone keeps
   local paths.

## Questions to settle before a production registry

- Lockfile format and source identity (path, Git revision, registry).
- Version solving and transitive native dependencies.
- Per-target artifact selection and when to require every target's artifact.
- Artifact reproducibility and signing beyond SHA-256 integrity.
- How system-library names map to Linux `-l` vs Windows `.lib` inputs and how
  to report missing system libraries.
- Which adapter profiles are allowed beyond `borrowed_bytes_to_int_v1` and how
  their ABI versions evolve.
