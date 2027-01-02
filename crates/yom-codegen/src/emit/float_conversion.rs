//! ADR-047. Speculative values are non-trapping and never stored on failure.

use super::*;
use cranelift_codegen::ir::Type as MachineType;

/// Return the floating result or wide integer, success predicate and failure tag.
pub(super) fn prepare(
    b: &mut FunctionBuilder,
    input: CraneliftValue,
    source: Primitive,
    destination: Primitive,
    machine: MachineType,
) -> (CraneliftValue, CraneliftValue, CraneliftValue) {
    let nonfinite = b.ins().iconst(types::I64, 0);
    let inexact = b.ins().iconst(types::I64, 2);
    if source.is_integer() {
        let signed = source.is_signed_integer();
        let wide = to_i64(b, input, signed);
        let (value, magnitude) = if signed {
            let value = b.ins().fcvt_from_sint(machine, wide);
            // Wrapping negation leaves MIN as the correct unsigned magnitude.
            let negative = b.ins().icmp(IntCC::SignedLessThan, wide, nonfinite);
            let negated = b.ins().ineg(wide);
            (value, b.ins().select(negative, negated, wide))
        } else {
            (b.ins().fcvt_from_uint(machine, wide), wide)
        };
        let leading = b.ins().clz(magnitude);
        let trailing = b.ins().ctz(magnitude);
        let unused = b.ins().iadd(leading, trailing);
        let required = if machine == types::F32 { 40 } else { 11 };
        let valid = b
            .ins()
            .icmp_imm_s(IntCC::SignedGreaterThanOrEqual, unused, required);
        return (value, valid, inexact);
    }

    let x = if source == Primitive::F32 {
        b.ins().fpromote(types::F64, input)
    } else {
        input
    };
    if destination.is_float() && (machine == types::F64 || source == Primitive::F32) {
        let value = if machine == types::F64 { x } else { input };
        return (value, b.ins().iconst(types::I8, 1), nonfinite);
    }
    let abs = b.ins().fabs(x);
    let max = b.ins().f64const(f64::MAX);
    let finite = b.ins().fcmp(FloatCC::LessThanOrEqual, abs, max);
    let (value, range, exact) = if destination == Primitive::F32 {
        let limit = b.ins().f64const(f64::from(f32::MAX));
        let range = b.ins().fcmp(FloatCC::LessThanOrEqual, abs, limit);
        let value = b.ins().fdemote(types::F32, x);
        let back = b.ins().fpromote(types::F64, value);
        (value, range, b.ins().fcmp(FloatCC::Equal, x, back))
    } else {
        let (min, max) = destination.integer_range().expect("verified destination");
        let low = b.ins().f64const(min as f64);
        let lower = b.ins().fcmp(FloatCC::GreaterThanOrEqual, x, low);
        // For a 64-bit destination the last representable double below
        // max+1 is already less than max. Never compare <= rounded max.
        let upper = if machine == types::I64 {
            let high = b.ins().f64const((max + 1) as f64);
            b.ins().fcmp(FloatCC::LessThan, x, high)
        } else {
            let high = b.ins().f64const(max as f64);
            b.ins().fcmp(FloatCC::LessThanOrEqual, x, high)
        };
        let range = b.ins().band(lower, upper);
        // Ordered bounds exclude NaNs and infinities. Substitute zero before
        // conversion on failure, keeping the original predicates for the tag.
        // Every integral binary64 input in range round-trips exactly, including
        // the sparse representable integers above 2^53. Both zero signs pass.
        let zero = b.ins().f64const(0.0);
        let safe = b.ins().select(range, x, zero);
        let (wide, back) = if destination.is_signed_integer() {
            let wide = b.ins().fcvt_to_sint_sat(types::I64, safe);
            (wide, b.ins().fcvt_from_sint(types::F64, wide))
        } else {
            let wide = b.ins().fcvt_to_uint_sat(types::I64, safe);
            (wide, b.ins().fcvt_from_uint(types::F64, wide))
        };
        let exact = b.ins().fcmp(FloatCC::Equal, x, back);
        (wide, range, exact)
    };
    let outside = b.ins().iconst(types::I64, 1);
    let reason = b.ins().select(range, inexact, outside);
    let tag = b.ins().select(finite, reason, nonfinite);
    (value, b.ins().band(range, exact), tag)
}
