use crate::Primitive;

const INTEGERS: [Primitive; 10] = [
    Primitive::I8,
    Primitive::I16,
    Primitive::I32,
    Primitive::I64,
    Primitive::Int,
    Primitive::U8,
    Primitive::U16,
    Primitive::U32,
    Primitive::U64,
    Primitive::Usize,
];

/// Whether the destination can represent every source value exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConversionMode {
    /// The destination contains the entire source range.
    Total,
    /// Some source values cannot be represented exactly.
    Checked,
}

const FLOATS: [Primitive; 3] = [Primitive::F32, Primitive::F64, Primitive::Float];

/// An ordered numeric pair, retaining distinct types even for equal ranges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IntegerConversion {
    source: Primitive,
    destination: Primitive,
    mode: ConversionMode,
}

impl IntegerConversion {
    /// Ordered synthetic exports. Only publish families with concrete rows.
    pub fn families() -> impl Iterator<Item = (Primitive, ConversionMode)> {
        INTEGERS.into_iter().chain(FLOATS).flat_map(|dest| {
            [ConversionMode::Total, ConversionMode::Checked]
                .into_iter()
                .filter_map(move |mode| {
                    Self::numeric_catalog()
                        .any(|row| row.destination == dest && row.mode == mode)
                        .then_some((dest, mode))
                })
        })
    }

    /// Public member name for a classified destination.
    pub fn member(dest: Primitive, mode: ConversionMode) -> String {
        let prefix = match mode {
            ConversionMode::Total => "to",
            ConversionMode::Checked => "try",
        };
        format!("{prefix}_{dest}")
    }

    /// Classifies the pair, returning `None` if either type is not numeric.
    pub fn new(source: Primitive, destination: Primitive) -> Option<Self> {
        let total = if destination.is_float() {
            let precision = if destination == Primitive::F32 {
                24
            } else {
                53
            };
            if source.is_float() {
                source == Primitive::F32 || precision == 53
            } else {
                source.integer_range()?.1 < (1_i128 << precision)
            }
        } else {
            let (min, max) = destination.integer_range()?;
            if source.is_float() {
                false
            } else {
                let (lo, hi) = source.integer_range()?;
                min <= lo && hi <= max
            }
        };
        let mode = if total {
            ConversionMode::Total
        } else {
            ConversionMode::Checked
        };
        Some(Self {
            source,
            destination,
            mode,
        })
    }

    /// Iterates all 100 pairs, source first, then destination, each in order:
    /// `i8, i16, i32, i64, int, u8, u16, u32, u64, usize`.
    pub fn catalog() -> impl Iterator<Item = Self> {
        INTEGERS.into_iter().flat_map(|source| {
            INTEGERS
                .into_iter()
                .filter_map(move |destination| Self::new(source, destination))
        })
    }

    /// Returns the source type.
    pub fn source(self) -> Primitive {
        self.source
    }

    /// Includes the ADR-047 extensions without changing integer catalog order.
    pub fn numeric_catalog() -> impl Iterator<Item = Self> {
        INTEGERS.into_iter().chain(FLOATS).flat_map(|source| {
            INTEGERS
                .into_iter()
                .chain(FLOATS)
                .filter_map(move |destination| Self::new(source, destination))
        })
    }

    /// Nominal error for a checked conversion.
    pub fn error_kind(self) -> crate::CompilerNominal {
        if self.source.is_float() || self.destination.is_float() {
            crate::CompilerNominal::FloatConversionError
        } else {
            crate::CompilerNominal::ConversionError
        }
    }

    /// Returns the destination type.
    pub fn destination(self) -> Primitive {
        self.destination
    }

    /// Returns the classification of the entire source range.
    pub fn mode(self) -> ConversionMode {
        self.mode
    }

    /// Tests mathematical representability in both types without converting.
    /// Even a total pair rejects values outside the source range.
    pub fn accepts(self, value: i128) -> bool {
        [self.source, self.destination]
            .into_iter()
            .all(|ty| Self::represents_integer(ty, value))
    }

    /// Whether this mathematical integer is exact in the requested format.
    pub fn represents_integer(ty: Primitive, value: i128) -> bool {
        if ty.is_float() {
            let magnitude = value.unsigned_abs();
            let precision = if ty == Primitive::F32 { 24 } else { 53 };
            // Every i128 magnitude fits the exponent range of both formats.
            magnitude == 0
                || 128 - magnitude.leading_zeros() - magnitude.trailing_zeros() <= precision
        } else {
            ty.integer_range()
                .is_some_and(|(min, max)| (min..=max).contains(&value))
        }
    }
}
