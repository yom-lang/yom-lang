# Precompiled distribution: what the maintainer publishes

The first supported boundary is a static archive with an existing reviewed
ABI profile. Publishing is an explicit maintainer action, never a side effect
of a compiler or editor command.

```text
maintainer         pinned Rust crate or C sources
                          | build per supported target
                   staticlib + native link requirements
                          | explicit pack / verify
GitHub tag         yom.toml + native.json + lib/<archive>
                          | explicit add / restore at commit
consumer           locked vendored bytes
                          | offline verify, compile app, link
                   executable
```

Reusing the archive removes provider compilation. It does not eliminate
application compilation, archive validation or linking. Benchmark cold add,
warm build, incremental app edit, and binary size separately before making
speed claims. Keep a source package option for development. Never silently
compile a provider when a matching binary is absent.

## Example: one Windows x64 package

Suppose `team/bytecount` is your repository and `count.lib` already exports
`yom_bytecount_v1_count` using the [reviewed ABI](../../../docs/ADR-034.md).
From the GitHub lab directory, supply its actual link requirements in
`report.txt` (one `native-static-libs:` line). The maintainer runs:

```powershell
py -3.11 yompm.py pack bytecount 1.0.0 count yom_bytecount_v1_count count.lib report.txt packed
```

Review `packed/yom.toml`, `packed/native.json`, and `packed/lib/bytecount.lib`.
Publish the **contents** of `packed` at the repository root with the required
notices, preserving archive bytes, and tag the commit `v1.0.0`. For Linux
GNU x64 use the Linux archive and report in a separate package repository
or version. A single GH1 version cannot carry both archives.

In an existing Yom source project, using the lab binary:

```powershell
yom add github.com/team/bytecount@v1.0.0
yom verify
yom build main.yom -o app.exe
```

```yom
import bytecount

fn main():
    match bytecount.count("café"):
        case Result.Ok(n):
            print(n)
        case Result.Err(error):
            print("failed")
```

Commit `yom.toml` and `yom.lock`. A teammate with a fresh checkout runs
`yom restore` and `yom verify` before building. The command fetches only
missing packages. Application edits require only another `yom build`.

`team/bytecount` is illustrative. The [dual-host test](https://github.com/yom-lang/yom-lang/actions/runs/52779797852)
used a temporary provider and injected transport for the binary, and real
GitHub repositories for the two source packages. It published no binaries.

## Pure Yom: prefer source distribution

The recommended next performance work is a compiler-managed local build
cache. Keep source in GitHub and compile on demand during builds. A cache
miss can rebuild from locked source without fetching anything. Measure cold
builds, repeat builds and application-only edits before deciding whether
published Yom binaries are worth a public compatibility format. PM-GH3
implements neither the build cache nor binary-only Yom distribution.

## Future compatibility considerations, not GH1 syntax

1. One Git tag can carry a reviewed index with a common public interface
   digest and a target map. Each record pins ABI/profile versions, artifact
   length and digest, provider source and lock identity, compiler/toolchain,
   CPU baseline, CRT and system library requirements and notices. Prefer
   immutable content-addressed release assets for large binaries. A changed
   asset must fail verification even under the same URL. Review provenance
   separately; checksums alone do not authenticate the maintainer.
2. Resolve exact compatibility, not just OS. A Windows MSVC x64 archive
   cannot satisfy Linux GNU x64. Keep target choices in a shared lock so
   checking out on another supported host need not rewrite the manifest.
   Cache identical verified bytes by digest outside the checkout; retain
   package and export identity independently of byte deduplication.
3. If binary-only Yom distribution becomes necessary, separate an importable interface from machine code. Transport
   nominal types, trait and impl identities, method signatures, bounds,
   ownership modes, visibility, contracts, invariant metadata and diagnostic
   origins through ADR-032 U-7. Use version-matched objects for concrete
   functions only after defining and testing compiler/runtime compatibility.
   Retain checked generic templates for downstream specialization unless a
   matching concrete instance was explicitly provided. Never accept serialized
   MIR as verified just because it came in a package.
4. Reuse requires compatible target, runtime and compiler format, options,
   public and relevant implementation hashes, transitive dependencies and
   concrete type arguments. Changes in any of these must invalidate affected
   instances. Contracts and ownership checks must match source builds.
   Reject incompatible binary-only packages with a specific remedy.
