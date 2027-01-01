//! Malformed-MIR verification tests for Stage 6 iteration instructions and
//! scoped loop-borrow metadata (ADR-041).

mod common;

use common::{lower_source, lower_source_with_facts};
use yom_diagnostics::DiagnosticCode;
use yom_hir::CallTarget;
use yom_mir::{
    BasicBlock, BlockLexicalMutLoops, Instruction, InstructionKind, IterMode, IterSourceKind,
    LexicalMutLoopBinding, LocalId, MirEnum, MirEnumField, MirField, MirFunction, MirLocal,
    MirModule, MirStruct, MirVariant, ParamMode, Terminator, TerminatorKind, verify_module,
    verify_module_with_facts,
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

fn borrowed(ty: Type, mutable: bool) -> MirLocal {
    MirLocal {
        ty,
        name: "binding".to_owned(),
        span: Some(sp()),
        mutable,
        is_param: false,
        is_borrowed: true,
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

fn set_struct(symbol: usize, element: Type) -> MirStruct {
    collection_struct(symbol, CollectionKind::Set, vec![element])
}

fn function(locals: Vec<MirLocal>, instructions: Vec<Instruction>) -> MirFunction {
    MirFunction {
        symbol: Some(SymbolId::from_index(0)),
        name: "main".to_owned(),
        params: Vec::new(),
        locals,
        blocks: vec![block(instructions, TerminatorKind::Return { value: None })],
        return_type: Type::void(),
        span: sp(),
        destruction_hook_for: None,
        lexical_mut_loops: Vec::new(),
    }
}

fn function_blocks(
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
        assert!(
            diagnostic.message.contains("invalid MIR")
                || diagnostic.message.contains("mismatch")
                || diagnostic.message.contains("iteration")
                || diagnostic.message.contains("writeback")
                || diagnostic.message.contains("mut iteration")
                || diagnostic.message.contains("borrowed")
                || diagnostic.message.contains("undefined"),
            "unexpected diagnostic: {}",
            diagnostic.message
        );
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

fn iter_next(
    dest: usize,
    root: usize,
    cursor: usize,
    slot: usize,
    found: usize,
    source: IterSourceKind,
    mode: IterMode,
) -> Instruction {
    instruction(InstructionKind::IterNext {
        dest: lid(dest),
        root: lid(root),
        cursor: lid(cursor),
        slot: lid(slot),
        found: lid(found),
        source,
        mode,
    })
}

fn iter_write_back(value: usize, root: usize, slot: usize, source: IterSourceKind) -> Instruction {
    instruction(InstructionKind::IterWriteBack {
        value: lid(value),
        root: lid(root),
        slot: lid(slot),
        source,
    })
}

fn new_list(dest: usize) -> Instruction {
    instruction(InstructionKind::Call {
        dest: Some(lid(dest)),
        target: CallTarget::Collection {
            op: CollectionOp::New,
            hash: None,
            equals: None,
            copy_a: false,
            copy_b: false,
        },
        args: Vec::new(),
    })
}

fn const_int(dest: usize, value: i64) -> Instruction {
    instruction(InstructionKind::Const {
        dest: lid(dest),
        value: yom_types::ConstValue::Int(value),
    })
}

fn const_bool(dest: usize, value: bool) -> Instruction {
    instruction(InstructionKind::Const {
        dest: lid(dest),
        value: yom_types::ConstValue::Bool(value),
    })
}

fn list_iter_locals() -> Vec<MirLocal> {
    vec![
        local(Type::Struct(SymbolId::from_index(0)), true),
        borrowed(Type::int(), false),
        local(Type::int(), true),
        local(Type::int(), true),
        local(Type::bool(), true),
    ]
}

fn list_iter_setup(source: IterSourceKind, mode: IterMode) -> Vec<Instruction> {
    vec![
        new_list(0),
        const_int(2, 0),
        const_int(3, 0),
        const_bool(4, false),
        iter_next(1, 0, 2, 3, 4, source, mode),
    ]
}

fn list_module(instructions: Vec<Instruction>) -> MirModule {
    module(
        vec![list_struct(0, Type::int())],
        function(list_iter_locals(), instructions),
    )
}

#[test]
fn lowered_iteration_mir_verifies() {
    let (module, facts) = lower_source_with_facts(concat!(
        "struct Counter:\n",
        "    n: int\n",
        "impl Iterator[int] for Counter:\n",
        "    fn next(mut self) -> Option[int]:\n",
        "        if self.n > 0:\n",
        "            self.n = self.n - 1\n",
        "            return Option.Some(self.n)\n",
        "        return Option.None\n",
        "fn main():\n",
        "    var arr: [int; 2] = [1, 2]\n",
        "    for mut x in arr:\n",
        "        x += 1\n",
        "    var xs: List[int] = List[int]()\n",
        "    xs.push(1)\n",
        "    for x in xs:\n",
        "        print(x)\n",
        "    for x in move xs:\n",
        "        print(x)\n",
        "    var m: Map[string, int] = Map[string, int]()\n",
        "    let key = \"k\"\n",
        "    match m.insert(move key, 1):\n",
        "        case Option.Some(v):\n",
        "            print(v)\n",
        "        case Option.None:\n",
        "            print(0)\n",
        "    for k in m:\n",
        "        print(k)\n",
        "    var s: Set[int] = Set[int]()\n",
        "    let a = s.insert(1)\n",
        "    for x in s:\n",
        "        print(x)\n",
        "    let c = Counter { n: 2 }\n",
        "    for x in move c:\n",
        "        print(x)\n",
    ));
    let verified = verify_module_with_facts(&module, None, &Default::default(), &facts)
        .expect("valid lowered iteration verifies");
    let has_next = verified.module().functions.iter().any(|function| {
        function.blocks.iter().any(|block| {
            block
                .instructions
                .iter()
                .any(|instruction| matches!(instruction.kind, InstructionKind::IterNext { .. }))
        })
    });
    assert!(has_next, "lowered program should contain IterNext");
}

#[test]
fn valid_scoped_iteration_mir_verifies() {
    let setup = list_iter_setup(IterSourceKind::List, IterMode::Mut);
    let mut mut_locals = list_iter_locals();
    mut_locals[1] = borrowed(Type::int(), true);
    let mut_module = module(
        vec![list_struct(0, Type::int())],
        function_blocks(
            "main",
            0,
            Vec::new(),
            mut_locals,
            vec![
                block(
                    setup,
                    TerminatorKind::Branch {
                        condition: yom_mir::Operand::Local(lid(4)),
                        then_block: yom_mir::BlockId::from_index(1),
                        else_block: yom_mir::BlockId::from_index(2),
                    },
                ),
                block(
                    vec![
                        const_int(1, 7),
                        iter_write_back(1, 0, 3, IterSourceKind::List),
                    ],
                    TerminatorKind::Return { value: None },
                ),
                block(Vec::new(), TerminatorKind::Return { value: None }),
            ],
            Type::void(),
        ),
    );
    verify_module(&mut_module).expect("valid mut iteration verifies");

    let mut read = list_iter_setup(IterSourceKind::List, IterMode::Read);
    read.pop();
    read.push(iter_next(
        1,
        0,
        2,
        3,
        4,
        IterSourceKind::List,
        IterMode::Read,
    ));
    let read_locals = vec![
        local(Type::Struct(SymbolId::from_index(0)), true),
        borrowed(Type::int(), false),
        local(Type::int(), true),
        local(Type::int(), true),
        local(Type::bool(), true),
    ];
    verify_module(&module(
        vec![list_struct(0, Type::int())],
        function(read_locals, read),
    ))
    .expect("valid read iteration verifies");

    let take_locals = vec![
        local(Type::Struct(SymbolId::from_index(0)), true),
        local(Type::int(), true),
        local(Type::int(), true),
        local(Type::int(), true),
        local(Type::bool(), true),
    ];
    let mut take = list_iter_setup(IterSourceKind::List, IterMode::Take);
    take.pop();
    take.push(iter_next(
        1,
        0,
        2,
        3,
        4,
        IterSourceKind::List,
        IterMode::Take,
    ));
    // Owned Take destination is reinitialized by the instruction; it must not
    // hold a borrowed flag.
    verify_module(&module(
        vec![list_struct(0, Type::int())],
        function(take_locals, take),
    ))
    .expect("valid take iteration verifies");
}

#[test]
fn iter_next_checks_root_kind_length_and_element_type() {
    let mut instructions = list_iter_setup(IterSourceKind::List, IterMode::Read);
    instructions.pop();
    instructions.push(iter_next(
        1,
        0,
        2,
        3,
        4,
        IterSourceKind::Set,
        IterMode::Read,
    ));
    expect_invalid(&list_module(instructions), "does not match root");

    let mut array_len = list_iter_setup(IterSourceKind::Array { length: 3 }, IterMode::Read);
    array_len.pop();
    array_len.push(iter_next(
        1,
        0,
        2,
        3,
        4,
        IterSourceKind::Array { length: 3 },
        IterMode::Read,
    ));
    expect_invalid(&list_module(array_len), "is not an array");

    let array_locals = vec![
        local(
            Type::Array {
                element: yom_types::ArrayElement::Primitive(Primitive::Int),
                length: 2,
            },
            true,
        ),
        borrowed(Type::int(), false),
        local(Type::int(), true),
        local(Type::int(), true),
        local(Type::bool(), true),
    ];
    let array_mismatch = vec![
        const_int(2, 0),
        const_int(3, 0),
        const_bool(4, false),
        iter_next(
            1,
            0,
            2,
            3,
            4,
            IterSourceKind::Array { length: 3 },
            IterMode::Read,
        ),
    ];
    expect_invalid(
        &module(Vec::new(), function(array_locals.clone(), array_mismatch)),
        "does not match type length",
    );

    let mut wrong_dest = list_iter_locals();
    wrong_dest[1] = borrowed(Type::primitive(Primitive::String), false);
    let mut instructions = list_iter_setup(IterSourceKind::List, IterMode::Read);
    instructions.pop();
    instructions.push(iter_next(
        1,
        0,
        2,
        3,
        4,
        IterSourceKind::List,
        IterMode::Read,
    ));
    expect_invalid(
        &module(
            vec![list_struct(0, Type::int())],
            function(wrong_dest, instructions),
        ),
        "destination type",
    );

    let mut wrong_cursor = list_iter_locals();
    wrong_cursor[2] = local(Type::bool(), true);
    expect_invalid(
        &module(
            vec![list_struct(0, Type::int())],
            function(
                wrong_cursor,
                list_iter_setup(IterSourceKind::List, IterMode::Read),
            ),
        ),
        "iteration cursor must have type `int`",
    );
}

#[test]
fn iter_next_checks_scoped_borrow_metadata_and_modes() {
    let mut read_not_borrowed = list_iter_locals();
    read_not_borrowed[1] = local(Type::int(), false);
    expect_invalid(
        &module(
            vec![list_struct(0, Type::int())],
            function(
                read_not_borrowed,
                list_iter_setup(IterSourceKind::List, IterMode::Read),
            ),
        ),
        "read iteration destination must be an immutable borrowed local",
    );

    let mut read_mutable = list_iter_locals();
    read_mutable[1] = borrowed(Type::int(), true);
    expect_invalid(
        &module(
            vec![list_struct(0, Type::int())],
            function(
                read_mutable,
                list_iter_setup(IterSourceKind::List, IterMode::Read),
            ),
        ),
        "read iteration destination must be an immutable borrowed local",
    );

    let mut mut_immutable = list_iter_locals();
    mut_immutable[1] = borrowed(Type::int(), false);
    expect_invalid(
        &module(
            vec![list_struct(0, Type::int())],
            function(
                mut_immutable,
                list_iter_setup(IterSourceKind::List, IterMode::Mut),
            ),
        ),
        "mut iteration destination must be a mutable borrowed local",
    );

    let mut mut_not_borrowed = list_iter_locals();
    mut_not_borrowed[1] = local(Type::int(), true);
    expect_invalid(
        &module(
            vec![list_struct(0, Type::int())],
            function(
                mut_not_borrowed,
                list_iter_setup(IterSourceKind::List, IterMode::Mut),
            ),
        ),
        "mut iteration destination must be a mutable borrowed local",
    );

    let mut_set = list_iter_locals();
    let set_instructions = list_iter_setup(IterSourceKind::Set, IterMode::Mut);
    // Keep the setup but use a Set root through the module below.
    expect_invalid(
        &module(
            vec![set_struct(0, Type::int())],
            function(mut_set, set_instructions),
        ),
        "cannot mutably iterate hash keys",
    );

    let mut take_borrowed = list_iter_locals();
    take_borrowed[1] = borrowed(Type::int(), false);
    expect_invalid(
        &module(
            vec![list_struct(0, Type::int())],
            function(
                take_borrowed,
                list_iter_setup(IterSourceKind::List, IterMode::Take),
            ),
        ),
        "take iteration destination must be an owned local",
    );

    let mut take_param = list_iter_locals();
    take_param[1] = param(Type::int(), ParamMode::Take);
    expect_invalid(
        &module(
            vec![list_struct(0, Type::int())],
            function(
                take_param,
                list_iter_setup(IterSourceKind::List, IterMode::Take),
            ),
        ),
        "take iteration destination must be an owned local",
    );

    let mut take_borrowed_root = list_iter_locals();
    take_borrowed_root[0] = borrowed(Type::Struct(SymbolId::from_index(0)), true);
    take_borrowed_root[1] = local(Type::int(), true);
    expect_invalid(
        &module(
            vec![list_struct(0, Type::int())],
            function(
                take_borrowed_root,
                list_iter_setup(IterSourceKind::List, IterMode::Take),
            ),
        ),
        "take iteration root must be an owned local",
    );
}

#[test]
fn iter_next_checks_initialization_aliasing_and_writeback_linkage() {
    let alias = vec![
        new_list(0),
        const_int(1, 0),
        const_int(3, 0),
        const_bool(4, false),
        iter_next(1, 0, 1, 3, 4, IterSourceKind::List, IterMode::Take),
    ];
    let alias_locals = vec![
        local(Type::Struct(SymbolId::from_index(0)), true),
        local(Type::int(), true),
        local(Type::int(), true),
        local(Type::int(), true),
        local(Type::bool(), true),
    ];
    expect_invalid(
        &module(
            vec![list_struct(0, Type::int())],
            function(alias_locals, alias),
        ),
        "aliases its local operands",
    );

    let uninitialized = vec![
        const_int(2, 0),
        const_int(3, 0),
        const_bool(4, false),
        iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Read),
    ];
    expect_invalid(
        &module(
            vec![list_struct(0, Type::int())],
            function(list_iter_locals(), uninitialized),
        ),
        "use of uninitialized local",
    );

    let mut missing_writeback = list_iter_setup(IterSourceKind::List, IterMode::Mut);
    missing_writeback.push(const_int(1, 9));
    expect_invalid(
        &list_module(missing_writeback),
        "mutated without a following writeback",
    );

    let mut forged_writeback = list_iter_setup(IterSourceKind::List, IterMode::Read);
    forged_writeback.push(iter_write_back(1, 0, 3, IterSourceKind::List));
    expect_invalid(
        &list_module(forged_writeback),
        "writeback value must be a mutable borrowed loop binding",
    );

    let mut mismatched_root = list_iter_locals();
    mismatched_root.push(local(Type::Struct(SymbolId::from_index(0)), true));
    let mut instructions = list_iter_setup(IterSourceKind::List, IterMode::Mut);
    instructions.push(const_int(1, 5));
    instructions.push(iter_write_back(1, 5, 3, IterSourceKind::List));
    let mut structs = vec![list_struct(0, Type::int())];
    structs.push(list_struct(6, Type::int()));
    mismatched_root[5] = local(Type::Struct(SymbolId::from_index(6)), true);
    expect_invalid(
        &module(structs, function(mismatched_root, instructions)),
        "does not match a `for mut` iteration binding",
    );

    let mut wrong_slot = list_iter_setup(IterSourceKind::List, IterMode::Mut);
    wrong_slot.push(const_int(1, 5));
    wrong_slot.push(iter_write_back(1, 0, 2, IterSourceKind::List));
    expect_invalid(
        &list_module(wrong_slot),
        "does not match a `for mut` iteration binding",
    );

    let mut duplicate_writeback = list_iter_setup(IterSourceKind::List, IterMode::Mut);
    duplicate_writeback.push(const_int(1, 5));
    duplicate_writeback.push(iter_write_back(1, 0, 3, IterSourceKind::List));
    duplicate_writeback.push(iter_write_back(1, 0, 3, IterSourceKind::List));
    expect_invalid(&list_module(duplicate_writeback), "no preceding mutation");

    let mut mutated_twice = list_iter_setup(IterSourceKind::List, IterMode::Mut);
    mutated_twice.push(const_int(1, 5));
    mutated_twice.push(const_int(1, 6));
    mutated_twice.push(iter_write_back(1, 0, 3, IterSourceKind::List));
    expect_invalid(
        &list_module(mutated_twice),
        "mutated again before its writeback",
    );

    let mut wrong_source = list_iter_setup(IterSourceKind::List, IterMode::Mut);
    wrong_source.push(const_int(1, 5));
    wrong_source.push(iter_write_back(
        1,
        0,
        3,
        IterSourceKind::Array { length: 0 },
    ));
    expect_invalid(
        &list_module(wrong_source),
        "does not match a `for mut` iteration binding",
    );

    for source in [IterSourceKind::MapKeys, IterSourceKind::Set] {
        let mut hash_writeback = list_iter_setup(IterSourceKind::List, IterMode::Mut);
        hash_writeback.push(const_int(1, 5));
        hash_writeback.push(iter_write_back(1, 0, 3, source));
        expect_invalid(
            &list_module(hash_writeback),
            "writeback is only valid for array/List iteration",
        );
    }

    let mut wrong_slot_type = list_iter_setup(IterSourceKind::List, IterMode::Mut);
    wrong_slot_type.push(const_int(1, 5));
    wrong_slot_type.push(iter_write_back(1, 0, 3, IterSourceKind::List));
    let mut wrong_slot_locals = list_iter_locals();
    wrong_slot_locals[1] = borrowed(Type::int(), true);
    wrong_slot_locals[3] = local(Type::bool(), true);
    expect_invalid(
        &module(
            vec![list_struct(0, Type::int())],
            function(wrong_slot_locals, wrong_slot_type),
        ),
        "writeback slot must be int",
    );
}

fn array_int_2_local(mutable: bool, name: &str) -> MirLocal {
    let mut entry = local(
        Type::Array {
            element: yom_types::ArrayElement::Primitive(Primitive::Int),
            length: 2,
        },
        mutable,
    );
    entry.name = name.to_owned();
    entry
}

fn initialized_int_array_setup() -> Vec<Instruction> {
    vec![
        instruction(InstructionKind::ArrayAlloc {
            dest: lid(0),
            element: yom_types::ArrayElement::Primitive(Primitive::Int),
            length: 2,
        }),
        instruction(InstructionKind::IndexStore {
            object: lid(0),
            index: yom_mir::Operand::Const(yom_types::ConstValue::Int(0)),
            length: 2,
            value: yom_mir::Operand::Const(yom_types::ConstValue::Int(1)),
        }),
        instruction(InstructionKind::IndexStore {
            object: lid(0),
            index: yom_mir::Operand::Const(yom_types::ConstValue::Int(1)),
            length: 2,
            value: yom_mir::Operand::Const(yom_types::ConstValue::Int(2)),
        }),
    ]
}

fn array_mut_iter_locals() -> Vec<MirLocal> {
    vec![
        array_int_2_local(true, "arr"),
        borrowed(Type::int(), true),
        local(Type::int(), true),
        local(Type::int(), true),
        local(Type::bool(), true),
    ]
}

fn array_mut_iter_branch_blocks(
    setup_init: Vec<Instruction>,
    body: Vec<Instruction>,
) -> Vec<BasicBlock> {
    let mut head = initialized_int_array_setup();
    head.extend(setup_init);
    head.push(const_int(2, 0));
    head.push(const_int(3, 0));
    head.push(const_bool(4, false));
    head.push(iter_next(
        1,
        0,
        2,
        3,
        4,
        IterSourceKind::Array { length: 2 },
        IterMode::Mut,
    ));
    vec![
        block(
            head,
            TerminatorKind::Branch {
                condition: yom_mir::Operand::Local(lid(4)),
                then_block: yom_mir::BlockId::from_index(1),
                else_block: yom_mir::BlockId::from_index(2),
            },
        ),
        block(body, TerminatorKind::Return { value: None }),
        block(Vec::new(), TerminatorKind::Return { value: None }),
    ]
}

#[test]
fn array_mut_writeback_verifies_and_rejects_forged_slot_overwrites() {
    let valid = module(
        Vec::new(),
        function_blocks(
            "main",
            0,
            Vec::new(),
            array_mut_iter_locals(),
            array_mut_iter_branch_blocks(
                Vec::new(),
                vec![
                    const_int(1, 5),
                    iter_write_back(1, 0, 3, IterSourceKind::Array { length: 2 }),
                ],
            ),
            Type::void(),
        ),
    );
    verify_module(&valid).expect("valid array mut writeback verifies");

    for forged in [2, 3, -1, i64::MAX] {
        let forged_slot = module(
            Vec::new(),
            function_blocks(
                "main",
                0,
                Vec::new(),
                array_mut_iter_locals(),
                array_mut_iter_branch_blocks(
                    Vec::new(),
                    vec![
                        const_int(1, 5),
                        const_int(3, forged),
                        iter_write_back(1, 0, 3, IterSourceKind::Array { length: 2 }),
                    ],
                ),
                Type::void(),
            ),
        );
        expect_invalid(&forged_slot, "cannot modify active iteration slot %3");
    }
}

#[test]
fn iter_next_found_false_edge_rejects_outputs_and_split_slot_writes() {
    let take_locals = vec![
        local(Type::Struct(SymbolId::from_index(0)), true),
        local(Type::primitive(Primitive::String), true),
        local(Type::int(), true),
        local(Type::int(), true),
        local(Type::bool(), true),
    ];
    let drop_false = module(
        vec![list_struct(0, Type::primitive(Primitive::String))],
        function_blocks(
            "main",
            0,
            Vec::new(),
            take_locals.clone(),
            vec![
                block(
                    vec![
                        new_list(0),
                        const_int(2, 0),
                        const_int(3, 0),
                        const_bool(4, false),
                        iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Take),
                    ],
                    TerminatorKind::Branch {
                        condition: yom_mir::Operand::Local(lid(4)),
                        then_block: yom_mir::BlockId::from_index(1),
                        else_block: yom_mir::BlockId::from_index(2),
                    },
                ),
                block(
                    vec![instruction(InstructionKind::Drop { local: lid(1) })],
                    TerminatorKind::Return { value: None },
                ),
                block(
                    vec![instruction(InstructionKind::Drop { local: lid(1) })],
                    TerminatorKind::Return { value: None },
                ),
            ],
            Type::void(),
        ),
    );
    expect_invalid(&drop_false, "use of uninitialized local %1");

    let read_locals = vec![
        local(Type::Struct(SymbolId::from_index(0)), true),
        borrowed(Type::primitive(Primitive::String), false),
        local(Type::int(), true),
        local(Type::int(), true),
        local(Type::bool(), true),
    ];
    let print_false = module(
        vec![list_struct(0, Type::primitive(Primitive::String))],
        function_blocks(
            "main",
            0,
            Vec::new(),
            read_locals,
            vec![
                block(
                    vec![
                        new_list(0),
                        const_int(2, 0),
                        const_int(3, 0),
                        const_bool(4, false),
                        iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Read),
                    ],
                    TerminatorKind::Branch {
                        condition: yom_mir::Operand::Local(lid(4)),
                        then_block: yom_mir::BlockId::from_index(1),
                        else_block: yom_mir::BlockId::from_index(2),
                    },
                ),
                block(Vec::new(), TerminatorKind::Return { value: None }),
                block(
                    vec![instruction(InstructionKind::Call {
                        dest: None,
                        target: CallTarget::Print,
                        args: vec![yom_mir::Operand::Local(lid(1))],
                    })],
                    TerminatorKind::Return { value: None },
                ),
            ],
            Type::void(),
        ),
    );
    expect_invalid(&print_false, "use of uninitialized local %1");

    let return_false = module(
        vec![list_struct(0, Type::primitive(Primitive::String))],
        function_blocks(
            "main",
            0,
            Vec::new(),
            take_locals.clone(),
            vec![
                block(
                    vec![
                        new_list(0),
                        const_int(2, 0),
                        const_int(3, 0),
                        const_bool(4, false),
                        iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Take),
                    ],
                    TerminatorKind::Branch {
                        condition: yom_mir::Operand::Local(lid(4)),
                        then_block: yom_mir::BlockId::from_index(1),
                        else_block: yom_mir::BlockId::from_index(2),
                    },
                ),
                block(
                    Vec::new(),
                    TerminatorKind::Return {
                        value: Some(yom_mir::Operand::Local(lid(1))),
                    },
                ),
                block(
                    Vec::new(),
                    TerminatorKind::Return {
                        value: Some(yom_mir::Operand::Local(lid(1))),
                    },
                ),
            ],
            Type::primitive(Primitive::String),
        ),
    );
    expect_invalid(&return_false, "use of uninitialized local %1");

    let mut_setup = vec![
        new_list(0),
        const_int(2, 0),
        const_int(3, 0),
        const_bool(4, false),
        iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Mut),
    ];
    let slot_false = module(
        vec![list_struct(0, Type::int())],
        function_blocks(
            "main",
            0,
            Vec::new(),
            vec![
                local(Type::Struct(SymbolId::from_index(0)), true),
                borrowed(Type::int(), true),
                local(Type::int(), true),
                local(Type::int(), true),
                local(Type::bool(), true),
            ],
            vec![
                block(
                    mut_setup,
                    TerminatorKind::Branch {
                        condition: yom_mir::Operand::Local(lid(4)),
                        then_block: yom_mir::BlockId::from_index(1),
                        else_block: yom_mir::BlockId::from_index(2),
                    },
                ),
                block(
                    vec![
                        const_int(1, 5),
                        iter_write_back(1, 0, 3, IterSourceKind::List),
                    ],
                    TerminatorKind::Return { value: None },
                ),
                block(
                    vec![iter_write_back(1, 0, 3, IterSourceKind::List)],
                    TerminatorKind::Return { value: None },
                ),
            ],
            Type::void(),
        ),
    );
    expect_invalid(&slot_false, "use of uninitialized local");
    expect_invalid(&slot_false, "does not match a `for mut` iteration binding");
}

