# P5.14 process host: child fixture and cancellation design

Status: production dispatch in progress under the owner-approved parallel
Alpha 4 tracks. The owner superseded the fixed capture ceiling with
unrestricted capture, optional budgets and live streaming. See
[ADR-029](../../docs/ADR-029.md). The governing contract is
[alpha4-interfaces](alpha4-interfaces.md#f-a4-os-p51114).

## Contract the adapter must implement

```text
process.run(executable: string, args: Arguments) -> Result[ProcessOutput, ProcessError]
process.run_streamed(executable: string, args: Arguments) -> Result[ProcessOutput, ProcessError]
process.run_with_limit(executable: string, args: Arguments, max_bytes: int) -> Result[ProcessOutput, ProcessError]
process.stdout(output: ProcessOutput) -> buffer   (independent copy)
process.stderr(output: ProcessOutput) -> buffer   (independent copy)
process.status(output: ProcessOutput) -> Termination
```

`ProcessError` tags in order: `InvalidPath`, `InvalidArgument`,
`Launch`, `Capture`, `Wait`. `Termination` is `Exited(int)` or
`Signaled(int)`. A nonzero exit, including `Exited(7)`, is success
here, never `Launch`. Captured stdout and stderr are separate byte
buffers without a fixed policy cap. `run_streamed` inherits both parent
streams for live output and returns empty buffers with status. `run_with_limit`
uses the supplied inclusive per-stream budget instead (negative values are
`InvalidArgument`; test zero, exact, over and budgets above 8 MiB).
Both capture calls use the same cancellation path. Test 9 MiB per stream
with ordered blocks visible before exit and 8 MiB as an explicit budget.
There is no shell, no `PATH` search, no stdin content (immediate EOF), no
timeout, and no descendant management; the child's environment and
working directory are inherited unchanged. Only the direct child is
ever terminated; descendants are neither killed nor reaped.

### Long-running tools

Use `run_streamed` for forwarding build logs as they arrive. With inherited
handles, redirection, terminal detection and backpressure are provided by
the host. A child can buffer its own writes. No output is retained by Yom,
and the call returns the direct child's status. This meets log forwarding,
not programmatic chunk consumption.

For an AI client parsing events, or a build client reading a structured
progress protocol, the next interface needs a scoped live child distinct
from `ProcessOutput`. A single event reader should return tagged stdout or
stderr byte chunks as they arrive, preserving per-stream order; chunks may
split UTF-8 characters and protocol records. Keep only pending chunks, apply
backpressure, and never cap the total stream. Include stdin write/close,
explicit cancellation, exit status and deterministic cleanup on early
return. Require tests with split multibyte text, a slow consumer, concurrent
stderr, and a child waiting for a response before exiting. This needs an
ownership decision for live handles before it can be exposed to Yom.

#### Proposed ownership and flow control for interactive use

Consider a child that writes a progress record before reading a large
request. If the parent blocks writing the request and the child blocks
writing progress, neither can drain the other pipe. Merely exposing three
blocking streams is insufficient.

Prefer a single movable, non-cloneable child owner. Mutating operations
borrow it exclusively. A pump accepts pending input and reports partial
write progress alongside stdout/stderr chunks or a status change. It
must service both outputs even when stdin is backpressured, make progress
on stdin even with continuous output, and let the caller close stdin
independently. The caller retains any unwritten suffix. No background
queue should grow with the length of the session.

Distinguish direct-child exit from output EOF: drain the remaining bytes
normally, or allow cancellation when descendants retain pipes. Explicit
finish reports wait failures; cancellation and early scope exit close
owned pipes, terminate a still-running direct child and reap it once.
Moving transfers this obligation. Test early return, moved-owner use,
double finish, blocked stdin with concurrent output larger than pipe
capacity, and exit before EOF. This is a proposal, not a shipped API.

### Validation and spawn order

1. Executable empty, containing NUL, or not an absolute native path
   -> `InvalidPath`. On Windows, a `.bat`/`.cmd` suffix
   (case-insensitive) -> `InvalidArgument`; this is checked after
   path validity, so a relative batch name yields `InvalidPath`.
2. Negative budget or any argument containing NUL -> `InvalidArgument`. All arguments
   are validated before spawn, so this beats `Launch`.
3. Spawn failure of any kind -> `Launch`.
4. After spawn, wait failure -> `Wait`, taking precedence over
   `Capture` if both occur. Capture overflow or a reader I/O error
   -> `Capture`. No partial `ProcessOutput` is ever exposed.

The interpreter can exercise NUL errors directly with Rust strings.
Native Yom strings cannot represent embedded NUL. The length-aware
`yom_string_new` boundary rejects a forged C payload as an ABI violation
before its length is lost. A raw borrowed C string ends at its first NUL;
the process adapter cannot inspect bytes beyond that terminator.

Termination mapping: Unix signal death -> `Signaled(signal number)`;
otherwise `Exited(code)`. On Windows the full unsigned
`GetExitCodeProcess` value is preserved losslessly as a
non-negative `int` (e.g. `2147483648`, `0xFFFFFFFF` ->
`Exited(4294967295)`); `Signaled` never occurs on Windows. Note
`ExitStatus::code()` on Windows reinterprets the DWORD as `i32`, so
the adapter must read the raw exit code, not `code()`, to keep
high-bit codes positive. Retry `wait` on `Interrupted`.

## Fixture (`crates/yom-mir/tests/process_host.rs`)

The child is the test binary re-entered via `current_exe` with
`process_host_child_entry` selected by `--exact` (the existing
`yom-driver` pattern), mode in `YOM_PROCESS_HOST_MODE`, payload
argv after a literal `--`. Every spawn is direct-exec; no shell
anywhere, including the grandchild spawn. Child stream output is
sentinel-framed because libtest prints its own lines to the child's
stdout. The parent reference runner drains both pipes on reader
threads while the main thread waits — the shape the adapter must
reproduce so a child filling both pipes cannot deadlock.

| Test | Observation pinned |
|---|---|
| `echoes_exact_argv_with_fixed_stderr_and_exit_7` | Empty, spaced, quoted, trailing-backslash, Unicode, `--flag`, literal `--`, `-n`, tab arguments round-trip byte-exactly (length-prefixed echo); stderr is the fixed binary bytes; exit 7 is observed as a normal status |
| `binary_small_streams_are_exact_and_separate` | Literal bytes `00 01 … FF 0A 0D 00 7F 80` on stdout and a different literal set on stderr arrive unmixed and undecoded |
| `large_simultaneous_output_on_both_pipes_is_exact` | 1 MiB of position-patterned bytes on *both* pipes, written in alternating 8 KiB chunks; exceeds any pipe buffer, so completion proves concurrent draining. The size parameter serves the future 8 MiB / 8 MiB+1 boundary tests |
| `closed_stdin_is_immediate_eof` | With `Stdio::null()`, the child's stdin read returns 0 bytes at EOF |
| `child_inherits_cwd_and_environment_only` | Spawned in a `work dir` subdirectory with one variable set and one explicitly removed: cwd, set value (Unicode), and absence are all observed |
| `exit_codes_are_preserved_per_platform` | `exit 0` succeeds; `255` is `Some(255)` on both hosts; `exit(-1)` is `Some(255)` on Unix and `Some(-1)` (raw DWORD `0xFFFFFFFF`) on Windows — the reinterpretation the adapter must undo |
| `missing_absolute_executable_fails_to_launch` | Absolute nonexistent path: spawn `Err(NotFound)`, the adapter's `Launch` input |
| `killed_child_reports_signal_on_unix` | Parent `kill()` of a sleeping child: Unix `signal == Some(9)`, `code == None` (adapter: `Signaled(9)`); non-Unix: not successful |
| `descendant_holding_pipe_delays_eof_after_direct_child_reaped` | Direct child writes its framed payload, spawns a silent grandchild inheriting both pipes (`Stdio::inherit`), and exits 0. Parent reaps the direct child immediately, then proves stdout EOF does *not* arrive for 500 ms while the grandchild (which sleeps 5 s by construction) lives, and does arrive after it exits |
| `overflow_cancels_readers_kills_and_reaps_child` | Reference cancellation sequence at a 64 KiB harness cap against 256 KiB of output: first reader overflow cancels, main thread kills the direct child, both readers finish and are joined, child is reaped, no output exposed |

The fixture proves child-side determinism and host spawn/pipe
semantics on Linux x64 and native Windows x64. It does **not**
prove adapter mappings, caps, tags, or interpreter/native parity:
that needs the dispatch checkpoint's driver-level `os_process`
tests through both backends, including the 8 MiB boundary at limit
and limit+1 per stream, relative-path and `.bat`/`.cmd` rejection,
NUL arguments, and mandatory wait-failure injection.

## Capture adapter

Rust uses one owner thread and two readers with channels for completion.
Native C multiplexes both read ends on one thread. Streamed runs inherit
the parent's output directly and never allocate growing capture buffers.

1. Validate executable and arguments (order above); convert strings
   once at the boundary. Yom strings exclude NUL, but the adapter
   checks anyway — arguments can also arrive from native startup
   snapshots in forged/test paths.
2. Spawn with piped stdout/stderr, `Stdio::null()` stdin, inherited
   cwd/environment. Spawn error -> `Launch`.
3. Take both pipe read ends into reader threads. Each reader loops:
   check the shared cancel flag, read a chunk, append only if the
   running total stays within the caller budget, if supplied (a chunk that would cross the
   cap is discarded whole, never exposed), and on EOF or overflow
   or I/O error send its outcome over its channel and return.
   Buffers grow by chunk; do not pre-allocate 8 MiB per stream.
4. Main thread receives reader outcomes. On the first overflow or
   reader error: set cancel, kill the direct child
   (`Child::kill`; ignore already-exited), then drain the remaining
   outcome, join both readers, drop the pipe ends, and `wait`
   (retrying `Interrupted`). Wait failure here yields `Wait`,
   beating the `Capture` already recorded.
5. Normal path: both readers reach EOF, join them, then `wait`.
   A descendant holding a pipe therefore delays return until it
   closes its inherited copies — the accepted no-timeout/no-
   descendant-management consequence the `hold-pipe` fixture
   demonstrates. Wait status is mapped per the table above and
   only then is the sealed `ProcessOutput` constructed; on any
   error the buffers are dropped and no owner escapes.

## Cancellation decision: Option B

Step 4's "set cancel, then join" only works if a reader blocked in
`read` wakes up. Killing the direct child closes its pipe copies,
so readers wake with EOF — **unless a descendant inherited the
pipe**, in which case a plain blocking `read` never returns and
the join hangs. The interface contract requires readers to be
cancellable even then. Options, all needing a dispatch decision
because `yom-mir` currently has no libc/windows dependency and the
workspace forbids `unsafe_code`:

| Option | Deadlock-free with descendant? | Cost |
|---|---|---|
| A. Std-only reader threads, cancel checked between reads, kill child on overflow | No — blocked `read` wakes only when every write end closes | None to deps/lints; violates the descendant clause |
| B. Nonblocking read ends + `poll(2)` loop (Unix) / `PeekNamedPipe` poll (Windows) over the std-obtained pipe handles | Yes — readers re-check the cancel flag every poll timeout (propose ≤ 50 ms) | One FFI call each; needs `libc` + `windows-sys` deps and a scoped `unsafe_code` exception with documented fd/handle ownership invariants; lockfile regenerated by Lead |
| C. Windows overlapped `ReadFile` + cancel event; Unix as B | Yes | Most machinery; two different models to keep semantically identical |

Notes for reviewers: closing a duplicated read fd from another
thread does **not** reliably wake a blocked Linux `read` (the file
description stays alive) and is a fd-reuse hazard, so "close to
cancel" is rejected. On Windows, closing/duplicating handles
likewise does not cancel a pending `ReadFile` (`CancelIoEx` would
be needed). Setting `O_NONBLOCK` on a cloned fd affects the shared
file description, which is exactly the reader's fd in option B and
is safe because the read end is closed on every exit path anyway.

Decision: **option B** — one small safe abstraction
(`read_chunk_or_cancel`) with the poll loop, keeping semantics
identical on both hosts. Option A can hang if a descendant inherits
stdio. The `hold-pipe` and `overflow` fixtures above guard this case
using an explicit budget at dispatch.

## Dispatch review

Independent review accepted code and FFI through
`bc153dcd62ce1e333e550f95abcb3e9011aa67bb`. The workspace passed
`20261229T155910Z-4103e732a1ba` and [final CI](https://github.com/yom-lang/yom-lang/actions/runs/52558782622)
passed Windows `162620158419` and Linux `162620158896`. This covers the
three synchronous calls. The interactive proposal remains open.

## Dispatch checklist (separate approved row)

- Owner directed both tracks to proceed. Use recommended Option B:
  isolate `libc` and `windows-sys` calls in the private `yom-pipe` crate,
  deny unsafe by default there and allow only documented polling functions.
  Keep the workspace forbid lint for all other crates. Require independent
  safety review before acceptance.
- Require a test-only wait provider for both backends. Script one
  interrupted attempt before the real wait and assert successful retry.
  For permanent failure, reap the real child once and replace its status
  with a non-interrupted error. Assert `Wait` on normal completion and
  after capture overflow, no exposed output, joined readers, closed pipes
  and exactly one reap. Keep injection inaccessible to Yom programs.
- Private adapter in `crates/yom-mir/src/interpret/process.rs`
  (Lead wires `interpret.rs`), trusted catalog/__process bindings
  and verifier context mirroring ADR-029's env checkpoint, bundled
  `std.process` wrappers, production catalog grant.
- Driver `os_process` tests: interpreter/native parity on both
  hosts; cap at limit and limit+1 on each stream; relative path,
  `.bat`/`.cmd` case variants, empty executable, NUL argument;
  nonzero vs launch; Unix signal; Windows `0xFFFFFFFF`; inherited
  cwd/env; stdin EOF; move/clone/drop of the result; no effects
  during check/editor/failed builds.
- Validation: `rbuild cargo test --locked -p yom-mir --test process_host`,
  `rbuild --profile check`, Actions `alpha3.yml` on
  `windows-2025` and `ubuntu-24.04`.
