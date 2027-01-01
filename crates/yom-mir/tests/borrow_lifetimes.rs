//! P3.03 borrow-lifetime tests: reachable uses of expired handle
//! projections (`FieldLoad`/`IndexLoad` results) are rejected with
//! `E9000` before a `VerifiedMir` token exists, while scalar
//! snapshots, deep copies/clones, fresh reloads and valid lowered
//! programs keep verifying. Malformed modules are never executed;
//! malformed identifiers and forged metadata must reject without
//! panicking.

mod common;

use common::lower_source;
use yom_diagnostics::DiagnosticCode;
use yom_mir::{
    BasicBlock, BlockId, CallTarget, ConstValue, Instruction, InstructionKind, LocalId, MirField,
    MirFunction, MirLocal, MirModule, MirStruct, Operand, ParamMode, Terminator, TerminatorKind,
    TrapKind, verify_module,
};
use yom_resolve::SymbolId;
use yom_source::{SourceId, SourceSpan};
use yom_types::{ArrayElement, Layout, Primitive, Type};

// ---------------------------------------------------------------------------
// Small hand-built MIR helpers. Struct layouts use the physical
// 8-byte handle-slot rules the verifier recomputes.
// ---------------------------------------------------------------------------

const BOX_SYM: usize = 0;
const INNER_SYM: usize = 1;
const OUTER_SYM: usize = 2;
const POINT_SYM: usize = 3;
const HOLDER_POINT_SYM: usize = 4;

const SHOW_SYM: usize = 100;
const CONSUME_BOX_SYM: usize = 101;
const REPLACE_BOX_SYM: usize = 102;
const BUMP_BOX_SYM: usize = 103;
const SHOW_BOX_SYM: usize = 104;
const BUMP_INNER_SYM: usize = 105;
const SET_FALSE_SYM: usize = 107;
const SET_FALSE_RECEIVER_SYM: usize = 108;
const CONSUME_STRING_SYM: usize = 109;
const REPLACE_STRING_SYM: usize = 110;
const MAIN_SYM: usize = 200;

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
        // One 8-byte physical slot for the nested struct handle.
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

/// A plain owned local (mutable, not borrowed).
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

/// A borrowed projection local, as lowering creates it for a
/// `FieldLoad`/`IndexLoad` destination.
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

fn goto(target: usize) -> TerminatorKind {
    TerminatorKind::Goto {
        target: bid(target),
    }
}

fn branch(condition: LocalId, then_block: usize, else_block: usize) -> TerminatorKind {
    TerminatorKind::Branch {
        condition: Operand::Local(condition),
        then_block: bid(then_block),
        else_block: bid(else_block),
    }
}

