//! Malformed-MIR checks for compiler-known collection operations.

mod common;

use common::lower_source;
use yom_diagnostics::DiagnosticCode;
use yom_hir::CallTarget;
use yom_mir::{
    BasicBlock, Instruction, InstructionKind, LocalId, MirFunction, MirLocal, MirModule, MirStruct,
    Operand, ParamMode, Terminator, TerminatorKind, verify_module,
};
use yom_resolve::SymbolId;
use yom_source::{SourceId, SourceSpan};
use yom_types::{CollectionInfo, CollectionKind, CollectionOp, Layout, Primitive, Type};

fn sp() -> SourceSpan {
    SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("valid span")
}

fn lid(index: usize) -> LocalId {
    LocalId::from_index(index)
}

fn block(instructions: Vec<Instruction>, terminator: TerminatorKind) -> BasicBlock {
    BasicBlock {
        instructions,
        terminator: Terminator {
            kind: terminator,
            span: sp(),
        },
        span: sp(),
    }
}

fn instruction(kind: InstructionKind) -> Instruction {
    Instruction { kind, span: sp() }
}

fn local(ty: Type, mutable: bool) -> MirLocal {
    MirLocal {
        ty,
        name: "local".to_owned(),
        span: Some(sp()),
        mutable,
        is_param: false,
        is_borrowed: false,
        param_mode: ParamMode::Read,
    }
}

fn param(ty: Type, mode: ParamMode) -> MirLocal {
    MirLocal {
        ty,
        name: "param".to_owned(),
        span: Some(sp()),
        mutable: mode.is_exclusive(),
        is_param: true,
        is_borrowed: false,
        param_mode: mode,
    }
}

fn collection_struct(symbol: usize, kind: CollectionKind, arguments: Vec<Type>) -> MirStruct {
    MirStruct {
        symbol: SymbolId::from_index(symbol),
        name: format!("Collection{symbol}"),
        fields: Vec::new(),
        destruction_hook: None,
        copyable: false,
        collection: Some(CollectionInfo { kind, arguments }),
        layout: Layout { size: 8, align: 8 },
    }
}

fn list_struct(symbol: usize, element: Type) -> MirStruct {
    collection_struct(symbol, CollectionKind::List, vec![element])
}

fn map_struct(symbol: usize, key: Type, value: Type) -> MirStruct {
    collection_struct(symbol, CollectionKind::Map, vec![key, value])
}

fn collection_call(
    dest: Option<LocalId>,
    op: CollectionOp,
    copy_a: bool,
    args: Vec<Operand>,
) -> Instruction {
    instruction(InstructionKind::Call {
        dest,
        target: CallTarget::Collection {
            op,
            hash: None,
            equals: None,
            copy_a,
            copy_b: false,
        },
        args,
    })
}

fn borrow(arg_index: usize, local: LocalId) -> Instruction {
    instruction(InstructionKind::Borrow { arg_index, local })
}

fn borrow_mut(arg_index: usize, local: LocalId) -> Instruction {
    instruction(InstructionKind::BorrowMut { arg_index, local })
}

fn end_borrow(arg_index: usize, local: LocalId) -> Instruction {
    instruction(InstructionKind::EndBorrow { arg_index, local })
}

fn function(
    params: Vec<LocalId>,
    locals: Vec<MirLocal>,
    instructions: Vec<Instruction>,
) -> MirFunction {
    MirFunction {
        symbol: Some(SymbolId::from_index(0)),
        name: "main".to_owned(),
        params,
        locals,
        blocks: vec![block(instructions, TerminatorKind::Return { value: None })],
        return_type: Type::void(),
        span: sp(),
        destruction_hook_for: None,
    }
}

fn module(structs: Vec<MirStruct>, function: MirFunction) -> MirModule {
    MirModule {
        enums: Vec::new(),
        structs,
        functions: vec![function],
        tests: Vec::new(),
    }
}

