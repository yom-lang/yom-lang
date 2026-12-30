# C zlib through YNI

After explicit preparation, the application uses ordinary Yom buffers:

```yom
import zlib

fn show_size(data: buffer):
    match zlib.compress(data):
        case Result.Ok(packed):
            print(buffer_len(packed))
        case Result.Err(code):
            print(code)
```

`zlib.compress(data)` and `zlib.decompress(data)` return `Result[buffer, int]`.
Inputs are borrowed for the call; the result owns its bytes. Compression uses
the default level and accepts empty input. Decompression requires exactly one
RFC 1950 zlib stream, including its checksum. An empty payload is valid; an
empty stream input is not.

| Error | Meaning |
|---|---|
| `1` | Invalid, truncated or dictionary-dependent stream, checksum failure, gzip, raw DEFLATE or bytes after the stream (including another stream). |
| `2` | Input exceeds 4,294,967,295 bytes or output exceeds 65,536 bytes. |
| `3` | Unexpected provider, cleanup or protocol failure. |

The output limit applies separately to each operation. Incompressible data
may grow, and a small compressed buffer can expand beyond the limit.
Inflation probes at most one extra byte on the same stream. Once that byte
is observed, overflow takes precedence over subsequent stream errors.
No partial buffer is returned.

## Preparation and qualification

From the isolated remote project:

```text
rbuild cargo build --locked -p yom-cli
rbuild python3 native-lab/zlib/check.py
```

`check.py` downloads the [upstream zlib 1.4 release](https://github.com/madler/zlib/releases/tag/v1.4)
(`zlib-1.4.tar.gz`, SHA-256 `02dd159783677a749c04adbdd02b55b8a2bcc7e054f51b76b549199a916ad584`).
It verifies the digest before unpacking selected files, including the
[zlib license](https://github.com/madler/zlib/blob/v1.4/LICENSE).
Copyright 1995–2026 Jean-loup Gailly and Mark Adler. Upstream files are
unmodified; retain their notices in source distributions and mark alterations.

The [SDK](../sdk/yni/README.md) generates C glue from `zlib.json`.
`provider.h` maps the adapter's short names to private package-specific
spellings, leaving upstream `compress` intact. The preparer compiles the
required upstream units, provider and adapter into a single archive with
`cc`/`ar` or MSVC `cl`/`lib`. It records the target and archive digest in
`native.json`. Python's zlib serves only as a test oracle and fixture producer.

After raw ABI tests the build tree is removed. Yom checks and builds a
consumer against only the archive, `native.json` and `yom.toml`. `main.yom`
is a template: the harness inserts buffer constructors for reference vectors.
`live_allocations()` tracks Yom owners after cleanup, not zlib's internal
allocations. These checks qualify temporary host packages, not a release.
