//! Malformed-MIR checks for compiler-known collection operations.

mod common;

use common::lower_source;
use yom_diagnostics::DiagnosticCode;
use yom_hir::CallTarget;
use yom_mir::{
    BasicBlock, CollectionFacts, Instruction, InstructionKind, LocalId, MirEnum, MirEnumField,
    MirField, MirFunction, MirLocal, MirModule, MirStruct, MirVariant, Operand, ParamMode,
    Terminator, TerminatorKind, verify_module, verify_module_with_facts,
};
use yom_resolve::SymbolId;
use yom_source::{SourceId, SourceSpan};
use yom_types::{
    CollectionInfo, CollectionKind, CollectionOp, ConstValue, Layout, Primitive, Type,
};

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
    collection_call_flags(dest, op, copy_a, false, args)
}

fn collection_call_flags(
    dest: Option<LocalId>,
    op: CollectionOp,
    copy_a: bool,
    copy_b: bool,
    args: Vec<Operand>,
) -> Instruction {
    instruction(InstructionKind::Call {
        dest,
        target: CallTarget::Collection {
            op,
            hash: None,
            equals: None,
            copy_a,
            copy_b,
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
        lexical_mut_loops: Vec::new(),
    }
}

fn module(structs: Vec<MirStruct>, function: MirFunction) -> MirModule {
    module_full(Vec::new(), structs, vec![function])
}

fn module_full(
    enums: Vec<MirEnum>,
    structs: Vec<MirStruct>,
    functions: Vec<MirFunction>,
) -> MirModule {
    MirModule {
        enums,
        structs,
        functions,
        tests: Vec::new(),
    }
}

fn callback_hash(symbol: usize, key: Type) -> MirFunction {
    let mut callback = function(
        vec![lid(0)],
        vec![param(key, ParamMode::Read), local(Type::int(), false)],
        vec![instruction(InstructionKind::Const {
            dest: lid(1),
            value: ConstValue::Int(0),
        })],
    );
    callback.symbol = Some(SymbolId::from_index(symbol));
    callback.name = "hash".to_owned();
    callback.return_type = Type::int();
    callback.blocks[0].terminator = Terminator {
        kind: TerminatorKind::Return {
            value: Some(Operand::Local(lid(1))),
        },
        span: sp(),
    };
    callback
}

fn callback_equals(symbol: usize, key: Type) -> MirFunction {
    let mut callback = function(
        vec![lid(0), lid(1)],
        vec![
            param(key, ParamMode::Read),
            param(key, ParamMode::Read),
            local(Type::bool(), false),
        ],
        vec![instruction(InstructionKind::Const {
            dest: lid(2),
            value: ConstValue::Bool(false),
        })],
    );
    callback.symbol = Some(SymbolId::from_index(symbol));
    callback.name = "equals".to_owned();
    callback.return_type = Type::bool();
    callback.blocks[0].terminator = Terminator {
        kind: TerminatorKind::Return {
            value: Some(Operand::Local(lid(2))),
        },
        span: sp(),
    };
    callback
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

    let with_copy_flags = module(
        structs.clone(),
        function(
            vec![],
            vec![local(list_ty, true)],
            vec![collection_call_flags(
                Some(lid(0)),
                CollectionOp::New,
                true,
                false,
                Vec::new(),
            )],
        ),
    );
    expect_invalid(&with_copy_flags, "must not carry copy slot flags");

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
                    true,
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

    let map_string = Type::Struct(SymbolId::from_index(0));
    let map_structs = vec![map_struct(0, string_ty(), string_ty())];
    let duplicate_exclusive = module(
        map_structs,
        function(
            vec![lid(1)],
            vec![local(map_string, true), param(string_ty(), ParamMode::Take)],
            vec![
                collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
                borrow_mut(0, lid(0)),
                collection_call_flags(
                    None,
                    CollectionOp::MapInsert,
                    false,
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
        string_list_structs(),
        function(
            vec![lid(1)],
            vec![
                local(Type::Struct(SymbolId::from_index(0)), true),
                param(string_ty(), ParamMode::Read),
            ],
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

fn string_ty() -> Type {
    Type::primitive(Primitive::String)
}

fn string_list_structs() -> Vec<MirStruct> {
    vec![list_struct(0, string_ty())]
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
                collection_call_flags(
                    Some(lid(1)),
                    CollectionOp::MapContainsKey,
                    true,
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
fn collection_receiver_must_be_initialized_and_live() {
    let list_int = Type::Struct(SymbolId::from_index(0));
    let structs = vec![list_struct(0, Type::int())];

    let uninitialized = module(
        structs.clone(),
        function(
            vec![],
            vec![local(list_int, true), local(Type::int(), true)],
            vec![
                borrow(0, lid(0)),
                collection_call(
                    Some(lid(1)),
                    CollectionOp::Len,
                    true,
                    vec![Operand::Local(lid(0))],
                ),
                end_borrow(0, lid(0)),
            ],
        ),
    );
    expect_invalid(&uninitialized, "use of uninitialized local");

    let moved = module(
        structs,
        function(
            vec![],
            vec![
                local(list_int, true),
                local(Type::int(), true),
                local(list_int, true),
            ],
            vec![
                collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
                instruction(InstructionKind::Move {
                    dest: lid(2),
                    source: lid(0),
                }),
                borrow(0, lid(0)),
                collection_call(
                    Some(lid(1)),
                    CollectionOp::Len,
                    true,
                    vec![Operand::Local(lid(0))],
                ),
                end_borrow(0, lid(0)),
            ],
        ),
    );
    expect_invalid(&moved, "use of moved-from local");
}

#[test]
fn collection_copy_flags_must_match_slot_copyability() {
    let list_int = Type::Struct(SymbolId::from_index(0));
    let map_int = Type::Struct(SymbolId::from_index(2));
    let ints = list_struct(0, Type::int());
    let maps = map_struct(2, Type::int(), Type::int());

    let false_on_copy = module(
        vec![ints.clone()],
        function(
            vec![],
            vec![local(list_int, true), local(Type::int(), true)],
            vec![
                collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
                borrow(0, lid(0)),
                collection_call(
                    Some(lid(1)),
                    CollectionOp::Len,
                    false,
                    vec![Operand::Local(lid(0))],
                ),
                end_borrow(0, lid(0)),
            ],
        ),
    );
    expect_invalid(
        &false_on_copy,
        "copy_a slot must be true for a Copy element or key type",
    );

    let copy_b_on_list = module(
        vec![ints],
        function(
            vec![],
            vec![local(list_int, true), local(Type::int(), true)],
            vec![
                collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
                borrow(0, lid(0)),
                collection_call_flags(
                    Some(lid(1)),
                    CollectionOp::Len,
                    true,
                    true,
                    vec![Operand::Local(lid(0))],
                ),
                end_borrow(0, lid(0)),
            ],
        ),
    );
    expect_invalid(
        &copy_b_on_list,
        "only Map operations accept a copy_b value slot flag",
    );

    let copy_b_false_on_map = module(
        vec![maps],
        function(
            vec![],
            vec![local(map_int, true), local(Type::int(), true)],
            vec![
                collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
                borrow(0, lid(0)),
                collection_call_flags(
                    Some(lid(1)),
                    CollectionOp::Len,
                    true,
                    false,
                    vec![Operand::Local(lid(0))],
                ),
                end_borrow(0, lid(0)),
            ],
        ),
    );
    expect_invalid(
        &copy_b_false_on_map,
        "copy_b slot must be true for a Copy Map value type",
    );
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

#[allow(clippy::too_many_arguments)]
fn collection_call_full(
    dest: Option<LocalId>,
    op: CollectionOp,
    hash: Option<usize>,
    equals: Option<usize>,
    copy_a: bool,
    copy_b: bool,
    args: Vec<Operand>,
) -> Instruction {
    instruction(InstructionKind::Call {
        dest,
        target: CallTarget::Collection {
            op,
            hash: hash.map(SymbolId::from_index),
            equals: equals.map(SymbolId::from_index),
            copy_a,
            copy_b,
        },
        args,
    })
}

#[test]
fn collection_take_arguments_are_consumed_in_flow() {
    #[derive(Clone, Copy)]
    enum PostUse {
        Drop,
        Print,
        Move,
    }

    let check = |label: &str,
                 structs: Vec<MirStruct>,
                 callbacks: Vec<MirFunction>,
                 locals: Vec<MirLocal>,
                 base: Vec<Instruction>,
                 consumed: Vec<LocalId>| {
        for post in [PostUse::Drop, PostUse::Print, PostUse::Move] {
            for target in &consumed {
                let mut instructions = base.clone();
                let mut case_locals = locals.clone();
                let needle = match post {
                    PostUse::Drop => {
                        instructions.push(instruction(InstructionKind::Drop { local: *target }));
                        "drop of moved-from local"
                    }
                    PostUse::Print => {
                        instructions.push(instruction(InstructionKind::Call {
                            dest: None,
                            target: CallTarget::Print,
                            args: vec![Operand::Local(*target)],
                        }));
                        "use of moved-from local"
                    }
                    PostUse::Move => {
                        let dest = lid(case_locals.len());
                        case_locals.push(local(string_ty(), true));
                        instructions.push(instruction(InstructionKind::Move {
                            dest,
                            source: *target,
                        }));
                        "use of moved-from local"
                    }
                };
                let mut functions = vec![function(vec![], case_locals, instructions)];
                functions.extend(callbacks.clone());
                let module = module_full(Vec::new(), structs.clone(), functions);
                let diagnostics = verify_module(&module)
                    .expect_err("moved collection take argument must not be reused");
                assert!(
                    diagnostics
                        .iter()
                        .any(|diagnostic| diagnostic.message.contains(needle)),
                    "{label}: expected {needle:?}, got {:?}",
                    diagnostics
                        .iter()
                        .map(|diagnostic| diagnostic.message.as_str())
                        .collect::<Vec<_>>()
                );
            }
        }
    };

    let list_string = Type::Struct(SymbolId::from_index(0));
    let list_structs = vec![list_struct(0, string_ty())];

    let push_locals = vec![local(list_string, true), local(string_ty(), true)];
    let push_base = vec![
        collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
        instruction(InstructionKind::MakeString {
            dest: lid(1),
            value: "x".to_owned(),
        }),
        borrow_mut(0, lid(0)),
        collection_call(
            None,
            CollectionOp::ListPush,
            false,
            vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
        ),
        end_borrow(0, lid(0)),
    ];
    check(
        "ListPush",
        list_structs.clone(),
        Vec::new(),
        push_locals,
        push_base,
        vec![lid(1)],
    );

    let insert_locals = vec![
        local(list_string, true),
        local(Type::int(), true),
        local(string_ty(), true),
    ];
    let insert_base = vec![
        collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
        instruction(InstructionKind::Const {
            dest: lid(1),
            value: ConstValue::Int(0),
        }),
        instruction(InstructionKind::MakeString {
            dest: lid(2),
            value: "x".to_owned(),
        }),
        borrow_mut(0, lid(0)),
        collection_call(
            None,
            CollectionOp::ListInsert,
            false,
            vec![
                Operand::Local(lid(0)),
                Operand::Local(lid(1)),
                Operand::Local(lid(2)),
            ],
        ),
        end_borrow(0, lid(0)),
    ];
    check(
        "ListInsert",
        list_structs,
        Vec::new(),
        insert_locals,
        insert_base,
        vec![lid(2)],
    );

    let map_string = Type::Struct(SymbolId::from_index(0));
    let map_structs = vec![map_struct(0, string_ty(), string_ty())];
    let map_callbacks = vec![
        callback_hash(10, string_ty()),
        callback_equals(11, string_ty()),
    ];
    let map_insert_locals = vec![
        local(map_string, true),
        local(string_ty(), true),
        local(string_ty(), true),
    ];
    let map_insert_base = vec![
        collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
        instruction(InstructionKind::MakeString {
            dest: lid(1),
            value: "k".to_owned(),
        }),
        instruction(InstructionKind::MakeString {
            dest: lid(2),
            value: "v".to_owned(),
        }),
        borrow_mut(0, lid(0)),
        collection_call_full(
            None,
            CollectionOp::MapInsert,
            Some(10),
            Some(11),
            false,
            false,
            vec![
                Operand::Local(lid(0)),
                Operand::Local(lid(1)),
                Operand::Local(lid(2)),
            ],
        ),
        end_borrow(0, lid(0)),
    ];
    check(
        "MapInsert",
        map_structs.clone(),
        map_callbacks.clone(),
        map_insert_locals,
        map_insert_base,
        vec![lid(1), lid(2)],
    );

    let map_remove_locals = vec![local(map_string, true), local(string_ty(), true)];
    let map_remove_base = vec![
        collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
        instruction(InstructionKind::MakeString {
            dest: lid(1),
            value: "k".to_owned(),
        }),
        borrow_mut(0, lid(0)),
        collection_call_full(
            None,
            CollectionOp::MapRemove,
            Some(10),
            Some(11),
            false,
            false,
            vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
        ),
        end_borrow(0, lid(0)),
    ];
    check(
        "MapRemove",
        map_structs,
        map_callbacks.clone(),
        map_remove_locals,
        map_remove_base,
        vec![lid(1)],
    );

    let set_string = Type::Struct(SymbolId::from_index(0));
    let set_structs = vec![collection_struct(0, CollectionKind::Set, vec![string_ty()])];
    let set_locals = vec![local(set_string, true), local(string_ty(), true)];
    for (label, op) in [
        ("SetInsert", CollectionOp::SetInsert),
        ("SetRemove", CollectionOp::SetRemove),
    ] {
        let base = vec![
            collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
            instruction(InstructionKind::MakeString {
                dest: lid(1),
                value: "k".to_owned(),
            }),
            borrow_mut(0, lid(0)),
            collection_call_full(
                None,
                op,
                Some(10),
                Some(11),
                false,
                false,
                vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
            ),
            end_borrow(0, lid(0)),
        ];
        check(
            label,
            set_structs.clone(),
            map_callbacks.clone(),
            set_locals.clone(),
            base,
            vec![lid(1)],
        );
    }

    // Copy read arguments remain live after the call.
    let list_int = Type::Struct(SymbolId::from_index(0));
    let int_locals = vec![local(list_int, true), local(Type::int(), true)];
    let int_base = vec![
        collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
        instruction(InstructionKind::Const {
            dest: lid(1),
            value: ConstValue::Int(7),
        }),
        borrow_mut(0, lid(0)),
        collection_call(
            None,
            CollectionOp::ListPush,
            true,
            vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
        ),
        end_borrow(0, lid(0)),
        instruction(InstructionKind::Call {
            dest: None,
            target: CallTarget::Print,
            args: vec![Operand::Local(lid(1))],
        }),
    ];
    let copy_read = module_full(
        Vec::new(),
        vec![list_struct(0, Type::int())],
        vec![function(vec![], int_locals, int_base)],
    );
    verify_module(&copy_read).expect("Copy read argument remains live");
}

#[test]
fn lowered_collection_temporary_moves_verify() {
    let module = lower_source(concat!(
        "fn main():\n",
        "    var xs: List[string] = List[string]()\n",
        "    let one = \"x\"\n",
        "    xs.push(move one)\n",
    ));
    verify_module(&module).expect("lowered non-Copy collection move verifies");
}

fn option_enum(symbol: usize, name: &str, payload: Type) -> MirEnum {
    MirEnum {
        symbol: SymbolId::from_index(symbol),
        name: name.to_owned(),
        variants: vec![
            MirVariant {
                name: "None".to_owned(),
                discriminant: 0,
                payload: Vec::new(),
            },
            MirVariant {
                name: "Some".to_owned(),
                discriminant: 1,
                payload: vec![MirEnumField {
                    ty: payload,
                    offset: 8,
                }],
            },
        ],
        copyable: false,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}

fn list_pop_module(name: &str) -> MirModule {
    non_copy_pop(name, string_ty())
}

fn non_copy_pop(name: &str, payload: Type) -> MirModule {
    let list_ty = Type::Struct(SymbolId::from_index(0));
    let option_ty = Type::Enum(SymbolId::from_index(1));
    module_full(
        vec![option_enum(1, name, payload)],
        vec![list_struct(0, payload)],
        vec![function(
            vec![],
            vec![local(list_ty, true), local(option_ty, true)],
            vec![
                collection_call(Some(lid(0)), CollectionOp::New, false, Vec::new()),
                borrow_mut(0, lid(0)),
                collection_call(
                    Some(lid(1)),
                    CollectionOp::ListPop,
                    false,
                    vec![Operand::Local(lid(0))],
                ),
                end_borrow(0, lid(0)),
            ],
        )],
    )
}

fn list_binding(index: usize, element: Type) -> (SymbolId, CollectionInfo) {
    (
        SymbolId::from_index(index),
        CollectionInfo {
            kind: CollectionKind::List,
            arguments: vec![element],
        },
    )
}

fn pop_facts(payload: Type) -> CollectionFacts {
    let option = (SymbolId::from_index(1), payload);
    CollectionFacts::from_pairs([option], [list_binding(0, payload)])
}

fn verify_pop(
    module: &MirModule,
    facts: &CollectionFacts,
) -> Result<yom_mir::VerifiedMir, Vec<yom_diagnostics::Diagnostic>> {
    verify_module_with_facts(module, None, &Default::default(), facts)
}

fn expect_pop_error(module: &MirModule, facts: &CollectionFacts, needle: &str) {
    let diagnostics = verify_pop(module, facts).expect_err("pop must be rejected");
    assert!(
        diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::INVALID_MIR
                && diagnostic.span == Some(sp())
                && diagnostic.message.contains(needle)
        }),
        "expected {needle:?} at pop, got {diagnostics:?}"
    );
}

#[test]
fn collection_option_destination_rejects_duplicate_symbol_identity() {
    let mut module = list_pop_module("Option[string]");
    let duplicate = option_enum(2, "Option[string]", string_ty());
    module.enums.push(duplicate);
    let facts = pop_facts(string_ty());
    verify_pop(&module, &facts).expect("pop into genuine Option symbol 1 verifies");

    module.functions[0].locals[1].ty = Type::Enum(SymbolId::from_index(2));
    expect_pop_error(&module, &facts, "untrusted Option destination");
}

#[test]
fn collection_option_destination_rejects_unbound_receiver() {
    let mut module = list_pop_module("Option[string]");
    module.structs.push(list_struct(3, string_ty()));
    let facts = pop_facts(string_ty());
    verify_pop(&module, &facts).expect("bound receiver verifies");
    module.functions[0].locals[0].ty = Type::Struct(SymbolId::from_index(3));
    expect_pop_error(&module, &facts, "untrusted collection receiver");
}

#[test]
fn collection_option_destination_requires_matching_facts() {
    let module = list_pop_module("Option[string]");
    expect_invalid(&module, "untrusted collection receiver");
    for options in [vec![], vec![(SymbolId::from_index(1), Type::int())]] {
        let facts = CollectionFacts::from_pairs(options, [list_binding(0, string_ty())]);
        expect_pop_error(&module, &facts, "untrusted Option destination");
    }
}

#[test]
fn collection_option_destination_coalesces_only_identical_bindings() {
    let module = list_pop_module("Option[string]");
    let option = (SymbolId::from_index(1), string_ty());
    let list = list_binding(0, string_ty());
    let repeated = CollectionFacts::from_pairs([option; 2], [list.clone(), list.clone()]);
    verify_pop(&module, &repeated).expect("identical bindings coalesce");

    let wrong = (option.0, Type::int());
    let other = list_binding(0, Type::int());
    let mut malformed = module;
    malformed.enums[0].variants.clear();
    for facts in [
        CollectionFacts::from_pairs([option, wrong], [list.clone()]),
        CollectionFacts::from_pairs([wrong, option], [list.clone()]),
        CollectionFacts::from_pairs([option], [list.clone(), other.clone()]),
        CollectionFacts::from_pairs([option], [other, list.clone()]),
        CollectionFacts::from_pairs([option], [list, list_binding(1, string_ty())]),
    ] {
        let errors = verify_pop(&malformed, &facts).expect_err("conflict precedes MIR checks");
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code, DiagnosticCode::INVALID_MIR);
        assert_eq!(errors[0].span, None);
        assert_eq!(errors[0].message, "conflicting collection identity facts");
    }
}

#[test]
fn collection_option_destination_accepts_nominal_payload() {
    let symbol = SymbolId::from_index(3);
    let payload = Type::Struct(symbol);
    let mut module = non_copy_pop("Option[Item]", payload);
    module.structs.push(MirStruct {
        symbol,
        name: "Item".to_owned(),
        fields: vec![MirField {
            name: "value".to_owned(),
            ty: string_ty(),
            offset: 0,
        }],
        destruction_hook: None,
        copyable: false,
        collection: None,
        layout: Layout { size: 8, align: 8 },
    });
    verify_pop(&module, &pop_facts(payload)).expect("nominal Item payload verifies");
}

#[test]
fn collection_option_destination_checks_nested_collection_metadata() {
    let inner = Type::Struct(SymbolId::from_index(3));
    let mut module = non_copy_pop("Option[List[int]]", inner);
    module.structs.push(list_struct(3, Type::int()));
    let facts = CollectionFacts::from_pairs(
        [(SymbolId::from_index(1), inner)],
        [list_binding(0, inner), list_binding(3, Type::int())],
    );
    verify_pop(&module, &facts).expect("nested List[int] payload verifies");
    module.structs[1] = list_struct(3, string_ty());
    expect_pop_error(&module, &facts, "untrusted collection receiver");
}

#[test]
fn collection_option_destination_must_be_canonical_shell() {
    let facts = pop_facts(string_ty());
    let canonical = list_pop_module("Option[string]");
    verify_pop(&canonical, &facts).expect("canonical Option shell verifies");
    for name in ["user.Option[string]", "CustomOption"] {
        let module = list_pop_module(name);
        expect_pop_error(&module, &facts, "canonical `Option[...]` shell");
    }
}

fn expect_invalid_option_shape(module: &MirModule) {
    expect_pop_error(
        module,
        &pop_facts(string_ty()),
        "is not the canonical `Option[",
    );
}

#[test]
fn collection_option_destination_rejects_extra_variant() {
    let mut module = list_pop_module("Option[string]");
    module.enums[0].variants.push(MirVariant {
        name: "Other".to_owned(),
        discriminant: 2,
        payload: Vec::new(),
    });
    expect_invalid_option_shape(&module);
}

#[test]
fn collection_option_destination_rejects_swapped_variants() {
    let mut module = list_pop_module("Option[string]");
    module.enums[0].variants.swap(0, 1);
    expect_invalid_option_shape(&module);
}