fn expect_invalid(module: &MirModule, needle: &str) {
    let diagnostics = verify_module(module).expect_err("module should be rejected");
    assert!(!diagnostics.is_empty());
    for diagnostic in &diagnostics {
        assert_eq!(diagnostic.code, DiagnosticCode::INVALID_MIR);
    }
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains(needle)),
        "expected a diagnostic containing {needle:?}, got {:?}",
        diagnostics
            .iter()
            .map(|diagnostic| diagnostic.message.as_str())
            .collect::<Vec<_>>()
    );
}

#[test]
fn valid_collection_mir_verifies() {
    let module = lower_source(concat!(
        "fn main():\n",
        "    var xs: List[int] = List[int]()\n",
        "    xs.push(1)\n",
        "    print(xs.len())\n",
    ));
    verify_module(&module).expect("lowered collection MIR verifies");
}

#[test]
fn collection_metadata_must_be_a_valid_handle_shape() {
    let list_ty = Type::Struct(SymbolId::from_index(0));
    let mut copyable = list_struct(0, Type::int());
    copyable.copyable = true;
    expect_invalid(
        &module(
            vec![copyable],
            function(vec![], vec![local(list_ty, true)], vec![]),
        ),
        "non-Copy 8-byte handle",
    );

    expect_invalid(
        &module(
            vec![collection_struct(0, CollectionKind::List, vec![])],
            function(vec![], vec![local(list_ty, true)], vec![]),
        ),
        "expected 1",
    );

    expect_invalid(
        &module(
            vec![list_struct(0, Type::void())],
            function(vec![], vec![local(list_ty, true)], vec![]),
        ),
        "invalid type argument",
    );

    let resource_symbol = SymbolId::from_index(1);
    let resource = MirStruct {
        symbol: resource_symbol,
        name: "Resource".to_owned(),
        fields: Vec::new(),
        destruction_hook: Some(SymbolId::from_index(9)),
        copyable: false,
        collection: None,
        layout: Layout { size: 8, align: 8 },
    };
    expect_invalid(
        &module(
            vec![list_struct(0, Type::Struct(resource_symbol)), resource],
            function(vec![], vec![local(list_ty, true)], vec![]),
        ),
        "stores a resource",
    );

    let function = function(
        vec![],
        vec![local(list_ty, true)],
        vec![instruction(InstructionKind::StructAlloc {
            dest: lid(0),
            struct_symbol: SymbolId::from_index(0),
        })],
    );
    expect_invalid(
        &module(vec![list_struct(0, Type::int())], function),
        "struct allocation cannot construct collection",
    );
}

#[test]
fn collection_constructor_checks_are_enforced() {
    let list_ty = Type::Struct(SymbolId::from_index(0));
    let structs = vec![list_struct(0, Type::int())];

    let with_args = module(
        structs.clone(),
        function(
            vec![],
            vec![local(list_ty, true)],
            vec![collection_call(
                Some(lid(0)),
                CollectionOp::New,
                false,
                vec![Operand::Local(lid(0))],
            )],
        ),
    );
    expect_invalid(&with_args, "collection constructor takes no arguments");

    let with_callbacks = module(
        structs.clone(),
        function(
            vec![],
            vec![local(list_ty, true)],
            vec![instruction(InstructionKind::Call {
                dest: Some(lid(0)),
                target: CallTarget::Collection {
                    op: CollectionOp::New,
                    hash: Some(SymbolId::from_index(8)),
                    equals: None,
                    copy_a: false,
                    copy_b: false,
                },
                args: Vec::new(),
            })],
        ),
    );
    expect_invalid(&with_callbacks, "must not carry callbacks");

    let wrong_dest = module(
        structs,
        function(
            vec![],
            vec![local(Type::int(), true)],
            vec![collection_call(
                Some(lid(0)),
                CollectionOp::New,
                false,
                Vec::new(),
            )],
        ),
    );
    expect_invalid(&wrong_dest, "not a collection");
}

