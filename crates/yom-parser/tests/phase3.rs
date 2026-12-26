//! Phase 3 parser tests (P3.01): parameter ownership mode declarations
//! and explicit `mut`/`move` call arguments, with `take`/`move` kept
//! contextual for compatibility.

mod common;

use common::{codes, parse_ok, render_module};
use yom_ast::{ExprKind, ParamMode, StmtKind};

#[test]
fn parses_parameter_modes_on_functions_and_methods() {
    let source = concat!(
        "struct Counter:\n",
        "    n: int\n",
        "    fn add(mut self, mut amount: int, take label: string, plain: int):\n",
        "        self.n += amount\n",
        "fn f(mut a: int, take b: string, c: bool, take take: int, take: int):\n",
        "    return\n",
    );
    let module = parse_ok(source);
    let modes: Vec<ParamMode> = module.functions[0]
        .params
        .iter()
        .map(|param| param.mode)
        .collect();
    assert_eq!(
        modes,
        vec![
            ParamMode::Mut,
            ParamMode::Take,
            ParamMode::Read,
            ParamMode::Take,
            ParamMode::Read
        ]
    );
    // A parameter merely named `take` (`take: int`) stays a read param
    // named `take`; `take take: int` is a take param named `take`.
    assert_eq!(module.functions[0].params[3].name.name, "take");
    assert_eq!(module.functions[0].params[4].name.name, "take");
    let method_modes: Vec<ParamMode> = module.structs[0].methods[0]
        .params
        .iter()
        .map(|param| param.mode)
        .collect();
    assert_eq!(
        method_modes,
        vec![ParamMode::Mut, ParamMode::Take, ParamMode::Read]
    );
    let rendered = render_module(&module);
    assert!(
        rendered.contains("fn f(mut a: int, take b: string, c: bool"),
        "{rendered}"
    );
    assert!(
        rendered.contains("fn add(mut self, mut amount: int, take label: string"),
        "{rendered}"
    );
}

#[test]
fn parses_explicit_mut_and_move_arguments() {
    let source = concat!(
        "fn main():\n",
        "    var x = 1\n",
        "    let s = \"hi\"\n",
        "    touch(mut x, move s, x)\n",
    );
    let module = parse_ok(source);
    let StmtKind::Expr(call) = &module.functions[0].body.statements[2].kind else {
        panic!("expected expression statement");
    };
    let ExprKind::Call { args, .. } = &call.kind else {
        panic!("expected call");
    };
    assert_eq!(args.len(), 3);
    match &args[0].kind {
        ExprKind::MutArg(inner) => {
            assert!(matches!(&inner.kind, ExprKind::Name(name) if name.name == "x"));
        }
        other => panic!("expected MutArg, got {other:?}"),
    }
    // The wrapper span covers exactly the modifier plus operand.
    let start = source.find("mut x").expect("mut arg");
    assert_eq!(args[0].span.start(), start);
    assert_eq!(&source[args[0].span.start()..args[0].span.end()], "mut x");
    assert_eq!(&source[args[1].span.start()..args[1].span.end()], "move s");
    // Declaration spans likewise cover modifier through type.
    let rendered_source = "fn f(mut a: int, take b: string):\n    return\n";
    let decl = parse_ok(rendered_source);
    assert_eq!(
        &rendered_source
            [decl.functions[0].params[0].span.start()..decl.functions[0].params[0].span.end()],
        "mut a: int"
    );
    assert_eq!(
        &rendered_source
            [decl.functions[0].params[1].span.start()..decl.functions[0].params[1].span.end()],
        "take b: string"
    );
    match &args[1].kind {
        ExprKind::MoveArg(inner) => {
            assert!(matches!(&inner.kind, ExprKind::Name(name) if name.name == "s"));
        }
        other => panic!("expected MoveArg, got {other:?}"),
    }
    assert!(matches!(&args[2].kind, ExprKind::Name(name) if name.name == "x"));
    let rendered = render_module(&module);
    assert!(rendered.contains("MutArg(Name(x))"), "{rendered}");
    assert!(rendered.contains("MoveArg(Name(s))"), "{rendered}");
}

#[test]
fn move_and_take_remain_plain_identifiers_outside_modifier_positions() {
    let module = parse_ok(concat!(
        "fn main():\n",
        "    var move = 1\n",
        "    var take = 2\n",
        "    print(move)\n",
        "    print(take + 1)\n",
        "    touch(move, take)\n",
        "    touch(move + take)\n",
    ));
    let rendered = render_module(&module);
    assert!(rendered.contains("Name(move)"), "{rendered}");
    assert!(rendered.contains("Name(take)"), "{rendered}");
    assert!(!rendered.contains("MoveArg"), "{rendered}");
}

#[test]
fn function_named_move_is_a_plain_callee() {
    // `move(x)` calls a function actually named `move`; the contextual
    // modifier only fires before a name/`self` operand, never before `(`.
    let module = parse_ok(concat!(
        "fn move(n: int) -> int:\n",
        "    return n\n",
        "fn main():\n",
        "    var x = 1\n",
        "    print(move(x))\n",
        "    print(move)\n",
    ));
    let rendered = render_module(&module);
    assert!(
        rendered.contains("Call(Name(move), [Name(x)])"),
        "{rendered}"
    );
    assert!(!rendered.contains("MoveArg"), "{rendered}");
}

#[test]
fn modifiers_outside_call_arguments_are_rejected() {
    // `mut` is not an expression prefix outside a call argument list.
    let found = codes("fn main():\n    var x = 1\n    let y = mut x\n");
    assert!(found.contains(&"E1104".to_owned()), "{found:?}");
    // Bare `move x` as a statement is juxtaposition, not a move.
    let found = codes("fn main():\n    var x = 1\n    move x\n");
    assert!(!found.is_empty(), "expected a syntax diagnostic");
    // A modifier with no binding after it.
    let found = codes("fn f(mut: int):\n    return\n");
    assert!(!found.is_empty(), "expected a syntax diagnostic");
    let found = codes("fn main():\n    var x = 1\n    touch(mut)\n");
    assert!(found.contains(&"E1104".to_owned()), "{found:?}");
    // Stacked or misplaced declaration modifiers are syntax errors.
    let found = codes("fn f(take mut x: int):\n    return\n");
    assert!(!found.is_empty(), "{found:?}");
    let found = codes("fn f(mut mut x: int):\n    return\n");
    assert!(!found.is_empty(), "{found:?}");
}
