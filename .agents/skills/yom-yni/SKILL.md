---
name: yom-yni
description: Design, implement or review a Yom native package around an existing C library or Rust crate. Use for YNI API mapping, adapter generation, explicit archive preparation and cross-platform qualification.
---

# Author a Yom native package

Work from the Yom repository root. Read `AGENTS.md`, `planning/CURRENT.md`,
the assigned order and the [SDK guide](../../../native-lab/sdk/yni/README.md).
Use this skill on `ni/yni` or a checkout containing the same SDK. This is
an experimental interface, not a stable ABI. Start with a specific user
operation, not every symbol in a header.

## 1. Choose the boundary

Write the shortest useful Yom call and the failure the caller must handle.
For example, a caller should be able to `match zlib.decompress(data):`
without knowing the output allocator, linker or `inflateEnd`.

- Prefer an existing maintained implementation and a thin package-local
  mapping. If a full port is necessary, document why a binding cannot meet
  the need and obtain a separate design decision for that port.
- Use one schema per package. For a signed integer result use
  [schema 2](../../../docs/ADR-036.md); for bounded owned text or bytes use
  [schema 3](../../../docs/ADR-038.md). Preserve existing legacy count packages.
- Stop for an unbounded result, retained reference, exposed handle, mutable
  input, callback, async lifetime, or unsupported layout. Describe the first
  operation that cannot fit and request design review. Do not encode handles
  as integers. SQLite owners await the resource milestone. Keep generics
  and traits on the Yom side.

## 2. Review before generating

Fill in [mapping.md](mapping.md) for each export using the pinned upstream
declarations and documentation. AI can propose the API, provider, tests,
examples and notices. Identify assumptions separately from verified facts.
Stop on unknown ownership, licensing, cleanup or error semantics. Have an
independent reviewer approve the mapping and fixtures before implementation.
Return changed semantics for review.

## 3. Prepare and demonstrate

Follow [qualification.md](qualification.md) with the reviewed declaration.
Use the SDK to generate the ABI glue; write only the library mapping. Never
edit generated glue, hijack an existing symbol, add compiler intrinsics or
substitute a fallback implementation. Explicit preparation produces a
target-specific package. A consumer imports it through ordinary Yom.

Use [the HTTP example](examples/http.yom) for text and side effects or
[the zlib example](examples/zlib.yom) for binary ownership and contracts.
The HTTP harness replaces `HOST_PORT` with an ephemeral loopback address.
Run the examples together through the explicit check in the qualification
guide. Do not treat a passing reference as evidence for a different library.

## 4. Hand off

Deliver the mapping, reviewed declaration, provider, locked preparation
recipe, examples, documentation, licenses and per-host evidence. Request
independent implementation review, including foreign invariants and negative
cases. Report missing evidence as pending. Only the Lead closes the order.

Draft and prepare in the authorized isolated environment. The distribution
direction is [tagged GitHub source without a registry](../../../docs/ADR-010.md#library-distribution-via-github).
Record the resolved commit, not just a tag. Stop before pushing a package
repository, publishing a tag, release or artifact, or offering work upstream
without explicit owner approval. A passing CI run grants none of these.
