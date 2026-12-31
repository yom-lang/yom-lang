//! P3.11 MIR verifier/interpreter tests for resources (ADR-021):
//! verified hook identity in both directions, computed copyability
//! (never trusting stored bits), nested-storage rejection, borrowed
//! drops, direct hook calls, and the straight-line construction rule
//! (contiguous stores after deferred allocation, in every block
//! including unreachable ones). Malformed MIR is `E9000` and is never
//! executed; the valid controls verify and run in the interpreter.

mod common;

use common::lower_source;
use yom_diagnostics::DiagnosticCode;
use yom_mir::{
    BasicBlock, BlockId, CallTarget, ConstValue, ExecutionOutcome, Instruction, InstructionKind,
    Interpreter, LocalId, MirEnum, MirEnumField, MirField, MirFunction, MirLocal, MirModule,
    MirStruct, MirTest, MirVariant, Operand, ParamMode, Terminator, TerminatorKind, verify_module,
};
use yom_resolve::SymbolId;
use yom_source::{SourceId, SourceSpan};
use yom_types::{ArrayElement, Layout, Primitive, Type};

const TICKET_SYM: usize = 10;
const HOOK_SYM: usize = 11;
const MAIN_SYM: usize = 12;
const OTHER_SYM: usize = 13;

fn sp() -> SourceSpan {
    SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("span")
}

fn sym(index: usize) -> SymbolId {
    SymbolId::from_index(index)
}

fn ticket_ty() -> Type {
    Type::Struct(sym(TICKET_SYM))
}

fn int_ty() -> Type {
    Type::primitive(Primitive::Int)
}

fn local(
    ty: Type,
    name: &str,
    mutable: bool,
    is_param: bool,
    is_borrowed: bool,
    param_mode: ParamMode,
) -> MirLocal {
    MirLocal {
        ty,
        name: name.to_owned(),
        span: Some(sp()),
        mutable,
        is_param,
        is_borrowed,
        param_mode,
    }
}

fn plain(ty: Type, name: &str) -> MirLocal {
    local(ty, name, false, false, false, ParamMode::Read)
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

fn ticket_struct(hook: Option<SymbolId>, copyable: bool) -> MirStruct {
    MirStruct {
        symbol: sym(TICKET_SYM),
        name: "Ticket".to_owned(),
        fields: vec![MirField {
            name: "id".to_owned(),
            ty: int_ty(),
            offset: 0,
        }],
        destruction_hook: hook,
        copyable,
        layout: Layout { size: 8, align: 8 },
        collection: None,
    }
}

fn hook_function() -> MirFunction {
    MirFunction {
        symbol: Some(sym(HOOK_SYM)),
        name: "Ticket.close".to_owned(),
        params: vec![LocalId::from_index(0)],
        locals: vec![local(
            ticket_ty(),
            "self",
            true,
            true,
            false,
            ParamMode::MutReceiver,
        )],
        blocks: vec![block(Vec::new(), ret_none())],
        return_type: Type::void(),
        span: sp(),
        destruction_hook_for: Some(sym(TICKET_SYM)),
        lexical_mut_loops: Vec::new(),
    }
}

fn main_function(locals: Vec<MirLocal>, blocks: Vec<BasicBlock>) -> MirFunction {
    MirFunction {
        symbol: Some(sym(MAIN_SYM)),
        name: "main".to_owned(),
        params: Vec::new(),
        locals,
        blocks,
        return_type: Type::void(),
        span: sp(),
        destruction_hook_for: None,
        lexical_mut_loops: Vec::new(),
    }
}

/// A minimal valid resource module: `main` constructs a Ticket with a
/// snapshotted constant field and drops it (the empty hook runs).
fn base_module() -> MirModule {
    let main = main_function(
        vec![plain(ticket_ty(), "t"), plain(int_ty(), "v")],
        vec![block(
            vec![
                instr(InstructionKind::Const {
                    dest: LocalId::from_index(1),
                    value: ConstValue::Int(7),
                }),
                instr(InstructionKind::StructAlloc {
                    dest: LocalId::from_index(0),
                    struct_symbol: sym(TICKET_SYM),
                }),
                instr(InstructionKind::FieldStore {
                    object: LocalId::from_index(0),
                    struct_symbol: sym(TICKET_SYM),
                    field_index: 0,
                    value: Operand::Local(LocalId::from_index(1)),
                }),
                instr(InstructionKind::Drop {
                    local: LocalId::from_index(0),
                }),
            ],
            ret_none(),
        )],
    );
    MirModule {
        structs: vec![ticket_struct(Some(sym(HOOK_SYM)), false)],
        enums: Vec::new(),
        functions: vec![hook_function(), main],
        tests: Vec::new(),
    }
}

fn expect_invalid(module: &MirModule, needle: &str) {
    let diagnostics = verify_module(module).expect_err("module should be rejected");
    assert!(diagnostics.iter().all(|diagnostic| {
        diagnostic.code == DiagnosticCode::INVALID_MIR && diagnostic.message.contains("invalid MIR")
    }));
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains(needle)),
        "expected diagnostic containing {needle:?}, got {:?}",
        diagnostics
            .iter()
            .map(|diagnostic| diagnostic.message.as_str())
            .collect::<Vec<_>>()
    );
}

