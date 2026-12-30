//! Private `std.process` adapter for the MIR interpreter (P5.14
//! row, ADR-029; contract in
//! `planning/phase-05/process-host.md` and
//! `planning/phase-05/alpha4-interfaces.md`).
//!
//! `process.run(executable, args)` returns
//! `Result[ProcessOutput, ProcessError]`: the sealed output owns
//! two independent byte streams and the child's termination, and
//! no partial output is ever exposed. Retention is uncapped by
//! default (an `i64::MAX` budget); `run_with_limit` retains at
//! most the caller's `max_bytes` per stream with no additional
//! ceiling, and `run_streamed` retains nothing at all — the
//! child inherits this process's stdout/stderr and streams live,
//! so its result carries empty buffers and the normal status.
//! The interpreter dispatches the verified `EnvOp::ProcessRun`,
//! `EnvOp::ProcessRunWithLimit` and `EnvOp::ProcessRunStreamed`
//! calls here; `ProcessStdout`/`ProcessStderr`/`ProcessStatus`
//! are pure copies out of that sealed record (in
//! `interpret.rs`). Validation precedes spawn in the reviewed
//! order: executable empty/NUL/non-absolute is `InvalidPath`, a
//! Windows `.bat`/`.cmd` executable is `InvalidArgument`, any NUL
//! argument is `InvalidArgument`, spawn failure is `Launch`, a
//! wait failure is `Wait` (taking precedence over `Capture`), and
//! capture overflow or a reader I/O error is `Capture`. A nonzero
//! exit is success. There is no shell, no `PATH` search, stdin is
//! closed (immediate EOF), cwd/environment are inherited, there
//! is no timeout, and only the direct child is ever killed.
//!
//! For the retaining modes, one owner thread spawns and waits;
//! two reader threads drain the pipes through the cancellable
//! poll loop in `yom-pipe`
//! (process-host Option B), so a child filling both pipes cannot
//! deadlock and — the descendant clause — a reader blocked while
//! a grandchild holds the inherited write end still wakes within
//! one poll slice once cancellation is signalled. On the first
//! capture failure the main thread sets the shared cancel flag,
//! kills the direct child, drains the remaining reader outcome,
//! joins both readers, and only then waits (retrying
//! `Interrupted`). Wait failures therefore never leave a reader,
//! a pipe end, or an unreaped child behind.
//!
//! Waiting is behind the [`WaitProvider`] seam so tests can script
//! interrupted and permanently failing waits without any host
//! effect leaking into Yom programs: the provider is a
//! host-side Rust value handed to the adapter by the interpreter
//! entry point, never a Yom-visible operation. Production uses
//! [`RealWaitProvider`], one `Child::wait` per attempt.
//!
//! The interactive owner ([`InteractiveChild`], ADR-031) reuses
//! the same validation, status mapping and wait seam for
//! `process.spawn`/`pump` and friends: no threads, no hidden
//! queues, one fair nonblocking step per stream per pump through
//! the single-step ends in `yom-pipe`, and the latest chunk per
//! stream retained (bounded) for chunk copies. Its `Drop` is the
//! infallible best-effort cleanup normally run by dropping the
//! sealed `Child` owner.

use std::io;
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use yom_pipe::{PipeReader, PipeWriter, ReadChunk, TryReadChunk, TryWriteChunk};

/// Typed recoverable failures of one process launch, mirroring
/// the canonical `ProcessError` enum variant-for-variant. Tags
/// are the exact `ProcessError` discriminants in reviewed order:
/// `InvalidPath` 0, `InvalidArgument` 1, `Launch` 2, `Capture` 3,
/// `Wait` 4.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum ProcessError {
    /// Empty, NUL-containing, or non-absolute executable path.
    InvalidPath,
    /// Windows batch executable, or an argument containing NUL.
    InvalidArgument,
    /// The spawn itself failed.
    Launch,
    /// A stream overflowed its cap or a reader failed.
    Capture,
    /// Waiting for the (already reaped or running) child failed.
    Wait,
}

impl ProcessError {
    /// Every variant, in tag order.
    #[allow(dead_code)]
    pub(super) const ALL: [Self; 5] = [
        Self::InvalidPath,
        Self::InvalidArgument,
        Self::Launch,
        Self::Capture,
        Self::Wait,
    ];

    /// The exact canonical `ProcessError` discriminant.
    pub(super) const fn tag(self) -> u32 {
        match self {
            Self::InvalidPath => 0,
            Self::InvalidArgument => 1,
            Self::Launch => 2,
            Self::Capture => 3,
            Self::Wait => 4,
        }
    }

    /// The canonical `ProcessError` variant spelling.
    pub(super) const fn variant_name(self) -> &'static str {
        match self {
            Self::InvalidPath => "InvalidPath",
            Self::InvalidArgument => "InvalidArgument",
            Self::Launch => "Launch",
            Self::Capture => "Capture",
            Self::Wait => "Wait",
        }
    }
}

/// How the direct child terminated, mirroring the canonical
/// `Termination` enum: `Exited` tag 0 or `Signaled` tag 1, each
/// carrying one `int` payload. On Windows the full unsigned exit
/// code is preserved losslessly as a non-negative `int` and
/// `Signaled` never occurs.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Termination {
    /// The child exited with this code (nonzero is success here).
    Exited(i64),
    /// The child was killed by this signal (Unix only).
    Signaled(i64),
}

impl Termination {
    /// Both variants, in tag order.
    #[allow(dead_code)]
    pub(super) const ALL: [Self; 2] = [Self::Exited(0), Self::Signaled(0)];

    /// The exact canonical `Termination` discriminant.
    #[allow(dead_code)]
    pub(super) const fn tag(self) -> u32 {
        match self {
            Self::Exited(_) => 0,
            Self::Signaled(_) => 1,
        }
    }

    /// The canonical `Termination` variant spelling.
    #[allow(dead_code)]
    pub(super) const fn variant_name(self) -> &'static str {
        match self {
            Self::Exited(_) => "Exited",
            Self::Signaled(_) => "Signaled",
        }
    }

    /// The exact exit code or signal number payload.
    #[allow(dead_code)]
    pub(super) const fn code(self) -> i64 {
        match self {
            Self::Exited(code) | Self::Signaled(code) => code,
        }
    }
}

/// The captured result of one successful launch: the two stream
/// byte vectors and the termination record. Constructed only
/// after both readers reached EOF, were joined, and the child was
/// reaped without a wait failure; dropped whole on any error.
pub(super) struct CapturedOutput {
    /// Everything the child wrote to stdout, undecoded.
    pub(super) stdout: Vec<u8>,
    /// Everything the child wrote to stderr, undecoded.
    pub(super) stderr: Vec<u8>,
    /// How the direct child terminated.
    pub(super) termination: Termination,
}

/// One attempt at reaping a spawned child. Implementations make
/// exactly one wait attempt per call and report the termination
/// or the raw I/O error; the adapter owns the retry policy
/// (retry `Interrupted`, surface anything else as
/// [`ProcessError::Wait`]). Test implementations script failures
/// around a real child; Yom code can never supply one.
pub(super) trait WaitProvider {
    fn wait(&mut self, child: &mut Child) -> io::Result<Termination>;

    /// One nonblocking reap attempt for the interactive adapter:
    /// `Ok(Some)` when the direct child has exited (its status is
    /// cached by `std` and by the interactive owner), `Ok(None)`
    /// while it is still running. The default forwards to
    /// `Child::try_wait` with the same status mapping as `wait`;
    /// test providers may script failures around a real child.
    fn try_wait(&mut self, child: &mut Child) -> io::Result<Option<Termination>> {
        Ok(child.try_wait()?.map(termination_from_status))
    }
}

/// The production provider: one real `Child::wait` per attempt,
/// with the raw platform status mapped to [`Termination`].
pub(super) struct RealWaitProvider;

impl WaitProvider for RealWaitProvider {
    fn wait(&mut self, child: &mut Child) -> io::Result<Termination> {
        Ok(termination_from_status(child.wait()?))
    }
}

/// Maps one raw host status to the lossless [`Termination`]
/// record. Unix signal death is `Signaled(signal)`; everything
/// else is `Exited(code)`.
#[cfg(unix)]
fn termination_from_status(status: ExitStatus) -> Termination {
    use std::os::unix::process::ExitStatusExt;

    match status.signal() {
        Some(signal) => Termination::Signaled(i64::from(signal)),
        None => Termination::Exited(i64::from(status.code().unwrap_or(-1))),
    }
}

/// Windows status mapping: the stable `ExitStatus::code()` (an
/// `i32` reinterpretation of the raw DWORD) cast through `u32`
/// back to the full unsigned value, then widened losslessly to
/// `i64` — so `0xFFFFFFFF` is `4294967295` and `2147483648`
/// stays positive. `Signaled` never occurs on Windows.
#[cfg(windows)]
fn termination_from_status(status: ExitStatus) -> Termination {
    Termination::Exited(status.code().map_or(-1, |code| i64::from(code as u32)))
}

#[cfg(not(any(unix, windows)))]
fn termination_from_status(status: ExitStatus) -> Termination {
    Termination::Exited(i64::from(status.code().unwrap_or(-1)))
}

#[cfg(windows)]
fn has_batch_suffix(executable: &str) -> bool {
    executable
        .trim_end_matches([' ', '.'])
        .rsplit_once('.')
        .map(|(_, extension)| extension)
        .is_some_and(|extension| {
            extension.eq_ignore_ascii_case("bat") || extension.eq_ignore_ascii_case("cmd")
        })
}

/// Validates the executable spelling before anything else:
/// empty, NUL-containing, or non-absolute is `InvalidPath`; on
/// Windows a `.bat`/`.cmd` suffix (case-insensitive) is
/// `InvalidArgument`, checked only after path validity so a
/// relative batch name still yields `InvalidPath`.
fn validate_executable(executable: &str) -> Result<(), ProcessError> {
    if executable.is_empty() || executable.contains('\0') || !Path::new(executable).is_absolute() {
        return Err(ProcessError::InvalidPath);
    }
    #[cfg(windows)]
    if has_batch_suffix(executable) {
        return Err(ProcessError::InvalidArgument);
    }
    Ok(())
}

/// Validates every argument before spawn, so a NUL argument beats
/// a `Launch` failure. Yom strings already exclude NUL; the check
/// is defensive for forged/test inputs, exactly as documented.
fn validate_arguments(args: &[String]) -> Result<(), ProcessError> {
    if args.iter().any(|arg| arg.contains('\0')) {
        Err(ProcessError::InvalidArgument)
    } else {
        Ok(())
    }
}

/// Waits through `provider`, retrying `Interrupted` attempts and
/// reporting any other failure as [`ProcessError::Wait`] without
/// further attempts (the child may already be reaped by a failing
/// test provider; a second wait is never issued).
fn wait_with_retry(
    child: &mut Child,
    provider: &mut dyn WaitProvider,
) -> Result<Termination, ProcessError> {
    loop {
        match provider.wait(child) {
            Ok(termination) => return Ok(termination),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(ProcessError::Wait),
        }
    }
}

