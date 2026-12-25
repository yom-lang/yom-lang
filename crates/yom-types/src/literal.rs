//! Typed constant values shared by HIR, MIR, the interpreter and codegen.

use crate::primitive::Primitive;
use crate::primitive::Type;

/// A typed literal constant.
#[derive(Clone, Debug, PartialEq)]
pub enum ConstValue {
    /// Boolean constant.
    Bool(bool),
    /// Signed integer constant (used for `int`, `i8`, `i16`, `i32`, `i64`).
    Int(i64),
    /// Unsigned integer constant (used for `u8`, `u16`, `u32`, `u64`, `usize`).
    Uint(u64),
    /// 32-bit float constant (`f32`).
    Float32(f32),
    /// 64-bit float constant (`f64`, `float`).
    Float64(f64),
    /// String literal constant.
    String(String),
}

impl ConstValue {
    /// Returns whether this constant is a valid value of `ty`.
    pub fn matches_type(&self, ty: Type) -> bool {
        let Some(primitive) = ty.as_primitive() else {
            return false;
        };
        match (self, primitive) {
            (Self::Bool(_), Primitive::Bool) => true,
            (Self::Int(value), p) if p.is_signed_integer() => p
                .integer_range()
                .is_some_and(|(min, max)| i128::from(*value) >= min && i128::from(*value) <= max),
            (Self::Uint(value), p) if p.is_unsigned_integer() => p
                .integer_range()
                .is_some_and(|(min, max)| i128::from(*value) >= min && i128::from(*value) <= max),
            (Self::Float32(_), Primitive::F32) => true,
            (Self::Float64(_), Primitive::F64 | Primitive::Float) => true,
            (Self::String(_), Primitive::String) => true,
            _ => false,
        }
    }

    /// Returns the constant kind name for diagnostics and snapshots.
    pub const fn kind_name(&self) -> &'static str {
        match self {
            Self::Bool(_) => "bool",
            Self::Int(_) => "signed integer",
            Self::Uint(_) => "unsigned integer",
            Self::Float32(_) => "f32",
            Self::Float64(_) => "f64",
            Self::String(_) => "string",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::ConstValue;
    use crate::primitive::{Primitive, Type};

    #[test]
    fn constants_match_their_types_and_ranges() {
        assert!(ConstValue::Bool(true).matches_type(Type::bool()));
        assert!(ConstValue::Int(127).matches_type(Type::primitive(Primitive::I8)));
        assert!(!ConstValue::Int(128).matches_type(Type::primitive(Primitive::I8)));
        assert!(!ConstValue::Int(-1).matches_type(Type::primitive(Primitive::U8)));
        assert!(ConstValue::Uint(255).matches_type(Type::primitive(Primitive::U8)));
        assert!(!ConstValue::Uint(256).matches_type(Type::primitive(Primitive::U8)));
        assert!(ConstValue::Uint(u64::MAX).matches_type(Type::primitive(Primitive::U64)));
        assert!(ConstValue::Float32(1.0).matches_type(Type::primitive(Primitive::F32)));
        assert!(!ConstValue::Float32(1.0).matches_type(Type::primitive(Primitive::F64)));
        assert!(ConstValue::Float64(1.0).matches_type(Type::primitive(Primitive::Float)));
        assert!(
            ConstValue::String("hi".to_owned()).matches_type(Type::primitive(Primitive::String))
        );
        assert!(!ConstValue::String("hi".to_owned()).matches_type(Type::int()));
        assert!(!ConstValue::Bool(true).matches_type(Type::Error));
        assert_eq!(ConstValue::Uint(1).kind_name(), "unsigned integer");
    }
}
