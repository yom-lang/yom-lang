# http_demo — an independent native Yom package

This package wraps the existing Rust [`ureq`](https://crates.io/crates/ureq)
HTTP client (3.6.1, default features disabled for plain HTTP) behind Yom's
`borrowed_bytes_to_int_v1` profile:

```yom
import http_demo

fn main():
    match http_demo.get_status("http://127.0.0.1:8080/"):
        case Result.Ok(code):
            print(code)
        case Result.Err(error):
            print("request failed")
```

The adapter `adapter/src/lib.rs` exports:

```c
int32_t yom_http_status_v1_count(
    const uint8_t *data, uint64_t len, uint64_t *out);
```

- `data[0..len]` is a borrowed UTF-8 URL; it is never retained.
- `out` receives the numeric HTTP status on success.
- Return status `0`: `Result.Ok(status)`.
- Return status `1`: `Result.Err(1)` (invalid URL text or null arguments).
- Return status `3`: `Result.Err(3)` (transport, protocol or timeout error).
- Range errors (`Result.Err(2)`) are produced by the Yom checked caller.

## Packaging flow

1. The adapter is ordinary Cargo Rust code. `Cargo.toml` pins `ureq = "=3.6.1"`
   and requests `crate-type = ["staticlib"]`.
2. `cargo build --release --locked --target <host>` produces one static library
   containing the adapter and every resolved Rust dependency.
3. The packager hashes that artifact and writes `native.json` next to
   `package/yom.toml`. The descriptor's optional `system_libraries` array is
   derived from Cargo's `native-static-libs` note
   (`cargo rustc --release --locked --manifest-path <adapter> --target <host>
   -- --print native-static-libs`), with tokens split, leading `-l` and
   trailing `.lib` stripped, and duplicates removed.
4. Yom validates the descriptor, types the call, stages the verified artifact
   and links it, passing each declared `system_libraries` name to the host
   linker (`{name}.lib` before `/link` on Windows, `-l{name}` after the
   artifact on Linux) with no search paths or extra flags. Yom never invokes
   Cargo or executes a package script.

The implementation test is
`crates/yom-driver/tests/http_package.rs`; it performs this packaging flow in
temporary directories and runs an end-to-end Yom program against a loopback
HTTP server. It is a fixture, not the production Yom package manager.
On Linux `cargo rustc ... -- --print native-static-libs` reports the system
link inputs (for example `gcc_s`, `util`, `rt`, `pthread`, `m`, `dl`, `c`);
on Windows it reports the corresponding `.lib` names. These names are written
into `native.json` and appended after the staged artifact by the linker.
