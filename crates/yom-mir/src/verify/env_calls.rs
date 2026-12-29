//! Trusted `std.env` operation descriptors and canonical-shape
//! tables for the MIR verifier (ADR-029, argument-bindings
//! checkpoint).
//!
//! The parameter modes and canonical signature come from the one
//! descriptor table in `yom-types` ([`EnvOp::modes`] and
//! [`EnvOp::signature`]); this module only projects that canonical
//! signature into MIR types through the granted enum symbols and
//! independently states the reviewed canonical shapes the verifier
//! requires. Nothing here infers a grant from a module path, a
//! function name or any other spelling: authority comes only from
//! the [`EnvGrants`] context the driver built from the validated
//! catalog.

use std::collections::HashMap;

use yom_resolve::SymbolId;
use yom_source::SourceSpan;
use yom_types::{CanonicalType, EnvOp, Layout, OsEnum, Primitive, Type, align_up, slot_layout};

use crate::ir::{MirEnum, ParamMode};

/// Trusted verifier context for the private `std.env` operations
/// (ADR-029): the validated wrapper functions that may call them,
/// and the canonical enum symbols the operations produce and
/// consume. The driver builds this from the validated catalog
/// after symbol remapping; default verification
/// ([`super::verify_module`]) carries no grants at all, so every
/// `CallTarget::Env` instruction is rejected there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EnvGrants {
    /// Trusted wrapper function symbol to the single env operation
    /// that wrapper may call. An env operation is authorized only
    /// inside the function whose symbol maps to exactly that
    /// operation here.
    pub wrappers: HashMap<SymbolId, EnvOp>,
    /// Symbol of the canonical `EnvError` enum in the module being
    /// verified.
    pub env_error: SymbolId,
    /// Symbol of the canonical `Result[Arguments, EnvError]`
    /// specialization in the module being verified.
    pub args_result: SymbolId,
    /// Symbol of the canonical `Option[string]` specialization in
    /// the module being verified.
    pub string_option: SymbolId,
}

/// The materialized return shape of one env operation: `void` for
/// `Append`, one exact MIR type for the other operations when the
/// granted symbols are available, and `Unavailable` when no grant
/// context can name the canonical result type (the missing grant
/// is then the operative diagnostic).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum EnvReturnShape {
    /// The operation returns `void` and takes no destination.
    Void,
    /// The operation returns exactly this MIR type.
    Type(Type),
    /// The canonical result needs a granted symbol that this
    /// verification context does not have.
    Unavailable,
}

/// One env operation projected into the ordinary function-call
/// path: materialized parameter types, the descriptor modes, and
/// the canonical signature they were projected from (kept so the
/// verifier can cross-check the descriptor against the reviewed
/// ADR-029 signature instead of trusting it blindly).
pub(super) struct EnvDescriptor {
    /// Materialized MIR parameter types in source order.
    pub(super) params: Vec<Type>,
    /// Parameter modes from [`EnvOp::modes`].
    pub(super) modes: Vec<ParamMode>,
    /// Parameter modes carried by [`EnvOp::signature`]; the
    /// verifier requires them to agree with `modes`.
    pub(super) signature_modes: Vec<ParamMode>,
    /// Canonical parameter types from [`EnvOp::signature`].
    pub(super) canonical_params: Vec<CanonicalType>,
    /// Canonical return type from [`EnvOp::signature`].
    pub(super) canonical_return: CanonicalType,
    /// Materialized return shape.
    pub(super) return_type: EnvReturnShape,
}

/// The private intrinsic spelling of `op`, for diagnostics.
/// Delegates to [`EnvOp::name`], the single source of the
/// spellings, so this module keeps no second spelling table.
pub(super) const fn op_spelling(op: EnvOp) -> &'static str {
    op.name()
}

/// The reviewed ADR-029 canonical signature of `op`: `(params,
/// result)`. The verifier compares the `yom-types` descriptor
/// against this table, so a descriptor drift is `E9000` invalid
/// MIR rather than a silently different call contract.
pub(super) fn expected_canonical(op: EnvOp) -> (Vec<CanonicalType>, CanonicalType) {
    match op {
        EnvOp::Args => (
            Vec::new(),
            CanonicalType::Result(
                Box::new(CanonicalType::Arguments),
                Box::new(CanonicalType::Os(OsEnum::EnvError)),
            ),
        ),
        EnvOp::EmptyArgs => (Vec::new(), CanonicalType::Arguments),
        EnvOp::Append => (
            vec![
                CanonicalType::Arguments,
                CanonicalType::Primitive(Primitive::String),
            ],
            CanonicalType::Primitive(Primitive::Void),
        ),
        EnvOp::Count => (
            vec![CanonicalType::Arguments],
            CanonicalType::Primitive(Primitive::Int),
        ),
        EnvOp::At => (
            vec![
                CanonicalType::Arguments,
                CanonicalType::Primitive(Primitive::Int),
            ],
            CanonicalType::Option(Box::new(CanonicalType::Primitive(Primitive::String))),
        ),
    }
}

