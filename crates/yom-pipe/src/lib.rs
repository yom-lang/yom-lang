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
//! Interactive (`std.process` child, ADR-031) ends use the
//! single-step forms instead: [`PipeReader::try_read_chunk`] and
//! [`PipeWriter::try_write`] each make exactly one nonblocking
//! attempt and report `WouldBlock` when the pipe cannot make
//! progress right now. There is no reader/writer thread and no
//! hidden queue in this crate: the caller owns pacing, keeps at
//! most the one chunk it just read, and decides when to write
//! more input. The write end is made nonblocking at construction:
//! `O_NONBLOCK` on Unix, and `PIPE_NOWAIT` via
//! `SetNamedPipeHandleState` on the write end on Windows. A
//! blocking write is therefore never issued on either platform.
//!
//! Closing a duplicated descriptor/handle from another thread is
//! deliberately not used to cancel: it does not reliably wake a
//! blocked read and is a descriptor-reuse hazard. The only FFI in
//! this crate is `fcntl`/`poll` (Unix) and `PeekNamedPipe`,
//! `SetNamedPipeHandleState` and `WriteFile` (Windows), each
//! behind a small `#[allow(unsafe_code)]` helper documenting the
//! ownership invariant for its call. Everything else is safe
//! `std`.
//!
//! Ownership invariant for every FFI call: the fd/handle passed to
//! the kernel is borrowed (never owned, duplicated or closed) from
//! a live `ChildStdout`/`ChildStderr` owned by the [`PipeReader`]
//! or a live `ChildStdin` owned by the [`PipeWriter`] for the
//! whole call, the caller's buffer pointers are valid for the
//! documented extent, and no other thread touches that pipe end
//! concurrently (each pipe end has exactly one owner thread).

#[cfg(not(windows))]
use std::io::Write;
use std::io::{self, Read};
#[cfg(unix)]
use std::os::fd::{AsFd, AsRawFd};
#[cfg(windows)]
use std::os::windows::io::{AsHandle, AsRawHandle};
use std::process::{ChildStderr, ChildStdin, ChildStdout};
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

/// The outcome of one nonblocking [`PipeReader::try_read_chunk`]
/// attempt (ADR-031). Exactly one OS read is attempted; nothing
/// is buffered inside the reader between attempts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TryReadChunk {
    /// `n` bytes were read into the caller's buffer (`n >= 1`).
    Data(usize),
    /// End of stream: every write end is closed and the buffered
    /// bytes have been drained.
    Eof,
    /// No data was available right now; a later attempt may read.
    WouldBlock,
}

/// The outcome of one nonblocking [`PipeWriter::try_write`]
/// attempt (ADR-031). At most the caller's slice is offered to
/// the kernel once; bytes the kernel accepts are reported
/// exactly, including a partial acceptance, and unaccepted bytes
/// stay the caller's responsibility. Nothing is queued inside
/// the writer between attempts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TryWriteChunk {
    /// `n` bytes were accepted (`n >= 1` for a non-empty slice;
    /// an empty slice accepts zero).
    Written(usize),
    /// The pipe accepted no bytes right now (its buffer is full);
    /// a later attempt may write.
    WouldBlock,
    /// The read end is gone (broken pipe): no further write can
    /// succeed, and the stream should be treated as closed. This
    /// is reported as an outcome, not an error, so the caller can
    /// keep draining the child's output.
    Closed,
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

    /// Makes exactly one nonblocking read attempt (ADR-031):
    /// returns [`TryReadChunk::Data`] with the byte count,
    /// [`TryReadChunk::Eof`] at end of stream, or
    /// [`TryReadChunk::WouldBlock`] when no data is available
    /// right now. This call never waits for readiness and never
    /// blocks when the pipe is empty: on Unix the read end was
    /// made nonblocking at construction; on Windows a
    /// `PeekNamedPipe` reports the available count first and the
    /// following read is limited to that count (or, when every
    /// writer is gone, is issued against a drained pipe whose
    /// read returns promptly). Interrupted attempts retry
    /// internally; other I/O failures are returned. `buffer`
    /// must be non-empty.
    pub fn try_read_chunk(&mut self, buffer: &mut [u8]) -> io::Result<TryReadChunk> {
        if buffer.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "pipe read buffer must be non-empty",
            ));
        }
        #[cfg(windows)]
        return self.try_read_windows(buffer);
        #[cfg(not(windows))]
        loop {
            match self.inner_read(buffer) {
                Ok(0) => return Ok(TryReadChunk::Eof),
                Ok(count) => return Ok(TryReadChunk::Data(count)),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    return Ok(TryReadChunk::WouldBlock);
                }
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                    return Ok(TryReadChunk::Eof);
                }
                Err(error) => return Err(error),
            }
        }
    }

    #[cfg(windows)]
    fn try_read_windows(&mut self, buffer: &mut [u8]) -> io::Result<TryReadChunk> {
        'attempt: loop {
            match peek_available(raw_handle(&self.inner))? {
                PeekAvailable::Data(0) | PeekAvailable::NoData => {
                    return Ok(TryReadChunk::WouldBlock);
                }
                PeekAvailable::Data(count) => {
                    let limit = buffer
                        .len()
                        .min(usize::try_from(count).unwrap_or(usize::MAX));
                    match self.inner_read(&mut buffer[..limit]) {
                        Ok(0) => return Ok(TryReadChunk::Eof),
                        Ok(read) => return Ok(TryReadChunk::Data(read)),
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                            continue 'attempt;
                        }
                        Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                            return Ok(TryReadChunk::WouldBlock);
                        }
                        Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                            return Ok(TryReadChunk::Eof);
                        }
                        Err(error) => return Err(error),
                    }
                }
                PeekAvailable::Broken => {
                    // Every writer is gone: this read drains any
                    // buffered bytes and then reports end of stream,
                    // so it returns promptly even in blocking mode.
                    match self.inner_read(buffer) {
                        Ok(0) => return Ok(TryReadChunk::Eof),
                        Ok(read) => return Ok(TryReadChunk::Data(read)),
                        Err(error) if error.kind() == io::ErrorKind::Interrupted => {
                            continue 'attempt;
                        }
                        Err(error)
                            if error.kind() == io::ErrorKind::BrokenPipe
                                || error.kind() == io::ErrorKind::WouldBlock =>
                        {
                            return Ok(TryReadChunk::Eof);
                        }
                        Err(error) => return Err(error),
                    }
                }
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