#[test]
fn collection_operation_receivers_and_modes_are_checked() {
    let list_int = Type::Struct(SymbolId::from_index(0));
    let structs = vec![list_struct(0, Type::int())];

    let valid_setup = || {
        vec![collection_call(
            Some(lid(0)),
            CollectionOp::New,
            false,
            Vec::new(),
        )]
    };

    let missing_markers = module(
        structs.clone(),
        function(
            vec![],
            vec![local(list_int, true), local(Type::int(), true)],
            vec![
                collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
                collection_call(
                    Some(lid(1)),
                    CollectionOp::Len,
                    false,
                    vec![Operand::Local(lid(0))],
                ),
            ],
        ),
    );
    expect_invalid(&missing_markers, "missing borrow markers before call");

    let wrong_kind = module(
        structs.clone(),
        function(
            vec![],
            vec![local(list_int, true), local(Type::int(), true)],
            vec![
                collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
                borrow_mut(0, lid(0)),
                collection_call(
                    Some(lid(1)),
                    CollectionOp::SetInsert,
                    true,
                    vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                ),
                end_borrow(0, lid(0)),
            ],
        ),
    );
    expect_invalid(&wrong_kind, "does not accept receiver");

    let wrong_arity = module(
        structs.clone(),
        function(
            vec![],
            vec![local(list_int, true)],
            vec![
                collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
                borrow_mut(0, lid(0)),
                collection_call(
                    None,
                    CollectionOp::ListPush,
                    true,
                    vec![Operand::Local(lid(0))],
                ),
                end_borrow(0, lid(0)),
            ],
        ),
    );
    expect_invalid(&wrong_arity, "expects 2 argument(s) including its receiver");

    let immutable = module(
        structs.clone(),
        function(
            vec![],
            vec![local(list_int, false), local(Type::int(), true)],
            vec![
                collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
                borrow_mut(0, lid(0)),
                collection_call(
                    None,
                    CollectionOp::ListPush,
                    true,
                    vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                ),
                end_borrow(0, lid(0)),
            ],
        ),
    );
    expect_invalid(&immutable, "immutable local");

    let read_only_receiver = module(
        structs.clone(),
        function(
            vec![lid(0)],
            vec![param(list_int, ParamMode::Read), local(Type::int(), true)],
            {
                let mut instructions = valid_setup();
                instructions.extend([
                    borrow_mut(0, lid(0)),
                    collection_call(
                        None,
                        CollectionOp::ListPush,
                        true,
                        vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                    ),
                    end_borrow(0, lid(0)),
                ]);
                instructions
            },
        ),
    );
    expect_invalid(&read_only_receiver, "read-only parameter local");

    let aliased_destination = module(
        structs.clone(),
        function(
            vec![],
            vec![local(list_int, true)],
            vec![
                collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
                borrow_mut(0, lid(0)),
                collection_call(
                    Some(lid(0)),
                    CollectionOp::ListPop,
                    true,
                    vec![Operand::Local(lid(0))],
                ),
                end_borrow(0, lid(0)),
            ],
        ),
    );
    expect_invalid(&aliased_destination, "aliases its receiver");

    let duplicate_exclusive = module(
        structs.clone(),
        function(
            vec![],
            vec![local(list_int, true), local(Type::int(), true)],
            vec![
                collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
                borrow_mut(0, lid(0)),
                collection_call(
                    Some(lid(1)),
                    CollectionOp::ListInsert,
                    false,
                    vec![
                        Operand::Local(lid(0)),
                        Operand::Local(lid(1)),
                        Operand::Local(lid(1)),
                    ],
                ),
                end_borrow(0, lid(0)),
            ],
        ),
    );
    expect_invalid(&duplicate_exclusive, "repeats exclusive local argument");

    let borrowed_take = module(
        structs.clone(),
        function(
            vec![lid(1)],
            vec![local(list_int, true), param(Type::int(), ParamMode::Read)],
            vec![
                collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
                borrow_mut(0, lid(0)),
                collection_call(
                    None,
                    CollectionOp::ListPush,
                    false,
                    vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                ),
                end_borrow(0, lid(0)),
            ],
        ),
    );
    expect_invalid(&borrowed_take, "moves read-only parameter local");
}