fn func(
    name: &str,
    symbol: usize,
    params: Vec<LocalId>,
    locals: Vec<MirLocal>,
    blocks: Vec<BasicBlock>,
    return_type: Type,
) -> MirFunction {
    MirFunction {
        symbol: Some(SymbolId::from_index(symbol)),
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

fn simple_callee(name: &str, symbol: usize, param_local: MirLocal) -> MirFunction {
    func(
        name,
        symbol,
        vec![lid(0)],
        vec![param_local],
        vec![block(Vec::new(), ret_none())],
        Type::void(),
    )
}

fn show_string_fn() -> MirFunction {
    func(
        "show",
        SHOW_SYM,
        vec![lid(0)],
        vec![param(string_ty(), "s", ParamMode::Read)],
        vec![block(vec![print_instr(lid(0))], ret_none())],
        Type::void(),
    )
}

fn print_instr(local: LocalId) -> Instruction {
    instr(InstructionKind::Call {
        dest: None,
        target: CallTarget::Print,
        args: vec![Operand::Local(local)],
    })
}

fn user_call(symbol: usize, args: &[LocalId]) -> Instruction {
    instr(InstructionKind::Call {
        dest: None,
        target: CallTarget::Function(SymbolId::from_index(symbol)),
        args: args.iter().map(|arg| Operand::Local(*arg)).collect(),
    })
}

fn borrow_instr(arg_index: usize, local: LocalId) -> Instruction {
    instr(InstructionKind::Borrow { arg_index, local })
}

fn borrow_mut_instr(arg_index: usize, local: LocalId) -> Instruction {
    instr(InstructionKind::BorrowMut { arg_index, local })
}

fn end_borrow_instr(arg_index: usize, local: LocalId) -> Instruction {
    instr(InstructionKind::EndBorrow { arg_index, local })
}

fn field_load(
    dest: usize,
    object: LocalId,
    struct_symbol: usize,
    field_index: usize,
) -> Instruction {
    instr(InstructionKind::FieldLoad {
        dest: lid(dest),
        object: Operand::Local(object),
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

fn module_with(main: MirFunction, extra: Vec<MirFunction>) -> MirModule {
    let mut functions = extra;
    functions.push(main);
    MirModule {
        enums: Vec::new(),
        structs: all_structs(),
        functions,
        tests: Vec::new(),
    }
}

fn main_fn(locals: Vec<MirLocal>, blocks: Vec<BasicBlock>) -> MirFunction {
    func("main", MAIN_SYM, Vec::new(), locals, blocks, Type::void())
}

fn expect_valid(module: &MirModule) {
    verify_module(module).unwrap_or_else(|errors| panic!("module must verify: {errors:?}"));
}

/// Lifetime-only rejection: every diagnostic must be the P3.03
/// expiry diagnostic, proving no unrelated structural error fired.
fn expect_lifetime_invalid(module: &MirModule, label: &str) {
    let diagnostics = verify_module(module)
        .err()
        .unwrap_or_else(|| panic!("{label}: mutated MIR must not verify"));
    assert!(!diagnostics.is_empty(), "{label}");
    for diagnostic in &diagnostics {
        assert_eq!(
            diagnostic.code,
            DiagnosticCode::INVALID_MIR,
            "{label}: {diagnostic:?}"
        );
        assert!(
            diagnostic.message.contains("expired borrowed projection"),
            "{label}: expected only lifetime diagnostics, got {diagnostic:?}"
        );
    }
}

fn expect_lifetime_present(module: &MirModule, label: &str) {
    let diagnostics = verify_module(module)
        .err()
        .unwrap_or_else(|| panic!("{label}: mutated MIR must not verify"));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("expired borrowed projection")),
        "{label}: expected a lifetime diagnostic, got {diagnostics:?}"
    );
}

fn expect_invalid(module: &MirModule, label: &str) {
    let diagnostics = verify_module(module)
        .err()
        .unwrap_or_else(|| panic!("{label}: malformed MIR must not verify"));
    assert!(!diagnostics.is_empty(), "{label}");
    for diagnostic in &diagnostics {
        assert_eq!(
            diagnostic.code,
            DiagnosticCode::INVALID_MIR,
            "{label}: {diagnostic:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// Headline fixtures: mutate valid lowered MIR (never execute it).
// ---------------------------------------------------------------------------

fn lowered_function_pos(
    function: &MirFunction,
    predicate: impl Fn(&InstructionKind) -> bool,
) -> (usize, usize) {
    for (block_index, block) in function.blocks.iter().enumerate() {
        for (index, instruction) in block.instructions.iter().enumerate() {
            if predicate(&instruction.kind) {
                return (block_index, index);
            }
        }
    }
    panic!("instruction exists");
}

fn local_by_name(function: &MirFunction, name: &str) -> LocalId {
    function
        .locals
        .iter()
        .position(|local| local.name == name)
        .map(LocalId::from_index)
        .unwrap_or_else(|| panic!("local `{name}` exists"))
}

/// Inserts `Drop(owner)` plus the lowering-style flag retirement
/// (`$flag_N = false`) at one position, so the only remaining
/// diagnostics can be lifetime ones.
fn insert_owner_drop(
    module: &mut MirModule,
    function_name: &str,
    block_index: usize,
    at: usize,
    owner: LocalId,
) {
    let function = module
        .functions
        .iter_mut()
        .find(|function| function.name == function_name)
        .expect("function exists");
    let flag = function
        .locals
        .iter()
        .position(|local| local.name == format!("$flag_{}", owner.index()));
    let span = function.blocks[block_index].instructions[at].span;
    let mut inserted = vec![Instruction {
        kind: InstructionKind::Drop { local: owner },
        span,
    }];
    if let Some(flag) = flag {
        inserted.push(Instruction {
            kind: InstructionKind::Const {
                dest: lid(flag),
                value: ConstValue::Bool(false),
            },
            span,
        });
    }
    for (offset, instruction) in inserted.into_iter().enumerate() {
        function.blocks[block_index]
            .instructions
            .insert(at + offset, instruction);
    }
}

#[test]
fn lowered_field_view_expires_on_owner_drop_despite_intact_borrow_window() {
    let source = concat!(
        "struct Box:\n",
        "    text: string\n",
        "fn show(s: string):\n",
        "    print(s)\n",
        "fn main():\n",
        "    let box = Box { text: \"hi\" }\n",
        "    show(box.text)\n",
    );
    let base = lower_source(source);
    expect_valid(&base);

    // FieldLoad(view, box.text); Drop(box); Borrow(0,view);
    // Call(show,[view]); EndBorrow(0,view) — the P3.03 fixture.
    let mut module = base.clone();
    let main = module
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main");
    let (block_index, load_index) = lowered_function_pos(main, |kind| {
        matches!(kind, InstructionKind::FieldLoad { .. })
    });
    let owner = local_by_name(main, "box");
    insert_owner_drop(&mut module, "main", block_index, load_index + 1, owner);
    expect_lifetime_invalid(&module, "stale field view used by show after owner drop");
}

#[test]
fn lowered_index_view_expires_on_owner_drop() {
    let source = concat!(
        "fn main():\n",
        "    let strings = [\"a\", \"b\"]\n",
        "    print(strings[0])\n",
    );
    let base = lower_source(source);
    expect_valid(&base);

    let mut module = base.clone();
    let main = module
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main");
    let (block_index, load_index) = lowered_function_pos(main, |kind| {
        matches!(kind, InstructionKind::IndexLoad { .. })
    });
    let owner = local_by_name(main, "strings");
    insert_owner_drop(&mut module, "main", block_index, load_index + 1, owner);
    expect_lifetime_invalid(&module, "stale element view used after owner drop");
}

#[test]
fn lowered_nested_view_expires_transitively_on_outer_drop() {
    let source = concat!(
        "struct Inner:\n",
        "    text: string\n",
        "struct Outer:\n",
        "    inner: Inner\n",
        "fn main():\n",
        "    let outer = Outer { inner: Inner { text: \"hi\" } }\n",
        "    print(outer.inner.text)\n",
    );
    let base = lower_source(source);
    expect_valid(&base);

    // Drop before the inner load: the intermediate projection is
    // already expired when the text load reads it.
    let mut module = base.clone();
    {
        let main = module
            .functions
            .iter()
            .find(|function| function.name == "main")
            .expect("main");
        let (block_index, load_index) = lowered_function_pos(main, |kind| {
            matches!(kind, InstructionKind::FieldLoad { .. })
        });
        let owner = local_by_name(main, "outer");
        insert_owner_drop(&mut module, "main", block_index, load_index + 1, owner);
    }
    expect_lifetime_invalid(&module, "nested load through expired intermediate view");

    // Drop after both loads: the text view expires transitively.
    let mut module = base;
    let main = module
        .functions
        .iter()
        .find(|function| function.name == "main")
        .expect("main");
    let loads: Vec<(usize, usize)> = main
        .blocks
        .iter()
        .enumerate()
        .flat_map(|(block_index, block)| {
            block
                .instructions
                .iter()
                .enumerate()
                .filter(|(_, instruction)| {
                    matches!(instruction.kind, InstructionKind::FieldLoad { .. })
                })
                .map(move |(index, _)| (block_index, index))
        })
        .collect();
    assert_eq!(loads.len(), 2, "inner and text loads");
    let (block_index, second_load) = loads[1];
    let owner = local_by_name(main, "outer");
    insert_owner_drop(&mut module, "main", block_index, second_load + 1, owner);
    expect_lifetime_invalid(&module, "nested text view used after outer drop");
}

// ---------------------------------------------------------------------------
// Hand-built sequences for the remaining invalidation events.
// Locals are named in comments; block 0 is the entry unless noted.
// ---------------------------------------------------------------------------

fn field_drop_module(drop_owner: bool, view_is_borrowed: bool) -> MirModule {
    // 0 box: Box, 1 view: string, 2 tmp: string
    let view = if view_is_borrowed {
        bloc(string_ty(), "view")
    } else {
        // Forged metadata: provenance must come from the load.
        loc(string_ty(), "view")
    };
    let mut instructions = vec![
        instr(InstructionKind::StructAlloc {
            dest: lid(0),
            struct_symbol: SymbolId::from_index(BOX_SYM),
        }),
        make_string(2),
        instr(InstructionKind::FieldStore {
            object: lid(0),
            struct_symbol: SymbolId::from_index(BOX_SYM),
            field_index: 0,
            value: Operand::Local(lid(2)),
        }),
        field_load(1, lid(0), BOX_SYM, 0),
    ];
    if drop_owner {
        instructions.push(instr(InstructionKind::Drop { local: lid(0) }));
    }
    instructions.extend([
        borrow_instr(0, lid(1)),
        user_call(SHOW_SYM, &[lid(1)]),
        end_borrow_instr(0, lid(1)),
    ]);
    module_with(
        main_fn(
            vec![loc(box_ty(), "box"), view, loc(string_ty(), "tmp")],
            vec![block(instructions, ret_none())],
        ),
        vec![show_string_fn()],
    )
}

#[test]
fn field_view_expires_on_drop_and_forged_borrowed_flag_does_not_hide_it() {
    expect_valid(&field_drop_module(false, true));
    expect_lifetime_invalid(
        &field_drop_module(true, true),
        "field view used after owner drop",
    );
    expect_lifetime_invalid(
        &field_drop_module(true, false),
        "forged is_borrowed=false must not hide the stale view",
    );
}

fn index_drop_module(drop_owner: bool) -> MirModule {
    // 0 strings: [string; 2], 1 view: string, 2 tmp: string
    let mut instructions = vec![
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
    ];
    if drop_owner {
        instructions.push(instr(InstructionKind::Drop { local: lid(0) }));
    }
    instructions.push(print_instr(lid(1)));
    module_with(
        main_fn(
            vec![
                loc(strings_ty(), "strings"),
                bloc(string_ty(), "view"),
                loc(string_ty(), "tmp"),
            ],
            vec![block(instructions, ret_none())],
        ),
        Vec::new(),
    )
}

#[test]
fn index_view_expires_on_drop() {
    expect_valid(&index_drop_module(false));
    expect_lifetime_invalid(
        &index_drop_module(true),
        "element view used after owner drop",
    );
}

#[test]
fn owner_move_expires_views_but_fresh_load_from_the_destination_is_valid() {
    // 0 box, 1 view, 2 dest_box, 3 view2
    let stale = module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                bloc(string_ty(), "view"),
                loc(box_ty(), "dest"),
                bloc(string_ty(), "view2"),
            ],
            vec![block(
                vec![
                    instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(BOX_SYM),
                    }),
                    field_load(1, lid(0), BOX_SYM, 0),
                    instr(InstructionKind::Move {
                        dest: lid(2),
                        source: lid(0),
                    }),
                    print_instr(lid(1)),
                ],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    expect_lifetime_invalid(&stale, "view used after owner move");

    let fresh = module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                bloc(string_ty(), "view"),
                loc(box_ty(), "dest"),
                bloc(string_ty(), "view2"),
            ],
            vec![block(
                vec![
                    instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(BOX_SYM),
                    }),
                    instr(InstructionKind::Move {
                        dest: lid(2),
                        source: lid(0),
                    }),
                    field_load(3, lid(2), BOX_SYM, 0),
                    print_instr(lid(3)),
                ],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    expect_valid(&fresh);
}

#[test]
fn take_consumption_expires_views_of_the_consumed_owner() {
    // 0 box, 1 view, 2 take_tmp
    let module = module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                bloc(string_ty(), "view"),
                loc(box_ty(), "take_tmp"),
            ],
            vec![block(
                vec![
                    instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(BOX_SYM),
                    }),
                    field_load(1, lid(0), BOX_SYM, 0),
                    instr(InstructionKind::Move {
                        dest: lid(2),
                        source: lid(0),
                    }),
                    user_call(CONSUME_BOX_SYM, &[lid(2)]),
                    print_instr(lid(1)),
                ],
                ret_none(),
            )],
        ),
        vec![simple_callee(
            "consume_box",
            CONSUME_BOX_SYM,
            param(box_ty(), "b", ParamMode::Take),
        )],
    );
    expect_lifetime_invalid(&module, "view used after take consumption");
}

