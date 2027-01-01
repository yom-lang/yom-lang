//! P3.04 exclusive-mutation tests: a reachable `Call` whose distinct
//! local operands alias the same root (`A(l) = {l} union roots(l)`
//! from the P3.03 analysis) while at least one operand is exclusive
//! (`Mut`/`MutReceiver`/`Take`, or `buffer_push` argument 0) is
//! rejected with `E9000` at the call, before any `VerifiedMir`
//! token exists. Read/read pairs, disjoint roots, scalar snapshots,
//! clones/deep copies, a live view that is not an operand of the
//! exclusive call, and projected `mut self` receivers with a scalar
//! sibling (plus a fresh reload afterwards) remain valid. Malformed
//! modules are never executed; unknown signatures and invalid ids
//! are skipped by this check without panicking.

#![allow(dead_code)]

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
// Small hand-built MIR helpers (same physical layout rules as the
// P3.03 fixtures: 8-byte handle slots).
// ---------------------------------------------------------------------------

const BOX_SYM: usize = 0;
const INNER_SYM: usize = 1;
const OUTER_SYM: usize = 2;
const HOLDER_SYM: usize = 3;

const MUTATE_WHILE_READ_SYM: usize = 100;
const MUT_RECEIVER_MUT_OUTER_SYM: usize = 101;
const MUT_RECEIVER_READ_OUTER_SYM: usize = 102;
const READ_TAKE_BOX_SYM: usize = 103;
const RECEIVER_READ_TEXT_SYM: usize = 104;
const READ_READ_BOX_SYM: usize = 105;
const REPLACE_BOX_SYM: usize = 106;
const RECEIVER_ADD_SCALAR_SYM: usize = 107;
const SCALAR_READ_MUT_BOX_SYM: usize = 108;
const READ_MUT_STRINGS_SYM: usize = 109;
const ONLY_MUT_BOX_SYM: usize = 110;
const READ_MUT_OUTER_SYM: usize = 111;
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