/// The write end of a spawned child's stdin pipe, prepared for
/// nonblocking writes (ADR-031). Construct from the `ChildStdin`
/// taken out of a `std::process::Child` whose stdin was piped;
/// the writer then owns that pipe end until dropped, and dropping
/// it closes the end (the child's stdin EOF). There is no writer
/// thread and no queue: [`PipeWriter::try_write`] offers the
/// caller's bytes to the kernel exactly once per call.
pub struct PipeWriter {
    inner: ChildStdin,
}

impl PipeWriter {
    /// Wraps a piped child stdin and makes its write end
    /// nonblocking. On Unix the underlying fd is set `O_NONBLOCK`
    /// (the parent's write end is a separate open file description
    /// from the child's read end, so the child's reads are
    /// unaffected). On Windows the write end is put in
    /// `PIPE_NOWAIT` mode with `SetNamedPipeHandleState`. A
    /// failure to do so is reported as an I/O error and the pipe
    /// end is dropped.
    pub fn from_stdin(stdin: ChildStdin) -> io::Result<Self> {
        let writer = Self { inner: stdin };
        writer.make_nonblocking()?;
        Ok(writer)
    }

    /// Makes exactly one nonblocking write attempt. Returns
    /// [`TryWriteChunk::Written`] with the accepted count (a
    /// partial acceptance is reported exactly, never silently
    /// dropped), [`TryWriteChunk::WouldBlock`] when the pipe
    /// buffer is full, or [`TryWriteChunk::Closed`] when the read
    /// end is gone. An empty slice accepts zero bytes. This call
    /// never blocks waiting for pipe space on either platform.
    /// Interrupted attempts retry internally; other I/O failures
    /// are returned.
    pub fn try_write(&mut self, buffer: &[u8]) -> io::Result<TryWriteChunk> {
        if buffer.is_empty() {
            return Ok(TryWriteChunk::Written(0));
        }
        #[cfg(windows)]
        loop {
            match windows_try_write(&self.inner, buffer) {
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                other => return other,
            }
        }
        #[cfg(not(windows))]
        loop {
            match self.inner.write(buffer) {
                Ok(count) => return Ok(TryWriteChunk::Written(count)),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    return Ok(TryWriteChunk::WouldBlock);
                }
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                    return Ok(TryWriteChunk::Closed);
                }
                Err(error) => return Err(error),
            }
        }
    }

    fn make_nonblocking(&self) -> io::Result<()> {
        #[cfg(unix)]
        return set_nonblocking(self.inner.as_fd().as_raw_fd());
        #[cfg(windows)]
        return set_pipe_nowait(self.inner.as_handle().as_raw_handle());
        #[cfg(not(any(unix, windows)))]
        return Ok(());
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
/// `fd` is borrowed from a live pipe end owned by the calling
/// `PipeReader` (`ChildStdout`/`ChildStderr`) or `PipeWriter`
/// (`ChildStdin`) for the duration of the call; it is neither
/// closed nor duplicated here. `F_GETFL`/`F_SETFL` only query or
/// set file-status flags on that description. Setting
/// `O_NONBLOCK` changes the shared description of this end only,
/// which is exactly the end the caller owns and closes on drop;
/// the child's opposite end is a separate description.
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
    match peek_available(handle)? {
        PeekAvailable::Data(count) => Ok(count > 0),
        PeekAvailable::Broken => Ok(true),
        PeekAvailable::NoData => Ok(false),
    }
}

