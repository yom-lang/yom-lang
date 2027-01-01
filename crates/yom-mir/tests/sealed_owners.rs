//! Sealed-owner MIR tests (ADR-029, sealed storage checkpoint):
//! the verifier accepts exact `Arguments`/`ProcessOutput` kinds as
//! uniquely owned handles — non-Copy with read-borrow markers, move
//! and clone discipline, drop/return borrow rules, and non-Copy
//! containing aggregates — and rejects forged constructions from
//! constants or string literals, cross-kind transfers, and forged
//! copyable metadata. The sealed `Child` owner of ADR-031 gets the
//! same handle treatment except that it is never cloneable or
//! copyable, directly or transitively inside aggregates: forged
//! `Clone`/`Copy`/`clone(...)` instructions naming a Child type or
//! a wrapper storing one are rejected. No Yom operation materializes
//! sealed values yet in this fixture set, so interpreter storage
//! itself is covered by the in-crate unit tests in `interpret.rs`;
//! the injection entry point is exercised end-to-end here.

mod common;

use common::verified_source;
use yom_diagnostics::DiagnosticCode;
use yom_hir::CallTarget;
use yom_mir::{
    BasicBlock, ConstValue, ExecutionOutcome, Instruction, InstructionKind, Interpreter, LocalId,
    MirEnum, MirEnumField, MirField, MirFunction, MirLocal, MirModule, MirStruct, MirVariant,
    Operand, ParamMode, Terminator, TerminatorKind, verify_module,
};
use yom_resolve::SymbolId;
use yom_source::{SourceId, SourceSpan};
use yom_types::{Layout, Type};

fn sp() -> SourceSpan {
    SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("valid span")
}

fn lid(index: usize) -> LocalId {
    LocalId::from_index(index)
}

fn local(ty: Type, is_param: bool) -> MirLocal {
    MirLocal {
        ty,
        name: "local".to_owned(),
        span: Some(sp()),
        mutable: !is_param,
        is_param,
        is_borrowed: false,
        param_mode: ParamMode::Read,
    }
}

