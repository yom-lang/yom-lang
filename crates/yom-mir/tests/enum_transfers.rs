//! P3.39 production fresh-enum transfers: a just-produced Copy enum
//! (literal or function call) moves single-owner into the `match` and
//! `?` shells, the return slot, and aggregate stores, with no extra
//! `Copy`. Named locals, borrowed field/index projections and explicit
//! `clone(...)` results keep the copying path at every site; non-Copy
//! values keep ordinary move semantics. No experiment switch is set.

mod common;

use common::lower_source;
use yom_mir::{
    InstructionKind, LocalId, MirFunction, MirModule, Operand, TerminatorKind, verify_module,
};

const PRELUDE: &str = concat!(
    "enum Choice:\n",
    "    Num(int)\n",
    "    None\n",
    "enum Label:\n",
    "    Text(string)\n",
    "    Blank\n",
    "struct Holder:\n",
    "    choice: Choice\n",
    "struct LabelHolder:\n",
    "    label: Label\n",
    "struct ResultHolder:\n",
    "    outcome: Result[int, int]\n",
    "fn make_choice() -> Choice:\n",
    "    return Choice.Num(1)\n",
    "fn make_label() -> Label:\n",
    "    return Label.Text(\"x\")\n",
    "fn make_result() -> Result[int, int]:\n",
    "    return Result.Ok(1)\n",
    "fn make_label_result() -> Result[int, string]:\n",
    "    return Result.Ok(1)\n",
);

#[derive(Clone, Copy)]
struct FlowCase {
    params: &'static str,
    setup: &'static str,
    expr: &'static str,
    transferred: bool,
    source: &'static str,
}

/// Copy-enum producer forms exercised at the `match`, return and store
/// sites. Arrays cannot hold enums, so the borrowed-index form reaches
/// the enum through a struct element (`items[0].choice`).
const CHOICE_CASES: [FlowCase; 6] = [
    FlowCase {
        params: "",
        setup: "",
        expr: "Choice.Num(1)",
        transferred: true,
        source: "enum",
    },
    FlowCase {
        params: "",
        setup: "",
        expr: "make_choice()",
        transferred: true,
        source: "call",
    },
    FlowCase {
        params: "",
        setup: "    let named = Choice.Num(1)\n",
        expr: "named",
        transferred: false,
        source: "named",
    },
    FlowCase {
        params: "holder: Holder",
        setup: "",
        expr: "holder.choice",
        transferred: false,
        source: "field",
    },
    FlowCase {
        params: "items: [Holder; 1]",
        setup: "",
        expr: "items[0].choice",
        transferred: false,
        source: "field",
    },
    FlowCase {
        params: "",
        setup: "    let named = Choice.Num(1)\n",
        expr: "clone(named)",
        transferred: false,
        source: "clone",
    },
];

fn lowered(source: &str) -> MirModule {
    let module = lower_source(source);
    assert!(
        verify_module(&module).is_ok(),
        "{:?}",
        verify_module(&module).err()
    );
    module
}

fn target(module: &MirModule) -> &MirFunction {
    module
        .functions
        .iter()
        .find(|function| function.name == "target")
        .expect("target function exists")
}

fn local_named(function: &MirFunction, name: &str) -> LocalId {
    function
        .locals
        .iter()
        .position(|local| local.name == name)
        .map(LocalId::from_index)
        .unwrap_or_else(|| panic!("local `{name}` exists"))
}

fn has_local_named(function: &MirFunction, name: &str) -> bool {
    function.locals.iter().any(|local| local.name == name)
}

/// The single `Copy`/`Move` into `dest`; returns `(is_move, source)`.
fn flow_into(function: &MirFunction, dest: LocalId) -> Vec<(bool, LocalId)> {
    let mut flows = Vec::new();
    for block in &function.blocks {
        for instruction in &block.instructions {
            match &instruction.kind {
                InstructionKind::Copy {
                    dest: found,
                    source: Operand::Local(source),
                } if *found == dest => flows.push((false, *source)),
                InstructionKind::Move {
                    dest: found,
                    source,
                } if *found == dest => {
                    flows.push((true, *source));
                }
                _ => {}
            }
        }
    }
    flows
}