fn holder_struct() -> MirStruct {
    MirStruct {
        symbol: SymbolId::from_index(HOLDER_SYM),
        name: "Holder".to_owned(),
        fields: vec![MirField {
            name: "bytes".to_owned(),
            ty: Type::primitive(Primitive::Buffer),
            offset: 0,
        }],
        copyable: false,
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
        holder_struct(),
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

/// A void callee whose only locals are its parameters (empty body).
fn callee(name: &str, symbol: usize, params: Vec<MirLocal>) -> MirFunction {
    let param_ids: Vec<LocalId> = (0..params.len()).map(lid).collect();
    func(
        name,
        symbol,
        param_ids,
        params,
        vec![block(Vec::new(), ret_none())],
        Type::void(),
    )
}

fn main_fn(locals: Vec<MirLocal>, blocks: Vec<BasicBlock>) -> MirFunction {
    func("main", MAIN_SYM, Vec::new(), locals, blocks, Type::void())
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

fn borrow_instr(arg_index: usize, local: LocalId) -> Instruction {
    instr(InstructionKind::Borrow { arg_index, local })
}

fn borrow_mut_instr(arg_index: usize, local: LocalId) -> Instruction {
    instr(InstructionKind::BorrowMut { arg_index, local })
}

fn end_borrow_instr(arg_index: usize, local: LocalId) -> Instruction {
    instr(InstructionKind::EndBorrow { arg_index, local })
}

fn user_call(symbol: usize, args: &[LocalId]) -> Instruction {
    instr(InstructionKind::Call {
        dest: None,
        target: CallTarget::Function(SymbolId::from_index(symbol)),
        args: args.iter().map(|arg| Operand::Local(*arg)).collect(),
    })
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

fn struct_alloc(dest: usize, struct_symbol: usize) -> Instruction {
    instr(InstructionKind::StructAlloc {
        dest: lid(dest),
        struct_symbol: SymbolId::from_index(struct_symbol),
    })
}

/// `Box { text: "hi" }` in locals 0 (box) and 2 (tmp string).
fn init_box_instructions() -> Vec<Instruction> {
    vec![
        struct_alloc(0, BOX_SYM),
        make_string(2),
        instr(InstructionKind::FieldStore {
            object: lid(0),
            struct_symbol: SymbolId::from_index(BOX_SYM),
            field_index: 0,
            value: Operand::Local(lid(2)),
        }),
    ]
}

fn expect_valid(module: &MirModule) {
    verify_module(module).unwrap_or_else(|errors| panic!("module must verify: {errors:?}"));
}

/// Exclusive-only rejection: every diagnostic must be the P3.04
/// same-call diagnostic, proving no unrelated structural, marker
/// or lifetime error fired.
fn expect_exclusive_invalid(module: &MirModule, label: &str) {
    let diagnostics = verify_module(module)
        .err()
        .unwrap_or_else(|| panic!("{label}: conflicting MIR must not verify"));
    assert!(!diagnostics.is_empty(), "{label}");
    for diagnostic in &diagnostics {
        assert_eq!(
            diagnostic.code,
            DiagnosticCode::INVALID_MIR,
            "{label}: {diagnostic:?}"
        );
        assert!(
            diagnostic
                .message
                .contains("conflicting exclusive call arguments"),
            "{label}: expected only exclusive-alias diagnostics, got {diagnostic:?}"
        );
    }
}

fn expect_exclusive_present(module: &MirModule, label: &str) {
    let diagnostics = verify_module(module)
        .err()
        .unwrap_or_else(|| panic!("{label}: malformed MIR must not verify"));
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic
                .message
                .contains("conflicting exclusive call arguments")
        }),
        "{label}: expected an exclusive-alias diagnostic, got {diagnostics:?}"
    );
}

fn expect_no_exclusive(module: &MirModule, label: &str) {
    let diagnostics = verify_module(module)
        .err()
        .unwrap_or_else(|| panic!("{label}: malformed MIR must not verify"));
    assert!(
        diagnostics.iter().all(|diagnostic| {
            !diagnostic
                .message
                .contains("conflicting exclusive call arguments")
        }),
        "{label}: exclusive check must skip this call, got {diagnostics:?}"
    );
}

// ---------------------------------------------------------------------------
// The four reviewer cases.
// ---------------------------------------------------------------------------

#[test]
fn read_view_and_mut_owner_in_one_call_rejected() {
    // Malformed MIR A: Box { text: string };
    // mutate_while_read(s: string, mut b: Box) with
    //   %1 = %0.text; Borrow(0,%1); BorrowMut(1,%0);
    //   Call mutate_while_read [%1,%0]; EndBorrow(1,%0); EndBorrow(0,%1)
    // A(%1) = {1, 0} and A(%0) = {0} intersect at the owner, and
    // argument 1 is exclusive.
    let mut instructions = init_box_instructions();
    instructions.extend([
        field_load(1, lid(0), BOX_SYM, 0),
        borrow_instr(0, lid(1)),
        borrow_mut_instr(1, lid(0)),
        user_call(MUTATE_WHILE_READ_SYM, &[lid(1), lid(0)]),
        end_borrow_instr(1, lid(0)),
        end_borrow_instr(0, lid(1)),
    ]);
    let module = module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                bloc(string_ty(), "view"),
                loc(string_ty(), "tmp"),
            ],
            vec![block(instructions, ret_none())],
        ),
        vec![callee(
            "mutate_while_read",
            MUTATE_WHILE_READ_SYM,
            vec![
                param(string_ty(), "s", ParamMode::Read),
                param(box_ty(), "b", ParamMode::Mut),
            ],
        )],
    );
    expect_exclusive_invalid(&module, "read view + mut owner");
}

#[test]
fn mut_receiver_view_and_mut_owner_in_one_call_rejected() {
    // Malformed MIR B: Inner `mut self` view of Outer.inner plus a
    // `mut` Outer argument in the same call.
    let module = module_with(
        main_fn(
            vec![loc(outer_ty(), "outer"), bloc(inner_ty(), "inner_view")],
            vec![block(
                vec![
                    struct_alloc(0, OUTER_SYM),
                    field_load(1, lid(0), OUTER_SYM, 0),
                    borrow_mut_instr(0, lid(1)),
                    borrow_mut_instr(1, lid(0)),
                    user_call(MUT_RECEIVER_MUT_OUTER_SYM, &[lid(1), lid(0)]),
                    end_borrow_instr(1, lid(0)),
                    end_borrow_instr(0, lid(1)),
                ],
                ret_none(),
            )],
        ),
        vec![callee(
            "Inner.touch_mut_outer",
            MUT_RECEIVER_MUT_OUTER_SYM,
            vec![
                param(inner_ty(), "self", ParamMode::MutReceiver),
                param(outer_ty(), "o", ParamMode::Mut),
            ],
        )],
    );
    expect_exclusive_invalid(&module, "mut receiver view + mut owner");
}