#[test]
fn iter_next_rejects_partially_initialized_arrays_and_live_take_binding() {
    for mode in [IterMode::Read, IterMode::Take] {
        let dest = if mode == IterMode::Read {
            borrowed(Type::int(), false)
        } else {
            local(Type::int(), true)
        };
        let mut instructions = vec![
            instruction(InstructionKind::ArrayAlloc {
                dest: lid(0),
                element: yom_types::ArrayElement::Primitive(Primitive::Int),
                length: 2,
            }),
            instruction(InstructionKind::IndexStore {
                object: lid(0),
                index: yom_mir::Operand::Const(yom_types::ConstValue::Int(0)),
                length: 2,
                value: yom_mir::Operand::Const(yom_types::ConstValue::Int(1)),
            }),
            const_int(2, 0),
            const_int(3, 0),
            const_bool(4, false),
        ];
        instructions.push(iter_next(
            1,
            0,
            2,
            3,
            4,
            IterSourceKind::Array { length: 2 },
            mode,
        ));
        let partial = module(
            Vec::new(),
            function(
                vec![
                    array_int_2_local(true, "arr"),
                    dest,
                    local(Type::int(), true),
                    local(Type::int(), true),
                    local(Type::bool(), true),
                ],
                instructions,
            ),
        );
        expect_invalid(&partial, "is not fully initialized");
    }

    let live_take = module(
        vec![list_struct(0, Type::primitive(Primitive::String))],
        function(
            vec![
                local(Type::Struct(SymbolId::from_index(0)), true),
                local(Type::primitive(Primitive::String), true),
                local(Type::int(), true),
                local(Type::int(), true),
                local(Type::bool(), true),
            ],
            vec![
                new_list(0),
                instruction(InstructionKind::MakeString {
                    dest: lid(1),
                    value: "existing".to_owned(),
                }),
                const_int(2, 0),
                const_int(3, 0),
                const_bool(4, false),
                iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Take),
            ],
        ),
    );
    expect_invalid(&live_take, "already live");
}

