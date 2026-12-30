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

## Proposed next revision, not GH1 syntax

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
3. For pure Yom, separate an importable interface from machine code. Transport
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