/// Projects one canonical type into its MIR type through the
/// granted enum symbols. Only the shapes the env operations use
/// materialize; anything else returns `None`.
fn materialize(canonical: &CanonicalType, grants: Option<&EnvGrants>) -> Option<Type> {
    match canonical {
        CanonicalType::Primitive(primitive) => Some(Type::Primitive(*primitive)),
        CanonicalType::Arguments => Some(Type::Arguments),
        CanonicalType::ProcessOutput => Some(Type::ProcessOutput),
        CanonicalType::Os(OsEnum::EnvError) => {
            grants.map(|granted| Type::Enum(granted.env_error))
        }
        CanonicalType::Option(payload)
            if matches!(payload.as_ref(), CanonicalType::Primitive(Primitive::String)) =>
        {
            grants.map(|granted| Type::Enum(granted.string_option))
        }
        CanonicalType::Result(success, error)
            if matches!(success.as_ref(), CanonicalType::Arguments)
                && matches!(error.as_ref(), CanonicalType::Os(OsEnum::EnvError)) =>
        {
            grants.map(|granted| Type::Enum(granted.args_result))
        }
        _ => None,
    }
}

/// Builds the [`EnvDescriptor`] for `op` from the shared
/// `yom-types` table, materializing canonical types through
/// `grants` when a grant context is present.
pub(super) fn descriptor(
    op: EnvOp,
    span: SourceSpan,
    grants: Option<&EnvGrants>,
) -> EnvDescriptor {
    let signature = op.signature(span);
    let params = signature
        .params
        .iter()
        .map(|canonical| materialize(canonical, grants).unwrap_or(Type::Error))
        .collect();
    let return_type = match &signature.return_type {
        CanonicalType::Primitive(Primitive::Void) => EnvReturnShape::Void,
        canonical => materialize(canonical, grants)
            .map_or(EnvReturnShape::Unavailable, EnvReturnShape::Type),
    };
    EnvDescriptor {
        params,
        modes: op.modes().to_vec(),
        signature_modes: signature.param_modes,
        canonical_params: signature.params,
        canonical_return: signature.return_type,
        return_type,
    }
}

/// Validates the granted canonical enums that the operations in
/// use need. `check_env_error`/`check_args_result` are set when an
/// `Args` wrapper or call is present, `check_string_option` when
/// an `At` wrapper or call is present; each enabled role must
/// resolve through its granted symbol to an enum with the exact
/// reviewed variants (names, tags, payload order/types), physical
/// layout and copyability. Returns one message per defect; the
/// caller reports them as spanless `E9000` diagnostics, like the
/// other enum-metadata checks.
pub(super) fn validate_canonical_shapes(
    enums: &HashMap<SymbolId, MirEnum>,
    grants: &EnvGrants,
    check_env_error: bool,
    check_args_result: bool,
    check_string_option: bool,
) -> Vec<String> {
    let mut errors = Vec::new();
    if grants.env_error == grants.args_result
        || grants.env_error == grants.string_option
        || grants.args_result == grants.string_option
    {
        errors.push(
            "env grant symbol collision: `EnvError`, `Result[Arguments, EnvError]` and \
             `Option[string]` must be three distinct symbols"
                .to_owned(),
        );
    }
    if check_env_error {
        let expected = [
            ("InvalidName", 0, Vec::new()),
            ("InvalidText", 1, Vec::new()),
            ("Io", 2, Vec::new()),
        ];
        validate_role(
            enums,
            grants.env_error,
            "EnvError",
            &expected,
            true,
            &mut errors,
        );
    }
    if check_args_result {
        let expected = [
            ("Ok", 0, vec![Type::Arguments]),
            ("Err", 1, vec![Type::Enum(grants.env_error)]),
        ];
        validate_role(
            enums,
            grants.args_result,
            "Result[Arguments, EnvError]",
            &expected,
            false,
            &mut errors,
        );
    }
    if check_string_option {
        let expected = [
            ("None", 0, Vec::new()),
            ("Some", 1, vec![Type::primitive(Primitive::String)]),
        ];
        validate_role(
            enums,
            grants.string_option,
            "Option[string]",
            &expected,
            false,
            &mut errors,
        );
    }
    errors
}

