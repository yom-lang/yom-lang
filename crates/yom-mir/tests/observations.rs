//! Length observation MIR obligations (ADR-045, F05-04A):
//! capture and outcome-guard obligations are bound from trusted
//! checked HIR before lowering, so malformed candidate MIR that
//! removes or bypasses a capture, substitutes its source, or
//! bypasses/inverts/retags a guard is rejected with `E9000` even
//! when the mutation is otherwise structurally well-formed.
//! Valid controls verify through the same facts.

use yom_diagnostics::Diagnostic;
use yom_hir::CallTarget;
use yom_lexer::lex;
use yom_mir::{
    AggregateFacts, BasicBlock, BinaryOp, BlockId, CollectionFacts, ContractTrapInput, Instruction,
    InstructionKind, LocalId, MirFunction, MirModule, ObservationFacts, Operand, ParamMode,
    SignatureFacts, Terminator, TerminatorKind, TrapKind, verify_module,
    verify_module_with_observation_facts,
};
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId, SourceSpan};
use yom_types::check_module;

fn lower_factored(source: &str) -> (MirModule, ObservationFacts) {
    let file = SourceFile::new(SourceId::from_index(0), "observations.yom", source);
    let lexed = lex(&file);
    assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
    let parsed = parse(&lexed.tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let resolved = resolve_module(&parsed.module);
    assert!(
        resolved.diagnostics.is_empty(),
        "{:?}",
        resolved.diagnostics
    );
    let checked = check_module(&parsed.module, &resolved.resolution);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let mut hir = yom_hir::lower_module(&parsed.module, &resolved.resolution, &checked.info)
        .expect("HIR lowers");
    yom_hir::monomorphize(&mut hir).expect("monomorphizes");
    let facts = ObservationFacts::from_hir_module(&hir);
    let mir = yom_mir::lower_module(&hir).expect("MIR lowers");
    (mir, facts)
}

fn verify_facts(
    mir: &MirModule,
    facts: &ObservationFacts,
) -> Result<yom_mir::VerifiedMir, Vec<Diagnostic>> {
    verify_module_with_observation_facts(
        mir,
        None,
        &Default::default(),
        &CollectionFacts::default(),
        &AggregateFacts::default(),
        &SignatureFacts::default(),
        facts,
    )
}

fn expect_rejected(mir: &MirModule, facts: &ObservationFacts, needle: &str) {
    let errors = verify_facts(mir, facts).expect_err("mutated MIR must be rejected");
    assert!(
        errors
            .iter()
            .all(|diagnostic| diagnostic.code.as_str() == "E9000"),
        "expected only E9000, got {errors:?}"
    );
    assert!(
        errors
            .iter()
            .any(|diagnostic| diagnostic.message.contains(needle)),
        "expected an obligation diagnostic containing {needle:?}, got {errors:?}"
    );
}

fn function_mut<'a>(mir: &'a mut MirModule, name: &str) -> &'a mut MirFunction {
    mir.functions
        .iter_mut()
        .find(|function| function.name == name)
        .expect("function present")
}

/// Finds the first capture call (the entry `old(buffer_len(..))`)
/// in `g`, by target identity.
fn first_length_call(function: &MirFunction) -> (usize, usize) {
    for (block_index, block) in function.blocks.iter().enumerate() {
        for (instruction_index, instruction) in block.instructions.iter().enumerate() {
            if let InstructionKind::Call { target, .. } = &instruction.kind
                && matches!(target, CallTarget::BufferLen | CallTarget::StringLen)
            {
                return (block_index, instruction_index);
            }
        }
    }
    panic!("length call present in {function:?}");
}

const CAPTURE_SOURCE: &str = concat!(
    "fn g(mut b: buffer, other: buffer) -> int:\n",
    "    ensures old(buffer_len(b)) == 2\n",
    "    ensures buffer_len(b) == 3\n",
    "    buffer_push(b, 65)\n",
    "    return 3\n",
);

#[test]
fn observation_capture_valid_control_verifies() {
    let (mir, facts) = lower_factored(CAPTURE_SOURCE);
    verify_module(&mir).expect("structurally verifies without facts");
    verify_facts(&mir, &facts).expect("verifies with observation facts");
}

#[test]
fn observation_capture_removal_is_rejected() {
    let (mut mir, facts) = lower_factored(CAPTURE_SOURCE);
    let function = function_mut(&mut mir, "g");
    let (block_index, instruction_index) = first_length_call(function);
    let instruction = &mut function.blocks[block_index].instructions[instruction_index];
    let InstructionKind::Call { dest, .. } = instruction.kind else {
        panic!("length call");
    };
    let dest = dest.expect("capture call destination");
    // Structurally valid substitute: a constant the verifier
    // accepts as the call result, with no length call at all.
    instruction.kind = InstructionKind::Const {
        dest,
        value: yom_types::ConstValue::Int(2),
    };
    expect_rejected(&mir, &facts, "observation capture");
}

#[test]
fn observation_capture_bypass_is_rejected() {
    let (mut mir, facts) = lower_factored(CAPTURE_SOURCE);
    let function = function_mut(&mut mir, "g");
    let (call_block, call_index) = first_length_call(function);
    let InstructionKind::Call { dest, .. } =
        function.blocks[call_block].instructions[call_index].kind
    else {
        panic!("length call");
    };
    let call_dest = dest.expect("capture call destination");
    // The capture local is initialized, but with a forged
    // constant instead of the entry call result.
    let mut replaced = false;
    for block in &mut function.blocks {
        for instruction in &mut block.instructions {
            if let InstructionKind::Copy { source, .. } = &mut instruction.kind
                && matches!(source, Operand::Local(local) if *local == call_dest)
            {
                *source = Operand::Const(yom_types::ConstValue::Int(99));
                replaced = true;
            }
        }
    }
    assert!(replaced, "capture copy present");
    expect_rejected(&mir, &facts, "observation capture");
}

#[test]
fn observation_capture_source_substitution_is_rejected() {
    let (mut mir, facts) = lower_factored(CAPTURE_SOURCE);
    let function = function_mut(&mut mir, "g");
    let other = function.params[1];
    let (block_index, instruction_index) = first_length_call(function);
    let InstructionKind::Call { args, .. } =
        &mut function.blocks[block_index].instructions[instruction_index].kind
    else {
        panic!("length call");
    };
    args[0] = Operand::Local(other);
    expect_rejected(&mir, &facts, "observation capture");
}

const GUARD_SOURCE: &str = concat!(
    "fn f(input: Result[int, int], mut b: buffer) -> Result[int, int]:\n",
    "    ensures Result.Ok: buffer_len(b) == 3\n",
    "    ensures Result.Err: buffer_len(b) == 99\n",
    "    buffer_push(b, 65)\n",
    "    return Result.Ok(buffer_len(b))\n",
);

fn first_dispatch(function: &mut MirFunction) -> &mut Vec<yom_mir::EnumEdge> {
    for block in &mut function.blocks {
        if let TerminatorKind::EnumDispatch { edges, .. } = &mut block.terminator.kind {
            return edges;
        }
    }
    panic!("dispatch present");
}

#[test]
fn observation_guard_valid_control_verifies() {
    let (mir, facts) = lower_factored(GUARD_SOURCE);
    verify_module(&mir).expect("structurally verifies without facts");
    verify_facts(&mir, &facts).expect("verifies with observation facts");
}

#[test]
fn observation_guard_inversion_is_rejected() {
    let (mut mir, facts) = lower_factored(GUARD_SOURCE);
    let edges = first_dispatch(function_mut(&mut mir, "f"));
    // Invert only the targets: each tag now selects the other
    // clause's branch relative to the trusted selection.
    let first_target = edges[0].target;
    edges[0].target = edges[1].target;
    edges[1].target = first_target;
    expect_rejected(&mir, &facts, "observation clause");
}

#[test]
fn observation_guard_bypass_is_rejected() {
    let (mut mir, facts) = lower_factored(GUARD_SOURCE);
    let edges = first_dispatch(function_mut(&mut mir, "f"));
    // Both variants take the bypass (`Err`-edge) block: the
    // selected branch no longer reaches the predicate trap.
    let bypass = edges[1].target;
    edges[0].target = bypass;
    expect_rejected(&mir, &facts, "observation clause");
}

#[test]
fn observation_guard_retag_is_rejected() {
    let (mut mir, facts) = lower_factored(GUARD_SOURCE);
    let edges = first_dispatch(function_mut(&mut mir, "f"));
    // Exchange only the variant indices: the trusted `Ok` edge
    // now leads to the bypass block.
    let first_tag = edges[0].variant_index;
    edges[0].variant_index = edges[1].variant_index;
    edges[1].variant_index = first_tag;
    expect_rejected(&mir, &facts, "observation clause");
}

#[test]
fn observation_guard_wrong_result_object_is_rejected() {
    let (mut mir, facts) = lower_factored(GUARD_SOURCE);
    let function = function_mut(&mut mir, "f");
    let input = function.params[0];
    for block in &mut function.blocks {
        if let TerminatorKind::EnumDispatch { object, .. } = &mut block.terminator.kind {
            *object = Operand::Local(input);
            break;
        }
    }
    expect_rejected(&mir, &facts, "observation clause");
}

