//! F04 integer catalog conformance against the independent F04-02A fixtures.

use yom_types::{ConversionMode, IntegerConversion, Primitive};

type Interval = (Primitive, i128, i128);

// Decimal bounds and order from native-lab/foundation/cases/F04/check.py.
const RANGES: [Interval; 10] = [
    (Primitive::I8, -128, 127),
    (Primitive::I16, -32768, 32767),
    (Primitive::I32, -2147483648, 2147483647),
    (Primitive::I64, -9223372036854775808, 9223372036854775807),
    (Primitive::Int, -9223372036854775808, 9223372036854775807),
    (Primitive::U8, 0, 255),
    (Primitive::U16, 0, 65535),
    (Primitive::U32, 0, 4294967295),
    (Primitive::U64, 0, 18446744073709551615),
    (Primitive::Usize, 0, 18446744073709551615),
];

fn fixture_values(source: Interval, destination: Interval) -> Vec<i128> {
    let (ty, low, high) = source;
    if ty == Primitive::U8 {
        return (0..=255).collect();
    }
    let mut values = vec![low, high, -1, 0, 1];
    for endpoint in [destination.1, destination.2] {
        values.extend([endpoint - 1, endpoint, endpoint + 1]);
    }
    values.retain(|value| (low..=high).contains(value));
    values.sort_unstable();
    values.dedup();
    values
}

#[test]
fn integer_catalog_matrix() {
    let mut catalog = IntegerConversion::catalog();
    let (mut total, mut checked, mut cases) = (0, 0, 0);
    for source @ (src, low, high) in RANGES {
        for destination @ (dst, min, max) in RANGES {
            let row = catalog.next().unwrap();
            assert_eq!((row.source(), row.destination()), (src, dst));
            assert_eq!(IntegerConversion::new(src, dst), Some(row));
            let target = min..=max;
            let expected = if target.contains(&low) && target.contains(&high) {
                ConversionMode::Total
            } else {
                ConversionMode::Checked
            };
            assert_eq!(row.mode(), expected, "{row:?}");
            match row.mode() {
                ConversionMode::Total => total += 1,
                ConversionMode::Checked => checked += 1,
            }
            for value in fixture_values(source, destination) {
                assert_eq!(
                    row.accepts(value),
                    target.contains(&value),
                    "{row:?} {value}"
                );
                cases += 1;
            }
        }
    }
    assert_eq!(catalog.next(), None);
    assert_eq!((total, checked, cases), (41, 59, 3103));
}

#[test]
fn invalid_source_values_fail_even_for_total_pairs() {
    for (src, low, high) in RANGES {
        for (dst, _, _) in RANGES {
            let row = IntegerConversion::new(src, dst).unwrap();
            for value in [low - 1, high + 1, i128::MIN, i128::MAX] {
                assert!(!row.accepts(value), "{row:?} {value}");
            }
        }
    }
}

#[test]
fn equal_ranges_preserve_type_identity() {
    for (src, low, high) in RANGES {
        let identity = IntegerConversion::new(src, src).unwrap();
        assert_eq!(identity.mode(), ConversionMode::Total);
        for (dst, min, max) in RANGES {
            if src != dst && (low, high) == (min, max) {
                let row = IntegerConversion::new(src, dst).unwrap();
                assert_eq!(row.mode(), ConversionMode::Total);
                assert_ne!(row, identity);
                assert_ne!(Some(row), IntegerConversion::new(dst, src));
            }
        }
    }
}

#[test]
fn byte_and_int_anchors() {
    let widen = IntegerConversion::new(Primitive::U8, Primitive::Int).unwrap();
    assert_eq!(widen.mode(), ConversionMode::Total);
    for byte in [0x00, 0x01, 0x7f, 0x80, 0xff] {
        assert!(widen.accepts(byte));
    }
    let narrow = IntegerConversion::new(Primitive::Int, Primitive::U8).unwrap();
    assert_eq!(narrow.mode(), ConversionMode::Checked);
    assert!(!narrow.accepts(-1));
    assert!(narrow.accepts(255));
    assert!(!narrow.accepts(256));
}

#[test]
fn f04_float_numeric_catalog() {
    let mut rejected = 0;
    let mut added = 0;
    for src in Primitive::ALL {
        for dst in Primitive::ALL {
            if !src.is_numeric() || !dst.is_numeric() {
                assert_eq!(IntegerConversion::new(src, dst), None, "{src:?} {dst:?}");
                rejected += 1;
            } else if src.is_float() || dst.is_float() {
                added += 1;
                let row = IntegerConversion::new(src, dst).unwrap();
                let total = match dst {
                    Primitive::F32 => matches!(
                        src,
                        Primitive::F32
                            | Primitive::I8
                            | Primitive::I16
                            | Primitive::U8
                            | Primitive::U16
                    ),
                    Primitive::F64 | Primitive::Float => !matches!(
                        src,
                        Primitive::I64 | Primitive::Int | Primitive::U64 | Primitive::Usize
                    ),
                    _ => false,
                };
                assert_eq!(row.mode() == ConversionMode::Total, total, "{row:?}");
            }
        }
    }
    assert_eq!((added, rejected), (69, 120));
}
