//! Primitive types, checked integer semantics and type checking for Yom.
//!
//! `yom-types` owns the primitive type representations and layouts, literal
//! range and checked-arithmetic helpers, contextual literal typing, local
//! inference, function signature checking, mutability checks and all-path
//! return checking. It consumes an AST module and its name resolution and
//! produces [`TypeInfo`] side tables plus `E2xxx` diagnostics for HIR lowering.
//!
//! [`IntegerConversion`] classifies exact numeric conversions. Catalog
//! entries neither declare Yom functions nor authorize cross-module transport.

mod check;
mod collection;
mod conversion;
mod layout;
mod literal;
mod ops;
mod primitive;

pub use check::{GenericInstance, GenericParameter, GenericSlot, MAX_GENERIC_INSTANCES};
pub use collection::{CollectionCallInfo, CollectionInfo, CollectionKind, CollectionOp};
pub use conversion::{ConversionMode, IntegerConversion};

pub use check::{
    CanonicalType, CompilerNominal, EffectiveContractClause, EffectiveContracts, EnumInfo,
    EnumPayloadFieldInfo, EnumVariantInfo, EnvOp, ExternalFunctionInfo, ForSourceInfo,
    ForSourceKind, FunctionInfo, INPUT_ERROR_VARIANTS, JSON_ERROR_VARIANTS, MethodInfo,
    NativeFunctionInfo, OsEnum, ProtocolPrimitiveFunction, ProtocolPrimitiveOp, StructFieldInfo,
    StructInfo, TypeCheckResult, TypeInfo, check_module, check_module_with_external,
    check_module_with_external_canonical, check_module_with_native_results, is_reserved_type_name,
};
pub use layout::{
    FieldLayout, HANDLE_LAYOUT, LayoutError, align_up, array_layout, array_slot_layout,
    describe_struct, slot_layout, struct_layout, struct_slot_layout,
};
pub use literal::ConstValue;
pub use ops::{
    ArithmeticError, ArithmeticOp, checked_binary, checked_neg, literal_as_i128,
    negative_literal_fits, unsigned_literal_fits,
};
pub use primitive::{ArrayElement, Layout, OwnershipCategory, Primitive, Type};

/// Maximum number of elements permitted in a fixed-size array type.
///
/// This keeps compiler dataflow and interpreter aggregate tracking bounded;
/// it is a Phase 2 implementation limit rather than a language guarantee.
pub const MAX_ARRAY_LENGTH: usize = 1 << 20;

/// Maximum byte size permitted for a struct or fixed-size array aggregate.
///
/// Layout computation itself remains checked and overflow-free; this limit
/// rejects impractically large aggregates with a user diagnostic before later
/// passes attempt to allocate per-element metadata.
pub const MAX_AGGREGATE_BYTES: usize = 64 * 1024 * 1024;