/// Locates the entry capture call and the copy snapshotting it.
fn capture_call_and_copy(function: &MirFunction) -> (usize, usize, usize, yom_mir::LocalId) {
    let (call_block, call_index) = first_length_call(function);
    let InstructionKind::Call { dest, .. } =
        function.blocks[call_block].instructions[call_index].kind
    else {
        panic!("length call");
    };
    let call_dest = dest.expect("capture call destination");
    let block = &function.blocks[call_block];
    for (instruction_index, instruction) in block.instructions.iter().enumerate() {
        if let InstructionKind::Copy { dest, source } = &instruction.kind
            && matches!(source, Operand::Local(local) if *local == call_dest)
        {
            return (call_block, call_index, instruction_index, *dest);
        }
    }
    panic!("capture copy present");
}

#[test]
fn observation_capture_call_dest_overwrite_is_rejected() {
    let (mut mir, facts) = lower_factored(CAPTURE_SOURCE);
    let function = function_mut(&mut mir, "g");
    let (call_block, call_index, _copy_index, _capture) = capture_call_and_copy(function);
    let call_instruction = &function.blocks[call_block].instructions[call_index];
    let InstructionKind::Call { dest, .. } = call_instruction.kind else {
        panic!("length call");
    };
    let call_dest = dest.expect("capture call destination");
    let span: SourceSpan = call_instruction.span;
    // Forge an intervening effect that overwrites the observed
    // entry length between the call and its capture copy.
    function.blocks[call_block].instructions.insert(
        call_index + 1,
        Instruction {
            kind: InstructionKind::Const {
                dest: call_dest,
                value: yom_types::ConstValue::Int(99),
            },
            span,
        },
    );
    expect_rejected(&mir, &facts, "observation capture");
}

#[test]
fn observation_capture_local_overwrite_is_rejected() {
    let (mut mir, facts) = lower_factored(CAPTURE_SOURCE);
    let function = function_mut(&mut mir, "g");
    let (_call_block, _call_index, copy_index, capture_local) = capture_call_and_copy(function);
    let (copy_block, span) = {
        let mut found = None;
        for (block_index, block) in function.blocks.iter().enumerate() {
            for (instruction_index, instruction) in block.instructions.iter().enumerate() {
                if instruction_index == copy_index
                    && matches!(
                        &instruction.kind,
                        InstructionKind::Copy { dest, .. } if *dest == capture_local
                    )
                {
                    found = Some((block_index, instruction.span));
                }
            }
        }
        found.expect("capture copy present")
    };
    // Rewrite the captured entry value after its entry copy but
    // before the postcondition reads it.
    function.blocks[copy_block].instructions.insert(
        copy_index + 1,
        Instruction {
            kind: InstructionKind::Const {
                dest: capture_local,
                value: yom_types::ConstValue::Int(99),
            },
            span,
        },
    );
    expect_rejected(&mir, &facts, "observation capture");
}

#[test]
fn observation_capture_moved_after_body_push_is_rejected() {
    let (mut mir, facts) = lower_factored(CAPTURE_SOURCE);
    let function = function_mut(&mut mir, "g");
    let (call_block, call_index, copy_index, _capture) = capture_call_and_copy(function);
    // Move the intact, still-adjacent call+copy pair to just
    // after the body's `buffer_push` in the same block: the
    // capture would then observe the post-push length (3)
    // instead of the entry length (2).
    let copy_instruction = function.blocks[call_block].instructions.remove(copy_index);
    let call_instruction = function.blocks[call_block].instructions.remove(call_index);
    let push_index = function.blocks[call_block]
        .instructions
        .iter()
        .position(|instruction| {
            matches!(
                &instruction.kind,
                InstructionKind::Call {
                    target: CallTarget::BufferPush,
                    ..
                }
            )
        })
        .expect("body buffer_push in the capture block");
    function.blocks[call_block]
        .instructions
        .insert(push_index + 1, call_instruction);
    function.blocks[call_block]
        .instructions
        .insert(push_index + 2, copy_instruction);
    expect_rejected(&mir, &facts, "observation capture");
}

#[test]
fn observation_guard_kept_dispatch_bypass_is_rejected() {
    let (mut mir, facts) = lower_factored(GUARD_SOURCE);
    let function = function_mut(&mut mir, "f");
    // Locate the first dispatch and its selected (`Ok`, variant
    // 0) target, then retarget every predecessor edge to that
    // target: the dispatch and its trap stay perfectly intact,
    // but no path reaches the dispatch any more.
    let mut dispatch_block = None;
    let mut selected_target: Option<BlockId> = None;
    for (block_index, block) in function.blocks.iter().enumerate() {
        if let TerminatorKind::EnumDispatch { edges, .. } = &block.terminator.kind {
            dispatch_block = Some(block_index);
            selected_target = edges
                .iter()
                .find(|edge| edge.variant_index == 0)
                .map(|edge| edge.target);
            break;
        }
    }
    let dispatch_block = dispatch_block.expect("dispatch present");
    let selected_target = selected_target.expect("selected edge present");
    let mut retargeted = 0usize;
    for block in &mut function.blocks {
        match &mut block.terminator.kind {
            TerminatorKind::Goto { target } if target.index() == dispatch_block => {
                *target = selected_target;
                retargeted += 1;
            }
            TerminatorKind::Branch {
                then_block,
                else_block,
                ..
            } => {
                if then_block.index() == dispatch_block {
                    *then_block = selected_target;
                    retargeted += 1;
                }
                if else_block.index() == dispatch_block {
                    *else_block = selected_target;
                    retargeted += 1;
                }
            }
            TerminatorKind::EnumDispatch { edges, .. } => {
                for edge in edges.iter_mut() {
                    if edge.target.index() == dispatch_block {
                        edge.target = selected_target;
                        retargeted += 1;
                    }
                }
            }
            _ => {}
        }
    }
    assert!(retargeted > 0, "dispatch predecessors present");
    expect_rejected(&mir, &facts, "observation clause");
}

#[test]
fn observation_guard_alternate_selected_entry_is_rejected() {
    let (mut mir, facts) = lower_factored(GUARD_SOURCE);
    let function = function_mut(&mut mir, "f");
    let selected = first_dispatch(function)
        .iter()
        .find(|edge| edge.variant_index == 0)
        .expect("Ok edge")
        .target;
    // Enter the intact Ok predicate before buffer_push. Success runs
    // the original body and its cleanup, then the real dispatch, which
    // still dominates every return and can re-enter this predicate.
    let body = BlockId::from_index(function.blocks.len());
    let span = function.span;
    let entry = BasicBlock {
        instructions: Vec::new(),
        terminator: Terminator {
            kind: TerminatorKind::Goto { target: selected },
            span,
        },
        span,
    };
    let original = std::mem::replace(&mut function.blocks[0], entry);
    function.blocks.push(original);
    let TerminatorKind::Branch { then_block, .. } =
        &mut function.blocks[selected.index()].terminator.kind
    else {
        panic!("Ok predicate branch");
    };
    *then_block = body;
    expect_rejected(&mir, &facts, "alternate entry");
}

#[test]
fn observation_guard_before_body_mutation_is_rejected() {
    let (mut mir, facts) = lower_factored(GUARD_SOURCE);
    let function = function_mut(&mut mir, "f");
    let push = function
        .blocks
        .iter_mut()
        .find_map(|block| {
            let index = block.instructions.iter().position(|inst| {
                matches!(
                    inst.kind,
                    InstructionKind::Call {
                        target: CallTarget::BufferPush,
                        ..
                    }
                )
            })?;
            Some(block.instructions.remove(index))
        })
        .expect("body mutation");
    // Keep both dispatches and all their edges intact. Delay the push
    // until the Ok check and bypass rejoin, before the Err dispatch.
    let join = function
        .blocks
        .iter_mut()
        .filter(|block| matches!(block.terminator.kind, TerminatorKind::EnumDispatch { .. }))
        .nth(1)
        .expect("second guard");
    join.instructions.push(push);
    expect_rejected(&mir, &facts, "body effects or body cleanup");
}

#[test]
fn observation_guard_forged_helper_span_cannot_hide_body_call() {
    let source = concat!(
        "fn valid(n: int) -> bool:\n",
        "    return n >= 0\n",
        "fn notify():\n",
        "    print(42)\n",
        "fn f(b: buffer) -> Result[int, int]:\n",
        "    ensures Result.Ok: valid(buffer_len(b))\n",
        "    notify()\n",
        "    return Result.Ok(1)\n",
    );
    let (mut mir, facts) = lower_factored(source);
    verify_facts(&mir, &facts).expect("checked predicate helper is allowed");
    let notify = function_mut(&mut mir, "notify").symbol.expect("notify");
    let function = function_mut(&mut mir, "f");
    let mut call = function
        .blocks
        .iter_mut()
        .find_map(|block| {
            let index = block.instructions.iter().position(|inst| {
                matches!(inst.kind, InstructionKind::Call {
                    target: CallTarget::Function(symbol), ..
                } if symbol == notify)
            })?;
            Some(block.instructions.remove(index))
        })
        .expect("observable body call");
    let selected = first_dispatch(function)
        .iter()
        .find(|edge| edge.variant_index == 0)
        .expect("Ok edge")
        .target;
    let predicate = &mut function.blocks[selected.index()];
    call.span = predicate.terminator.span;
    predicate.instructions.insert(0, call);
    expect_rejected(&mir, &facts, "body effects or body cleanup");
}