fn expect_valid(module: &MirModule) {
    verify_module(module).unwrap_or_else(|errors| panic!("module must verify: {errors:?}"));
}

#[test]
fn valid_base_verifies_and_interpreter_runs_the_hook() {
    expect_valid(&base_module());

    // Hook body: print self.id, so the drop order is observable.
    let mut module = base_module();
    let hook = &mut module.functions[0];
    hook.locals.push(plain(int_ty(), "tmp"));
    hook.blocks = vec![block(
        vec![
            instr(InstructionKind::FieldLoad {
                dest: LocalId::from_index(1),
                object: Operand::Local(LocalId::from_index(0)),
                struct_symbol: sym(TICKET_SYM),
                field_index: 0,
            }),
            instr(InstructionKind::Call {
                dest: None,
                target: CallTarget::Print,
                args: vec![Operand::Local(LocalId::from_index(1))],
            }),
        ],
        ret_none(),
    )];
    let verified = verify_module(&module).expect("hooked module verifies");
    let result = Interpreter::new().run_main(&verified);
    assert_eq!(result.stdout, "7\n");
    assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
}

#[test]
fn zero_field_resource_verifies_and_runs() {
    let empty_ty = Type::Struct(sym(TICKET_SYM));
    let structure = MirStruct {
        symbol: sym(TICKET_SYM),
        name: "Empty".to_owned(),
        fields: Vec::new(),
        destruction_hook: Some(sym(HOOK_SYM)),
        copyable: false,
        layout: Layout { size: 0, align: 1 },
        collection: None,
    };
    let hook = MirFunction {
        symbol: Some(sym(HOOK_SYM)),
        name: "Empty.close".to_owned(),
        params: vec![LocalId::from_index(0)],
        locals: vec![
            local(empty_ty, "self", true, true, false, ParamMode::MutReceiver),
            plain(Type::primitive(Primitive::String), "s"),
        ],
        blocks: vec![block(
            vec![
                instr(InstructionKind::MakeString {
                    dest: LocalId::from_index(1),
                    value: "closed".to_owned(),
                }),
                instr(InstructionKind::Call {
                    dest: None,
                    target: CallTarget::Print,
                    args: vec![Operand::Local(LocalId::from_index(1))],
                }),
                instr(InstructionKind::Drop {
                    local: LocalId::from_index(1),
                }),
            ],
            ret_none(),
        )],
        return_type: Type::void(),
        span: sp(),
        destruction_hook_for: Some(sym(TICKET_SYM)),
        lexical_mut_loops: Vec::new(),
    };
    let main = main_function(
        vec![plain(empty_ty, "e")],
        vec![block(
            vec![
                instr(InstructionKind::StructAlloc {
                    dest: LocalId::from_index(0),
                    struct_symbol: sym(TICKET_SYM),
                }),
                instr(InstructionKind::Drop {
                    local: LocalId::from_index(0),
                }),
            ],
            ret_none(),
        )],
    );
    let module = MirModule {
        structs: vec![structure],
        enums: Vec::new(),
        functions: vec![hook, main],
        tests: Vec::new(),
    };
    let verified = verify_module(&module).expect("zero-field module verifies");
    let result = Interpreter::new().run_main(&verified);
    assert_eq!(result.stdout, "closed\n");
    assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
}

#[test]
fn forged_copyable_bit_is_rejected() {
    let mut module = base_module();
    module.structs[0].copyable = true;
    expect_invalid(&module, "copyable");

    // A lowered resource also carries computed copyability false even
    // when its stored bit is forged after lowering.
    let mut lowered = lower_source(concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "fn main():\n",
        "    let t = Ticket { id: 1 }\n",
    ));
    expect_valid(&lowered);
    for structure in &mut lowered.structs {
        if structure.destruction_hook.is_some() {
            structure.copyable = true;
        }
    }
    expect_invalid(&lowered, "copyable");
}