fn holder_struct(symbol: usize) -> MirStruct {
    MirStruct {
        symbol: SymbolId::from_index(symbol),
        name: "Holder".to_owned(),
        fields: vec![MirField {
            name: "n".to_owned(),
            ty: Type::int(),
            offset: 0,
        }],
        destruction_hook: None,
        copyable: true,
        collection: None,
        layout: Layout { size: 8, align: 8 },
    }
}

fn choice_enum(symbol: usize) -> MirEnum {
    MirEnum {
        symbol: SymbolId::from_index(symbol),
        name: "Choice".to_owned(),
        variants: vec![MirVariant {
            name: "Value".to_owned(),
            discriminant: 0,
            payload: vec![MirEnumField {
                ty: Type::int(),
                offset: 8,
            }],
        }],
        copyable: true,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}

fn read_test_locals(root_ty: Type, dest_ty: Type) -> Vec<MirLocal> {
    vec![
        local(root_ty, true),
        borrowed(dest_ty, false),
        local(Type::int(), true),
        local(Type::int(), true),
        local(Type::bool(), true),
    ]
}

#[test]
fn read_iteration_binding_rejects_mutation_escape_and_replacement() {
    let int_list = || vec![list_struct(0, Type::int())];

    // User `MutReceiver` call on a Read loop binding.
    let mut call_instructions = list_iter_setup(IterSourceKind::List, IterMode::Read);
    call_instructions.push(instruction(InstructionKind::Call {
        dest: None,
        target: CallTarget::Function(SymbolId::from_index(1)),
        args: vec![yom_mir::Operand::Local(lid(1))],
    }));
    let helper = function_blocks(
        "bump",
        1,
        vec![lid(0)],
        vec![param(Type::int(), ParamMode::MutReceiver)],
        vec![block(Vec::new(), TerminatorKind::Return { value: None })],
        Type::void(),
    );
    let mut module_call = module(
        vec![list_struct(0, Type::int())],
        function(list_iter_locals(), call_instructions),
    );
    module_call.functions.push(helper);
    expect_invalid(&module_call, "read-only iteration view");

    // Collection `MutReceiver` call on a Read binding holding a List.
    let mut collection_setup = vec![
        new_list(0),
        const_int(2, 0),
        const_int(3, 0),
        const_bool(4, false),
        iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Read),
    ];
    collection_setup.push(instruction(InstructionKind::Call {
        dest: None,
        target: CallTarget::Collection {
            op: CollectionOp::Clear,
            hash: None,
            equals: None,
            copy_a: false,
            copy_b: false,
        },
        args: vec![yom_mir::Operand::Local(lid(1))],
    }));
    let nested_list = module(
        vec![
            list_struct(0, Type::Struct(SymbolId::from_index(1))),
            list_struct(1, Type::int()),
        ],
        function(
            read_test_locals(
                Type::Struct(SymbolId::from_index(0)),
                Type::Struct(SymbolId::from_index(1)),
            ),
            collection_setup,
        ),
    );
    expect_invalid(&nested_list, "read-only iteration view");

    // FieldStore on a Read struct binding.
    let mut field_instructions = list_iter_setup(IterSourceKind::List, IterMode::Read);
    field_instructions.push(instruction(InstructionKind::FieldStore {
        object: lid(1),
        struct_symbol: SymbolId::from_index(1),
        field_index: 0,
        value: yom_mir::Operand::Const(yom_types::ConstValue::Int(7)),
    }));
    let field_store = module(
        vec![
            list_struct(0, Type::Struct(SymbolId::from_index(1))),
            holder_struct(1),
        ],
        function(
            read_test_locals(
                Type::Struct(SymbolId::from_index(0)),
                Type::Struct(SymbolId::from_index(1)),
            ),
            field_instructions,
        ),
    );
    expect_invalid(&field_store, "read-only iteration view");

    // EnumFieldStore on a Read enum binding.
    let mut enum_instructions = vec![
        new_list(0),
        const_int(2, 0),
        const_int(3, 0),
        const_bool(4, false),
        iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Read),
    ];
    enum_instructions.push(instruction(InstructionKind::EnumFieldStore {
        object: lid(1),
        enum_symbol: SymbolId::from_index(0),
        variant_index: 0,
        field_index: 0,
        value: yom_mir::Operand::Const(yom_types::ConstValue::Int(7)),
    }));
    let enum_store = MirModule {
        enums: vec![choice_enum(0)],
        structs: vec![list_struct(1, Type::Enum(SymbolId::from_index(0)))],
        functions: vec![function(
            read_test_locals(
                Type::Struct(SymbolId::from_index(1)),
                Type::Enum(SymbolId::from_index(0)),
            ),
            enum_instructions,
        )],
        tests: Vec::new(),
    };
    expect_invalid(&enum_store, "read-only iteration view");

    // IndexStore on a Read array binding.
    let array_ty = Type::Array {
        element: yom_types::ArrayElement::Primitive(Primitive::Int),
        length: 2,
    };
    let mut index_instructions = vec![
        new_list(0),
        const_int(2, 0),
        const_int(3, 0),
        const_bool(4, false),
        iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Read),
    ];
    index_instructions.push(instruction(InstructionKind::IndexStore {
        object: lid(1),
        index: yom_mir::Operand::Const(yom_types::ConstValue::Int(0)),
        length: 2,
        value: yom_mir::Operand::Const(yom_types::ConstValue::Int(7)),
    }));
    let index_store = module(
        vec![list_struct(0, array_ty)],
        function(
            read_test_locals(Type::Struct(SymbolId::from_index(0)), array_ty),
            index_instructions,
        ),
    );
    expect_invalid(&index_store, "read-only iteration view");

    // Destination replacement through Const and Call.
    let const_replace = module(
        int_list(),
        function(
            list_iter_locals(),
            vec![
                new_list(0),
                const_int(2, 0),
                const_int(3, 0),
                const_bool(4, false),
                iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Read),
                const_int(1, 9),
            ],
        ),
    );
    expect_invalid(&const_replace, "cannot replace read-only iteration binding");

    let mut call_replace_instructions = list_iter_setup(IterSourceKind::List, IterMode::Read);
    call_replace_instructions.push(instruction(InstructionKind::Call {
        dest: Some(lid(1)),
        target: CallTarget::Clone,
        args: vec![yom_mir::Operand::Const(yom_types::ConstValue::Int(1))],
    }));
    let call_replace = module(
        int_list(),
        function(list_iter_locals(), call_replace_instructions),
    );
    expect_invalid(&call_replace, "cannot replace read-only iteration binding");

    // EnumUnpack destination replacement.
    let mut unpack_instructions = list_iter_setup(IterSourceKind::List, IterMode::Read);
    unpack_instructions.push(instruction(InstructionKind::EnumUnpack {
        object: lid(2),
        enum_symbol: SymbolId::from_index(0),
        variant_index: 0,
        dests: vec![lid(1)],
    }));
    let unpack_replace = MirModule {
        enums: vec![choice_enum(0)],
        structs: int_list(),
        functions: vec![function(list_iter_locals(), unpack_instructions)],
        tests: Vec::new(),
    };
    expect_invalid(
        &unpack_replace,
        "cannot replace read-only iteration binding",
    );

    // Returning a non-Copy Read loop binding.
    let return_read = module(
        vec![list_struct(0, Type::primitive(Primitive::String))],
        function_blocks(
            "main",
            0,
            Vec::new(),
            vec![
                local(Type::Struct(SymbolId::from_index(0)), true),
                borrowed(Type::primitive(Primitive::String), false),
                local(Type::int(), true),
                local(Type::int(), true),
                local(Type::bool(), true),
            ],
            vec![
                block(
                    vec![
                        new_list(0),
                        const_int(2, 0),
                        const_int(3, 0),
                        const_bool(4, false),
                        iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Read),
                    ],
                    TerminatorKind::Branch {
                        condition: yom_mir::Operand::Local(lid(4)),
                        then_block: yom_mir::BlockId::from_index(1),
                        else_block: yom_mir::BlockId::from_index(2),
                    },
                ),
                block(
                    Vec::new(),
                    TerminatorKind::Return {
                        value: Some(yom_mir::Operand::Local(lid(1))),
                    },
                ),
                block(
                    Vec::new(),
                    TerminatorKind::Return {
                        value: Some(yom_mir::Operand::Local(lid(1))),
                    },
                ),
            ],
            Type::primitive(Primitive::String),
        ),
    );
    expect_invalid(&return_read, "cannot return borrowed local");
}