const TAKE_GUARD_SOURCE: &str = concat!(
    "resource Ticket:\n",
    "    id: int\n",
    "    fn close(mut self):\n",
    "        print(self.id)\n",
    "fn attempt(fail: bool) -> Result[int, int]:\n",
    "    if fail:\n",
    "        return Result.Err(7)\n",
    "    return Result.Ok(1)\n",
    "fn f(take ticket: Ticket, b: buffer, early: bool, fail: bool) -> Result[int, int]:\n",
    "    ensures Result.Ok: buffer_len(b) == 1\n",
    "    ensures Result.Err: buffer_len(b) == 2\n",
    "    ensures buffer_len(b) > 0\n",
    "    if early:\n",
    "        return Result.Err(8)\n",
    "    let value = attempt(fail)?\n",
    "    return Result.Ok(value)\n",
);

#[test]
fn observation_guard_final_take_cleanup_ok_explicit_and_propagated_err() {
    let (mir, facts) = lower_factored(TAKE_GUARD_SOURCE);
    verify_facts(&mir, &facts).expect("shared final cleanup after all three clauses");
}

fn move_ticket_drop(function: &mut MirFunction, destination: usize) {
    let ticket = function.params[0];
    let close = function
        .blocks
        .iter_mut()
        .find_map(|block| {
            let index = block.instructions.iter().position(
                |inst| matches!(inst.kind, InstructionKind::Drop { local } if local == ticket),
            )?;
            Some(block.instructions.remove(index))
        })
        .expect("final take drop");
    function.blocks[destination].instructions.insert(0, close);
}

fn ticket_dispatch(function: &MirFunction, tag: &str) -> usize {
    function
        .blocks
        .iter()
        .position(|block| {
            matches!(block.terminator.kind, TerminatorKind::EnumDispatch { .. })
                && TAKE_GUARD_SOURCE[block.terminator.span.start()..].starts_with(tag)
        })
        .expect("guard dispatch")
}

#[test]
fn observation_guard_take_close_before_shared_exit_is_rejected() {
    let (mut mir, facts) = lower_factored(TAKE_GUARD_SOURCE);
    move_ticket_drop(function_mut(&mut mir, "f"), 0);
    expect_rejected(&mir, &facts, "before final post-contract cleanup");
}

#[test]
fn observation_guard_take_close_before_selected_predicate_is_rejected() {
    let (mut mir, facts) = lower_factored(TAKE_GUARD_SOURCE);
    let function = function_mut(&mut mir, "f");
    let dispatch = ticket_dispatch(function, "ensures Result.Ok");
    let TerminatorKind::EnumDispatch { edges, .. } = &function.blocks[dispatch].terminator.kind
    else {
        unreachable!();
    };
    let selected = edges.iter().find(|edge| edge.variant_index == 0).unwrap();
    let destination = selected.target.index();
    move_ticket_drop(function, destination);
    expect_rejected(&mir, &facts, "before final post-contract cleanup");
}

#[test]
fn observation_guard_take_close_inside_second_dispatch_is_rejected() {
    let (mut mir, facts) = lower_factored(TAKE_GUARD_SOURCE);
    let function = function_mut(&mut mir, "f");
    let dispatch = ticket_dispatch(function, "ensures Result.Err");
    move_ticket_drop(function, dispatch);
    expect_rejected(&mir, &facts, "before final post-contract cleanup");
}

#[test]
fn observation_guard_take_close_before_trailing_unconditional_clause_is_rejected() {
    let (mut mir, facts) = lower_factored(TAKE_GUARD_SOURCE);
    let function = function_mut(&mut mir, "f");
    let predicate = function
        .blocks
        .iter()
        .position(|block| {
            matches!(block.terminator.kind, TerminatorKind::Branch { .. })
                && TAKE_GUARD_SOURCE[block.terminator.span.start()..].starts_with("ensures buffer")
        })
        .expect("unconditional predicate after both guarded clauses");
    move_ticket_drop(function, predicate);
    expect_rejected(&mir, &facts, "before final post-contract cleanup");
}

#[test]
fn observation_guard_result_replacement_is_rejected() {
    let (mut mir, facts) = lower_factored(GUARD_SOURCE);
    let function = function_mut(&mut mir, "f");
    let input = function.params[0];
    // The actual result local (every `Return` returns it).
    let mut result_local = None;
    for block in &function.blocks {
        if let TerminatorKind::Return {
            value: Some(Operand::Local(local)),
        } = &block.terminator.kind
        {
            result_local = Some(*local);
        }
    }
    let result_local = result_local.expect("result local present");
    // After the dispatch, in its selected block, replace the
    // guarded result with the (unrelated) input result before
    // the predicate and return continue.
    let mut dispatch_span = None;
    let mut selected_block = None;
    for block in &function.blocks {
        if let TerminatorKind::EnumDispatch { edges, .. } = &block.terminator.kind {
            dispatch_span = Some(block.terminator.span);
            selected_block = edges
                .iter()
                .find(|edge| edge.variant_index == 0)
                .map(|edge| edge.target.index());
            break;
        }
    }
    let selected_block = selected_block.expect("selected block present");
    function.blocks[selected_block].instructions.insert(
        0,
        Instruction {
            kind: InstructionKind::Copy {
                dest: result_local,
                source: Operand::Local(input),
            },
            span: dispatch_span.expect("dispatch span present"),
        },
    );
    expect_rejected(&mir, &facts, "observation clause");
}

#[test]
fn observation_capture_early_buffer_push_forged_span_is_rejected() {
    let (mut mir, facts) = lower_factored(CAPTURE_SOURCE);
    let function = function_mut(&mut mir, "g");
    let (call_block, call_index, copy_index, _capture) = capture_call_and_copy(function);
    let param = function.params[0];
    let old_span = function.blocks[call_block].instructions[copy_index].span;
    // A mutating push before the capture, forged with the
    // capture's own entry span so span-based body checks miss it.
    function.blocks[call_block].instructions.insert(
        call_index,
        Instruction {
            kind: InstructionKind::Call {
                dest: None,
                target: CallTarget::BufferPush,
                args: vec![
                    Operand::Local(param),
                    Operand::Const(yom_types::ConstValue::Int(65)),
                ],
            },
            span: old_span,
        },
    );
    expect_rejected(&mir, &facts, "observation capture");
}

const FIELD_SOURCE: &str = concat!(
    "struct Holder:\n",
    "    text: string\n",
    "    n: int\n",
    "fn g(p: Holder) -> int:\n",
    "    ensures old(string_len(p.text)) == 2\n",
    "    ensures string_len(p.text) == 2\n",
    "    return 2\n",
);

/// Finds the `FieldLoad` feeding the capture call in FIELD_SOURCE.
fn field_load_before_capture(
    function: &MirFunction,
    call_block: usize,
    call_index: usize,
) -> (usize, LocalId) {
    for (index, instruction) in function.blocks[call_block].instructions[..call_index]
        .iter()
        .enumerate()
    {
        if let InstructionKind::FieldLoad { dest, .. } = &instruction.kind {
            return (index, *dest);
        }
    }
    panic!("field load before capture present");
}

#[test]
fn observation_capture_field_store_into_source_is_rejected() {
    let (mut mir, facts) = lower_factored(FIELD_SOURCE);
    let holder = mir
        .structs
        .iter()
        .find(|structure| structure.name == "Holder")
        .expect("holder struct present")
        .symbol;
    let function = function_mut(&mut mir, "g");
    let (call_block, call_index, copy_index, _capture) = capture_call_and_copy(function);
    let param = function.params[0];
    let (_load_index, field_temp) = field_load_before_capture(function, call_block, call_index);
    let old_span = function.blocks[call_block].instructions[copy_index].span;
    // Store into the traced source field, forged with the
    // capture's entry span, before the capture call.
    function.blocks[call_block].instructions.insert(
        call_index,
        Instruction {
            kind: InstructionKind::FieldStore {
                object: param,
                struct_symbol: holder,
                field_index: 0,
                value: Operand::Local(field_temp),
            },
            span: old_span,
        },
    );
    expect_rejected(&mir, &facts, "observation capture");
}

#[test]
fn observation_capture_param_overwrite_is_rejected() {
    let (mut mir, facts) = lower_factored(FIELD_SOURCE);
    let function = function_mut(&mut mir, "g");
    let (call_block, call_index, copy_index, _capture) = capture_call_and_copy(function);
    let param = function.params[0];
    let (load_index, _field_temp) = field_load_before_capture(function, call_block, call_index);
    let old_span = function.blocks[call_block].instructions[copy_index].span;
    // Redefine the traced parameter itself before the field
    // load feeding the capture call.
    function.blocks[call_block].instructions.insert(
        load_index,
        Instruction {
            kind: InstructionKind::Clone {
                dest: param,
                source: Operand::Local(param),
            },
            span: old_span,
        },
    );
    expect_rejected(&mir, &facts, "observation capture");
}