#[test]
fn consumed_store_expires_views_of_the_stored_value() {
    // 0 inner_value, 1 view, 2 outer, 3 text_tmp, 4 inner_view, 5 text_view
    let stale = module_with(
        main_fn(
            vec![
                loc(inner_ty(), "inner_value"),
                bloc(string_ty(), "view"),
                loc(outer_ty(), "outer"),
                loc(string_ty(), "text_tmp"),
                bloc(inner_ty(), "inner_view"),
                bloc(string_ty(), "text_view"),
            ],
            vec![block(
                vec![
                    instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(INNER_SYM),
                    }),
                    make_string(3),
                    instr(InstructionKind::FieldStore {
                        object: lid(0),
                        struct_symbol: SymbolId::from_index(INNER_SYM),
                        field_index: 0,
                        value: Operand::Local(lid(3)),
                    }),
                    field_load(1, lid(0), INNER_SYM, 0),
                    instr(InstructionKind::StructAlloc {
                        dest: lid(2),
                        struct_symbol: SymbolId::from_index(OUTER_SYM),
                    }),
                    instr(InstructionKind::FieldStore {
                        object: lid(2),
                        struct_symbol: SymbolId::from_index(OUTER_SYM),
                        field_index: 0,
                        value: Operand::Local(lid(0)),
                    }),
                    print_instr(lid(1)),
                ],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    expect_lifetime_invalid(&stale, "view used after its owner was stored");

    let fresh = module_with(
        main_fn(
            vec![
                loc(inner_ty(), "inner_value"),
                bloc(string_ty(), "view"),
                loc(outer_ty(), "outer"),
                loc(string_ty(), "text_tmp"),
                bloc(inner_ty(), "inner_view"),
                bloc(string_ty(), "text_view"),
            ],
            vec![block(
                vec![
                    instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(INNER_SYM),
                    }),
                    make_string(3),
                    instr(InstructionKind::FieldStore {
                        object: lid(0),
                        struct_symbol: SymbolId::from_index(INNER_SYM),
                        field_index: 0,
                        value: Operand::Local(lid(3)),
                    }),
                    instr(InstructionKind::StructAlloc {
                        dest: lid(2),
                        struct_symbol: SymbolId::from_index(OUTER_SYM),
                    }),
                    instr(InstructionKind::FieldStore {
                        object: lid(2),
                        struct_symbol: SymbolId::from_index(OUTER_SYM),
                        field_index: 0,
                        value: Operand::Local(lid(0)),
                    }),
                    field_load(4, lid(2), OUTER_SYM, 0),
                    field_load(5, lid(4), INNER_SYM, 0),
                    print_instr(lid(5)),
                ],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    expect_valid(&fresh);
}

fn derived_store_module(store_view: bool, drop_before_use: bool) -> MirModule {
    // Reviewer repro (P3.03 reviews 2–3): a forged plain string
    // view of `box.text` is stored through a fresh inner
    // projection into `out.inner.text`; the handle store itself
    // is rejected because the value carries provenance.
    // 0 box, 1 view (forged plain), 2 inner_init, 3 tmp, 4 out,
    // 5 inner_view, 6 fresh_inner, 7 stale, 8 owned_text
    let mut instructions = vec![
        instr(InstructionKind::StructAlloc {
            dest: lid(0),
            struct_symbol: SymbolId::from_index(BOX_SYM),
        }),
        field_load(1, lid(0), BOX_SYM, 0),
        instr(InstructionKind::StructAlloc {
            dest: lid(2),
            struct_symbol: SymbolId::from_index(INNER_SYM),
        }),
        make_string(3),
        instr(InstructionKind::FieldStore {
            object: lid(2),
            struct_symbol: SymbolId::from_index(INNER_SYM),
            field_index: 0,
            value: Operand::Local(lid(3)),
        }),
        instr(InstructionKind::StructAlloc {
            dest: lid(4),
            struct_symbol: SymbolId::from_index(OUTER_SYM),
        }),
        instr(InstructionKind::FieldStore {
            object: lid(4),
            struct_symbol: SymbolId::from_index(OUTER_SYM),
            field_index: 0,
            value: Operand::Local(lid(2)),
        }),
        field_load(5, lid(4), OUTER_SYM, 0),
    ];
    if store_view {
        instructions.push(instr(InstructionKind::FieldStore {
            object: lid(5),
            struct_symbol: SymbolId::from_index(INNER_SYM),
            field_index: 0,
            value: Operand::Local(lid(1)),
        }));
    } else {
        instructions.push(make_string(8));
        instructions.push(instr(InstructionKind::FieldStore {
            object: lid(5),
            struct_symbol: SymbolId::from_index(INNER_SYM),
            field_index: 0,
            value: Operand::Local(lid(8)),
        }));
    }
    if drop_before_use {
        instructions.push(instr(InstructionKind::Drop { local: lid(0) }));
    }
    instructions.extend([
        field_load(6, lid(4), OUTER_SYM, 0),
        field_load(7, lid(6), INNER_SYM, 0),
        print_instr(lid(7)),
    ]);
    if !drop_before_use {
        instructions.push(instr(InstructionKind::Drop { local: lid(0) }));
    }
    module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                loc(string_ty(), "view"),
                loc(inner_ty(), "inner_init"),
                loc(string_ty(), "tmp"),
                loc(outer_ty(), "out"),
                bloc(inner_ty(), "inner_view"),
                bloc(inner_ty(), "fresh_inner"),
                bloc(string_ty(), "stale"),
                loc(string_ty(), "owned_text"),
            ],
            vec![block(instructions, ret_none())],
        ),
        Vec::new(),
    )
}

#[test]
fn stored_view_rejected_at_store_field() {
    // Rejected at the store itself, regardless of drop timing.
    expect_lifetime_invalid(
        &derived_store_module(true, true),
        "derived handle stored into a container field",
    );
    expect_lifetime_invalid(
        &derived_store_module(true, false),
        "derived handle stored into a container field before owner loss",
    );
    // Storing an owned value (valid projected assignment
    // `o.inner.text = owned`, then a fresh load through `o`)
    // remains valid, with or without a later owner drop.
    expect_valid(&derived_store_module(false, true));
    expect_valid(&derived_store_module(false, false));
}

fn derived_index_store_module(store_view: bool, drop_before_use: bool) -> MirModule {
    // 0 box, 1 view (forged plain), 2 strings, 3 tmp, 4 fresh,
    // 5 owned_text
    let mut instructions = vec![
        instr(InstructionKind::StructAlloc {
            dest: lid(0),
            struct_symbol: SymbolId::from_index(BOX_SYM),
        }),
        field_load(1, lid(0), BOX_SYM, 0),
        instr(InstructionKind::ArrayAlloc {
            dest: lid(2),
            element: ArrayElement::Primitive(Primitive::String),
            length: 2,
        }),
        make_string(3),
        instr(InstructionKind::IndexStore {
            object: lid(2),
            index: Operand::Const(ConstValue::Int(0)),
            length: 2,
            value: Operand::Local(lid(3)),
        }),
    ];
    if store_view {
        instructions.push(instr(InstructionKind::IndexStore {
            object: lid(2),
            index: Operand::Const(ConstValue::Int(0)),
            length: 2,
            value: Operand::Local(lid(1)),
        }));
    } else {
        instructions.push(make_string(5));
        instructions.push(instr(InstructionKind::IndexStore {
            object: lid(2),
            index: Operand::Const(ConstValue::Int(0)),
            length: 2,
            value: Operand::Local(lid(5)),
        }));
    }
    if drop_before_use {
        instructions.push(instr(InstructionKind::Drop { local: lid(0) }));
    }
    instructions.extend([
        instr(InstructionKind::IndexLoad {
            dest: lid(4),
            object: Operand::Local(lid(2)),
            index: Operand::Const(ConstValue::Int(0)),
            length: 2,
        }),
        print_instr(lid(4)),
    ]);
    if !drop_before_use {
        instructions.push(instr(InstructionKind::Drop { local: lid(0) }));
    }
    module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                loc(string_ty(), "view"),
                loc(strings_ty(), "strings"),
                loc(string_ty(), "tmp"),
                bloc(string_ty(), "fresh"),
                loc(string_ty(), "owned_text"),
            ],
            vec![block(instructions, ret_none())],
        ),
        Vec::new(),
    )
}

