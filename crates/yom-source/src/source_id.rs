use std::fmt;

/// Identifier of a source file inside a [`SourceMap`](crate::SourceMap).
///
/// Identifiers are allocated sequentially from zero and stay stable for the
/// lifetime of the map. The numeric value is an internal handle; diagnostics
/// render the file's display name, never this number.
///
/// Identifiers are **map-local**, not globally unique. An ID is only meaningful
/// with the `SourceMap` that allocated it: the same index from another map
/// refers to a different file, and mixing IDs across maps can silently resolve
/// to the wrong file. Always pass a [`SourceId`] together with the map that
/// produced it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct SourceId(usize);

impl SourceId {
    /// Creates an identifier from its zero-based index.
    pub const fn from_index(index: usize) -> Self {
        Self(index)
    }

    /// Returns the zero-based index of this identifier.
    pub const fn index(self) -> usize {
        self.0
    }
}

impl fmt::Display for SourceId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{}", self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::SourceId;

    #[test]
    fn index_round_trips() {
        let id = SourceId::from_index(7);
        assert_eq!(id.index(), 7);
        assert_eq!(id.to_string(), "7");
    }

    #[test]
    fn identifiers_are_ordered_by_allocation_index() {
        assert!(SourceId::from_index(0) < SourceId::from_index(1));
    }
}