#[test]
fn collection_copy_slots_callbacks_and_results_are_checked() {
    let list_string = Type::Struct(SymbolId::from_index(0));
    let string_ty = Type::primitive(Primitive::String);
    let structs = vec![list_struct(0, string_ty)];

    let copied_string = module(
        structs.clone(),
        function(
            vec![lid(1)],
            vec![local(list_string, true), param(string_ty, ParamMode::Read)],
            vec![
                collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
                borrow_mut(0, lid(0)),
                borrow(1, lid(1)),
                collection_call(
                    None,
                    CollectionOp::ListPush,
                    true,
                    vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                ),
                end_borrow(1, lid(1)),
                end_borrow(0, lid(0)),
            ],
        ),
    );
    expect_invalid(&copied_string, "copy slot must have a Copy type");

    let list_int = Type::Struct(SymbolId::from_index(0));
    let int_list = vec![list_struct(0, Type::int())];

    let void_destination = module(
        int_list.clone(),
        function(
            vec![],
            vec![local(list_int, true), local(Type::int(), true)],
            vec![
                collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
                borrow_mut(0, lid(0)),
                collection_call(
                    Some(lid(1)),
                    CollectionOp::Clear,
                    true,
                    vec![Operand::Local(lid(0))],
                ),
                end_borrow(0, lid(0)),
            ],
        ),
    );
    expect_invalid(&void_destination, "returns void but has a destination");

    let wrong_option = module(
        int_list.clone(),
        function(
            vec![],
            vec![local(list_int, true), local(Type::int(), true)],
            vec![
                collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
                borrow_mut(0, lid(0)),
                collection_call(
                    Some(lid(1)),
                    CollectionOp::ListPop,
                    true,
                    vec![Operand::Local(lid(0))],
                ),
                end_borrow(0, lid(0)),
            ],
        ),
    );
    expect_invalid(&wrong_option, "Option");

    let map_int = Type::Struct(SymbolId::from_index(0));
    let maps = vec![map_struct(0, Type::int(), Type::int())];
    let missing_callbacks = module(
        maps,
        function(
            vec![],
            vec![local(map_int, true), local(Type::int(), true)],
            vec![
                collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
                borrow(0, lid(0)),
                collection_call(
                    Some(lid(1)),
                    CollectionOp::MapContainsKey,
                    true,
                    vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
                ),
                end_borrow(0, lid(0)),
            ],
        ),
    );
    expect_invalid(&missing_callbacks, "requires a resolved hash method");
}

#[test]
fn primitive_hash_mir_checks_argument_and_destination() {
    let hash = |dest, arg| {
        instruction(InstructionKind::Call {
            dest,
            target: CallTarget::HashValue,
            args: vec![arg],
        })
    };

    let float_argument = module(
        vec![],
        function(
            vec![],
            vec![
                local(Type::primitive(Primitive::F64), true),
                local(Type::int(), true),
            ],
            vec![hash(Some(lid(1)), Operand::Local(lid(0)))],
        ),
    );
    expect_invalid(
        &float_argument,
        "`hash` argument must be a hashable primitive",
    );

    let wrong_destination = module(
        vec![],
        function(
            vec![],
            vec![local(Type::int(), true), local(Type::bool(), true)],
            vec![hash(Some(lid(1)), Operand::Local(lid(0)))],
        ),
    );
    expect_invalid(&wrong_destination, "`hash` destination must be int");

    let missing_destination = module(
        vec![],
        function(
            vec![],
            vec![local(Type::int(), true)],
            vec![hash(None, Operand::Local(lid(0)))],
        ),
    );
    expect_invalid(&missing_destination, "`hash` call requires a destination");
}