#[test]
fn stored_view_rejected_at_store_index() {
    expect_lifetime_invalid(
        &derived_index_store_module(true, true),
        "derived handle stored into an array element",
    );
    expect_lifetime_invalid(
        &derived_index_store_module(true, false),
        "derived handle stored into an array element before owner loss",
    );
    expect_valid(&derived_index_store_module(false, true));
    expect_valid(&derived_index_store_module(false, false));
}

#[test]
fn stored_view_overwrite_scenario_rejected_at_first_store() {
    // 0 box, 1 view (forged plain), 2 out, 3 inner_view, 4 owned,
    // 5 fresh. Storing the view and later overwriting the same
    // field would free the stored alias while `box` still points
    // at it; the first store is already rejected.
    let module = module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                loc(string_ty(), "view"),
                loc(outer_ty(), "out"),
                bloc(inner_ty(), "inner_view"),
                loc(string_ty(), "owned"),
                bloc(string_ty(), "fresh"),
            ],
            vec![block(
                vec![
                    instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(BOX_SYM),
                    }),
                    field_load(1, lid(0), BOX_SYM, 0),
                    instr(InstructionKind::StructAlloc {
                        dest: lid(2),
                        struct_symbol: SymbolId::from_index(OUTER_SYM),
                    }),
                    field_load(3, lid(2), OUTER_SYM, 0),
                    instr(InstructionKind::FieldStore {
                        object: lid(3),
                        struct_symbol: SymbolId::from_index(INNER_SYM),
                        field_index: 0,
                        value: Operand::Local(lid(1)),
                    }),
                    make_string(4),
                    instr(InstructionKind::FieldStore {
                        object: lid(3),
                        struct_symbol: SymbolId::from_index(INNER_SYM),
                        field_index: 0,
                        value: Operand::Local(lid(4)),
                    }),
                    field_load(5, lid(0), BOX_SYM, 0),
                    print_instr(lid(5)),
                ],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    expect_lifetime_invalid(&module, "stored view later overwritten in its slot");
}

fn consume_string_fn() -> MirFunction {
    func(
        "consume_string",
        CONSUME_STRING_SYM,
        vec![lid(0)],
        vec![param(string_ty(), "s", ParamMode::Take)],
        vec![block(vec![print_instr(lid(0))], ret_none())],
        Type::void(),
    )
}

fn replace_string_fn() -> MirFunction {
    simple_callee(
        "replace_string",
        REPLACE_STRING_SYM,
        param(string_ty(), "s", ParamMode::Mut),
    )
}

fn derived_call_module(take: bool) -> MirModule {
    // 0 box, 1 view (forged plain), 2 tmp, 3 fresh. The derived
    // string view is consumed (`take`) or replaced (`mut`) by the
    // callee; a fresh projection from `box` afterwards must not
    // verify.
    let mut instructions = vec![
        instr(InstructionKind::StructAlloc {
            dest: lid(0),
            struct_symbol: SymbolId::from_index(BOX_SYM),
        }),
        make_string(2),
        instr(InstructionKind::FieldStore {
            object: lid(0),
            struct_symbol: SymbolId::from_index(BOX_SYM),
            field_index: 0,
            value: Operand::Local(lid(2)),
        }),
        field_load(1, lid(0), BOX_SYM, 0),
    ];
    if take {
        instructions.push(user_call(CONSUME_STRING_SYM, &[lid(1)]));
    } else {
        instructions.extend([
            borrow_mut_instr(0, lid(1)),
            user_call(REPLACE_STRING_SYM, &[lid(1)]),
            end_borrow_instr(0, lid(1)),
        ]);
    }
    instructions.extend([field_load(3, lid(0), BOX_SYM, 0), print_instr(lid(3))]);
    module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                loc(string_ty(), "view"),
                loc(string_ty(), "tmp"),
                bloc(string_ty(), "fresh"),
            ],
            vec![block(instructions, ret_none())],
        ),
        vec![if take {
            consume_string_fn()
        } else {
            replace_string_fn()
        }],
    )
}

#[test]
fn derived_take_and_mut_arguments_rejected_owner_take_and_receiver_valid() {
    expect_lifetime_invalid(
        &derived_call_module(true),
        "derived view passed to take, then fresh owner projection",
    );
    expect_lifetime_invalid(
        &derived_call_module(false),
        "derived view passed to ordinary mut, then fresh owner projection",
    );

    // Positive control: an owned string moved into a `take`
    // temporary (empty roots) remains accepted, as does passing
    // the owner directly.
    for via_temp in [false, true] {
        let mut instructions = vec![make_string(0)];
        let arg = if via_temp {
            instructions.push(instr(InstructionKind::Move {
                dest: lid(1),
                source: lid(0),
            }));
            lid(1)
        } else {
            lid(0)
        };
        instructions.push(user_call(CONSUME_STRING_SYM, &[arg]));
        let module = module_with(
            main_fn(
                vec![loc(string_ty(), "owner"), loc(string_ty(), "take_tmp")],
                vec![block(instructions, ret_none())],
            ),
            vec![consume_string_fn()],
        );
        expect_valid(&module);
    }

    // Positive control: a projected `mut self` receiver carries
    // provenance but is exempt — the receiver slot is never
    // replaced — and a fresh reload through the owner afterwards
    // remains valid.
    let receiver_module = module_with(
        main_fn(
            vec![
                loc(outer_ty(), "out"),
                bloc(inner_ty(), "inner_view"),
                bloc(inner_ty(), "inner2"),
                bloc(string_ty(), "text2"),
            ],
            vec![block(
                vec![
                    instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(OUTER_SYM),
                    }),
                    field_load(1, lid(0), OUTER_SYM, 0),
                    borrow_mut_instr(0, lid(1)),
                    user_call(BUMP_INNER_SYM, &[lid(1)]),
                    end_borrow_instr(0, lid(1)),
                    field_load(2, lid(0), OUTER_SYM, 0),
                    field_load(3, lid(2), INNER_SYM, 0),
                    print_instr(lid(3)),
                ],
                ret_none(),
            )],
        ),
        vec![simple_callee(
            "Inner.bump",
            BUMP_INNER_SYM,
            param(inner_ty(), "self", ParamMode::MutReceiver),
        )],
    );
    expect_valid(&receiver_module);
}

fn flag_prune_module(flag_name: &str) -> MirModule {
    // 0 box, 1 view, 2 flag, 3 tmp. The flag is retired to false
    // and guards a Drop of the owner on the then edge; the view
    // is used at the join. Genuine pruning keeps the drop edge
    // unreachable, so the use stays valid.
    module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                bloc(string_ty(), "view"),
                loc(bool_ty(), flag_name),
                loc(string_ty(), "tmp"),
            ],
            vec![
                block(
                    vec![
                        instr(InstructionKind::StructAlloc {
                            dest: lid(0),
                            struct_symbol: SymbolId::from_index(BOX_SYM),
                        }),
                        make_string(3),
                        instr(InstructionKind::FieldStore {
                            object: lid(0),
                            struct_symbol: SymbolId::from_index(BOX_SYM),
                            field_index: 0,
                            value: Operand::Local(lid(3)),
                        }),
                        field_load(1, lid(0), BOX_SYM, 0),
                        instr(InstructionKind::Const {
                            dest: lid(2),
                            value: ConstValue::Bool(false),
                        }),
                    ],
                    branch(lid(2), 1, 2),
                ),
                block(
                    vec![
                        instr(InstructionKind::Drop { local: lid(0) }),
                        instr(InstructionKind::Const {
                            dest: lid(2),
                            value: ConstValue::Bool(false),
                        }),
                    ],
                    goto(2),
                ),
                block(vec![print_instr(lid(1))], ret_none()),
            ],
        ),
        Vec::new(),
    )
}

