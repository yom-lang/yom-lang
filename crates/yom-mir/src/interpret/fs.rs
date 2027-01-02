//! Private filesystem adapter for the MIR interpreter (P5.11 row,
//! ADR-029; interface in `planning/phase-05/alpha4-interfaces.md`).
//!
//! `fs.read_text(path)` returns `Result[string, FileError]` and
//! `fs.write_text(path, text)` returns `Result[void, FileError]`:
//! results own their storage, inputs are read for the call, and
//! failures are the closed typed [`FileError`] set below — no
//! message parsing, sentinel or borrowed OS handle crosses this
//! boundary. The interpreter dispatches the verified
//! `EnvOp::ReadText`/`EnvOp::WriteText` calls to [`read_text`] and
//! [`write_text`] against the real filesystem; this adapter never
//! runs during compilation or editor analysis.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

/// Maximum bytes accepted by one read: 8 MiB, plus one probe byte
/// while reading so an over-limit file is detected (and reported
/// `TooLarge` before any decoding) without unbounded allocation.
pub(super) const MAX_READ_BYTES: usize = 8_388_608;

/// Typed recoverable failures of one filesystem operation,
/// mirroring the canonical `FileError` enum variant-for-variant.
/// Tags are the exact `FileError` discriminants in reviewed
/// order: `InvalidPath` 0, `NotFound` 1, `PermissionDenied` 2,
/// `InvalidText` 3, `TooLarge` 4, `Io` 5.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum FileError {
    /// Empty or NUL-containing path, invalid path syntax, or a
    /// directory used as a file.
    InvalidPath,
    /// The file, or a parent directory, does not exist.
    NotFound,
    /// The host denied access.
    PermissionDenied,
    /// The file bytes are malformed UTF-8. (Read only.)
    InvalidText,
    /// The file exceeds [`MAX_READ_BYTES`]. (Read only.)
    TooLarge,
    /// Any remaining filesystem failure.
    Io,
}

impl FileError {
    /// Every variant, in tag order.
    #[allow(dead_code)]
    pub(super) const ALL: [Self; 6] = [
        Self::InvalidPath,
        Self::NotFound,
        Self::PermissionDenied,
        Self::InvalidText,
        Self::TooLarge,
        Self::Io,
    ];

    /// The exact canonical `FileError` discriminant of this variant.
    pub(super) const fn tag(self) -> u32 {
        match self {
            Self::InvalidPath => 0,
            Self::NotFound => 1,
            Self::PermissionDenied => 2,
            Self::InvalidText => 3,
            Self::TooLarge => 4,
            Self::Io => 5,
        }
    }

    /// The canonical `FileError` variant spelling.
    pub(super) const fn variant_name(self) -> &'static str {
        match self {
            Self::InvalidPath => "InvalidPath",
            Self::NotFound => "NotFound",
            Self::PermissionDenied => "PermissionDenied",
            Self::InvalidText => "InvalidText",
            Self::TooLarge => "TooLarge",
            Self::Io => "Io",
        }
    }
}

/// Maps one host I/O failure onto the closed [`FileError`] set:
/// missing file or parent (including a non-directory parent
/// component, which Windows reports as missing) is `NotFound`,
/// access denial is `PermissionDenied`, invalid path syntax and
/// directories are `InvalidPath`, and everything else is `Io`.
fn map_io_error(error: &io::Error) -> FileError {
    // ERROR_INVALID_NAME, ERROR_BAD_PATHNAME, ERROR_FILENAME_EXCED_RANGE.
    #[cfg(windows)]
    if matches!(error.raw_os_error(), Some(123 | 161 | 206)) {
        return FileError::InvalidPath;
    }
    match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => FileError::NotFound,
        io::ErrorKind::PermissionDenied => FileError::PermissionDenied,
        io::ErrorKind::InvalidInput
        | io::ErrorKind::InvalidFilename
        | io::ErrorKind::IsADirectory => FileError::InvalidPath,
        _ => FileError::Io,
    }
}

