//! Reference MIR interpreter tests: arithmetic, control flow, calls, printing,
//! traps, limits, tests and exit codes.

mod common;

use common::{fixture, verified_fixture, verified_source};
use yom_mir::{ExecutionOutcome, ExecutionResult, Interpreter, TrapKind};

fn run_main(source: &str) -> ExecutionResult {
    Interpreter::new().run_main(&verified_source(source))
}

fn assert_exited(result: &ExecutionResult, expected_stdout: &str, expected_code: u8) {
    assert_eq!(result.stdout, expected_stdout, "stdout mismatch");
    assert_eq!(
        result.outcome,
        ExecutionOutcome::Exited {
            code: expected_code
        },
        "outcome mismatch"
    );
}

fn assert_trapped(source: &str, kind: TrapKind, expected_stdout: &str) {
    let verified = verified_source(source);
    let result = Interpreter::new().run_main(&verified);
    assert_eq!(result.stdout, expected_stdout);
    match result.outcome {
        ExecutionOutcome::Trapped {
            kind: found,
            span: Some(span),
        } => {
            assert_eq!(found, kind);
            assert!(span.end() <= source.len());
            assert!(span.start() <= span.end());
        }
        other => panic!("expected trap {kind:?}, got {other:?}"),
    }
}

#[test]
fn valid_fixtures_execute_with_expected_output() {
    let factorial = verified_fixture("valid/factorial.yom");
    assert_exited(&Interpreter::new().run_main(&factorial), "120\n", 0);

    let hello = verified_fixture("valid/hello.yom");
    assert_exited(&Interpreter::new().run_main(&hello), "Yom\nYom\nYom\n", 0);

    let control = verified_fixture("valid/arith_control.yom");
    assert_exited(&Interpreter::new().run_main(&control), "", 0);

    let print_builtins = verified_fixture("valid/print_builtins.yom");
    assert_exited(
        &Interpreter::new().run_main(&print_builtins),
        "text\ntrue\nfalse\n42\n-7\n-128\n18446744073709551615\n1.5\n",
        0,
    );
}

#[test]
fn arithmetic_comparisons_logic_and_string_equality_execute() {
    let result = run_main(concat!(
        "fn main():\n",
        "    print(1 + 2 * 3)\n",
        "    print((10 - 4) / 2)\n",
        "    print(17 % 5)\n",
        "    print(-(-5))\n",
        "    let a: u8 = 250\n",
        "    let b: u8 = 5\n",
        "    print(a + b)\n",
        "    let c: i8 = -7\n",
        "    print(-c)\n",
        "    print(1.5 + 2.25)\n",
        "    print(not false)\n",
        "    print(\"a\" == \"a\")\n",
        "    print(\"a\" != \"b\")\n",
        "    print(3 < 4)\n",
        "    print(3 >= 4)\n",
    ));
    assert_exited(
        &result,
        "7\n3\n2\n5\n255\n7\n3.75\ntrue\ntrue\ntrue\ntrue\nfalse\n",
        0,
    );
}

#[test]
fn short_circuit_operators_skip_right_hand_side_effects() {
    let source = concat!(
        "fn bump() -> bool:\n",
        "    print(\"bump\")\n",
        "    return true\n",
        "\n",
        "fn main():\n",
        "    let a = false and bump()\n",
        "    let b = true or bump()\n",
        "    let c = true and bump()\n",
        "    print(a)\n",
        "    print(b)\n",
        "    print(c)\n",
    );
    assert_exited(&run_main(source), "bump\nfalse\ntrue\ntrue\n", 0);
}

#[test]
fn calls_evaluate_arguments_left_to_right_and_support_recursion() {
    let source = concat!(
        "fn show(n: int) -> int:\n",
        "    print(n)\n",
        "    return n\n",
        "\n",
        "fn sum(a: int, b: int) -> int:\n",
        "    return a + b\n",
        "\n",
        "fn main():\n",
        "    let value = sum(show(1), show(2))\n",
        "    print(value)\n",
    );
    assert_exited(&run_main(source), "1\n2\n3\n", 0);
}

#[test]
fn string_and_void_function_parameters_work() {
    let source = concat!(
        "fn greet(name: string):\n",
        "    print(name)\n",
        "\n",
        "fn main():\n",
        "    greet(\"Yom\")\n",
        "    greet(\"Lang\")\n",
    );
    assert_exited(&run_main(source), "Yom\nLang\n", 0);
}

