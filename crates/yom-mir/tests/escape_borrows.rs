//! P3.05 borrow-escape tests: malformed MIR that returns, copies
//! back through an exclusive parameter, or drops a derived handle
//! projection is rejected with `E9000` before a `VerifiedMir`
//! token exists, while owned, cloned/copied, scalar, `take` and
//! Copy-through-`Copy` returns keep verifying. Malformed modules
//! are never executed.

#![allow(dead_code)]

use yom_diagnostics::DiagnosticCode;
use yom_mir::{
    BasicBlock, BlockId, ConstValue, Instruction, InstructionKind, LocalId, MirField, MirFunction,
    MirLocal, MirModule, MirStruct, Operand, ParamMode, Terminator, TerminatorKind, verify_module,
};
use yom_resolve::SymbolId;
use yom_source::{SourceId, SourceSpan};
use yom_types::{ArrayElement, Layout, Primitive, Type};

const BOX_SYM: usize = 0;
const INNER_SYM: usize = 1;
const OUTER_SYM: usize = 2;
const POINT_SYM: usize = 3;
const HOLDER_POINT_SYM: usize = 4;

fn sp() -> SourceSpan {
    SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("valid span")
}

fn lid(index: usize) -> LocalId {
    LocalId::from_index(index)
}

fn bid(index: usize) -> BlockId {
    BlockId::from_index(index)
}

fn string_ty() -> Type {
    Type::primitive(Primitive::String)
}

fn int_ty() -> Type {
    Type::int()
}

fn bool_ty() -> Type {
    Type::bool()
}

fn box_ty() -> Type {
    Type::Struct(SymbolId::from_index(BOX_SYM))
}

fn inner_ty() -> Type {
    Type::Struct(SymbolId::from_index(INNER_SYM))
}

fn outer_ty() -> Type {
    Type::Struct(SymbolId::from_index(OUTER_SYM))
}

fn point_ty() -> Type {
    Type::Struct(SymbolId::from_index(POINT_SYM))
}

fn strings_ty() -> Type {
    Type::Array {
        element: ArrayElement::Primitive(Primitive::String),
        length: 2,
    }
}

fn box_struct() -> MirStruct {
    MirStruct {
        symbol: SymbolId::from_index(BOX_SYM),
        name: "Box".to_owned(),
        fields: vec![
            MirField {
                name: "text".to_owned(),
                ty: string_ty(),
                offset: 0,
            },
            MirField {
                name: "n".to_owned(),
                ty: int_ty(),
                offset: 8,
            },
        ],
        copyable: false,
        layout: Layout { size: 16, align: 8 },
        destruction_hook: None,
        collection: None,
    }
}

fn inner_struct() -> MirStruct {
    MirStruct {
        symbol: SymbolId::from_index(INNER_SYM),
        name: "Inner".to_owned(),
        fields: vec![MirField {
            name: "text".to_owned(),
            ty: string_ty(),
            offset: 0,
        }],
        copyable: false,
        layout: Layout { size: 8, align: 8 },
        destruction_hook: None,
        collection: None,
    }
}

fn outer_struct() -> MirStruct {
    MirStruct {
        symbol: SymbolId::from_index(OUTER_SYM),
        name: "Outer".to_owned(),
        fields: vec![
            MirField {
                name: "inner".to_owned(),
                ty: inner_ty(),
                offset: 0,
            },
            MirField {
                name: "tag".to_owned(),
                ty: string_ty(),
                offset: 8,
            },
        ],
        copyable: false,
        layout: Layout { size: 16, align: 8 },
        destruction_hook: None,
        collection: None,
    }
}

fn point_struct() -> MirStruct {
    MirStruct {
        symbol: SymbolId::from_index(POINT_SYM),
        name: "Point".to_owned(),
        fields: vec![
            MirField {
                name: "x".to_owned(),
                ty: int_ty(),
                offset: 0,
            },
            MirField {
                name: "y".to_owned(),
                ty: int_ty(),
                offset: 8,
            },
        ],
        copyable: true,
        layout: Layout { size: 16, align: 8 },
        destruction_hook: None,
        collection: None,
    }
}