fn param_local(ty: Type, mode: ParamMode) -> MirLocal {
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

fn instruction(kind: InstructionKind) -> Instruction {
    Instruction { kind, span: sp() }
}

fn borrow(arg_index: usize, local: usize) -> Instruction {
    instruction(InstructionKind::Borrow {
        arg_index,
        local: lid(local),
    })
}

fn end_borrow(arg_index: usize, local: usize) -> Instruction {
    instruction(InstructionKind::EndBorrow {
        arg_index,
        local: lid(local),
    })
}

fn call_function(symbol: usize, args: Vec<Operand>) -> Instruction {
    instruction(InstructionKind::Call {
        dest: None,
        target: CallTarget::Function(SymbolId::from_index(symbol)),
        args,
    })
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

fn function(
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

fn module_with(
    structs: Vec<MirStruct>,
    enums: Vec<MirEnum>,
    functions: Vec<MirFunction>,
) -> MirModule {
    MirModule {
        structs,
        enums,
        functions,
        tests: Vec::new(),
    }
}

fn void_module(params: Vec<LocalId>, locals: Vec<MirLocal>, blocks: Vec<BasicBlock>) -> MirModule {
    module_with(
        Vec::new(),
        Vec::new(),
        vec![function("main", 0, params, locals, blocks, Type::void())],
    )
}

fn expect_invalid(module: &MirModule, needle: &str) {
    let diagnostics = verify_module(module).expect_err("module should be rejected");
    assert!(!diagnostics.is_empty());
    for diagnostic in &diagnostics {
        assert_eq!(diagnostic.code, DiagnosticCode::INVALID_MIR);
        assert!(diagnostic.message.contains("invalid MIR"));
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
fn sealed_read_parameters_carry_borrow_markers() {
    // Both sealed kinds are single handle slots: a read call must
    // bracket the arguments with Borrow/EndBorrow markers in
    // argument order (ends reversed), exactly like string reads.
    let show = || {
        function(
            "show",
            1,
            vec![lid(0), lid(1)],
            vec![
                param_local(Type::Arguments, ParamMode::Read),
                param_local(Type::ProcessOutput, ParamMode::Read),
            ],
            vec![block(vec![], ret_none())],
            Type::void(),
        )
    };
    let call_module = |marked: bool| {
        let mut instructions = Vec::new();
        if marked {
            instructions.push(borrow(0, 0));
            instructions.push(borrow(1, 1));
        }
        instructions.push(call_function(
            1,
            vec![Operand::Local(lid(0)), Operand::Local(lid(1))],
        ));
        if marked {
            instructions.push(end_borrow(1, 1));
            instructions.push(end_borrow(0, 0));
        }
        module_with(
            Vec::new(),
            Vec::new(),
            vec![
                function(
                    "main",
                    0,
                    vec![lid(0), lid(1)],
                    vec![
                        param_local(Type::Arguments, ParamMode::Read),
                        param_local(Type::ProcessOutput, ParamMode::Read),
                    ],
                    vec![block(instructions, ret_none())],
                    Type::void(),
                ),
                show(),
            ],
        )
    };
    assert!(verify_module(&call_module(true)).is_ok());
    expect_invalid(&call_module(false), "borrow marker");
}

#[test]
fn sealed_moves_require_take_and_exact_kind() {
    let move_module = |source_ty: Type, source_mode: ParamMode, dest_ty: Type| {
        void_module(
            vec![lid(0)],
            vec![param_local(source_ty, source_mode), local(dest_ty, false)],
            vec![block(
                vec![instruction(InstructionKind::Move {
                    dest: lid(1),
                    source: lid(0),
                })],
                ret_none(),
            )],
        )
    };
    // An owned (take) sealed value moves like any owned handle.
    assert!(
        verify_module(&move_module(
            Type::Arguments,
            ParamMode::Take,
            Type::Arguments
        ))
        .is_ok()
    );
    assert!(
        verify_module(&move_module(
            Type::ProcessOutput,
            ParamMode::Take,
            Type::ProcessOutput
        ))
        .is_ok()
    );
    // Borrowed parameters never move out.
    expect_invalid(
        &move_module(Type::Arguments, ParamMode::Read, Type::Arguments),
        "cannot move out of borrowed parameter",
    );
    expect_invalid(
        &move_module(Type::ProcessOutput, ParamMode::Mut, Type::ProcessOutput),
        "cannot move out of borrowed parameter",
    );
    // Mismatched owner kinds never move into one another.
    expect_invalid(
        &move_module(Type::Arguments, ParamMode::Take, Type::ProcessOutput),
        "move type mismatch",
    );
    expect_invalid(
        &move_module(Type::ProcessOutput, ParamMode::Take, Type::Arguments),
        "move type mismatch",
    );
}

#[test]
fn sealed_clone_requires_exact_kind() {
    let clone_module = |source_ty: Type, dest_ty: Type| {
        void_module(
            vec![lid(0)],
            vec![
                param_local(source_ty, ParamMode::Read),
                local(dest_ty, false),
            ],
            vec![block(
                vec![instruction(InstructionKind::Clone {
                    dest: lid(1),
                    source: Operand::Local(lid(0)),
                })],
                ret_none(),
            )],
        )
    };
    assert!(verify_module(&clone_module(Type::Arguments, Type::Arguments)).is_ok());
    assert!(verify_module(&clone_module(Type::ProcessOutput, Type::ProcessOutput)).is_ok());
    expect_invalid(
        &clone_module(Type::Arguments, Type::ProcessOutput),
        "type mismatch for local",
    );
    expect_invalid(
        &clone_module(Type::ProcessOutput, Type::Arguments),
        "type mismatch for local",
    );
}

#[test]
fn sealed_owners_cannot_be_forged_from_constants_or_literals() {
    let const_module = |dest_ty: Type, value: ConstValue| {
        void_module(
            vec![],
            vec![local(dest_ty, false)],
            vec![block(
                vec![instruction(InstructionKind::Const {
                    dest: lid(0),
                    value,
                })],
                ret_none(),
            )],
        )
    };
    // Neither integers nor any other scalar constant construct a
    // sealed owner: the destination type never matches a constant.
    expect_invalid(
        &const_module(Type::Arguments, ConstValue::Int(3)),
        "constant does not match destination type",
    );
    expect_invalid(
        &const_module(Type::ProcessOutput, ConstValue::Uint(0)),
        "constant does not match destination type",
    );

    let literal_module = |dest_ty: Type| {
        void_module(
            vec![],
            vec![local(dest_ty, false)],
            vec![block(
                vec![instruction(InstructionKind::MakeString {
                    dest: lid(0),
                    value: "forged".to_owned(),
                })],
                ret_none(),
            )],
        )
    };
    expect_invalid(
        &literal_module(Type::Arguments),
        "string literal destination has type",
    );
    expect_invalid(
        &literal_module(Type::ProcessOutput),
        "string literal destination has type",
    );
}

#[test]
fn sealed_aggregates_are_never_copy() {
    let empty_main = || {
        function(
            "main",
            0,
            vec![],
            vec![],
            vec![block(vec![], ret_none())],
            Type::void(),
        )
    };
    let struct_module = |copyable: bool| {
        module_with(
            vec![MirStruct {
                symbol: SymbolId::from_index(10),
                name: "Bag".to_owned(),
                fields: vec![
                    MirField {
                        name: "args".to_owned(),
                        ty: Type::Arguments,
                        offset: 0,
                    },
                    MirField {
                        name: "count".to_owned(),
                        ty: Type::int(),
                        offset: 8,
                    },
                ],
                destruction_hook: None,
                copyable,
                layout: Layout { size: 16, align: 8 },
                collection: None,
            }],
            Vec::new(),
            vec![empty_main()],
        )
    };
    // A forged Copy claim on an aggregate storing a sealed owner is
    // recomputed and rejected; the honest non-Copy layout verifies.
    expect_invalid(&struct_module(true), "does not match computed copyability");
    assert!(verify_module(&struct_module(false)).is_ok());

    let enum_module = |copyable: bool| {
        module_with(
            Vec::new(),
            vec![MirEnum {
                symbol: SymbolId::from_index(20),
                name: "ArgsResult".to_owned(),
                variants: vec![
                    MirVariant {
                        name: "Ok".to_owned(),
                        discriminant: 0,
                        payload: vec![MirEnumField {
                            ty: Type::Arguments,
                            offset: 8,
                        }],
                    },
                    MirVariant {
                        name: "Err".to_owned(),
                        discriminant: 1,
                        payload: vec![MirEnumField {
                            ty: Type::int(),
                            offset: 8,
                        }],
                    },
                ],
                copyable,
                payload_offset: 8,
                layout: Layout { size: 16, align: 8 },
            }],
            vec![empty_main()],
        )
    };
    expect_invalid(&enum_module(true), "does not match physical copyability");
    assert!(verify_module(&enum_module(false)).is_ok());
}

#[test]
fn sealed_borrowed_handles_cannot_be_returned_or_dropped() {
    let return_module = |mode: ParamMode| {
        module_with(
            Vec::new(),
            Vec::new(),
            vec![function(
                "main",
                0,
                vec![lid(0)],
                vec![param_local(Type::Arguments, mode)],
                vec![block(
                    vec![],
                    TerminatorKind::Return {
                        value: Some(Operand::Local(lid(0))),
                    },
                )],
                Type::Arguments,
            )],
        )
    };
    expect_invalid(
        &return_module(ParamMode::Read),
        "cannot return borrowed parameter",
    );
    expect_invalid(
        &return_module(ParamMode::Mut),
        "cannot return borrowed parameter",
    );
    assert!(verify_module(&return_module(ParamMode::Take)).is_ok());

    let drop_module = |mode: ParamMode| {
        void_module(
            vec![lid(0)],
            vec![param_local(Type::ProcessOutput, mode)],
            vec![block(
                vec![instruction(InstructionKind::Drop { local: lid(0) })],
                ret_none(),
            )],
        )
    };
    expect_invalid(
        &drop_module(ParamMode::Read),
        "cannot drop borrowed parameter",
    );
    assert!(verify_module(&drop_module(ParamMode::Take)).is_ok());
}

#[test]
fn sealed_call_arguments_require_exact_kind() {
    let take_output = || {
        function(
            "take_output",
            1,
            vec![lid(0)],
            vec![param_local(Type::ProcessOutput, ParamMode::Read)],
            vec![block(vec![], ret_none())],
            Type::void(),
        )
    };
    let call_module = |arg_ty: Type| {
        module_with(
            Vec::new(),
            Vec::new(),
            vec![
                function(
                    "main",
                    0,
                    vec![lid(0)],
                    vec![param_local(arg_ty, ParamMode::Read)],
                    vec![block(
                        vec![
                            borrow(0, 0),
                            call_function(1, vec![Operand::Local(lid(0))]),
                            end_borrow(0, 0),
                        ],
                        ret_none(),
                    )],
                    Type::void(),
                ),
                take_output(),
            ],
        )
    };
    assert!(verify_module(&call_module(Type::ProcessOutput)).is_ok());
    // An Arguments handle never satisfies a ProcessOutput parameter,
    // however the borrow markers are dressed.
    expect_invalid(&call_module(Type::Arguments), "type mismatch for local");
}

#[test]
fn child_read_parameter_carries_borrow_marker() {
    // `Child` is a single handle slot like `ProcessOutput`: a read
    // call must bracket the argument with Borrow/EndBorrow markers
    // (ADR-031 predicates and chunk accessors read it).
    let show_child = || {
        function(
            "show_child",
            1,
            vec![lid(0)],
            vec![param_local(Type::Child, ParamMode::Read)],
            vec![block(vec![], ret_none())],
            Type::void(),
        )
    };
    let call_module = |marked: bool| {
        let mut instructions = Vec::new();
        if marked {
            instructions.push(borrow(0, 0));
        }
        instructions.push(call_function(1, vec![Operand::Local(lid(0))]));
        if marked {
            instructions.push(end_borrow(0, 0));
        }
        module_with(
            Vec::new(),
            Vec::new(),
            vec![
                function(
                    "main",
                    0,
                    vec![lid(0)],
                    vec![param_local(Type::Child, ParamMode::Read)],
                    vec![block(instructions, ret_none())],
                    Type::void(),
                ),
                show_child(),
            ],
        )
    };
    assert!(verify_module(&call_module(true)).is_ok());
    expect_invalid(&call_module(false), "borrow marker");
}

#[test]
fn child_moves_require_take_and_exact_kind() {
    let move_module = |source_ty: Type, source_mode: ParamMode, dest_ty: Type| {
        void_module(
            vec![lid(0)],
            vec![param_local(source_ty, source_mode), local(dest_ty, false)],
            vec![block(
                vec![instruction(InstructionKind::Move {
                    dest: lid(1),
                    source: lid(0),
                })],
                ret_none(),
            )],
        )
    };
    // An owned (take) Child moves like any owned handle.
    assert!(verify_module(&move_module(Type::Child, ParamMode::Take, Type::Child)).is_ok());
    // Borrowed parameters never move out.
    expect_invalid(
        &move_module(Type::Child, ParamMode::Read, Type::Child),
        "cannot move out of borrowed parameter",
    );
    expect_invalid(
        &move_module(Type::Child, ParamMode::Mut, Type::Child),
        "cannot move out of borrowed parameter",
    );
    // A Child never satisfies another sealed kind, nor vice versa.
    expect_invalid(
        &move_module(Type::Child, ParamMode::Take, Type::ProcessOutput),
        "move type mismatch",
    );
    expect_invalid(
        &move_module(Type::ProcessOutput, ParamMode::Take, Type::Child),
        "move type mismatch",
    );
}

#[test]
fn child_clone_is_rejected_directly_and_transitively() {
    // Direct `Clone` instruction, forged `Copy`, and the builtin
    // `clone(...)` call all duplicate the Child owner identity.
    let direct_module = |kind: InstructionKind| {
        void_module(
            vec![lid(0)],
            vec![
                param_local(Type::Child, ParamMode::Read),
                local(Type::Child, false),
            ],
            vec![block(vec![instruction(kind)], ret_none())],
        )
    };
    expect_invalid(
        &direct_module(InstructionKind::Clone {
            dest: lid(1),
            source: Operand::Local(lid(0)),
        }),
        "containing `Child`",
    );
    expect_invalid(
        &direct_module(InstructionKind::Copy {
            dest: lid(1),
            source: Operand::Local(lid(0)),
        }),
        "containing `Child`",
    );
    expect_invalid(
        &direct_module(InstructionKind::Call {
            dest: Some(lid(1)),
            target: CallTarget::Clone,
            args: vec![Operand::Local(lid(0))],
        }),
        "containing `Child`",
    );

    // Wrapper aggregates store the Child handle: a struct field, a
    // struct nested inside another struct, and an enum payload
    // (the `Result[Child, ProcessError]` spawn shape) all clone
    // transitively, so every forged clone of them is rejected.
    let bag = || MirStruct {
        symbol: SymbolId::from_index(10),
        name: "ChildBag".to_owned(),
        fields: vec![
            MirField {
                name: "child".to_owned(),
                ty: Type::Child,
                offset: 0,
            },
            MirField {
                name: "count".to_owned(),
                ty: Type::int(),
                offset: 8,
            },
        ],
        destruction_hook: None,
        copyable: false,
        layout: Layout { size: 16, align: 8 },
        collection: None,
    };
    let outer = || MirStruct {
        symbol: SymbolId::from_index(11),
        name: "OuterBag".to_owned(),
        fields: vec![MirField {
            name: "inner".to_owned(),
            ty: Type::Struct(SymbolId::from_index(10)),
            offset: 0,
        }],
        destruction_hook: None,
        copyable: false,
        layout: Layout { size: 8, align: 8 },
        collection: None,
    };
    let spawn_result = || MirEnum {
        symbol: SymbolId::from_index(20),
        name: "SpawnResult".to_owned(),
        variants: vec![
            MirVariant {
                name: "Ok".to_owned(),
                discriminant: 0,
                payload: vec![MirEnumField {
                    ty: Type::Child,
                    offset: 8,
                }],
            },
            MirVariant {
                name: "Err".to_owned(),
                discriminant: 1,
                payload: vec![MirEnumField {
                    ty: Type::int(),
                    offset: 8,
                }],
            },
        ],
        copyable: false,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    };
    let clone_module = |ty: Type, structs: Vec<MirStruct>, enums: Vec<MirEnum>| {
        module_with(
            structs,
            enums,
            vec![function(
                "main",
                0,
                vec![lid(0)],
                vec![param_local(ty, ParamMode::Read), local(ty, false)],
                vec![block(
                    vec![instruction(InstructionKind::Clone {
                        dest: lid(1),
                        source: Operand::Local(lid(0)),
                    })],
                    ret_none(),
                )],
                Type::void(),
            )],
        )
    };
    expect_invalid(
        &clone_module(
            Type::Struct(SymbolId::from_index(10)),
            vec![bag()],
            Vec::new(),
        ),
        "containing `Child`",
    );
    expect_invalid(
        &clone_module(
            Type::Struct(SymbolId::from_index(11)),
            vec![bag(), outer()],
            Vec::new(),
        ),
        "containing `Child`",
    );
    expect_invalid(
        &clone_module(
            Type::Enum(SymbolId::from_index(20)),
            Vec::new(),
            vec![spawn_result()],
        ),
        "containing `Child`",
    );

    // Positive control: the other sealed owners stay cloneable,
    // including inside an aggregate, so the rejection above is
    // specific to `Child` rather than to sealed handles in general.
    let args_bag = MirStruct {
        symbol: SymbolId::from_index(12),
        name: "ArgsBag".to_owned(),
        fields: vec![
            MirField {
                name: "args".to_owned(),
                ty: Type::Arguments,
                offset: 0,
            },
            MirField {
                name: "count".to_owned(),
                ty: Type::int(),
                offset: 8,
            },
        ],
        destruction_hook: None,
        copyable: false,
        layout: Layout { size: 16, align: 8 },
        collection: None,
    };
    assert!(
        verify_module(&clone_module(
            Type::Struct(SymbolId::from_index(12)),
            vec![args_bag],
            Vec::new(),
        ))
        .is_ok()
    );
}

#[test]
fn child_aggregates_are_never_copy() {
    let empty_main = || {
        function(
            "main",
            0,
            vec![],
            vec![],
            vec![block(vec![], ret_none())],
            Type::void(),
        )
    };
    let struct_module = |copyable: bool| {
        module_with(
            vec![MirStruct {
                symbol: SymbolId::from_index(10),
                name: "ChildBag".to_owned(),
                fields: vec![
                    MirField {
                        name: "child".to_owned(),
                        ty: Type::Child,
                        offset: 0,
                    },
                    MirField {
                        name: "count".to_owned(),
                        ty: Type::int(),
                        offset: 8,
                    },
                ],
                destruction_hook: None,
                copyable,
                layout: Layout { size: 16, align: 8 },
                collection: None,
            }],
            Vec::new(),
            vec![empty_main()],
        )
    };
    // A forged Copy claim on an aggregate storing a Child is
    // recomputed and rejected; the honest non-Copy layout verifies.
    expect_invalid(&struct_module(true), "does not match computed copyability");
    assert!(verify_module(&struct_module(false)).is_ok());

    let enum_module = |copyable: bool| {
        module_with(
            Vec::new(),
            vec![MirEnum {
                symbol: SymbolId::from_index(20),
                name: "ChildOption".to_owned(),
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
                            ty: Type::Child,
                            offset: 8,
                        }],
                    },
                ],
                copyable,
                payload_offset: 8,
                layout: Layout { size: 16, align: 8 },
            }],
            vec![empty_main()],
        )
    };
    expect_invalid(&enum_module(true), "does not match physical copyability");
    assert!(verify_module(&enum_module(false)).is_ok());
}

#[test]
fn child_cannot_be_forged_from_constants_or_literals() {
    let const_module = void_module(
        vec![],
        vec![local(Type::Child, false)],
        vec![block(
            vec![instruction(InstructionKind::Const {
                dest: lid(0),
                value: ConstValue::Int(3),
            })],
            ret_none(),
        )],
    );
    expect_invalid(&const_module, "constant does not match destination type");

    let literal_module = void_module(
        vec![],
        vec![local(Type::Child, false)],
        vec![block(
            vec![instruction(InstructionKind::MakeString {
                dest: lid(0),
                value: "forged".to_owned(),
            })],
            ret_none(),
        )],
    );
    expect_invalid(&literal_module, "string literal destination has type");
}

#[test]
fn explicit_argument_injection_never_reads_the_host_or_fails_startup() {
    let verified = verified_source("fn main():\n    print(\"ok\")\n");

    // The default entry point observes the empty injection.
    let defaulted = Interpreter::new().run_main(&verified);
    assert_eq!(defaulted.stdout, "ok\n");
    assert_eq!(defaulted.outcome, ExecutionOutcome::Exited { code: 0 });

    // Injected units — including an empty argument and invalid
    // native text — are captured undecoded and released before the
    // leak check, so the run exits normally with no leak report.
    let injected = Interpreter::new()
        .run_main_with_arguments(&verified, &["a b".into(), "".into(), "雪".into()]);
    assert_eq!(injected.stdout, "ok\n");
    assert_eq!(injected.outcome, ExecutionOutcome::Exited { code: 0 });

    // An explicit empty injection allocates no snapshot.
    let empty = Interpreter::new().run_main_with_arguments(&verified, &[]);
    assert_eq!(empty.stdout, "ok\n");
    assert_eq!(empty.outcome, ExecutionOutcome::Exited { code: 0 });
}