#[test]
fn genuine_flag_pruning_and_forged_flag_name_in_verifier() {
    // A real `$flag_0` (bool, distinct in-range target) with a
    // statically known false value prunes the guarded drop.
    expect_valid(&flag_prune_module("$flag_0"));
    // `$flag_99` names no local here, so it is not an actual flag
    // local: the drop edge stays reachable and the join expires.
    expect_lifetime_invalid(
        &flag_prune_module("$flag_99"),
        "drop edge behind a forged flag name must stay reachable",
    );
}

#[test]
fn replacement_by_store_expires_views_including_nested_and_sibling_paths() {
    // Field replacement on the same path.
    let field = module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                bloc(string_ty(), "view"),
                loc(string_ty(), "new_text"),
            ],
            vec![block(
                vec![
                    instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(BOX_SYM),
                    }),
                    field_load(1, lid(0), BOX_SYM, 0),
                    make_string(2),
                    instr(InstructionKind::FieldStore {
                        object: lid(0),
                        struct_symbol: SymbolId::from_index(BOX_SYM),
                        field_index: 0,
                        value: Operand::Local(lid(2)),
                    }),
                    print_instr(lid(1)),
                ],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    expect_lifetime_invalid(&field, "view used after field replacement");

    // Whole-root rule: replacing a sibling field also ends views
    // of the same root (ADR-005 alias unit).
    let sibling = module_with(
        main_fn(
            vec![loc(box_ty(), "box"), bloc(string_ty(), "view")],
            vec![block(
                vec![
                    instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(BOX_SYM),
                    }),
                    field_load(1, lid(0), BOX_SYM, 0),
                    instr(InstructionKind::FieldStore {
                        object: lid(0),
                        struct_symbol: SymbolId::from_index(BOX_SYM),
                        field_index: 1,
                        value: Operand::Const(ConstValue::Int(7)),
                    }),
                    print_instr(lid(1)),
                ],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    expect_lifetime_invalid(&sibling, "view used after sibling replacement");

    // Element replacement.
    let element = module_with(
        main_fn(
            vec![
                loc(strings_ty(), "strings"),
                bloc(string_ty(), "view"),
                loc(string_ty(), "new_text"),
            ],
            vec![block(
                vec![
                    instr(InstructionKind::ArrayAlloc {
                        dest: lid(0),
                        element: ArrayElement::Primitive(Primitive::String),
                        length: 2,
                    }),
                    instr(InstructionKind::IndexLoad {
                        dest: lid(1),
                        object: Operand::Local(lid(0)),
                        index: Operand::Const(ConstValue::Int(0)),
                        length: 2,
                    }),
                    make_string(2),
                    instr(InstructionKind::IndexStore {
                        object: lid(0),
                        index: Operand::Const(ConstValue::Int(0)),
                        length: 2,
                        value: Operand::Local(lid(2)),
                    }),
                    print_instr(lid(1)),
                ],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    expect_lifetime_invalid(&element, "view used after element replacement");

    // Nested replacement through an intermediate view.
    // 0 outer, 1 inner_view, 2 text_view, 3 new_text
    let nested = module_with(
        main_fn(
            vec![
                loc(outer_ty(), "outer"),
                bloc(inner_ty(), "inner_view"),
                bloc(string_ty(), "text_view"),
                loc(string_ty(), "new_text"),
            ],
            vec![block(
                vec![
                    instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(OUTER_SYM),
                    }),
                    field_load(1, lid(0), OUTER_SYM, 0),
                    field_load(2, lid(1), INNER_SYM, 0),
                    make_string(3),
                    instr(InstructionKind::FieldStore {
                        object: lid(1),
                        struct_symbol: SymbolId::from_index(INNER_SYM),
                        field_index: 0,
                        value: Operand::Local(lid(3)),
                    }),
                    print_instr(lid(2)),
                ],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    expect_lifetime_invalid(&nested, "nested view used after replacement");
}

#[test]
fn drop_then_reinitialisation_does_not_resurrect_old_views() {
    // 0 box, 1 view, 2 new_box, 3 view2
    let locals = || {
        vec![
            loc(box_ty(), "box"),
            bloc(string_ty(), "view"),
            loc(box_ty(), "new_box"),
            bloc(string_ty(), "view2"),
        ]
    };
    let stale = module_with(
        main_fn(
            locals(),
            vec![block(
                vec![
                    instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(BOX_SYM),
                    }),
                    field_load(1, lid(0), BOX_SYM, 0),
                    instr(InstructionKind::Drop { local: lid(0) }),
                    instr(InstructionKind::StructAlloc {
                        dest: lid(2),
                        struct_symbol: SymbolId::from_index(BOX_SYM),
                    }),
                    instr(InstructionKind::Move {
                        dest: lid(0),
                        source: lid(2),
                    }),
                    print_instr(lid(1)),
                ],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    expect_lifetime_invalid(
        &stale,
        "old view must stay expired after owner reinitialisation",
    );

    let fresh = module_with(
        main_fn(
            locals(),
            vec![block(
                vec![
                    instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(BOX_SYM),
                    }),
                    field_load(1, lid(0), BOX_SYM, 0),
                    instr(InstructionKind::Drop { local: lid(0) }),
                    instr(InstructionKind::StructAlloc {
                        dest: lid(2),
                        struct_symbol: SymbolId::from_index(BOX_SYM),
                    }),
                    instr(InstructionKind::Move {
                        dest: lid(0),
                        source: lid(2),
                    }),
                    field_load(3, lid(0), BOX_SYM, 0),
                    print_instr(lid(3)),
                ],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    expect_valid(&fresh);
}

#[test]
fn mut_calls_expire_contents_views_but_the_owner_and_fresh_loads_stay_valid() {
    // 0 box, 1 view, 2 view_after
    let locals = || {
        vec![
            loc(box_ty(), "box"),
            bloc(string_ty(), "view"),
            bloc(string_ty(), "view_after"),
        ]
    };
    let alloc = || {
        instr(InstructionKind::StructAlloc {
            dest: lid(0),
            struct_symbol: SymbolId::from_index(BOX_SYM),
        })
    };

    // Ordinary `mut`: the callee may replace the caller's slot.
    let stale_mut = module_with(
        main_fn(
            locals(),
            vec![block(
                vec![
                    alloc(),
                    field_load(1, lid(0), BOX_SYM, 0),
                    borrow_mut_instr(0, lid(0)),
                    user_call(REPLACE_BOX_SYM, &[lid(0)]),
                    end_borrow_instr(0, lid(0)),
                    print_instr(lid(1)),
                ],
                ret_none(),
            )],
        ),
        vec![simple_callee(
            "replace_box",
            REPLACE_BOX_SYM,
            param(box_ty(), "b", ParamMode::Mut),
        )],
    );
    expect_lifetime_invalid(&stale_mut, "view used after replacing mut call");

    let fresh_mut = module_with(
        main_fn(
            locals(),
            vec![block(
                vec![
                    alloc(),
                    borrow_mut_instr(0, lid(0)),
                    user_call(REPLACE_BOX_SYM, &[lid(0)]),
                    end_borrow_instr(0, lid(0)),
                    field_load(2, lid(0), BOX_SYM, 0),
                    print_instr(lid(2)),
                ],
                ret_none(),
            )],
        ),
        vec![simple_callee(
            "replace_box",
            REPLACE_BOX_SYM,
            param(box_ty(), "b", ParamMode::Mut),
        )],
    );
    expect_valid(&fresh_mut);

    // `mut self` receiver: contents may change, the slot may not
    // be replaced, so the owner stays usable and a fresh load
    // after the call is valid; a pre-call contents view is not.
    let stale_receiver = module_with(
        main_fn(
            locals(),
            vec![block(
                vec![
                    alloc(),
                    field_load(1, lid(0), BOX_SYM, 0),
                    borrow_mut_instr(0, lid(0)),
                    user_call(BUMP_BOX_SYM, &[lid(0)]),
                    end_borrow_instr(0, lid(0)),
                    print_instr(lid(1)),
                ],
                ret_none(),
            )],
        ),
        vec![simple_callee(
            "Box.bump",
            BUMP_BOX_SYM,
            param(box_ty(), "self", ParamMode::MutReceiver),
        )],
    );
    expect_lifetime_invalid(
        &stale_receiver,
        "contents view used after mutating receiver call",
    );

    let fresh_receiver = module_with(
        main_fn(
            locals(),
            vec![block(
                vec![
                    alloc(),
                    borrow_mut_instr(0, lid(0)),
                    user_call(BUMP_BOX_SYM, &[lid(0)]),
                    end_borrow_instr(0, lid(0)),
                    field_load(2, lid(0), BOX_SYM, 0),
                    print_instr(lid(2)),
                ],
                ret_none(),
            )],
        ),
        vec![simple_callee(
            "Box.bump",
            BUMP_BOX_SYM,
            param(box_ty(), "self", ParamMode::MutReceiver),
        )],
    );
    expect_valid(&fresh_receiver);

    // A read call does not end a projection's lifetime.
    let read_call = module_with(
        main_fn(
            locals(),
            vec![block(
                vec![
                    alloc(),
                    field_load(1, lid(0), BOX_SYM, 0),
                    borrow_instr(0, lid(0)),
                    user_call(SHOW_BOX_SYM, &[lid(0)]),
                    end_borrow_instr(0, lid(0)),
                    print_instr(lid(1)),
                ],
                ret_none(),
            )],
        ),
        vec![simple_callee(
            "show_box",
            SHOW_BOX_SYM,
            param(box_ty(), "b", ParamMode::Read),
        )],
    );
    expect_valid(&read_call);
}

#[test]
fn projected_mut_receiver_call_then_fresh_reload_is_valid() {
    // 0 outer, 1 inner_view, 2 text_view, 3 inner_view2, 4 text_view2
    let locals = || {
        vec![
            loc(outer_ty(), "outer"),
            bloc(inner_ty(), "inner_view"),
            bloc(string_ty(), "text_view"),
            bloc(inner_ty(), "inner_view2"),
            bloc(string_ty(), "text_view2"),
        ]
    };
    let callee = || {
        simple_callee(
            "Inner.bump",
            BUMP_INNER_SYM,
            param(inner_ty(), "self", ParamMode::MutReceiver),
        )
    };
    let header = || {
        vec![
            instr(InstructionKind::StructAlloc {
                dest: lid(0),
                struct_symbol: SymbolId::from_index(OUTER_SYM),
            }),
            field_load(1, lid(0), OUTER_SYM, 0),
            borrow_mut_instr(0, lid(1)),
            user_call(BUMP_INNER_SYM, &[lid(1)]),
            end_borrow_instr(0, lid(1)),
        ]
    };

    let mut fresh_instructions = header();
    fresh_instructions.extend([
        field_load(3, lid(0), OUTER_SYM, 0),
        field_load(4, lid(3), INNER_SYM, 0),
        print_instr(lid(4)),
    ]);
    let fresh = module_with(
        main_fn(locals(), vec![block(fresh_instructions, ret_none())]),
        vec![callee()],
    );
    expect_valid(&fresh);

    let mut stale_instructions = header();
    stale_instructions.extend([field_load(2, lid(1), INNER_SYM, 0), print_instr(lid(2))]);
    let stale = module_with(
        main_fn(locals(), vec![block(stale_instructions, ret_none())]),
        vec![callee()],
    );
    expect_lifetime_invalid(
        &stale,
        "old projected receiver view used after mutating call",
    );
}

fn join_module(invalidate_then: bool) -> MirModule {
    // 0 box, 1 view, 2 flag
    let then_instructions = if invalidate_then {
        vec![instr(InstructionKind::Drop { local: lid(0) })]
    } else {
        vec![]
    };
    module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                bloc(string_ty(), "view"),
                loc(bool_ty(), "flag"),
            ],
            vec![
                block(
                    vec![
                        instr(InstructionKind::StructAlloc {
                            dest: lid(0),
                            struct_symbol: SymbolId::from_index(BOX_SYM),
                        }),
                        field_load(1, lid(0), BOX_SYM, 0),
                        instr(InstructionKind::Const {
                            dest: lid(2),
                            value: ConstValue::Bool(true),
                        }),
                    ],
                    branch(lid(2), 1, 2),
                ),
                block(then_instructions, goto(3)),
                block(Vec::new(), goto(3)),
                block(vec![print_instr(lid(1))], ret_none()),
            ],
        ),
        Vec::new(),
    )
}

#[test]
fn one_invalid_predecessor_at_a_join_expires_the_view() {
    expect_valid(&join_module(false));
    expect_lifetime_invalid(
        &join_module(true),
        "view used after join with dropping predecessor",
    );
}

fn exclusive_flag_module(callee: MirFunction, drop_owner: bool, reload: bool) -> MirModule {
    // Reviewer repro (P3.03 review 1): %2 is a forged drop-flag
    // local for %0 passed as an exclusive call argument. The
    // callee may replace it, so its known `true` value must not
    // prune the else edge (bb3) that drops the owner.
    //   bb0: StructAlloc %0; FieldLoad %1 = %0.text; Const %2 = true; Goto bb1
    //   bb1: BorrowMut(0,%2); Call set_false([%2]); EndBorrow(0,%2);
    //        Branch %2 -> bb2 / bb3
    //   bb2: Goto bb4
    //   bb3: [Drop %0]; Goto bb4
    //   bb4: Print(%1)  (or a fresh FieldLoad %3 = %0.text; Print(%3))
    let drop_instructions = if drop_owner {
        vec![instr(InstructionKind::Drop { local: lid(0) })]
    } else {
        Vec::new()
    };
    let join_instructions = if reload {
        vec![field_load(3, lid(0), BOX_SYM, 0), print_instr(lid(3))]
    } else {
        vec![print_instr(lid(1))]
    };
    let symbol = callee.symbol.expect("callee symbol");
    let symbol_index = symbol.index();
    module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                bloc(string_ty(), "view"),
                loc(bool_ty(), "$flag_0"),
                bloc(string_ty(), "view2"),
            ],
            vec![
                block(
                    vec![
                        instr(InstructionKind::StructAlloc {
                            dest: lid(0),
                            struct_symbol: SymbolId::from_index(BOX_SYM),
                        }),
                        field_load(1, lid(0), BOX_SYM, 0),
                        instr(InstructionKind::Const {
                            dest: lid(2),
                            value: ConstValue::Bool(true),
                        }),
                    ],
                    goto(1),
                ),
                block(
                    vec![
                        borrow_mut_instr(0, lid(2)),
                        user_call(symbol_index, &[lid(2)]),
                        end_borrow_instr(0, lid(2)),
                    ],
                    branch(lid(2), 2, 3),
                ),
                block(Vec::new(), goto(4)),
                block(drop_instructions, goto(4)),
                block(join_instructions, ret_none()),
            ],
        ),
        vec![callee],
    )
}

#[test]
fn exclusive_call_cannot_prune_the_owner_drop_edge_through_a_forged_flag() {
    // `set_false(mut b: bool)` writes its parameter false; a
    // `mut self` bool receiver may not write its own slot, so its
    // body is empty — the caller-side transition must still treat
    // both exclusive modes as replacing the argument slot.
    let callees = [
        func(
            "set_false",
            SET_FALSE_SYM,
            vec![lid(0)],
            vec![param(bool_ty(), "b", ParamMode::Mut)],
            vec![block(
                vec![instr(InstructionKind::Const {
                    dest: lid(0),
                    value: ConstValue::Bool(false),
                })],
                ret_none(),
            )],
            Type::void(),
        ),
        func(
            "Flag.set_false",
            SET_FALSE_RECEIVER_SYM,
            vec![lid(0)],
            vec![param(bool_ty(), "self", ParamMode::MutReceiver)],
            vec![block(Vec::new(), ret_none())],
            Type::void(),
        ),
    ];
    for callee in callees {
        expect_lifetime_invalid(
            &exclusive_flag_module(callee.clone(), true, false),
            "stale view behind a drop edge pruned by a stale flag value",
        );
        // Positive controls: without the drop the view is live on
        // both edges, and a fresh reload after the call is valid.
        expect_valid(&exclusive_flag_module(callee.clone(), false, false));
        expect_valid(&exclusive_flag_module(callee, false, true));
    }
}

#[test]
fn branch_reload_on_every_predecessor_is_valid() {
    // 0 box, 1 view, 2 flag; both arms reload the same view local.
    let module = module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                bloc(string_ty(), "view"),
                loc(bool_ty(), "flag"),
            ],
            vec![
                block(
                    vec![
                        instr(InstructionKind::StructAlloc {
                            dest: lid(0),
                            struct_symbol: SymbolId::from_index(BOX_SYM),
                        }),
                        instr(InstructionKind::Const {
                            dest: lid(2),
                            value: ConstValue::Bool(true),
                        }),
                    ],
                    branch(lid(2), 1, 2),
                ),
                block(vec![field_load(1, lid(0), BOX_SYM, 0)], goto(3)),
                block(vec![field_load(1, lid(0), BOX_SYM, 0)], goto(3)),
                block(vec![print_instr(lid(1))], ret_none()),
            ],
        ),
        Vec::new(),
    );
    expect_valid(&module);
}

fn loop_module(body: Vec<Instruction>) -> MirModule {
    // 0 box, 1 view, 2 cond (parameter)
    module_with(
        func(
            "main",
            MAIN_SYM,
            vec![lid(2)],
            vec![
                loc(box_ty(), "box"),
                bloc(string_ty(), "view"),
                param(bool_ty(), "cond", ParamMode::Read),
            ],
            vec![
                block(
                    vec![instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(BOX_SYM),
                    })],
                    goto(1),
                ),
                block(
                    vec![field_load(1, lid(0), BOX_SYM, 0), print_instr(lid(1))],
                    branch(lid(2), 2, 3),
                ),
                block(body, goto(1)),
                block(Vec::new(), ret_none()),
            ],
            Type::void(),
        ),
        Vec::new(),
    )
}