#[test]
fn observation_capture_dead_only_use_is_rejected() {
    let (mut mir, facts) = lower_factored(CAPTURE_SOURCE);
    {
        let function = function_mut(&mut mir, "g");
        let (_call_block, _call_index, _copy_index, capture) = capture_call_and_copy(function);
        // Rewire every reachable predicate use of the capture
        // local to a constant...
        for block in &mut function.blocks {
            for instruction in &mut block.instructions {
                match &mut instruction.kind {
                    InstructionKind::Binary { lhs, rhs, .. } => {
                        if matches!(lhs, Operand::Local(local) if *local == capture) {
                            *lhs = Operand::Const(yom_types::ConstValue::Int(2));
                        }
                        if matches!(rhs, Operand::Local(local) if *local == capture) {
                            *rhs = Operand::Const(yom_types::ConstValue::Int(2));
                        }
                    }
                    InstructionKind::Copy { source, .. } => {
                        if matches!(source, Operand::Local(local) if *local == capture) {
                            *source = Operand::Const(yom_types::ConstValue::Int(2));
                        }
                    }
                    _ => {}
                }
            }
        }
        // ...leaving only a decoy use in an unreachable block.
        let decoy = LocalId::from_index(function.locals.len());
        function.locals.push(yom_mir::MirLocal {
            ty: yom_types::Type::int(),
            name: "decoy".to_owned(),
            span: None,
            mutable: false,
            is_param: false,
            is_borrowed: false,
            param_mode: ParamMode::Read,
        });
        let span = function.span;
        function.blocks.push(BasicBlock {
            instructions: vec![Instruction {
                kind: InstructionKind::Binary {
                    dest: decoy,
                    op: BinaryOp::Eq,
                    operand_ty: yom_types::Type::int(),
                    lhs: Operand::Local(capture),
                    rhs: Operand::Const(yom_types::ConstValue::Int(2)),
                },
                span,
            }],
            terminator: Terminator {
                kind: TerminatorKind::Trap {
                    kind: TrapKind::Unreachable,
                },
                span,
            },
            span,
        });
    }
    expect_rejected(&mir, &facts, "observation capture");
}

const LIVE_SOURCE: &str = concat!(
    "fn f(mut b: buffer, s: string) -> Result[int, int]:\n",
    "    ensures Result.Ok: old(buffer_len(b)) == 2 and string_len(s) == 3\n",
    "    ensures Result.Err: buffer_len(b) == 2\n",
    "    buffer_push(b, 65)\n",
    "    return Result.Ok(3)\n",
);

fn live_string_len_call(function: &MirFunction) -> (usize, usize) {
    for (block_index, block) in function.blocks.iter().enumerate() {
        for (instruction_index, instruction) in block.instructions.iter().enumerate() {
            if let InstructionKind::Call {
                target: CallTarget::StringLen,
                ..
            } = &instruction.kind
            {
                return (block_index, instruction_index);
            }
        }
    }
    panic!("live string_len call present");
}

fn ok_bypass_block(function: &MirFunction) -> usize {
    for block in &function.blocks {
        if let TerminatorKind::EnumDispatch { edges, .. } = &block.terminator.kind {
            return edges
                .iter()
                .find(|edge| edge.variant_index == 1)
                .expect("err edge present")
                .target
                .index();
        }
    }
    panic!("dispatch present");
}

fn move_live_string_len_to_bypass(mir: &mut MirModule, forged_span: SourceSpan) {
    let function = function_mut(mir, "f");
    let bypass = ok_bypass_block(function);
    let (live_block, live_index) = live_string_len_call(function);
    let mut instruction = function.blocks[live_block].instructions.remove(live_index);
    instruction.span = forged_span;
    function.blocks[bypass].instructions.push(instruction);
}

#[test]
fn observation_live_valid_control_verifies() {
    let (mir, facts) = lower_factored(LIVE_SOURCE);
    verify_module(&mir).expect("structurally verifies without facts");
    verify_facts(&mir, &facts).expect("verifies with observation facts");
}

#[test]
fn observation_live_bypass_with_capture_span_is_rejected() {
    let (mut mir, facts) = lower_factored(LIVE_SOURCE);
    // Forge the moved live call's span to the eager capture's
    // call span, which span-based exclusions used to exempt.
    let capture_span = {
        let function = function_mut(&mut mir, "f");
        let (block_index, instruction_index) = first_length_call(function);
        function.blocks[block_index].instructions[instruction_index].span
    };
    move_live_string_len_to_bypass(&mut mir, capture_span);
    expect_rejected(&mir, &facts, "observation clause");
}

#[test]
fn observation_live_bypass_with_outside_span_is_rejected() {
    let (mut mir, facts) = lower_factored(LIVE_SOURCE);
    let function_span = function_mut(&mut mir, "f").span;
    move_live_string_len_to_bypass(&mut mir, function_span);
    expect_rejected(&mir, &facts, "observation clause");
}

#[test]
fn observation_live_observation_deletion_is_rejected() {
    let (mut mir, facts) = lower_factored(LIVE_SOURCE);
    let function = function_mut(&mut mir, "f");
    let (block_index, instruction_index) = live_string_len_call(function);
    let instruction = &mut function.blocks[block_index].instructions[instruction_index];
    let InstructionKind::Call { dest, .. } = instruction.kind else {
        panic!("live call");
    };
    instruction.kind = InstructionKind::Const {
        dest: dest.expect("live call destination"),
        value: yom_types::ConstValue::Int(3),
    };
    expect_rejected(&mir, &facts, "observation clause");
}

#[test]
fn observation_capture_ambiguous_alias_before_push_is_rejected() {
    let (mut mir, facts) = lower_factored(CAPTURE_SOURCE);
    let function = function_mut(&mut mir, "g");
    let (call_block, call_index, copy_index, _capture) = capture_call_and_copy(function);
    let param = function.params[0];
    let other = function.params[1];
    let old_span = function.blocks[call_block].instructions[copy_index].span;
    // Forge an ambiguous alias of the entry buffer (two
    // definitions of `other`) and push through it before the
    // capture, all under forged entry spans. Pure entry work
    // never pushes, so this is rejected outright.
    for offset in 0..2 {
        function.blocks[call_block].instructions.insert(
            call_index + offset,
            Instruction {
                kind: InstructionKind::Clone {
                    dest: other,
                    source: Operand::Local(param),
                },
                span: old_span,
            },
        );
    }
    function.blocks[call_block].instructions.insert(
        call_index + 2,
        Instruction {
            kind: InstructionKind::Call {
                dest: None,
                target: CallTarget::BufferPush,
                args: vec![
                    Operand::Local(other),
                    Operand::Const(yom_types::ConstValue::Int(65)),
                ],
            },
            span: old_span,
        },
    );
    expect_rejected(&mir, &facts, "observation capture");
}

#[test]
fn observation_capture_entry_invariants_helpers_and_aggregate_verify() {
    // Legitimate pure entry work before the captures: a
    // parameter invariant using a length observation and a
    // checked helper, a precondition applying the helper to a
    // length, and aggregate construction (stores into a proven
    // fresh temporary) inside a precondition.
    let source = concat!(
        "fn positive(n: int) -> bool:\n",
        "    return n > 0\n",
        "struct Holder:\n",
        "    text: string\n",
        "    n: int\n",
        "    invariant string_len(self.text) >= 0 and positive(self.n)\n",
        "fn g(p: Holder, mut b: buffer) -> int:\n",
        "    requires positive(buffer_len(b))\n",
        "    requires Holder { text: \"ab\", n: 1 }.n == 1\n",
        "    ensures old(string_len(p.text)) == 2\n",
        "    ensures old(buffer_len(b)) == 2\n",
        "    buffer_push(b, 65)\n",
        "    return 2\n",
    );
    let (mir, facts) = lower_factored(source);
    verify_module(&mir).expect("structurally verifies without facts");
    verify_facts(&mir, &facts).expect("verifies with observation facts");
}

#[test]
fn observation_live_observation_duplication_is_rejected() {
    let (mut mir, facts) = lower_factored(LIVE_SOURCE);
    let function = function_mut(&mut mir, "f");
    let (block_index, instruction_index) = live_string_len_call(function);
    let duplicate = function.blocks[block_index].instructions[instruction_index].clone();
    function.blocks[block_index]
        .instructions
        .insert(instruction_index + 1, duplicate);
    expect_rejected(&mir, &facts, "observation clause");
}

const LOOP_SOURCE: &str = concat!(
    "fn g(mut b: buffer) -> int:\n",
    "    ensures old(buffer_len(b)) == 2\n",
    "    ensures buffer_len(b) == 3\n",
    "    var i = 0\n",
    "    while i < 1:\n",
    "        buffer_push(b, 65)\n",
    "        i += 1\n",
    "    return 3\n",
);

