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
    /// Some source values fall outside the destination range.
    Checked,
}

/// An ordered integer pair, retaining distinct types even for equal ranges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IntegerConversion {
    source: Primitive,
    destination: Primitive,
    mode: ConversionMode,
}

impl IntegerConversion {
    /// Ordered synthetic exports. Only publish families with concrete rows.
    pub fn families() -> impl Iterator<Item = (Primitive, ConversionMode)> {
        INTEGERS.into_iter().flat_map(|dest| {
            [ConversionMode::Total, ConversionMode::Checked]
                .into_iter()
                .filter_map(move |mode| {
                    Self::catalog()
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

    /// Classifies the pair, returning `None` if either type is not an integer.
    pub fn new(source: Primitive, destination: Primitive) -> Option<Self> {
        let (source_min, source_max) = source.integer_range()?;
        let (dest_min, dest_max) = destination.integer_range()?;
        let mode = if dest_min <= source_min && source_max <= dest_max {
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
        [self.source, self.destination].into_iter().all(|ty| {
            ty.integer_range()
                .is_some_and(|(min, max)| (min..=max).contains(&value))
        })
    }
}
