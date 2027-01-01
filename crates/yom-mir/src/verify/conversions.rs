//! Recheck every instruction, independently of flow reachability and spelling.

use super::{AggregateFacts, InstructionKind, MirFunction, MirModule, Type, Verifier};
use yom_types::ConversionMode;

pub(super) fn verify(module: &MirModule, facts: &AggregateFacts, verifier: &mut Verifier) {
    let bodies = module
        .functions
        .iter()
        .chain(module.tests.iter().map(|t| &t.function));
    for (body, function) in bodies.enumerate() {
        for (block, bb) in function.blocks.iter().enumerate() {
            for (index, instruction) in bb.instructions.iter().enumerate() {
                if let Err(reason) = check(function, facts, &instruction.kind) {
                    verifier.error_spanless(format!("conversion {body}:{block}:{index}: {reason}"));
                }
            }
        }
    }
}

fn check(
    function: &MirFunction,
    facts: &AggregateFacts,
    kind: &InstructionKind,
) -> Result<(), &'static str> {
    let InstructionKind::Convert {
        source,
        destination,
        mode,
        operand,
        dest,
    } = kind
    else {
        return Ok(());
    };
    let input = function
        .locals
        .get(operand.index())
        .ok_or("invalid local")?;
    let output = function.locals.get(dest.index()).ok_or("invalid local")?;
    if operand == dest {
        return Err("invalid local");
    }
    let (lo, hi) = source.integer_range().ok_or("noninteger pair")?;
    let (min, max) = destination.integer_range().ok_or("noninteger pair")?;
    if input.ty != Type::Primitive(*source) {
        return Err("source type");
    }
    if (min <= lo && hi <= max) != (*mode == ConversionMode::Total) {
        return Err("mode");
    }
    let mut expected = Type::Primitive(*destination);
    if *mode == ConversionMode::Checked {
        let error = facts.conversion_error.ok_or("missing error identity")?;
        let symbol = facts
            .results
            .get(&(expected, Type::Enum(error)))
            .ok_or("missing result identity")?;
        expected = Type::Enum(*symbol);
    }
    if output.ty != expected {
        return Err("destination type");
    }
    Ok(())
}