#[test]
fn loop_reload_each_iteration_is_valid_even_after_reinitialising_the_owner() {
    expect_valid(&loop_module(Vec::new()));
    expect_valid(&loop_module(vec![
        instr(InstructionKind::Drop { local: lid(0) }),
        instr(InstructionKind::StructAlloc {
            dest: lid(0),
            struct_symbol: SymbolId::from_index(BOX_SYM),
        }),
    ]));
}

#[test]
fn stale_loop_backedge_reaches_the_use_on_the_next_iteration() {
    // The view is loaded once before the loop and the body drops
    // the owner, so the back edge carries an expired view into
    // the header use. (The definite-initialisation flow may also
    // complain about the abstract repeated drop; the lifetime
    // diagnostic must be present.)
    let module = func(
        "main",
        MAIN_SYM,
        vec![lid(2)],
        vec![
            loc(box_ty(), "box"),
            bloc(string_ty(), "view"),
            param(bool_ty(), "cond", ParamMode::Read),
        ],
        vec![
            block(
                vec![
                    instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(BOX_SYM),
                    }),
                    field_load(1, lid(0), BOX_SYM, 0),
                ],
                goto(1),
            ),
            block(vec![print_instr(lid(1))], branch(lid(2), 2, 3)),
            block(
                vec![instr(InstructionKind::Drop { local: lid(0) })],
                goto(1),
            ),
            block(Vec::new(), ret_none()),
        ],
        Type::void(),
    );
    let module = module_with(module, Vec::new());
    expect_lifetime_present(&module, "stale view looping back to its use");
}