fn terminator_targets(kind: &TerminatorKind) -> Vec<usize> {
    match kind {
        TerminatorKind::Goto { target } => vec![target.index()],
        TerminatorKind::Branch {
            then_block,
            else_block,
            ..
        } => vec![then_block.index(), else_block.index()],
        TerminatorKind::EnumDispatch { edges, .. } => {
            edges.iter().map(|edge| edge.target.index()).collect()
        }
        TerminatorKind::Return { .. }
        | TerminatorKind::Trap { .. }
        | TerminatorKind::ContractTrap { .. } => Vec::new(),
    }
}

fn while_header_block(function: &MirFunction) -> usize {
    for (source_index, block) in function.blocks.iter().enumerate() {
        for target in terminator_targets(&block.terminator.kind) {
            if target < source_index {
                return target;
            }
        }
    }
    panic!("while header present");
}

#[test]
fn observation_capture_before_valid_loop_verifies() {
    let (mir, facts) = lower_factored(LOOP_SOURCE);
    verify_module(&mir).expect("structurally verifies without facts");
    verify_facts(&mir, &facts).expect("verifies with observation facts");
}

#[test]
fn observation_capture_moved_into_while_header_is_rejected() {
    let (mut mir, facts) = lower_factored(LOOP_SOURCE);
    let function = function_mut(&mut mir, "g");
    let (call_block, call_index, copy_index, _capture) = capture_call_and_copy(function);
    let header = while_header_block(function);
    assert_ne!(
        header, call_block,
        "header is downstream of the entry block"
    );
    let copy_instruction = function.blocks[call_block].instructions.remove(copy_index);
    let call_instruction = function.blocks[call_block].instructions.remove(call_index);
    // Move the intact pair into the mutating loop header: it
    // would observe post-push state on later iterations.
    function.blocks[header]
        .instructions
        .insert(0, call_instruction);
    function.blocks[header]
        .instructions
        .insert(1, copy_instruction);
    expect_rejected(&mir, &facts, "observation capture");
}

fn fresh_int_local(function: &mut MirFunction) -> LocalId {
    let local = LocalId::from_index(function.locals.len());
    function.locals.push(yom_mir::MirLocal {
        ty: yom_types::Type::int(),
        name: "decoy".to_owned(),
        span: None,
        mutable: false,
        is_param: false,
        is_borrowed: false,
        param_mode: ParamMode::Read,
    });
    local
}

fn rewire_local_uses_to_const(function: &mut MirFunction, local: LocalId, value: i64) {
    for block in &mut function.blocks {
        for instruction in &mut block.instructions {
            match &mut instruction.kind {
                InstructionKind::Binary { lhs, rhs, .. } => {
                    if matches!(lhs, Operand::Local(found) if *found == local) {
                        *lhs = Operand::Const(yom_types::ConstValue::Int(value));
                    }
                    if matches!(rhs, Operand::Local(found) if *found == local) {
                        *rhs = Operand::Const(yom_types::ConstValue::Int(value));
                    }
                }
                InstructionKind::Copy { source, .. } => {
                    if matches!(source, Operand::Local(found) if *found == local) {
                        *source = Operand::Const(yom_types::ConstValue::Int(value));
                    }
                }
                _ => {}
            }
        }
    }
}

#[test]
fn observation_capture_constant_predicate_body_decoy_is_rejected() {
    let (mut mir, facts) = lower_factored(CAPTURE_SOURCE);
    let function = function_mut(&mut mir, "g");
    let (call_block, _call_index, _copy_index, capture) = capture_call_and_copy(function);
    rewire_local_uses_to_const(function, capture, 2);
    // A reachable decoy copy of the capture in the body (after
    // the push) must not satisfy the dependency obligation.
    let decoy = fresh_int_local(function);
    let push_index = function.blocks[call_block]
        .instructions
        .iter()
        .position(|instruction| {
            matches!(
                &instruction.kind,
                InstructionKind::Call {
                    target: CallTarget::BufferPush,
                    ..
                }
            )
        })
        .expect("body buffer_push in the capture block");
    let span = function.blocks[call_block].instructions[push_index].span;
    function.blocks[call_block].instructions.insert(
        push_index + 1,
        Instruction {
            kind: InstructionKind::Copy {
                dest: decoy,
                source: Operand::Local(capture),
            },
            span,
        },
    );
    expect_rejected(&mir, &facts, "observation capture");
}

#[test]
fn observation_capture_constant_predicate_exit_decoy_is_rejected() {
    let (mut mir, facts) = lower_factored(CAPTURE_SOURCE);
    let function = function_mut(&mut mir, "g");
    let (_call_block, _call_index, _copy_index, capture) = capture_call_and_copy(function);
    rewire_local_uses_to_const(function, capture, 2);
    // Decoy copy at the head of the shared exit predicate
    // block (the trap's branch predecessor).
    let mut trap_block = None;
    for (index, block) in function.blocks.iter().enumerate() {
        if matches!(
            &block.terminator.kind,
            TerminatorKind::Trap {
                kind: TrapKind::PostconditionFailed,
            } | TerminatorKind::ContractTrap {
                kind: TrapKind::PostconditionFailed,
                ..
            }
        ) {
            trap_block = Some(index);
            break;
        }
    }
    let trap_block = trap_block.expect("postcondition trap present");
    let mut predicate_block = None;
    for (index, block) in function.blocks.iter().enumerate() {
        if terminator_targets(&block.terminator.kind).contains(&trap_block) {
            predicate_block = Some(index);
            break;
        }
    }
    let predicate_block = predicate_block.expect("trap predecessor present");
    let decoy = fresh_int_local(function);
    let span = function.span;
    function.blocks[predicate_block].instructions.insert(
        0,
        Instruction {
            kind: InstructionKind::Copy {
                dest: decoy,
                source: Operand::Local(capture),
            },
            span,
        },
    );
    expect_rejected(&mir, &facts, "observation capture");
}

#[test]
fn observation_live_dead_result_is_rejected() {
    let (mut mir, facts) = lower_factored(LIVE_SOURCE);
    let function = function_mut(&mut mir, "f");
    let (block_index, instruction_index) = live_string_len_call(function);
    let InstructionKind::Call { dest, .. } =
        function.blocks[block_index].instructions[instruction_index].kind
    else {
        panic!("live call");
    };
    let live_dest = dest.expect("live call destination");
    // The live call still runs under the selected edge, but
    // the predicate no longer observes its result.
    rewire_local_uses_to_const(function, live_dest, 3);
    expect_rejected(&mir, &facts, "observation clause");
}

const COMPUTED_SOURCE: &str = concat!(
    "fn f(buffers: [buffer; 2], s: string, b: buffer) -> Result[int, int]:\n",
    "    ensures Result.Ok: string_len(\"ab\") == 2 and buffer_len(buffers[0]) == 2\n",
    "    ensures Result.Err: buffer_len(b) == 2\n",
    "    return Result.Ok(0)\n",
);

#[test]
fn observation_live_computed_operands_verify() {
    let (mir, facts) = lower_factored(COMPUTED_SOURCE);
    verify_module(&mir).expect("structurally verifies without facts");
    verify_facts(&mir, &facts).expect("verifies with observation facts (computed operands)");
}

#[test]
fn observation_live_literal_retarget_to_parameter_is_rejected() {
    let (mut mir, facts) = lower_factored(COMPUTED_SOURCE);
    let function = function_mut(&mut mir, "f");
    let (block_index, instruction_index) = live_string_len_call(function);
    let InstructionKind::Call { args, .. } =
        &mut function.blocks[block_index].instructions[instruction_index].kind
    else {
        panic!("live call");
    };
    // Same span and target, but the operand is now the `s`
    // parameter (index 1) instead of the literal `"ab"`.
    args[0] = Operand::Local(function.params[1]);
    expect_rejected(&mir, &facts, "observation clause");
}

#[test]
fn observation_capture_body_branch_decoy_is_rejected() {
    let (mut mir, facts) = lower_factored(CAPTURE_SOURCE);
    let function = function_mut(&mut mir, "g");
    let (call_block, _call_index, _copy_index, capture) = capture_call_and_copy(function);
    // Predicate rewired to a constant...
    rewire_local_uses_to_const(function, capture, 2);
    // ...with only a reconverging body branch observing the
    // capture: it reaches the trap through the exit but is not
    // part of the predicate evaluation region.
    let bool_local = LocalId::from_index(function.locals.len());
    function.locals.push(yom_mir::MirLocal {
        ty: yom_types::Type::bool(),
        name: "decoy".to_owned(),
        span: None,
        mutable: false,
        is_param: false,
        is_borrowed: false,
        param_mode: ParamMode::Read,
    });
    let span = function.span;
    let original_target = match &function.blocks[call_block].terminator.kind {
        TerminatorKind::Goto { target } => *target,
        other => panic!("expected goto terminator in capture block, got {other:?}"),
    };
    function.blocks[call_block].instructions.push(Instruction {
        kind: InstructionKind::Binary {
            dest: bool_local,
            op: BinaryOp::Eq,
            operand_ty: yom_types::Type::int(),
            lhs: Operand::Local(capture),
            rhs: Operand::Const(yom_types::ConstValue::Int(2)),
        },
        span,
    });
    let then_block = BlockId::from_index(function.blocks.len());
    let else_block = BlockId::from_index(function.blocks.len() + 1);
    for _ in 0..2 {
        function.blocks.push(BasicBlock {
            instructions: Vec::new(),
            terminator: Terminator {
                kind: TerminatorKind::Goto {
                    target: original_target,
                },
                span,
            },
            span,
        });
    }
    function.blocks[call_block].terminator.kind = TerminatorKind::Branch {
        condition: Operand::Local(bool_local),
        then_block,
        else_block,
    };
    expect_rejected(&mir, &facts, "observation capture");
}

