//! Integer literal range checks and checked integer arithmetic shared by the
//! type checker, MIR interpreter and codegen tests.

use crate::primitive::Primitive;

/// A checked integer arithmetic operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArithmeticOp {
    /// Addition.
    Add,
    /// Subtraction.
    Sub,
    /// Multiplication.
    Mul,
    /// Division (truncating).
    Div,
    /// Remainder.
    Rem,
}

/// Why checked integer arithmetic failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArithmeticError {
    /// The mathematical result is outside the type's range.
    Overflow,
    /// The divisor was zero.
    DivideByZero,
}

/// Returns whether a non-negative integer literal `value` fits `primitive`.
///
/// Returns `false` for non-integer primitives.
pub fn unsigned_literal_fits(primitive: Primitive, value: u128) -> bool {
    match primitive.integer_range() {
        Some((_, max)) => value <= max as u128,
        None => false,
    }
}

/// Returns whether a negative literal `-magnitude` fits `primitive`.
///
/// Only signed integer primitives can fit negative literals.
pub fn negative_literal_fits(primitive: Primitive, magnitude: u128) -> bool {
    match primitive.integer_range() {
        Some((min, _)) if min < 0 => magnitude <= min.unsigned_abs(),
        _ => false,
    }
}

/// Converts a validated non-negative literal to the signed/unsigned `i128`
/// representation used by the checked arithmetic helpers.
pub fn literal_as_i128(primitive: Primitive, value: u128, negative: bool) -> Option<i128> {
    let fits = if negative {
        negative_literal_fits(primitive, value)
    } else {
        unsigned_literal_fits(primitive, value)
    };
    if !fits {
        return None;
    }
    let magnitude = i128::try_from(value).ok()?;
    Some(if negative { -magnitude } else { magnitude })
}

/// Applies a checked integer arithmetic operation and range-checks the result
/// against `primitive`.
///
/// Returns `Err(ArithmeticError::Overflow)` if `primitive` is not an integer
/// type or if the result is out of range. Callers normally know the type is an
/// integer from type checking/MIR verification.
pub fn checked_binary(
    primitive: Primitive,
    op: ArithmeticOp,
    lhs: i128,
    rhs: i128,
) -> Result<i128, ArithmeticError> {
    let Some((min, max)) = primitive.integer_range() else {
        return Err(ArithmeticError::Overflow);
    };
    let result = match op {
        ArithmeticOp::Add => lhs.checked_add(rhs),
        ArithmeticOp::Sub => lhs.checked_sub(rhs),
        ArithmeticOp::Mul => lhs.checked_mul(rhs),
        ArithmeticOp::Div => {
            if rhs == 0 {
                return Err(ArithmeticError::DivideByZero);
            }
            if primitive.is_signed_integer() && lhs == min && rhs == -1 {
                return Err(ArithmeticError::Overflow);
            }
            lhs.checked_div(rhs)
        }
        ArithmeticOp::Rem => {
            if rhs == 0 {
                return Err(ArithmeticError::DivideByZero);
            }
            if primitive.is_signed_integer() && lhs == min && rhs == -1 {
                return Err(ArithmeticError::Overflow);
            }
            lhs.checked_rem(rhs)
        }
    };
    let Some(result) = result else {
        return Err(ArithmeticError::Overflow);
    };
    if result < min || result > max {
        return Err(ArithmeticError::Overflow);
    }
    Ok(result)
}

/// Applies checked integer negation and range-checks against `primitive`.
pub fn checked_neg(primitive: Primitive, value: i128) -> Result<i128, ArithmeticError> {
    let Some((min, max)) = primitive.integer_range() else {
        return Err(ArithmeticError::Overflow);
    };
    let Some(result) = value.checked_neg() else {
        return Err(ArithmeticError::Overflow);
    };
    if result < min || result > max {
        return Err(ArithmeticError::Overflow);
    }
    Ok(result)
}