#[test]
fn writeback_structure_requires_active_metadata_and_blocks_advance_and_enum_unpack() {
    // A cancelled mutation at the next IterNext is rejected.
    let advance = module(
        vec![list_struct(0, Type::int())],
        function_blocks(
            "main",
            0,
            Vec::new(),
            vec![
                local(Type::Struct(SymbolId::from_index(0)), true),
                borrowed(Type::int(), true),
                local(Type::int(), true),
                local(Type::int(), true),
                local(Type::bool(), true),
            ],
            vec![block(
                vec![
                    new_list(0),
                    const_int(2, 0),
                    const_int(3, 0),
                    const_bool(4, false),
                    iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Mut),
                    const_int(1, 5),
                    iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Mut),
                    iter_write_back(1, 0, 3, IterSourceKind::List),
                ],
                TerminatorKind::Return { value: None },
            )],
            Type::void(),
        ),
    );
    expect_invalid(&advance, "writeback before the next iteration advance");

    // Writeback before any matching IterNext is rejected.
    let before = module(
        vec![list_struct(0, Type::int())],
        function(
            vec![
                local(Type::Struct(SymbolId::from_index(0)), true),
                borrowed(Type::int(), true),
                local(Type::int(), true),
                local(Type::int(), true),
                local(Type::bool(), true),
            ],
            vec![
                new_list(0),
                const_int(2, 0),
                const_int(3, 0),
                const_bool(4, false),
                const_int(1, 5),
                iter_write_back(1, 0, 3, IterSourceKind::List),
                iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Mut),
            ],
        ),
    );
    expect_invalid(&before, "does not match a `for mut` iteration binding");

    // Call destination and EnumUnpack destination writes are mutation barriers.
    let mut call_dest = vec![
        new_list(0),
        const_int(2, 0),
        const_int(3, 0),
        const_bool(4, false),
        iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Mut),
    ];
    call_dest.push(instruction(InstructionKind::Call {
        dest: Some(lid(1)),
        target: CallTarget::Clone,
        args: vec![yom_mir::Operand::Const(yom_types::ConstValue::Int(5))],
    }));
    let call_dest_module = module(
        vec![list_struct(0, Type::int())],
        function(
            vec![
                local(Type::Struct(SymbolId::from_index(0)), true),
                borrowed(Type::int(), true),
                local(Type::int(), true),
                local(Type::int(), true),
                local(Type::bool(), true),
            ],
            call_dest,
        ),
    );
    // `Clone` writes its destination before the next mutation/writeback; a
    // branch is not required for this structural diagnostic.
    expect_invalid(&call_dest_module, "mutated without a following writeback");

    let mut enum_dest = vec![
        new_list(0),
        const_int(2, 0),
        const_int(3, 0),
        const_bool(4, false),
        iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Mut),
    ];
    enum_dest.push(instruction(InstructionKind::EnumUnpack {
        object: lid(2),
        enum_symbol: SymbolId::from_index(0),
        variant_index: 0,
        dests: vec![lid(1)],
    }));
    let enum_dest_module = MirModule {
        enums: vec![choice_enum(0)],
        structs: vec![list_struct(0, Type::int())],
        functions: vec![function(
            vec![
                local(Type::Struct(SymbolId::from_index(0)), true),
                borrowed(Type::int(), true),
                local(Type::int(), true),
                local(Type::int(), true),
                local(Type::bool(), true),
            ],
            enum_dest,
        )],
        tests: Vec::new(),
    };
    expect_invalid(&enum_dest_module, "mutated without a following writeback");

    // A break/exit path from the loop body keeps flowing state, but the
    // active iteration status ends outside the loop region.
    let post_loop = MirModule {
        structs: vec![list_struct(0, Type::int())],
        enums: Vec::new(),
        functions: vec![function_blocks(
            "main",
            0,
            Vec::new(),
            vec![
                local(Type::Struct(SymbolId::from_index(0)), true),
                borrowed(Type::int(), true),
                local(Type::int(), true),
                local(Type::int(), true),
                local(Type::bool(), true),
            ],
            vec![
                block(
                    vec![
                        new_list(0),
                        const_int(2, 0),
                        const_int(3, 0),
                        const_bool(4, false),
                        iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Mut),
                    ],
                    TerminatorKind::Branch {
                        condition: yom_mir::Operand::Local(lid(4)),
                        then_block: yom_mir::BlockId::from_index(1),
                        else_block: yom_mir::BlockId::from_index(2),
                    },
                ),
                block(
                    vec![
                        const_int(1, 5),
                        iter_write_back(1, 0, 3, IterSourceKind::List),
                    ],
                    TerminatorKind::Goto {
                        target: yom_mir::BlockId::from_index(3),
                    },
                ),
                block(
                    Vec::new(),
                    TerminatorKind::Goto {
                        target: yom_mir::BlockId::from_index(3),
                    },
                ),
                block(
                    vec![
                        const_int(1, 7),
                        iter_write_back(1, 0, 3, IterSourceKind::List),
                    ],
                    TerminatorKind::Return { value: None },
                ),
            ],
            Type::void(),
        )],
        tests: Vec::new(),
    };
    expect_invalid(
        &post_loop,
        "mut iteration binding %1 is mutated while its iteration is not active",
    );

    // Two body predecessors feeding the same post-exit join through the
    // found-false exit must also lose active status.
    let two_predecessor_join = MirModule {
        structs: vec![list_struct(0, Type::int())],
        enums: Vec::new(),
        functions: vec![function_blocks(
            "main",
            0,
            Vec::new(),
            vec![
                local(Type::Struct(SymbolId::from_index(0)), true),
                borrowed(Type::int(), true),
                local(Type::int(), true),
                local(Type::int(), true),
                local(Type::bool(), true),
                local(Type::bool(), true),
            ],
            vec![
                block(
                    vec![
                        new_list(0),
                        const_int(2, 0),
                        const_int(3, 0),
                        const_bool(4, false),
                        iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Mut),
                    ],
                    TerminatorKind::Branch {
                        condition: yom_mir::Operand::Local(lid(4)),
                        then_block: yom_mir::BlockId::from_index(1),
                        else_block: yom_mir::BlockId::from_index(2),
                    },
                ),
                block(
                    vec![const_bool(5, true)],
                    TerminatorKind::Branch {
                        condition: yom_mir::Operand::Local(lid(5)),
                        then_block: yom_mir::BlockId::from_index(4),
                        else_block: yom_mir::BlockId::from_index(5),
                    },
                ),
                block(
                    Vec::new(),
                    TerminatorKind::Goto {
                        target: yom_mir::BlockId::from_index(3),
                    },
                ),
                block(
                    vec![
                        const_int(1, 7),
                        iter_write_back(1, 0, 3, IterSourceKind::List),
                    ],
                    TerminatorKind::Return { value: None },
                ),
                block(
                    vec![
                        const_int(1, 5),
                        iter_write_back(1, 0, 3, IterSourceKind::List),
                    ],
                    TerminatorKind::Goto {
                        target: yom_mir::BlockId::from_index(3),
                    },
                ),
                block(
                    vec![
                        const_int(1, 6),
                        iter_write_back(1, 0, 3, IterSourceKind::List),
                    ],
                    TerminatorKind::Goto {
                        target: yom_mir::BlockId::from_index(3),
                    },
                ),
            ],
            Type::void(),
        )],
        tests: Vec::new(),
    };
    expect_invalid(
        &two_predecessor_join,
        "mut iteration binding %1 is mutated while its iteration is not active",
    );
}