#[test]
fn hook_correspondence_is_verified_in_both_directions() {
    // Absent hook symbol.
    let mut module = base_module();
    module.structs[0].destruction_hook = Some(sym(999));
    expect_invalid(&module, "no function carries it");

    // Same-signature substitution: an ordinary helper with the hook's
    // exact shape is not a hook unless both sides name each other.
    let mut module = base_module();
    let mut helper = hook_function();
    helper.symbol = Some(sym(OTHER_SYM));
    helper.name = "Ticket.helper".to_owned();
    helper.destruction_hook_for = None;
    module.functions.push(helper);
    module.structs[0].destruction_hook = Some(sym(OTHER_SYM));
    expect_invalid(&module, "does not claim it");

    // The hook function claims an owner that does not name it.
    let mut module = base_module();
    module.structs[0].destruction_hook = None;
    module.structs[0].copyable = true;
    expect_invalid(&module, "does not name it");
}

#[test]
fn substituted_hook_identity_is_rejected_before_execution() {
    // P3.15: hook identity is by symbol, never by the `close`
    // spelling. Verification fails, so no `VerifiedMir` token exists
    // and the interpreter can never run the substituted module.
    //
    // One-sided substitution: the struct names the original hook,
    // but a same-signature helper claims the owner instead.
    let mut module = base_module();
    module.functions[0].destruction_hook_for = None;
    let mut helper = hook_function();
    helper.symbol = Some(sym(OTHER_SYM));
    helper.name = "Ticket.flush".to_owned();
    module.functions.push(helper);
    expect_invalid(&module, "does not claim it");

    // Consistent substitution: both sides name the helper, but the
    // substituted function's fallible `int` return makes it a
    // malformed hook under its claimed identity.
    let mut module = base_module();
    module.functions[0].destruction_hook_for = None;
    let mut helper = hook_function();
    helper.symbol = Some(sym(OTHER_SYM));
    helper.name = "Ticket.flush".to_owned();
    helper.return_type = int_ty();
    module.structs[0].destruction_hook = Some(sym(OTHER_SYM));
    module.functions.push(helper);
    expect_invalid(&module, "must return void");
}

#[test]
fn hook_shape_is_verified() {
    // Extra parameter.
    let mut module = base_module();
    let hook = &mut module.functions[0];
    hook.locals.push(local(
        int_ty(),
        "extra",
        false,
        true,
        false,
        ParamMode::Read,
    ));
    hook.params.push(LocalId::from_index(1));
    expect_invalid(&module, "exactly one parameter");

    // Wrong receiver mode.
    let mut module = base_module();
    module.functions[0].locals[0].param_mode = ParamMode::Read;
    expect_invalid(&module, "mut self");

    // Wrong receiver type.
    let mut module = base_module();
    module.functions[0].locals[0].ty = int_ty();
    expect_invalid(&module, "mut self");

    // Non-void return.
    let mut module = base_module();
    module.functions[0].return_type = int_ty();
    expect_invalid(&module, "must return void");

    // Fallible `Result[void, int]` return (P3.15): a registered
    // Result enum as the hook return type is still non-void.
    let mut module = base_module();
    module.enums.push(MirEnum {
        symbol: sym(20),
        name: "Result[void, int]".to_owned(),
        variants: vec![
            MirVariant {
                name: "Ok".to_owned(),
                discriminant: 0,
                payload: Vec::new(),
            },
            MirVariant {
                name: "Err".to_owned(),
                discriminant: 1,
                payload: vec![MirEnumField {
                    ty: int_ty(),
                    offset: 8,
                }],
            },
        ],
        copyable: true,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    });
    module.functions[0].return_type = Type::Enum(sym(20));
    expect_invalid(&module, "must return void");
}

#[test]
fn main_and_test_bodies_cannot_be_hooks() {
    // `main` named as hook (and claiming it).
    let mut module = base_module();
    module.structs[0].destruction_hook = Some(sym(MAIN_SYM));
    module.functions[0].destruction_hook_for = None;
    module.functions[1].destruction_hook_for = Some(sym(TICKET_SYM));
    expect_invalid(&module, "cannot be a destruction hook");

    // A test body claiming to be a hook.
    let mut module = base_module();
    module.tests.push(MirTest {
        name: "sample".to_owned(),
        span: sp(),
        function: MirFunction {
            symbol: None,
            name: "test #0".to_owned(),
            params: Vec::new(),
            locals: Vec::new(),
            blocks: vec![block(Vec::new(), ret_none())],
            return_type: Type::void(),
            span: sp(),
            destruction_hook_for: Some(sym(TICKET_SYM)),
            lexical_mut_loops: Vec::new(),
        },
    });
    expect_invalid(&module, "test body cannot be a destruction hook");
}