#[test]
fn scalar_snapshot_clone_and_deep_copies_survive_owner_drop() {
    // Scalar FieldLoad snapshot: 0 box, 1 scalar_view (int)
    let scalar = module_with(
        main_fn(
            vec![loc(box_ty(), "box"), bloc(int_ty(), "scalar")],
            vec![block(
                vec![
                    instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(BOX_SYM),
                    }),
                    field_load(1, lid(0), BOX_SYM, 1),
                    instr(InstructionKind::Drop { local: lid(0) }),
                    print_instr(lid(1)),
                ],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    expect_valid(&scalar);

    // Clone: 0 box, 1 view, 2 cloned
    let cloned = module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                bloc(string_ty(), "view"),
                loc(string_ty(), "cloned"),
            ],
            vec![block(
                vec![
                    instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(BOX_SYM),
                    }),
                    field_load(1, lid(0), BOX_SYM, 0),
                    instr(InstructionKind::Clone {
                        dest: lid(2),
                        source: Operand::Local(lid(1)),
                    }),
                    instr(InstructionKind::Drop { local: lid(0) }),
                    print_instr(lid(2)),
                ],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    expect_valid(&cloned);

    // Copy of a heap value deep-copies on both backends (the
    // lowering used for array-repeat elements), so the copy is an
    // independent owner: 0 box, 1 view, 2 copied.
    let copied = module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                bloc(string_ty(), "view"),
                loc(string_ty(), "copied"),
            ],
            vec![block(
                vec![
                    instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(BOX_SYM),
                    }),
                    field_load(1, lid(0), BOX_SYM, 0),
                    instr(InstructionKind::Copy {
                        dest: lid(2),
                        source: Operand::Local(lid(1)),
                    }),
                    instr(InstructionKind::Drop { local: lid(0) }),
                    print_instr(lid(2)),
                ],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    expect_valid(&copied);
}

