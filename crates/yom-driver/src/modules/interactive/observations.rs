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

const PACKET_LIB: &str = concat!(
    "pub struct Packet:\n",
    "    text: string\n",
    "\n",
    "pub fn measure(p: Packet) -> int:\n",
    "    ensures old(string_len(p.text)) == result\n",
    "    return string_len(p.text)\n",
);

const PACKET_MAIN: &str = concat!(
    "import relay\n",
    "fn main():\n",
    "    let packet = relay.Packet { text: \"é\\0\" }\n",
    "    print(relay.measure(packet))\n",
);

#[test]
fn observation_int04_packet_length_both_backends() {
    let label = "observation-int04-packet";
    let root = TempDir::new(label);
    let app = write_project(&root, PACKET_LIB, PACKET_MAIN);
    let (_, verified) = analyze_ok(&app);
    let native = build_native_program(label, &app);
    assert_both_backends(label, &verified, &native, b"", "3\n");
}

#[test]
fn observation_int04_packet_wrong_result_traps_at_exporter() {
    let label = "observation-int04-packet-trap";
    let root = TempDir::new(label);
    let wrong = PACKET_LIB.replace("return string_len(p.text)", "return 2");
    let app = write_project(&root, &wrong, PACKET_MAIN);
    let (sources, verified) = analyze_ok(&app);
    let interpreted = Interpreter::new().run_main(&verified);
    assert_eq!(interpreted.stdout, "");
    match interpreted.outcome {
        ExecutionOutcome::Trapped { kind, span } => {
            assert_eq!(kind, yom_mir::TrapKind::PostconditionFailed);
            let span = span.expect("trap span");
            let file = sources.file(span.file()).expect("span file");
            assert!(
                file.name()
                    .replace('\\', "/")
                    .ends_with("relay/src/lib.yom")
            );
            assert_eq!(file.text(), wrong);
            assert_eq!(
                file.line_column(span.start()),
                yom_source::LineColumn::new(5, 5)
            );
        }
        other => panic!("expected postcondition trap, got {other:?}"),
    }

    let native = build_native_program(label, &app);
    let output = native.run_with_input(b"");
    assert!(!output.status.success(), "native should abort: {output:?}");
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    let first = stderr.lines().next().unwrap_or("");
    assert!(
        first.contains("postcondition failed") && first.ends_with("at line 5, column 5"),
        "expected exporter clause, got {first:?}"
    );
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
    assert_eq!(String::from_utf8_lossy(&output.stdout), "", "native stdout");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let first = stderr.lines().next().unwrap_or("");
    assert!(
        first.contains("postcondition failed") && first.contains(&format!("line {line}, column 5")),
        "native fatal line {first:?} should name the defining clause at line {line}"
    );
}

const FORWARD_LIB: &str = concat!(
    "pub fn forward[T](take value: Result[T, int]) -> Result[T, int]:\n",
    "    return value\n",
);

const FORWARD_MAIN: &str = concat!(
    "import relay\n",
    "\n",
    "fn run(mut b: buffer, fail: bool) -> Result[int, int]:\n",
    "    ensures Result.Ok: old(buffer_len(b)) == 2 and buffer_len(b) == 3\n",
    "    ensures Result.Err: buffer_len(b) == 2\n",
    "    if fail:\n",
    "        var failed: Result[int, int] = Result.Err(7)\n",
    "        return relay.forward(move failed)\n",
    "    buffer_push(b, 65)\n",
    "    var succeeded: Result[int, int] = Result.Ok(buffer_len(b))\n",
    "    return relay.forward(move succeeded)\n",
    "fn filled() -> buffer:\n",
    "    var bytes = buffer_new()\n",
    "    buffer_push(bytes, 0)\n",
    "    buffer_push(bytes, 255)\n",
    "    return bytes\n",
    "fn main():\n",
    "    var ok_bytes = filled()\n",
    "    match run(mut ok_bytes, false):\n",
    "        case Result.Ok(value):\n",
    "            print(value)\n",
    "        case Result.Err(error):\n",
    "            print(0 - error)\n",
    "    var err_bytes = filled()\n",
    "    match run(mut err_bytes, true):\n",
    "        case Result.Ok(value):\n",
    "            print(value)\n",
    "        case Result.Err(error):\n",
    "            print(0 - error)\n",
);

#[test]
fn observation_generic_forwarding_guarded_both_backends() {
    // 05d: Ok and Err forwarded through the imported generic
    // helper into an ordinary guarded wrapper; each inactive
    // clause's predicate is false on the other path and is
    // skipped without inspecting the buffer.
    let root = TempDir::new("observation-generic-forwarding");
    let app = write_project(&root, FORWARD_LIB, FORWARD_MAIN);
    let (_, verified) = analyze_ok(&app);
    let native = build_native_program("observation-generic-forwarding", &app);
    assert_both_backends(
        "observation-generic-forwarding",
        &verified,
        &native,
        b"",
        "3\n-7\n",
    );
}

#[test]
fn observation_generic_forwarding_active_failure_traps_at_clause() {
    let wrong_main = FORWARD_MAIN.replacen("buffer_len(b) == 3", "buffer_len(b) == 4", 1);
    let line = wrong_main
        .lines()
        .position(|text| text.contains("ensures Result.Ok:"))
        .expect("guarded clause present")
        + 1;
    let root = TempDir::new("observation-generic-forwarding-trap");
    let app = write_project(&root, FORWARD_LIB, &wrong_main);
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

    let native = build_native_program("observation-generic-forwarding-trap", &app);
    let output = native.run_with_input(b"");
    assert!(
        output.status.code() != Some(0),
        "native should abort: {output:?}"
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "", "native stdout");
    let stderr = String::from_utf8_lossy(&output.stderr);
    let first = stderr.lines().next().unwrap_or("");
    assert!(
        first.contains("postcondition failed") && first.contains(&format!("line {line}, column 5")),
        "native fatal line {first:?} should name the guarded clause at line {line}"
    );
}

#[test]
fn observation_public_example_both_backends() {
    let path =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../examples/contract_lengths.yom");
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
