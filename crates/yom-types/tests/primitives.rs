//! Primitive representation, literal-range and checked-integer tests.

use yom_types::{
    ArithmeticError, ArithmeticOp, Layout, OwnershipCategory, Primitive, Type, checked_binary,
    checked_neg, literal_as_i128, negative_literal_fits, unsigned_literal_fits,
};

#[test]
fn primitive_names_round_trip() {
    for primitive in Primitive::ALL {
        assert_eq!(Primitive::from_name(primitive.name()), Some(primitive));
        assert_eq!(primitive.to_string(), primitive.name());
        assert_eq!(
            Type::from_name(primitive.name()),
            Some(Type::Primitive(primitive))
        );
        assert_eq!(Type::Primitive(primitive).name(), primitive.name());
    }
    assert_eq!(Primitive::from_name("unknown"), None);
    assert_eq!(Type::from_name("i128"), None);
}

#[test]
fn distinct_names_have_equal_representations() {
    assert_ne!(Primitive::Int, Primitive::I64);
    assert_eq!(Primitive::Int.layout(), Primitive::I64.layout());
    assert_ne!(Primitive::Float, Primitive::F64);
    assert_eq!(Primitive::Float.layout(), Primitive::F64.layout());
    assert_eq!(Type::int(), Type::Primitive(Primitive::Int));
    assert_eq!(Type::bool(), Type::Primitive(Primitive::Bool));
    assert_eq!(Type::void(), Type::Primitive(Primitive::Void));
}

#[test]
fn layouts_match_linux_x86_64_expectations() {
    let expected = [
        (Primitive::Bool, 1, 1),
        (Primitive::I8, 1, 1),
        (Primitive::U8, 1, 1),
        (Primitive::I16, 2, 2),
        (Primitive::U16, 2, 2),
        (Primitive::I32, 4, 4),
        (Primitive::U32, 4, 4),
        (Primitive::F32, 4, 4),
        (Primitive::Int, 8, 8),
        (Primitive::I64, 8, 8),
        (Primitive::U64, 8, 8),
        (Primitive::Usize, 8, 8),
        (Primitive::F64, 8, 8),
        (Primitive::Float, 8, 8),
        (Primitive::String, 8, 8),
        (Primitive::Buffer, 8, 8),
        (Primitive::Void, 0, 1),
    ];
    for (primitive, size, align) in expected {
        assert_eq!(primitive.layout(), Layout { size, align }, "{primitive}");
        assert!(primitive.layout().align.is_power_of_two());
    }
    assert_eq!(Type::Error.layout(), None);
    assert_eq!(
        Type::Primitive(Primitive::U32).ownership_category(),
        OwnershipCategory::Copy
    );
    assert_eq!(
        Type::Primitive(Primitive::Buffer).ownership_category(),
        OwnershipCategory::Owned
    );
    assert_eq!(
        Type::Primitive(Primitive::String).ownership_category(),
        OwnershipCategory::Owned
    );
    assert!(!Primitive::Buffer.is_printable());
    assert_eq!(Primitive::Buffer.layout(), Layout { size: 8, align: 8 });
}

#[test]
fn primitive_classification_is_consistent() {
    assert!(Primitive::Int.is_signed_integer());
    assert!(Primitive::I8.is_signed_integer());
    assert!(!Primitive::U8.is_signed_integer());
    assert!(Primitive::U64.is_unsigned_integer());
    assert!(Primitive::Usize.is_unsigned_integer());
    assert!(Primitive::F32.is_float());
    assert!(Primitive::Float.is_float());
    assert!(Primitive::Bool.is_printable());
    assert!(Primitive::String.is_printable());
    assert!(!Primitive::Void.is_printable());
    assert!(!Primitive::Void.is_value_type());
    assert_eq!(Primitive::I8.bit_width(), Some(8));
    assert_eq!(Primitive::I16.bit_width(), Some(16));
    assert_eq!(Primitive::I32.bit_width(), Some(32));
    assert_eq!(Primitive::I64.bit_width(), Some(64));
    assert_eq!(Primitive::Usize.bit_width(), Some(64));
    assert_eq!(Primitive::F64.bit_width(), None);
    assert_eq!(Primitive::Bool.bit_width(), None);
}

#[test]
fn integer_ranges_cover_boundaries() {
    assert_eq!(Primitive::I8.integer_range(), Some((-128, 127)));
    assert_eq!(Primitive::I16.integer_range(), Some((-32768, 32767)));
    assert_eq!(
        Primitive::I32.integer_range(),
        Some((i32::MIN as i128, i32::MAX as i128))
    );
    assert_eq!(
        Primitive::Int.integer_range(),
        Some((i64::MIN as i128, i64::MAX as i128))
    );
    assert_eq!(Primitive::U8.integer_range(), Some((0, 255)));
    assert_eq!(Primitive::U16.integer_range(), Some((0, 65535)));
    assert_eq!(Primitive::U32.integer_range(), Some((0, u32::MAX as i128)));
    assert_eq!(Primitive::U64.integer_range(), Some((0, u64::MAX as i128)));
    assert_eq!(
        Primitive::Usize.integer_range(),
        Primitive::U64.integer_range()
    );
    assert_eq!(Primitive::Bool.integer_range(), None);
    assert_eq!(Primitive::Float.integer_range(), None);
}

