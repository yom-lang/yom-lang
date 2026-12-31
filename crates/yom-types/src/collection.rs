//! Compiler-known collection types (`List`, `Map`, `Set`, ADR-040).
//!
//! Collection specializations are interned as synthetic nominal handle types
//! (`Type::Struct(symbol)`) whose metadata lives beside `StructInfo` and in
//! the HIR/MIR struct tables. The metadata is the single authority for the
//! collection kind and its type arguments; every later pass dispatches on it
//! rather than on a spelling or a symbol number.

use yom_ast::ParamMode;

use crate::primitive::Type;

/// Compiler-known collection constructors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CollectionKind {
    /// Ordered sequence `List[T]`.
    List,
    /// Key-value map `Map[K, V]` with `K: Hashable`.
    Map,
    /// Set `Set[T]` with `T: Hashable`.
    Set,
}

impl CollectionKind {
    /// Returns the constructor for a reserved collection type name.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "List" => Some(Self::List),
            "Map" => Some(Self::Map),
            "Set" => Some(Self::Set),
            _ => None,
        }
    }

    /// Returns the source spelling of the constructor.
    pub const fn name(self) -> &'static str {
        match self {
            Self::List => "List",
            Self::Map => "Map",
            Self::Set => "Set",
        }
    }

    /// Number of type arguments required by the constructor.
    pub const fn arity(self) -> usize {
        match self {
            Self::List | Self::Set => 1,
            Self::Map => 2,
        }
    }

    /// Returns whether the first type argument must implement `Hashable`.
    pub const fn requires_hashable_key(self) -> bool {
        matches!(self, Self::Map | Self::Set)
    }
}

/// Checked metadata of one concrete collection specialization.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct CollectionInfo {
    /// Collection constructor.
    pub kind: CollectionKind,
    /// Concrete type arguments in declaration order.
    pub arguments: Vec<Type>,
}

impl CollectionInfo {
    /// Element type of `List[T]` or `Set[T]`.
    pub fn element(&self) -> Option<Type> {
        match self.kind {
            CollectionKind::List | CollectionKind::Set => self.arguments.first().copied(),
            CollectionKind::Map => None,
        }
    }

    /// Key type of `Map[K, V]`.
    pub fn key(&self) -> Option<Type> {
        (self.kind == CollectionKind::Map)
            .then(|| self.arguments.first().copied())
            .flatten()
    }

    /// Value type of `Map[K, V]`.
    pub fn value(&self) -> Option<Type> {
        (self.kind == CollectionKind::Map)
            .then(|| self.arguments.get(1).copied())
            .flatten()
    }

    /// Readable spelling (`List[int]`, `Map[string, int]`, `Set[int]`).
    pub fn display_name(&self, mut display: impl FnMut(Type) -> String) -> String {
        let args = self
            .arguments
            .iter()
            .map(|ty| display(*ty))
            .collect::<Vec<_>>()
            .join(", ");
        format!("{}[{args}]", self.kind.name())
    }
}

/// One compiler-provided collection operation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CollectionOp {
    /// Construct an empty collection.
    New,
    /// Number of stored elements.
    Len,
    /// Whether the collection stores no elements.
    IsEmpty,
    /// Drop every stored element while keeping the collection usable.
    Clear,
    /// `List.push(move value)`.
    ListPush,
    /// `List.pop() -> Option[T]`.
    ListPop,
    /// `List.remove_at(index) -> Option[T]`.
    ListRemoveAt,
    /// `List.insert(index, move value) -> bool`.
    ListInsert,
    /// `List.get_copy(index) -> Option[T]` (`T: Copy`).
    ListGetCopy,
    /// `List.set_copy(index, value) -> bool` (`T: Copy`).
    ListSetCopy,
    /// `List.contains(value) -> bool` (`T: Equatable`).
    ListContains,
    /// `Map.insert(move key, move value) -> Option[V]`.
    MapInsert,
    /// `Map.remove(move key) -> Option[V]`.
    MapRemove,
    /// `Map.contains_key(key) -> bool`.
    MapContainsKey,
    /// `Map.get_copy(key) -> Option[V]` (`V: Copy`).
    MapGetCopy,
    /// `Set.insert(move value) -> bool`.
    SetInsert,
    /// `Set.remove(move value) -> Option[T]`.
    SetRemove,
    /// `Set.contains(value) -> bool`.
    SetContains,
}

impl CollectionOp {
    /// Collection kind accepting this operation. Generic operations (`New`,
    /// `Len`, `IsEmpty`, `Clear`) report `List` here only as a placeholder;
    /// use [`Self::accepts_kind`] for validation.
    pub const fn kind(self) -> CollectionKind {
        use CollectionOp::*;
        match self {
            New | Len | IsEmpty | Clear | ListPush | ListPop | ListRemoveAt | ListInsert
            | ListGetCopy | ListSetCopy | ListContains => CollectionKind::List,
            MapInsert | MapRemove | MapContainsKey | MapGetCopy => CollectionKind::Map,
            SetInsert | SetRemove | SetContains => CollectionKind::Set,
        }
    }

    /// Returns whether `kind` is a valid receiver for this operation.
    pub const fn accepts_kind(self, kind: CollectionKind) -> bool {
        use CollectionOp::*;
        match self {
            New | Len | IsEmpty | Clear => true,
            _ => matches!(
                (self.kind(), kind),
                (CollectionKind::List, CollectionKind::List)
                    | (CollectionKind::Map, CollectionKind::Map)
                    | (CollectionKind::Set, CollectionKind::Set)
            ),
        }
    }