fn holder_point_struct() -> MirStruct {
    MirStruct {
        symbol: SymbolId::from_index(HOLDER_POINT_SYM),
        name: "HolderPoint".to_owned(),
        fields: vec![MirField {
            name: "p".to_owned(),
            ty: point_ty(),
            offset: 0,
        }],
        copyable: true,
        layout: Layout { size: 8, align: 8 },
        destruction_hook: None,
        collection: None,
    }
}

fn all_structs() -> Vec<MirStruct> {
    vec![
        box_struct(),
        inner_struct(),
        outer_struct(),
        point_struct(),
        holder_point_struct(),
    ]
}

fn loc(ty: Type, name: &str) -> MirLocal {
    MirLocal {
        ty,
        name: name.to_owned(),
        span: Some(sp()),
        mutable: true,
        is_param: false,
        is_borrowed: false,
        param_mode: ParamMode::Read,
    }
}

fn bloc(ty: Type, name: &str) -> MirLocal {
    MirLocal {
        ty,
        name: name.to_owned(),
        span: Some(sp()),
        mutable: false,
        is_param: false,
        is_borrowed: true,
        param_mode: ParamMode::Read,
    }
}

fn param(ty: Type, name: &str, mode: ParamMode) -> MirLocal {
    MirLocal {
        ty,
        name: name.to_owned(),
        span: Some(sp()),
        mutable: mode.is_exclusive(),
        is_param: true,
        is_borrowed: false,
        param_mode: mode,
    }
}

fn instr(kind: InstructionKind) -> Instruction {
    Instruction { kind, span: sp() }
}

fn block(instructions: Vec<Instruction>, kind: TerminatorKind) -> BasicBlock {
    BasicBlock {
        instructions,
        terminator: Terminator { kind, span: sp() },
        span: sp(),
    }
}

fn ret_none() -> TerminatorKind {
    TerminatorKind::Return { value: None }
}

fn ret(local: usize) -> TerminatorKind {
    TerminatorKind::Return {
        value: Some(Operand::Local(lid(local))),
    }
}

fn branch(condition: usize, then_block: usize, else_block: usize) -> TerminatorKind {
    TerminatorKind::Branch {
        condition: Operand::Local(lid(condition)),
        then_block: bid(then_block),
        else_block: bid(else_block),
    }
}

fn func(
    name: &str,
    params: Vec<LocalId>,
    locals: Vec<MirLocal>,
    blocks: Vec<BasicBlock>,
    return_type: Type,
) -> MirFunction {
    MirFunction {
        symbol: Some(SymbolId::from_index(100)),
        name: name.to_owned(),
        params,
        locals,
        blocks,
        return_type,
        span: sp(),
        destruction_hook_for: None,
        lexical_mut_loops: Vec::new(),
    }
}

fn module_of(function: MirFunction) -> MirModule {
    MirModule {
        enums: Vec::new(),
        structs: all_structs(),
        functions: vec![function],
        tests: Vec::new(),
    }
}

fn struct_alloc(dest: usize, symbol: usize) -> Instruction {
    instr(InstructionKind::StructAlloc {
        dest: lid(dest),
        struct_symbol: SymbolId::from_index(symbol),
    })
}

fn field_load(dest: usize, object: usize, struct_symbol: usize, field_index: usize) -> Instruction {
    instr(InstructionKind::FieldLoad {
        dest: lid(dest),
        object: Operand::Local(lid(object)),
        struct_symbol: SymbolId::from_index(struct_symbol),
        field_index,
    })
}

fn make_string(dest: usize) -> Instruction {
    instr(InstructionKind::MakeString {
        dest: lid(dest),
        value: "hi".to_owned(),
    })
}

fn expect_valid(module: &MirModule) {
    verify_module(module).unwrap_or_else(|errors| panic!("module must verify: {errors:?}"));
}

