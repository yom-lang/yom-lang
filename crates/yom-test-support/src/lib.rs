//! Deterministic snapshot assertion helper shared by Yom test suites.
//!
//! Snapshots are plain UTF-8 text files checked into the repository under
//! `tests/snapshots/`. Line endings are normalized to `\n` before writing and
//! comparing so snapshots are identical on Windows and Linux.
//!
//! Set `UPDATE_SNAPSHOTS=1` in the environment to rewrite snapshots instead of
//! comparing them.

use std::fs;
use std::path::Path;

/// Normalizes CRLF line endings to LF.
pub fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n")
}

/// Returns whether snapshot files should be rewritten instead of compared.
///
/// `UPDATE_SNAPSHOTS` enables update mode when set to any non-empty value
/// other than `0`.
pub fn update_enabled() -> bool {
    match std::env::var("UPDATE_SNAPSHOTS") {
        Ok(value) => !value.is_empty() && value != "0",
        Err(_) => false,
    }
}

/// Compares `actual` with the snapshot stored at `dir/name`.
///
/// In update mode the snapshot file is created (including parent directories)
/// or overwritten; otherwise a mismatch panics with a readable diff and the
/// command needed to refresh the snapshot.
pub fn assert_snapshot(dir: impl AsRef<Path>, name: &str, actual: &str) {
    let path = dir.as_ref().join(name);
    let actual = normalize_newlines(actual);

    if update_enabled() {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap_or_else(|error| {
                panic!(
                    "failed to create snapshot directory `{}`: {error}",
                    parent.display()
                )
            });
        }
        fs::write(&path, &actual).unwrap_or_else(|error| {
            panic!("failed to write snapshot `{}`: {error}", path.display())
        });
        return;
    }

    let expected = match fs::read_to_string(&path) {
        Ok(text) => normalize_newlines(&text),
        Err(error) => panic!(
            "failed to read snapshot `{}`: {error}\n\
             run the test with UPDATE_SNAPSHOTS=1 to create it\n\
             --- actual ---\n{actual}",
            path.display()
        ),
    };

    if expected != actual {
        panic!(
            "snapshot mismatch: `{}`\n\
             run the test with UPDATE_SNAPSHOTS=1 to update it\n\
             --- expected ---\n{expected}\n\
             --- actual ---\n{actual}",
            path.display()
        );
    }
}

#[cfg(test)]
mod tests {
    use super::normalize_newlines;

    #[test]
    fn normalizes_crlf_to_lf() {
        assert_eq!(normalize_newlines("a\r\nb\r\n"), "a\nb\n");
    }

    #[test]
    fn leaves_lf_and_lone_cr_unchanged() {
        assert_eq!(normalize_newlines("a\nb\n"), "a\nb\n");
        assert_eq!(normalize_newlines("a\rb"), "a\rb");
    }
}
