use std::fmt;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// An error produced while loading a source file from disk.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SourceError {
    /// The file could not be read.
    Io {
        /// Path that was requested.
        path: PathBuf,
        /// Portable category of the underlying I/O error.
        kind: ErrorKind,
        /// Human-readable description of the underlying I/O error.
        message: String,
    },
    /// The file's bytes are not valid UTF-8.
    InvalidUtf8 {
        /// Path that was requested.
        path: PathBuf,
        /// Byte offset of the first invalid sequence.
        valid_up_to: usize,
        /// Length of the invalid sequence, or `None` when the input ended in
        /// an incomplete sequence.
        error_len: Option<usize>,
    },
}

impl SourceError {
    /// Returns the path of the file that failed to load.
    pub fn path(&self) -> &Path {
        match self {
            Self::Io { path, .. } | Self::InvalidUtf8 { path, .. } => path,
        }
    }
}

impl fmt::Display for SourceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, message, .. } => {
                write!(
                    formatter,
                    "cannot read source file `{}`: {message}",
                    path.display()
                )
            }
            Self::InvalidUtf8 {
                path, valid_up_to, ..
            } => write!(
                formatter,
                "source file `{}` is not valid UTF-8 at byte {valid_up_to}",
                path.display()
            ),
        }
    }
}

impl std::error::Error for SourceError {}

#[cfg(test)]
mod tests {
    use super::SourceError;
    use std::io::ErrorKind;
    use std::path::{Path, PathBuf};

    #[test]
    fn exposes_path_and_display_for_io_errors() {
        let error = SourceError::Io {
            path: PathBuf::from("missing.yom"),
            kind: ErrorKind::NotFound,
            message: "file not found".to_owned(),
        };
        assert_eq!(error.path(), Path::new("missing.yom"));
        assert_eq!(
            error.to_string(),
            "cannot read source file `missing.yom`: file not found"
        );
    }

    #[test]
    fn exposes_path_and_display_for_utf8_errors() {
        let error = SourceError::InvalidUtf8 {
            path: PathBuf::from("bad.yom"),
            valid_up_to: 5,
            error_len: Some(1),
        };
        assert_eq!(error.path(), Path::new("bad.yom"));
        assert_eq!(
            error.to_string(),
            "source file `bad.yom` is not valid UTF-8 at byte 5"
        );
    }
}