/// Escape rejection: every diagnostic is `E9000` and at least one
/// carries the rule-specific message fragment. Returns the
/// messages so tests can assert absent fragments too.
fn expect_escape(module: &MirModule, label: &str, needle: &str) -> Vec<String> {
    let diagnostics = verify_module(module)
        .err()
        .unwrap_or_else(|| panic!("{label}: escaping MIR must not verify"));
    assert!(!diagnostics.is_empty(), "{label}");
    for diagnostic in &diagnostics {
        assert_eq!(
            diagnostic.code,
            DiagnosticCode::INVALID_MIR,
            "{label}: {diagnostic:?}"
        );
    }
    let messages: Vec<String> = diagnostics.iter().map(|d| d.message.clone()).collect();
    assert!(
        messages.iter().any(|message| message.contains(needle)),
        "{label}: expected {needle:?} in {messages:?}"
    );
    messages
}

const LIVE_ESCAPE: &str = "live borrowed view";
const PARAM_ESCAPE: &str = "cannot return borrowed parameter";
const COPY_BACK_ESCAPE: &str = "copy-back would escape";
const DROP_ESCAPE: &str = "cannot drop derived";

#[test]
fn live_field_index_and_moved_views_escape_at_return() {
    // Box field view returned while the owner is still live.
    let box_live = module_of(func(
        "get_text",
        Vec::new(),
        vec![loc(box_ty(), "box"), bloc(string_ty(), "view")],
        vec![block(
            vec![struct_alloc(0, BOX_SYM), field_load(1, 0, BOX_SYM, 0)],
            ret(1),
        )],
        string_ty(),
    ));
    expect_escape(&box_live, "live box field view returned", LIVE_ESCAPE);

    // Inner struct field view.
    let inner_live = module_of(func(
        "get_text",
        Vec::new(),
        vec![loc(inner_ty(), "inner"), bloc(string_ty(), "view")],
        vec![block(
            vec![struct_alloc(0, INNER_SYM), field_load(1, 0, INNER_SYM, 0)],
            ret(1),
        )],
        string_ty(),
    ));
    expect_escape(&inner_live, "live inner field view returned", LIVE_ESCAPE);

    // Array element view: 0 strings, 1 view, 2 tmp.
    let index_live = module_of(func(
        "get_text",
        Vec::new(),
        vec![
            loc(strings_ty(), "strings"),
            bloc(string_ty(), "view"),
            loc(string_ty(), "tmp"),
        ],
        vec![block(
            vec![
                instr(InstructionKind::ArrayAlloc {
                    dest: lid(0),
                    element: ArrayElement::Primitive(Primitive::String),
                    length: 2,
                }),
                make_string(2),
                instr(InstructionKind::IndexStore {
                    object: lid(0),
                    index: Operand::Const(ConstValue::Int(0)),
                    length: 2,
                    value: Operand::Local(lid(2)),
                }),
                instr(InstructionKind::IndexLoad {
                    dest: lid(1),
                    object: Operand::Local(lid(0)),
                    index: Operand::Const(ConstValue::Int(0)),
                    length: 2,
                }),
            ],
            ret(1),
        )],
        string_ty(),
    ));
    expect_escape(&index_live, "live element view returned", LIVE_ESCAPE);

    // A moved view keeps its roots: 0 box, 1 view (forged plain
    // metadata, so provenance must come from the load), 2 moved.
    let moved_live = module_of(func(
        "get_text",
        Vec::new(),
        vec![
            loc(box_ty(), "box"),
            loc(string_ty(), "view"),
            loc(string_ty(), "moved"),
        ],
        vec![block(
            vec![
                struct_alloc(0, BOX_SYM),
                field_load(1, 0, BOX_SYM, 0),
                instr(InstructionKind::Move {
                    dest: lid(2),
                    source: lid(1),
                }),
            ],
            ret(2),
        )],
        string_ty(),
    ));
    expect_escape(&moved_live, "live moved view returned", LIVE_ESCAPE);
}

