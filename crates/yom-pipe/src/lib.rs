//! Cancellable reading from `std::process` child pipes:
//! process-host Option B from `planning/phase-05/process-host.md`.
//!
//! A reader thread blocked in a plain `read` only wakes when every
//! write end of the pipe closes, so a descendant that inherited the
//! child's stdout/stderr can hang join-forever after the direct
//! child is killed. This crate provides the one polling primitive
//! the process adapter needs instead: [`PipeReader::read_chunk_or_cancel`]
//! waits in bounded slices (at most [`POLL_INTERVAL`], 50 ms),
//! re-checks a shared cancellation flag between slices, and only
//! then reads. Cancellation therefore wakes a reader promptly even
//! while a descendant still holds the write end, on both hosts:
//!
//! * Unix: the read end's fd is set `O_NONBLOCK` once at
//!   construction and readiness is awaited with `poll(2)`. Setting
//!   the flag affects the shared open file description of the read
//!   end only (the write end is a different description), and the
//!   read end is closed on every exit path anyway. Reads that still
//!   report `WouldBlock` (a spurious wakeup) are retried inside the
//!   same call.
//! * Windows: readiness is awaited with `PeekNamedPipe`, which
//!   reports how many bytes are available without consuming them.
//!   A blocking `ReadFile` (inside `std`) is then issued only when
//!   at least one byte is available (or the writer side is gone),
//!   so it returns promptly. No handle is closed from another
//!   thread and no overlapped I/O is used.
//!
//! Closing a duplicated descriptor/handle from another thread is
//! deliberately not used to cancel: it does not reliably wake a
//! blocked read and is a descriptor-reuse hazard. The only FFI in
//! this crate is `fcntl`/`poll` (Unix) and `PeekNamedPipe`
//! (Windows), each behind a small `#[allow(unsafe_code)]` helper
//! documenting the ownership invariant for its call. Everything
//! else is safe `std`.
//!
//! Ownership invariant for every FFI call: the fd/handle passed to
//! the kernel is borrowed (never owned, duplicated or closed) from
//! a live `ChildStdout`/`ChildStderr` owned by the [`PipeReader`]
//! for the whole call, the caller's buffer pointers are valid for
//! the documented extent, and no other thread touches that pipe
//! end concurrently (each pipe end has exactly one reader thread).

use std::io::{self, Read};
#[cfg(unix)]
use std::os::fd::{AsFd, AsRawFd};
#[cfg(windows)]
use std::os::windows::io::{AsHandle, AsRawHandle};
use std::process::{ChildStderr, ChildStdout};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// The longest one readiness wait inside a single
/// [`PipeReader::read_chunk_or_cancel`] call. The cancellation flag
/// is re-checked after every wait slice, so cancellation latency is
/// bounded by this interval (process-host Option B proposes
/// at most 50 ms).
pub const POLL_INTERVAL: Duration = Duration::from_millis(50);

/// The outcome of one [`PipeReader::read_chunk_or_cancel`] call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadChunk {
    /// `n` bytes were read into the caller's buffer (`n >= 1`).
    Data(usize),
    /// End of stream: the pipe returned zero bytes (every write end
    /// is closed and the buffered bytes have been drained).
    Eof,
    /// The shared cancellation flag was set before or during the
    /// wait; no bytes were consumed by this call. Any bytes already
    /// delivered by earlier calls belong to the caller, which
    /// discards them on its cancellation path.
    Cancelled,
}

/// One end of a spawned child's output pipe, prepared for
/// cancellable polling reads. Construct from the `ChildStdout` /
/// `ChildStderr` taken out of a `std::process::Child` whose streams
/// were piped; the reader then owns that pipe end until dropped.
pub struct PipeReader {
    inner: Inner,
}

enum Inner {
    Stdout(ChildStdout),
    Stderr(ChildStderr),
}

impl PipeReader {
    /// Wraps a piped child stdout. On Unix the underlying fd is set
    /// nonblocking (see the crate docs); a failure to do so is
    /// reported as an I/O error and the pipe end is dropped.
    pub fn from_stdout(stdout: ChildStdout) -> io::Result<Self> {
        let reader = Self {
            inner: Inner::Stdout(stdout),
        };
        reader.make_nonblocking()?;
        Ok(reader)
    }