/// Validates the path spelling once, at the host boundary: empty
/// paths and paths containing NUL are `InvalidPath`. Everything
/// else is preserved exactly (spaces, case, separators); relative
/// paths resolve against the running program's working directory
/// by ordinary host opening, never against a manifest.
fn validate_path(path: &str) -> Result<&Path, FileError> {
    if path.is_empty() || path.contains('\0') {
        Err(FileError::InvalidPath)
    } else {
        Ok(Path::new(path))
    }
}

/// Whether `path` names an existing directory. A missing path
/// (or missing parent) is not an error here: the subsequent open
/// or create reports it as [`FileError::NotFound`].
fn is_directory(path: &Path) -> Result<bool, FileError> {
    match std::fs::metadata(path) {
        Ok(metadata) => Ok(metadata.is_dir()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(map_io_error(&error)),
    }
}

/// Reads the whole file at `path` as Yom text.
///
/// At most [`MAX_READ_BYTES`] bytes are accepted (one probe byte
/// decides overflow, reported [`FileError::TooLarge`] before any
/// decoding). Malformed UTF-8 is
/// [`FileError::InvalidText`]; a leading BOM and the exact line
/// endings are preserved. The file handle is scoped to this call
/// and closed on every path.
pub(super) fn read_text(path: &str) -> Result<String, FileError> {
    String::from_utf8(read_bytes(path, MAX_READ_BYTES as i64)?).map_err(|_| FileError::InvalidText)
}

pub(super) fn read_bytes(path: &str, limit: i64) -> Result<Vec<u8>, FileError> {
    let limit = usize::try_from(limit).map_err(|_| FileError::TooLarge)?;
    let path = validate_path(path)?;
    if is_directory(path)? {
        return Err(FileError::InvalidPath);
    }
    let file = File::open(path).map_err(|error| map_io_error(&error))?;
    read_bytes_with_limit(file, limit)
}

/// Creates or truncates the file at `path`, writes `text`
/// completely and flushes (hand-off to the OS, not durability).
/// No atomicity is promised: a failed write can leave the
/// truncated prefix behind. The file handle is scoped to this
/// call and closed on every path.
pub(super) fn write_text(path: &str, text: &str) -> Result<(), FileError> {
    write_bytes(path, text.as_bytes())
}

pub(super) fn write_bytes(path: &str, bytes: &[u8]) -> Result<(), FileError> {
    let path = validate_path(path)?;
    if is_directory(path)? {
        return Err(FileError::InvalidPath);
    }
    let mut file = File::create(path).map_err(|error| map_io_error(&error))?;
    write_bytes_to(&mut file, bytes)
}

/// Reads at most `limit` bytes (plus one probe byte) from
/// `reader` and decodes them strictly; see [`read_text`].
/// Interrupted reads are retried; any other read failure is
/// mapped through [`map_io_error`].
#[cfg(test)]
fn read_text_with_limit<R: Read>(reader: R, limit: usize) -> Result<String, FileError> {
    String::from_utf8(read_bytes_with_limit(reader, limit)?).map_err(|_| FileError::InvalidText)
}

fn read_bytes_with_limit<R: Read>(mut reader: R, limit: usize) -> Result<Vec<u8>, FileError> {
    let probe = limit.checked_add(1).ok_or(FileError::TooLarge)?;
    let mut limited = reader.by_ref().take(probe as u64);
    let mut bytes: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match limited.read(&mut chunk) {
            Ok(0) => break,
            Ok(count) => bytes.extend_from_slice(&chunk[..count]),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(map_io_error(&error)),
        }
    }
    // The size verdict precedes decoding: an over-limit file is
    // TooLarge even when its bytes would also fail as text.
    if bytes.len() > limit {
        return Err(FileError::TooLarge);
    }
    Ok(bytes)
}

/// Writes all of `text` to `writer` and flushes it; see
/// [`write_text`]. A mid-write or flush failure is mapped
/// through [`map_io_error`] and leaves whatever prefix was
/// accepted in place — there is no rollback.
#[cfg(test)]
fn write_text_to<W: Write>(writer: &mut W, text: &str) -> Result<(), FileError> {
    write_bytes_to(writer, text.as_bytes())
}