fn string_holder_struct(symbol: usize) -> MirStruct {
    MirStruct {
        symbol: SymbolId::from_index(symbol),
        name: "StringHolder".to_owned(),
        fields: vec![MirField {
            name: "text".to_owned(),
            ty: Type::primitive(Primitive::String),
            offset: 0,
        }],
        destruction_hook: None,
        copyable: false,
        collection: None,
        layout: Layout { size: 8, align: 8 },
    }
}

#[test]
fn returning_borrowed_loop_bindings_is_rejected_for_copy_and_non_copy_values() {
    // Copy struct.
    for mode in [IterMode::Read, IterMode::Mut] {
        let mut locals = vec![
            local(Type::Struct(SymbolId::from_index(0)), true),
            borrowed(Type::Struct(SymbolId::from_index(1)), mode == IterMode::Mut),
            local(Type::int(), true),
            local(Type::int(), true),
            local(Type::bool(), true),
        ];
        let blocks = vec![
            block(
                vec![
                    new_list(0),
                    const_int(2, 0),
                    const_int(3, 0),
                    const_bool(4, false),
                    iter_next(1, 0, 2, 3, 4, IterSourceKind::List, mode),
                ],
                TerminatorKind::Branch {
                    condition: yom_mir::Operand::Local(lid(4)),
                    then_block: yom_mir::BlockId::from_index(1),
                    else_block: yom_mir::BlockId::from_index(2),
                },
            ),
            block(
                Vec::new(),
                TerminatorKind::Return {
                    value: Some(yom_mir::Operand::Local(lid(1))),
                },
            ),
            block(
                Vec::new(),
                TerminatorKind::Return {
                    value: Some(yom_mir::Operand::Local(lid(1))),
                },
            ),
        ];
        let copy_struct = module(
            vec![
                list_struct(0, Type::Struct(SymbolId::from_index(1))),
                holder_struct(1),
            ],
            function_blocks(
                "main",
                0,
                Vec::new(),
                locals.clone(),
                blocks.clone(),
                Type::Struct(SymbolId::from_index(1)),
            ),
        );
        expect_invalid(&copy_struct, "cannot return borrowed local");

        let array_ty = Type::Array {
            element: yom_types::ArrayElement::Primitive(Primitive::Int),
            length: 2,
        };
        locals[1] = borrowed(array_ty, mode == IterMode::Mut);
        let copy_array = module(
            vec![list_struct(0, array_ty)],
            function_blocks("main", 0, Vec::new(), locals, blocks, array_ty),
        );
        expect_invalid(&copy_array, "cannot return borrowed local");
    }

    // Non-Copy struct and string.
    for (element_ty, root_struct) in [
        (
            Type::Struct(SymbolId::from_index(1)),
            vec![
                list_struct(0, Type::Struct(SymbolId::from_index(1))),
                string_holder_struct(1),
            ],
        ),
        (
            Type::primitive(Primitive::String),
            vec![list_struct(0, Type::primitive(Primitive::String))],
        ),
    ] {
        for mode in [IterMode::Read, IterMode::Mut] {
            let non_copy = module(
                root_struct.clone(),
                function_blocks(
                    "main",
                    0,
                    Vec::new(),
                    vec![
                        local(Type::Struct(SymbolId::from_index(0)), true),
                        borrowed(element_ty, mode == IterMode::Mut),
                        local(Type::int(), true),
                        local(Type::int(), true),
                        local(Type::bool(), true),
                    ],
                    vec![
                        block(
                            vec![
                                new_list(0),
                                const_int(2, 0),
                                const_int(3, 0),
                                const_bool(4, false),
                                iter_next(1, 0, 2, 3, 4, IterSourceKind::List, mode),
                            ],
                            TerminatorKind::Branch {
                                condition: yom_mir::Operand::Local(lid(4)),
                                then_block: yom_mir::BlockId::from_index(1),
                                else_block: yom_mir::BlockId::from_index(2),
                            },
                        ),
                        block(
                            Vec::new(),
                            TerminatorKind::Return {
                                value: Some(yom_mir::Operand::Local(lid(1))),
                            },
                        ),
                        block(
                            Vec::new(),
                            TerminatorKind::Return {
                                value: Some(yom_mir::Operand::Local(lid(1))),
                            },
                        ),
                    ],
                    element_ty,
                ),
            );
            expect_invalid(&non_copy, "cannot return borrowed local");
        }
    }
}

fn single_field_holder(symbol: usize, field_ty: Type, copyable: bool) -> MirStruct {
    MirStruct {
        symbol: SymbolId::from_index(symbol),
        name: "Holder".to_owned(),
        fields: vec![MirField {
            name: "field".to_owned(),
            ty: field_ty,
            offset: 0,
        }],
        destruction_hook: None,
        copyable,
        collection: None,
        layout: Layout { size: 8, align: 8 },
    }
}

fn read_view_mutation_module(
    field_ty: Type,
    holder_copyable: bool,
    extra_structs: Vec<MirStruct>,
    extra_enums: Vec<MirEnum>,
    action: impl FnOnce(usize) -> Vec<Instruction>,
    mut extra_functions: Vec<MirFunction>,
) -> MirModule {
    let mut instructions = vec![
        new_list(0),
        const_int(2, 0),
        const_int(3, 0),
        const_bool(4, false),
        iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Read),
        instruction(InstructionKind::FieldLoad {
            dest: lid(5),
            object: yom_mir::Operand::Local(lid(1)),
            struct_symbol: SymbolId::from_index(1),
            field_index: 0,
        }),
    ];
    instructions.extend(action(5));
    let mut structs = vec![
        list_struct(0, Type::Struct(SymbolId::from_index(1))),
        single_field_holder(1, field_ty, holder_copyable),
    ];
    structs.extend(extra_structs);
    let main = function(
        vec![
            local(Type::Struct(SymbolId::from_index(0)), true),
            borrowed(Type::Struct(SymbolId::from_index(1)), false),
            local(Type::int(), true),
            local(Type::int(), true),
            local(Type::bool(), true),
            borrowed(field_ty, false),
        ],
        instructions,
    );
    let mut functions = vec![main];
    functions.append(&mut extra_functions);
    MirModule {
        enums: extra_enums,
        structs,
        functions,
        tests: Vec::new(),
    }
}