#[test]
fn expired_return_keeps_existing_message() {
    let expired = module_of(func(
        "get_text",
        Vec::new(),
        vec![loc(box_ty(), "box"), bloc(string_ty(), "view")],
        vec![block(
            vec![
                struct_alloc(0, BOX_SYM),
                field_load(1, 0, BOX_SYM, 0),
                instr(InstructionKind::Drop { local: lid(0) }),
            ],
            ret(1),
        )],
        string_ty(),
    ));
    let messages = expect_escape(
        &expired,
        "expired view returned after owner drop",
        "use of expired borrowed projection",
    );
    assert!(
        !messages.iter().any(|m| m.contains(LIVE_ESCAPE)),
        "expired return must keep the expiry diagnostic only: {messages:?}"
    );
}

#[test]
fn branch_early_return_of_live_view_rejected_owned_branch_valid() {
    // 0 c: bool param, 1 box, 2 view, 3 owned, 4 cloned.
    let locals = || {
        vec![
            param(bool_ty(), "c", ParamMode::Read),
            loc(box_ty(), "box"),
            bloc(string_ty(), "view"),
            loc(string_ty(), "owned"),
            loc(string_ty(), "cloned"),
        ]
    };
    let entry = || vec![struct_alloc(1, BOX_SYM), field_load(2, 1, BOX_SYM, 0)];
    let escaping = module_of(func(
        "choose",
        vec![lid(0)],
        locals(),
        vec![
            block(entry(), branch(0, 1, 2)),
            block(Vec::new(), ret(2)),
            block(vec![make_string(3)], ret(3)),
        ],
        string_ty(),
    ));
    expect_escape(
        &escaping,
        "live view returned on a reachable branch",
        LIVE_ESCAPE,
    );

    // Same shape, but the branch returns a Clone of the view and
    // the other branch returns a fresh owned string.
    let owned = module_of(func(
        "choose",
        vec![lid(0)],
        locals(),
        vec![
            block(entry(), branch(0, 1, 2)),
            block(
                vec![instr(InstructionKind::Clone {
                    dest: lid(4),
                    source: Operand::Local(lid(2)),
                })],
                ret(4),
            ),
            block(vec![make_string(3)], ret(3)),
        ],
        string_ty(),
    ));
    expect_valid(&owned);
}

#[test]
fn unreachable_borrowed_local_return_is_rejected_structurally() {
    // Block 1 has no predecessor, but the structural borrowed-local return
    // check applies to every block (like the borrowed-parameter check).
    let module = module_of(func(
        "get_text",
        Vec::new(),
        vec![
            loc(box_ty(), "box"),
            bloc(string_ty(), "view"),
            loc(string_ty(), "owned"),
        ],
        vec![
            block(vec![make_string(2)], ret(2)),
            block(
                vec![struct_alloc(0, BOX_SYM), field_load(1, 0, BOX_SYM, 0)],
                ret(1),
            ),
        ],
        string_ty(),
    ));
    expect_escape(
        &module,
        "unreachable borrowed local return",
        "cannot return borrowed local",
    );
}

fn param_return(name: &str, ty: Type, blocks: Vec<BasicBlock>, locals: Vec<MirLocal>) -> MirModule {
    module_of(func(name, vec![lid(0)], locals, blocks, ty))
}

#[test]
fn borrowed_handle_parameters_cannot_be_returned_directly() {
    let cases = [
        (
            "read string parameter returned",
            param_return(
                "leak_read",
                string_ty(),
                vec![block(Vec::new(), ret(0))],
                vec![param(string_ty(), "s", ParamMode::Read)],
            ),
        ),
        (
            "mut string parameter returned",
            param_return(
                "leak_mut",
                string_ty(),
                vec![block(Vec::new(), ret(0))],
                vec![param(string_ty(), "s", ParamMode::Mut)],
            ),
        ),
        (
            "mut receiver returned",
            param_return(
                "Box.leak",
                box_ty(),
                vec![block(Vec::new(), ret(0))],
                vec![param(box_ty(), "self", ParamMode::MutReceiver)],
            ),
        ),
        (
            "read struct parameter returned",
            param_return(
                "leak_box",
                box_ty(),
                vec![block(Vec::new(), ret(0))],
                vec![param(box_ty(), "b", ParamMode::Read)],
            ),
        ),
    ];
    for (label, module) in &cases {
        expect_escape(module, label, PARAM_ESCAPE);
    }

    // The structural rule also applies in an unreachable block,
    // like the other structural return checks.
    let unreachable = param_return(
        "leak_read",
        string_ty(),
        vec![
            block(vec![make_string(1)], ret(1)),
            block(Vec::new(), ret(0)),
        ],
        vec![
            param(string_ty(), "s", ParamMode::Read),
            loc(string_ty(), "owned"),
        ],
    );
    expect_escape(
        &unreachable,
        "borrowed parameter returned in an unreachable block",
        PARAM_ESCAPE,
    );
}

