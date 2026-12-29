//! Primitive type representations and layouts.

use std::fmt;

use yom_resolve::SymbolId;

/// The primitive types of the Phase 1 foundation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Primitive {
    /// `bool` (1 byte).
    Bool,
    /// `int` (signed 64-bit).
    Int,
    /// `i8` (signed 8-bit).
    I8,
    /// `i16` (signed 16-bit).
    I16,
    /// `i32` (signed 32-bit).
    I32,
    /// `i64` (signed 64-bit).
    I64,
    /// `u8` (unsigned 8-bit).
    U8,
    /// `u16` (unsigned 16-bit).
    U16,
    /// `u32` (unsigned 32-bit).
    U32,
    /// `u64` (unsigned 64-bit).
    U64,
    /// `usize` (unsigned target-width, 8 bytes on Linux x86-64).
    Usize,
    /// `f32` (IEEE 754 binary32).
    F32,
    /// `f64` (IEEE 754 binary64).
    F64,
    /// `float` (IEEE 754 binary64, distinct name from `f64`).
    Float,
    /// `string` (Phase 2: uniquely owned UTF-8 heap string handle).
    String,
    /// `buffer` (uniquely owned growable byte buffer handle).
    Buffer,
    /// `void` (no value; function return type only).
    Void,
}

impl Primitive {
    /// All primitive types in catalog order.
    pub const ALL: [Primitive; 17] = [
        Self::Bool,
        Self::Int,
        Self::I8,
        Self::I16,
        Self::I32,
        Self::I64,
        Self::U8,
        Self::U16,
        Self::U32,
        Self::U64,
        Self::Usize,
        Self::F32,
        Self::F64,
        Self::Float,
        Self::String,
        Self::Buffer,
        Self::Void,
    ];

    /// Resolves a type name to a primitive.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "bool" => Some(Self::Bool),
            "int" => Some(Self::Int),
            "i8" => Some(Self::I8),
            "i16" => Some(Self::I16),
            "i32" => Some(Self::I32),
            "i64" => Some(Self::I64),
            "u8" => Some(Self::U8),
            "u16" => Some(Self::U16),
            "u32" => Some(Self::U32),
            "u64" => Some(Self::U64),
            "usize" => Some(Self::Usize),
            "f32" => Some(Self::F32),
            "f64" => Some(Self::F64),
            "float" => Some(Self::Float),
            "string" => Some(Self::String),
            "buffer" => Some(Self::Buffer),
            "void" => Some(Self::Void),
            _ => None,
        }
    }

    /// Returns the source spelling of the primitive type.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Bool => "bool",
            Self::Int => "int",
            Self::I8 => "i8",
            Self::I16 => "i16",
            Self::I32 => "i32",
            Self::I64 => "i64",
            Self::U8 => "u8",
            Self::U16 => "u16",
            Self::U32 => "u32",
            Self::U64 => "u64",
            Self::Usize => "usize",
            Self::F32 => "f32",
            Self::F64 => "f64",
            Self::Float => "float",
            Self::String => "string",
            Self::Buffer => "buffer",
            Self::Void => "void",
        }
    }

    /// Returns the size and alignment for the Linux x86-64 target.
    pub const fn layout(self) -> Layout {
        match self {
            Self::Bool | Self::I8 | Self::U8 => Layout { size: 1, align: 1 },
            Self::I16 | Self::U16 => Layout { size: 2, align: 2 },
            Self::I32 | Self::U32 | Self::F32 => Layout { size: 4, align: 4 },
            Self::Int
            | Self::I64
            | Self::U64
            | Self::Usize
            | Self::F64
            | Self::Float
            | Self::String
            | Self::Buffer => Layout { size: 8, align: 8 },
            Self::Void => Layout { size: 0, align: 1 },
        }
    }

    /// Returns whether this is a signed integer type (`int`, `i8`, `i16`,
    /// `i32`, `i64`).
    pub const fn is_signed_integer(self) -> bool {
        matches!(
            self,
            Self::Int | Self::I8 | Self::I16 | Self::I32 | Self::I64
        )
    }

    /// Returns whether this is an unsigned integer type (`u8`, `u16`, `u32`,
    /// `u64`, `usize`).
    pub const fn is_unsigned_integer(self) -> bool {
        matches!(
            self,
            Self::U8 | Self::U16 | Self::U32 | Self::U64 | Self::Usize
        )
    }

    /// Returns whether this is any integer type.
    pub const fn is_integer(self) -> bool {
        self.is_signed_integer() || self.is_unsigned_integer()
    }

    /// Returns whether this is a floating-point type.
    pub const fn is_float(self) -> bool {
        matches!(self, Self::F32 | Self::F64 | Self::Float)
    }

    /// Returns whether this is an integer or floating-point type.
    pub const fn is_numeric(self) -> bool {
        self.is_integer() || self.is_float()
    }

    /// Returns whether values of this type may be printed by the `print`
    /// builtin.
    pub const fn is_printable(self) -> bool {
        self.is_numeric() || matches!(self, Self::Bool | Self::String)
    }

    /// Returns whether this is a comparison-supporting value type (everything
    /// except `void`).
    pub const fn is_value_type(self) -> bool {
        !matches!(self, Self::Void)
    }

    /// Returns the inclusive integer range as `i128` bounds, or `None` for
    /// non-integer types. Every Phase 1 integer range fits in `i128`.
    pub const fn integer_range(self) -> Option<(i128, i128)> {
        match self {
            Self::I8 => Some((i8::MIN as i128, i8::MAX as i128)),
            Self::I16 => Some((i16::MIN as i128, i16::MAX as i128)),
            Self::I32 => Some((i32::MIN as i128, i32::MAX as i128)),
            Self::Int | Self::I64 => Some((i64::MIN as i128, i64::MAX as i128)),
            Self::U8 => Some((0, u8::MAX as i128)),
            Self::U16 => Some((0, u16::MAX as i128)),
            Self::U32 => Some((0, u32::MAX as i128)),
            Self::U64 | Self::Usize => Some((0, u64::MAX as i128)),
            _ => None,
        }
    }

    /// Returns the bit width of an integer primitive.
    pub const fn bit_width(self) -> Option<u32> {
        match self {
            Self::I8 | Self::U8 => Some(8),
            Self::I16 | Self::U16 => Some(16),
            Self::I32 | Self::U32 => Some(32),
            Self::I64 | Self::Int | Self::U64 | Self::Usize => Some(64),
            _ => None,
        }
    }
}