#[test]
fn read_iteration_derived_views_and_buffer_push_are_rejected() {
    let inner_ty = Type::Struct(SymbolId::from_index(2));
    let inner = holder_struct(2);

    // Derived user MutReceiver call.
    let helper = function_blocks(
        "bump",
        20,
        vec![lid(0)],
        vec![param(inner_ty, ParamMode::MutReceiver)],
        vec![block(Vec::new(), TerminatorKind::Return { value: None })],
        Type::void(),
    );
    let user_call = read_view_mutation_module(
        inner_ty,
        true,
        vec![inner.clone()],
        Vec::new(),
        |temp| {
            vec![instruction(InstructionKind::Call {
                dest: None,
                target: CallTarget::Function(SymbolId::from_index(20)),
                args: vec![yom_mir::Operand::Local(lid(temp))],
            })]
        },
        vec![helper],
    );
    expect_invalid(&user_call, "read-only iteration view");

    // Derived collection MutReceiver call.
    let inner_list_symbol = 4;
    let inner_list_ty = Type::Struct(SymbolId::from_index(inner_list_symbol));
    let collection_call = read_view_mutation_module(
        inner_list_ty,
        false,
        vec![list_struct(inner_list_symbol, Type::int())],
        Vec::new(),
        |temp| {
            vec![instruction(InstructionKind::Call {
                dest: None,
                target: CallTarget::Collection {
                    op: CollectionOp::Clear,
                    hash: None,
                    equals: None,
                    copy_a: true,
                    copy_b: false,
                },
                args: vec![yom_mir::Operand::Local(lid(temp))],
            })]
        },
        Vec::new(),
    );
    expect_invalid(&collection_call, "read-only iteration view");

    // Derived env mut operation.
    let env_call = read_view_mutation_module(
        inner_list_ty,
        false,
        vec![list_struct(inner_list_symbol, Type::int())],
        Vec::new(),
        |temp| {
            vec![instruction(InstructionKind::Call {
                dest: None,
                target: CallTarget::Env(yom_types::EnvOp::Append),
                args: vec![yom_mir::Operand::Local(lid(temp))],
            })]
        },
        Vec::new(),
    );
    expect_invalid(&env_call, "read-only iteration view");

    // Derived FieldStore.
    let field_store = read_view_mutation_module(
        inner_ty,
        true,
        vec![inner.clone()],
        Vec::new(),
        |temp| {
            vec![instruction(InstructionKind::FieldStore {
                object: lid(temp),
                struct_symbol: SymbolId::from_index(2),
                field_index: 0,
                value: yom_mir::Operand::Const(yom_types::ConstValue::Int(7)),
            })]
        },
        Vec::new(),
    );
    expect_invalid(&field_store, "read-only iteration view");

    // Derived EnumFieldStore.
    let enum_ty = Type::Enum(SymbolId::from_index(3));
    let enum_store = read_view_mutation_module(
        enum_ty,
        true,
        Vec::new(),
        vec![choice_enum(3)],
        |temp| {
            vec![instruction(InstructionKind::EnumFieldStore {
                object: lid(temp),
                enum_symbol: SymbolId::from_index(3),
                variant_index: 0,
                field_index: 0,
                value: yom_mir::Operand::Const(yom_types::ConstValue::Int(7)),
            })]
        },
        Vec::new(),
    );
    expect_invalid(&enum_store, "read-only iteration view");

    // Derived IndexStore.
    let array_ty = Type::Array {
        element: yom_types::ArrayElement::Primitive(Primitive::Int),
        length: 2,
    };
    let index_store = read_view_mutation_module(
        array_ty,
        true,
        Vec::new(),
        Vec::new(),
        |temp| {
            vec![instruction(InstructionKind::IndexStore {
                object: lid(temp),
                index: yom_mir::Operand::Const(yom_types::ConstValue::Int(0)),
                length: 2,
                value: yom_mir::Operand::Const(yom_types::ConstValue::Int(1)),
            })]
        },
        Vec::new(),
    );
    expect_invalid(&index_store, "read-only iteration view");

    // Derived and direct BufferPush.
    let buffer_ty = Type::primitive(Primitive::Buffer);
    let derived_buffer_push = read_view_mutation_module(
        buffer_ty,
        false,
        Vec::new(),
        Vec::new(),
        |temp| {
            vec![instruction(InstructionKind::Call {
                dest: None,
                target: CallTarget::BufferPush,
                args: vec![
                    yom_mir::Operand::Local(lid(temp)),
                    yom_mir::Operand::Const(yom_types::ConstValue::Uint(1)),
                ],
            })]
        },
        Vec::new(),
    );
    expect_invalid(&derived_buffer_push, "read-only iteration view");

    let direct_buffer_push = module(
        vec![list_struct(0, buffer_ty)],
        function(
            vec![
                local(Type::Struct(SymbolId::from_index(0)), true),
                borrowed(buffer_ty, false),
                local(Type::int(), true),
                local(Type::int(), true),
                local(Type::bool(), true),
            ],
            vec![
                new_list(0),
                const_int(2, 0),
                const_int(3, 0),
                const_bool(4, false),
                iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Read),
                instruction(InstructionKind::Call {
                    dest: None,
                    target: CallTarget::BufferPush,
                    args: vec![
                        yom_mir::Operand::Local(lid(1)),
                        yom_mir::Operand::Const(yom_types::ConstValue::Uint(1)),
                    ],
                }),
            ],
        ),
    );
    expect_invalid(&direct_buffer_push, "read-only iteration view");

    // Derived mutable receiver on a Mut loop binding remains accepted.
    let mut_mutation = module(
        vec![
            list_struct(0, Type::Struct(SymbolId::from_index(1))),
            single_field_holder(1, inner_ty, true),
            holder_struct(2),
        ],
        function_blocks(
            "main",
            0,
            Vec::new(),
            vec![
                local(Type::Struct(SymbolId::from_index(0)), true),
                borrowed(Type::Struct(SymbolId::from_index(1)), true),
                local(Type::int(), true),
                local(Type::int(), true),
                local(Type::bool(), true),
                borrowed(inner_ty, false),
            ],
            vec![
                block(
                    vec![
                        new_list(0),
                        const_int(2, 0),
                        const_int(3, 0),
                        const_bool(4, false),
                        iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Mut),
                    ],
                    TerminatorKind::Branch {
                        condition: yom_mir::Operand::Local(lid(4)),
                        then_block: yom_mir::BlockId::from_index(1),
                        else_block: yom_mir::BlockId::from_index(2),
                    },
                ),
                block(
                    vec![
                        instruction(InstructionKind::FieldLoad {
                            dest: lid(5),
                            object: yom_mir::Operand::Local(lid(1)),
                            struct_symbol: SymbolId::from_index(1),
                            field_index: 0,
                        }),
                        instruction(InstructionKind::FieldStore {
                            object: lid(5),
                            struct_symbol: SymbolId::from_index(2),
                            field_index: 0,
                            value: yom_mir::Operand::Const(yom_types::ConstValue::Int(7)),
                        }),
                    ],
                    TerminatorKind::Return { value: None },
                ),
                block(Vec::new(), TerminatorKind::Return { value: None }),
            ],
            Type::void(),
        ),
    );
    verify_module(&mut_mutation).expect("Mut loop binding derived mutation verifies");

    // IndexLoad-derived view from a Read array binding.
    let struct_array_ty = Type::Array {
        element: yom_types::ArrayElement::Struct(SymbolId::from_index(2)),
        length: 2,
    };
    let index_load_view = MirModule {
        enums: Vec::new(),
        structs: vec![list_struct(0, struct_array_ty), holder_struct(2)],
        functions: vec![function(
            vec![
                local(Type::Struct(SymbolId::from_index(0)), true),
                borrowed(struct_array_ty, false),
                local(Type::int(), true),
                local(Type::int(), true),
                local(Type::bool(), true),
                borrowed(inner_ty, false),
            ],
            vec![
                new_list(0),
                const_int(2, 0),
                const_int(3, 0),
                const_bool(4, false),
                iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Read),
                instruction(InstructionKind::IndexLoad {
                    dest: lid(5),
                    object: yom_mir::Operand::Local(lid(1)),
                    index: yom_mir::Operand::Const(yom_types::ConstValue::Int(0)),
                    length: 2,
                }),
                instruction(InstructionKind::FieldStore {
                    object: lid(5),
                    struct_symbol: SymbolId::from_index(2),
                    field_index: 0,
                    value: yom_mir::Operand::Const(yom_types::ConstValue::Int(7)),
                }),
            ],
        )],
        tests: Vec::new(),
    };
    expect_invalid(&index_load_view, "read-only iteration view");
}

#[test]
fn array_alloc_forged_lengths_are_rejected_without_panicking() {
    for length in [yom_types::MAX_ARRAY_LENGTH + 1, usize::MAX] {
        let forged = module(
            Vec::new(),
            function(
                vec![local(
                    Type::Array {
                        element: yom_types::ArrayElement::Primitive(Primitive::Int),
                        length: 0,
                    },
                    true,
                )],
                vec![instruction(InstructionKind::ArrayAlloc {
                    dest: lid(0),
                    element: yom_types::ArrayElement::Primitive(Primitive::Int),
                    length,
                })],
            ),
        );
        expect_invalid(&forged, "array length");
    }

    let mismatched = module(
        Vec::new(),
        function(
            vec![local(
                Type::Array {
                    element: yom_types::ArrayElement::Primitive(Primitive::Int),
                    length: 4,
                },
                true,
            )],
            vec![instruction(InstructionKind::ArrayAlloc {
                dest: lid(0),
                element: yom_types::ArrayElement::Primitive(Primitive::Int),
                length: 3,
            })],
        ),
    );
    expect_invalid(&mismatched, "destination has type");
}

