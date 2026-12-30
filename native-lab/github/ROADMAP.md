# GitHub-first packages: integration proposal for the Lead

Parallel lab only, based on `ni/phase4` at `b50e5cd`. No change to the
phase ledger, ADR-010, compiler syntax or release policy. No registry,
mandatory proxy, account with Yom, or central name allocation.
See the [compiler integration proposal](COMPILER.md) for the Alpha 5
generics/traits dependencies, shared identities and regression matrix.

```text
 Maintainer                                Consumer
 public github.com/team/math               explicit add github.com/team/math@v1.2.3
   yom.toml + public source                   | exact tag -> commit
   or reviewed adapter -> pack                | fetch declared files at commit
   tag v1.2.3 --------------------------------+
                                              v
                                    validate name/version/ABI/paths
                                       |                 |
                                    yom.lock        vendor/math
                                       |                 |
                              offline verify       path dependency
                                                         |
                                               import math -> math.add(2, 3)
```

GitHub owns the repository namespace. The repository path identifies the
publisher's project; the package name is a local binding, not a global name.
Two repositories claiming `math` must produce a conflict, never first-wins.
Changing tags cannot change a locked restore. Review initial source and
lock changes: a digest is not a publisher signature. Native code executes
in-process. A GitHub repository must provide a Yom interface; an arbitrary
Rust crate does not become a Yom module by changing its URL.

## Handoffs in dependency order

| Slice | Owner / prerequisite | Exit test |
|---|---|---|
| PM-GH1 | Lab after PM-01 | Tag → immutable files → lock → offline verification; source and native fixtures. Fail on unsupported link inputs and duplicate declared symbols. |
| PM-GH2 | Lab after GH1 review | Use two real maintainer-controlled public repositories and clean Windows MSVC/Linux GNU consumers. Demonstrate fresh install, restore after tag movement and offline compilation. Record URLs, commits, jobs and notices. Publishing needs separate approval. |
| Identity | Lead compiler join after YC-01 | Reject conflicting symbol owners across **all** imports, even outside this tool. Test repeated imports, same export name with distinct symbols, missing symbol and reversed link order. Run a combined C/Rust/HTTP executable. |
| HTTP | Adapter work order after PM-01 | Separate invalid URL from transport failures. Assert exact errors and 204/404/500, redirects, refusal and timeout. Review HTTPS provider, local test CA, valid and rejected certificates; run adapter-specific fmt, clippy and locked tests on both hosts. |
| Distribution | ADR-010 revision, P5.17–20 | One `yom add github.com/team/math@v1.2.3` edits the manifest and lock transactionally. Explicit sync restores a missing cache; locked compiler and editor remain offline. Share the driver parser; never embed the lab Python tool. |
| Multi-target | Distribution review | Commit a per-target index with artifact digests, toolchain, provider revision, features, dependency locks and licenses. Fetch only the host asset, verify before use, and diagnose missing targets. Test external GitHub release assets separately. |
| Graph | Distribution review | Resolve dependencies by canonical project identity. Start with exact versions and reject cycles/conflicts with both dependency paths. Review Go-style minimum version selection and major-version paths before adding ranges or automatic upgrades. |
| Interface | ADR-034 successor; Lead | Use package/export IDs, keep source spans for diagnostics. Separate symbol spelling from signature and ownership. Generate SDK, verifier and editor views from one reviewed model. Test hover/completion with no linking, including a missing artifact. |
| Wrappers | Interface + relevant P5 gates | Public Yom wrappers expose package errors and contracts; private bindings check lengths, UTF-8, embedded NUL, binary output, allocation and release. Test ordinary and `?` returns; keep impure calls out of predicates. |
| Resources | NI-03, P5.07–08 and P5.21 | Exercise SQLite through normal Yom resources, exactly-once statement-before-connection cleanup including failed conversions. Measure reusable HTTP clients, multiple staticlibs, latency, memory and binary size before optimizing. |
| Async | Reserved NI-05 / Phase 6 | Review lifetime, thread, cancellation and shutdown protocols before callbacks or futures. |

Before a compiler merge, reconcile ADR approvals and the current Alpha 5
base in a separate worktree. Run remote workspace gates and both-host
conformance including traits, generics and contract cases. Obtain fresh
independent review; no lab result counts as a phase gate.