fn shell_flow(function: &MirFunction, shell_name: &str) -> (bool, LocalId) {
    let flows = flow_into(function, local_named(function, shell_name));
    assert_eq!(
        flows.len(),
        1,
        "exactly one transfer into the {shell_name} shell: {flows:?}"
    );
    flows[0]
}

fn copied_source(function: &MirFunction, dest: LocalId) -> LocalId {
    let flows = flow_into(function, dest);
    assert_eq!(flows.len(), 1, "exactly one copy into {dest:?}: {flows:?}");
    assert!(!flows[0].0, "expected a Copy into {dest:?}, got {flows:?}");
    flows[0].1
}

fn moved_source(function: &MirFunction, dest: LocalId) -> LocalId {
    let flows = flow_into(function, dest);
    assert_eq!(flows.len(), 1, "exactly one move into {dest:?}: {flows:?}");
    assert!(flows[0].0, "expected a Move into {dest:?}, got {flows:?}");
    flows[0].1
}

/// What first defines `local` in `function` (`"other"` for a parameter
/// or a plain named binding).
fn definition_kind(function: &MirFunction, local: LocalId) -> &'static str {
    for block in &function.blocks {
        for instruction in &block.instructions {
            let found = match &instruction.kind {
                InstructionKind::EnumAlloc { dest, .. } if *dest == local => Some("enum"),
                InstructionKind::Call {
                    dest: Some(dest), ..
                } if *dest == local => Some("call"),
                InstructionKind::FieldLoad { dest, .. } if *dest == local => Some("field"),
                InstructionKind::IndexLoad { dest, .. } if *dest == local => Some("index"),
                InstructionKind::Clone { dest, .. } if *dest == local => Some("clone"),
                _ => None,
            };
            if let Some(found) = found {
                return found;
            }
        }
    }
    "other"
}

fn assert_source(function: &MirFunction, source: LocalId, expected: &str) {
    if expected == "named" {
        assert_eq!(
            source,
            local_named(function, "named"),
            "transfer source must be the named local"
        );
    } else {
        assert_eq!(
            definition_kind(function, source),
            expected,
            "transfer source {source:?} must be defined by a {expected}"
        );
    }
}

fn return_local(function: &MirFunction) -> LocalId {
    for block in &function.blocks {
        if let TerminatorKind::Return {
            value: Some(Operand::Local(local)),
        } = &block.terminator.kind
        {
            return *local;
        }
    }
    panic!("target returns a local");
}

fn field_store_value(function: &MirFunction) -> LocalId {
    let mut values = Vec::new();
    for block in &function.blocks {
        for instruction in &block.instructions {
            if let InstructionKind::FieldStore {
                value: Operand::Local(value),
                ..
            } = &instruction.kind
            {
                values.push(*value);
            }
        }
    }
    assert_eq!(
        values.len(),
        1,
        "exactly one struct field store: {values:?}"
    );
    values[0]
}

fn with_prelude(target: &str) -> String {
    format!("{PRELUDE}{target}fn main():\n    print(0)\n")
}

fn match_source(params: &str, setup: &str, expr: &str) -> String {
    let mut source = String::from(PRELUDE);
    source.push_str(&format!("fn target({params}):\n"));
    source.push_str(setup);
    source.push_str(&format!("    match {expr}:\n"));
    source.push_str(
        "        case Choice.Num(n):\n            print(n)\n        case Choice.None:\n            print(0)\n",
    );
    source.push_str("\nfn main():\n    print(0)\n");
    source
}

fn label_match_source(setup: &str, expr: &str) -> String {
    let mut source = String::from(PRELUDE);
    source.push_str("fn target():\n");
    source.push_str(setup);
    source.push_str(&format!("    match {expr}:\n"));
    source.push_str(
        "        case Label.Text(text):\n            print(text)\n        case Label.Blank:\n            print(0)\n",
    );
    source.push_str("\nfn main():\n    print(0)\n");
    source
}