impl fmt::Display for Primitive {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

/// Byte size and alignment of a type on the target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// Size in bytes.
    pub size: usize,
    /// Alignment in bytes (always a power of two).
    pub align: usize,
}

/// How a value is copied/moved. Phase 1 values are all copyable scalars or
/// immutable string pointers; owned heap values arrive in Phase 2.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum OwnershipCategory {
    /// Copyable value.
    Copy,
    /// Owned/moved value (not produced by Phase 1 types).
    Owned,
}

/// Element type of a fixed-size array (one-dimensional arrays of primitives or
/// nominal structs in Phase 2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ArrayElement {
    /// Primitive element type.
    Primitive(Primitive),
    /// Struct element type.
    Struct(SymbolId),
}

impl ArrayElement {
    /// Returns the corresponding [`Type`].
    pub const fn to_type(self) -> Type {
        match self {
            Self::Primitive(primitive) => Type::Primitive(primitive),
            Self::Struct(symbol) => Type::Struct(symbol),
        }
    }
}

/// A checked type. `Error` is an internal recovery type that is compatible
/// with everything and suppresses cascading diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Type {
    /// A primitive type.
    Primitive(Primitive),
    /// A nominal struct type identified by its resolved symbol.
    Struct(SymbolId),
    /// A nominal enum type identified by its resolved symbol (P3.06).
    Enum(SymbolId),
    /// The sealed `Arguments` owned handle (ADR-029): a
    /// compiler-provided owner obtainable only from the OS
    /// operations, or an explicit clone of such a value. It is
    /// distinct from `ProcessOutput`, is not a primitive, has no
    /// constructor, and can never be forged from an integer, a
    /// buffer or any other value.
    Arguments,
    /// The sealed `ProcessOutput` owned handle (ADR-029): a
    /// compiler-provided owner obtainable only from the OS
    /// operations, or an explicit clone of such a value. It is
    /// distinct from `Arguments`, is not a primitive, has no
    /// constructor, and can never be forged from an integer, a
    /// buffer or any other value.
    ProcessOutput,
    /// The sealed `JsonValue` owned handle (ADR-030): a
    /// compiler-provided owner obtainable only from the JSON
    /// operations, or an explicit clone of such a value. It is
    /// distinct from `Arguments`/`ProcessOutput`, is not a
    /// primitive, has no constructor or user-accessible members,
    /// and can never be forged from an integer, a buffer or any
    /// other value.
    JsonValue,
    /// The sealed `Child` owned handle (ADR-031): a
    /// compiler-provided interactive-process owner obtainable
    /// only from `process.spawn`. It is distinct from
    /// `Arguments`/`ProcessOutput`/`JsonValue`, is not a
    /// primitive, has no constructor or user-accessible members,
    /// and can never be forged from an integer, a buffer or any
    /// other value. Unlike the other sealed owners it is
    /// movable but **never cloneable**, including transitively
    /// inside aggregates.
    Child,
    /// A fixed-size array type.
    Array {
        /// Element type.
        element: ArrayElement,
        /// Number of elements.
        length: usize,
    },
    /// Error recovery type.
    Error,
}

impl Type {
    /// Creates a primitive type.
    pub const fn primitive(primitive: Primitive) -> Self {
        Self::Primitive(primitive)
    }

    /// Returns the `bool` type.
    pub const fn bool() -> Self {
        Self::Primitive(Primitive::Bool)
    }