    /// Wraps a piped child stderr; see [`PipeReader::from_stdout`].
    pub fn from_stderr(stderr: ChildStderr) -> io::Result<Self> {
        let reader = Self {
            inner: Inner::Stderr(stderr),
        };
        reader.make_nonblocking()?;
        Ok(reader)
    }

    /// Reads one chunk, waiting in slices of at most
    /// [`POLL_INTERVAL`] and re-checking `cancelled` between them.
    ///
    /// Returns [`ReadChunk::Data`] with the byte count, [`ReadChunk::Eof`]
    /// at end of stream, or [`ReadChunk::Cancelled`] when the flag is
    /// set (checked before waiting and again after each wakeup, so a
    /// set flag wins over already-available data). Interrupted waits
    /// and reads retry internally; other I/O failures are returned.
    /// `buffer` must be non-empty.
    pub fn read_chunk_or_cancel(
        &mut self,
        buffer: &mut [u8],
        cancelled: &AtomicBool,
    ) -> io::Result<ReadChunk> {
        if buffer.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "pipe read buffer must be non-empty",
            ));
        }
        loop {
            if cancelled.load(Ordering::Acquire) {
                return Ok(ReadChunk::Cancelled);
            }
            if !self.wait_ready(POLL_INTERVAL)? {
                continue;
            }
            if cancelled.load(Ordering::Acquire) {
                return Ok(ReadChunk::Cancelled);
            }
            match self.inner_read(buffer) {
                Ok(0) => return Ok(ReadChunk::Eof),
                Ok(count) => return Ok(ReadChunk::Data(count)),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => continue,
                // Windows: a drained pipe whose writers are all gone
                // reports ERROR_BROKEN_PIPE from the read instead of
                // a zero count; that is end of stream, not a failure.
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                    return Ok(ReadChunk::Eof);
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn inner_read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match &mut self.inner {
            Inner::Stdout(stdout) => stdout.read(buffer),
            Inner::Stderr(stderr) => stderr.read(buffer),
        }
    }

    fn make_nonblocking(&self) -> io::Result<()> {
        make_nonblocking(&self.inner)
    }

    fn wait_ready(&self, timeout: Duration) -> io::Result<bool> {
        wait_ready(&self.inner, timeout)
    }
}

#[cfg(unix)]
fn raw_fd(inner: &Inner) -> std::os::fd::RawFd {
    match inner {
        Inner::Stdout(stdout) => stdout.as_fd().as_raw_fd(),
        Inner::Stderr(stderr) => stderr.as_fd().as_raw_fd(),
    }
}

#[cfg(windows)]
fn raw_handle(inner: &Inner) -> windows_sys::Win32::Foundation::HANDLE {
    match inner {
        Inner::Stdout(stdout) => stdout.as_handle().as_raw_handle(),
        Inner::Stderr(stderr) => stderr.as_handle().as_raw_handle(),
    }
}

/// Sets the read end nonblocking on Unix (the only platform where
/// the subsequent `std` read can report `WouldBlock`); other
/// platforms read through turnstile-style peek-then-read polling
/// and need no flag change.
#[cfg(unix)]
fn make_nonblocking(inner: &Inner) -> io::Result<()> {
    set_nonblocking(raw_fd(inner))
}

#[cfg(not(unix))]
fn make_nonblocking(_inner: &Inner) -> io::Result<()> {
    Ok(())
}

/// Waits up to `timeout` for the pipe to be readable or at EOF.
/// Returns `Ok(true)` when a read should be attempted now (data
/// available, or every writer gone), `Ok(false)` on timeout (the
/// caller re-checks its cancellation flag and retries).
#[cfg(unix)]
fn wait_ready(inner: &Inner, timeout: Duration) -> io::Result<bool> {
    poll_readable(raw_fd(inner), timeout)
}

#[cfg(windows)]
fn wait_ready(inner: &Inner, timeout: Duration) -> io::Result<bool> {
    match peek_readable(raw_handle(inner))? {
        true => Ok(true),
        false => {
            std::thread::sleep(timeout);
            Ok(false)
        }
    }
}

#[cfg(not(any(unix, windows)))]
fn wait_ready(_inner: &Inner, timeout: Duration) -> io::Result<bool> {
    std::thread::sleep(timeout);
    Ok(true)
}