#[test]
fn mut_receiver_view_and_read_owner_in_one_call_rejected() {
    // Malformed MIR C: Inner `mut self` view of Outer.inner plus a
    // read Outer argument in the same call. The receiver is
    // exclusive for P3.04 even though P3.03 exempts it.
    let module = module_with(
        main_fn(
            vec![loc(outer_ty(), "outer"), bloc(inner_ty(), "inner_view")],
            vec![block(
                vec![
                    struct_alloc(0, OUTER_SYM),
                    field_load(1, lid(0), OUTER_SYM, 0),
                    borrow_mut_instr(0, lid(1)),
                    borrow_instr(1, lid(0)),
                    user_call(MUT_RECEIVER_READ_OUTER_SYM, &[lid(1), lid(0)]),
                    end_borrow_instr(1, lid(0)),
                    end_borrow_instr(0, lid(1)),
                ],
                ret_none(),
            )],
        ),
        vec![callee(
            "Inner.touch_read_outer",
            MUT_RECEIVER_READ_OUTER_SYM,
            vec![
                param(inner_ty(), "self", ParamMode::MutReceiver),
                param(outer_ty(), "o", ParamMode::Read),
            ],
        )],
    );
    expect_exclusive_invalid(&module, "mut receiver view + read owner");
}

#[test]
fn read_view_and_take_owner_in_one_call_rejected() {
    // Malformed MIR D: read view + `take` owner in one call;
    // markers only for the read argument (P3.02).
    let mut instructions = init_box_instructions();
    instructions.extend([
        field_load(1, lid(0), BOX_SYM, 0),
        borrow_instr(0, lid(1)),
        user_call(READ_TAKE_BOX_SYM, &[lid(1), lid(0)]),
        end_borrow_instr(0, lid(1)),
    ]);
    let module = module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                bloc(string_ty(), "view"),
                loc(string_ty(), "tmp"),
            ],
            vec![block(instructions, ret_none())],
        ),
        vec![callee(
            "consume_while_reading",
            READ_TAKE_BOX_SYM,
            vec![
                param(string_ty(), "s", ParamMode::Read),
                param(box_ty(), "b", ParamMode::Take),
            ],
        )],
    );
    expect_exclusive_invalid(&module, "read view + take owner");
}

#[test]
fn two_views_sharing_a_root_with_one_exclusive_rejected() {
    // Two distinct FieldLoad views share the Outer root: the Inner
    // view (argument 0, `mut self`) and the text view loaded
    // through it (argument 1, read). A(inner) = {1, 0},
    // A(text) = {2, 1, 0}.
    let module = module_with(
        main_fn(
            vec![
                loc(outer_ty(), "outer"),
                bloc(inner_ty(), "inner_view"),
                bloc(string_ty(), "text_view"),
            ],
            vec![block(
                vec![
                    struct_alloc(0, OUTER_SYM),
                    field_load(1, lid(0), OUTER_SYM, 0),
                    field_load(2, lid(1), INNER_SYM, 0),
                    borrow_mut_instr(0, lid(1)),
                    borrow_instr(1, lid(2)),
                    user_call(RECEIVER_READ_TEXT_SYM, &[lid(1), lid(2)]),
                    end_borrow_instr(1, lid(2)),
                    end_borrow_instr(0, lid(1)),
                ],
                ret_none(),
            )],
        ),
        vec![callee(
            "Inner.touch_text",
            RECEIVER_READ_TEXT_SYM,
            vec![
                param(inner_ty(), "self", ParamMode::MutReceiver),
                param(string_ty(), "s", ParamMode::Read),
            ],
        )],
    );
    expect_exclusive_invalid(&module, "two views sharing a root, one exclusive");
}