#[test]
fn take_and_scalar_parameter_returns_stay_valid() {
    let take = param_return(
        "pass",
        string_ty(),
        vec![block(Vec::new(), ret(0))],
        vec![param(string_ty(), "s", ParamMode::Take)],
    );
    expect_valid(&take);

    for mode in [ParamMode::Read, ParamMode::Mut, ParamMode::MutReceiver] {
        let scalar = param_return(
            "id",
            int_ty(),
            vec![block(Vec::new(), ret(0))],
            vec![param(int_ty(), "n", mode)],
        );
        expect_valid(&scalar);
    }
}

#[test]
fn owned_clone_copy_and_copy_aggregate_returns_stay_valid() {
    // Fresh owned string.
    let owned = module_of(func(
        "get",
        Vec::new(),
        vec![loc(string_ty(), "owned")],
        vec![block(vec![make_string(0)], ret(0))],
        string_ty(),
    ));
    expect_valid(&owned);

    // Clone of a view: 0 box, 1 view, 2 cloned.
    let cloned = module_of(func(
        "get",
        Vec::new(),
        vec![
            loc(box_ty(), "box"),
            bloc(string_ty(), "view"),
            loc(string_ty(), "cloned"),
        ],
        vec![block(
            vec![
                struct_alloc(0, BOX_SYM),
                field_load(1, 0, BOX_SYM, 0),
                instr(InstructionKind::Clone {
                    dest: lid(2),
                    source: Operand::Local(lid(1)),
                }),
            ],
            ret(2),
        )],
        string_ty(),
    ));
    expect_valid(&cloned);

    // Copy of a view.
    let copied = module_of(func(
        "get",
        Vec::new(),
        vec![
            loc(box_ty(), "box"),
            bloc(string_ty(), "view"),
            loc(string_ty(), "copied"),
        ],
        vec![block(
            vec![
                struct_alloc(0, BOX_SYM),
                field_load(1, 0, BOX_SYM, 0),
                instr(InstructionKind::Copy {
                    dest: lid(2),
                    source: Operand::Local(lid(1)),
                }),
            ],
            ret(2),
        )],
        string_ty(),
    ));
    expect_valid(&copied);

    // Copy-aggregate projection materialised through a Copy
    // temporary, as valid lowering returns it: 0 holder,
    // 1 point view, 2 point copy.
    let copy_aggregate = |through_copy: bool| {
        let mut instructions = vec![
            struct_alloc(0, HOLDER_POINT_SYM),
            field_load(1, 0, HOLDER_POINT_SYM, 0),
        ];
        let returned = if through_copy {
            instructions.push(instr(InstructionKind::Copy {
                dest: lid(2),
                source: Operand::Local(lid(1)),
            }));
            2
        } else {
            1
        };
        module_of(func(
            "get",
            Vec::new(),
            vec![
                loc(holder_point_ty(), "holder"),
                bloc(point_ty(), "point_view"),
                loc(point_ty(), "point_copy"),
            ],
            vec![block(instructions, ret(returned))],
            point_ty(),
        ))
    };
    expect_valid(&copy_aggregate(true));
    expect_escape(
        &copy_aggregate(false),
        "copy-aggregate view returned without the Copy step",
        LIVE_ESCAPE,
    );

    // Scalar field snapshot.
    let scalar = module_of(func(
        "get_n",
        Vec::new(),
        vec![loc(box_ty(), "box"), loc(int_ty(), "n")],
        vec![block(
            vec![struct_alloc(0, BOX_SYM), field_load(1, 0, BOX_SYM, 1)],
            ret(1),
        )],
        int_ty(),
    ));
    expect_valid(&scalar);

    // Return None with an unused live view in a void function.
    let unused = module_of(func(
        "main",
        Vec::new(),
        vec![loc(box_ty(), "box"), bloc(string_ty(), "view")],
        vec![block(
            vec![struct_alloc(0, BOX_SYM), field_load(1, 0, BOX_SYM, 0)],
            ret_none(),
        )],
        Type::void(),
    ));
    expect_valid(&unused);
}