/// The one Unix flag change: `O_NONBLOCK` on the read end's fd.
///
/// # Ownership invariant
///
/// `fd` is borrowed from the live `ChildStdout`/`ChildStderr` owned
/// by the calling `PipeReader` for the duration of the call; it is
/// neither closed nor duplicated here. `F_GETFL`/`F_SETFL` only
/// query or set file-status flags on that description. Setting
/// `O_NONBLOCK` changes the shared description of the read end
/// only, which is exactly the end this reader owns and closes on
/// drop; the child's write end is a separate description.
#[cfg(unix)]
#[allow(unsafe_code)]
fn set_nonblocking(fd: std::os::fd::RawFd) -> io::Result<()> {
    // SAFETY: see the ownership invariant above. Both calls pass
    // only scalar flag arguments; no pointer is dereferenced.
    unsafe {
        let flags = libc::fcntl(fd, libc::F_GETFL);
        if flags == -1 {
            return Err(io::Error::last_os_error());
        }
        if libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) == -1 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// The one Unix readiness wait: `poll` on the single read fd.
///
/// # Ownership invariant
///
/// `fd` is borrowed from the live pipe end owned by the calling
/// `PipeReader` for the duration of the call. `pollfd` is a valid,
/// exclusively borrowed stack slot initialised before the call and
/// inspected only after it returns; `nfds` is exactly 1 and the
/// timeout is one bounded slice in milliseconds.
#[cfg(unix)]
#[allow(unsafe_code)]
fn poll_readable(fd: std::os::fd::RawFd, timeout: Duration) -> io::Result<bool> {
    let millis = i32::try_from(timeout.as_millis()).unwrap_or(i32::MAX);
    let mut descriptor = libc::pollfd {
        fd,
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: see the ownership invariant above.
    let ready = unsafe { libc::poll(&mut descriptor, 1, millis) };
    if ready < 0 {
        let error = io::Error::last_os_error();
        if error.kind() == io::ErrorKind::Interrupted {
            // Retry through the outer cancellation check.
            return Ok(false);
        }
        return Err(error);
    }
    if descriptor.revents & libc::POLLNVAL != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "pipe fd is not open",
        ));
    }
    Ok(descriptor.revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR) != 0)
}

