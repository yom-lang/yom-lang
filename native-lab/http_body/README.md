# HTTP response bodies with YNI

This qualification package uses the existing Rust `ureq` client. A Yom
application imports the prepared `http` package and handles a normal result:

```yom
import http

fn main():
    match http.get("http://127.0.0.1:8080/message"):
        case Result.Ok(body):
            print(body)
        case Result.Err(code):
            print(code)
```

`http.get(url)` returns `Result[string, int]`. `http.get_bytes(url)` returns
`Result[buffer, int]` with the same body bytes, even if they aren't UTF-8.
Both accept empty bodies and embedded zero bytes. The caller can reuse the
URL immediately. A success owns its bytes independently of the response.

Each call uses a fresh agent and sends one GET with a five-second global
timeout. Only 2xx responses succeed. No proxy, redirects, retries, TLS,
content decompression or charset conversion. HTTP chunk framing is removed
by `ureq`. Only plain HTTP is qualified; use the loopback fixture for tests.

| Error | Meaning |
|---|---|
| `1` | Invalid or unsupported URL. Use an absolute `http` URI with a host, no credentials, fragment, whitespace or control characters. |
| `2` | Body exceeds 65,536 bytes. The provider probes one extra byte on the same response and returns no partial result. |
| `3` | Non-2xx response, timeout, transport/protocol/read failure, or invalid UTF-8 for `get`. |

## Preparation and qualification

Run through the approved isolated remote builder from repository root:

```text
rbuild cargo build --locked -p yom-cli
rbuild python3 native-lab/http_body/check.py
```

`check.py` explicitly copies the standalone Cargo project to a temporary
directory. The [SDK](../sdk/yni/README.md) generates schema 3 glue from
`http.json` there. `src/provider.rs` maps safe Rust slices to `ureq` and
the generated adapter supplies the [ABI](../../docs/ADR-038.md). The
preparer builds the static library with `cargo rustc --release --locked
--target <host> -- --print native-static-libs` and `panic = "abort"`.
It validates and deduplicates the link names, hashes the archive, and
adds these fields and the target to the generated descriptor fragment.

Only `yom.toml`, `native.json` and the host archive reach the dependency
directory. The build tree is removed before Yom checks or builds the
consumer. `main.yom` is a test template; the harness substitutes the
ephemeral loopback authority, runs the binary and verifies request counts,
proxy isolation, timeout and results. `live_allocations()` measures Yom
owners after cleanup, not the HTTP client's internal allocator.

## Provenance

[`ureq` 3.6.1](https://crates.io/crates/ureq/3.6.1) is licensed MIT OR
Apache-2.0. This standalone manifest disables its default features and
pins the same upstream versions and registry checksums as the
[status fixture](../http_demo/README.md). `Cargo.lock` records all resolved
dependencies. The test builds ephemeral archives; any distribution must
preserve applicable upstream license texts and notices for the linked dependencies.