#[test]
fn view_through_a_container_and_index_view_rejected() {
    // A text view established through the container chain
    // outer.inner.text (transitive roots {outer, inner_view})
    // passed read alongside `mut outer`.
    let nested = module_with(
        main_fn(
            vec![
                loc(outer_ty(), "outer"),
                bloc(inner_ty(), "inner_view"),
                bloc(string_ty(), "text_view"),
            ],
            vec![block(
                vec![
                    struct_alloc(0, OUTER_SYM),
                    field_load(1, lid(0), OUTER_SYM, 0),
                    field_load(2, lid(1), INNER_SYM, 0),
                    borrow_instr(0, lid(2)),
                    borrow_mut_instr(1, lid(0)),
                    user_call(READ_MUT_OUTER_SYM, &[lid(2), lid(0)]),
                    end_borrow_instr(1, lid(0)),
                    end_borrow_instr(0, lid(2)),
                ],
                ret_none(),
            )],
        ),
        vec![callee(
            "mutate_outer_while_reading",
            READ_MUT_OUTER_SYM,
            vec![
                param(string_ty(), "s", ParamMode::Read),
                param(outer_ty(), "o", ParamMode::Mut),
            ],
        )],
    );
    expect_exclusive_invalid(&nested, "nested container view + mut outer");

    // An IndexLoad view of a string array passed read alongside
    // `mut` of the same array: 0 strings, 1 view, 2 tmp.
    let indexed = module_with(
        main_fn(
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
                    borrow_instr(0, lid(1)),
                    borrow_mut_instr(1, lid(0)),
                    user_call(READ_MUT_STRINGS_SYM, &[lid(1), lid(0)]),
                    end_borrow_instr(1, lid(0)),
                    end_borrow_instr(0, lid(1)),
                ],
                ret_none(),
            )],
        ),
        vec![callee(
            "mutate_strings_while_reading",
            READ_MUT_STRINGS_SYM,
            vec![
                param(string_ty(), "s", ParamMode::Read),
                param(strings_ty(), "xs", ParamMode::Mut),
            ],
        )],
    );
    expect_exclusive_invalid(&indexed, "index view + mut array owner");
}

// ---------------------------------------------------------------------------
// Reachable branch / loop placement.
// ---------------------------------------------------------------------------

fn mutate_callee() -> MirFunction {
    callee(
        "mutate_while_read",
        MUTATE_WHILE_READ_SYM,
        vec![
            param(string_ty(), "s", ParamMode::Read),
            param(box_ty(), "b", ParamMode::Mut),
        ],
    )
}

#[test]
fn conflict_inside_a_reachable_branch_rejected() {
    // 0 box, 1 view, 2 tmp, 3 cond (parameter). The conflict call
    // lives in bb1, reachable when cond is true.
    let mut instructions = init_box_instructions();
    instructions.push(field_load(1, lid(0), BOX_SYM, 0));
    let main = func(
        "main",
        MAIN_SYM,
        vec![lid(3)],
        vec![
            loc(box_ty(), "box"),
            bloc(string_ty(), "view"),
            loc(string_ty(), "tmp"),
            param(bool_ty(), "cond", ParamMode::Read),
        ],
        vec![
            block(instructions, branch(lid(3), 1, 2)),
            block(
                vec![
                    borrow_instr(0, lid(1)),
                    borrow_mut_instr(1, lid(0)),
                    user_call(MUTATE_WHILE_READ_SYM, &[lid(1), lid(0)]),
                    end_borrow_instr(1, lid(0)),
                    end_borrow_instr(0, lid(1)),
                ],
                goto(2),
            ),
            block(Vec::new(), ret_none()),
        ],
        Type::void(),
    );
    expect_exclusive_invalid(
        &module_with(main, vec![mutate_callee()]),
        "conflict in reachable branch",
    );
}