fn propagate_source(return_type: &str, params: &str, setup: &str, expr: &str) -> String {
    let mut source = String::from(PRELUDE);
    source.push_str(&format!("fn target({params}) -> {return_type}:\n"));
    source.push_str(setup);
    source.push_str(&format!("    let n = {expr}?\n"));
    source.push_str("    return Result.Ok(n)\n\nfn main():\n    print(0)\n");
    source
}

fn return_source(params: &str, setup: &str, expr: &str) -> String {
    let mut source = String::from(PRELUDE);
    source.push_str(&format!("fn target({params}) -> Choice:\n"));
    source.push_str(setup);
    source.push_str(&format!("    return {expr}\n\nfn main():\n    print(0)\n"));
    source
}

fn store_source(params: &str, setup: &str, expr: &str) -> String {
    let mut source = String::from(PRELUDE);
    source.push_str(&format!("fn target({params}) -> Holder:\n"));
    source.push_str(setup);
    source.push_str(&format!("    return Holder {{ choice: {expr} }}\n"));
    source.push_str("\nfn main():\n    print(0)\n");
    source
}

fn label_store_source(setup: &str, expr: &str) -> String {
    let mut source = String::from(PRELUDE);
    source.push_str("fn target() -> LabelHolder:\n");
    source.push_str(setup);
    source.push_str(&format!("    return LabelHolder {{ label: {expr} }}\n"));
    source.push_str("\nfn main():\n    print(0)\n");
    source
}

fn assert_return_flow(function: &MirFunction, case: &FlowCase) {
    if case.transferred {
        assert!(
            !has_local_named(function, "return_copy"),
            "{}: fresh value must reach the return without a return_copy",
            case.expr
        );
        assert_source(function, return_local(function), case.source);
    } else {
        let temp = local_named(function, "return_copy");
        assert_source(function, copied_source(function, temp), case.source);
        assert_eq!(
            return_local(function),
            temp,
            "{}: return must use the copied temporary",
            case.expr
        );
    }
}

fn assert_store_flow(function: &MirFunction, case: &FlowCase) {
    if case.transferred {
        assert!(
            !has_local_named(function, "store_copy"),
            "{}: fresh value must reach the store without a store_copy",
            case.expr
        );
        assert_source(function, field_store_value(function), case.source);
    } else {
        let temp = local_named(function, "store_copy");
        assert_source(function, copied_source(function, temp), case.source);
        assert_eq!(
            field_store_value(function),
            temp,
            "{}: store must use the copied temporary",
            case.expr
        );
    }
}

#[test]
fn g1_identity_inactive_same_type_payload_is_rejected() {
    let mut module = lowered(
        "enum Pair:
    Left(string)
    Right(string)
fn target(take item: Pair):
    match item:
        case Pair.Left(a):
            print(a)
        case Pair.Right(b):
            print(b)
",
    );
    let index = module.functions[0]
        .blocks
        .iter_mut()
        .flat_map(|block| &mut block.instructions)
        .find_map(|instruction| match &mut instruction.kind {
            InstructionKind::EnumUnpack { variant_index, .. } => Some(variant_index),
            _ => None,
        })
        .expect("payload extraction");
    *index = 1 - *index;
    let errors = verify_module(&module).unwrap_err();
    assert!(
        errors
            .iter()
            .any(|d| d.code == yom_diagnostics::DiagnosticCode::INVALID_MIR
                && d.message.contains("does not match active variant"))
    );
}

#[test]
fn match_transfers_fresh_copy_and_copies_observed_values() {
    for case in CHOICE_CASES {
        let module = lowered(&match_source(case.params, case.setup, case.expr));
        let function = target(&module);
        let (moved, source) = shell_flow(function, "$match_shell");
        assert_eq!(
            moved, case.transferred,
            "{}: match shell transfer kind",
            case.expr
        );
        assert_source(function, source, case.source);
    }
}

#[test]
fn match_moves_non_copy_values() {
    for (setup, expr, source_kind) in [
        ("", "Label.Text(\"x\")", "enum"),
        ("", "make_label()", "call"),
        ("    let named = Label.Text(\"x\")\n", "named", "named"),
    ] {
        let module = lowered(&label_match_source(setup, expr));
        let (moved, source) = shell_flow(target(&module), "$match_shell");
        assert!(moved, "{expr}: non-Copy match scrutinee must move");
        assert_source(target(&module), source, source_kind);
    }
}