    /// Source method name, or `None` for the constructor.
    pub const fn method_name(self) -> Option<&'static str> {
        use CollectionOp::*;
        Some(match self {
            New => return None,
            Len => "len",
            IsEmpty => "is_empty",
            Clear => "clear",
            ListPush => "push",
            ListPop => "pop",
            ListRemoveAt => "remove_at",
            ListInsert => "insert",
            ListGetCopy => "get_copy",
            ListSetCopy => "set_copy",
            ListContains => "contains",
            MapInsert => "insert",
            MapRemove => "remove",
            MapContainsKey => "contains_key",
            MapGetCopy => "get_copy",
            SetInsert => "insert",
            SetRemove => "remove",
            SetContains => "contains",
        })
    }

    /// Whether the receiver is exclusively borrowed (`mut self`).
    pub const fn mutates_receiver(self) -> bool {
        use CollectionOp::*;
        matches!(
            self,
            Clear
                | ListPush
                | ListPop
                | ListRemoveAt
                | ListInsert
                | ListSetCopy
                | MapInsert
                | MapRemove
                | SetInsert
                | SetRemove
        )
    }

    /// Complete call argument modes including the receiver (except `New`),
    /// with ownership transfer or a plain copy chosen per stored slot.
    /// `copy_a` applies to a List/Set element or Map key; `copy_b` applies to
    /// a Map value. Copy slots are read and cloned into the collection by
    /// the runtime; non-Copy slots are taken by explicit `move` and moved.
    pub const fn modes_with(self, copy_a: bool, copy_b: bool) -> &'static [ParamMode] {
        use CollectionOp::*;
        match self {
            New => &[],
            Len | IsEmpty => &[ParamMode::Read],
            ListGetCopy | ListContains | MapContainsKey | MapGetCopy | SetContains => {
                &[ParamMode::Read, ParamMode::Read]
            }
            Clear | ListPop => &[ParamMode::MutReceiver],
            ListPush => {
                if copy_a {
                    &[ParamMode::MutReceiver, ParamMode::Read]
                } else {
                    &[ParamMode::MutReceiver, ParamMode::Take]
                }
            }
            SetInsert => {
                if copy_a {
                    &[ParamMode::MutReceiver, ParamMode::Read]
                } else {
                    &[ParamMode::MutReceiver, ParamMode::Take]
                }
            }
            ListRemoveAt => &[ParamMode::MutReceiver, ParamMode::Read],
            ListInsert => {
                if copy_a {
                    &[ParamMode::MutReceiver, ParamMode::Read, ParamMode::Read]
                } else {
                    &[ParamMode::MutReceiver, ParamMode::Read, ParamMode::Take]
                }
            }
            ListSetCopy => &[ParamMode::MutReceiver, ParamMode::Read, ParamMode::Read],
            MapInsert => match (copy_a, copy_b) {
                (true, true) => &[ParamMode::MutReceiver, ParamMode::Read, ParamMode::Read],
                (true, false) => &[ParamMode::MutReceiver, ParamMode::Read, ParamMode::Take],
                (false, true) => &[ParamMode::MutReceiver, ParamMode::Take, ParamMode::Read],
                (false, false) => &[ParamMode::MutReceiver, ParamMode::Take, ParamMode::Take],
            },
            MapRemove => {
                if copy_a {
                    &[ParamMode::MutReceiver, ParamMode::Read]
                } else {
                    &[ParamMode::MutReceiver, ParamMode::Take]
                }
            }
            SetRemove => {
                if copy_a {
                    &[ParamMode::MutReceiver, ParamMode::Read]
                } else {
                    &[ParamMode::MutReceiver, ParamMode::Take]
                }
            }
        }
    }

    /// Non-Copy call modes (compatibility helper for call sites without a
    /// resolved Copy flag; all real lowering uses [`Self::modes_with`]).
    pub const fn modes(self) -> &'static [ParamMode] {
        self.modes_with(false, false)
    }

    /// Whether this operation uses the key/element equality callback.
    pub const fn needs_equals(self) -> bool {
        use CollectionOp::*;
        matches!(
            self,
            ListContains
                | MapInsert
                | MapRemove
                | MapContainsKey
                | MapGetCopy
                | SetInsert
                | SetRemove
                | SetContains
        )
    }

    /// Whether this operation uses the key hash callback.
    pub const fn needs_hash(self) -> bool {
        use CollectionOp::*;
        matches!(
            self,
            MapInsert
                | MapRemove
                | MapContainsKey
                | MapGetCopy
                | SetInsert
                | SetRemove
                | SetContains
        )
    }
}

/// Recorded resolution of one concrete collection operation call site.
#[derive(Clone, Debug, PartialEq)]
pub struct CollectionCallInfo {
    /// Operation performed.
    pub op: CollectionOp,
    /// Checked result type (`void` for mutating statement operations).
    pub result: Type,
    /// Resolved `Hashable.hash` function symbol for Map/Set operations.
    pub hash_method: Option<yom_resolve::SymbolId>,
    /// Resolved `Equatable.equals` function symbol for equality-using ops.
    pub equals_method: Option<yom_resolve::SymbolId>,
    /// Whether the stored first slot (List/Set element or Map key) is Copy
    /// and therefore read+cloned instead of moved.
    pub copy_a: bool,
    /// Whether the stored Map value is Copy and read+cloned.
    pub copy_b: bool,
}