fn moved_read_view_module(
    field_ty: Type,
    holder_copyable: bool,
    extra_structs: Vec<MirStruct>,
    extra_enums: Vec<MirEnum>,
    action: impl FnOnce(usize) -> Vec<Instruction>,
    extra_functions: Vec<MirFunction>,
) -> MirModule {
    let mut instructions = vec![
        new_list(0),
        const_int(2, 0),
        const_int(3, 0),
        const_bool(4, false),
        iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Read),
        instruction(InstructionKind::FieldLoad {
            dest: lid(5),
            object: yom_mir::Operand::Local(lid(1)),
            struct_symbol: SymbolId::from_index(1),
            field_index: 0,
        }),
        instruction(InstructionKind::Move {
            dest: lid(6),
            source: lid(5),
        }),
    ];
    instructions.extend(action(6));
    let mut structs = vec![
        list_struct(0, Type::Struct(SymbolId::from_index(1))),
        single_field_holder(1, field_ty, holder_copyable),
    ];
    structs.extend(extra_structs);
    let main = function(
        vec![
            local(Type::Struct(SymbolId::from_index(0)), true),
            borrowed(Type::Struct(SymbolId::from_index(1)), false),
            local(Type::int(), true),
            local(Type::int(), true),
            local(Type::bool(), true),
            local(field_ty, true),
            local(field_ty, true),
        ],
        instructions,
    );
    let mut functions = vec![main];
    functions.extend(extra_functions);
    MirModule {
        enums: extra_enums,
        structs,
        functions,
        tests: Vec::new(),
    }
}

#[test]
fn read_view_move_laundering_is_rejected() {
    let inner_ty = Type::Struct(SymbolId::from_index(2));
    let inner = holder_struct(2);

    let direct_move = moved_read_view_module(
        inner_ty,
        true,
        vec![inner.clone()],
        Vec::new(),
        |_| Vec::new(),
        Vec::new(),
    );
    expect_invalid(
        &direct_move,
        "cannot move out of read-derived borrowed view",
    );

    let field_store = moved_read_view_module(
        inner_ty,
        true,
        vec![inner.clone()],
        Vec::new(),
        |alias| {
            vec![instruction(InstructionKind::FieldStore {
                object: lid(alias),
                struct_symbol: SymbolId::from_index(2),
                field_index: 0,
                value: yom_mir::Operand::Const(yom_types::ConstValue::Int(7)),
            })]
        },
        Vec::new(),
    );
    expect_invalid(&field_store, "read-only iteration view");

    let enum_ty = Type::Enum(SymbolId::from_index(3));
    let enum_store = moved_read_view_module(
        enum_ty,
        true,
        Vec::new(),
        vec![choice_enum(3)],
        |alias| {
            vec![instruction(InstructionKind::EnumFieldStore {
                object: lid(alias),
                enum_symbol: SymbolId::from_index(3),
                variant_index: 0,
                field_index: 0,
                value: yom_mir::Operand::Const(yom_types::ConstValue::Int(7)),
            })]
        },
        Vec::new(),
    );
    expect_invalid(&enum_store, "read-only iteration view");

    let array_ty = Type::Array {
        element: yom_types::ArrayElement::Primitive(Primitive::Int),
        length: 2,
    };
    let index_store = moved_read_view_module(
        array_ty,
        true,
        Vec::new(),
        Vec::new(),
        |alias| {
            vec![instruction(InstructionKind::IndexStore {
                object: lid(alias),
                index: yom_mir::Operand::Const(yom_types::ConstValue::Int(0)),
                length: 2,
                value: yom_mir::Operand::Const(yom_types::ConstValue::Int(1)),
            })]
        },
        Vec::new(),
    );
    expect_invalid(&index_store, "read-only iteration view");

    let helper = function_blocks(
        "bump",
        20,
        vec![lid(0)],
        vec![param(inner_ty, ParamMode::MutReceiver)],
        vec![block(Vec::new(), TerminatorKind::Return { value: None })],
        Type::void(),
    );
    let user_call = moved_read_view_module(
        inner_ty,
        true,
        vec![inner],
        Vec::new(),
        |alias| {
            vec![instruction(InstructionKind::Call {
                dest: None,
                target: CallTarget::Function(SymbolId::from_index(20)),
                args: vec![yom_mir::Operand::Local(lid(alias))],
            })]
        },
        vec![helper],
    );
    expect_invalid(&user_call, "read-only iteration view");

    let inner_list_symbol = 4;
    let inner_list_ty = Type::Struct(SymbolId::from_index(inner_list_symbol));
    let collection_call = moved_read_view_module(
        inner_list_ty,
        false,
        vec![list_struct(inner_list_symbol, Type::int())],
        Vec::new(),
        |alias| {
            vec![instruction(InstructionKind::Call {
                dest: None,
                target: CallTarget::Collection {
                    op: CollectionOp::Clear,
                    hash: None,
                    equals: None,
                    copy_a: true,
                    copy_b: false,
                },
                args: vec![yom_mir::Operand::Local(lid(alias))],
            })]
        },
        Vec::new(),
    );
    expect_invalid(&collection_call, "read-only iteration view");

    let buffer_ty = Type::primitive(Primitive::Buffer);
    let buffer_push = moved_read_view_module(
        buffer_ty,
        false,
        Vec::new(),
        Vec::new(),
        |alias| {
            vec![instruction(InstructionKind::Call {
                dest: None,
                target: CallTarget::BufferPush,
                args: vec![
                    yom_mir::Operand::Local(lid(alias)),
                    yom_mir::Operand::Const(yom_types::ConstValue::Uint(1)),
                ],
            })]
        },
        Vec::new(),
    );
    expect_invalid(&buffer_push, "read-only iteration view");

    // IndexLoad-derived view with forged non-borrowed metadata followed by
    // Move and mutation.
    let struct_array_ty = Type::Array {
        element: yom_types::ArrayElement::Struct(SymbolId::from_index(2)),
        length: 2,
    };
    let index_move = MirModule {
        enums: Vec::new(),
        structs: vec![list_struct(0, struct_array_ty), holder_struct(2)],
        functions: vec![function(
            vec![
                local(Type::Struct(SymbolId::from_index(0)), true),
                borrowed(struct_array_ty, false),
                local(Type::int(), true),
                local(Type::int(), true),
                local(Type::bool(), true),
                local(inner_ty, true),
                local(inner_ty, true),
            ],
            vec![
                new_list(0),
                const_int(2, 0),
                const_int(3, 0),
                const_bool(4, false),
                iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Read),
                instruction(InstructionKind::IndexLoad {
                    dest: lid(5),
                    object: yom_mir::Operand::Local(lid(1)),
                    index: yom_mir::Operand::Const(yom_types::ConstValue::Int(0)),
                    length: 2,
                }),
                instruction(InstructionKind::Move {
                    dest: lid(6),
                    source: lid(5),
                }),
                instruction(InstructionKind::FieldStore {
                    object: lid(6),
                    struct_symbol: SymbolId::from_index(2),
                    field_index: 0,
                    value: yom_mir::Operand::Const(yom_types::ConstValue::Int(7)),
                }),
            ],
        )],
        tests: Vec::new(),
    };
    expect_invalid(&index_move, "read-only iteration view");

    // Mut-derived FieldLoad + Move + mutation remains accepted.
    let mut_move = module(
        vec![
            list_struct(0, Type::Struct(SymbolId::from_index(1))),
            single_field_holder(1, inner_ty, true),
            holder_struct(2),
        ],
        function_blocks(
            "main",
            0,
            Vec::new(),
            vec![
                local(Type::Struct(SymbolId::from_index(0)), true),
                borrowed(Type::Struct(SymbolId::from_index(1)), true),
                local(Type::int(), true),
                local(Type::int(), true),
                local(Type::bool(), true),
                local(inner_ty, true),
                local(inner_ty, true),
            ],
            vec![
                block(
                    vec![
                        new_list(0),
                        const_int(2, 0),
                        const_int(3, 0),
                        const_bool(4, false),
                        iter_next(1, 0, 2, 3, 4, IterSourceKind::List, IterMode::Mut),
                    ],
                    TerminatorKind::Branch {
                        condition: yom_mir::Operand::Local(lid(4)),
                        then_block: yom_mir::BlockId::from_index(1),
                        else_block: yom_mir::BlockId::from_index(2),
                    },
                ),
                block(
                    vec![
                        instruction(InstructionKind::FieldLoad {
                            dest: lid(5),
                            object: yom_mir::Operand::Local(lid(1)),
                            struct_symbol: SymbolId::from_index(1),
                            field_index: 0,
                        }),
                        instruction(InstructionKind::Move {
                            dest: lid(6),
                            source: lid(5),
                        }),
                        instruction(InstructionKind::FieldStore {
                            object: lid(6),
                            struct_symbol: SymbolId::from_index(2),
                            field_index: 0,
                            value: yom_mir::Operand::Const(yom_types::ConstValue::Int(7)),
                        }),
                    ],
                    TerminatorKind::Return { value: None },
                ),
                block(Vec::new(), TerminatorKind::Return { value: None }),
            ],
            Type::void(),
        ),
    );
    verify_module(&mut_move).expect("Mut-derived FieldLoad + Move mutation verifies");
}

#[test]
fn lowered_conditional_and_match_returns_in_mut_loops_verify() {
    let conditional = concat!(
        "fn pick(mut xs: List[int]) -> int:\n",
        "    for mut x in xs:\n",
        "        if x < 0:\n",
        "            return -1\n",
        "        x = x + 10\n",
        "        return x\n",
        "    return 0\n",
        "fn main():\n",
        "    var xs: List[int] = List[int]()\n",
        "    xs.push(1)\n",
        "    print(pick(mut xs))\n",
    );
    verify_module(&lower_source(conditional))
        .expect("lowered conditional-return mut loop verifies");

    let matched = concat!(
        "fn pick_match(mut xs: List[int], choice: Option[int]) -> int:\n",
        "    for mut x in xs:\n",
        "        match choice:\n",
        "            case Option.Some(v):\n",
        "                x = x + v\n",
        "                return x\n",
        "            case Option.None:\n",
        "                x = x + 10\n",
        "                return x\n",
        "    return 0\n",
        "fn main():\n",
        "    var xs: List[int] = List[int]()\n",
        "    xs.push(1)\n",
        "    let choice: Option[int] = Option.Some(5)\n",
        "    print(pick_match(mut xs, choice))\n",
    );
    verify_module(&lower_source(matched)).expect("lowered match-arm mut loop verifies");
}

