//! Malformed-MIR verification tests for Stage 6 iteration instructions and
//! scoped loop-borrow metadata (ADR-041).

mod common;

use common::lower_source;
use yom_diagnostics::DiagnosticCode;
use yom_hir::CallTarget;
use yom_mir::{
    BasicBlock, Instruction, InstructionKind, IterMode, IterSourceKind, LocalId, MirFunction,
    MirLocal, MirModule, MirStruct, ParamMode, Terminator, TerminatorKind, verify_module,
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
    let module = lower_source(concat!(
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
    let verified = verify_module(&module).expect("valid lowered iteration verifies");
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
    let mut instructions = list_iter_setup(IterSourceKind::List, IterMode::Mut);
    instructions.push(const_int(1, 7));
    instructions.push(iter_write_back(1, 0, 3, IterSourceKind::List));
    let mut mut_locals = list_iter_locals();
    mut_locals[1] = borrowed(Type::int(), true);
    let mut_module = module(
        vec![list_struct(0, Type::int())],
        function(mut_locals, instructions),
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
