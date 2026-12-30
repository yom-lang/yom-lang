# Proposal: one package graph, one Yom type system, concrete native calls

Lead integration handoff, not a change to ADR-032 or an approval of a new ABI.
Inspected `dx/alpha5` at `2d63de7` and `ni/phase4` at `b50e5cd`.
Their Git merge simulation with the GH1 design was clean; combined semantics
have not been tested. Recheck against the actual merge candidate.

## Why not build a package-specific generic or trait system?

`crates/yom-types/src/check.rs` already supplies `CanonicalType` and
`ExternalFunctionInfo` (ordered names, types, modes, result, origin).
The current canonical types cover primitives, built-ins, `Option`, `Result`
and arrays, not arbitrary nominal declarations. `yom-driver/src/pipeline.rs`
filters ordinary exports in `canonical_external_signature`; the native
branch builds one signature directly in `build_external_signatures`.
Adding HTTP or SQLite variants to either list would repeat the wrong work.

ADR-032 U-7 already owns the extension to nominal types, trait declarations,
implementations, generic signatures and bounds. P4.03 private templates and
P4.04/05 declarations and concrete implementations do **not** establish
cross-package support. P4.06 bounds, Stage 2b transport/coherence and
P4.19–20 contract inheritance have distinct obligations. Coordinate with
their orders rather than implementing a parallel package checker.

| Use case | Minimum mechanism |
|---|---|
| Install `arithmetic` from GitHub or a local checkout | Existing path resolver. No traits, generic bounds or compiler network access. |
| Call a native status function | Present reviewed monomorphic profile, read borrow, checked `Result`. |
| Publish `Result[Response, HttpError]` | U-7 nominal type transport and checked wrappers. No trait needed. |
| Share one algorithm across real and fake HTTP clients | Only if needed: explicit Yom trait, generic bound and static dispatch after U-7. |
| Return an owned native connection | Reviewed resource lifetime and release rules, not a generic `Handle[T]` pretending to enforce ownership. |

## Proposed joins

```text
 explicit add/restore -> pinned inputs on disk     live path dependency
                          |                               |
                          +------ offline resolver -------+
                                           |
                      deterministic graph and package IDs
                       /                                \
       parsed Yom declarations                validated native exports
                       \                                /
                  canonical public interfaces + source origins
                   |                                    |
              editor queries              type checking + coherence
                                            merged HIR, specialization
                                                       |
                                         concrete MIR + ownership
                                                       |
                                      verified calls and link inputs
```

1. **Resolution is about identity, not types.** Assign one package ID per
   canonical loaded project. A Git project key binds canonical repository,
   resolved commit and package root. Record target/artifact digests on the
   selected build input, not as new nominal type identities per platform.
   Local path projects retain canonical manifest identity and live rereads.
   Do not infer identity from an import alias, vendor directory basename,
   or equal bytes. A diamond referring to the same package loads once.
   Initially reject multiple revisions of a repository in one graph.
   GH1 only materializes files; production lock enforcement must happen
   before the compiler and editor share this graph.
2. **Reuse U-7 declaration identities.** A definition is owned by its
   defining package and module, not the importer. Use the same declaration
   key for nominal types, traits, impl headers and generic instances. A
   wrapper package cannot implement a foreign trait for a foreign type just
   because it fetched both. Check overlap dependency-first across the graph
   under ADR-032, not by tag spelling or by inspecting only visible imports.
3. **One source of truth for native calls.** Convert each accepted versioned
   ABI profile once into a checked call description: concrete canonical
   signature, ownership modes, conversion steps, status policy, ABI symbol
   and defining artifact. Produce `ExternalFunctionInfo` and verifier grants
   from it; carry a package-scoped export ID through HIR/MIR, with source
   spans for diagnostics only. Reject duplicate linker symbol ownership
   before codegen, with both declaration/import sites. A declaration does
   not establish what symbols an archive actually provides; packaging and
   real link tests are separate obligations.
4. **No open generic ABI.** Type-check templates against bounds, resolve
   concrete implementations and share specializations after merge, before
   MIR per ADR-032. Only approved concrete signatures can reach the foreign
   boundary. Do not pass Rust or Yom object layouts, generic parameters,
   trait objects or method tables across it. A new provider using an existing
   profile is data, not a compiler patch. New ownership or conversion rules
   still require review and verifier support; unknown profiles fail closed.
5. **Contracts belong to checked Yom APIs.** Keep provider calls impure.
   Preserve inherited and ordinary contract checks including release builds.
   Perform preconditions before the effect, invoke once, check status before
   reading outputs, validate conversions and run postconditions on the Yom
   result. Preserve normal and recoverable-exit cleanup; never promise cleanup
   on abort. `VerifiedMir` remains mandatory. The editor never runs providers;
   the interpreter keeps explicit unsupported execution until separately reviewed.

## Integration tests required before promotion

* Switch the arithmetic fixture between live path and pinned Git. Same source,
  diagnostics and result; editing the live source is observed on next build.
  Locked tampering fails without network in CLI and trusted editor.
* Import two user-defined `Response` types from different packages; reject
  interchanging them. Reimport the same type via a diamond and accept it.
  Check orphan impls, overlapping impls with distinct bounds and missing
  supertraits across packages; report both sites in stable order.
* Instantiate the same bounded Yom helper from two modules. Verify one
  instance per concrete definition/argument tuple, correct receiver mode,
  inherited pre/postconditions and one foreign effect per actual call.
  Reject an impure call reached via a default in a predicate.
* Call two packages with the same public export name and distinct ABI symbols;
  reverse link order. Reject the same ABI symbol from distinct owners and
  ungranted or signature-mismatched MIR. Check parameter reuse, failure and
  range conversion, cleanup and native test linking on both targets.
* Add a third provider using an existing profile with **no compiler diff**.
  If it needs an entirely new ABI shape, document the missing general rule
  and the smallest application case before extending the compiler.
