use super::analyze_path;
use std::path::Path;
use std::process::Command;
use yom_mir::{ExecutionOutcome, Interpreter};

#[test]
fn ex01_hello_and_restock_parity() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples");
    let dir = std::env::temp_dir().join(format!("yom-ex01-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    for (name, args, expected) in [
        ("hello.yom", &[][..], "Yom\nYom\nYom\n"),
        (
            "restock/main.yom",
            &["12", "Green tea", "5"][..],
            "Green tea: order 7\n",
        ),
    ] {
        let source = root.join(name);
        let analysis = analyze_path(&source);
        let verified = analysis
            .verified
            .unwrap_or_else(|| panic!("{:?}", analysis.diagnostics));
        let arguments = args
            .iter()
            .map(std::ffi::OsString::from)
            .collect::<Vec<_>>();
        let result = Interpreter::new().run_main_with_environment(&verified, &arguments, &[]);
        assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
        assert_eq!(result.stdout, expected);
        let exe = dir
            .join(source.file_stem().unwrap())
            .with_extension(std::env::consts::EXE_EXTENSION);
        let build = crate::build_file(&source, &exe);
        assert!(
            !build.internal && !build.has_errors(),
            "{:?}",
            build.diagnostics
        );
        let native = Command::new(exe)
            .current_dir(&dir)
            .args(args)
            .output()
            .unwrap();
        assert!(
            native.status.success() && native.stderr.is_empty(),
            "{native:?}"
        );
        assert_eq!(native.stdout, expected.as_bytes());
    }
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn ex01_single_file_tests_execute() {
    for name in [
        "hello.yom",
        "integer_conversions.yom",
        "binary_dimensions.yom",
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../examples")
            .join(name);
        let run = super::test_file(&path, None);
        assert!(
            !run.internal && !run.has_errors(),
            "{name}: {:?}",
            run.diagnostics
        );
        let report = run.report.unwrap();
        assert!(
            report.all_passed() && report.passed == 1,
            "{name}: {report:?}"
        );
    }
}