/// The one Windows readiness query: `PeekNamedPipe` with a null
/// buffer, reporting the available byte count without consuming
/// any.
///
/// # Ownership invariant
///
/// `handle` is borrowed (via `AsHandle`/`as_raw_handle`, never
/// duplicated or closed) from the live pipe end owned by the
/// calling `PipeReader` for the duration of the call. The buffer
/// pointer is null with a zero size and the optional out-pointers
/// are either null or the valid, exclusively borrowed
/// `available` slot; the documented broken-pipe result (every
/// writer gone) is reported as ready so the following read
/// delivers the drained bytes and then end of stream.
#[cfg(windows)]
#[allow(unsafe_code)]
fn peek_readable(handle: windows_sys::Win32::Foundation::HANDLE) -> io::Result<bool> {
    use windows_sys::Win32::System::Pipes::PeekNamedPipe;

    let mut available: u32 = 0;
    // SAFETY: see the ownership invariant above.
    let succeeded = unsafe {
        PeekNamedPipe(
            handle,
            std::ptr::null_mut(),
            0,
            std::ptr::null_mut(),
            &mut available,
            std::ptr::null_mut(),
        )
    };
    if succeeded != 0 {
        return Ok(available > 0);
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        // ERROR_BROKEN_PIPE: no writers remain. A read attempt now
        // drains any buffered bytes and then reports end of stream.
        Some(109) => Ok(true),
        // ERROR_NO_DATA: no data right now; treat as a plain timeout.
        Some(232) => Ok(false),
        _ => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::process::{Command, Stdio};
    use std::sync::Arc;

    use super::*;

    const CHILD_MAGIC: &str = "yom-pipe-child-v1";
    const STDOUT_PAYLOAD: &[u8] = b"hello-stdout";
    const STDERR_PAYLOAD: &[u8] = b"hello-stderr";

    /// Child entry, re-entered through `current_exe` by the parent
    /// tests below (mode after the magic token in argv). In a normal
    /// suite run the magic token is absent and this returns at once.
    #[test]
    fn pipe_child_entry() {
        let argv: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
        let Some(separator) = argv.iter().position(|arg| arg.to_str() == Some("--")) else {
            return;
        };
        let payload = &argv[separator + 1..];
        if payload.first().and_then(|arg| arg.to_str()) != Some(CHILD_MAGIC) {
            return;
        }
        match payload.get(1).and_then(|arg| arg.to_str()) {
            Some("write-both") => {
                let _ = std::io::stdout().lock().write_all(STDOUT_PAYLOAD);
                let _ = std::io::stdout().lock().flush();
                let _ = std::io::stderr().lock().write_all(STDERR_PAYLOAD);
                let _ = std::io::stderr().lock().flush();
            }
            Some("sleep") => {
                for _ in 0..300 {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            _ => std::process::exit(2),
        }
    }

    fn spawn_child(mode: &str) -> std::process::Child {
        Command::new(std::env::current_exe().expect("current exe"))
            .arg("pipe_child_entry")
            .arg("--nocapture")
            .arg("--")
            .arg(CHILD_MAGIC)
            .arg(mode)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("child spawns")
    }

    fn read_all(reader: &mut PipeReader, cancelled: &AtomicBool) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut chunk = [0u8; 64];
        loop {
            match reader
                .read_chunk_or_cancel(&mut chunk, cancelled)
                .expect("pipe reads")
            {
                ReadChunk::Data(count) => bytes.extend_from_slice(&chunk[..count]),
                ReadChunk::Eof => return bytes,
                ReadChunk::Cancelled => panic!("unexpected cancellation"),
            }
        }
    }

    #[test]
    fn reads_both_pipes_to_eof_exactly() {
        let mut child = spawn_child("write-both");
        let mut stdout = PipeReader::from_stdout(child.stdout.take().expect("stdout piped"))
            .expect("stdout reader");
        let mut stderr = PipeReader::from_stderr(child.stderr.take().expect("stderr piped"))
            .expect("stderr reader");
        let cancelled = AtomicBool::new(false);
        let stdout_bytes = read_all(&mut stdout, &cancelled);
        let stderr_bytes = read_all(&mut stderr, &cancelled);
        let status = child.wait().expect("child reaps");
        assert!(status.success());
        // The libtest harness adds its own lines to the child's
        // stdout around the payload; stderr is entirely ours.
        assert!(
            stdout_bytes
                .windows(STDOUT_PAYLOAD.len())
                .any(|window| window == STDOUT_PAYLOAD),
            "{stdout_bytes:?}"
        );
        assert_eq!(stderr_bytes, STDERR_PAYLOAD);
    }

    #[test]
    fn pre_set_cancel_consumes_nothing() {
        let mut child = spawn_child("write-both");
        let mut stdout = PipeReader::from_stdout(child.stdout.take().expect("stdout piped"))
            .expect("stdout reader");
        let cancelled = AtomicBool::new(true);
        let mut chunk = [0u8; 64];
        assert!(matches!(
            stdout.read_chunk_or_cancel(&mut chunk, &cancelled),
            Ok(ReadChunk::Cancelled)
        ));
        drop(stdout);
        let _ = child.kill();
        let _ = child.wait();
    }

    #[test]
    fn blocked_read_wakes_promptly_on_cancel() {
        // The sleeping child never writes and never closes its end,
        // so only the cancellation flag can wake the reader. This
        // is the descendant-holds-the-pipe shape in miniature.
        let mut child = spawn_child("sleep");
        // libtest writes its preamble to stdout; only stderr stays silent.
        let mut stderr = PipeReader::from_stderr(child.stderr.take().expect("stderr piped"))
            .expect("stderr reader");
        let cancelled = Arc::new(AtomicBool::new(false));
        let setter = Arc::clone(&cancelled);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            setter.store(true, Ordering::Release);
        });
        let mut chunk = [0u8; 64];
        let started = std::time::Instant::now();
        let outcome = stderr
            .read_chunk_or_cancel(&mut chunk, &cancelled)
            .expect("cancelled read");
        drop(stderr);
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(outcome, ReadChunk::Cancelled);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "cancel must wake within a few poll slices"
        );
    }

    #[test]
    fn empty_buffer_is_rejected_without_touching_the_pipe() {
        let mut child = spawn_child("write-both");
        let mut stdout = PipeReader::from_stdout(child.stdout.take().expect("stdout piped"))
            .expect("stdout reader");
        let cancelled = AtomicBool::new(false);
        let error = stdout
            .read_chunk_or_cancel(&mut [], &cancelled)
            .expect_err("empty buffer rejected");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        drop(stdout);
        let _ = child.kill();
        let _ = child.wait();
    }
}
