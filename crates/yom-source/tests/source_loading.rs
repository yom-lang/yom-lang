//! Integration tests for loading source files, identifiers and Unicode offsets.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use yom_source::{SourceError, SourceId, SourceMap};

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join(name)
}

#[test]
fn loads_valid_utf8_files_and_assigns_ids() {
    let mut map = SourceMap::new();

    let hello_path = fixture("hello.yom");
    let hello_id = map.load_file(&hello_path).expect("hello fixture loads");
    assert_eq!(hello_id, SourceId::from_index(0));

    let unicode_path = fixture("unicode.yom");
    let unicode_id = map.load_file(&unicode_path).expect("unicode fixture loads");
    assert_eq!(unicode_id, SourceId::from_index(1));
    assert_eq!(map.len(), 2);

    let hello = map.file(hello_id).expect("hello is in the map");
    assert_eq!(hello.name(), hello_path.display().to_string());
    assert_eq!(hello.text(), include_str!("fixtures/hello.yom"));
    assert_eq!(hello.line_count(), 3);
    assert_eq!(hello.line_text(1), Some("fn main():"));
    assert_eq!(hello.line_text(2), Some("    print(\"hello\")"));
    assert_eq!(hello.line_text(3), Some(""));

    let unicode = map.file(unicode_id).expect("unicode is in the map");
    assert_eq!(unicode.name(), unicode_path.display().to_string());
    assert_eq!(unicode.text(), include_str!("fixtures/unicode.yom"));
    assert_eq!(unicode.len(), 70);
    assert_eq!(unicode.line_count(), 4);
    assert_eq!(
        unicode.line_text(3),
        Some("    let text = \"héllo 世界 😀\"")
    );
    assert_eq!(unicode.line_text(4), Some(""));
}

#[test]
fn maps_offsets_in_loaded_unicode_file() {
    let mut map = SourceMap::new();
    let id = map
        .load_file(fixture("unicode.yom"))
        .expect("fixture loads");
    let file = map.file(id).expect("file exists");
    let text = file.text();

    // The comment on line 1 also contains an emoji; use the last one, on line 3.
    let emoji_offset = text.rfind('\u{1f600}').expect("emoji is present");
    let line_start = file.line_start(3).expect("third line exists");
    let position = file.line_column(emoji_offset);
    assert_eq!(position.line, 3);
    // 26 Unicode scalars from the line start (1-based), but 30 bytes before the emoji.
    assert_eq!(position.column, 26);
    assert_eq!(emoji_offset - line_start, 30);

    let ideograph_offset = text.find('\u{4e16}').expect("ideograph is present");
    let ideograph = file.line_column(ideograph_offset);
    assert_eq!(ideograph.line, 3);
    assert_eq!(ideograph.column, 23);
    assert_eq!(ideograph_offset - line_start, 23);
}

#[test]
fn reports_missing_files_without_modifying_the_map() {
    let missing = fixture("does_not_exist.yom");
    let mut map = SourceMap::new();
    let error = map.load_file(&missing).expect_err("missing file fails");

    match &error {
        SourceError::Io { path, kind, .. } => {
            assert_eq!(path, &missing);
            assert_eq!(*kind, ErrorKind::NotFound);
        }
        other => panic!("expected I/O error, got {other:?}"),
    }
    assert!(map.is_empty());
    assert_eq!(error.path(), missing.as_path());

    let recovery_id = map.add_file("memory.yom", "fn main():\n");
    assert_eq!(recovery_id, SourceId::from_index(0));
}

#[test]
fn rejects_invalid_utf8_without_adding_a_file() {
    let invalid = fixture("invalid_utf8.yom");
    let mut map = SourceMap::new();
    let error = map.load_file(&invalid).expect_err("invalid UTF-8 fails");

    match &error {
        SourceError::InvalidUtf8 {
            path,
            valid_up_to,
            error_len,
        } => {
            assert_eq!(path, &invalid);
            assert_eq!(*valid_up_to, 17);
            assert_eq!(*error_len, Some(1));
        }
        other => panic!("expected UTF-8 error, got {other:?}"),
    }
    assert!(map.is_empty());

    let hello_id = map
        .load_file(fixture("hello.yom"))
        .expect("valid file loads");
    assert_eq!(hello_id, SourceId::from_index(0));
}

#[test]
fn reports_incomplete_utf8_sequence_at_end_of_file() {
    let path =
        std::env::temp_dir().join(format!("yom-source-incomplete-{}.yom", std::process::id()));
    fs::write(&path, [b'f', 0xC3]).expect("write temporary fixture");

    let mut map = SourceMap::new();
    let error = map.load_file(&path).expect_err("truncated UTF-8 fails");
    let _ = fs::remove_file(&path);

    match error {
        SourceError::InvalidUtf8 {
            valid_up_to,
            error_len,
            ..
        } => {
            assert_eq!(valid_up_to, 1);
            assert_eq!(error_len, None);
        }
        other => panic!("expected UTF-8 error, got {other:?}"),
    }
    assert!(map.is_empty());
}

#[test]
fn loads_language_example_fixture() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("examples")
        .join("hello.yom");
    let mut map = SourceMap::new();
    let id = map.load_file(&path).expect("language example loads");
    let file = map.file(id).expect("file exists");

    assert_eq!(file.line_count(), 13);
    assert_eq!(file.line_text(1), Some("fn add(a: int, b: int) -> int:"));
    assert_eq!(file.line_text(11), Some("test \"addition\":"));
    assert_eq!(file.line_text(12), Some("    assert add(2, 3) == 5"));
    assert_eq!(file.line_text(13), Some(""));
}

#[test]
fn loads_crlf_files_and_strips_line_terminators() {
    let mut map = SourceMap::new();
    let id = map
        .load_file(fixture("crlf.yom"))
        .expect("CRLF fixture loads");
    let file = map.file(id).expect("file exists");

    assert_eq!(file.len(), 27);
    assert_eq!(file.line_count(), 3);
    assert_eq!(file.line_text(1), Some("fn main():"));
    assert_eq!(file.line_text(2), Some("    let x = 1"));
    assert_eq!(file.line_text(3), Some(""));
    assert_eq!(file.line_column(12).line, 2);
    assert_eq!(file.line_column(12).column, 1);
    assert_eq!(file.line_column(27).line, 3);
    assert_eq!(file.line_column(27).column, 1);
}