fn holder_point_ty() -> Type {
    Type::Struct(SymbolId::from_index(HOLDER_POINT_SYM))
}

#[test]
fn exclusive_out_parameter_escape_at_any_return() {
    // FieldLoad directly into the mut out slot, then Return None:
    // 0 out (mut string param), 1 box.
    let field_loaded = module_of(func(
        "leak",
        vec![lid(0)],
        vec![
            param(string_ty(), "out", ParamMode::Mut),
            loc(box_ty(), "box"),
        ],
        vec![block(
            vec![struct_alloc(1, BOX_SYM), field_load(0, 1, BOX_SYM, 0)],
            ret_none(),
        )],
        Type::void(),
    ));
    expect_escape(
        &field_loaded,
        "mut out slot loaded from a view escapes at Return None",
        COPY_BACK_ESCAPE,
    );

    // Move a view into the mut out slot, then Return None:
    // 0 out, 1 box, 2 view (forged plain metadata).
    let moved = module_of(func(
        "leak",
        vec![lid(0)],
        vec![
            param(string_ty(), "out", ParamMode::Mut),
            loc(box_ty(), "box"),
            loc(string_ty(), "view"),
        ],
        vec![block(
            vec![
                struct_alloc(1, BOX_SYM),
                field_load(2, 1, BOX_SYM, 0),
                instr(InstructionKind::Move {
                    dest: lid(0),
                    source: lid(2),
                }),
            ],
            ret_none(),
        )],
        Type::void(),
    ));
    expect_escape(
        &moved,
        "moved view in mut out slot escapes at Return None",
        COPY_BACK_ESCAPE,
    );

    // The out slot holds an expired view at the return.
    let expired = module_of(func(
        "leak",
        vec![lid(0)],
        vec![
            param(string_ty(), "out", ParamMode::Mut),
            loc(box_ty(), "box"),
        ],
        vec![block(
            vec![
                struct_alloc(1, BOX_SYM),
                field_load(0, 1, BOX_SYM, 0),
                instr(InstructionKind::Drop { local: lid(1) }),
            ],
            ret_none(),
        )],
        Type::void(),
    ));
    expect_escape(
        &expired,
        "expired view in mut out slot escapes at Return None",
        COPY_BACK_ESCAPE,
    );

    // A mut receiver slot holding a projection also escapes by
    // copy-back (replacing the receiver slot is separately
    // rejected structurally): 0 self (mut receiver Inner),
    // 1 other (Outer).
    let receiver = module_of(func(
        "Inner.leak",
        vec![lid(0)],
        vec![
            param(inner_ty(), "self", ParamMode::MutReceiver),
            loc(outer_ty(), "other"),
        ],
        vec![block(
            vec![struct_alloc(1, OUTER_SYM), field_load(0, 1, OUTER_SYM, 0)],
            ret_none(),
        )],
        Type::void(),
    ));
    expect_escape(
        &receiver,
        "derived mut receiver slot escapes at Return None",
        COPY_BACK_ESCAPE,
    );
}

