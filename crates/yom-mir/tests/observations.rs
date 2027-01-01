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
    AggregateFacts, CollectionFacts, InstructionKind, MirFunction, MirModule, ObservationFacts,
    Operand, SignatureFacts, TerminatorKind, verify_module, verify_module_with_observation_facts,
};
use yom_parser::parse;
use yom_resolve::resolve_module;
use yom_source::{SourceFile, SourceId};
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
    assert!(
        checked.diagnostics.is_empty(),
        "{:?}",
        checked.diagnostics
    );
    let mut hir =
        yom_hir::lower_module(&parsed.module, &resolved.resolution, &checked.info)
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