/// Inserts `extra` into main's first block just after the field store.
fn insert_after_store(module: &mut MirModule, extra: Instruction) {
    let main = &mut module.functions[1];
    let instructions = &mut main.blocks[0].instructions;
    let position = instructions
        .iter()
        .position(|instruction| matches!(instruction.kind, InstructionKind::FieldStore { .. }))
        .expect("field store exists");
    instructions.insert(position + 1, extra);
}

#[test]
fn explicit_hook_call_copy_and_clone_are_rejected() {
    // Direct MIR call to the hook.
    let mut module = base_module();
    insert_after_store(
        &mut module,
        instr(InstructionKind::Call {
            dest: None,
            target: CallTarget::Function(sym(HOOK_SYM)),
            args: vec![Operand::Local(LocalId::from_index(0))],
        }),
    );
    expect_invalid(&module, "explicit call to destruction hook");

    // The same call from inside a hook (P3.15), carrying the
    // ordinary `BorrowMut` window for its mutable receiver so the
    // hook-call rule is the isolated defect.
    let mut module = base_module();
    module.functions[0].blocks = vec![block(
        vec![
            instr(InstructionKind::BorrowMut {
                arg_index: 0,
                local: LocalId::from_index(0),
            }),
            instr(InstructionKind::Call {
                dest: None,
                target: CallTarget::Function(sym(HOOK_SYM)),
                args: vec![Operand::Local(LocalId::from_index(0))],
            }),
            instr(InstructionKind::EndBorrow {
                arg_index: 0,
                local: LocalId::from_index(0),
            }),
        ],
        ret_none(),
    )];
    expect_invalid(&module, "explicit call to destruction hook");

    // Copy of a resource.
    let mut module = base_module();
    module.functions[1].locals.push(plain(ticket_ty(), "copy"));
    insert_after_store(
        &mut module,
        instr(InstructionKind::Copy {
            dest: LocalId::from_index(2),
            source: Operand::Local(LocalId::from_index(0)),
        }),
    );
    expect_invalid(&module, "copy of resource");

    // Clone instruction of a resource.
    let mut module = base_module();
    module.functions[1].locals.push(plain(ticket_ty(), "clone"));
    insert_after_store(
        &mut module,
        instr(InstructionKind::Clone {
            dest: LocalId::from_index(2),
            source: Operand::Local(LocalId::from_index(0)),
        }),
    );
    expect_invalid(&module, "clone of resource");

    // Builtin clone call of a regular resource.
    let mut module = base_module();
    module.functions[1].locals.push(plain(ticket_ty(), "clone"));
    insert_after_store(
        &mut module,
        instr(InstructionKind::Call {
            dest: Some(LocalId::from_index(2)),
            target: CallTarget::Clone,
            args: vec![Operand::Local(LocalId::from_index(0))],
        }),
    );
    expect_invalid(&module, "`clone` of resource");
}

fn enum_with_payload(name: &str, payload: Type) -> MirEnum {
    MirEnum {
        symbol: sym(20),
        name: name.to_owned(),
        variants: vec![MirVariant {
            name: "Wrap".to_owned(),
            discriminant: 0,
            payload: vec![MirEnumField {
                ty: payload,
                offset: 8,
            }],
        }],
        copyable: false,
        payload_offset: 8,
        layout: Layout { size: 16, align: 8 },
    }
}