/// The outcome of one `PeekNamedPipe` availability query.
#[cfg(windows)]
enum PeekAvailable {
    /// This many bytes can be read without blocking.
    Data(u32),
    /// No data right now, but writers remain.
    NoData,
    /// Every writer is gone.
    Broken,
}

/// The Windows availability query behind both
/// [`PipeReader::read_chunk_or_cancel`] and
/// [`PipeReader::try_read_chunk`]: `PeekNamedPipe` with a null
/// buffer, reporting the available byte count without consuming
/// any. See [`peek_readable`] for the ownership invariant.
#[cfg(windows)]
#[allow(unsafe_code)]
fn peek_available(handle: windows_sys::Win32::Foundation::HANDLE) -> io::Result<PeekAvailable> {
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
        return Ok(PeekAvailable::Data(available));
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        // ERROR_BROKEN_PIPE: no writers remain. A read attempt now
        // drains any buffered bytes and then reports end of stream.
        Some(109) => Ok(PeekAvailable::Broken),
        // ERROR_NO_DATA: no data right now.
        Some(232) => Ok(PeekAvailable::NoData),
        _ => Err(error),
    }
}

/// Puts a pipe write end into nonblocking mode on Windows:
/// `SetNamedPipeHandleState` with `PIPE_NOWAIT` (and byte read
/// mode, the zero flag) on the write end only, so a following
/// `WriteFile` on a full byte pipe can succeed with zero bytes
/// instead of blocking (ADR-031).
///
/// # Ownership invariant
///
/// `handle` is borrowed (via `AsHandle`/`as_raw_handle`, never
/// duplicated or closed) from the live `ChildStdin` owned by the
/// calling [`PipeWriter`] for the duration of the call. The two
/// optional out-config pointers are null, which the API documents
/// as "leave unchanged" for the collection count and collect
/// timeout; only the mode word is set.
#[cfg(windows)]
#[allow(unsafe_code)]
fn set_pipe_nowait(handle: windows_sys::Win32::Foundation::HANDLE) -> io::Result<()> {
    use windows_sys::Win32::System::Pipes::SetNamedPipeHandleState;

    // PIPE_NOWAIT from winbase.h: the handle is in nonblocking
    // mode. The read-mode bits are zero (PIPE_READMODE_BYTE).
    const PIPE_NOWAIT: u32 = 0x0000_0001;
    // SAFETY: see the ownership invariant above.
    let succeeded = unsafe {
        SetNamedPipeHandleState(
            handle,
            &PIPE_NOWAIT,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    if succeeded == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// The one Windows write attempt: a single synchronous
/// `WriteFile` (null overlapped, exactly as `std` issues it)
/// against a write end already put in `PIPE_NOWAIT` mode by
/// [`set_pipe_nowait`]. Unlike a `std` write, the transferred
/// count is read back even when the call reports failure, so a
/// partial nonblocking transfer is reported to the caller
/// instead of being silently lost and later duplicated.
///
/// # Ownership invariant
///
/// `stdin` is the live `ChildStdin` owned by the calling
/// [`PipeWriter`] for the whole call; its handle is borrowed
/// (never duplicated or closed) and no other thread touches the
/// write end concurrently. `buffer` is a valid readable slice
/// for the duration of the call and is not modified; the
/// `written` slot is exclusively borrowed and inspected only
/// after the call returns. The null overlapped pointer matches
/// the synchronous use `std` makes of the same handle.
#[cfg(windows)]
#[allow(unsafe_code)]
fn windows_try_write(stdin: &ChildStdin, buffer: &[u8]) -> io::Result<TryWriteChunk> {
    use windows_sys::Win32::Storage::FileSystem::WriteFile;

    let count = u32::try_from(buffer.len()).map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "pipe write chunk exceeds the platform limit",
        )
    })?;
    let handle = stdin.as_handle().as_raw_handle();
    let mut written: u32 = 0;
    // SAFETY: see the ownership invariant above.
    let succeeded = unsafe {
        WriteFile(
            handle,
            buffer.as_ptr().cast(),
            count,
            &mut written,
            std::ptr::null_mut(),
        )
    };
    if written > 0 {
        // Bytes were transferred before the nonblocking failure:
        // report them exactly so the caller advances past them
        // and never resends them.
        return Ok(TryWriteChunk::Written(written as usize));
    }
    if succeeded != 0 {
        return Ok(TryWriteChunk::WouldBlock);
    }
    let error = io::Error::last_os_error();
    match error.raw_os_error() {
        // ERROR_NOT_READY / ERROR_PIPE_BUSY.
        Some(21 | 231) => Ok(TryWriteChunk::WouldBlock),
        // ERROR_BROKEN_PIPE / ERROR_NO_DATA (pipe closing) / not connected.
        Some(109 | 232 | 233) => Ok(TryWriteChunk::Closed),
        _ if error.kind() == io::ErrorKind::BrokenPipe => Ok(TryWriteChunk::Closed),
        _ if error.kind() == io::ErrorKind::WouldBlock => Ok(TryWriteChunk::WouldBlock),
        _ => Err(error),
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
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
            Some("duplex-echo") => {
                // Echo stdin back to stdout chunk by chunk until
                // EOF, then report EOF on stderr and exit 3.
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
                let _ = std::io::stderr().lock().write_all(b"stdin-eof");
                let _ = std::io::stderr().lock().flush();
                std::process::exit(3);
            }
            Some("exit-immediately") => std::process::exit(3),
            _ => std::process::exit(2),
        }
    }

    // Parallel spawns can briefly inherit another child's read end between
    // fork and exec, even with CLOEXEC. Serialize pipe creation through
    // spawn's return, so waiting for the intended child really closes the
    // last reader. The children and all I/O still run concurrently.
    static SPAWN: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn spawn_child(mode: &str) -> std::process::Child {
        spawn_with_stdin(mode, Stdio::null())
    }

    fn spawn_duplex_child(mode: &str) -> std::process::Child {
        spawn_with_stdin(mode, Stdio::piped())
    }

    fn spawn_with_stdin(mode: &str, stdin: Stdio) -> std::process::Child {
        let _guard = SPAWN.lock().expect("test spawn lock");
        Command::new(std::env::current_exe().expect("current exe"))
            .arg("pipe_child_entry")
            .arg("--nocapture")
            .arg("--")
            .arg(CHILD_MAGIC)
            .arg(mode)
            .stdin(stdin)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("child spawns")
    }

    fn contains_subslice(haystack: &[u8], needle: &[u8]) -> bool {
        haystack
            .windows(needle.len())
            .any(|window| window == needle)
    }

    /// Drains one reader through single-step attempts until EOF,
    /// failing if EOF does not arrive promptly.
    fn read_all_try(reader: &mut PipeReader) -> Vec<u8> {
        let mut bytes = Vec::new();
        let mut chunk = [0u8; 64];
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            match reader.try_read_chunk(&mut chunk).expect("try read") {
                TryReadChunk::Data(count) => bytes.extend_from_slice(&chunk[..count]),
                TryReadChunk::Eof => return bytes,
                TryReadChunk::WouldBlock => {
                    assert!(
                        std::time::Instant::now() < deadline,
                        "EOF must arrive promptly"
                    );
                    std::thread::sleep(Duration::from_millis(2));
                }
            }
        }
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

    #[test]
    fn try_read_reports_would_block_without_waiting() {
        // The sleeping child's stderr stays silent and open: one
        // attempt must report WouldBlock promptly, never block.
        let mut child = spawn_child("sleep");
        let mut stderr = PipeReader::from_stderr(child.stderr.take().expect("stderr piped"))
            .expect("stderr reader");
        let mut chunk = [0u8; 64];
        let started = std::time::Instant::now();
        let outcome = stderr.try_read_chunk(&mut chunk).expect("try read");
        drop(stderr);
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(outcome, TryReadChunk::WouldBlock);
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "a single attempt must not wait for readiness"
        );
    }

    #[test]
    fn try_read_drains_both_pipes_to_eof_exactly() {
        let mut child = spawn_child("write-both");
        let mut stdout = PipeReader::from_stdout(child.stdout.take().expect("stdout piped"))
            .expect("stdout reader");
        let mut stderr = PipeReader::from_stderr(child.stderr.take().expect("stderr piped"))
            .expect("stderr reader");
        let stdout_bytes = read_all_try(&mut stdout);
        let stderr_bytes = read_all_try(&mut stderr);
        let status = child.wait().expect("child reaps");
        assert!(status.success());
        assert!(
            contains_subslice(&stdout_bytes, STDOUT_PAYLOAD),
            "{stdout_bytes:?}"
        );
        assert_eq!(stderr_bytes, STDERR_PAYLOAD);
    }

    #[test]
    fn try_write_echoes_through_duplex_child() {
        let mut child = spawn_duplex_child("duplex-echo");
        let mut writer =
            PipeWriter::from_stdin(child.stdin.take().expect("stdin piped")).expect("writer");
        let mut stdout = PipeReader::from_stdout(child.stdout.take().expect("stdout piped"))
            .expect("stdout reader");
        let mut stderr = PipeReader::from_stderr(child.stderr.take().expect("stderr piped"))
            .expect("stderr reader");
        let payload: &[u8] = b"duplex-payload\x00\xff";
        // One attempt may accept partially; advance exactly by
        // the reported counts (no hidden queue, no resend).
        let mut sent = 0usize;
        while sent < payload.len() {
            match writer.try_write(&payload[sent..]).expect("try write") {
                TryWriteChunk::Written(count) => {
                    assert!(count > 0, "progress or WouldBlock, never a zero write");
                    sent += count;
                }
                TryWriteChunk::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(2));
                }
                TryWriteChunk::Closed => panic!("echo child closed stdin early"),
            }
        }
        // Dropping the writer is the stdin EOF.
        drop(writer);
        let stdout_bytes = read_all_try(&mut stdout);
        let stderr_bytes = read_all_try(&mut stderr);
        let status = child.wait().expect("child reaps");
        assert_eq!(status.code(), Some(3));
        assert!(
            contains_subslice(&stdout_bytes, payload),
            "{stdout_bytes:?}"
        );
        assert_eq!(stderr_bytes, b"stdin-eof");
    }

    #[test]
    fn try_write_to_exited_child_reports_closed() {
        let mut child = spawn_duplex_child("exit-immediately");
        let mut writer =
            PipeWriter::from_stdin(child.stdin.take().expect("stdin piped")).expect("writer");
        let status = child.wait().expect("child reaps");
        assert_eq!(status.code(), Some(3));
        // The read end is gone: the write attempt reports Closed
        // as an outcome (not an error), so output draining can
        // continue on both hosts.
        let outcome = writer.try_write(b"into the void").expect("try write");
        assert_eq!(outcome, TryWriteChunk::Closed);
    }

    #[test]
    fn try_write_reports_would_block_when_the_pipe_is_full() {
        // The sleeping child never reads stdin, so filling the
        // pipe buffer must eventually produce WouldBlock from a
        // single attempt: this is the nonblocking evidence on
        // both hosts (O_NONBLOCK on Unix, PIPE_NOWAIT on
        // Windows). A blocking writer would hang here instead.
        let mut child = spawn_duplex_child("sleep");
        let mut writer =
            PipeWriter::from_stdin(child.stdin.take().expect("stdin piped")).expect("writer");
        let chunk = [7u8; 4096];
        let mut total_written = 0usize;
        let start = std::time::Instant::now();
        let outcome = loop {
            assert!(start.elapsed() < Duration::from_secs(5));
            match writer.try_write(&chunk).expect("try write") {
                TryWriteChunk::Written(count) => {
                    assert_ne!(count, 0, "a full pipe must report WouldBlock");
                    total_written += count;
                    assert!(
                        total_written <= 8 * 1024 * 1024,
                        "a non-reading child must fill the pipe: {total_written}"
                    );
                }
                TryWriteChunk::WouldBlock => break TryWriteChunk::WouldBlock,
                TryWriteChunk::Closed => panic!("sleeping child must not close stdin"),
            }
        };
        drop(writer);
        let _ = child.kill();
        let _ = child.wait();
        assert_eq!(outcome, TryWriteChunk::WouldBlock);
        assert!(total_written > 0, "some bytes fit before the pipe filled");
    }

    #[test]
    fn try_read_and_try_write_reject_or_accept_empty_correctly() {
        let mut child = spawn_duplex_child("sleep");
        let mut writer =
            PipeWriter::from_stdin(child.stdin.take().expect("stdin piped")).expect("writer");
        let mut stdout = PipeReader::from_stdout(child.stdout.take().expect("stdout piped"))
            .expect("stdout reader");
        assert_eq!(
            writer.try_write(&[]).expect("empty write"),
            TryWriteChunk::Written(0)
        );
        let error = stdout
            .try_read_chunk(&mut [])
            .expect_err("empty read buffer rejected");
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        drop(writer);
        drop(stdout);
        let _ = child.kill();
        let _ = child.wait();
    }
}