fn write_bytes_to<W: Write>(writer: &mut W, bytes: &[u8]) -> Result<(), FileError> {
    writer
        .write_all(bytes)
        .map_err(|error| map_io_error(&error))?;
    loop {
        match writer.flush() {
            Ok(()) => return Ok(()),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(map_io_error(&error)),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;

    static COUNTER: AtomicUsize = AtomicUsize::new(0);

    /// A unique real temporary directory, removed on drop.
    struct TempDir {
        path: PathBuf,
    }

    impl TempDir {
        fn new(label: &str) -> Self {
            let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir()
                .join(format!("yom-fs-{label}-{}-{counter}", std::process::id()));
            std::fs::create_dir_all(&path).expect("temp dir creates");
            Self { path }
        }

        fn join(&self, name: &str) -> PathBuf {
            self.path.join(name)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn path_text(path: &Path) -> String {
        path.to_str().expect("temp path is text").to_owned()
    }

    /// A writer that accepts at most `budget` bytes in total and
    /// then fails, or fails only on flush: injected partial
    /// failures without touching a real file.
    struct PartialWriter {
        stored: Vec<u8>,
        budget: usize,
        flush_fails: bool,
    }

    impl Write for PartialWriter {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            let count = buffer.len().min(self.budget);
            self.stored.extend_from_slice(&buffer[..count]);
            self.budget -= count;
            if count == 0 {
                Err(io::Error::from(io::ErrorKind::InvalidData))
            } else {
                Ok(count)
            }
        }

        fn flush(&mut self) -> io::Result<()> {
            if self.flush_fails {
                Err(io::Error::from(io::ErrorKind::InvalidData))
            } else {
                Ok(())
            }
        }
    }

    /// A reader whose first read reports `Interrupted`, which
    /// the adapter must retry rather than surface.
    struct InterruptedOnceReader {
        inner: io::Cursor<Vec<u8>>,
        interrupted: bool,
    }

    impl Read for InterruptedOnceReader {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            if !self.interrupted {
                self.interrupted = true;
                return Err(io::Error::from(io::ErrorKind::Interrupted));
            }
            self.inner.read(buffer)
        }
    }

    /// A reader that always fails, for the read-side `Io` mapping.
    struct FailingReader;

    impl Read for FailingReader {
        fn read(&mut self, _buffer: &mut [u8]) -> io::Result<usize> {
            Err(io::Error::from(io::ErrorKind::InvalidData))
        }
    }

    #[test]
    fn typed_error_tags_and_names_are_exact() {
        assert_eq!(FileError::InvalidPath.tag(), 0);
        assert_eq!(FileError::NotFound.tag(), 1);
        assert_eq!(FileError::PermissionDenied.tag(), 2);
        assert_eq!(FileError::InvalidText.tag(), 3);
        assert_eq!(FileError::TooLarge.tag(), 4);
        assert_eq!(FileError::Io.tag(), 5);
        assert_eq!(
            FileError::ALL,
            [
                FileError::InvalidPath,
                FileError::NotFound,
                FileError::PermissionDenied,
                FileError::InvalidText,
                FileError::TooLarge,
                FileError::Io,
            ]
        );
        // The tags agree with the canonical enum's variant order.
        use yom_types::OsEnum;
        for error in FileError::ALL {
            assert_eq!(
                OsEnum::FileError.variants()[error.tag() as usize],
                error.variant_name()
            );
        }
        assert_eq!(MAX_READ_BYTES, 8_388_608);
    }

    #[test]
    fn round_trip_preserves_crlf_spaces_and_unicode_path() {
        let temp = TempDir::new("roundtrip");
        std::fs::create_dir(temp.join("data 雪")).expect("subdir creates");
        let path = temp.join("data 雪").join("a b.json");
        let text = "first\r\n雪 second\r\n";
        write_text(&path_text(&path), text).expect("write succeeds");
        assert_eq!(std::fs::read(&path).expect("raw read"), text.as_bytes());
        assert_eq!(read_text(&path_text(&path)), Ok(text.to_owned()));
        // An empty file is a present, empty text.
        let empty = temp.join("empty.txt");
        write_text(&path_text(&empty), "").expect("empty write succeeds");
        assert_eq!(read_text(&path_text(&empty)), Ok(String::new()));
    }

    #[test]
    fn missing_file_and_missing_parent_are_not_found() {
        let temp = TempDir::new("missing");
        let missing = temp.join("nope.txt");
        assert_eq!(read_text(&path_text(&missing)), Err(FileError::NotFound));
        let orphan = temp.join("no-such-dir").join("file.txt");
        assert_eq!(
            write_text(&path_text(&orphan), "x"),
            Err(FileError::NotFound)
        );
        assert_eq!(read_text(&path_text(&orphan)), Err(FileError::NotFound));
        // A path through a regular file is missing on both hosts.
        let plain = temp.join("plain.txt");
        write_text(&path_text(&plain), "x").expect("write succeeds");
        let through = plain.join("child.txt");
        assert_eq!(read_text(&path_text(&through)), Err(FileError::NotFound));
        assert_eq!(
            write_text(&path_text(&through), "x"),
            Err(FileError::NotFound)
        );
    }

    #[test]
    fn directory_path_is_invalid_for_read_and_write() {
        let temp = TempDir::new("directory");
        let dir = temp.join("subdir");
        std::fs::create_dir(&dir).expect("subdir creates");
        assert_eq!(read_text(&path_text(&dir)), Err(FileError::InvalidPath));
        assert_eq!(
            write_text(&path_text(&dir), "x"),
            Err(FileError::InvalidPath)
        );
    }

    #[test]
    fn empty_and_nul_paths_are_invalid_path() {
        for path in ["", "a\0b", "\0"] {
            assert_eq!(read_text(path), Err(FileError::InvalidPath), "{path:?}");
            assert_eq!(
                write_text(path, "x"),
                Err(FileError::InvalidPath),
                "{path:?}"
            );
        }
    }

    #[test]
    fn bom_is_preserved() {
        let temp = TempDir::new("bom");
        let path = temp.join("bom.txt");
        std::fs::write(&path, b"\xef\xbb\xbfhi\r\n").expect("raw write");
        assert_eq!(
            read_text(&path_text(&path)),
            Ok("\u{feff}hi\r\n".to_owned())
        );
    }

    #[test]
    fn malformed_utf8_is_invalid_but_nul_is_text() {
        let temp = TempDir::new("invalidtext");
        let bad = temp.join("bad.txt");
        std::fs::write(&bad, [0xFF, 0xFE]).expect("raw write");
        assert_eq!(read_text(&path_text(&bad)), Err(FileError::InvalidText));
        let nul = temp.join("nul.txt");
        std::fs::write(&nul, b"a\0b").expect("raw write");
        assert_eq!(read_text(&path_text(&nul)).unwrap(), "a\0b");
    }

    #[test]
    fn exact_limit_reads_and_over_limit_is_too_large_before_decoding() {
        // The limit logic at a small bound, including over-limit
        // bytes that are also malformed: TooLarge wins.
        assert_eq!(read_text_with_limit(&b"abcd"[..], 4), Ok("abcd".to_owned()));
        assert_eq!(
            read_text_with_limit(&b"abcde"[..], 4),
            Err(FileError::TooLarge)
        );
        assert_eq!(
            read_text_with_limit(&[0xFFu8; 5][..], 4),
            Err(FileError::TooLarge)
        );
        // The real 8 MiB bound on a real file.
        let temp = TempDir::new("limit");
        let exact = temp.join("exact.txt");
        std::fs::write(&exact, vec![b'a'; MAX_READ_BYTES]).expect("raw write");
        let text = read_text(&path_text(&exact)).expect("exact limit reads");
        assert_eq!(text.len(), MAX_READ_BYTES);
        let over = temp.join("over.txt");
        std::fs::write(&over, vec![0xFFu8; MAX_READ_BYTES + 1]).expect("raw write");
        assert_eq!(read_text(&path_text(&over)), Err(FileError::TooLarge));
    }

    #[test]
    fn shorter_overwrite_truncates() {
        let temp = TempDir::new("truncate");
        let path = temp.join("file.txt");
        write_text(&path_text(&path), "longer-content").expect("write succeeds");
        write_text(&path_text(&path), "short").expect("rewrite succeeds");
        assert_eq!(std::fs::read(&path).expect("raw read"), b"short");
        assert_eq!(read_text(&path_text(&path)), Ok("short".to_owned()));
    }

    #[test]
    fn f06_binary_transfer_faults() {
        use std::cell::Cell;
        struct Short<'a> {
            drops: &'a Cell<usize>,
            transferred: usize,
            fail: bool,
        }
        impl Drop for Short<'_> {
            fn drop(&mut self) {
                self.drops.set(self.drops.get() + 1);
            }
        }
        impl Read for Short<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.transferred == 2 {
                    return if self.fail {
                        Err(io::Error::other("mid-read"))
                    } else {
                        Ok(0)
                    };
                }
                buf[0] = 255;
                self.transferred += 1;
                Ok(1)
            }
        }
        impl Write for Short<'_> {
            fn write(&mut self, _: &[u8]) -> io::Result<usize> {
                if self.fail && self.transferred == 1 {
                    return Ok(0);
                }
                self.transferred += 1;
                Ok(1)
            }
            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }
        for fail in [false, true] {
            let drops = Cell::new(0);
            let stream = || Short {
                drops: &drops,
                transferred: 0,
                fail,
            };
            let result = read_bytes_with_limit(stream(), 3);
            assert_eq!(
                result,
                if fail {
                    Err(FileError::Io)
                } else {
                    Ok(vec![255; 2])
                }
            );
            assert_eq!(drops.get(), 1);
            let result = write_bytes_to(&mut stream(), &[0, 255, 128]);
            assert_eq!(result, if fail { Err(FileError::Io) } else { Ok(()) });
            assert_eq!(drops.get(), 2);
        }
        let mut writer = PartialWriter {
            stored: vec![],
            budget: 3,
            flush_fails: true,
        };
        assert_eq!(
            write_bytes_to(&mut writer, &[0, 255, 128]),
            Err(FileError::Io)
        );
        assert_eq!(writer.stored, [0, 255, 128]);
    }

    #[test]
    fn partial_write_and_flush_failures_are_io_and_leave_written_bytes() {
        let mut partial = PartialWriter {
            stored: Vec::new(),
            budget: 3,
            flush_fails: false,
        };
        assert_eq!(write_text_to(&mut partial, "abcdef"), Err(FileError::Io));
        assert_eq!(partial.stored, b"abc");

        let mut flush = PartialWriter {
            stored: Vec::new(),
            budget: usize::MAX,
            flush_fails: true,
        };
        assert_eq!(write_text_to(&mut flush, "abcdef"), Err(FileError::Io));
        assert_eq!(flush.stored, b"abcdef");
    }

    #[test]
    fn interrupted_reads_retry_and_read_failures_are_io() {
        let flaky = InterruptedOnceReader {
            inner: io::Cursor::new(b"hello".to_vec()),
            interrupted: false,
        };
        assert_eq!(read_text_with_limit(flaky, 64), Ok("hello".to_owned()));
        assert_eq!(read_text_with_limit(FailingReader, 64), Err(FileError::Io));
    }

    #[test]
    fn invalid_filename_is_not_a_missing_file() {
        let dir = TempDir::new("invalid");
        let check = |name: &str| {
            let path = dir.join(name);
            let path = path.to_str().unwrap();
            assert_eq!(read_text(path), Err(FileError::InvalidPath));
            assert_eq!(write_text(path, "test"), Err(FileError::InvalidPath));
        };
        check(&"x".repeat(300));
        #[cfg(windows)]
        check("bad<name");
    }

    #[test]
    fn io_error_mapping_is_closed() {
        let cases = [
            (io::ErrorKind::NotFound, FileError::NotFound),
            (io::ErrorKind::NotADirectory, FileError::NotFound),
            (io::ErrorKind::PermissionDenied, FileError::PermissionDenied),
            (io::ErrorKind::InvalidInput, FileError::InvalidPath),
            (io::ErrorKind::InvalidFilename, FileError::InvalidPath),
            (io::ErrorKind::IsADirectory, FileError::InvalidPath),
            (io::ErrorKind::InvalidData, FileError::Io),
        ];
        for (kind, expected) in cases {
            assert_eq!(map_io_error(&io::Error::from(kind)), expected, "{kind:?}");
        }
    }
}
