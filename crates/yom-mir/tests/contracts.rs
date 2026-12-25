//! MIR lowering and interpreter tests for runtime contract checks
//! (P1.28/P1.29): preconditions before body effects, shared postcondition
//! checks on every return, evaluation order/once semantics and traps.

mod common;

use common::{fixture, verified_fixture, verified_source};
use yom_mir::{ExecutionOutcome, ExecutionResult, Interpreter, TrapKind};

fn run_main(source: &str) -> ExecutionResult {
    Interpreter::new().run_main(&verified_source(source))
}

fn assert_exited(result: &ExecutionResult, expected_stdout: &str, expected_code: u8) {
    assert_eq!(result.stdout, expected_stdout);
    assert_eq!(
        result.outcome,
        ExecutionOutcome::Exited {
            code: expected_code
        }
    );
}

fn assert_trapped_at(
    source: &str,
    kind: TrapKind,
    expected_stdout: &str,
    expected_span_text: &str,
) -> ExecutionResult {
    let result = run_main(source);
    assert_eq!(result.stdout, expected_stdout, "stdout mismatch");
    match &result.outcome {
        ExecutionOutcome::Trapped {
            kind: found,
            span: Some(span),
        } => {
            assert_eq!(*found, kind, "trap kind mismatch");
            let text = &source[span.start()..span.end()];
            assert_eq!(text, expected_span_text, "trap span text mismatch");
        }
        other => panic!("expected trap {kind:?}, got {other:?}"),
    }
    result
}

#[test]
fn valid_contract_fixtures_execute_in_the_interpreter() {
    let pre = verified_fixture("valid/contract_preconditions.yom");
    let result = Interpreter::new().run_main(&pre);
    assert_exited(&result, "7\n5\n2\n", 0);

    let post = verified_fixture("valid/contract_postconditions.yom");
    let result = Interpreter::new().run_main(&post);
    assert_exited(&result, "7\neval\n5\n0\n10\n4\n", 0);
}

#[test]
fn precondition_failure_stops_before_body_and_uses_clause_span() {
    let source = fixture("invalid/contract_precondition_fail.yom");
    let verified = verified_fixture("invalid/contract_precondition_fail.yom");
    let result = Interpreter::new().run_main(&verified);
    assert_eq!(result.stdout, "before\n");
    match &result.outcome {
        ExecutionOutcome::Trapped {
            kind: TrapKind::PreconditionFailed,
            span: Some(span),
        } => {
            assert_eq!(
                &source[span.start()..span.end()],
                "requires amount <= balance"
            );
        }
        other => panic!("expected precondition trap, got {other:?}"),
    }
}

#[test]
fn precondition_clauses_run_in_order_and_first_false_short_circuits() {
    let source = concat!(
        "fn f(x: int):\n",
        "    requires x > 0\n",
        "    requires 10 / x > 0\n",
        "    print(\"body\")\n",
        "\n",
        "fn main():\n",
        "    print(\"call\")\n",
        "    f(0)\n",
    );
    let result = assert_trapped_at(
        source,
        TrapKind::PreconditionFailed,
        "call\n",
        "requires x > 0",
    );
    assert!(matches!(
        result.outcome,
        ExecutionOutcome::Trapped {
            kind: TrapKind::PreconditionFailed,
            ..
        }
    ));

    let second_source = concat!(
        "fn f(x: int):\n",
        "    requires x > 0\n",
        "    requires x < 5\n",
        "    print(\"body\")\n",
        "\n",
        "fn main():\n",
        "    f(7)\n",
    );
    assert_trapped_at(
        second_source,
        TrapKind::PreconditionFailed,
        "",
        "requires x < 5",
    );

    // When the first clause is false, a later clause that would trap is never
    // evaluated; the failure is the first clause, not division by zero.
    let short_circuit = concat!(
        "fn f():\n",
        "    requires false\n",
        "    requires 1 / 0 == 0\n",
        "    print(\"body\")\n",
        "\n",
        "fn main():\n",
        "    f()\n",
    );
    assert_trapped_at(
        short_circuit,
        TrapKind::PreconditionFailed,
        "",
        "requires false",
    );
}

#[test]
fn argument_effects_happen_before_preconditions_and_body_does_not_run() {
    let source = concat!(
        "fn side() -> int:\n",
        "    print(\"arg\")\n",
        "    return 0\n",
        "\n",
        "fn f(x: int):\n",
        "    requires x > 0\n",
        "    print(\"body\")\n",
        "\n",
        "fn main():\n",
        "    f(side())\n",
    );
    assert_trapped_at(
        source,
        TrapKind::PreconditionFailed,
        "arg\n",
        "requires x > 0",
    );
}

#[test]
fn evaluation_trap_inside_precondition_keeps_its_own_category_and_span() {
    let source = concat!(
        "fn f(x: int):\n",
        "    requires 1 / x > 0\n",
        "    print(\"body\")\n",
        "\n",
        "fn main():\n",
        "    f(0)\n",
    );
    assert_trapped_at(source, TrapKind::DivideByZero, "", "1 / x");
}