#[test]
fn conflict_inside_a_reachable_loop_rejected() {
    // 0 box, 1 view, 2 tmp, 3 cond (parameter). The loop body
    // reloads the view each iteration, then makes the conflicting
    // call; the back edge joins at the header (bb1).
    let header_instructions = init_box_instructions();
    let main = func(
        "main",
        MAIN_SYM,
        vec![lid(3)],
        vec![
            loc(box_ty(), "box"),
            bloc(string_ty(), "view"),
            loc(string_ty(), "tmp"),
            param(bool_ty(), "cond", ParamMode::Read),
        ],
        vec![
            block(header_instructions, goto(1)),
            block(Vec::new(), branch(lid(3), 2, 3)),
            block(
                vec![
                    field_load(1, lid(0), BOX_SYM, 0),
                    borrow_instr(0, lid(1)),
                    borrow_mut_instr(1, lid(0)),
                    user_call(MUTATE_WHILE_READ_SYM, &[lid(1), lid(0)]),
                    end_borrow_instr(1, lid(0)),
                    end_borrow_instr(0, lid(1)),
                ],
                goto(1),
            ),
            block(Vec::new(), ret_none()),
        ],
        Type::void(),
    );
    expect_exclusive_invalid(
        &module_with(main, vec![mutate_callee()]),
        "conflict in reachable loop body",
    );
}

#[test]
fn conflict_in_an_unreachable_block_is_not_checked() {
    // The entry block returns; bb1 holds a marker-correct (P3.02
    // checks every block) conflicting call that the reachable
    // analysis never sees.
    let mut instructions = init_box_instructions();
    instructions.push(field_load(1, lid(0), BOX_SYM, 0));
    let module = module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                bloc(string_ty(), "view"),
                loc(string_ty(), "tmp"),
            ],
            vec![
                block(instructions, ret_none()),
                block(
                    vec![
                        borrow_instr(0, lid(1)),
                        borrow_mut_instr(1, lid(0)),
                        user_call(MUTATE_WHILE_READ_SYM, &[lid(1), lid(0)]),
                        end_borrow_instr(1, lid(0)),
                        end_borrow_instr(0, lid(1)),
                    ],
                    TerminatorKind::Trap {
                        kind: TrapKind::Unreachable,
                    },
                ),
            ],
        ),
        vec![mutate_callee()],
    );
    expect_valid(&module);
}

// ---------------------------------------------------------------------------
// Positive controls: no false positives on valid lowering shapes.
// ---------------------------------------------------------------------------

#[test]
fn read_read_same_root_and_disjoint_owners_are_valid() {
    // Read/Read same root via view and owner.
    let mut instructions = init_box_instructions();
    instructions.extend([
        field_load(1, lid(0), BOX_SYM, 0),
        borrow_instr(0, lid(1)),
        borrow_instr(1, lid(0)),
        user_call(READ_READ_BOX_SYM, &[lid(1), lid(0)]),
        end_borrow_instr(1, lid(0)),
        end_borrow_instr(0, lid(1)),
    ]);
    let read_read = module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                bloc(string_ty(), "view"),
                loc(string_ty(), "tmp"),
            ],
            vec![block(instructions, ret_none())],
        ),
        vec![callee(
            "show_both",
            READ_READ_BOX_SYM,
            vec![
                param(string_ty(), "s", ParamMode::Read),
                param(box_ty(), "b", ParamMode::Read),
            ],
        )],
    );
    expect_valid(&read_read);

    // A view of box_a read alongside `mut` of the disjoint box_b:
    // 0 box_a, 1 view, 2 tmp, 3 box_b.
    let mut instructions = init_box_instructions();
    instructions.extend([
        struct_alloc(3, BOX_SYM),
        field_load(1, lid(0), BOX_SYM, 0),
        borrow_instr(0, lid(1)),
        borrow_mut_instr(1, lid(3)),
        user_call(MUTATE_WHILE_READ_SYM, &[lid(1), lid(3)]),
        end_borrow_instr(1, lid(3)),
        end_borrow_instr(0, lid(1)),
    ]);
    let disjoint = module_with(
        main_fn(
            vec![
                loc(box_ty(), "box_a"),
                bloc(string_ty(), "view"),
                loc(string_ty(), "tmp"),
                loc(box_ty(), "box_b"),
            ],
            vec![block(instructions, ret_none())],
        ),
        vec![mutate_callee()],
    );
    expect_valid(&disjoint);
}