/// Runs one absolute executable with `args`, retaining both
/// streams with an `i64::MAX` budget (no hard ceiling) under the
/// real wait provider. This is the entry the interpreter
/// dispatch calls for `process.run`.
pub(super) fn run(executable: &str, args: &[String]) -> Result<CapturedOutput, ProcessError> {
    run_with_limit(executable, args, i64::MAX)
}

/// Runs one absolute executable retaining at most `max_bytes`
/// per stream — exactly the caller's budget, with no additional
/// ceiling. Zero is a valid budget (only a completely silent
/// child fits it). A negative budget is
/// [`ProcessError::InvalidArgument`], checked after executable
/// validation so path errors keep their precedence.
pub(super) fn run_with_limit(
    executable: &str,
    args: &[String],
    max_bytes: i64,
) -> Result<CapturedOutput, ProcessError> {
    let mut provider = RealWaitProvider;
    run_with_limit_with_provider(executable, args, max_bytes, &mut provider)
}

/// [`run_with_limit`] with a caller-supplied wait provider
/// (host-side tests only).
#[allow(dead_code)]
pub(super) fn run_with_limit_with_provider(
    executable: &str,
    args: &[String],
    max_bytes: i64,
    provider: &mut dyn WaitProvider,
) -> Result<CapturedOutput, ProcessError> {
    validate_executable(executable)?;
    if max_bytes < 0 {
        return Err(ProcessError::InvalidArgument);
    }
    let cap = usize::try_from(max_bytes).unwrap_or(usize::MAX);
    run_inner(executable, args, cap, provider)
}

/// Runs one absolute executable with a caller-supplied wait
/// provider and no retention ceiling. The provider seam is
/// host-side Rust only (tests); no Yom operation can reach it.
#[allow(dead_code)]
pub(super) fn run_with_wait_provider(
    executable: &str,
    args: &[String],
    provider: &mut dyn WaitProvider,
) -> Result<CapturedOutput, ProcessError> {
    run_inner(executable, args, usize::MAX, provider)
}

/// Runs one absolute executable like [`run`], except the child
/// inherits this process's stdout/stderr (`Stdio::inherit` on
/// both) and streams there live: nothing is retained, no reader
/// threads run, and the result carries empty buffers with the
/// normal termination record. Stdin stays closed and spawn/wait
/// errors map exactly as for [`run`] (`Launch`/`Wait`; there is
/// no capture stage, so no `Capture`).
pub(super) fn run_streamed(
    executable: &str,
    args: &[String],
) -> Result<CapturedOutput, ProcessError> {
    let mut provider = RealWaitProvider;
    run_streamed_inner(executable, args, &mut provider)
}

/// [`run_streamed`] with a caller-supplied wait provider
/// (host-side tests only).
#[allow(dead_code)]
pub(super) fn run_streamed_with_provider(
    executable: &str,
    args: &[String],
    provider: &mut dyn WaitProvider,
) -> Result<CapturedOutput, ProcessError> {
    run_streamed_inner(executable, args, provider)
}

fn run_streamed_inner(
    executable: &str,
    args: &[String],
    provider: &mut dyn WaitProvider,
) -> Result<CapturedOutput, ProcessError> {
    validate_executable(executable)?;
    validate_arguments(args)?;
    let mut command = Command::new(executable);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    // Working directory and environment inherited, as for `run`.
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(_) => return Err(ProcessError::Launch),
    };
    let termination = wait_with_retry(&mut child, provider)?;
    Ok(CapturedOutput {
        stdout: Vec::new(),
        stderr: Vec::new(),
        termination,
    })
}

/// Bytes one interactive pump step reads from one stream and at
/// most offers to stdin. The latest-chunk copies inside
/// [`InteractiveChild`] therefore never exceed this bound per
/// stream: progress is made by pumping again, never by retaining
/// a cumulative, unbounded queue inside the adapter.
const PUMP_CHUNK_BYTES: usize = 8192;

/// The longest sleep between two no-progress pump steps. The
/// caller-visible timeout is still honoured: a pump returns on
/// the first progress step, so added latency is at most one
/// slice.
const PUMP_POLL_SLICE: Duration = Duration::from_millis(5);

/// One interactive direct child (ADR-031): the sealed `Child`
/// owner behind `process.spawn`. The owner holds the real
/// `std::process::Child`, its three nonblocking pipe ends from
/// `yom-pipe`, and the latest chunk read from each output stream.
///
/// Invariants and transitions (ADR-031):
///
/// * No thread and no internal queue: [`Self::pump`] makes one
///   fair step (one read attempt per output, one write attempt,
///   one exit poll) and returns on any progress, exit/EOF
///   transition, or timeout. Chunk copies retained here are only
///   the latest step's bytes per stream; the caller copies them
///   out before pumping again, so retention is bounded by
///   [`PUMP_CHUNK_BYTES`] per stream regardless of total output.
/// * `exit_observed` means a `try_wait` returned a status; the
///   status is cached in `termination` and the child is never
///   waited on again through the blocking path. `done` is
///   `exit_observed` plus both output EOFs observed.
/// * `finalized` is set only by a successful `finish` or
///   `cancel`, which also close every pipe end locally and set
///   all three public flags. The latest chunks survive
///   finalization. Every mutating call after finalization, a
///   premature `finish`, and a `pump` with an out-of-range offset
///   or a timeout below -1 are `InvalidArgument` before any I/O
///   or chunk replacement.
/// * A failed `finish`/`cancel`/`pump` (`Wait` beats `Capture`)
///   leaves the owner unfinalized with cleanup responsibility
///   retained: the caller can retry `cancel` or drop the owner.
/// * `Drop` is infallible best effort: close the owned ends, kill
///   the direct child only if it is still live, wait only if it
///   is unreaped, ignore every cleanup error, and never reap
///   twice (a cached termination means `std` already reaped it).
pub(super) struct InteractiveChild {
    child: Child,
    wait_provider: Box<dyn WaitProvider>,
    stdin: Option<PipeWriter>,
    stdout_reader: Option<PipeReader>,
    stderr_reader: Option<PipeReader>,
    latest_stdout: Vec<u8>,
    latest_stderr: Vec<u8>,
    stdin_is_closed: bool,
    stdout_eof: bool,
    stderr_eof: bool,
    exit_observed: bool,
    termination: Option<Termination>,
    finalized: bool,
    capture_failed: bool,
}

impl InteractiveChild {
    /// The most recent stdout chunk from the last pump step.
    pub(super) fn stdout_chunk(&self) -> &[u8] {
        &self.latest_stdout
    }

    /// The most recent stderr chunk from the last pump step.
    pub(super) fn stderr_chunk(&self) -> &[u8] {
        &self.latest_stderr
    }

    /// Whether stdin is closed: explicitly closed, broken because
    /// the read end is gone, or closed by finalization. Once true,
    /// no input is ever written again.
    pub(super) fn stdin_closed(&self) -> bool {
        self.stdin_is_closed
    }

    /// Read-only queries report the last observed state, as in the native ABI.
    pub(super) fn exited(&self) -> bool {
        self.exit_observed
    }

    /// Whether the direct exit and both output EOFs have been
    /// observed (after finalization, always true).
    pub(super) fn done(&self) -> bool {
        self.exit_observed && self.stdout_eof && self.stderr_eof
    }

    /// Records a direct-exit status the first time one is
    /// observed. Returns whether this call newly observed it.
    /// `Interrupted` attempts retry; any other failure is `Wait`.
    fn observe_exit(&mut self) -> Result<bool, ProcessError> {
        if self.termination.is_some() {
            return Ok(false);
        }
        loop {
            match self.wait_provider.try_wait(&mut self.child) {
                Ok(Some(termination)) => {
                    self.termination = Some(termination);
                    self.exit_observed = true;
                    return Ok(true);
                }
                Ok(None) => return Ok(false),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return Err(ProcessError::Wait),
            }
        }
    }

    /// Closes every locally owned pipe end and marks the local
    /// ends closed/EOF. The latest chunk copies are retained.
    fn close_pipes(&mut self) {
        self.stdin.take();
        self.stdin_is_closed = true;
        self.stdout_reader.take();
        self.stderr_reader.take();
        self.stdout_eof = true;
        self.stderr_eof = true;
    }

    fn finalize(&mut self, termination: Termination) -> Result<Termination, ProcessError> {
        self.termination = Some(termination);
        self.exit_observed = true;
        self.close_pipes();
        if self.capture_failed {
            return Err(ProcessError::Capture);
        }
        self.finalized = true;
        Ok(termination)
    }

    /// `close_stdin`: idempotent stdin EOF before finalization,
    /// succeeding even when stdin is already closed or broken.
    pub(super) fn close_stdin(&mut self) -> Result<(), ProcessError> {
        if self.finalized {
            return Err(ProcessError::InvalidArgument);
        }
        self.stdin.take();
        self.stdin_is_closed = true;
        Ok(())
    }

    /// `finish`: returns the cached termination once a done child
    /// (direct exit observed and both EOFs observed) is
    /// finalized. A premature finish is `InvalidArgument` and
    /// leaves the child unchanged.
    pub(super) fn finish(&mut self) -> Result<Termination, ProcessError> {
        if self.finalized {
            return Err(ProcessError::InvalidArgument);
        }
        if !self.done() {
            return Err(ProcessError::InvalidArgument);
        }
        let termination = self.termination.ok_or(ProcessError::InvalidArgument)?;
        self.finalize(termination)
    }

    /// `cancel`: closes the pipe ends and terminates only a
    /// still-live direct child (descendants holding inherited
    /// pipes are neither waited for nor signalled), then returns
    /// its termination once. A `Wait` failure leaves the owner
    /// unfinalized with cleanup responsibility retained, so a
    /// later `cancel` (or drop) can finish reaping.
    pub(super) fn cancel(&mut self) -> Result<Termination, ProcessError> {
        if self.finalized {
            return Err(ProcessError::InvalidArgument);
        }
        self.close_pipes();
        self.observe_exit()?;
        if let Some(termination) = self.termination {
            return self.finalize(termination);
        }
        let _ = self.child.kill();
        let termination = wait_with_retry(&mut self.child, &mut *self.wait_provider)?;
        self.finalize(termination)
    }

