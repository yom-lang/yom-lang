//! Production JSON fixture checks.

use std::path::{Path, PathBuf};
use yom_driver::{build_file, check_file};

fn fixture(path: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/os_json")
        .join(path)
}

#[test]
fn unsupported_local_json_export_is_e2024_without_artifact() {
    let source = fixture("bad/main.yom");
    let checked = check_file(&source);
    assert!(!checked.internal, "{:?}", checked.diagnostics);
    assert!(
        checked
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == "E2024"),
        "{:?}",
        checked.diagnostics
    );
    let output = std::env::temp_dir().join(format!("yom-bad-json-{}.exe", std::process::id()));
    let built = build_file(&source, &output);
    assert!(built.artifact.is_none());
    assert!(!output.exists());
}
