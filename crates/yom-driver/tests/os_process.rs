//! Analysis and failed builds must never launch a program.

use std::fs;
use yom_driver::{build_file, check_file, editor};

#[test]
fn process_private_names_types_moves_and_contracts_are_checked() {
    let reject = |body: &str, code: &str| {
        let source = format!("import std.process\nimport std.env\n\n{body}\n");
        let facts = editor::analyze(&source, 0);
        assert!(
            facts.diagnostics.iter().any(|d| d.code.as_str() == code),
            "{source}: expected {code}, got {:?}",
            facts.diagnostics
        );
    };
    for name in ["run", "stdout", "stderr", "status"] {
        reject(&format!("fn main():\n    __process_{name}()"), "E2002");
    }
    reject(
        "fn main():\n    discard_result(process.run(1, env.empty_args()))",
        "E2005",
    );
    reject(
        "fn release(take output: ProcessOutput):\n    print(1)\n\nfn f(take output: ProcessOutput):\n    release(move output)\n    print(buffer_len(process.stdout(output)))\n\nfn main():\n    print(0)",
        "E2001",
    );
    for call in [
        "run(path, args)",
        "stdout(out)",
        "stderr(out)",
        "status(out)",
    ] {
        reject(
            &format!(
                "fn f(path: string, args: Arguments, out: ProcessOutput):\n    requires process.{call}\n    print(1)\n\nfn main():\n    print(0)"
            ),
            "E2013",
        );
    }
}

#[test]
fn process_run_is_inert_until_execution() {
    let dir = std::env::temp_dir().join(format!("yom-inert-{}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let marker = dir.join("ran.txt");
    let child = dir.join("child.yom");
    let exe = dir.join(format!("child{}", std::env::consts::EXE_SUFFIX));
    let text = format!(
        "import std.fs\nfn main():\n    match fs.write_text(\"{}\", \"ran\"):\n        case Result.Ok:\n            print(1)\n        case Result.Err(error):\n            assert false\n",
        marker.to_string_lossy().replace('\\', "/")
    );
    fs::write(&child, text).unwrap();
    let built = build_file(&child, &exe);
    assert!(!built.has_errors(), "{:?}", built.diagnostics);
    let source = dir.join("parent.yom");
    let call = format!(
        "import std.env\nimport std.process\nfn main():\n    let args = env.empty_args()\n    let result_value = process.run(\"{}\", args)\n",
        exe.to_string_lossy().replace('\\', "/")
    );
    let handled = format!(
        "{call}    match result_value:\n        case Result.Ok(output):\n            print(1)\n        case Result.Err(error):\n            print(0)\n"
    );
    fs::write(&source, &handled).unwrap();
    let checked = check_file(&source);
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
    let facts = editor::analyze(&handled, handled.len());
    assert!(facts.diagnostics.is_empty(), "{:?}", facts.diagnostics);
    fs::write(&source, call.replace("let result_value = ", "")).unwrap();
    let failed = build_file(&source, &dir.join("invalid.exe"));
    assert!(
        failed
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "E2025")
    );
    assert!(failed.artifact.is_none() && !marker.exists());
    assert!(
        std::process::Command::new(&exe)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert_eq!(fs::read_to_string(marker).unwrap(), "ran");
    fs::remove_dir_all(dir).unwrap();
}