/// Validates one granted enum role against its expected variants,
/// copyability and physical layout (4-byte tag plus the aligned
/// payload union, recomputed from the expected payload types with
/// the same slot rules as the generic enum-metadata check).
fn validate_role(
    enums: &HashMap<SymbolId, MirEnum>,
    symbol: SymbolId,
    role: &str,
    expected_variants: &[(&str, u32, Vec<Type>)],
    expected_copyable: bool,
    errors: &mut Vec<String>,
) {
    let Some(actual) = enums.get(&symbol) else {
        errors.push(format!(
            "env grant `{role}` symbol {symbol} is not present in the module enums"
        ));
        return;
    };
    if actual.variants.len() != expected_variants.len() {
        errors.push(format!(
            "env grant `{role}` has {} variant(s), expected {}",
            actual.variants.len(),
            expected_variants.len()
        ));
    }
    for (index, (variant, (name, discriminant, payload))) in actual
        .variants
        .iter()
        .zip(expected_variants.iter())
        .enumerate()
    {
        if variant.name != *name {
            errors.push(format!(
                "env grant `{role}` variant {index} is named `{}`, expected `{name}`",
                variant.name
            ));
        }
        if variant.discriminant != *discriminant {
            errors.push(format!(
                "env grant `{role}` variant `{name}` has discriminant {}, expected {discriminant}",
                variant.discriminant
            ));
        }
        if variant.payload.len() != payload.len() {
            errors.push(format!(
                "env grant `{role}` variant `{name}` has {} payload field(s), expected {}",
                variant.payload.len(),
                payload.len()
            ));
        }
        for (field_index, (field, expected_ty)) in
            variant.payload.iter().zip(payload.iter()).enumerate()
        {
            if field.ty != *expected_ty {
                errors.push(format!(
                    "env grant `{role}` variant `{name}` field {field_index} has type \
                     `{}`, expected `{expected_ty}`",
                    field.ty
                ));
            }
        }
    }
    if actual.copyable != expected_copyable {
        errors.push(format!(
            "env grant `{role}` copyable {} does not match expected {expected_copyable}",
            actual.copyable
        ));
    }
    // Physical layout recomputed from the expected payload types:
    // every payload field occupies its slot layout inside the
    // aligned union after the 4-byte tag.
    let mut max_align = 1usize;
    let mut layouts_valid = true;
    let mut slot_layouts: Vec<Vec<Option<Layout>>> = Vec::with_capacity(expected_variants.len());
    for (_, _, payload) in expected_variants {
        let mut variant_layouts = Vec::with_capacity(payload.len());
        for ty in payload {
            match slot_layout(*ty) {
                Ok(layout) => {
                    max_align = max_align.max(layout.align);
                    variant_layouts.push(Some(layout));
                }
                Err(error) => {
                    layouts_valid = false;
                    errors.push(format!(
                        "env grant `{role}` payload type `{ty}` has no valid layout: {error}"
                    ));
                    variant_layouts.push(None);
                }
            }
        }
        slot_layouts.push(variant_layouts);
    }
    if !layouts_valid {
        return;
    }
    let expected_payload_offset = match align_up(4, max_align) {
        Ok(offset) => offset,
        Err(error) => {
            errors.push(format!(
                "env grant `{role}` has an invalid payload offset: {error}"
            ));
            return;
        }
    };
    let mut payload_size = 0usize;
    let mut expected_offsets: Vec<Vec<usize>> = Vec::with_capacity(slot_layouts.len());
    for variant_layouts in &slot_layouts {
        let mut cursor = expected_payload_offset;
        let mut offsets = Vec::with_capacity(variant_layouts.len());
        for layout in variant_layouts.iter().flatten() {
            match align_up(cursor, layout.align) {
                Ok(aligned) => {
                    offsets.push(aligned);
                    match aligned.checked_add(layout.size) {
                        Some(end) => cursor = end,
                        None => {
                            errors.push(format!(
                                "env grant `{role}` physical layout overflows"
                            ));
                            return;
                        }
                    }
                }
                Err(error) => {
                    errors.push(format!(
                        "env grant `{role}` has an invalid payload offset: {error}"
                    ));
                    return;
                }
            }
        }
        payload_size = payload_size.max(cursor - expected_payload_offset);
        expected_offsets.push(offsets);
    }
    let expected_align = max_align.max(4);
    let expected_size = match expected_payload_offset
        .checked_add(payload_size)
        .and_then(|end| align_up(end, expected_align).ok())
    {
        Some(size) => size,
        None => {
            errors.push(format!("env grant `{role}` physical layout overflows"));
            return;
        }
    };
    if actual.payload_offset != expected_payload_offset {
        errors.push(format!(
            "env grant `{role}` payload offset {} does not match expected {expected_payload_offset}",
            actual.payload_offset
        ));
    }
    if actual.layout.align != expected_align {
        errors.push(format!(
            "env grant `{role}` layout alignment {} does not match expected {expected_align}",
            actual.layout.align
        ));
    }
    if actual.layout.size != expected_size {
        errors.push(format!(
            "env grant `{role}` layout size {} does not match expected {expected_size}",
            actual.layout.size
        ));
    }
    for (variant, offsets) in actual.variants.iter().zip(expected_offsets.iter()) {
        for (field_index, (field, expected_offset)) in
            variant.payload.iter().zip(offsets.iter()).enumerate()
        {
            if field.offset != *expected_offset {
                errors.push(format!(
                    "env grant `{role}` variant `{}` field {field_index} offset {} does not match expected {expected_offset}",
                    variant.name, field.offset
                ));
            }
        }
    }
}