#[test]
fn nested_resource_storage_is_rejected_in_metadata() {
    // Struct field storing a resource.
    let mut module = base_module();
    module.structs.push(MirStruct {
        symbol: sym(20),
        name: "Holder".to_owned(),
        fields: vec![MirField {
            name: "ticket".to_owned(),
            ty: ticket_ty(),
            offset: 0,
        }],
        destruction_hook: None,
        copyable: false,
        layout: Layout { size: 8, align: 8 },
        collection: None,
    });
    expect_invalid(&module, "stores a resource");

    // Enum payload storing a resource.
    let mut module = base_module();
    module.enums.push(enum_with_payload("Wrapper", ticket_ty()));
    expect_invalid(&module, "stores a resource");

    // Option payload storing a resource.
    let mut module = base_module();
    let mut option = enum_with_payload("Option[Ticket]", ticket_ty());
    option.variants = vec![
        MirVariant {
            name: "None".to_owned(),
            discriminant: 0,
            payload: Vec::new(),
        },
        MirVariant {
            name: "Some".to_owned(),
            discriminant: 1,
            payload: vec![MirEnumField {
                ty: ticket_ty(),
                offset: 8,
            }],
        },
    ];
    module.enums.push(option);
    expect_invalid(&module, "stores a resource");

    // Result success slot storing a resource.
    let mut module = base_module();
    let mut result = enum_with_payload("Result[Ticket, int]", ticket_ty());
    result.variants[0].name = "Ok".to_owned();
    result.variants.push(MirVariant {
        name: "Err".to_owned(),
        discriminant: 1,
        payload: vec![MirEnumField {
            ty: int_ty(),
            offset: 8,
        }],
    });
    module.enums.push(result);
    expect_invalid(&module, "stores a resource");

    // Result error slot storing a resource.
    let mut module = base_module();
    let mut result = enum_with_payload("Result[int, Ticket]", int_ty());
    result.variants[0].name = "Ok".to_owned();
    result.variants.push(MirVariant {
        name: "Err".to_owned(),
        discriminant: 1,
        payload: vec![MirEnumField {
            ty: ticket_ty(),
            offset: 8,
        }],
    });
    module.enums.push(result);
    expect_invalid(&module, "stores a resource");

    // Array-of-resource local.
    let mut module = base_module();
    module.functions[1].locals.push(local(
        Type::Array {
            element: ArrayElement::Struct(sym(TICKET_SYM)),
            length: 2,
        },
        "xs",
        false,
        false,
        false,
        ParamMode::Read,
    ));
    expect_invalid(&module, "stores a resource");
}

fn drop_module(param_local: MirLocal) -> MirModule {
    let callee = MirFunction {
        symbol: Some(sym(OTHER_SYM)),
        name: "callee".to_owned(),
        params: vec![LocalId::from_index(0)],
        locals: vec![param_local],
        blocks: vec![block(
            vec![instr(InstructionKind::Drop {
                local: LocalId::from_index(0),
            })],
            ret_none(),
        )],
        return_type: Type::void(),
        span: sp(),
        destruction_hook_for: None,
        lexical_mut_loops: Vec::new(),
    };
    let main = main_function(Vec::new(), vec![block(Vec::new(), ret_none())]);
    MirModule {
        structs: vec![ticket_struct(Some(sym(HOOK_SYM)), false)],
        enums: Vec::new(),
        functions: vec![hook_function(), callee, main],
        tests: Vec::new(),
    }
}

#[test]
fn borrowed_resource_drops_are_rejected_take_is_valid() {
    for mode in [ParamMode::Read, ParamMode::Mut, ParamMode::MutReceiver] {
        let module = drop_module(local(
            ticket_ty(),
            "t",
            mode == ParamMode::Mut,
            true,
            false,
            mode,
        ));
        expect_invalid(&module, "cannot drop resource borrowed parameter");
    }

    // A derived borrowed view of a resource.
    let view_main = main_function(
        vec![local(
            ticket_ty(),
            "view",
            false,
            false,
            true,
            ParamMode::Read,
        )],
        vec![block(
            vec![instr(InstructionKind::Drop {
                local: LocalId::from_index(0),
            })],
            ret_none(),
        )],
    );
    let module = MirModule {
        structs: vec![ticket_struct(Some(sym(HOOK_SYM)), false)],
        enums: Vec::new(),
        functions: vec![hook_function(), view_main],
        tests: Vec::new(),
    };
    expect_invalid(&module, "derived resource borrowed view");

    // A `take` owner drop remains valid.
    let module = drop_module(local(ticket_ty(), "t", false, true, false, ParamMode::Take));
    expect_valid(&module);
}

