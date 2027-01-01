//! End-to-end integer conversions through the public `std.convert` module.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use yom_driver::build_file;

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn convert_public_example() {
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/integer_conversions.yom");
    let dir = std::env::temp_dir().join(format!("yom-convert-example-{}", std::process::id()));
    fs::create_dir(&dir).expect("create native output directory");
    let temp = TempDir(dir);
    let executable = temp
        .0
        .join("example")
        .with_extension(std::env::consts::EXE_EXTENSION);
    let outcome = build_file(&source, &executable);
    assert!(
        !outcome.has_errors() && outcome.artifact.is_some(),
        "example build failed: {:#?}",
        outcome.diagnostics
    );
    let output = Command::new(&executable)
        .output()
        .expect("run native conversion example");
    assert!(output.status.success(), "example failed: {output:?}");
    assert_eq!(output.stdout, b"255\n255\n");
}