#[test]
fn copy_aggregate_load_is_a_view_until_copied() {
    // 0 holder: HolderPoint, 1 p_view: Point, 2 p_copy: Point, 3 x: int
    let locals = || {
        vec![
            loc(
                Type::Struct(SymbolId::from_index(HOLDER_POINT_SYM)),
                "holder",
            ),
            bloc(point_ty(), "p_view"),
            loc(point_ty(), "p_copy"),
            bloc(int_ty(), "x"),
        ]
    };
    let copied = module_with(
        main_fn(
            locals(),
            vec![block(
                vec![
                    instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(HOLDER_POINT_SYM),
                    }),
                    field_load(1, lid(0), HOLDER_POINT_SYM, 0),
                    instr(InstructionKind::Copy {
                        dest: lid(2),
                        source: Operand::Local(lid(1)),
                    }),
                    instr(InstructionKind::Drop { local: lid(0) }),
                    field_load(3, lid(2), POINT_SYM, 0),
                    print_instr(lid(3)),
                ],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    expect_valid(&copied);

    // Without the deep Copy, the Copy-aggregate load is still a
    // handle view of the holder and expires with it.
    let stale = module_with(
        main_fn(
            locals(),
            vec![block(
                vec![
                    instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(HOLDER_POINT_SYM),
                    }),
                    field_load(1, lid(0), HOLDER_POINT_SYM, 0),
                    instr(InstructionKind::Drop { local: lid(0) }),
                    field_load(3, lid(1), POINT_SYM, 0),
                    print_instr(lid(3)),
                ],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    expect_lifetime_invalid(&stale, "copy-aggregate view used after holder drop");
}

#[test]
fn moved_view_alias_expires_with_the_original_owner() {
    // 0 box, 1 view (forged plain local), 2 moved_view
    let module = module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                loc(string_ty(), "view"),
                loc(string_ty(), "moved"),
            ],
            vec![block(
                vec![
                    instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(BOX_SYM),
                    }),
                    field_load(1, lid(0), BOX_SYM, 0),
                    instr(InstructionKind::Move {
                        dest: lid(2),
                        source: lid(1),
                    }),
                    instr(InstructionKind::Drop { local: lid(0) }),
                    print_instr(lid(2)),
                ],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    expect_lifetime_invalid(&module, "moved alias of a view used after owner drop");
}

#[test]
fn returning_an_expired_view_is_an_offending_use() {
    // A dedicated returning function `get_text`.
    let build = |drop_owner: bool| {
        let mut instructions = vec![
            instr(InstructionKind::StructAlloc {
                dest: lid(0),
                struct_symbol: SymbolId::from_index(BOX_SYM),
            }),
            field_load(1, lid(0), BOX_SYM, 0),
        ];
        if drop_owner {
            instructions.push(instr(InstructionKind::Drop { local: lid(0) }));
        }
        func(
            "get_text",
            106,
            Vec::new(),
            vec![loc(box_ty(), "box"), bloc(string_ty(), "view")],
            vec![block(
                instructions,
                TerminatorKind::Return {
                    value: Some(Operand::Local(lid(1))),
                },
            )],
            string_ty(),
        )
    };
    // P3.05: a still-live view returned by value is now a live
    // borrow escape (distinct E9000 message at the Return), while
    // the expired case keeps the exact P3.03 expiry diagnostic.
    let live = verify_module(&module_with(build(false), Vec::new()))
        .err()
        .unwrap_or_else(|| panic!("live view return must not verify"));
    assert!(
        live.iter().all(|d| d.code == DiagnosticCode::INVALID_MIR)
            && live
                .iter()
                .any(|d| d.message.contains("live borrowed view")),
        "live view returned before owner drop: {live:?}"
    );
    let expired = verify_module(&module_with(build(true), Vec::new()))
        .err()
        .unwrap_or_else(|| panic!("expired view return must not verify"));
    assert!(
        expired
            .iter()
            .all(|d| d.code == DiagnosticCode::INVALID_MIR)
            && expired
                .iter()
                .any(|d| d.message.contains("expired borrowed projection"))
            && expired
                .iter()
                .any(|d| d.message.contains("cannot return borrowed local")),
        "expired view returned after owner drop: {expired:?}"
    );
}

#[test]
fn unreachable_stale_uses_are_outside_the_reachable_analysis() {
    let module = module_with(
        main_fn(
            vec![loc(box_ty(), "box"), bloc(string_ty(), "view")],
            vec![
                block(
                    vec![
                        instr(InstructionKind::StructAlloc {
                            dest: lid(0),
                            struct_symbol: SymbolId::from_index(BOX_SYM),
                        }),
                        field_load(1, lid(0), BOX_SYM, 0),
                        instr(InstructionKind::Drop { local: lid(0) }),
                    ],
                    ret_none(),
                ),
                block(
                    vec![print_instr(lid(1))],
                    TerminatorKind::Trap {
                        kind: TrapKind::Unreachable,
                    },
                ),
            ],
        ),
        Vec::new(),
    );
    expect_valid(&module);
}

#[test]
fn malformed_locals_blocks_and_forged_metadata_reject_without_panicking() {
    // FieldLoad destination is not a defined local.
    let bad_dest = module_with(
        main_fn(
            vec![loc(box_ty(), "box")],
            vec![block(
                vec![
                    instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(BOX_SYM),
                    }),
                    instr(InstructionKind::FieldLoad {
                        dest: lid(999),
                        object: Operand::Local(lid(0)),
                        struct_symbol: SymbolId::from_index(BOX_SYM),
                        field_index: 0,
                    }),
                ],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    expect_invalid(&bad_dest, "field load dest 999");

    // FieldLoad object is not a defined local.
    let bad_object = module_with(
        main_fn(
            vec![bloc(string_ty(), "view")],
            vec![block(vec![field_load(0, lid(999), BOX_SYM, 0)], ret_none())],
        ),
        Vec::new(),
    );
    expect_invalid(&bad_object, "field load object 999");

    // IndexLoad object is not a defined local.
    let bad_index_object = module_with(
        main_fn(
            vec![bloc(string_ty(), "view")],
            vec![block(
                vec![instr(InstructionKind::IndexLoad {
                    dest: lid(0),
                    object: Operand::Local(lid(999)),
                    index: Operand::Const(ConstValue::Int(0)),
                    length: 2,
                })],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    expect_invalid(&bad_index_object, "index load object 999");

    // Unknown field index.
    let bad_field = module_with(
        main_fn(
            vec![loc(box_ty(), "box"), bloc(string_ty(), "view")],
            vec![block(
                vec![
                    instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(BOX_SYM),
                    }),
                    field_load(1, lid(0), BOX_SYM, 99),
                ],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    expect_invalid(&bad_field, "field load index 99");

    // Call and print operands are not defined locals (with the
    // matching P3.02 marker for the user call).
    let bad_call = module_with(
        main_fn(
            vec![loc(string_ty(), "s")],
            vec![block(
                vec![
                    make_string(0),
                    borrow_instr(0, lid(999)),
                    user_call(SHOW_SYM, &[lid(999)]),
                    end_borrow_instr(0, lid(999)),
                ],
                ret_none(),
            )],
        ),
        vec![show_string_fn()],
    );
    expect_invalid(&bad_call, "call argument 999");

    let bad_print = module_with(
        main_fn(
            vec![loc(string_ty(), "s")],
            vec![block(vec![print_instr(lid(999))], ret_none())],
        ),
        Vec::new(),
    );
    expect_invalid(&bad_print, "print argument 999");

    // Terminator target is not a defined block.
    let bad_goto = module_with(
        main_fn(
            vec![loc(box_ty(), "box")],
            vec![block(Vec::new(), goto(999))],
        ),
        Vec::new(),
    );
    expect_invalid(&bad_goto, "goto block 999");

    // Forged mode metadata on a non-parameter local, layered on a
    // stale sequence: still a clean rejection, never a panic.
    let mut forged = loc(string_ty(), "view");
    forged.param_mode = ParamMode::Mut;
    let forged_module = module_with(
        main_fn(
            vec![loc(box_ty(), "box"), forged],
            vec![block(
                vec![
                    instr(InstructionKind::StructAlloc {
                        dest: lid(0),
                        struct_symbol: SymbolId::from_index(BOX_SYM),
                    }),
                    field_load(1, lid(0), BOX_SYM, 0),
                    instr(InstructionKind::Drop { local: lid(0) }),
                    print_instr(lid(1)),
                ],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    expect_invalid(&forged_module, "forged param mode metadata");
}

#[test]
fn valid_lowered_programs_still_verify() {
    let projected_receivers = concat!(
        "struct Counter:\n",
        "    n: int\n",
        "    fn bump(mut self):\n",
        "        self.n += 1\n",
        "    fn read_it(self) -> int:\n",
        "        return self.n\n",
        "struct Outer:\n",
        "    inner: Counter\n",
        "fn main():\n",
        "    var o = Outer { inner: Counter { n: 5 } }\n",
        "    o.inner.bump()\n",
        "    print(o.inner.read_it())\n",
        "    print(o.inner.n)\n",
    );
    expect_valid(&lower_source(projected_receivers));

    let clone_and_scalar = concat!(
        "struct Box:\n",
        "    text: string\n",
        "    n: int\n",
        "fn main():\n",
        "    let box = Box { text: \"hi\", n: 3 }\n",
        "    let cloned = clone(box.text)\n",
        "    let n = box.n\n",
        "    print(cloned)\n",
        "    print(n)\n",
        "    print(box.text)\n",
    );
    expect_valid(&lower_source(clone_and_scalar));

    let guarded_reassignment = concat!(
        "fn main():\n",
        "    var s = \"a\"\n",
        "    s = \"b\"\n",
        "    print(s)\n",
        "    var i = 0\n",
        "    while i < 3:\n",
        "        s = \"c\"\n",
        "        i += 1\n",
        "    print(s)\n",
    );
    expect_valid(&lower_source(guarded_reassignment));

    let contracts = concat!(
        "struct Counter:\n",
        "    n: int\n",
        "    invariant self.n >= 0\n",
        "    fn bump(mut self):\n",
        "        ensures self.n == old(self.n) + 1\n",
        "        self.n += 1\n",
        "fn withdraw(balance: int, amount: int) -> int:\n",
        "    requires amount > 0\n",
        "    requires amount <= balance\n",
        "    ensures result == old(balance) - amount\n",
        "    return balance - amount\n",
        "fn main():\n",
        "    var c = Counter { n: 1 }\n",
        "    c.bump()\n",
        "    print(c.n)\n",
        "    print(withdraw(100, 30))\n",
    );
    expect_valid(&lower_source(contracts));

    let loop_reads = concat!(
        "fn show(s: string):\n",
        "    print(s)\n",
        "fn main():\n",
        "    let s = \"tick\"\n",
        "    var i = 0\n",
        "    while i < 2:\n",
        "        show(s)\n",
        "        i += 1\n",
        "    if i == 2:\n",
        "        show(s)\n",
        "    print(s)\n",
    );
    expect_valid(&lower_source(loop_reads));

    let buffer_push = concat!(
        "struct Holder:\n",
        "    bytes: buffer\n",
        "fn main():\n",
        "    var h = Holder { bytes: buffer_new() }\n",
        "    buffer_push(h.bytes, 65)\n",
        "    print(buffer_len(h.bytes))\n",
    );
    expect_valid(&lower_source(buffer_push));
}