#[test]
fn mut_resource_parameter_replacement_is_rejected() {
    let callee = MirFunction {
        symbol: Some(sym(OTHER_SYM)),
        name: "replace".to_owned(),
        params: vec![LocalId::from_index(0), LocalId::from_index(1)],
        locals: vec![
            local(ticket_ty(), "dst", true, true, false, ParamMode::Mut),
            local(ticket_ty(), "src", false, true, false, ParamMode::Take),
        ],
        blocks: vec![block(
            vec![instr(InstructionKind::Move {
                dest: LocalId::from_index(0),
                source: LocalId::from_index(1),
            })],
            ret_none(),
        )],
        return_type: Type::void(),
        span: sp(),
        destruction_hook_for: None,
        lexical_mut_loops: Vec::new(),
    };
    let main = main_function(Vec::new(), vec![block(Vec::new(), ret_none())]);
    let module = MirModule {
        structs: vec![ticket_struct(Some(sym(HOOK_SYM)), false)],
        enums: Vec::new(),
        functions: vec![hook_function(), callee, main],
        tests: Vec::new(),
    };
    expect_invalid(&module, "through a mutable borrow");
}

fn main_block_mut(module: &mut MirModule) -> &mut Vec<Instruction> {
    &mut module.functions[1].blocks[0].instructions
}

#[test]
fn partial_construction_is_rejected() {
    // Missing the only field store (the following Drop intervenes).
    let mut module = base_module();
    main_block_mut(&mut module)
        .retain(|instruction| !matches!(instruction.kind, InstructionKind::FieldStore { .. }));
    expect_invalid(&module, "intervening instruction");

    // An intervening instruction (a flag-shaped const update) between
    // allocation and store.
    let mut module = base_module();
    let instructions = main_block_mut(&mut module);
    let position = instructions
        .iter()
        .position(|instruction| matches!(instruction.kind, InstructionKind::StructAlloc { .. }))
        .expect("alloc exists");
    instructions.insert(
        position + 1,
        instr(InstructionKind::Const {
            dest: LocalId::from_index(1),
            value: ConstValue::Int(8),
        }),
    );
    expect_invalid(&module, "intervening instruction");

    // A partial Drop between allocation and store.
    let mut module = base_module();
    let instructions = main_block_mut(&mut module);
    let position = instructions
        .iter()
        .position(|instruction| matches!(instruction.kind, InstructionKind::StructAlloc { .. }))
        .expect("alloc exists");
    instructions.insert(
        position + 1,
        instr(InstructionKind::Drop {
            local: LocalId::from_index(0),
        }),
    );
    expect_invalid(&module, "intervening instruction");

    // A partial Move between allocation and store.
    let mut module = base_module();
    module.functions[1].locals.push(plain(ticket_ty(), "moved"));
    let instructions = main_block_mut(&mut module);
    let position = instructions
        .iter()
        .position(|instruction| matches!(instruction.kind, InstructionKind::StructAlloc { .. }))
        .expect("alloc exists");
    instructions.insert(
        position + 1,
        instr(InstructionKind::Move {
            dest: LocalId::from_index(2),
            source: LocalId::from_index(0),
        }),
    );
    expect_invalid(&module, "intervening instruction");

    // A partial Call between allocation and store.
    let mut module = base_module();
    let instructions = main_block_mut(&mut module);
    let position = instructions
        .iter()
        .position(|instruction| matches!(instruction.kind, InstructionKind::StructAlloc { .. }))
        .expect("alloc exists");
    instructions.insert(
        position + 1,
        instr(InstructionKind::Call {
            dest: None,
            target: CallTarget::Print,
            args: vec![Operand::Local(LocalId::from_index(1))],
        }),
    );
    expect_invalid(&module, "intervening instruction");

    // The store operand is a mutable local, not a snapshot.
    let mut module = base_module();
    module.functions[1].locals[1].mutable = true;
    expect_invalid(&module, "snapshotted operand");

    // The store operand has the wrong type.
    let mut module = base_module();
    for instruction in main_block_mut(&mut module) {
        if let InstructionKind::FieldStore { value, .. } = &mut instruction.kind {
            *value = Operand::Const(ConstValue::Bool(true));
        }
    }
    expect_invalid(&module, "snapshotted operand");

    // The store targets a different destination.
    let mut module = base_module();
    module.functions[1].locals.push(plain(ticket_ty(), "other"));
    for instruction in main_block_mut(&mut module) {
        if let InstructionKind::FieldStore { object, .. } = &mut instruction.kind {
            *object = LocalId::from_index(2);
        }
    }
    expect_invalid(&module, "different destination");
}

