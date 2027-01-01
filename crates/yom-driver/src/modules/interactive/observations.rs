//! F05-04A length observation provenance through the driver
//! pipeline: a defining module's clauses keep their meaning and
//! spans when called from an importing entry module, on both
//! backends, and a wrong result traps at the defining clause.

use super::*;
use yom_mir::{ExecutionOutcome, Interpreter};

fn write_project(root: &TempDir, library: &str, main: &str) -> PathBuf {
    for dir in ["relay/src", "app/src"] {
        fs::create_dir_all(root.join(dir)).expect("project dirs create");
    }
    let manifest = |name: &str, extra: &str| {
        format!(
            "schema_version = 1\n\n[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nentry = \"src/lib.yom\"\n{extra}"
        )
    };
    root.write("relay/yom.toml", &manifest("relay", ""));
    root.write("relay/src/lib.yom", library);
    root.write(
        "app/yom.toml",
        &manifest("app", "\n[dependencies]\nrelay = { path = \"../relay\" }\n"),
    );
    root.write("app/src/lib.yom", main)
}

const RELAY_LIB: &str = concat!(
    "pub fn measure(b: buffer) -> int:\n",
    "    ensures result == buffer_len(b)\n",
    "    return buffer_len(b)\n",
    "pub fn text_len(s: string) -> int:\n",
    "    ensures old(string_len(s)) == result\n",
    "    return string_len(s)\n",
);

const RELAY_MAIN: &str = concat!(
    "import relay\n",
    "\n",
    "fn main():\n",
    "    var empty = buffer_new()\n",
    "    print(relay.measure(empty))\n",
    "    var bytes = buffer_new()\n",
    "    buffer_push(bytes, 0)\n",
    "    buffer_push(bytes, 255)\n",
    "    print(relay.measure(bytes))\n",
    "    let text = \"é\\0\"\n",
    "    print(relay.text_len(text))\n",
);

#[test]
fn observation_two_module_lengths_both_backends() {
    let root = TempDir::new("observation-two-modules");
    let app = write_project(&root, RELAY_LIB, RELAY_MAIN);
    let (_, verified) = analyze_ok(&app);
    let native = build_native_program("observation-two-modules", &app);
    assert_both_backends(
        "observation-two-modules",
        &verified,
        &native,
        b"",
        "0\n2\n3\n",
    );
}

#[test]
fn observation_two_module_wrong_result_traps_at_defining_clause() {
    let wrong_lib = RELAY_LIB.replacen(
        "    return buffer_len(b)\n",
        "    return buffer_len(b) + 1\n",
        1,
    );
    let line = wrong_lib
        .lines()
        .position(|text| text.contains("ensures result == buffer_len(b)"))
        .expect("defining clause present")
        + 1;
    let root = TempDir::new("observation-two-module-trap");
    let app = write_project(&root, &wrong_lib, RELAY_MAIN);
    let (sources, verified) = analyze_ok(&app);

    let interpreted = Interpreter::new().run_main(&verified);
    assert_eq!(interpreted.stdout, "", "interpreter stdout");
    match interpreted.outcome {
        ExecutionOutcome::Trapped { kind, span } => {
            assert_eq!(kind, yom_mir::TrapKind::PostconditionFailed);
            let span = span.expect("trap span");
            let file = sources.file(span.file()).expect("span file");
            assert_eq!(
                file.line_column(span.start()),
                yom_source::LineColumn::new(line, 5)
            );
        }
        other => panic!("expected postcondition trap, got {other:?}"),
    }

    let native = build_native_program("observation-two-module-trap", &app);
    let output = native.run_with_input(b"");
    assert!(
        output.status.code() != Some(0),
        "native should abort: {output:?}"
    );
    assert_eq!(
        String::from_utf8_lossy(&output.stdout),
        "",
        "native stdout"
    );
    let stderr = String::from_utf8_lossy(&output.stderr);
    let first = stderr.lines().next().unwrap_or("");
    assert!(
        first.contains("postcondition failed")
            && first.contains(&format!("line {line}, column 5")),
        "native fatal line {first:?} should name the defining clause at line {line}"
    );
}

#[test]
fn observation_public_example_both_backends() {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples/contract_lengths.yom");
    let (_, verified) = analyze_ok(&path);
    let native = build_native_program("observation-example", &path);
    assert_both_backends(
        "observation-example",
        &verified,
        &native,
        b"",
        "0\n2\n3\n3\n3\n3\n",
    );
}
