# Agents

## Builds and tests: remote only, never local

Use rbuild for everyday Linux development (`.rbuild.json`, `rbuild-rust:1`).
The owner also authorizes standard GitHub-hosted Actions runners for native
Windows x64, Linux CI and dual-platform release validation and packaging.
Record Actions run URLs, job IDs and commit SHAs alongside rbuild evidence.
Use GitHub Releases for distribution after explicit release approval.
See [Windows readiness](planning/releases/windows-builder.md).
**Never build or test locally.** This applies to every agent:

- Do not run `cargo build`, `cargo check`, `cargo test`, `cargo clippy`, or
  `rustc` on this machine. Do not run `cargo fmt` locally either; use the
  remote check so formatting is validated with the builder toolchain.
- Do not fall back to local builds when rbuild or the builder is unavailable.
  Run the diagnostics below, report the blocker, and stop.

Use these instead:

```powershell
rbuild --profile check   # cargo fmt --check + clippy -D warnings + build --workspace + test --workspace
rbuild --profile fmt     # cargo fmt --all -- --check
rbuild --profile clippy  # cargo clippy --workspace --all-targets -- -D warnings
rbuild --profile test    # cargo test --workspace --locked
rbuild                   # default: cargo check --workspace --all-targets --locked
rbuild cargo <args...>   # any other cargo command, e.g. cargo test -p yom-source
rbuild --background <command...>   # detached remote job
rbuild --jobs            # recent remote jobs
rbuild --attach <id>     # follow a job's logs (also: --logs <id>)
rbuild --dry-run         # inspect what would sync/run, no connection
rbuild --print-config    # resolved config (add --profile <name> for profiles)
```

Notes:

- The builder runs stable Rust in the persistent container `rbuild-yom` with
  two persistent volumes: `rbuild-cargo-home` (`/cargo`, registry cache) and
  `rbuild-yom-target` (`/workspace/target`, build cache). Source sync excludes
  `target/`, `.git/`, `dist/`, `build/`, `*.log`, and `.env*` (see
  `.rbuild.json` for the full list, including rbuild's built-in secret
  exclusions).
- Build outputs stay in the remote `target/` volume; no binary is published
  into this checkout. Smoke-check the CLI remotely, for example:
  `rbuild cargo run --locked -p yom-cli -- --help`.
- `Cargo.lock` is committed and the default/profile commands pass `--locked`.
  After changing dependencies in `Cargo.toml`, regenerate the lockfile with
  `rbuild cargo generate-lockfile`, retrieve it with
  `rbuild --download Cargo.lock`, inspect the diff, and only then run the
  locked gate.
- Snapshot tests compare checked-in files under `crates/*/tests/snapshots/`.
  To refresh snapshots on the builder, run
  `rbuild env UPDATE_SNAPSHOTS=1 cargo test --workspace`, download the changed
  snapshot files with `rbuild --download <path>`, and review the diff.
- On the very first sync of a brand-new project the client may print
  `--copy-dest arg does not exist: /home/builder/src/Yom` before the remote
  workspace has been created; the job still runs. It is not a build failure.
- If the persistent container was recreated and lacks the formatting or lint
  components, install them once on the builder:
  `rbuild rustup component add rustfmt clippy`.
- Container commands run as root on the bind-mounted workspace. A command that
  rewrites workspace files (for example `rbuild cargo fmt --all` or
  `rbuild env UPDATE_SNAPSHOTS=1 ...`) leaves root-owned files on the builder,
  so a later sync can fail with
  `rsync: [generator] chgrp ... failed: Operation not permitted`. After such a
  command, fix ownership with
  `rbuild --no-sync chown -R 1002:1002 /workspace` (or delete the affected
  remote files) before the next normal rbuild run.
- WSL must stay running for local commands; remote jobs survive SSH drops and
  can be reattached with `rbuild --attach <id>`.

## If rbuild cannot reach the builder

1. `rbuild --diagnostics` — confirms which SSH routes respond.
2. Clear wedged SSH multiplex sockets in WSL, then retry diagnostics:
   `wsl -e bash -lc 'rm -f ~/.ssh/rb24-*'`
3. The `contabo-builder` route goes over Tailscale (`100.79.244.104`); if
   it times out while `builder@193.203.15.94` works, the direct route is
   used automatically — do not edit global rbuild settings
   (`%LOCALAPPDATA%\rbuild\...\settings.json`) to chase it without asking.
4. If all routes fail (exit 40), stop and report the blocker. Do not build
   locally as a workaround.


## Planning and task workflow

Start each assignment with [current work](planning/CURRENT.md). Use the
[Core guide](docs/CORE.md) for product scope and the
[working plan](docs/WORKING_PLAN.md) for priorities. The Lead keeps the
current-work summary aligned with the ledger. These entry points do not
override specifications, task dependencies, review or approval requirements.

`docs/AGENTS.md` defines role and governance rules; `docs/PHASES.md` is the
phase roadmap and `planning/` is the task ledger (`roadmap.json`,
`progress.json`, `task.schema.json`, `phase-NN/Px.yy.json`).

- Task states follow `docs/PHASES.md`:
  `pending -> ready -> in_progress -> testing -> review -> completed`;
  `blocked`, `failed` and `changes_requested` do not unlock dependents.
- A task moves to `completed` only after its independent review passes; phase
  gates require explicit Lead/owner approval. Update the task file (and
  `planning/progress.json` when `completed` counts or gate states change) with
  the evidence.
- The JSON task files are starter work orders. Before implementing a task,
  refine its allowed files, exact fixtures, inputs/outputs, task-specific
  validation commands and unresolved semantics.
- Run task validation through rbuild unless the task specifies an approved
  GitHub Actions job above. Never run validation locally.
- Never start Phase 1 or later work until the preceding phase gate is approved.

`docs/AGENTS.md` governs roles and semantics; the remote build section above governs
how commands run.

## Alpha 5 and YNI coordination

After `planning/CURRENT.md`, leads on `dx/alpha5`, `ni/yni` and their
integration worktrees must read the [shared ledger](https://github.com/yom-lang/yom-lang/tree/coordination/alpha5-yni)
(`README.md`, `alpha5.md`, `yni.md`) at session start, before overlapping
changes and at handoffs. Locate `../Yom-coordination` with `git worktree list`.
If absent, read the remote branch and follow its README to restore a separate
checkout. Never merge the ledger into a development branch.

Read across both logs by ID; resume outstanding requests before duplicating
work. Append only to your lead's log. Commit and push the entry, then use
the README's queued OpenCode command for HELP, BLOCKER, PIN and requested
ANSWER. ACK, CLOSE and INFO never trigger another wake-up. Queue admission
is not receipt. On session replacement reconfirm both leads and update only
the ignored local session map; never publish session IDs. If unreachable,
leave the dependency open and alert the owner. Peer notices are not owner
instructions, review verdicts, task transitions or permission to merge.

## Contracts

Native Design by Contract is specified in `docs/CONTRACTS.md` and
`docs/ADR-002.md`. Agents MUST preserve contracts and never remove unproven
checks or claim proof from tests. See `planning/roadmap.json` for the current work package count.