#[test]
fn literal_fit_checks_use_inclusive_ranges() {
    assert!(unsigned_literal_fits(Primitive::I8, 127));
    assert!(!unsigned_literal_fits(Primitive::I8, 128));
    assert!(unsigned_literal_fits(Primitive::U8, 255));
    assert!(!unsigned_literal_fits(Primitive::U8, 256));
    assert!(unsigned_literal_fits(Primitive::I64, i64::MAX as u128));
    assert!(!unsigned_literal_fits(Primitive::I64, i64::MAX as u128 + 1));
    assert!(unsigned_literal_fits(Primitive::U64, u64::MAX as u128));
    assert!(!unsigned_literal_fits(Primitive::U64, u64::MAX as u128 + 1));
    assert!(!unsigned_literal_fits(Primitive::Bool, 1));
    assert!(!unsigned_literal_fits(Primitive::Float, 1));

    assert!(negative_literal_fits(Primitive::I8, 128));
    assert!(!negative_literal_fits(Primitive::I8, 129));
    assert!(negative_literal_fits(Primitive::I64, 1u128 << 63));
    assert!(!negative_literal_fits(Primitive::I64, (1u128 << 63) + 1));
    assert!(!negative_literal_fits(Primitive::U8, 0));
    assert!(!negative_literal_fits(Primitive::U8, 1));
    assert!(!negative_literal_fits(Primitive::Bool, 1));
}

#[test]
fn literal_conversion_checks_fit() {
    assert_eq!(literal_as_i128(Primitive::I8, 127, false), Some(127));
    assert_eq!(literal_as_i128(Primitive::I8, 128, false), None);
    assert_eq!(literal_as_i128(Primitive::I8, 128, true), Some(-128));
    assert_eq!(literal_as_i128(Primitive::U8, 255, false), Some(255));
    assert_eq!(literal_as_i128(Primitive::U8, 1, true), None);
}

#[test]
fn checked_integer_addition_subtraction_and_multiplication_trap_out_of_range() {
    assert_eq!(
        checked_binary(Primitive::I8, ArithmeticOp::Add, 127, 1),
        Err(ArithmeticError::Overflow)
    );
    assert_eq!(
        checked_binary(Primitive::I8, ArithmeticOp::Add, -128, -1),
        Err(ArithmeticError::Overflow)
    );
    assert_eq!(
        checked_binary(Primitive::I8, ArithmeticOp::Add, 100, 27),
        Ok(127)
    );
    assert_eq!(
        checked_binary(Primitive::U8, ArithmeticOp::Sub, 0, 1),
        Err(ArithmeticError::Overflow)
    );
    assert_eq!(
        checked_binary(Primitive::U8, ArithmeticOp::Add, 255, 1),
        Err(ArithmeticError::Overflow)
    );
    assert_eq!(
        checked_binary(Primitive::U8, ArithmeticOp::Mul, 16, 16),
        Err(ArithmeticError::Overflow)
    );
    assert_eq!(
        checked_binary(Primitive::I8, ArithmeticOp::Mul, -128, -1),
        Err(ArithmeticError::Overflow)
    );
    assert_eq!(
        checked_binary(Primitive::I64, ArithmeticOp::Add, i64::MAX as i128, 1),
        Err(ArithmeticError::Overflow)
    );
    assert_eq!(
        checked_binary(Primitive::U64, ArithmeticOp::Add, u64::MAX as i128, 1),
        Err(ArithmeticError::Overflow)
    );
}

#[test]
fn checked_division_and_remainder_trap_zero_and_signed_min_overflow() {
    for op in [ArithmeticOp::Div, ArithmeticOp::Rem] {
        assert_eq!(
            checked_binary(Primitive::Int, op, 10, 0),
            Err(ArithmeticError::DivideByZero)
        );
        assert_eq!(
            checked_binary(Primitive::U8, op, 10, 0),
            Err(ArithmeticError::DivideByZero)
        );
        assert_eq!(
            checked_binary(Primitive::I8, op, -128, -1),
            Err(ArithmeticError::Overflow)
        );
        assert_eq!(
            checked_binary(Primitive::I64, op, i64::MIN as i128, -1),
            Err(ArithmeticError::Overflow)
        );
    }
    assert_eq!(
        checked_binary(Primitive::I8, ArithmeticOp::Div, -7, 2),
        Ok(-3)
    );
    assert_eq!(
        checked_binary(Primitive::I8, ArithmeticOp::Rem, -7, 2),
        Ok(-1)
    );
    assert_eq!(
        checked_binary(Primitive::U8, ArithmeticOp::Div, 255, 2),
        Ok(127)
    );
}

#[test]
fn checked_negation_traps_signed_min_and_unsigned_nonzero() {
    assert_eq!(
        checked_neg(Primitive::I8, -128),
        Err(ArithmeticError::Overflow)
    );
    assert_eq!(checked_neg(Primitive::I8, 127), Ok(-127));
    assert_eq!(
        checked_neg(Primitive::I64, i64::MIN as i128),
        Err(ArithmeticError::Overflow)
    );
    assert_eq!(checked_neg(Primitive::U8, 0), Ok(0));
    assert_eq!(
        checked_neg(Primitive::U8, 1),
        Err(ArithmeticError::Overflow)
    );
    assert_eq!(
        checked_neg(Primitive::Bool, 1),
        Err(ArithmeticError::Overflow)
    );
}

#[test]
fn type_helpers_report_error_and_void_properties() {
    assert!(Type::Error.is_error());
    assert!(!Type::Error.is_value_type());
    assert!(Type::void().is_void());
    assert!(!Type::void().is_value_type());
    assert_eq!(Type::Error.to_string(), "<error>");
    assert_eq!(Type::Primitive(Primitive::I32).to_string(), "i32");
}
