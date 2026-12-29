//! Argument operation isolation, ownership diagnostics and native behavior.

#[path = "fixtures/os_env/cases.rs"]
mod inputs;

use std::fs;
use std::path::PathBuf;
use yom_driver::{build_file, check_file};

struct Scratch(PathBuf);

impl Scratch {
    fn new(label: &str) -> Self {
        let path = std::env::temp_dir().join(format!("yom-env-{label}-{}", std::process::id()));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn reject(&self, source: &str, code: &str) {
        let path = self.0.join("env.yom");
        fs::write(&path, source).unwrap();
        let output = self.0.join("failed.exe");
        let result = build_file(&path, &output);
        assert!(!result.internal, "{source}: {:?}", result.diagnostics);
        assert!(
            result.diagnostics.iter().any(|d| d.code.as_str() == code),
            "{source}: expected {code}, got {:?}",
            result.diagnostics
        );
        assert!(result.artifact.is_none() && !output.exists());
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn private_names_never_grant_access_and_user_declarations_stay_ordinary() {
    let scratch = Scratch::new("private");
    for name in ["args", "empty_args", "append", "count", "at"] {
        let call = format!("fn main():\n    __env_{name}()\n");
        scratch.reject(&call, "E2002");
        let path = scratch.0.join("env.yom");
        fs::write(&path, format!("fn __env_{name}():\n    print(7)\n\n{call}")).unwrap();
        let checked = check_file(&path);
        assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
    }
}

#[cfg(not(feature = "env-fixture"))]
#[test]
fn default_catalog_has_no_env_adapter() {
    let checked = check_file(&inputs::fixture("show.yom"));
    assert!(!checked.internal);
    assert!(
        checked
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "E2024")
    );
}

#[cfg(feature = "env-fixture")]
#[test]
fn compiled_argument_cases() {
    let scratch = Scratch::new("native");
    inputs::cases(|source, args, expected| {
        let exe = scratch
            .0
            .join(source.replace('/', "-") + std::env::consts::EXE_SUFFIX);
        if !exe.exists() {
            let built = build_file(&inputs::fixture(source), &exe);
            assert!(!built.has_errors(), "{source}: {:?}", built.diagnostics);
        }
        let output = std::process::Command::new(exe).args(args).output().unwrap();
        assert!(output.status.success(), "{source}: {output:?}");
        assert_eq!(output.stdout, expected.as_bytes(), "{source}: {args:?}");
    });
}

#[cfg(feature = "env-fixture")]
#[test]
fn fixture_rejects_ignored_results_invalid_transfers_and_contract_effects() {
    let scratch = Scratch::new("invalid");
    for (body, code) in [
        ("env.args()", "E2025"),
        ("env.count(42)", "E2005"),
        (
            "let args = env.empty_args()\n    let s = \"x\"\n    env.append(mut args, move s)",
            "E2004",
        ),
        (
            "var args = env.empty_args()\n    let s = \"x\"\n    env.append(mut args, move s)\n    print(s)",
            "E2001",
        ),
        (
            "var args = env.empty_args()\n    let s = \"x\"\n    env.append(args, move s)",
            "E2010",
        ),
    ] {
        scratch.reject(&format!("import std.env\n\nfn main():\n    {body}\n"), code);
    }
    for expr in [
        "env.args()",
        "env.empty_args()",
        "env.count(args)",
        "env.at(args, 0)",
        "env.append(mut args, move s)",
    ] {
        scratch.reject(
            &format!("import std.env\n\nfn f(mut args: Arguments, take s: string):\n    requires {expr}\n    print(1)\n\nfn main():\n    print(0)\n"),
            "E2013",
        );
    }
    let source = "import std.env\n\nfn main():\n    discard_result(env.args())\n    assert false\n";
    let path = scratch.0.join("analysis.yom");
    fs::write(&path, source).unwrap();
    let checked = check_file(&path);
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
    let editor = yom_driver::editor::analyze(source, source.len());
    assert!(editor.diagnostics.is_empty(), "{:?}", editor.diagnostics);
}