#[test]
fn branch_escape_before_construction_completes_is_rejected() {
    // Allocation in block 0, terminator branches away, the store sits
    // in a successor: no edge may carry a partial resource.
    let main = main_function(
        vec![plain(ticket_ty(), "t"), plain(Type::bool(), "flag")],
        vec![
            block(
                vec![
                    instr(InstructionKind::Const {
                        dest: LocalId::from_index(1),
                        value: ConstValue::Bool(true),
                    }),
                    instr(InstructionKind::StructAlloc {
                        dest: LocalId::from_index(0),
                        struct_symbol: sym(TICKET_SYM),
                    }),
                ],
                TerminatorKind::Branch {
                    condition: Operand::Local(LocalId::from_index(1)),
                    then_block: BlockId::from_index(1),
                    else_block: BlockId::from_index(1),
                },
            ),
            block(
                vec![instr(InstructionKind::FieldStore {
                    object: LocalId::from_index(0),
                    struct_symbol: sym(TICKET_SYM),
                    field_index: 0,
                    value: Operand::Const(ConstValue::Int(7)),
                })],
                ret_none(),
            ),
        ],
    );
    let module = MirModule {
        structs: vec![ticket_struct(Some(sym(HOOK_SYM)), false)],
        enums: Vec::new(),
        functions: vec![hook_function(), main],
        tests: Vec::new(),
    };
    expect_invalid(&module, "must be followed in the same block");
}

fn two_field_module(stores: Vec<Instruction>) -> MirModule {
    let structure = MirStruct {
        symbol: sym(TICKET_SYM),
        name: "Pair".to_owned(),
        fields: vec![
            MirField {
                name: "a".to_owned(),
                ty: int_ty(),
                offset: 0,
            },
            MirField {
                name: "b".to_owned(),
                ty: int_ty(),
                offset: 8,
            },
        ],
        destruction_hook: Some(sym(HOOK_SYM)),
        copyable: false,
        layout: Layout { size: 16, align: 8 },
        collection: None,
    };
    let mut instructions = vec![
        instr(InstructionKind::Const {
            dest: LocalId::from_index(1),
            value: ConstValue::Int(1),
        }),
        instr(InstructionKind::Const {
            dest: LocalId::from_index(2),
            value: ConstValue::Int(2),
        }),
        instr(InstructionKind::StructAlloc {
            dest: LocalId::from_index(0),
            struct_symbol: sym(TICKET_SYM),
        }),
    ];
    instructions.extend(stores);
    instructions.push(instr(InstructionKind::Drop {
        local: LocalId::from_index(0),
    }));
    let main = main_function(
        vec![
            plain(ticket_ty(), "p"),
            plain(int_ty(), "a"),
            plain(int_ty(), "b"),
        ],
        vec![block(instructions, ret_none())],
    );
    MirModule {
        structs: vec![structure],
        enums: Vec::new(),
        functions: vec![hook_function(), main],
        tests: Vec::new(),
    }
}

fn store(field_index: usize, value_local: usize) -> Instruction {
    instr(InstructionKind::FieldStore {
        object: LocalId::from_index(0),
        struct_symbol: sym(TICKET_SYM),
        field_index,
        value: Operand::Local(LocalId::from_index(value_local)),
    })
}

#[test]
fn duplicate_store_and_evaluation_order_stores() {
    // Duplicate initializing store (and a missing field).
    let module = two_field_module(vec![store(0, 1), store(0, 1)]);
    expect_invalid(&module, "duplicate initializing field store");

    // Stores in evaluation order (b before a) are complete and valid.
    let module = two_field_module(vec![store(1, 2), store(0, 1)]);
    expect_valid(&module);
}

#[test]
fn duplicate_hook_claims_and_shared_hook_owners_are_rejected() {
    // Two functions claim to be the one owner's hook.
    let mut module = base_module();
    let mut duplicate = hook_function();
    duplicate.symbol = Some(sym(OTHER_SYM));
    duplicate.name = "Ticket.otherClose".to_owned();
    module.functions.push(duplicate);
    expect_invalid(&module, "duplicate destruction hook claim");

    // Two owners name the same hook function (which claims only the
    // first): the correspondence is one-to-one in both directions.
    let mut module = base_module();
    module.structs.push(MirStruct {
        symbol: sym(20),
        name: "Other".to_owned(),
        fields: vec![MirField {
            name: "id".to_owned(),
            ty: int_ty(),
            offset: 0,
        }],
        destruction_hook: Some(sym(HOOK_SYM)),
        copyable: false,
        layout: Layout { size: 8, align: 8 },
        collection: None,
    });
    expect_invalid(&module, "does not claim it");
}