#[test]
fn exclusive_out_parameter_overwritten_with_owned_stays_valid() {
    // Overwritten with a fresh owned string.
    let owned = module_of(func(
        "fill",
        vec![lid(0)],
        vec![param(string_ty(), "out", ParamMode::Mut)],
        vec![block(vec![make_string(0)], ret_none())],
        Type::void(),
    ));
    expect_valid(&owned);

    // Overwritten with a Clone of a view (moved into the slot):
    // 0 out, 1 box, 2 view, 3 cloned.
    let cloned = module_of(func(
        "fill",
        vec![lid(0)],
        vec![
            param(string_ty(), "out", ParamMode::Mut),
            loc(box_ty(), "box"),
            bloc(string_ty(), "view"),
            loc(string_ty(), "cloned"),
        ],
        vec![block(
            vec![
                struct_alloc(1, BOX_SYM),
                field_load(2, 1, BOX_SYM, 0),
                instr(InstructionKind::Clone {
                    dest: lid(3),
                    source: Operand::Local(lid(2)),
                }),
                instr(InstructionKind::Move {
                    dest: lid(0),
                    source: lid(3),
                }),
            ],
            ret_none(),
        )],
        Type::void(),
    ));
    expect_valid(&cloned);

    // Untouched mut slot plus an unused live local view at
    // Return None: neither the unused view nor the unchanged
    // exclusive slot escapes.
    let unused_view = module_of(func(
        "fill",
        vec![lid(0)],
        vec![
            param(string_ty(), "out", ParamMode::Mut),
            loc(box_ty(), "box"),
            bloc(string_ty(), "view"),
        ],
        vec![block(
            vec![struct_alloc(1, BOX_SYM), field_load(2, 1, BOX_SYM, 0)],
            ret_none(),
        )],
        Type::void(),
    ));
    expect_valid(&unused_view);
}

#[test]
fn dropping_a_derived_handle_is_rejected_owner_cleanup_valid() {
    // Drop the view itself: 0 box, 1 view (forged plain metadata,
    // so provenance must come from the load), then Drop owner.
    let drop_view = module_of(func(
        "main",
        Vec::new(),
        vec![loc(box_ty(), "box"), loc(string_ty(), "view")],
        vec![block(
            vec![
                struct_alloc(0, BOX_SYM),
                field_load(1, 0, BOX_SYM, 0),
                instr(InstructionKind::Drop { local: lid(1) }),
                instr(InstructionKind::Drop { local: lid(0) }),
            ],
            ret_none(),
        )],
        Type::void(),
    ));
    expect_escape(&drop_view, "derived view dropped", DROP_ESCAPE);

    // A moved view is still derived when dropped:
    // 0 box, 1 view, 2 moved.
    let drop_moved = module_of(func(
        "main",
        Vec::new(),
        vec![
            loc(box_ty(), "box"),
            loc(string_ty(), "view"),
            loc(string_ty(), "moved"),
        ],
        vec![block(
            vec![
                struct_alloc(0, BOX_SYM),
                field_load(1, 0, BOX_SYM, 0),
                instr(InstructionKind::Move {
                    dest: lid(2),
                    source: lid(1),
                }),
                instr(InstructionKind::Drop { local: lid(2) }),
                instr(InstructionKind::Drop { local: lid(0) }),
            ],
            ret_none(),
        )],
        Type::void(),
    ));
    expect_escape(&drop_moved, "moved derived view dropped", DROP_ESCAPE);

    // Dropping the owner without dropping the unused view.
    let drop_owner = module_of(func(
        "main",
        Vec::new(),
        vec![loc(box_ty(), "box"), bloc(string_ty(), "view")],
        vec![block(
            vec![
                struct_alloc(0, BOX_SYM),
                field_load(1, 0, BOX_SYM, 0),
                instr(InstructionKind::Drop { local: lid(0) }),
            ],
            ret_none(),
        )],
        Type::void(),
    ));
    expect_valid(&drop_owner);

    // Clone the view, drop the clone and the owner.
    let drop_clone = module_of(func(
        "main",
        Vec::new(),
        vec![
            loc(box_ty(), "box"),
            bloc(string_ty(), "view"),
            loc(string_ty(), "cloned"),
        ],
        vec![block(
            vec![
                struct_alloc(0, BOX_SYM),
                field_load(1, 0, BOX_SYM, 0),
                instr(InstructionKind::Clone {
                    dest: lid(2),
                    source: Operand::Local(lid(1)),
                }),
                instr(InstructionKind::Drop { local: lid(2) }),
                instr(InstructionKind::Drop { local: lid(0) }),
            ],
            ret_none(),
        )],
        Type::void(),
    ));
    expect_valid(&drop_clone);
}