    /// `pump`: one fair duplex step repeated until progress, a
    /// transition, or the timeout. See the type docs for the
    /// state machine; the argument rules are ADR-031's: an
    /// offset outside `0..=input.len()` or a timeout below -1 is
    /// `InvalidArgument` before any I/O or chunk replacement, at
    /// the input length or on closed stdin the step writes zero
    /// and keeps draining, and a pump on an already-drained child
    /// returns zero immediately (replacing both chunks with the
    /// empty result of that drained step). Timeout 0 is a single
    /// poll, -1 waits indefinitely.
    pub(super) fn pump(
        &mut self,
        input: &[u8],
        offset: i64,
        timeout_ms: i64,
    ) -> Result<i64, ProcessError> {
        if self.finalized {
            return Err(ProcessError::InvalidArgument);
        }
        let offset = match usize::try_from(offset) {
            Ok(offset) if offset <= input.len() => offset,
            _ => return Err(ProcessError::InvalidArgument),
        };
        let limit = match timeout_ms {
            -1 => None,
            0 => Some(Duration::ZERO),
            positive if positive > 0 => Some(Duration::from_millis(positive as u64)),
            _ => return Err(ProcessError::InvalidArgument),
        };
        if self.done() {
            self.latest_stdout.clear();
            self.latest_stderr.clear();
            return Ok(0);
        }
        let started = Instant::now();
        loop {
            let mut step_stdout = Vec::new();
            let mut step_stderr = Vec::new();
            let mut accepted: i64 = 0;
            let mut progress = false;
            let mut capture_failed = false;
            let mut stdin_broke = false;

            if !self.stdout_eof {
                match self.stdout_reader.as_mut() {
                    Some(reader) => {
                        let (made, failed) =
                            pump_attempt_read(reader, &mut self.stdout_eof, &mut step_stdout);
                        progress |= made;
                        capture_failed |= failed;
                    }
                    None => capture_failed = true,
                }
            }
            if !self.stderr_eof {
                match self.stderr_reader.as_mut() {
                    Some(reader) => {
                        let (made, failed) =
                            pump_attempt_read(reader, &mut self.stderr_eof, &mut step_stderr);
                        progress |= made;
                        capture_failed |= failed;
                    }
                    None => capture_failed = true,
                }
            }

            // Never accept input on a step whose error would hide its count.
            self.latest_stdout = step_stdout;
            self.latest_stderr = step_stderr;
            self.capture_failed |= capture_failed;
            progress |= self.observe_exit()?;
            if capture_failed {
                return Err(ProcessError::Capture);
            }
            if !self.stdin_is_closed
                && offset < input.len()
                && let Some(writer) = self.stdin.as_mut()
            {
                let remaining = &input[offset..];
                let offered = &remaining[..remaining.len().min(PUMP_CHUNK_BYTES)];
                match writer.try_write(offered) {
                    Ok(TryWriteChunk::Written(count)) => {
                        accepted = count as i64;
                        progress |= count > 0;
                    }
                    Ok(TryWriteChunk::WouldBlock) => {}
                    Ok(TryWriteChunk::Closed) => {
                        stdin_broke = true;
                        progress = true;
                    }
                    Err(_) => {
                        self.capture_failed = true;
                        return Err(ProcessError::Capture);
                    }
                }
            }

            if stdin_broke {
                self.stdin_is_closed = true;
                self.stdin.take();
            }
            if progress || self.done() {
                return Ok(accepted);
            }
            match limit {
                Some(limit) => {
                    let elapsed = started.elapsed();
                    if elapsed >= limit {
                        return Ok(0);
                    }
                    std::thread::sleep(PUMP_POLL_SLICE.min(limit - elapsed));
                }
                None => std::thread::sleep(PUMP_POLL_SLICE),
            }
        }
    }

    /// Best-effort `Drop` cleanup without a provider: close the
    /// owned ends, kill only a still-live direct child, wait only
    /// if unreaped, ignore every error, and never reap twice.
    fn cleanup_best_effort(&mut self) {
        self.stdin.take();
        self.stdout_reader.take();
        self.stderr_reader.take();
        if self.termination.is_some() {
            return;
        }
        // One poll: a child that already exited is reaped by
        // `std` caching the status, so no second wait is issued.
        let mut running = true;
        loop {
            match self.child.try_wait() {
                Ok(Some(status)) => {
                    self.termination = Some(termination_from_status(status));
                    running = false;
                    break;
                }
                Ok(None) => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
        if !running {
            return;
        }
        let _ = self.child.kill();
        loop {
            match self.child.wait() {
                Ok(status) => {
                    self.termination = Some(termination_from_status(status));
                    break;
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => break,
            }
        }
    }
}

impl Drop for InteractiveChild {
    fn drop(&mut self) {
        self.cleanup_best_effort();
    }
}

fn pump_attempt_read(reader: &mut PipeReader, eof: &mut bool, sink: &mut Vec<u8>) -> (bool, bool) {
    #[cfg(test)]
    if INTERACTIVE_READ_FAULT.with(|fault| fault.take()) {
        return (false, true);
    }
    let mut buffer = [0u8; PUMP_CHUNK_BYTES];
    match reader.try_read_chunk(&mut buffer) {
        Ok(TryReadChunk::Data(count)) => {
            sink.extend_from_slice(&buffer[..count]);
            (true, false)
        }
        Ok(TryReadChunk::Eof) => {
            *eof = true;
            (true, false)
        }
        Ok(TryReadChunk::WouldBlock) => (false, false),
        Err(_) => (false, true),
    }
}

/// Spawns one interactive child (`process.spawn`, ADR-031) with
/// stdin/stdout/stderr all piped and made nonblocking, under the
/// production wait provider. Launch validation, status mapping,
/// inherited working directory and environment are exactly those
/// of `run`; a pipe-setup failure after a successful spawn kills
/// and reaps the direct child before reporting `Capture` (or
/// `Wait`, which keeps precedence).
pub(super) fn spawn(executable: &str, args: &[String]) -> Result<InteractiveChild, ProcessError> {
    spawn_inner(executable, args, Box::new(RealWaitProvider))
}

/// [`spawn`] with a caller-supplied wait provider (host-side
/// tests only).
#[allow(dead_code)]
pub(super) fn spawn_with_provider(
    executable: &str,
    args: &[String],
    provider: Box<dyn WaitProvider>,
) -> Result<InteractiveChild, ProcessError> {
    spawn_inner(executable, args, provider)
}

fn spawn_inner(
    executable: &str,
    args: &[String],
    mut provider: Box<dyn WaitProvider>,
) -> Result<InteractiveChild, ProcessError> {
    validate_executable(executable)?;
    validate_arguments(args)?;

    let mut command = Command::new(executable);
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Working directory and environment inherited, as for `run`.
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(_) => return Err(ProcessError::Launch),
    };

    let (stdin, stdout, stderr) =
        match (child.stdin.take(), child.stdout.take(), child.stderr.take()) {
            (Some(stdin), Some(stdout), Some(stderr)) => (stdin, stdout, stderr),
            (stdin, stdout, stderr) => {
                drop((stdin, stdout, stderr));
                return match kill_and_reap(&mut child, &mut *provider) {
                    Ok(_) => Err(ProcessError::Capture),
                    Err(error) => Err(error),
                };
            }
        };
    let writer = match PipeWriter::from_stdin(stdin) {
        Ok(writer) => writer,
        Err(_) => {
            drop((stdout, stderr));
            return match kill_and_reap(&mut child, &mut *provider) {
                Ok(_) => Err(ProcessError::Capture),
                Err(error) => Err(error),
            };
        }
    };
    let stdout_reader = match PipeReader::from_stdout(stdout) {
        Ok(reader) => reader,
        Err(_) => {
            drop((writer, stderr));
            return match kill_and_reap(&mut child, &mut *provider) {
                Ok(_) => Err(ProcessError::Capture),
                Err(error) => Err(error),
            };
        }
    };
    let stderr_reader = match PipeReader::from_stderr(stderr) {
        Ok(reader) => reader,
        Err(_) => {
            drop((writer, stdout_reader));
            return match kill_and_reap(&mut child, &mut *provider) {
                Ok(_) => Err(ProcessError::Capture),
                Err(error) => Err(error),
            };
        }
    };

    Ok(InteractiveChild {
        child,
        wait_provider: provider,
        stdin: Some(writer),
        stdout_reader: Some(stdout_reader),
        stderr_reader: Some(stderr_reader),
        latest_stdout: Vec::new(),
        latest_stderr: Vec::new(),
        stdin_is_closed: false,
        stdout_eof: false,
        stderr_eof: false,
        exit_observed: false,
        termination: None,
        finalized: false,
        capture_failed: false,
    })
}

#[derive(Clone, Copy)]
enum StreamKind {
    Stdout,
    Stderr,
}

impl StreamKind {
    const fn index(self) -> usize {
        match self {
            Self::Stdout => 0,
            Self::Stderr => 1,
        }
    }
}

/// The one reader failure classification: every reader-side
/// problem (cap overflow, I/O error, or cancellation after a
/// failure elsewhere) is [`ProcessError::Capture`] for the run.
struct ReaderOutcome {
    stream: StreamKind,
    result: Result<Vec<u8>, ProcessError>,
}

#[cfg(test)]
#[derive(Clone, Copy)]
enum ReaderFault {
    Spawn,
    Panic,
}

#[cfg(test)]
thread_local! {
    static SECOND_READER_FAULT: std::cell::Cell<Option<ReaderFault>> = const { std::cell::Cell::new(None) };
}

// One-shot interactive read-failure injection (host tests
// only): the next `pump_attempt_read` on this thread reports a
// read failure instead of touching its pipe, mirroring the
// reader-fault seam above. Production pumps never set it.
#[cfg(test)]
thread_local! {
    static INTERACTIVE_READ_FAULT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Drains one pipe into a bounded buffer and sends its outcome.
/// The buffer grows by chunk and never exceeds `cap` retained
/// bytes: a chunk that would cross the cap is discarded whole.
fn read_stream(
    mut pipe: PipeReader,
    stream: StreamKind,
    cap: usize,
    cancelled: Arc<AtomicBool>,
    tx: mpsc::Sender<ReaderOutcome>,
    #[cfg(test)] fault: Option<ReaderFault>,
) {
    let outcome = ReaderOutcome {
        stream,
        // Always notify the owner, even if a reader unwinds while the
        // other pipe is held open by a descendant.
        result: std::panic::catch_unwind(move || {
            #[cfg(test)]
            if matches!(fault, Some(ReaderFault::Panic)) {
                panic!("injected pipe reader failure");
            }
            read_stream_inner(&mut pipe, cap, &cancelled)
        })
        .unwrap_or(Err(ProcessError::Capture)),
    };
    let _ = tx.send(outcome);
}

fn read_stream_inner(
    pipe: &mut PipeReader,
    cap: usize,
    cancelled: &AtomicBool,
) -> Result<Vec<u8>, ProcessError> {
    let mut bytes: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match pipe.read_chunk_or_cancel(&mut chunk, cancelled) {
            Ok(ReadChunk::Data(count)) => {
                let over = bytes
                    .len()
                    .checked_add(count)
                    .is_none_or(|total| total > cap);
                if over {
                    return Err(ProcessError::Capture);
                }
                bytes.extend_from_slice(&chunk[..count]);
            }
            Ok(ReadChunk::Eof) => return Ok(bytes),
            // Cancellation is only signalled after a capture
            // failure on this or the sibling stream; this outcome
            // is discarded by the owner either way.
            Ok(ReadChunk::Cancelled) => return Err(ProcessError::Capture),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(ProcessError::Capture),
        }
    }
}

/// Shared capture-failure cleanup for the defensive paths where
/// the pipe ends cannot be taken or prepared after a successful
/// spawn: kill the direct child, then reap it exactly through
/// the provider. A wait failure keeps its precedence (`Wait`
/// over `Capture`); the pipe ends, if any were taken into
/// readers not yet started, drop with their owners.
fn kill_and_reap(
    child: &mut Child,
    provider: &mut dyn WaitProvider,
) -> Result<Termination, ProcessError> {
    let _ = child.kill();
    wait_with_retry(child, provider)
}

fn run_inner(
    executable: &str,
    args: &[String],
    cap: usize,
    provider: &mut dyn WaitProvider,
) -> Result<CapturedOutput, ProcessError> {
    validate_executable(executable)?;
    validate_arguments(args)?;

    let mut command = Command::new(executable);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Working directory and environment are inherited unchanged:
    // no `current_dir`/`env` overrides are ever applied.
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(_) => return Err(ProcessError::Launch),
    };

    let stdout_pipe = match (child.stdout.take(), child.stderr.take()) {
        (Some(stdout), Some(stderr)) => (stdout, stderr),
        (stdout, stderr) => {
            drop((stdout, stderr));
            return match kill_and_reap(&mut child, provider) {
                Ok(_) => Err(ProcessError::Capture),
                Err(error) => Err(error),
            };
        }
    };
    let stdout_reader = match PipeReader::from_stdout(stdout_pipe.0) {
        Ok(reader) => reader,
        Err(_) => {
            drop(stdout_pipe.1);
            return match kill_and_reap(&mut child, provider) {
                Ok(_) => Err(ProcessError::Capture),
                Err(error) => Err(error),
            };
        }
    };
    let stderr_reader = match PipeReader::from_stderr(stdout_pipe.1) {
        Ok(reader) => reader,
        Err(_) => {
            drop(stdout_reader);
            return match kill_and_reap(&mut child, provider) {
                Ok(_) => Err(ProcessError::Capture),
                Err(error) => Err(error),
            };
        }
    };

    let cancelled = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let mut readers = Vec::with_capacity(2);
    for (pipe, stream) in [
        (stdout_reader, StreamKind::Stdout),
        (stderr_reader, StreamKind::Stderr),
    ] {
        let sender = tx.clone();
        let flag = Arc::clone(&cancelled);
        #[cfg(test)]
        let fault = match stream {
            StreamKind::Stdout => None,
            StreamKind::Stderr => SECOND_READER_FAULT.take(),
        };
        let spawn = move || {
            #[cfg(test)]
            if matches!(fault, Some(ReaderFault::Spawn)) {
                return Err(io::Error::other("injected thread creation failure"));
            }
            thread::Builder::new().spawn(move || {
                read_stream(
                    pipe,
                    stream,
                    cap,
                    flag,
                    sender,
                    #[cfg(test)]
                    fault,
                )
            })
        };
        match spawn() {
            Ok(handle) => readers.push(handle),
            Err(_) => {
                cancelled.store(true, Ordering::Release);
                let _ = child.kill();
                for reader in readers {
                    let _ = reader.join();
                }
                wait_with_retry(&mut child, provider)?;
                return Err(ProcessError::Capture);
            }
        }
    }
    drop(tx);

    let mut streams: [Option<Vec<u8>>; 2] = [None, None];
    let mut capture_failed = false;
    let mut received = 0usize;
    while received < 2 {
        match rx.recv() {
            Ok(outcome) => {
                received += 1;
                match outcome.result {
                    Ok(bytes) => streams[outcome.stream.index()] = Some(bytes),
                    Err(_) => {
                        if !capture_failed {
                            capture_failed = true;
                            // Cancel first (polling readers wake
                            // within one slice even if a descendant
                            // holds the write end), then kill only
                            // the direct child; already-exited is
                            // ignored.
                            cancelled.store(true, Ordering::Release);
                            let _ = child.kill();
                        }
                    }
                }
            }
            Err(_) => {
                // Both senders are gone without two outcomes: a
                // reader thread failed before sending. Treat it as
                // a capture failure and stop receiving; the joins
                // below still collect the threads.
                if !capture_failed {
                    capture_failed = true;
                    cancelled.store(true, Ordering::Release);
                    let _ = child.kill();
                }
                break;
            }
        }
    }
    // Both readers are joined on every path past spawn before the
    // wait, so their pipe ends are closed before reaping and no
    // thread outlives the call. A panicked reader surfaces as a
    // capture failure unless one was already recorded.
    for reader in readers {
        if reader.join().is_err() {
            capture_failed = true;
        }
    }

    // Wait failure beats a recorded capture failure: the child is
    // always reaped (through the provider) before any error is
    // returned from here.
    let termination = wait_with_retry(&mut child, provider)?;
    if capture_failed {
        return Err(ProcessError::Capture);
    }
    let stdout = streams[0].take().ok_or(ProcessError::Capture)?;
    let stderr = streams[1].take().ok_or(ProcessError::Capture)?;
    Ok(CapturedOutput {
        stdout,
        stderr,
        termination,
    })
}

/// Shared child-fixture markers for the adapter tests below and
/// the interpreter dispatch tests. The child in
/// `tests::process_child_entry` writes sentinel-framed payloads
/// because the libtest harness prints its own lines to the
/// child's stdout; parents extract the framed segment.
#[cfg(test)]
pub(super) const CHILD_MAGIC: &str = "yom-mir-process-child-v1";
#[cfg(test)]
pub(super) const CHILD_BEGIN: &[u8] = b"\nYOM-MIR-PROCESS-BEGIN\n";
#[cfg(test)]
pub(super) const CHILD_END: &[u8] = b"\nYOM-MIR-PROCESS-END\n";
#[cfg(test)]
pub(super) const CHILD_STDERR: &[u8] = b"fixed-stderr\x00\xff";

#[cfg(test)]
pub(super) use tests::child_args;

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    use super::*;