#[test]
fn postcondition_failure_runs_after_body_and_before_caller_continuation() {
    let source = fixture("invalid/contract_postcondition_fail.yom");
    let verified = verified_fixture("invalid/contract_postcondition_fail.yom");
    let result = Interpreter::new().run_main(&verified);
    assert_eq!(result.stdout, "start\n");
    match &result.outcome {
        ExecutionOutcome::Trapped {
            kind: TrapKind::PostconditionFailed,
            span: Some(span),
        } => {
            assert_eq!(&source[span.start()..span.end()], "ensures result > 100");
        }
        other => panic!("expected postcondition trap, got {other:?}"),
    }
}

#[test]
fn ensures_clauses_run_in_order_and_first_false_short_circuits() {
    let source = concat!(
        "fn f() -> int:\n",
        "    ensures false\n",
        "    ensures 1 / 0 == 0\n",
        "    return 1\n",
        "\n",
        "fn main():\n",
        "    print(\"before\")\n",
        "    print(f())\n",
        "    print(\"after\")\n",
    );
    assert_trapped_at(
        source,
        TrapKind::PostconditionFailed,
        "before\n",
        "ensures false",
    );
}

#[test]
fn return_expression_is_evaluated_once_before_ensures() {
    let source = concat!(
        "fn five() -> int:\n",
        "    print(\"eval\")\n",
        "    return 5\n",
        "\n",
        "fn f() -> int:\n",
        "    ensures result == 5\n",
        "    ensures result > 0\n",
        "    return five()\n",
        "\n",
        "fn main():\n",
        "    print(f())\n",
    );
    assert_exited(&run_main(source), "eval\n5\n", 0);
}

#[test]
fn ensures_run_once_on_every_early_return_and_implicit_void_returns() {
    let source = concat!(
        "fn clamp(value: int, low: int, high: int) -> int:\n",
        "    ensures result >= low\n",
        "    ensures result <= high\n",
        "    if value < low:\n",
        "        return low\n",
        "    if value > high:\n",
        "        return high\n",
        "    return value\n",
        "\n",
        "fn explicit_void(x: int):\n",
        "    ensures x > 0\n",
        "    return\n",
        "\n",
        "fn implicit_void(x: int):\n",
        "    ensures x > 0\n",
        "    let copy = x\n",
        "\n",
        "fn clauses_only(x: int):\n",
        "    ensures x > 0\n",
        "\n",
        "fn main():\n",
        "    print(clamp(-3, 0, 10))\n",
        "    clamp(20, 0, 10)\n",
        "    explicit_void(1)\n",
        "    implicit_void(2)\n",
        "    clauses_only(3)\n",
    );
    assert_exited(&run_main(source), "0\n", 0);

    let failing_implicit = concat!(
        "fn implicit_void(x: int):\n",
        "    ensures x > 0\n",
        "    let copy = x\n",
        "\n",
        "fn main():\n",
        "    implicit_void(0)\n",
    );
    assert_trapped_at(
        failing_implicit,
        TrapKind::PostconditionFailed,
        "",
        "ensures x > 0",
    );

    let failing_explicit = concat!(
        "fn explicit_void(x: int):\n",
        "    ensures x > 0\n",
        "    return\n",
        "\n",
        "fn main():\n",
        "    print(\"call\")\n",
        "    explicit_void(0)\n",
    );
    assert_trapped_at(
        failing_explicit,
        TrapKind::PostconditionFailed,
        "call\n",
        "ensures x > 0",
    );

    let failing_clauses_only = concat!(
        "fn clauses_only(x: int):\n",
        "    ensures x > 0\n",
        "\n",
        "fn main():\n",
        "    clauses_only(0)\n",
    );
    assert_trapped_at(
        failing_clauses_only,
        TrapKind::PostconditionFailed,
        "",
        "ensures x > 0",
    );
}

#[test]
fn postcondition_failure_occurs_after_body_effects() {
    let source = concat!(
        "fn f() -> int:\n",
        "    ensures result > 100\n",
        "    print(\"body\")\n",
        "    return 5\n",
        "\n",
        "fn main():\n",
        "    print(\"before\")\n",
        "    print(f())\n",
        "    print(\"after\")\n",
    );
    assert_trapped_at(
        source,
        TrapKind::PostconditionFailed,
        "before\nbody\n",
        "ensures result > 100",
    );
}

#[test]
fn return_expression_trap_skips_postconditions() {
    let source = concat!(
        "fn f() -> int:\n",
        "    ensures false\n",
        "    return 1 / 0\n",
        "\n",
        "fn main():\n",
        "    print(f())\n",
    );
    assert_trapped_at(source, TrapKind::DivideByZero, "", "1 / 0");
}