    /// Returns the `int` type.
    pub const fn int() -> Self {
        Self::Primitive(Primitive::Int)
    }

    /// Returns the `void` type.
    pub const fn void() -> Self {
        Self::Primitive(Primitive::Void)
    }

    /// Resolves a type name.
    pub fn from_name(name: &str) -> Option<Self> {
        Primitive::from_name(name).map(Self::Primitive)
    }

    /// Returns the source name, or `<error>` for the recovery type.
    pub fn name(self) -> String {
        match self {
            Self::Primitive(primitive) => primitive.name().to_owned(),
            Self::Struct(symbol) => format!("struct#{symbol}"),
            Self::Enum(symbol) => format!("enum#{symbol}"),
            Self::Arguments => "Arguments".to_owned(),
            Self::ProcessOutput => "ProcessOutput".to_owned(),
            Self::JsonValue => "JsonValue".to_owned(),
            Self::Child => "Child".to_owned(),
            Self::Array { element, length } => format!("[{}; {length}]", element.to_type()),
            Self::Error => "<error>".to_owned(),
        }
    }

    /// Returns the primitive, if this is a primitive type.
    pub const fn as_primitive(self) -> Option<Primitive> {
        match self {
            Self::Primitive(primitive) => Some(primitive),
            Self::Struct(_)
            | Self::Enum(_)
            | Self::Arguments
            | Self::ProcessOutput
            | Self::JsonValue
            | Self::Child
            | Self::Array { .. }
            | Self::Error => None,
        }
    }

    /// Returns the layout for primitives and the sealed handles;
    /// aggregates need struct layouts. The sealed `Arguments`,
    /// `ProcessOutput`, `JsonValue` and `Child` owners have
    /// pointer-sized handle layouts (ADR-029/ADR-030/ADR-031),
    /// exactly like the
    /// `string`/`buffer` handles.
    pub const fn layout(self) -> Option<Layout> {
        match self {
            Self::Primitive(primitive) => Some(primitive.layout()),
            Self::Arguments | Self::ProcessOutput | Self::JsonValue | Self::Child => {
                Some(Layout { size: 8, align: 8 })
            }
            Self::Struct(_) | Self::Enum(_) | Self::Array { .. } | Self::Error => None,
        }
    }

    /// Returns the target layout using `structs` to resolve struct layouts.
    pub fn layout_with(self, structs: &dyn Fn(SymbolId) -> Option<Layout>) -> Option<Layout> {
        match self {
            Self::Primitive(primitive) => Some(primitive.layout()),
            Self::Arguments | Self::ProcessOutput | Self::JsonValue | Self::Child => {
                Some(Layout { size: 8, align: 8 })
            }
            Self::Struct(symbol) | Self::Enum(symbol) => structs(symbol),
            Self::Array { element, length } => {
                let element = match element {
                    ArrayElement::Primitive(primitive) => primitive.layout(),
                    ArrayElement::Struct(symbol) => structs(symbol)?,
                };
                let size = element.size.checked_mul(length)?;
                Some(Layout {
                    size,
                    align: element.align,
                })
            }
            Self::Error => None,
        }
    }

    /// Returns whether this is `void`.
    pub const fn is_void(self) -> bool {
        matches!(self, Self::Primitive(Primitive::Void))
    }

    /// Returns whether this is the error recovery type.
    pub const fn is_error(self) -> bool {
        matches!(self, Self::Error)
    }

    /// Returns whether values of this type are integers.
    pub const fn is_integer(self) -> bool {
        matches!(self, Self::Primitive(primitive) if primitive.is_integer())
    }

    /// Returns whether values of this type are floats.
    pub const fn is_float(self) -> bool {
        matches!(self, Self::Primitive(primitive) if primitive.is_float())
    }

    /// Returns whether values of this type are numeric.
    pub const fn is_numeric(self) -> bool {
        matches!(self, Self::Primitive(primitive) if primitive.is_numeric())
    }

    /// Returns whether values of this type are printable.
    pub const fn is_printable(self) -> bool {
        matches!(self, Self::Primitive(primitive) if primitive.is_printable())
    }

    /// Returns whether this type is a non-void value type.
    pub const fn is_value_type(self) -> bool {
        matches!(self, Self::Primitive(primitive) if primitive.is_value_type())
    }

    /// Returns the ownership category for primitive values.
    pub const fn ownership_category(self) -> OwnershipCategory {
        match self {
            Self::Primitive(Primitive::String | Primitive::Buffer) => OwnershipCategory::Owned,
            Self::Primitive(_) => OwnershipCategory::Copy,
            Self::Struct(_)
            | Self::Enum(_)
            | Self::Arguments
            | Self::ProcessOutput
            | Self::JsonValue
            | Self::Child
            | Self::Array { .. }
            | Self::Error => OwnershipCategory::Owned,
        }
    }
}

impl fmt::Display for Type {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.name())
    }
}