    const STDOUT_SEED: u8 = 0xA5;
    const STDERR_SEED: u8 = 0x5A;
    const CHILD_TEST: &str = "interpret::process::tests::process_child_entry";

    fn pattern_byte(seed: u8, offset: usize) -> u8 {
        (offset.wrapping_mul(31) as u8) ^ seed
    }

    fn pattern_vec(seed: u8, total: usize) -> Vec<u8> {
        (0..total)
            .map(|offset| pattern_byte(seed, offset))
            .collect()
    }

    fn write_stdout(bytes: &[u8]) {
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(bytes);
        let _ = out.flush();
    }

    fn write_stderr(bytes: &[u8]) {
        let mut out = std::io::stderr().lock();
        let _ = out.write_all(bytes);
        let _ = out.flush();
    }

    fn emit_stdout(payload: &[u8]) {
        let mut framed = Vec::with_capacity(CHILD_BEGIN.len() + payload.len() + CHILD_END.len());
        framed.extend_from_slice(CHILD_BEGIN);
        framed.extend_from_slice(payload);
        framed.extend_from_slice(CHILD_END);
        write_stdout(&framed);
    }

    fn emit_stderr(payload: &[u8]) {
        let mut framed = Vec::with_capacity(CHILD_BEGIN.len() + payload.len() + CHILD_END.len());
        framed.extend_from_slice(CHILD_BEGIN);
        framed.extend_from_slice(payload);
        framed.extend_from_slice(CHILD_END);
        write_stderr(&framed);
    }

    #[cfg(unix)]
    fn arg_bytes(arg: &OsString) -> Vec<u8> {
        use std::os::unix::ffi::OsStrExt;

        arg.as_os_str().as_bytes().to_vec()
    }

    #[cfg(windows)]
    fn arg_bytes(arg: &OsString) -> Vec<u8> {
        arg.to_str()
            .expect("fixture arguments are valid text")
            .as_bytes()
            .to_vec()
    }

    #[cfg(not(any(unix, windows)))]
    fn arg_bytes(arg: &OsString) -> Vec<u8> {
        arg.to_string_lossy().into_owned().into_bytes()
    }

    /// Spawns a silent grandchild (mode `grandchild`, inheriting
    /// both pipes) used by the `overflow-hold` and `hold-pipe`
    /// child modes below.
    fn spawn_grandchild(seconds: &str) -> Child {
        Command::new(std::env::current_exe().expect("current exe"))
            .args(child_args("grandchild", &[seconds]))
            .stdin(Stdio::null())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("grandchild spawns")
    }