#[test]
fn clone_and_scalar_snapshot_siblings_of_an_exclusive_call_are_valid() {
    // Clone of the view (deep copy, empty roots) read alongside
    // `mut` of the owner it was cloned from:
    // 0 box, 1 view, 2 tmp, 3 cloned.
    let mut instructions = init_box_instructions();
    instructions.extend([
        field_load(1, lid(0), BOX_SYM, 0),
        instr(InstructionKind::Clone {
            dest: lid(3),
            source: Operand::Local(lid(1)),
        }),
        borrow_instr(0, lid(3)),
        borrow_mut_instr(1, lid(0)),
        user_call(MUTATE_WHILE_READ_SYM, &[lid(3), lid(0)]),
        end_borrow_instr(1, lid(0)),
        end_borrow_instr(0, lid(3)),
    ]);
    let cloned = module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                bloc(string_ty(), "view"),
                loc(string_ty(), "tmp"),
                loc(string_ty(), "cloned"),
            ],
            vec![block(instructions, ret_none())],
        ),
        vec![mutate_callee()],
    );
    expect_valid(&cloned);

    // Scalar field snapshot (box.n, copied by value) read
    // alongside `mut` of the owner: 0 box, 1 scalar, 2 tmp.
    let mut instructions = init_box_instructions();
    instructions.extend([
        field_load(1, lid(0), BOX_SYM, 1),
        borrow_mut_instr(1, lid(0)),
        user_call(SCALAR_READ_MUT_BOX_SYM, &[lid(1), lid(0)]),
        end_borrow_instr(1, lid(0)),
    ]);
    let scalar = module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                bloc(int_ty(), "scalar"),
                loc(string_ty(), "tmp"),
            ],
            vec![block(instructions, ret_none())],
        ),
        vec![callee(
            "mutate_while_reading_n",
            SCALAR_READ_MUT_BOX_SYM,
            vec![
                param(int_ty(), "n", ParamMode::Read),
                param(box_ty(), "b", ParamMode::Mut),
            ],
        )],
    );
    expect_valid(&scalar);
}

#[test]
fn unused_live_view_during_an_exclusive_call_is_valid() {
    // The view exists but is not an operand of the mutating call;
    // it is simply never used again (P3.03 expires it for later
    // uses, which never happen here).
    let mut instructions = init_box_instructions();
    instructions.extend([
        field_load(1, lid(0), BOX_SYM, 0),
        borrow_mut_instr(0, lid(0)),
        user_call(REPLACE_BOX_SYM, &[lid(0)]),
        end_borrow_instr(0, lid(0)),
    ]);
    let module = module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                bloc(string_ty(), "view"),
                loc(string_ty(), "tmp"),
            ],
            vec![block(instructions, ret_none())],
        ),
        vec![callee(
            "replace_box",
            REPLACE_BOX_SYM,
            vec![param(box_ty(), "b", ParamMode::Mut)],
        )],
    );
    expect_valid(&module);
}

#[test]
fn projected_mut_receiver_with_scalar_sibling_and_fresh_reload_is_valid() {
    // 0 outer, 1 inner_view, 2 scalar (inner.n snapshot), 3 inner2,
    // 4 text2. The projected receiver is exclusive, but the scalar
    // sibling carries no provenance, and a fresh reload through
    // the owner after the call is live.
    let module = module_with(
        main_fn(
            vec![
                loc(outer_ty(), "outer"),
                bloc(inner_ty(), "inner_view"),
                bloc(int_ty(), "scalar"),
                bloc(inner_ty(), "inner2"),
                bloc(string_ty(), "text2"),
            ],
            vec![block(
                vec![
                    struct_alloc(0, OUTER_SYM),
                    field_load(1, lid(0), OUTER_SYM, 0),
                    field_load(2, lid(1), INNER_SYM, 1),
                    borrow_mut_instr(0, lid(1)),
                    user_call(RECEIVER_ADD_SCALAR_SYM, &[lid(1), lid(2)]),
                    end_borrow_instr(0, lid(1)),
                    field_load(3, lid(0), OUTER_SYM, 0),
                    field_load(4, lid(3), INNER_SYM, 0),
                    instr(InstructionKind::Call {
                        dest: None,
                        target: CallTarget::Print,
                        args: vec![Operand::Local(lid(4))],
                    }),
                ],
                ret_none(),
            )],
        ),
        vec![callee(
            "Inner.add",
            RECEIVER_ADD_SCALAR_SYM,
            vec![
                param(inner_ty(), "self", ParamMode::MutReceiver),
                param(int_ty(), "amount", ParamMode::Read),
            ],
        )],
    );
    expect_valid(&module);
}