#[test]
fn observation_capture_detail_input_decoy_is_rejected() {
    let (mut mir, facts) = lower_factored(CAPTURE_SOURCE);
    let function = function_mut(&mut mir, "g");
    let (_call_block, _call_index, _copy_index, capture) = capture_call_and_copy(function);
    rewire_local_uses_to_const(function, capture, 2);
    // Forge a contract-detail input snapshot of the capture:
    // diagnostic details are not predicate uses.
    let mut forged = false;
    for block in &mut function.blocks {
        if let TerminatorKind::ContractTrap { inputs, .. } = &mut block.terminator.kind {
            inputs.push(ContractTrapInput {
                label: "old(b)".to_owned(),
                operand: Operand::Local(capture),
                ty: yom_types::Type::int(),
            });
            forged = true;
            break;
        }
    }
    assert!(forged, "detail contract trap present");
    expect_rejected(&mir, &facts, "observation capture");
}

const COMPUTED_INDEX_SOURCE: &str = concat!(
    "fn f(buffers: [buffer; 2], i: int) -> Result[int, int]:\n",
    "    ensures Result.Ok: buffer_len(buffers[i + 1]) == 2\n",
    "    ensures Result.Err: buffer_len(buffers[i]) == 2\n",
    "    return Result.Ok(0)\n",
);

#[test]
fn observation_live_computed_index_verifies() {
    let (mir, facts) = lower_factored(COMPUTED_INDEX_SOURCE);
    verify_module(&mir).expect("structurally verifies without facts");
    verify_facts(&mir, &facts).expect("verifies with observation facts (computed index)");
}

#[test]
fn observation_live_computed_index_retarget_is_rejected() {
    let (mut mir, facts) = lower_factored(COMPUTED_INDEX_SOURCE);
    let function = function_mut(&mut mir, "f");
    let index_param = function.params[1];
    // The Ok clause's live BufferLen is the first BufferLen
    // call; retarget its index load from `i + 1` to plain `i`
    // at unchanged span and target.
    let (call_block, call_index) = {
        let mut found = None;
        for (bi, block) in function.blocks.iter().enumerate() {
            for (ii, instruction) in block.instructions.iter().enumerate() {
                if matches!(
                    &instruction.kind,
                    InstructionKind::Call {
                        target: CallTarget::BufferLen,
                        ..
                    }
                ) {
                    found = Some((bi, ii));
                    break;
                }
            }
            if found.is_some() {
                break;
            }
        }
        found.expect("live buffer_len call present")
    };
    let InstructionKind::Call { args, .. } =
        &function.blocks[call_block].instructions[call_index].kind
    else {
        panic!("live call");
    };
    let Operand::Local(index_temp) = args[0] else {
        panic!("index load temp operand");
    };
    let mut retargeted = false;
    for block in &mut function.blocks {
        for instruction in &mut block.instructions {
            if let InstructionKind::IndexLoad { dest, index, .. } = &mut instruction.kind
                && *dest == index_temp
            {
                *index = Operand::Local(index_param);
                retargeted = true;
            }
        }
    }
    assert!(retargeted, "index load present");
    expect_rejected(&mir, &facts, "observation clause");
}

fn first_trap_block(function: &MirFunction) -> usize {
    for (index, block) in function.blocks.iter().enumerate() {
        if matches!(
            &block.terminator.kind,
            TerminatorKind::Trap {
                kind: TrapKind::PostconditionFailed,
            } | TerminatorKind::ContractTrap {
                kind: TrapKind::PostconditionFailed,
                ..
            }
        ) {
            return index;
        }
    }
    panic!("postcondition trap present");
}

fn fresh_local(function: &mut MirFunction, ty: yom_types::Type, name: &str) -> LocalId {
    let local = LocalId::from_index(function.locals.len());
    function.locals.push(yom_mir::MirLocal {
        ty,
        name: name.to_owned(),
        span: None,
        mutable: false,
        is_param: false,
        is_borrowed: false,
        param_mode: ParamMode::Read,
    });
    local
}

#[test]
fn observation_capture_fake_sibling_trap_is_rejected() {
    let (mut mir, facts) = lower_factored(CAPTURE_SOURCE);
    let function = function_mut(&mut mir, "g");
    let (_call_block, _call_index, _copy_index, capture) = capture_call_and_copy(function);
    // Real predicate replaced with a constant...
    rewire_local_uses_to_const(function, capture, 2);
    // ...plus a fake sibling trap at the same span (cloned
    // terminator) fed by a fresh branch on the capture.
    let trap_index = first_trap_block(function);
    let fake_trap = function.blocks[trap_index].clone();
    let fake_index = function.blocks.len();
    function.blocks.push(fake_trap);
    let bool_local = fresh_local(function, yom_types::Type::bool(), "decoy");
    let span = function.span;
    function.blocks.push(BasicBlock {
        instructions: vec![Instruction {
            kind: InstructionKind::Binary {
                dest: bool_local,
                op: BinaryOp::Eq,
                operand_ty: yom_types::Type::int(),
                lhs: Operand::Local(capture),
                rhs: Operand::Const(yom_types::ConstValue::Int(2)),
            },
            span,
        }],
        terminator: Terminator {
            kind: TerminatorKind::Branch {
                condition: Operand::Local(bool_local),
                then_block: BlockId::from_index(fake_index),
                else_block: BlockId::from_index(fake_index),
            },
            span,
        },
        span,
    });
    expect_rejected(&mir, &facts, "observation capture");
}

const LOGICAL_SOURCE: &str = concat!(
    "fn g(mut b: buffer) -> int:\n",
    "    ensures old(buffer_len(b)) == 2 and buffer_len(b) == 3\n",
    "    buffer_push(b, 65)\n",
    "    return 3\n",
);

const OR_SOURCE: &str = concat!(
    "fn g(mut b: buffer) -> int:\n",
    "    ensures old(buffer_len(b)) == 99 or buffer_len(b) == 3\n",
    "    buffer_push(b, 65)\n",
    "    return 3\n",
);

#[test]
fn observation_capture_logical_short_circuit_verifies() {
    for source in [LOGICAL_SOURCE, OR_SOURCE] {
        let (mir, facts) = lower_factored(source);
        verify_module(&mir).expect("structurally verifies without facts");
        verify_facts(&mir, &facts).expect("verifies with observation facts (short circuit)");
    }
}

#[test]
fn observation_capture_logical_body_branch_decoy_is_rejected() {
    let (mut mir, facts) = lower_factored(LOGICAL_SOURCE);
    let function = function_mut(&mut mir, "g");
    let (call_block, _call_index, _copy_index, capture) = capture_call_and_copy(function);
    // Left operand of the logical predicate replaced with a
    // constant; only a reconverging body branch still reads
    // the capture.
    rewire_local_uses_to_const(function, capture, 2);
    let bool_local = fresh_local(function, yom_types::Type::bool(), "decoy");
    let span = function.span;
    let original_target = match &function.blocks[call_block].terminator.kind {
        TerminatorKind::Goto { target } => *target,
        other => panic!("expected goto terminator in capture block, got {other:?}"),
    };
    function.blocks[call_block].instructions.push(Instruction {
        kind: InstructionKind::Binary {
            dest: bool_local,
            op: BinaryOp::Eq,
            operand_ty: yom_types::Type::int(),
            lhs: Operand::Local(capture),
            rhs: Operand::Const(yom_types::ConstValue::Int(2)),
        },
        span,
    });
    let then_block = BlockId::from_index(function.blocks.len());
    let else_block = BlockId::from_index(function.blocks.len() + 1);
    for _ in 0..2 {
        function.blocks.push(BasicBlock {
            instructions: Vec::new(),
            terminator: Terminator {
                kind: TerminatorKind::Goto {
                    target: original_target,
                },
                span,
            },
            span,
        });
    }
    function.blocks[call_block].terminator.kind = TerminatorKind::Branch {
        condition: Operand::Local(bool_local),
        then_block,
        else_block,
    };
    expect_rejected(&mir, &facts, "observation capture");
}

const ARR_SOURCE: &str = concat!(
    "fn g(arr: [int; 2], mut b: buffer) -> int:\n",
    "    ensures old(buffer_len(b)) == arr[0]\n",
    "    return 0\n",
);

