use std::{fs, process::Command};
use yom_mir::{ExecutionOutcome, Interpreter};

fn both(label: &str, source: &str, expected: &str) {
    let dir = std::env::temp_dir().join(format!("yom-f06-{label}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("case.yom");
    let root = dir.to_str().unwrap().replace('\\', "/");
    fs::write(
        &input,
        source
            .replace("dimensions.bin", &format!("{root}/dimensions.bin"))
            .replace("@root", &root),
    )
    .unwrap();
    let analysis = crate::pipeline::analyze_path(&input);
    let verified = analysis
        .verified
        .unwrap_or_else(|| panic!("{:?}", analysis.diagnostics));
    let result = Interpreter::new().run_main(&verified);
    assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
    assert_eq!(result.stdout, expected);
    fs::write(&input, source.replace("@root", &root)).unwrap();
    let exe = dir
        .join("check")
        .with_extension(std::env::consts::EXE_EXTENSION);
    let build = crate::build_file(&input, &exe);
    assert!(build.artifact.is_some(), "{:?}", build.diagnostics);
    let output = Command::new(exe).current_dir(&dir).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, expected.as_bytes());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn f06_dimensions() {
    both(
        "dimensions",
        include_str!("../../../../examples/binary_dimensions.yom"),
        "640\n480\n",
    );
}
