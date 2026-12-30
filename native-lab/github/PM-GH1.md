# PM-GH1 lab contract

Only `native-lab/github/` in `Yom-github-packages`. Configuration frozen.
Both `rbuild --print-config` and `rbuild --dry-run` showed YomNIPMGH1,
`/home/builder/src/YomNIPMGH1`, `rbuild-yomnipmgh1`, volumes
`rbuild-yomnipmgh1-cargo-home` and `rbuild-yomnipmgh1-target`. Remote Python
3.11.2 job `20261230T144030Z-004f014b9f8e`. Linux evidence only; junction
and real Windows/filesystem qualification belongs to GH2. Run `test_yompm.py`
from this directory, fixtures in temporary directories.

`python3 yompm.py` commands, cwd = trusted single-writer consumer root.
No subprocess, Git, Cargo, scripts, redirects, automatic retries or uploads.
Use HTTPS GitHub API `/repos/owner/repo/git/ref/tags/vX.Y.Z`, follow at most
four annotated tag objects via `/git/tags/SHA` to a commit. Raw files only
at `https://raw.githubusercontent.com/owner/repo/SHA/path`. Request timeout
10s per socket operation; limit metadata to 1 MiB, source 4 MiB and archive
64 MiB. At most eight requests per package. HTTP 200 only.

* `add github.com/owner/repo@vX.Y.Z`: lowercase ASCII alphanumeric owner
  with internal single hyphens; repo starts alphanumeric then lowercase
  alphanumeric, `_` or `-`. Version components decimal, no leading zeros.
  Exact version minus `v` must equal package version. Reject other spellings.
  Validate any existing lock and vendor content offline first. Reject repeated
  repository, package name or declared symbol across packages. Print path
  dependency for manual insertion; no manifest edits.
* Files: `yom.toml` schema_version integer 1, only `[package]` name/version
  plus either `entry` or `[native] descriptor = "native.json"`, no dependencies.
  Name `[a-z][a-z0-9_]*` except std. Entry `file.yom` or `src/file.yom`,
  archive `lib/file.a` (Linux GNU) or `lib/file.lib` (Windows MSVC), file stem
  same grammar as name. Reject Windows device stems, links, reparse points,
  ambiguous case and other paths. Strict ADR-034/035 JSON keys/types, unique
  keys, ABI/schema 1, export/profile/symbol grammar, library names and digest.
  Require x86_64 host triple on consumption. Driver remains authoritative.
* `yom.lock` lab JSON `{"format":"gh1","packages":{"name":{"source":"github.com/owner/repo@vX.Y.Z","commit":"40 lowercase hex","files":{"path":"64 lowercase SHA256 hex"}}}}`.
  Sort all keys, compact separators, ASCII, final LF. Require canonical bytes
  and exact downloaded file set above. No unknown keys. Stage before installing
  `vendor/name`, never overwrite an existing directory or foreign lock.
  Only add extends a valid lock via atomic replacement, roll back newly
  installed directories on ordinary write failure. No crash/concurrency guarantee.
* `verify`: require lock and compare all installed packages offline, reject
  extra files inside a package. `restore`: validate existing packages, fetch
  only missing directories at locked commits, never resolve tags. Check all
  hashes and conflicts before installation. No lock rewrite.
* `pack NAME VERSION EXPORT SYMBOL LIB REPORT OUT`: host staticlib, one
  `native-static-libs:` line with Linux `-lNAME` or Windows `NAME.lib` tokens
  per ADR-035. Deduplicate first occurrence, reject unknown or empty inputs.
  Stage manifest, descriptor and `lib/NAME.a` or `.lib` together, rename
  to absent OUT only. No network. Publishing here means local install only.

## Fixture matrix

Success exit 0. All rejected cases exit 1 with reason (usage errors 2).
Snapshot outputs around failures and prohibit subprocess calls throughout.
Only explicit add/restore may call fake transport, never after rejection.

| Mutation | Expected |
|---|---|
| lightweight, four annotated tags, fifth tag, redirect, timeout, oversized response | pinned success through four; reject depth/HTTP/timeout/size; assert timeout and request count |
| `.git`, port, query, extra segment, dot traversal, mixed case, percent encoding, leading zero | invalid ID, zero requests |
| wrong version, dependencies, drive, UNC, backslash, uppercase, device, traversal, symlink vendor or entry | reject manifest/path; existing local violations before network |
| two clean runs, moved tag, missing vendor, changed response | identical lock and file hashes; restore at commit only; reject changed bytes |
| corrupt lock/hash, changed local file, extra file, existing destination, injected lock write failure | fail without overwriting, no partial install |
| second repository same package or symbol | conflict before installation |
| malformed native schema/ABI/target/profile/digest/library; duplicate key | field rejection |
| both token styles on corresponding target, duplicates, unsupported/path token, existing OUT | ordered deduplication or fail without output changes |