#[test]
fn runtime_division_and_overflow_traps_report_kinds_and_spans() {
    let div_zero = fixture("invalid/div_zero.yom");
    assert_trapped(&div_zero, TrapKind::DivideByZero, "");

    let overflow = fixture("invalid/overflow_runtime.yom");
    assert_trapped(&overflow, TrapKind::Overflow, "");

    assert_trapped(
        "fn main():\n    let x: i8 = -128\n    let y = -x\n    print(y)\n",
        TrapKind::Overflow,
        "",
    );
    assert_trapped(
        "fn main():\n    let x: i8 = -128\n    let y: i8 = -1\n    let z = x / y\n    print(z)\n",
        TrapKind::Overflow,
        "",
    );
    assert_trapped(
        "fn main():\n    let x: u8 = 0\n    let y: u8 = 1\n    let z = x - y\n    print(z)\n",
        TrapKind::Overflow,
        "",
    );
    assert_trapped(
        "fn main():\n    let x = 1.5\n    let y = 0.0\n    let z = x / y\n    print(z)\n",
        TrapKind::DivideByZero,
        "",
    );
    assert_trapped(
        "fn main():\n    print(\"before\")\n    assert false\n    print(\"after\")\n",
        TrapKind::AssertionFailed,
        "before\n",
    );
}

#[test]
fn failing_test_reports_assertion_trap_and_span() {
    let source = fixture("valid/tests.yom");
    let verified = verified_source(&source);
    let interpreter = Interpreter::new();

    let passed = interpreter.run_test(&verified, 0);
    assert_exited(&passed, "", 0);
    let failed = interpreter.run_test(&verified, 1);
    match failed.outcome {
        ExecutionOutcome::Trapped {
            kind: TrapKind::AssertionFailed,
            span: Some(span),
        } => {
            let text = &source[span.start()..span.end()];
            assert!(
                text.contains("assert add(2, 2) == 5"),
                "unexpected assertion span text: {text:?}"
            );
        }
        other => panic!("expected assertion trap, got {other:?}"),
    }
    assert_exited(&interpreter.run_test(&verified, 2), "", 0);
    assert_exited(&interpreter.run_test(&verified, 3), "", 0);

    let missing = interpreter.run_test(&verified, 99);
    assert!(matches!(missing.outcome, ExecutionOutcome::InvalidEntry(_)));
}

#[test]
fn float_printing_uses_canonical_g_format() {
    assert_exited(
        &run_main(concat!(
            "fn main():\n",
            "    print(1000000.0)\n",
            "    print(1.23456789)\n",
            "    let f: f32 = 1.23456789\n",
            "    print(f)\n",
            "    print(0.0001)\n",
            "    print(0.00001)\n",
            "    print(123456.0)\n",
            "    print(1234567.0)\n",
            "    print(-1.23456789)\n",
            "    print(-0.000012345678)\n",
        )),
        concat!(
            "1e+06\n",
            "1.23457\n",
            "1.23457\n",
            "0.0001\n",
            "1e-05\n",
            "123456\n",
            "1.23457e+06\n",
            "-1.23457\n",
            "-1.23457e-05\n",
        ),
        0,
    );
}

#[test]
fn main_exit_code_is_the_low_eight_bits_of_int_result() {
    assert_exited(&run_main("fn main() -> int:\n    return 0\n"), "", 0);
    assert_exited(&run_main("fn main() -> int:\n    return 42\n"), "", 42);
    assert_exited(&run_main("fn main() -> int:\n    return 257\n"), "", 1);
    assert_exited(&run_main("fn main() -> int:\n    return -1\n"), "", 255);
}

#[test]
fn missing_main_and_bad_test_indices_are_invalid_entries() {
    let no_main = verified_source("fn helper() -> int:\n    return 1\n");
    let result = Interpreter::new().run_main(&no_main);
    assert!(matches!(result.outcome, ExecutionOutcome::InvalidEntry(_)));
    assert!(result.stdout.is_empty());

    let empty = verified_source("");
    let result = Interpreter::new().run_test(&empty, 0);
    assert!(matches!(result.outcome, ExecutionOutcome::InvalidEntry(_)));
}

#[test]
fn step_and_recursion_limits_stop_runaway_programs() {
    let infinite_loop = verified_source(concat!(
        "fn main():\n",
        "    while true:\n",
        "        let x = 1\n",
    ));
    let result = Interpreter::with_limits(50, 16).run_main(&infinite_loop);
    assert_eq!(
        result.outcome,
        ExecutionOutcome::StepLimitExceeded { limit: 50 }
    );

    let infinite_recursion = verified_source(concat!(
        "fn recurse(n: int) -> int:\n",
        "    return recurse(n)\n",
        "\n",
        "fn main():\n",
        "    let x = recurse(0)\n",
    ));
    let result = Interpreter::with_limits(100_000, 8).run_main(&infinite_recursion);
    assert_eq!(
        result.outcome,
        ExecutionOutcome::RecursionLimitExceeded { limit: 8 }
    );
}

#[test]
fn nested_calls_inside_control_flow_execute_in_order() {
    let source = concat!(
        "fn classify(n: int) -> int:\n",
        "    if n < 0:\n",
        "        return -1\n",
        "    else:\n",
        "        if n == 0:\n",
        "            return 0\n",
        "        else:\n",
        "            return 1\n",
        "\n",
        "fn main():\n",
        "    print(classify(-5))\n",
        "    print(classify(0))\n",
        "    print(classify(5))\n",
    );
    assert_exited(&run_main(source), "-1\n0\n1\n", 0);
}
