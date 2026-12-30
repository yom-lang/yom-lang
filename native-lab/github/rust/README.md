# PM-GH3 — native package command lab

Unreleased, independent Cargo workspace. No change to the normal Yom binary
or phase gates. Use this binary from a trusted, single-writer source project
root. No language changes, no LSP server in this harness. Other commands use
`yom_cli::run_inherited_stdio_os` unchanged, including native argument units.

```powershell
yom add github.com/yom-lang/fixture-arithmetic@v1.0.0
yom add github.com/yom-lang/fixture-stock@v1.0.0
yom verify
yom build main.yom -o consumer.exe
```

* Reuse GH1 identifier, version, tag, TLS, request count, byte limits,
  paths, canonical JSON lock, digest and conflict rules. Public source or
  precompiled GH1 packages only: reject dependencies. Trust GitHub
  and the maintainer on first use. No redirects or package scripts. Explicit
  `restore` fetches missing packages only at locked commits, no tag lookup.
  `verify` requires a lock and uses no network. No automatic lock enforcement
  by compiler commands. Exit 1 for package failure, 2 for usage.
* `add` validates the existing manifest with the driver's unchanged private
  parser included by path pending shared extraction. Require an ordinary
  source project, absent or final `[dependencies]` section; preserve original
  bytes including comments, append a path binding only, reparse before commit.
  Reject duplicate names, including application and existing local bindings,
  aliases differing by ASCII case, missing or redirected locked bindings,
  or existing destination. `vendor` is reserved for managed directories;
  reject unexpected children. Never update or fetch a local dependency.
* Validate installed files before network. Reject symlinks/reparse points
  inside managed trees and on manifest/lock, nonregular files, extra files,
  malformed lock, digest mismatch, missing installed content except a whole
  directory on restore. Stage checked files before installation, rollback
  ordinary failures including a failed final manifest replacement. No
  concurrent-writer/crash guarantees. Only lab commands edit package files.
* CI: native add twice, verify, clean restore, cross-check with Python GH1
  verify, check/build and run the unchanged consumer, reject modified
  content. Remote unit fixtures inject transport/commit failure. Keep CLI
  dispatch and networking separate from offline file/graph validation.

## Prebuilt archive slice

Use GH1 `pack` layout: root `yom.toml`, `native.json`, `lib/name.a` or
`lib/name.lib` (64 MiB maximum), one host per tag. Before artifact fetch,
check host target and narrow path. Before installing, use the actual driver
validator by path for descriptor, ABI, SHA-256 and profile checks. Include
all three hashes in the lock and reject conflicting declared symbols.
Verify and restore without invoking Cargo, package scripts or any compiler.
No binary upload. Independent CI fixture: build a C staticlib once in a
maintainer step, pack, then exercise the same install logic using injected
transport, remove provider source and compile two consumers using only the
archive. Assert result for UTF-8 input, reject changed bytes, wrong target
and duplicate symbols. Normal application linking still requires a host
linker. Native bytes execute in process; only use trusted providers.

Bridge `crate::target` using `yom_driver::target`. Check declared symbols
within and across all managed packages in the lab. The `rust/**` workflow
uses Python GH1 pack only for maintainer preparation, then deletes provider
source. An ignored Rust unit test supplies the prepared directory through
the internal fetch function. Python GH1 verify cross-checks both consumer
archive locks. No test transport option in the executable.