    /// Child entry point, re-entered through `current_exe` with
    /// this single test selected. The magic token after `--` is
    /// required, so a normal suite run (no magic) returns at once.
    /// Modes: `echo-argv` (length-prefixed echo, fixed stderr,
    /// exit 7), `binary-large <n>` (n patterned bytes on both
    /// streams), `binary-stderr <n>` (exact count on stderr only),
    /// `read-stdin`, `exit-with <code>`, `sleep`,
    /// `abort-self`, `overflow-hold`, `hold-pipe <secs>`, and
    /// `grandchild <secs>` (silent sleep holding inherited pipes).
    #[test]
    fn process_child_entry() {
        let argv: Vec<OsString> = std::env::args_os().skip(1).collect();
        let Some(separator) = argv.iter().position(|arg| arg.to_str() == Some("--")) else {
            return;
        };
        let payload = &argv[separator + 1..];
        if payload.first().and_then(|arg| arg.to_str()) != Some(CHILD_MAGIC) {
            return;
        }
        let Some(mode) = payload.get(1).and_then(|arg| arg.to_str()) else {
            return;
        };
        let rest = &payload[2..];
        match mode {
            "echo-argv" => {
                let mut framed = Vec::new();
                framed.extend_from_slice(&(rest.len() as u32).to_le_bytes());
                for arg in rest {
                    let bytes = arg_bytes(arg);
                    framed.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
                    framed.extend_from_slice(&bytes);
                }
                emit_stdout(&framed);
                emit_stderr(CHILD_STDERR);
                std::process::exit(7);
            }
            "binary-large" => {
                let total: usize = rest[0]
                    .to_str()
                    .expect("decimal size")
                    .parse()
                    .expect("decimal size");
                write_stdout(CHILD_BEGIN);
                write_stderr(CHILD_BEGIN);
                let mut offset = 0;
                while offset < total {
                    let end = (offset + 8192).min(total);
                    let stdout_chunk: Vec<u8> = (offset..end)
                        .map(|i| pattern_byte(STDOUT_SEED, i))
                        .collect();
                    let stderr_chunk: Vec<u8> = (offset..end)
                        .map(|i| pattern_byte(STDERR_SEED, i))
                        .collect();
                    write_stdout(&stdout_chunk);
                    write_stderr(&stderr_chunk);
                    offset = end;
                }
                write_stdout(CHILD_END);
                write_stderr(CHILD_END);
            }
            "binary-stderr" => {
                // One stream carries an exact byte count while the
                // other stays near-empty: the cap-boundary probe.
                // (Stdout cannot carry the exact count because the
                // harness writes its own lines there around ours.)
                let total: usize = rest[0]
                    .to_str()
                    .expect("decimal size")
                    .parse()
                    .expect("decimal size");
                emit_stdout(b"");
                write_stderr(CHILD_BEGIN);
                let mut offset = 0;
                while offset < total {
                    let end = (offset + 8192).min(total);
                    let chunk: Vec<u8> = (offset..end)
                        .map(|i| pattern_byte(STDERR_SEED, i))
                        .collect();
                    write_stderr(&chunk);
                    offset = end;
                }
                write_stderr(CHILD_END);
            }
            "read-stdin" => {
                let mut stdin = Vec::new();
                let _ = std::io::stdin().lock().read_to_end(&mut stdin);
                emit_stdout(format!("{}\n", stdin.len()).as_bytes());
            }
            "exit-with" => {
                let code: i64 = rest[0]
                    .to_str()
                    .expect("decimal code")
                    .parse()
                    .expect("decimal code");
                std::process::exit(code as i32);
            }
            "sleep" => {
                for _ in 0..500 {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            "abort-self" => {
                #[cfg(unix)]
                std::process::abort();
                #[cfg(not(unix))]
                std::process::exit(3);
            }
            "overflow-hold" => {
                // The grandchild holds inherited copies of both
                // pipes for 10 s. We then flood stdout past any
                // small harness cap and sleep; the adapter must
                // cancel the reader blocked on stderr (the
                // grandchild never writes there) without waiting
                // for the grandchild to exit.
                // Intentionally orphaned: it must keep holding
                // the inherited pipes after this child is killed,
                // so its handle is forgotten, never waited on.
                std::mem::forget(spawn_grandchild("10"));
                let total = 256 * 1024;
                let chunk: Vec<u8> = pattern_vec(STDOUT_SEED, 8192);
                let mut written = 0;
                while written < total {
                    write_stdout(&chunk);
                    written += chunk.len();
                }
                for _ in 0..300 {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            "hold-pipe" => {
                let seconds = rest[0].to_str().expect("grandchild seconds");
                emit_stdout(b"direct-child-exited");
                // Intentionally orphaned (see `overflow-hold`):
                // forgotten, never waited on by this child.
                std::mem::forget(spawn_grandchild(seconds));
                std::process::exit(0);
            }
            "duplex-echo" => {
                // Echo stdin to stdout until EOF, report EOF on
                // stderr, then exit 7 (ADR-031 fixtures).
                let mut stdin = std::io::stdin().lock();
                let mut stdout = std::io::stdout().lock();
                let mut chunk = [0u8; 64];
                loop {
                    match stdin.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(count) => {
                            if stdout.write_all(&chunk[..count]).is_err() {
                                break;
                            }
                            let _ = stdout.flush();
                        }
                    }
                }
                // Cancellation closes stdin before checking for exit.
                // Keep the kill fixture alive through that EOF so its
                // natural exit cannot race the asserted kill status.
                if rest.first().is_some_and(|arg| arg == "hold-on-eof") {
                    std::thread::sleep(Duration::from_secs(30));
                }
                let _ = std::io::stderr().lock().write_all(b"stdin-eof");
                let _ = std::io::stderr().lock().flush();
                std::process::exit(7);
            }
            "duplex-pressure" => {
                // Flood both outputs before reading any stdin:
                // the parent must drain both pipes while still
                // offering input, or this child blocks forever.
                // It then reads stdin to EOF and reports the count
                // on stderr after its patterned payload.
                let total = 256 * 1024usize;
                let mut offset = 0;
                while offset < total {
                    let end = (offset + 8192).min(total);
                    let stdout_chunk: Vec<u8> = (offset..end)
                        .map(|i| pattern_byte(STDOUT_SEED, i))
                        .collect();
                    let stderr_chunk: Vec<u8> = (offset..end)
                        .map(|i| pattern_byte(STDERR_SEED, i))
                        .collect();
                    write_stdout(&stdout_chunk);
                    write_stderr(&stderr_chunk);
                    offset = end;
                }
                let mut stdin = std::io::stdin().lock();
                let mut read_total = 0usize;
                let mut chunk = [0u8; 8192];
                loop {
                    match stdin.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(count) => read_total += count,
                    }
                }
                write_stderr(format!("read:{read_total}").as_bytes());
            }
            "grandchild" => {
                let seconds: u64 = rest
                    .first()
                    .and_then(|arg| arg.to_str())
                    .and_then(|text| text.parse().ok())
                    .unwrap_or(10);
                for _ in 0..seconds * 10 {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            _ => std::process::exit(2),
        }
    }

    fn child_executable() -> String {
        std::env::current_exe()
            .expect("current exe")
            .to_str()
            .expect("current exe path is text")
            .to_owned()
    }

    pub(in crate::interpret) fn child_args(mode: &str, payload: &[&str]) -> Vec<String> {
        // libtest treats even arguments after `--` as additional filters.
        // Without exact matching, an empty echo argument reruns this suite.
        let mut args = vec![
            CHILD_TEST.to_owned(),
            "--exact".to_owned(),
            "--nocapture".to_owned(),
            "--".to_owned(),
            CHILD_MAGIC.to_owned(),
            mode.to_owned(),
        ];
        args.extend(payload.iter().map(|item| (*item).to_owned()));
        args
    }

    fn find_subslice(haystack: &[u8], needle: &[u8]) -> usize {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
            .expect("sentinel present in child output")
    }

    fn segment(bytes: &[u8]) -> &[u8] {
        let start = find_subslice(bytes, CHILD_BEGIN) + CHILD_BEGIN.len();
        let end = start + find_subslice(&bytes[start..], CHILD_END);
        &bytes[start..end]
    }

    fn decode_echo(payload: &[u8]) -> Vec<Vec<u8>> {
        let count = u32::from_le_bytes(payload[0..4].try_into().expect("count prefix"));
        let mut cursor = 4;
        let mut decoded = Vec::new();
        for _ in 0..count {
            let len_bytes: [u8; 4] = payload[cursor..cursor + 4].try_into().expect("len prefix");
            let len = u32::from_le_bytes(len_bytes) as usize;
            cursor += 4;
            decoded.push(payload[cursor..cursor + len].to_vec());
            cursor += len;
        }
        assert_eq!(cursor, payload.len());
        decoded
    }

    /// Counts wait attempts and otherwise delegates to the real
    /// provider, so tests assert exact attempt counts.
    struct CountingProvider {
        calls: usize,
        interrupted_first: usize,
    }

    impl CountingProvider {
        fn real() -> Self {
            Self {
                calls: 0,
                interrupted_first: 0,
            }
        }

        fn interrupted(signals: usize) -> Self {
            Self {
                calls: 0,
                interrupted_first: signals,
            }
        }
    }

    impl WaitProvider for CountingProvider {
        fn wait(&mut self, child: &mut Child) -> io::Result<Termination> {
            self.calls += 1;
            if self.interrupted_first > 0 {
                self.interrupted_first -= 1;
                return Err(io::Error::from(io::ErrorKind::Interrupted));
            }
            Ok(termination_from_status(child.wait()?))
        }
    }

    /// Reaps the real child exactly once, discards its status,
    /// and reports a non-interrupted failure: the permanent-failure
    /// injection. The adapter must surface `Wait` and must not
    /// wait again.
    struct ReapThenFailProvider {
        calls: usize,
        reaps: usize,
    }

    impl WaitProvider for ReapThenFailProvider {
        fn wait(&mut self, child: &mut Child) -> io::Result<Termination> {
            self.calls += 1;
            self.reaps += 1;
            let _ = child.wait();
            Err(io::Error::from(io::ErrorKind::PermissionDenied))
        }
    }

    /// Fails the next `try_wait` polls with a non-interrupted
    /// error, then delegates to the real child: the exit-poll
    /// failure injection for interactive pump steps.
    struct TryWaitFailOnceProvider {
        failures_left: usize,
    }

    impl WaitProvider for TryWaitFailOnceProvider {
        fn wait(&mut self, child: &mut Child) -> io::Result<Termination> {
            Ok(termination_from_status(child.wait()?))
        }

        fn try_wait(&mut self, child: &mut Child) -> io::Result<Option<Termination>> {
            if self.failures_left > 0 {
                self.failures_left -= 1;
                return Err(io::Error::from(io::ErrorKind::PermissionDenied));
            }
            Ok(child.try_wait()?.map(termination_from_status))
        }
    }

    #[test]
    fn typed_error_and_termination_tags_are_exact() {
        use yom_types::OsEnum;

        assert_eq!(ProcessError::InvalidPath.tag(), 0);
        assert_eq!(ProcessError::InvalidArgument.tag(), 1);
        assert_eq!(ProcessError::Launch.tag(), 2);
        assert_eq!(ProcessError::Capture.tag(), 3);
        assert_eq!(ProcessError::Wait.tag(), 4);
        for error in ProcessError::ALL {
            assert_eq!(
                OsEnum::ProcessError.variants()[error.tag() as usize],
                error.variant_name()
            );
        }
        assert_eq!(Termination::Exited(0).tag(), 0);
        assert_eq!(Termination::Signaled(0).tag(), 1);
        for termination in Termination::ALL {
            assert_eq!(
                OsEnum::Termination.variants()[termination.tag() as usize],
                termination.variant_name()
            );
        }
        assert_eq!(Termination::Exited(7).code(), 7);
        assert_eq!(Termination::Signaled(9).code(), 9);
    }

    #[test]
    fn validation_precedence_is_path_then_batch_then_arguments_then_launch() {
        let nul_absolute = if cfg!(windows) {
            "C:\\tool\0.exe"
        } else {
            "/tool\0.exe"
        };
        for executable in ["", "relative/tool", "tool.exe", nul_absolute] {
            assert_eq!(
                run(executable, &[]).err(),
                Some(ProcessError::InvalidPath),
                "{executable:?}"
            );
        }
        let exe = child_executable();
        assert_eq!(
            run(&exe, &["a\0b".to_owned()]).err(),
            Some(ProcessError::InvalidArgument)
        );
        // A missing absolute executable with a NUL argument is
        // InvalidArgument: arguments are validated before spawn.
        let missing = missing_absolute();
        assert_eq!(
            run(&missing, &["a\0b".to_owned()]).err(),
            Some(ProcessError::InvalidArgument)
        );
        assert_eq!(run(&missing, &[]).err(), Some(ProcessError::Launch));
        #[cfg(windows)]
        {
            for batch in [r"C:\tools\RUN.BAT", r"C:\tools\run.CmD", r"C:\tools\x.bat"] {
                assert_eq!(
                    run(batch, &[]).err(),
                    Some(ProcessError::InvalidArgument),
                    "{batch:?}"
                );
            }
            // Relative batch names stay InvalidPath on Windows.
            assert_eq!(run("run.bat", &[]).err(), Some(ProcessError::InvalidPath));
        }
    }

    fn missing_absolute() -> String {
        let mut path = std::env::current_exe().expect("current exe");
        path.pop();
        path.push("yom-mir-no-such-executable");
        assert!(path.is_absolute());
        path.to_str().expect("path is text").to_owned()
    }

    #[test]
    fn echo_payload_selects_only_the_process_helper() {
        let output = Command::new(child_executable())
            .arg("--list")
            .args(child_args("echo-argv", &["", "interpret::tests"]))
            .output()
            .expect("list child tests without running them");
        assert!(output.status.success());
        let listing = String::from_utf8(output.stdout).unwrap();
        let selected: Vec<_> = listing
            .lines()
            .filter_map(|line| line.strip_suffix(": test"))
            .collect();
        assert_eq!(selected, [CHILD_TEST]);
    }

    #[test]
    fn echoes_exact_argv_with_fixed_stderr_and_exit_7() {
        let user_args = [
            "",
            "a b",
            "\"quoted\"",
            "trailing\\",
            "雪",
            "--flag",
            "--",
            "-n",
            "tab\targ",
        ];
        let mut args = child_args("echo-argv", &[]);
        args.extend(user_args.iter().map(|arg| (*arg).to_owned()));
        let output = run(&child_executable(), &args).expect("exit 7 is success");
        assert_eq!(output.termination, Termination::Exited(7));
        assert_eq!(segment(&output.stderr), CHILD_STDERR);
        let expected: Vec<Vec<u8>> = user_args
            .iter()
            .map(|arg| arg.as_bytes().to_vec())
            .collect();
        assert_eq!(decode_echo(segment(&output.stdout)), expected);
    }

    #[test]
    fn large_simultaneous_output_on_both_pipes_is_exact() {
        let total = 1usize << 20;
        let size = total.to_string();
        let output = run(&child_executable(), &child_args("binary-large", &[&size]))
            .expect("large output captures");
        assert_eq!(output.termination, Termination::Exited(0));
        assert_eq!(
            segment(&output.stdout),
            pattern_vec(STDOUT_SEED, total).as_slice()
        );
        assert_eq!(
            segment(&output.stderr),
            pattern_vec(STDERR_SEED, total).as_slice()
        );
    }

    #[test]
    fn stream_cap_is_inclusive_at_the_limit_and_capture_above_it() {
        // The exact-boundary stream is stderr (the harness adds
        // its own lines to stdout, which stays far below the cap
        // here): a payload of CAP minus framing lands stderr
        // exactly on the cap. Both streams share the one reader
        // implementation, so the boundary is proven per stream.
        const CAP: usize = 1_048_576;
        let exact_payload = CAP - CHILD_BEGIN.len() - CHILD_END.len();
        let exact_size = exact_payload.to_string();
        let mut provider = CountingProvider::real();
        let output = run_with_limit_with_provider(
            &child_executable(),
            &child_args("binary-stderr", &[&exact_size]),
            CAP as i64,
            &mut provider,
        )
        .expect("exactly at the cap captures");
        assert_eq!(provider.calls, 1);
        assert_eq!(segment(&output.stdout), b"");
        assert_eq!(
            segment(&output.stderr),
            pattern_vec(STDERR_SEED, exact_payload).as_slice()
        );

        let over_size = (exact_payload + 1).to_string();
        let mut provider = CountingProvider::real();
        let result = run_with_limit_with_provider(
            &child_executable(),
            &child_args("binary-stderr", &[&over_size]),
            CAP as i64,
            &mut provider,
        );
        assert_eq!(result.err(), Some(ProcessError::Capture));
        assert_eq!(provider.calls, 1, "overflow still reaps exactly once");
    }

    #[test]
    fn closed_stdin_is_immediate_eof() {
        let output =
            run(&child_executable(), &child_args("read-stdin", &[])).expect("stdin probe runs");
        assert_eq!(segment(&output.stdout), b"0\n");
    }

    #[test]
    fn exit_codes_are_preserved_per_platform() {
        for (code, expected) in [
            ("0", Termination::Exited(0)),
            ("255", Termination::Exited(255)),
        ] {
            let output = run(&child_executable(), &child_args("exit-with", &[code]))
                .expect("exit code probe runs");
            assert_eq!(output.termination, expected, "code {code}");
        }
        let high_bit = run(&child_executable(), &child_args("exit-with", &["-1"]))
            .expect("exit -1 probe runs");
        #[cfg(unix)]
        assert_eq!(high_bit.termination, Termination::Exited(255));
        #[cfg(windows)]
        assert_eq!(high_bit.termination, Termination::Exited(4_294_967_295));
    }

    #[cfg(unix)]
    #[test]
    fn aborted_child_reports_signal() {
        let output = run(&child_executable(), &child_args("abort-self", &[]))
            .expect("abort is a captured termination, not an error");
        assert_eq!(output.termination, Termination::Signaled(6));
    }

    #[test]
    fn second_reader_failure_cancels_the_first_and_reaps_once() {
        for fault in [ReaderFault::Spawn, ReaderFault::Panic] {
            let mut provider = CountingProvider::real();
            SECOND_READER_FAULT.set(Some(fault));
            let start = std::time::Instant::now();
            let result = run_with_wait_provider(
                &child_executable(),
                &child_args("sleep", &[]),
                &mut provider,
            );
            assert!(matches!(result, Err(ProcessError::Capture)));
            assert_eq!(provider.calls, 1);
            assert!(start.elapsed() < std::time::Duration::from_secs(10));
        }
    }

    #[test]
    fn interrupted_wait_is_retried_once_before_the_real_wait() {
        let mut provider = CountingProvider::interrupted(1);
        let output = run_with_wait_provider(
            &child_executable(),
            &child_args("exit-with", &["0"]),
            &mut provider,
        )
        .expect("one interrupted attempt retries to success");
        assert_eq!(output.termination, Termination::Exited(0));
        assert_eq!(
            provider.calls, 2,
            "scripted interruption plus the real wait"
        );
    }

    #[test]
    fn permanent_wait_failure_after_one_reap_is_wait() {
        let mut provider = ReapThenFailProvider { calls: 0, reaps: 0 };
        let result = run_with_wait_provider(
            &child_executable(),
            &child_args("exit-with", &["0"]),
            &mut provider,
        );
        assert_eq!(result.err(), Some(ProcessError::Wait));
        assert_eq!(provider.calls, 1, "non-interrupted failures never retry");
        assert_eq!(provider.reaps, 1, "exactly one reap happened");
    }

    #[test]
    fn overflow_returns_capture_when_the_wait_succeeds_after_retry() {
        let total = (256 * 1024).to_string();
        let mut provider = CountingProvider::interrupted(1);
        let result = run_with_limit_with_provider(
            &child_executable(),
            &child_args("binary-large", &[&total]),
            64 * 1024,
            &mut provider,
        );
        assert_eq!(result.err(), Some(ProcessError::Capture));
        assert_eq!(
            provider.calls, 2,
            "interrupted wait retried on the capture path too"
        );
    }

    #[test]
    fn wait_failure_after_overflow_takes_precedence_over_capture() {
        let total = (256 * 1024).to_string();
        let mut provider = ReapThenFailProvider { calls: 0, reaps: 0 };
        let result = run_with_limit_with_provider(
            &child_executable(),
            &child_args("binary-large", &[&total]),
            64 * 1024,
            &mut provider,
        );
        assert_eq!(
            result.err(),
            Some(ProcessError::Wait),
            "Wait beats the Capture already recorded"
        );
        assert_eq!(provider.calls, 1);
        assert_eq!(provider.reaps, 1, "exactly one reap happened");
    }

    #[test]
    fn run_with_limit_negative_is_checked_after_executable_and_zero_is_a_budget() {
        // Executable validation keeps precedence over the
        // negative-budget check.
        assert_eq!(
            run_with_limit("relative/tool", &[], -1).err(),
            Some(ProcessError::InvalidPath)
        );
        assert_eq!(
            run_with_limit("", &[], -1).err(),
            Some(ProcessError::InvalidPath)
        );
        let exe = child_executable();
        assert_eq!(
            run_with_limit(&exe, &[], -1).err(),
            Some(ProcessError::InvalidArgument)
        );
        // Zero is allowed as a budget: the exit-with child is
        // spawned and reaped, and its harness lines alone exceed
        // a zero budget, so the outcome is Capture — never
        // InvalidArgument.
        assert_eq!(
            run_with_limit(&exe, &child_args("exit-with", &["0"]), 0).err(),
            Some(ProcessError::Capture)
        );
    }

    #[test]
    fn run_with_limit_retains_exactly_the_caller_budget_with_no_ceiling() {
        // A payload above the former 8 MiB stream cap captures
        // intact when the caller's budget covers the framed
        // total (stderr carries the exact count; stdout's harness
        // lines stay far below the budget).
        let payload = 8_388_608usize + 1024;
        let framed = payload + CHILD_BEGIN.len() + CHILD_END.len();
        let size = payload.to_string();
        let output = run_with_limit(
            &child_executable(),
            &child_args("binary-stderr", &[&size]),
            (framed + 4096) as i64,
        )
        .expect("caller budget above the old cap retains everything");
        assert_eq!(
            segment(&output.stderr),
            pattern_vec(STDERR_SEED, payload).as_slice()
        );
        // The same payload under a smaller caller budget is a
        // capture failure, not a silent truncation.
        assert_eq!(
            run_with_limit(
                &child_executable(),
                &child_args("binary-stderr", &[&size]),
                4096,
            )
            .err(),
            Some(ProcessError::Capture)
        );
    }

    #[test]
    fn run_streamed_retains_nothing_and_reports_the_normal_status() {
        // The echo child's bytes stream to this test process's
        // own stdout/stderr (inherited); the result must carry
        // empty buffers, the child's exit 7 status, and a wait
        // that still retries one scripted interruption.
        assert_eq!(
            run_streamed("relative/tool", &[]).err(),
            Some(ProcessError::InvalidPath)
        );
        let mut provider = CountingProvider::interrupted(1);
        let mut args = child_args("echo-argv", &[]);
        args.push("streamed".to_owned());
        let output = run_streamed_with_provider(&child_executable(), &args, &mut provider)
            .expect("streamed run succeeds");
        assert_eq!(output.termination, Termination::Exited(7));
        assert!(output.stdout.is_empty());
        assert!(output.stderr.is_empty());
        assert_eq!(provider.calls, 2, "interrupted streamed wait retried");
    }

    /// Runs a limited run on a side thread so a cancellation
    /// regression reports as a timeout panic instead of hanging
    /// the whole suite.
    fn run_inner_with_timeout(
        mode: &str,
        payload: &[&str],
        cap: i64,
        timeout: Duration,
    ) -> (Result<CapturedOutput, ProcessError>, usize, Duration) {
        let (tx, rx) = mpsc::channel();
        let executable = child_executable();
        let args = child_args(mode, payload);
        let started = Instant::now();
        thread::spawn(move || {
            let mut provider = CountingProvider::real();
            let result = run_with_limit_with_provider(&executable, &args, cap, &mut provider);
            let _ = tx.send((result, provider.calls));
        });
        let (result, calls) = rx
            .recv_timeout(timeout)
            .expect("adapter must return before the descendant-held pipe closes");
        (result, calls, started.elapsed())
    }

    #[test]
    fn overflow_cancels_a_reader_blocked_behind_a_descendant() {
        // The direct child floods stdout and sleeps; its
        // grandchild silently holds both inherited pipes for
        // 10 s. Overflow on stdout must cancel the stderr reader
        // (blocked in poll, no data ever) and return Capture in
        // well under the grandchild's lifetime -- only the
        // poll-slice cancellation in `yom-pipe` can do that; a
        // blocking-read reader would hang until the grandchild
        // exits. The 5 s bound separates the two by construction.
        let (result, calls, elapsed) =
            run_inner_with_timeout("overflow-hold", &[], 64 * 1024, Duration::from_secs(5));
        assert_eq!(result.err(), Some(ProcessError::Capture));
        assert_eq!(calls, 1, "the killed child is reaped exactly once");
        assert!(
            elapsed < Duration::from_secs(5),
            "returned by cancellation, not by the descendant"
        );
    }

    #[test]
    fn descendant_holding_pipes_delays_normal_eof_until_it_exits() {
        // No overflow: the accepted consequence is that return
        // waits until the grandchild (2 s) closes its inherited
        // pipes. The direct child's framed payload still arrives
        // intact and exactly once.
        let (result, calls, elapsed) =
            run_inner_with_timeout("hold-pipe", &["2"], i64::MAX, Duration::from_secs(15));
        let output = result.expect("normal completion after descendant exits");
        assert_eq!(output.termination, Termination::Exited(0));
        assert_eq!(segment(&output.stdout), b"direct-child-exited");
        assert_eq!(calls, 1);
        assert!(
            elapsed >= Duration::from_millis(1500),
            "EOF waits for the descendant: {elapsed:?}"
        );
    }

    fn spawn_interactive(mode: &str, payload: &[&str]) -> InteractiveChild {
        spawn(&child_executable(), &child_args(mode, payload)).expect("interactive child spawns")
    }

    fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
        !needle.is_empty()
            && haystack
                .windows(needle.len())
                .any(|window| window == needle)
    }

    /// Pumps until `done` (bounded), appending each replaced
    /// chunk copy to the totals and advancing `offset` by the
    /// accepted counts. Returns the totals.
    fn pump_until_done(
        child: &mut InteractiveChild,
        input: &[u8],
        offset: &mut i64,
        stdout_total: &mut Vec<u8>,
        stderr_total: &mut Vec<u8>,
    ) {
        for _ in 0..10_000 {
            if child.done() {
                return;
            }
            let accepted = child.pump(input, *offset, 1_000).expect("pump step");
            *offset += accepted;
            stdout_total.extend_from_slice(child.stdout_chunk());
            stderr_total.extend_from_slice(child.stderr_chunk());
        }
        panic!("interactive child never reached done");
    }

    #[test]
    fn interactive_spawn_validation_matches_run() {
        assert_eq!(
            spawn("relative/tool", &[]).err(),
            Some(ProcessError::InvalidPath)
        );
        let missing = missing_absolute();
        assert_eq!(
            spawn(&missing, &["a\0b".to_owned()]).err(),
            Some(ProcessError::InvalidArgument),
            "arguments are validated before spawn"
        );
        assert_eq!(spawn(&missing, &[]).err(), Some(ProcessError::Launch));
        #[cfg(windows)]
        assert_eq!(
            spawn(r"C:\tools\run.bat", &[]).err(),
            Some(ProcessError::InvalidArgument)
        );
    }

    #[test]
    fn interactive_duplex_echo_close_and_finish() {
        let mut child = spawn_interactive("duplex-echo", &[]);
        let input: &[u8] = b"ping\x00live\xff";
        let mut offset: i64 = 0;
        let mut stdout_total = Vec::new();
        let mut stderr_total = Vec::new();

        // Deliver all input through repeated pumps, collecting
        // the replaced chunk after every step.
        while offset < input.len() as i64 {
            let accepted = child.pump(input, offset, 1_000).expect("pump delivers");
            assert!(accepted > 0, "input delivery must progress");
            offset += accepted;
            stdout_total.extend_from_slice(child.stdout_chunk());
            stderr_total.extend_from_slice(child.stderr_chunk());
        }
        assert!(!child.stdin_closed());
        assert!(!child.exited(), "echo child waits for stdin EOF");
        assert!(!child.done());

        // Close is idempotent before finalization.
        child.close_stdin().expect("first close");
        child.close_stdin().expect("second close");
        assert!(child.stdin_closed());

        // Pumping at the input length on closed stdin writes zero
        // and keeps draining until done.
        pump_until_done(
            &mut child,
            input,
            &mut offset,
            &mut stdout_total,
            &mut stderr_total,
        );
        assert!(contains_subslice(&stdout_total, input), "{stdout_total:?}");
        assert_eq!(stderr_total, b"stdin-eof");
        assert!(child.exited() && child.done() && child.stdin_closed());

        // A pump on the drained child returns zero immediately,
        // replacing both chunks with the empty drained step.
        assert_eq!(child.pump(input, offset, 1_000).expect("drained pump"), 0);
        assert!(child.stdout_chunk().is_empty() && child.stderr_chunk().is_empty());

        let termination = child.finish().expect("finish after done");
        assert_eq!(termination, Termination::Exited(7));
        // All flags are true after finish; chunks stay as they were.
        assert!(child.exited() && child.done() && child.stdin_closed());
        assert!(child.stdout_chunk().is_empty());

        // Every later mutation is InvalidArgument.
        assert_eq!(child.finish().err(), Some(ProcessError::InvalidArgument));
        assert_eq!(child.cancel().err(), Some(ProcessError::InvalidArgument));
        assert_eq!(
            child.close_stdin().err(),
            Some(ProcessError::InvalidArgument)
        );
        assert_eq!(
            child.pump(input, 0, 0).err(),
            Some(ProcessError::InvalidArgument)
        );
    }

    #[test]
    fn interactive_pump_rejects_bad_offset_and_timeout_without_replacing_chunks() {
        let mut child = spawn_interactive("duplex-echo", &[]);
        let input: &[u8] = b"abc";
        let mut offset: i64 = 0;
        let mut stdout_total = Vec::new();
        let mut stderr_total = Vec::new();
        while !contains_subslice(&stdout_total, input) {
            let accepted = child
                .pump(input, offset, 1_000)
                .expect("pump delivers/echoes");
            offset += accepted;
            stdout_total.extend_from_slice(child.stdout_chunk());
            stderr_total.extend_from_slice(child.stderr_chunk());
        }
        let kept_stdout = child.stdout_chunk().to_vec();
        let kept_stderr = child.stderr_chunk().to_vec();
        for (bad_offset, bad_timeout) in [(-1, 0), (input.len() as i64 + 1, 0), (0, -2)] {
            assert_eq!(
                child.pump(input, bad_offset, bad_timeout).err(),
                Some(ProcessError::InvalidArgument),
                "offset {bad_offset}, timeout {bad_timeout}"
            );
            assert_eq!(
                child.stdout_chunk(),
                kept_stdout.as_slice(),
                "no replacement"
            );
            assert_eq!(
                child.stderr_chunk(),
                kept_stderr.as_slice(),
                "no replacement"
            );
        }
        // Boundary offsets 0 and length are accepted.
        assert!(child.pump(input, input.len() as i64, 0).is_ok());
        child.close_stdin().expect("close");
        let _ = child.cancel();
    }

    #[test]
    fn interactive_pump_timeouts_poll_and_wait() {
        let mut child = spawn_interactive("duplex-echo", &[]);
        // A quiet poll can precede libtest startup. Wait for the echo
        // after its preamble, then leave stdin open and idle.
        let started = Instant::now();
        let mut offset = 0;
        while !child.stdout_chunk().ends_with(b"\0") {
            assert!(started.elapsed() < Duration::from_secs(10));
            offset += child.pump(b"\0", offset, 100).expect("echo marker");
        }
        assert_eq!(offset, 1);
        // Timeout 0 is a single poll: no progress on a silent,
        // still-running child, and it returns promptly.
        let started = Instant::now();
        assert_eq!(child.pump(b"", 0, 0).expect("zero poll"), 0);
        assert!(started.elapsed() < Duration::from_secs(2));
        assert!(child.stdout_chunk().is_empty() && child.stderr_chunk().is_empty());
        // A bounded timeout waits approximately its duration.
        let started = Instant::now();
        assert_eq!(child.pump(b"", 0, 30).expect("bounded wait"), 0);
        let elapsed = started.elapsed();
        assert!(elapsed >= Duration::from_millis(25), "waited: {elapsed:?}");
        assert!(elapsed < Duration::from_secs(5), "bounded: {elapsed:?}");
        assert!(!child.exited() && !child.done());
        let _ = child.cancel();
    }

    #[test]
    fn interactive_premature_finish_is_invalid_and_child_stays_usable() {
        let mut child = spawn_interactive("duplex-echo", &["hold-on-eof"]);
        // A premature finish changes nothing: cached flags and
        // (still empty) chunks are exactly as before.
        assert!(!child.exited() && !child.done() && !child.stdin_closed());
        assert!(child.stdout_chunk().is_empty() && child.stderr_chunk().is_empty());
        assert_eq!(child.finish().err(), Some(ProcessError::InvalidArgument));
        assert!(!child.exited() && !child.done() && !child.stdin_closed());
        assert!(child.stdout_chunk().is_empty() && child.stderr_chunk().is_empty());
        // Still usable: input flows and echo returns, leaving a
        // nonempty latest chunk.
        let input: &[u8] = b"still-live";
        let mut offset: i64 = 0;
        let mut stdout_total = Vec::new();
        let mut stderr_total = Vec::new();
        while !contains_subslice(&stdout_total, input) {
            let accepted = child.pump(input, offset, 1_000).expect("pump echoes");
            offset += accepted;
            stdout_total.extend_from_slice(child.stdout_chunk());
            stderr_total.extend_from_slice(child.stderr_chunk());
        }
        let kept_stdout = child.stdout_chunk().to_vec();
        let kept_stderr = child.stderr_chunk().to_vec();
        assert!(!kept_stdout.is_empty(), "echo chunk is retained");
        // A second premature finish (live child, EOF pending)
        // also leaves flags and chunks untouched.
        assert_eq!(child.finish().err(), Some(ProcessError::InvalidArgument));
        assert!(!child.exited() && !child.done() && !child.stdin_closed());
        assert_eq!(child.stdout_chunk(), kept_stdout.as_slice());
        assert_eq!(child.stderr_chunk(), kept_stderr.as_slice());
        let termination = child.cancel().expect("cancel live echo child");
        #[cfg(unix)]
        assert_eq!(termination, Termination::Signaled(9));
        #[cfg(windows)]
        assert_eq!(termination, Termination::Exited(1));
        assert!(child.exited() && child.done() && child.stdin_closed());
    }

    #[test]
    fn interactive_cancel_kills_sleeping_child_and_preserves_chunks() {
        let mut child = spawn_interactive("duplex-echo", &["hold-on-eof"]);
        let input: &[u8] = b"preserve-me";
        let mut offset: i64 = 0;
        let mut stdout_total = Vec::new();
        let mut stderr_total = Vec::new();
        while !contains_subslice(&stdout_total, input) {
            let accepted = child.pump(input, offset, 1_000).expect("pump echoes");
            offset += accepted;
            stdout_total.extend_from_slice(child.stdout_chunk());
            stderr_total.extend_from_slice(child.stderr_chunk());
        }
        let kept = child.stdout_chunk().to_vec();
        let started = Instant::now();
        let termination = child.cancel().expect("cancel terminates");
        assert!(started.elapsed() < Duration::from_secs(5));
        #[cfg(unix)]
        assert_eq!(termination, Termination::Signaled(9));
        #[cfg(windows)]
        assert_eq!(termination, Termination::Exited(1));
        assert!(child.exited() && child.done() && child.stdin_closed());
        assert_eq!(
            child.stdout_chunk(),
            kept.as_slice(),
            "chunks survive cancel"
        );
        assert_eq!(child.cancel().err(), Some(ProcessError::InvalidArgument));
        assert_eq!(child.finish().err(), Some(ProcessError::InvalidArgument));
    }

    #[test]
    fn interactive_finish_requires_eof_behind_a_descendant_then_succeeds() {
        // Direct child exits at once; a grandchild holds both
        // pipes for 2 s, so exit is observed long before EOF.
        let mut child = spawn_interactive("hold-pipe", &["2"]);
        let mut stdout_total = Vec::new();
        let mut stderr_total = Vec::new();
        let mut offset: i64 = 0;
        for _ in 0..10_000 {
            if child.exited() && !child.done() {
                break;
            }
            let accepted = child.pump(b"", offset, 1_000).expect("pump observes");
            offset += accepted;
            stdout_total.extend_from_slice(child.stdout_chunk());
            stderr_total.extend_from_slice(child.stderr_chunk());
        }
        assert!(child.exited(), "direct exit observed");
        assert!(!child.done(), "descendant still holds the pipes");
        assert_eq!(
            child.finish().err(),
            Some(ProcessError::InvalidArgument),
            "premature finish while EOF is pending"
        );
        pump_until_done(
            &mut child,
            b"",
            &mut offset,
            &mut stdout_total,
            &mut stderr_total,
        );
        assert!(contains_subslice(&stdout_total, b"direct-child-exited"));
        assert_eq!(
            child.finish().expect("finish after EOF"),
            Termination::Exited(0)
        );
    }

    #[test]
    fn interactive_cancel_after_exit_behind_descendant_is_prompt() {
        let mut child = spawn_interactive("hold-pipe", &["10"]);
        for _ in 0..10_000 {
            if child.exited() {
                break;
            }
            let _ = child.pump(b"", 0, 1_000).expect("pump observes exit");
        }
        assert!(child.exited());
        assert!(!child.done());
        let started = Instant::now();
        let termination = child.cancel().expect("cancel returns cached termination");
        assert_eq!(termination, Termination::Exited(0));
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "cancel must not wait for the descendant holding the pipes"
        );
        assert!(child.done() && child.stdin_closed());
    }

    #[test]
    fn interactive_broken_stdin_stops_writing_and_output_still_finishes() {
        // The child exits immediately without reading: once its
        // stdin read end is gone, pumps report stdin_closed and
        // keep draining to a normal finish.
        let mut child = spawn_interactive("exit-with", &["0"]);
        let input = vec![0x5Au8; 1024 * 1024];
        let mut offset: i64 = 0;
        let mut stdout_total = Vec::new();
        let mut stderr_total = Vec::new();
        for _ in 0..10_000 {
            if child.done() {
                break;
            }
            match child.pump(&input, offset, 1_000) {
                Ok(accepted) => {
                    offset += accepted;
                    stdout_total.extend_from_slice(child.stdout_chunk());
                    stderr_total.extend_from_slice(child.stderr_chunk());
                }
                Err(error) => panic!("pump must not fail on broken stdin: {error:?}"),
            }
            if child.stdin_closed() && child.done() {
                break;
            }
        }
        assert!(child.done(), "output drains to EOF behind broken stdin");
        assert_eq!(child.finish().expect("finish"), Termination::Exited(0));
        assert!(child.stdin_closed());
    }

    #[test]
    fn interactive_duplex_pressure_neither_pipe_deadlocks() {
        // Child floods both streams (256 KiB each) before reading
        // stdin; the parent must drain both while offering a
        // large binary input in bounded steps.
        let mut child = spawn_interactive("duplex-pressure", &[]);
        let input: Vec<u8> = (0..64 * 1024u32).map(|i| (i % 251) as u8).collect();
        let mut offset: i64 = 0;
        let mut stdout_total = Vec::new();
        let mut stderr_total = Vec::new();
        let started = Instant::now();
        loop {
            if child.done() {
                break;
            }
            let accepted = child.pump(&input, offset, 1_000).expect("pressure pump");
            offset += accepted;
            stdout_total.extend_from_slice(child.stdout_chunk());
            stderr_total.extend_from_slice(child.stderr_chunk());
            if offset == input.len() as i64 && !child.stdin_closed() {
                child.close_stdin().expect("close after full delivery");
            }
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "duplex pressure must not deadlock"
            );
        }
        assert_eq!(offset, input.len() as i64);
        let expected_stdout = pattern_vec(STDOUT_SEED, 256 * 1024);
        let expected_stderr = pattern_vec(STDERR_SEED, 256 * 1024);
        assert!(
            contains_subslice(&stdout_total, &expected_stdout),
            "stdout pattern arrives intact"
        );
        assert!(
            stderr_total.starts_with(&expected_stderr),
            "stderr pattern arrives intact"
        );
        assert!(
            stderr_total.ends_with(b"read:65536"),
            "child read all input"
        );
        assert_eq!(
            child.finish().expect("pressure finish"),
            Termination::Exited(0)
        );
    }

    #[test]
    fn interactive_drop_kills_and_reaps_without_cancel() {
        let mut child = spawn_interactive("sleep", &[]);
        let _ = child.pump(b"abc", 0, 1_000).expect("pump before drop");
        let started = Instant::now();
        drop(child);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "drop is bounded best-effort cleanup"
        );
    }