#[test]
fn propagate_transfers_fresh_call_and_copies_observed_values() {
    // A bare `Result.Ok(..)?` operand is rejected (E2006: `?` never
    // invents the error type), so the fresh producer at this site is a
    // typed function call; enum literals are covered at the other sites.
    let named_setup = "    let named: Result[int, int] = Result.Ok(1)\n";
    for case in [
        FlowCase {
            params: "",
            setup: "",
            expr: "make_result()",
            transferred: true,
            source: "call",
        },
        FlowCase {
            params: "",
            setup: named_setup,
            expr: "named",
            transferred: false,
            source: "named",
        },
        FlowCase {
            params: "holder: ResultHolder",
            setup: "",
            expr: "holder.outcome",
            transferred: false,
            source: "field",
        },
        FlowCase {
            params: "items: [ResultHolder; 1]",
            setup: "",
            expr: "items[0].outcome",
            transferred: false,
            source: "field",
        },
        FlowCase {
            params: "",
            setup: named_setup,
            expr: "clone(named)",
            transferred: false,
            source: "clone",
        },
    ] {
        let module = lowered(&propagate_source(
            "Result[int, int]",
            case.params,
            case.setup,
            case.expr,
        ));
        let function = target(&module);
        let (moved, source) = shell_flow(function, "$try_shell");
        assert_eq!(
            moved, case.transferred,
            "{}: `?` shell transfer kind",
            case.expr
        );
        assert_source(function, source, case.source);
    }
}

#[test]
fn propagate_moves_non_copy_values() {
    for (setup, expr, source_kind) in [
        ("", "make_label_result()", "call"),
        (
            "    let named: Result[int, string] = Result.Ok(1)\n",
            "named",
            "named",
        ),
    ] {
        let module = lowered(&propagate_source("Result[int, string]", "", setup, expr));
        let function = target(&module);
        let (moved, source) = shell_flow(function, "$try_shell");
        assert!(moved, "{expr}: non-Copy `?` operand must move");
        assert_source(function, source, source_kind);
    }
}

#[test]
fn return_transfers_fresh_copy_and_copies_observed_values() {
    for case in CHOICE_CASES {
        let module = lowered(&return_source(case.params, case.setup, case.expr));
        assert_return_flow(target(&module), &case);
    }
}

#[test]
fn return_passes_non_copy_values_directly() {
    for (body, source_kind) in [
        ("    return Label.Text(\"x\")\n", "enum"),
        ("    return make_label()\n", "call"),
        (
            "    let named = Label.Text(\"x\")\n    return named\n",
            "named",
        ),
    ] {
        let source = with_prelude(&format!("fn target() -> Label:\n{body}"));
        let module = lowered(&source);
        let function = target(&module);
        assert!(
            !has_local_named(function, "return_copy"),
            "non-Copy return must not use a return_copy"
        );
        assert_source(function, return_local(function), source_kind);
    }
}

#[test]
fn store_transfers_fresh_copy_and_copies_observed_values() {
    for case in CHOICE_CASES {
        let module = lowered(&store_source(case.params, case.setup, case.expr));
        assert_store_flow(target(&module), &case);
    }
}

#[test]
fn store_moves_non_copy_values() {
    for (setup, expr, source_kind) in [
        ("", "Label.Text(\"x\")", "enum"),
        ("", "make_label()", "call"),
    ] {
        let module = lowered(&label_store_source(setup, expr));
        let function = target(&module);
        assert!(
            !has_local_named(function, "store_copy"),
            "{expr}: non-Copy store must not use a store_copy"
        );
        assert_source(function, field_store_value(function), source_kind);
    }

    // A named non-Copy value moves into the store_move temporary.
    let setup = "    let named = Label.Text(\"x\")\n";
    let module = lowered(&label_store_source(setup, "named"));
    let function = target(&module);
    assert!(!has_local_named(function, "store_copy"));
    let temp = local_named(function, "store_move");
    assert_eq!(moved_source(function, temp), local_named(function, "named"));
    assert_eq!(field_store_value(function), temp);
}