#[test]
fn observation_capture_wrong_index_store_decoy_is_rejected() {
    let (mut mir, facts) = lower_factored(ARR_SOURCE);
    let function = function_mut(&mut mir, "g");
    let (call_block, _call_index, copy_index, capture) = capture_call_and_copy(function);
    rewire_local_uses_to_const(function, capture, 0);
    let arr = function.params[0];
    let span = function.span;
    // Store the capture into arr[1] (predicate reads arr[0])
    // in the body, after the capture copy.
    function.blocks[call_block].instructions.insert(
        copy_index + 1,
        Instruction {
            kind: InstructionKind::IndexStore {
                object: arr,
                index: Operand::Const(yom_types::ConstValue::Int(1)),
                length: 2,
                value: Operand::Local(capture),
            },
            span,
        },
    );
    expect_rejected(&mir, &facts, "observation capture");
}

const FIELD_OVERWRITE_SOURCE: &str = concat!(
    "struct Holder:\n",
    "    text: string\n",
    "    n: int\n",
    "fn g(mut p: Holder, mut b: buffer) -> int:\n",
    "    ensures old(buffer_len(b)) == p.n\n",
    "    return 0\n",
);

#[test]
fn observation_capture_overwritten_field_store_decoy_is_rejected() {
    let (mut mir, facts) = lower_factored(FIELD_OVERWRITE_SOURCE);
    let holder = mir
        .structs
        .iter()
        .find(|structure| structure.name == "Holder")
        .expect("holder struct present")
        .symbol;
    let function = function_mut(&mut mir, "g");
    let (call_block, _call_index, copy_index, capture) = capture_call_and_copy(function);
    let param = function.params[0];
    rewire_local_uses_to_const(function, capture, 0);
    let span = function.span;
    // p.n = capture, then overwritten with a constant, both
    // before the exit predicate reads p.n.
    function.blocks[call_block].instructions.insert(
        copy_index + 1,
        Instruction {
            kind: InstructionKind::FieldStore {
                object: param,
                struct_symbol: holder,
                field_index: 1,
                value: Operand::Local(capture),
            },
            span,
        },
    );
    function.blocks[call_block].instructions.insert(
        copy_index + 2,
        Instruction {
            kind: InstructionKind::FieldStore {
                object: param,
                struct_symbol: holder,
                field_index: 1,
                value: Operand::Const(yom_types::ConstValue::Int(7)),
            },
            span,
        },
    );
    expect_rejected(&mir, &facts, "observation capture");
}

const ROUNDTRIP_SOURCE: &str = concat!(
    "struct Holder:\n",
    "    x: int\n",
    "fn g(mut b: buffer) -> int:\n",
    "    ensures Holder { x: old(buffer_len(b)) }.x == 2\n",
    "    return 0\n",
);

#[test]
fn observation_capture_aggregate_roundtrip_verifies() {
    let (mir, facts) = lower_factored(ROUNDTRIP_SOURCE);
    verify_module(&mir).expect("structurally verifies without facts");
    verify_facts(&mir, &facts).expect("verifies with observation facts (aggregate roundtrip)");
}

const STALE_INDEX_SOURCE: &str = concat!(
    "fn f(buffers: [buffer; 2], mut i: int) -> Result[int, int]:\n",
    "    ensures Result.Ok: buffer_len(buffers[i]) == 2\n",
    "    ensures Result.Err: buffer_len(buffers[i]) == 2\n",
    "    i = 0\n",
    "    return Result.Ok(0)\n",
);

#[test]
fn observation_live_stale_entry_index_copy_is_rejected() {
    let (mut mir, facts) = lower_factored(STALE_INDEX_SOURCE);
    let function = function_mut(&mut mir, "f");
    let index_param = function.params[1];
    // Snapshot the index at entry (block 0), before the body
    // overwrites `i`, and use the snapshot at the exit load.
    let snapshot = fresh_local(function, yom_types::Type::int(), "snapshot");
    let span = function.span;
    function.blocks[0].instructions.insert(
        0,
        Instruction {
            kind: InstructionKind::Copy {
                dest: snapshot,
                source: Operand::Local(index_param),
            },
            span,
        },
    );
    let mut retargeted = false;
    for block in &mut function.blocks {
        for instruction in &mut block.instructions {
            if let InstructionKind::IndexLoad { index, .. } = &mut instruction.kind {
                *index = Operand::Local(snapshot);
                retargeted = true;
                break;
            }
        }
        if retargeted {
            break;
        }
    }
    assert!(retargeted, "first index load present");
    expect_rejected(&mir, &facts, "observation clause");
}

const ARRAY_SOURCE: &str = concat!(
    "fn f(buffers: [buffer; 2]) -> Result[int, int]:\n",
    "    ensures Result.Ok: string_len([\"abc\", \"d\"][0]) == 3 and buffer_len(buffers[[7; 2][1]]) == 2\n",
    "    ensures Result.Err: string_len(\"x\") == 1\n",
    "    return Result.Ok(0)\n",
);

fn nth_array_alloc(function: &MirFunction, nth: usize) -> LocalId {
    let mut seen = 0usize;
    for block in &function.blocks {
        for instruction in &block.instructions {
            if let InstructionKind::ArrayAlloc { dest, .. } = &instruction.kind {
                if seen == nth {
                    return *dest;
                }
                seen += 1;
            }
        }
    }
    panic!("array alloc {nth} present");
}

fn index_stores_into(function: &MirFunction, alloc: LocalId) -> Vec<(usize, usize)> {
    let mut positions = Vec::new();
    for (bi, block) in function.blocks.iter().enumerate() {
        for (ii, instruction) in block.instructions.iter().enumerate() {
            if matches!(
                &instruction.kind,
                InstructionKind::IndexStore { object, .. } if *object == alloc
            ) {
                positions.push((bi, ii));
            }
        }
    }
    positions
}

#[test]
fn observation_live_array_constructions_verify() {
    let (mir, facts) = lower_factored(ARRAY_SOURCE);
    verify_module(&mir).expect("structurally verifies without facts");
    verify_facts(&mir, &facts).expect("verifies with observation facts (array constructions)");
}

#[test]
fn observation_live_array_swapped_store_indices_is_rejected() {
    let (mut mir, facts) = lower_factored(ARRAY_SOURCE);
    let function = function_mut(&mut mir, "f");
    let alloc = nth_array_alloc(function, 0);
    let stores = index_stores_into(function, alloc);
    assert_eq!(stores.len(), 2, "literal stores present: {stores:?}");
    let (first_block, first_index) = stores[0];
    let (second_block, second_index) = stores[1];
    let first_value = match &function.blocks[first_block].instructions[first_index].kind {
        InstructionKind::IndexStore { value, .. } => value.clone(),
        other => panic!("index store expected, got {other:?}"),
    };
    let second_value = match &function.blocks[second_block].instructions[second_index].kind {
        InstructionKind::IndexStore { value, .. } => value.clone(),
        other => panic!("index store expected, got {other:?}"),
    };
    for (block_index, instruction_index, value) in [
        (first_block, first_index, second_value),
        (second_block, second_index, first_value),
    ] {
        if let InstructionKind::IndexStore { value: slot, .. } =
            &mut function.blocks[block_index].instructions[instruction_index].kind
        {
            *slot = value;
        }
    }
    expect_rejected(&mir, &facts, "observation clause");
}

#[test]
fn observation_live_repeat_missing_store_is_rejected() {
    let (mut mir, facts) = lower_factored(ARRAY_SOURCE);
    let function = function_mut(&mut mir, "f");
    let alloc = nth_array_alloc(function, 1);
    let stores = index_stores_into(function, alloc);
    assert_eq!(stores.len(), 2, "repeat stores present: {stores:?}");
    let (block_index, instruction_index) = stores[1];
    function.blocks[block_index]
        .instructions
        .remove(instruction_index);
    expect_rejected(&mir, &facts, "observation clause");
}

#[test]
fn observation_live_repeat_duplicate_store_is_rejected() {
    let (mut mir, facts) = lower_factored(ARRAY_SOURCE);
    let function = function_mut(&mut mir, "f");
    let alloc = nth_array_alloc(function, 1);
    let stores = index_stores_into(function, alloc);
    assert_eq!(stores.len(), 2, "repeat stores present: {stores:?}");
    let (block_index, instruction_index) = stores[0];
    let duplicate = function.blocks[block_index].instructions[instruction_index].clone();
    function.blocks[block_index]
        .instructions
        .insert(instruction_index + 1, duplicate);
    expect_rejected(&mir, &facts, "observation clause");
}

#[test]
fn observation_live_wrong_load_length_is_rejected() {
    let (mut mir, facts) = lower_factored(ARRAY_SOURCE);
    let function = function_mut(&mut mir, "f");
    let mut retargeted = false;
    for block in &mut function.blocks {
        for instruction in &mut block.instructions {
            if let InstructionKind::IndexLoad { length, .. } = &mut instruction.kind {
                *length = 3;
                retargeted = true;
                break;
            }
        }
        if retargeted {
            break;
        }
    }
    assert!(retargeted, "index load present");
    expect_rejected(&mir, &facts, "observation clause");
}