#[test]
fn lowered_unreachable_mut_loops_verify() {
    let source = concat!(
        "fn dead_after_return():\n",
        "    return\n",
        "    var xs: List[int] = List[int]()\n",
        "    for mut x in xs:\n",
        "        x += 1\n",
        "fn dead_after_break():\n",
        "    var xs: List[int] = List[int]()\n",
        "    xs.push(1)\n",
        "    for mut x in xs:\n",
        "        break\n",
        "        var ys: List[int] = List[int]()\n",
        "        for mut y in ys:\n",
        "            y += 2\n",
        "fn dead_after_continue():\n",
        "    var xs: List[int] = List[int]()\n",
        "    xs.push(1)\n",
        "    for mut x in xs:\n",
        "        continue\n",
        "        var ys: List[int] = List[int]()\n",
        "        for mut y in ys:\n",
        "            y += 3\n",
    );
    let module = lower_source(source);
    assert!(
        module
            .functions
            .iter()
            .flat_map(|function| function.blocks.iter())
            .flat_map(|block| block.instructions.iter())
            .any(|instruction| matches!(instruction.kind, InstructionKind::IterWriteBack { .. })),
        "dead loops should lower with writebacks"
    );
    verify_module(&module).expect("lowered unreachable mut loops verify");
}

#[test]
fn lowered_unreachable_enclosing_mut_loop_mutations_verify() {
    let source = concat!(
        "fn dead_after_break():\n",
        "    var xs: List[int] = List[int]()\n",
        "    for mut x in xs:\n",
        "        break\n",
        "        x += 1\n",
        "fn dead_after_continue():\n",
        "    var xs: List[int] = List[int]()\n",
        "    for mut x in xs:\n",
        "        continue\n",
        "        x += 2\n",
        "fn dead_after_return() -> int:\n",
        "    var xs: List[int] = List[int]()\n",
        "    for mut x in xs:\n",
        "        return 7\n",
        "        x += 3\n",
        "    return 0\n",
        "fn dead_after_if_exit(flag: bool):\n",
        "    var xs: List[int] = List[int]()\n",
        "    for mut x in xs:\n",
        "        if flag:\n",
        "            break\n",
        "        else:\n",
        "            break\n",
        "        x += 4\n",
        "fn dead_nested_bindings():\n",
        "    var xs: List[int] = List[int]()\n",
        "    var ys: List[int] = List[int]()\n",
        "    for mut x in xs:\n",
        "        for mut y in ys:\n",
        "            break\n",
        "            x += 1\n",
        "            y += 2\n",
    );
    let module = lower_source(source);
    let writebacks = module
        .functions
        .iter()
        .flat_map(|function| function.blocks.iter())
        .flat_map(|block| block.instructions.iter())
        .filter(|instruction| matches!(instruction.kind, InstructionKind::IterWriteBack { .. }))
        .count();
    assert_eq!(
        writebacks, 6,
        "all dead enclosing-binding updates lower writebacks"
    );
    verify_module(&module).expect("dead enclosing mut-loop mutations verify");
}

#[test]
fn unreachable_forged_iteration_writes_are_rejected() {
    let forged_writeback = module(
        vec![list_struct(0, Type::int())],
        function_blocks(
            "main",
            0,
            Vec::new(),
            vec![
                local(Type::Struct(SymbolId::from_index(0)), true),
                borrowed(Type::int(), true),
                local(Type::int(), true),
                local(Type::int(), true),
                local(Type::bool(), true),
            ],
            vec![
                block(Vec::new(), TerminatorKind::Return { value: None }),
                block(
                    vec![iter_write_back(1, 0, 3, IterSourceKind::List)],
                    TerminatorKind::Return { value: None },
                ),
            ],
            Type::void(),
        ),
    );
    expect_invalid(
        &forged_writeback,
        "does not match a `for mut` iteration binding",
    );

    let unreachable_post_exit_mutation = module(
        vec![list_struct(0, Type::int())],
        function_blocks(
            "main",
            0,
            Vec::new(),
            vec![
                local(Type::Struct(SymbolId::from_index(0)), true),
                borrowed(Type::int(), true),
                local(Type::int(), true),
                local(Type::int(), true),
                local(Type::bool(), true),
            ],
            vec![
                block(Vec::new(), TerminatorKind::Return { value: None }),
                block(
                    vec![iter_next(
                        1,
                        0,
                        2,
                        3,
                        4,
                        IterSourceKind::List,
                        IterMode::Mut,
                    )],
                    TerminatorKind::Branch {
                        condition: yom_mir::Operand::Local(lid(4)),
                        then_block: yom_mir::BlockId::from_index(2),
                        else_block: yom_mir::BlockId::from_index(4),
                    },
                ),
                block(
                    Vec::new(),
                    TerminatorKind::Goto {
                        target: yom_mir::BlockId::from_index(3),
                    },
                ),
                block(
                    Vec::new(),
                    TerminatorKind::Goto {
                        target: yom_mir::BlockId::from_index(1),
                    },
                ),
                block(
                    vec![const_int(1, 7)],
                    TerminatorKind::Return { value: None },
                ),
            ],
            Type::void(),
        ),
    );
    expect_invalid(
        &unreachable_post_exit_mutation,
        "mutated while its iteration is not active",
    );
}

#[test]
fn unreachable_cross_root_iteration_merges_are_checked() {
    let mut locals = list_iter_locals();
    locals[1] = borrowed(Type::int(), true);

    // One zero-predecessor unreachable root reaches the writeback through an
    // active body, while a second root reaches the same block without any
    // active iteration. The bypass path must clear active status.
    let cross_root_bypass = module(
        vec![list_struct(0, Type::int())],
        function_blocks(
            "main",
            0,
            Vec::new(),
            locals.clone(),
            vec![
                block(Vec::new(), TerminatorKind::Return { value: None }),
                block(
                    vec![iter_next(
                        1,
                        0,
                        2,
                        3,
                        4,
                        IterSourceKind::List,
                        IterMode::Mut,
                    )],
                    TerminatorKind::Branch {
                        condition: yom_mir::Operand::Local(lid(4)),
                        then_block: yom_mir::BlockId::from_index(3),
                        else_block: yom_mir::BlockId::from_index(5),
                    },
                ),
                block(
                    Vec::new(),
                    TerminatorKind::Goto {
                        target: yom_mir::BlockId::from_index(4),
                    },
                ),
                block(
                    Vec::new(),
                    TerminatorKind::Goto {
                        target: yom_mir::BlockId::from_index(4),
                    },
                ),
                block(
                    vec![
                        const_int(1, 7),
                        iter_write_back(1, 0, 3, IterSourceKind::List),
                    ],
                    TerminatorKind::Return { value: None },
                ),
                block(Vec::new(), TerminatorKind::Return { value: None }),
            ],
            Type::void(),
        ),
    );
    expect_invalid(
        &cross_root_bypass,
        "mutated while its iteration is not active",
    );

    // Both roots are active but for different bindings; the merge still has
    // no single binding active on every path.
    let mut mismatch_locals = locals.clone();
    mismatch_locals.push(borrowed(Type::int(), true));
    let mismatched_roots = module(
        vec![list_struct(0, Type::int())],
        function_blocks(
            "main",
            0,
            Vec::new(),
            mismatch_locals,
            vec![
                block(Vec::new(), TerminatorKind::Return { value: None }),
                block(
                    vec![iter_next(
                        1,
                        0,
                        2,
                        3,
                        4,
                        IterSourceKind::List,
                        IterMode::Mut,
                    )],
                    TerminatorKind::Branch {
                        condition: yom_mir::Operand::Local(lid(4)),
                        then_block: yom_mir::BlockId::from_index(3),
                        else_block: yom_mir::BlockId::from_index(4),
                    },
                ),
                block(
                    vec![iter_next(
                        5,
                        0,
                        2,
                        3,
                        4,
                        IterSourceKind::List,
                        IterMode::Mut,
                    )],
                    TerminatorKind::Branch {
                        condition: yom_mir::Operand::Local(lid(4)),
                        then_block: yom_mir::BlockId::from_index(3),
                        else_block: yom_mir::BlockId::from_index(4),
                    },
                ),
                block(
                    vec![
                        const_int(1, 7),
                        iter_write_back(1, 0, 3, IterSourceKind::List),
                    ],
                    TerminatorKind::Return { value: None },
                ),
                block(Vec::new(), TerminatorKind::Return { value: None }),
            ],
            Type::void(),
        ),
    );
    expect_invalid(
        &mismatched_roots,
        "mutated while its iteration is not active",
    );

    // Matching active metadata from every root keeps the shared body
    // legitimately active.
    let matching_roots = module(
        vec![list_struct(0, Type::int())],
        function_blocks(
            "main",
            0,
            Vec::new(),
            locals,
            vec![
                block(Vec::new(), TerminatorKind::Return { value: None }),
                block(
                    vec![iter_next(
                        1,
                        0,
                        2,
                        3,
                        4,
                        IterSourceKind::List,
                        IterMode::Mut,
                    )],
                    TerminatorKind::Branch {
                        condition: yom_mir::Operand::Local(lid(4)),
                        then_block: yom_mir::BlockId::from_index(3),
                        else_block: yom_mir::BlockId::from_index(4),
                    },
                ),
                block(
                    vec![iter_next(
                        1,
                        0,
                        2,
                        3,
                        4,
                        IterSourceKind::List,
                        IterMode::Mut,
                    )],
                    TerminatorKind::Branch {
                        condition: yom_mir::Operand::Local(lid(4)),
                        then_block: yom_mir::BlockId::from_index(3),
                        else_block: yom_mir::BlockId::from_index(4),
                    },
                ),
                block(
                    vec![
                        const_int(1, 7),
                        iter_write_back(1, 0, 3, IterSourceKind::List),
                    ],
                    TerminatorKind::Return { value: None },
                ),
                block(Vec::new(), TerminatorKind::Return { value: None }),
            ],
            Type::void(),
        ),
    );
    verify_module(&matching_roots).expect("matching active roots verify");

    // Lexical loop context cannot be forged on an unrelated/equal-span block.
    let mut forged_context = matching_roots;
    forged_context.functions[0].lexical_mut_loops = vec![BlockLexicalMutLoops {
        block: 1,
        bindings: vec![LexicalMutLoopBinding {
            binding: lid(1),
            root: lid(0),
            slot: lid(3),
            source: IterSourceKind::List,
        }],
    }];
    expect_invalid(&forged_context, "outside its enclosing loop span");
}
