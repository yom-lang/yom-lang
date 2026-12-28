//! Unix stream failure probes. MSVC stream probes live in `windows.rs`.

#[cfg(unix)]
#[path = "read_line/unix.rs"]
mod unix;