    #[test]
    fn interactive_cancel_wait_failure_retains_cleanup_until_retry() {
        // Scripted provider: the cancel kill is reaped by the
        // provider's single wait, which then reports failure.
        // The owner stays unfinalized (Wait), and a retry cancel
        // observes the cached-by-std status and finalizes.
        let provider = Box::new(ReapThenFailProvider { calls: 0, reaps: 0 });
        let mut child =
            spawn_with_provider(&child_executable(), &child_args("sleep", &[]), provider)
                .expect("interactive child spawns");
        assert_eq!(child.cancel().err(), Some(ProcessError::Wait));
        assert!(child.stdin_closed(), "cancel closed the pipes first");
        assert!(!child.exit_observed, "no termination was observed yet");
        let termination = child.cancel().expect("retry cancel finalizes");
        #[cfg(unix)]
        assert_eq!(termination, Termination::Signaled(9));
        #[cfg(windows)]
        assert_eq!(termination, Termination::Exited(1));
        assert!(child.exited() && child.done());
        assert_eq!(child.cancel().err(), Some(ProcessError::InvalidArgument));
    }

    #[test]
    fn interactive_injected_read_failure_delivers_nothing_and_sticks() {
        // One injected stdout read failure: the pump step must
        // report Capture without attempting the stdin write, so
        // the nonempty input is never delivered. The failure is
        // sticky: both finalization attempts report Capture (the
        // termination is never handed out) while cleanup remains
        // the caller's, and drop reaps without recording again.
        let mut child = spawn_interactive("duplex-echo", &[]);
        let input: &[u8] = b"never-delivered\x00\xff";
        INTERACTIVE_READ_FAULT.with(|fault| fault.set(true));
        assert_eq!(
            child.pump(input, 0, 1_000).err(),
            Some(ProcessError::Capture),
            "injected read failure is Capture"
        );
        assert!(child.capture_failed, "capture failure is recorded");
        assert!(!child.stdin_closed(), "stdin was never touched");

        // Drain to done behind the fault (now consumed): the echo
        // child sees stdin EOF with zero bytes delivered.
        child.close_stdin().expect("close after capture");
        let mut offset: i64 = 0;
        let mut stdout_total = Vec::new();
        let mut stderr_total = Vec::new();
        pump_until_done(
            &mut child,
            b"",
            &mut offset,
            &mut stdout_total,
            &mut stderr_total,
        );
        assert!(
            !contains_subslice(&stdout_total, input),
            "no input was delivered on the failed step: {stdout_total:?}"
        );
        assert_eq!(stderr_total, b"stdin-eof");
        assert!(child.exited() && child.done());

        // Sticky capture on finalization: finish and cancel both
        // reap/observe but report Capture instead of terminating.
        assert_eq!(child.finish().err(), Some(ProcessError::Capture));
        assert_eq!(child.cancel().err(), Some(ProcessError::Capture));
        assert!(child.capture_failed);
        let started = Instant::now();
        drop(child);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "drop after sticky capture is prompt, balanced cleanup"
        );
    }

    #[test]
    fn interactive_try_wait_failure_delivers_nothing_and_recovers() {
        // One injected exit-poll failure: the pump step reports
        // Wait (before any write attempt), so the nonempty input
        // is not delivered and no capture is recorded. Later
        // pumps observe normally and the child finishes cleanly.
        let provider = Box::new(TryWaitFailOnceProvider { failures_left: 1 });
        let mut child = spawn_with_provider(
            &child_executable(),
            &child_args("duplex-echo", &[]),
            provider,
        )
        .expect("interactive child spawns");
        let input: &[u8] = b"also-never-delivered\x00\xff";
        assert_eq!(
            child.pump(input, 0, 1_000).err(),
            Some(ProcessError::Wait),
            "injected exit-poll failure is Wait"
        );
        assert!(!child.capture_failed, "Wait is not a capture failure");
        assert!(!child.stdin_closed(), "stdin was never touched");

        child.close_stdin().expect("close after wait failure");
        let mut offset: i64 = 0;
        let mut stdout_total = Vec::new();
        let mut stderr_total = Vec::new();
        pump_until_done(
            &mut child,
            b"",
            &mut offset,
            &mut stdout_total,
            &mut stderr_total,
        );
        assert!(
            !contains_subslice(&stdout_total, input),
            "no input was delivered on the failed step: {stdout_total:?}"
        );
        assert_eq!(stderr_total, b"stdin-eof");
        assert_eq!(
            child.finish().expect("finish after wait recovery"),
            Termination::Exited(7)
        );
        assert!(child.exited() && child.done() && child.stdin_closed());
        drop(child);
    }

    #[test]
    fn interactive_queries_are_cached_and_premature_finish_is_pure() {
        // The child exits immediately, but nothing has observed
        // that yet: the public queries report only cached state
        // (they never poll), and a premature finish observes
        // nothing either. A later pump is what records the exit
        // and both EOFs.
        let mut child = spawn_interactive("exit-with", &["7"]);
        std::thread::sleep(Duration::from_millis(250));
        assert!(!child.exited(), "exit not yet observed by any pump");
        assert!(!child.done(), "EOFs not yet observed by any pump");
        assert!(!child.stdin_closed());
        assert!(child.stdout_chunk().is_empty() && child.stderr_chunk().is_empty());
        assert_eq!(child.finish().err(), Some(ProcessError::InvalidArgument));
        assert!(!child.exited() && !child.done() && !child.stdin_closed());
        assert!(child.stdout_chunk().is_empty() && child.stderr_chunk().is_empty());

        let mut offset: i64 = 0;
        let mut stdout_total = Vec::new();
        let mut stderr_total = Vec::new();
        pump_until_done(
            &mut child,
            b"",
            &mut offset,
            &mut stdout_total,
            &mut stderr_total,
        );
        assert!(child.exited() && child.done());
        assert_eq!(
            child.finish().expect("finish after observing"),
            Termination::Exited(7)
        );
    }
}