// ---------------------------------------------------------------------------
// Skip rules and intrinsic exclusivity, without panicking.
// ---------------------------------------------------------------------------

#[test]
fn buffer_push_argument_zero_is_exclusive() {
    // 0 holder, 1 bytes_view_a, 2 bytes_view_b. Both buffer views
    // share the holder root; argument 0 of `buffer_push` is
    // exclusive. (Argument 1 is forged as a buffer local where a
    // u8 belongs, so a type diagnostic also fires; the exclusive
    // diagnostic must be present regardless.)
    let module = module_with(
        main_fn(
            vec![
                loc(Type::Struct(SymbolId::from_index(HOLDER_SYM)), "holder"),
                bloc(Type::primitive(Primitive::Buffer), "bytes_a"),
                bloc(Type::primitive(Primitive::Buffer), "bytes_b"),
            ],
            vec![block(
                vec![
                    struct_alloc(0, HOLDER_SYM),
                    field_load(1, lid(0), HOLDER_SYM, 0),
                    field_load(2, lid(0), HOLDER_SYM, 0),
                    instr(InstructionKind::Call {
                        dest: None,
                        target: CallTarget::BufferPush,
                        args: vec![Operand::Local(lid(1)), Operand::Local(lid(2))],
                    }),
                ],
                ret_none(),
            )],
        ),
        Vec::new(),
    );
    expect_exclusive_present(&module, "buffer_push arg0 exclusive vs aliased arg1");
}

#[test]
fn unknown_signature_invalid_local_and_extra_operand_are_skipped_safely() {
    // Unknown callee symbol: structurally rejected, exclusive
    // check skips it entirely (and does not panic).
    let mut instructions = init_box_instructions();
    instructions.extend([
        field_load(1, lid(0), BOX_SYM, 0),
        user_call(999, &[lid(1), lid(0)]),
    ]);
    let unknown = module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                bloc(string_ty(), "view"),
                loc(string_ty(), "tmp"),
            ],
            vec![block(instructions, ret_none())],
        ),
        Vec::new(),
    );
    expect_no_exclusive(&unknown, "unknown signature");

    // Invalid local id as the read operand: skipped, no panic,
    // structural undefined-local diagnostics stand alone. The
    // markers match the (invalid) operand exactly, as P3.02
    // expects them.
    let mut instructions = init_box_instructions();
    instructions.extend([
        borrow_instr(0, lid(999)),
        borrow_mut_instr(1, lid(0)),
        user_call(MUTATE_WHILE_READ_SYM, &[lid(999), lid(0)]),
        end_borrow_instr(1, lid(0)),
        end_borrow_instr(0, lid(999)),
    ]);
    let invalid_local = module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                bloc(string_ty(), "view"),
                loc(string_ty(), "tmp"),
            ],
            vec![block(instructions, ret_none())],
        ),
        vec![mutate_callee()],
    );
    expect_no_exclusive(&invalid_local, "invalid local operand");

    // An operand beyond the signature aliases the `mut` owner,
    // but its mode is unknown, so this check skips it; only the
    // arity diagnostic fires. Callee takes one `mut` Box; the
    // forged second argument is a view of that same box.
    let mut instructions = init_box_instructions();
    instructions.extend([
        field_load(1, lid(0), BOX_SYM, 0),
        borrow_mut_instr(0, lid(0)),
        user_call(ONLY_MUT_BOX_SYM, &[lid(0), lid(1)]),
        end_borrow_instr(0, lid(0)),
    ]);
    let extra = module_with(
        main_fn(
            vec![
                loc(box_ty(), "box"),
                bloc(string_ty(), "view"),
                loc(string_ty(), "tmp"),
            ],
            vec![block(instructions, ret_none())],
        ),
        vec![callee(
            "only_mut_box",
            ONLY_MUT_BOX_SYM,
            vec![param(box_ty(), "b", ParamMode::Mut)],
        )],
    );
    expect_no_exclusive(&extra, "operand beyond the signature");
}