#[test]
fn partial_return_escape_is_rejected() {
    // Allocating and immediately returning the partial shell: the
    // block ends before any initializing store.
    let main = main_function(
        vec![plain(ticket_ty(), "t"), plain(int_ty(), "v")],
        vec![block(
            vec![
                instr(InstructionKind::Const {
                    dest: LocalId::from_index(1),
                    value: ConstValue::Int(7),
                }),
                instr(InstructionKind::StructAlloc {
                    dest: LocalId::from_index(0),
                    struct_symbol: sym(TICKET_SYM),
                }),
            ],
            TerminatorKind::Return {
                value: Some(Operand::Local(LocalId::from_index(0))),
            },
        )],
    );
    let module = MirModule {
        structs: vec![ticket_struct(Some(sym(HOOK_SYM)), false)],
        enums: Vec::new(),
        functions: vec![hook_function(), main],
        tests: Vec::new(),
    };
    expect_invalid(&module, "must be followed in the same block");
}

#[test]
fn loop_back_edge_escape_is_rejected() {
    // Allocation in block 0 branches into a self-looping block 1 that
    // holds the store: no edge (including a back edge) may carry a
    // partial resource.
    let main = main_function(
        vec![plain(ticket_ty(), "t"), plain(Type::bool(), "flag")],
        vec![
            block(
                vec![
                    instr(InstructionKind::Const {
                        dest: LocalId::from_index(1),
                        value: ConstValue::Bool(true),
                    }),
                    instr(InstructionKind::StructAlloc {
                        dest: LocalId::from_index(0),
                        struct_symbol: sym(TICKET_SYM),
                    }),
                ],
                TerminatorKind::Goto {
                    target: BlockId::from_index(1),
                },
            ),
            block(
                vec![instr(InstructionKind::FieldStore {
                    object: LocalId::from_index(0),
                    struct_symbol: sym(TICKET_SYM),
                    field_index: 0,
                    value: Operand::Const(ConstValue::Int(7)),
                })],
                TerminatorKind::Branch {
                    condition: Operand::Local(LocalId::from_index(1)),
                    then_block: BlockId::from_index(1),
                    else_block: BlockId::from_index(2),
                },
            ),
            block(Vec::new(), ret_none()),
        ],
    );
    let module = MirModule {
        structs: vec![ticket_struct(Some(sym(HOOK_SYM)), false)],
        enums: Vec::new(),
        functions: vec![hook_function(), main],
        tests: Vec::new(),
    };
    expect_invalid(&module, "must be followed in the same block");
}

#[test]
fn mut_resource_drop_then_reinitialization_is_rejected() {
    // Dropping a `mut` resource parameter and immediately replacing
    // it is the ordinary replacement exception for other types; for
    // a resource the drop itself is rejected (ADR-021), even though
    // the slot is reinitialized right after.
    let callee = MirFunction {
        symbol: Some(sym(OTHER_SYM)),
        name: "replace".to_owned(),
        params: vec![LocalId::from_index(0)],
        locals: vec![local(ticket_ty(), "t", true, true, false, ParamMode::Mut)],
        blocks: vec![block(
            vec![
                instr(InstructionKind::Drop {
                    local: LocalId::from_index(0),
                }),
                instr(InstructionKind::StructAlloc {
                    dest: LocalId::from_index(0),
                    struct_symbol: sym(TICKET_SYM),
                }),
                instr(InstructionKind::FieldStore {
                    object: LocalId::from_index(0),
                    struct_symbol: sym(TICKET_SYM),
                    field_index: 0,
                    value: Operand::Const(ConstValue::Int(1)),
                }),
            ],
            ret_none(),
        )],
        return_type: Type::void(),
        span: sp(),
        destruction_hook_for: None,
        lexical_mut_loops: Vec::new(),
    };
    let main = main_function(Vec::new(), vec![block(Vec::new(), ret_none())]);
    let module = MirModule {
        structs: vec![ticket_struct(Some(sym(HOOK_SYM)), false)],
        enums: Vec::new(),
        functions: vec![hook_function(), callee, main],
        tests: Vec::new(),
    };
    expect_invalid(&module, "cannot drop resource borrowed parameter");
}

#[test]
fn lowered_resource_module_verifies_and_runs() {
    let module = lower_source(concat!(
        "resource Ticket:\n",
        "    id: int\n",
        "\n",
        "    fn close(mut self):\n",
        "        print(self.id)\n",
        "\n",
        "fn main():\n",
        "    let t = Ticket { id: 7 }\n",
    ));
    let verified = verify_module(&module).expect("lowered resource verifies");
    let result = Interpreter::new().run_main(&verified);
    assert_eq!(result.stdout, "7\n");
    assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
}