#[test]
fn observation_live_index_retarget_is_rejected() {
    let (mut mir, facts) = lower_factored(COMPUTED_SOURCE);
    let function = function_mut(&mut mir, "f");
    // The Ok clause's live BufferLen over buffers[0] is the
    // first BufferLen call; retarget its index load to element 1.
    let (call_block, call_index) = {
        let mut found = None;
        for (bi, block) in function.blocks.iter().enumerate() {
            for (ii, instruction) in block.instructions.iter().enumerate() {
                if matches!(
                    &instruction.kind,
                    InstructionKind::Call {
                        target: CallTarget::BufferLen,
                        ..
                    }
                ) {
                    found = Some((bi, ii));
                    break;
                }
            }
            if found.is_some() {
                break;
            }
        }
        found.expect("live buffer_len call present")
    };
    let InstructionKind::Call { args, .. } =
        &function.blocks[call_block].instructions[call_index].kind
    else {
        panic!("live call");
    };
    let Operand::Local(index_temp) = args[0] else {
        panic!("index load temp operand");
    };
    let mut retargeted = false;
    for block in &mut function.blocks {
        for instruction in &mut block.instructions {
            if let InstructionKind::IndexLoad { dest, index, .. } = &mut instruction.kind
                && *dest == index_temp
            {
                *index = Operand::Const(yom_types::ConstValue::Int(1));
                retargeted = true;
            }
        }
    }
    assert!(retargeted, "index load present");
    expect_rejected(&mir, &facts, "observation clause");
}

const MUTATED_FIELD_SOURCE: &str = concat!(
    "struct Holder:\n",
    "    text: string\n",
    "    n: int\n",
    "fn f(mut p: Holder) -> Result[int, int]:\n",
    "    ensures Result.Ok: string_len(p.text) == 2\n",
    "    ensures Result.Err: string_len(p.text) == 0\n",
    "    p.text = \"ab\"\n",
    "    return Result.Ok(0)\n",
);

#[test]
fn observation_live_field_after_body_mutation_verifies() {
    // The exit load reads the current field (written in the
    // body): the chain walker must not traverse body stores
    // into the parameter.
    let (mir, facts) = lower_factored(MUTATED_FIELD_SOURCE);
    verify_module(&mir).expect("structurally verifies without facts");
    verify_facts(&mir, &facts).expect("verifies with observation facts (mutated field)");
}

const MUTATED_ARRAY_SOURCE: &str = concat!(
    "fn f(mut arr: [string; 2]) -> Result[int, int]:\n",
    "    ensures Result.Ok: string_len(arr[0]) == 2\n",
    "    ensures Result.Err: string_len(arr[0]) == 0\n",
    "    arr[0] = \"ab\"\n",
    "    return Result.Ok(0)\n",
);

#[test]
fn observation_live_element_after_body_mutation_verifies() {
    let (mir, facts) = lower_factored(MUTATED_ARRAY_SOURCE);
    verify_module(&mir).expect("structurally verifies without facts");
    verify_facts(&mir, &facts).expect("verifies with observation facts (mutated element)");
}

const DYNARR_SOURCE: &str = concat!(
    "fn g(i: int, mut b: buffer) -> int:\n",
    "    ensures [old(buffer_len(b)), 0][i] == 2\n",
    "    return 0\n",
);

#[test]
fn observation_capture_dynamic_index_aggregate_verifies() {
    let (mir, facts) = lower_factored(DYNARR_SOURCE);
    verify_module(&mir).expect("structurally verifies without facts");
    verify_facts(&mir, &facts).expect("verifies with observation facts (dynamic index)");
}

#[test]
fn observation_capture_fresh_struct_overwrite_is_rejected() {
    let (mut mir, facts) = lower_factored(ROUNDTRIP_SOURCE);
    let function = function_mut(&mut mir, "g");
    // Find the fresh struct temp and its initializing store,
    // then overwrite its captured field with a constant before
    // the predicate load.
    let mut found: Option<(usize, usize, LocalId, yom_resolve::SymbolId)> = None;
    'scan: for (bi, block) in function.blocks.iter().enumerate() {
        for (ii, instruction) in block.instructions.iter().enumerate() {
            if let InstructionKind::StructAlloc { dest, .. } = &instruction.kind {
                for (jj, later) in block.instructions.iter().enumerate().skip(ii + 1) {
                    if let InstructionKind::FieldStore {
                        object,
                        struct_symbol,
                        ..
                    } = &later.kind
                        && *object == *dest
                    {
                        found = Some((bi, jj, *dest, *struct_symbol));
                        break 'scan;
                    }
                }
            }
        }
    }
    let (block_index, store_index, alloc, symbol) = found.expect("fresh struct store present");
    let span = function.blocks[block_index].instructions[store_index].span;
    function.blocks[block_index].instructions.insert(
        store_index + 1,
        Instruction {
            kind: InstructionKind::FieldStore {
                object: alloc,
                struct_symbol: symbol,
                field_index: 0,
                value: Operand::Const(yom_types::ConstValue::Int(7)),
            },
            span,
        },
    );
    expect_rejected(&mir, &facts, "observation capture");
}

const LIVE_AGG_SOURCE: &str = concat!(
    "struct Holder:\n",
    "    text: string\n",
    "fn f() -> Result[int, int]:\n",
    "    ensures Result.Ok: string_len(Holder { text: \"ab\" }.text) == 2\n",
    "    ensures Result.Err: string_len(\"x\") == 1\n",
    "    return Result.Ok(0)\n",
);

#[test]
fn observation_live_aggregate_overwrite_is_rejected() {
    let (valid_mir, valid_facts) = lower_factored(LIVE_AGG_SOURCE);
    verify_facts(&valid_mir, &valid_facts).expect("valid aggregate control verifies");

    let (mut mir, facts) = lower_factored(LIVE_AGG_SOURCE);
    let function = function_mut(&mut mir, "f");
    // Overwrite the fresh Holder's text field with the "x"
    // string temp (from the Err clause) before the load.
    let mut x_temp = None;
    for block in &function.blocks {
        for instruction in &block.instructions {
            if let InstructionKind::MakeString { dest, value } = &instruction.kind
                && value == "x"
            {
                x_temp = Some(*dest);
            }
        }
    }
    let x_temp = x_temp.expect("x string temp present");
    let mut found: Option<(usize, usize, LocalId, yom_resolve::SymbolId)> = None;
    'scan: for (bi, block) in function.blocks.iter().enumerate() {
        for (ii, instruction) in block.instructions.iter().enumerate() {
            if let InstructionKind::StructAlloc { dest, .. } = &instruction.kind {
                for (jj, later) in block.instructions.iter().enumerate().skip(ii + 1) {
                    if let InstructionKind::FieldStore {
                        object,
                        struct_symbol,
                        ..
                    } = &later.kind
                        && *object == *dest
                    {
                        found = Some((bi, jj, *dest, *struct_symbol));
                        break 'scan;
                    }
                }
            }
        }
    }
    let (block_index, store_index, alloc, symbol) = found.expect("fresh struct store present");
    let span = function.blocks[block_index].instructions[store_index].span;
    function.blocks[block_index].instructions.insert(
        store_index + 1,
        Instruction {
            kind: InstructionKind::FieldStore {
                object: alloc,
                struct_symbol: symbol,
                field_index: 0,
                value: Operand::Local(x_temp),
            },
            span,
        },
    );
    expect_rejected(&mir, &facts, "observation clause");
}

#[test]
fn observation_capture_fresh_array_overwrite_is_rejected() {
    let (mut mir, facts) = lower_factored(DYNARR_SOURCE);
    let function = function_mut(&mut mir, "g");
    // Overwrite element 0 (the capture) of the fresh array
    // with a constant before the dynamic-index load.
    let mut found: Option<(usize, usize, LocalId)> = None;
    'scan: for (bi, block) in function.blocks.iter().enumerate() {
        for (ii, instruction) in block.instructions.iter().enumerate() {
            if let InstructionKind::ArrayAlloc { dest, .. } = &instruction.kind {
                for (jj, later) in block.instructions.iter().enumerate().skip(ii + 1) {
                    if let InstructionKind::IndexStore {
                        object,
                        index: Operand::Const(yom_types::ConstValue::Int(0)),
                        ..
                    } = &later.kind
                        && *object == *dest
                    {
                        found = Some((bi, jj, *dest));
                        break 'scan;
                    }
                }
            }
        }
    }
    let (block_index, store_index, alloc) = found.expect("fresh array store present");
    let span = function.blocks[block_index].instructions[store_index].span;
    function.blocks[block_index].instructions.insert(
        store_index + 1,
        Instruction {
            kind: InstructionKind::IndexStore {
                object: alloc,
                index: Operand::Const(yom_types::ConstValue::Int(0)),
                length: 2,
                value: Operand::Const(yom_types::ConstValue::Int(7)),
            },
            span,
        },
    );
    expect_rejected(&mir, &facts, "observation capture");
}
