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
fn check_editor_and_failed_build_have_no_host_effects() {
    let scratch = Scratch::new("no-effects");
    let target = scratch.0.join("must-not-exist.txt");
    let target_text = target.to_string_lossy().replace('\\', "/");
    let source = format!(
        "import std.env\nimport std.fs\n\nfn main():\n\
         \x20   match env.get(\"YOM_NO_EFFECT\"):\n\
         \x20       case Result.Ok(setting):\n\
         \x20           match setting:\n\
         \x20               case Option.Some(value):\n\
         \x20                   print(value)\n\
         \x20               case Option.None:\n\
         \x20                   print(\"absent\")\n\
         \x20       case Result.Err(error):\n\
         \x20           print(\"error\")\n\
         \x20   match fs.write_text(\"{target_text}\", \"should not write\"):\n\
         \x20       case Result.Ok():\n\
         \x20           print(\"wrote\")\n\
         \x20       case Result.Err(error):\n\
         \x20           print(\"failed\")\n"
    );
    let path = scratch.0.join("no_effects.yom");
    fs::write(&path, &source).unwrap();
    let checked = check_file(&path);
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
    assert!(!target.exists(), "check must not create the target file");
    let analyzed = yom_driver::editor::analyze(&source, source.len());
    assert!(
        analyzed.diagnostics.is_empty(),
        "{:?}",
        analyzed.diagnostics
    );
    assert!(
        !target.exists(),
        "editor analysis must not create the target file"
    );

    let failed_source =
        format!("import std.fs\n\nfn main():\n    fs.write_text(\"{target_text}\", \"x\")\n");
    let failed_path = scratch.0.join("failed.yom");
    fs::write(&failed_path, failed_source).unwrap();
    let output = scratch.0.join("failed-artifact.exe");
    let failed = build_file(&failed_path, &output);
    assert!(
        failed
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code.as_str() == "E2025"),
        "{:?}",
        failed.diagnostics
    );
    assert!(failed.artifact.is_none());
    assert!(!output.exists(), "failed build must not create an artifact");
    assert!(!target.exists(), "failed build must not run fs.write_text");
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

#[test]
fn env_rejects_ignored_results_invalid_transfers_and_contract_effects() {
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
    mod contracts {
        include!("fixtures/os_env/contracts.rs");
    }
    contracts::exclusions("env.", |body, code| {
        scratch.reject(
            &format!("import std.env\n\n{body}\nfn main():\n    print(0)\n"),
            code,
        );
    });
    let source = "import std.env\n\nfn main():\n    discard_result(env.args())\n    assert false\n";
    let path = scratch.0.join("analysis.yom");
    fs::write(&path, source).unwrap();
    let checked = check_file(&path);
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
    let editor = yom_driver::editor::analyze(source, source.len());
    assert!(editor.diagnostics.is_empty(), "{:?}", editor.diagnostics);
}
