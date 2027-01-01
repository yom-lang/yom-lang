//! MIR verifier: the only constructor of [`VerifiedMir`].

use std::collections::{HashMap, HashSet, VecDeque};

use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_hir::CallTarget;
use yom_resolve::SymbolId;
use yom_source::SourceSpan;
use yom_types::{
    ArrayElement, ConstValue, EnvOp, Layout, MAX_AGGREGATE_BYTES, MAX_ARRAY_LENGTH, Primitive,
    Type, align_up, array_slot_layout, slot_layout, struct_slot_layout,
};

use crate::borrow::{BorrowMarker, expected_borrows};
use crate::ir::{
    BasicBlock, BinaryOp, Instruction, InstructionKind, LocalId, MAX_CONTRACT_DETAIL_INPUTS,
    MirFunction, MirModule, Operand, ParamMode, Terminator, TerminatorKind, UnaryOp,
    is_valid_contract_detail_label,
};

mod borrow_lifetimes;
mod collections;
mod env_calls;
mod iteration;

pub use collections::CollectionFacts;
pub use env_calls::EnvGrants;

/// Grants for validated native-package foreign calls (ADR-034):
/// the exact virtual symbol spans built from
/// descriptor/target/ABI/digest-validated native exports.
///
/// Trust boundary: the boundary is at the Yom-source level. Rust
/// crates calling `yom-mir` are trusted compiler code (exactly like
/// callers of [`verify_module`] on synthetic MIR), and the driver is
/// the only production constructor of grants; tests may also
/// construct them. Yom source cannot construct grants or
/// `CallTarget::Foreign` instructions: ordinary lowering only
/// produces a foreign target from a driver-supplied mapping, and
/// default/env-only verification (empty grants) rejects every
/// [`CallTarget::Foreign`] as `E9000`.
///
/// A signature grant alone never authorizes a call's destination:
/// trusted callers also bind the canonical merged `Result` symbol
/// for each successful primitive with
/// [`ForeignGrants::with_result_symbols`]. A missing or mismatched
/// binding rejects the call even when the destination type merely
/// has the same layout as the canonical result.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ForeignGrants {
    signatures: HashMap<SourceSpan, ForeignSignature>,
    result_symbols: HashMap<Primitive, SymbolId>,
}

/// Explicit ABI semantics, including the two distinct one-string ABIs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ForeignSignature {
    /// Schema 1: one string, unsigned output with checked conversion.
    LegacyCount,
    /// Schema 2: mixed read arguments and signed output.
    Signed(SignedParams),
    /// Schema 3: one bounded, caller-owned output.
    Owned(OwnedSignature),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwnedSignature {
    inputs: SignedParams,
    result: Primitive,
    capacity: u32,
}

/// Bounded and validated once at import. No per-call parameter allocation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SignedParams {
    params: [Primitive; ForeignSignature::MAX_PARAMS],
    len: usize,
}

impl ForeignSignature {
    /// Maximum supported source arity, before string expansion.
    pub const MAX_PARAMS: usize = 4;

    /// Constructs a schema 2 grant only for the reviewed primitive subset.
    pub fn signed(params: &[Primitive]) -> Option<Self> {
        Self::inputs(params, false).map(Self::Signed)
    }

    /// Construct a schema 3 grant without widening the schema 2 subset.
    pub fn owned(params: &[Primitive], result: Primitive, capacity: u32) -> Option<Self> {
        if !matches!(result, Primitive::String | Primitive::Buffer)
            || !(1..=16_777_216).contains(&capacity)
        {
            return None;
        }
        Some(Self::Owned(OwnedSignature {
            inputs: Self::inputs(params, true)?,
            result,
            capacity,
        }))
    }

    fn inputs(params: &[Primitive], buffers: bool) -> Option<SignedParams> {
        if !(1..=Self::MAX_PARAMS).contains(&params.len())
            || !params.iter().all(|p| {
                matches!(p, Primitive::String | Primitive::Int)
                    || (buffers && *p == Primitive::Buffer)
            })
        {
            return None;
        }
        let mut slots = [Primitive::Int; Self::MAX_PARAMS];
        slots[..params.len()].copy_from_slice(params);
        Some(SignedParams {
            params: slots,
            len: params.len(),
        })
    }

    /// Exact type of the successful Result payload.
    pub fn result(self) -> Primitive {
        match self {
            Self::Owned(p) => p.result,
            _ => Primitive::Int,
        }
    }

    /// Scratch bytes for owned outputs; scalar outputs use a stack slot.
    pub fn capacity(self) -> Option<u32> {
        match self {
            Self::Owned(p) => Some(p.capacity),
            _ => None,
        }
    }

    /// Ordered Yom argument types for checking and ABI expansion.
    pub fn params(&self) -> &[Primitive] {
        match self {
            Self::LegacyCount => &[Primitive::String],
            Self::Signed(p) => &p.params[..p.len],
            Self::Owned(p) => &p.inputs.params[..p.inputs.len],
        }
    }
}

impl ForeignGrants {
    /// Builds the grant set from the driver's validated virtual
    /// symbol spans.
    pub fn new(spans: impl IntoIterator<Item = SourceSpan>) -> Self {
        Self::typed(
            spans
                .into_iter()
                .map(|span| (span, ForeignSignature::LegacyCount)),
        )
    }

    /// Binds each driver-created virtual symbol to its declared ABI.
    pub fn typed(exports: impl IntoIterator<Item = (SourceSpan, ForeignSignature)>) -> Self {
        Self {
            signatures: exports.into_iter().collect(),
            result_symbols: HashMap::new(),
        }
    }

    /// Binds each successful primitive to the trusted canonical
    /// merged `Result[success, int]` symbol a foreign call returning
    /// that primitive must use as its destination. Trusted Rust
    /// callers only (the driver binds from its merged graph); the
    /// map is retained privately in the grants and through
    /// [`VerifiedMir`]. Without a binding for a call's successful
    /// primitive, verification rejects the call's destination.
    pub fn with_result_symbols(mut self, symbols: HashMap<Primitive, SymbolId>) -> Self {
        self.result_symbols = symbols;
        self
    }

    /// Whether `span` is exactly a granted foreign symbol span.
    pub fn allows(&self, span: SourceSpan) -> bool {
        self.signatures.contains_key(&span)
    }
}

/// An opaque token proving that a [`MirModule`] passed [`verify_module`].
///
/// Codegen and the MIR interpreter accept only this token; its field is
/// private so malformed MIR cannot bypass verification.
#[derive(Clone, Debug)]
pub struct VerifiedMir {
    module: MirModule,
    foreign: ForeignGrants,
}

impl VerifiedMir {
    /// Returns the exact signature used to verify this foreign call target.
    pub fn foreign_signature(&self, span: SourceSpan) -> Option<ForeignSignature> {
        self.foreign.signatures.get(&span).copied()
    }

    /// Returns the verified MIR module.
    pub fn module(&self) -> &MirModule {
        &self.module
    }
}

/// Verifies `module` and returns the opaque [`VerifiedMir`] token on success.
///
/// Verification checks module/function/local/block/parameter structure,
/// instruction operand and destination types, constant ranges, call
/// signatures, terminator targets, return types and definite initialization on
/// every path from entry (including loops and joins). User-call borrow
/// markers (P3.02) are checked structurally against the resolved signature
/// in every block, including unreachable ones. Reachable uses of expired
/// handle projections loaded by `FieldLoad`/`IndexLoad` are rejected by
/// the borrow-lifetime analysis (P3.03; see `borrow_lifetimes`), as are
/// reachable calls whose distinct local operands alias the same root
/// while at least one operand is exclusive (`mut`, a mutable receiver,
/// `take`, or `buffer_push` argument 0; P3.04). Borrow escapes
/// (P3.05) are rejected with `E9000` as well: at a reachable
/// `Return`, a live derived handle may not be returned by value and
/// an exclusive parameter slot may not hold a derived or expired
/// handle that copy-back would carry to the caller, dropping a
/// derived handle is rejected at the `Drop`, and — structurally,
/// in every block including unreachable ones — a borrowed handle
/// parameter (`Read`/`Mut`/`MutReceiver`, never `Take` or a scalar)
/// may not be returned directly. Private `std.env`/`std.fs`/
/// `std.json` operations (ADR-029/ADR-030) project the ordinary
/// call window only under a grant context (see
/// [`verify_module_with_env`]): outside their granted wrapper they
/// are rejected, and inside one their descriptor modes,
/// borrow-marker window, destination and canonical enum shapes
/// are checked exactly. Malformed
/// MIR is reported as `E9000` diagnostics. Unreachable blocks are allowed
/// when they are structurally and type-correct, but reads inside them are
/// not subject to the reachable-path initialization or lifetime analyses.
pub fn verify_module(module: &MirModule) -> Result<VerifiedMir, Vec<Diagnostic>> {
    verify_module_with_grants(module, None, &ForeignGrants::default())
}

/// Verifies `module` with a trusted `std.env`/`std.fs`/`std.json`/`std.process`
/// grant context (ADR-029, argument-bindings checkpoint, the
/// P5.11/P5.13 production integration and the P5.15 production
/// JSON integration of ADR-030) and returns the same
/// opaque [`VerifiedMir`] token as [`verify_module`] on success.
///
/// In addition to every check [`verify_module`] performs, a
/// `CallTarget::Env` instruction is accepted only inside the
/// granted wrapper function for exactly that operation, with the
/// reviewed descriptor arity, modes, borrow-marker window and
/// destination, and with the granted canonical enums present at
/// their exact ADR-029/ADR-030 shapes. Every other env target — including
/// a well-shaped forgery in an ordinary function — is `E9000`
/// invalid MIR. Default verification through [`verify_module`]
/// has no grants and rejects every env target.
pub fn verify_module_with_env(
    module: &MirModule,
    grants: &EnvGrants,
) -> Result<VerifiedMir, Vec<Diagnostic>> {
    verify_module_with_grants(module, Some(grants), &ForeignGrants::default())
}

/// Verifies `module` with optional trusted env grants plus native
/// foreign grants (ADR-034) and returns the same opaque
/// [`VerifiedMir`] token on success. The driver is the only
/// production caller; the trust boundary is the Yom-source level
/// (see [`ForeignGrants`]).
///
/// A `CallTarget::Foreign(span)` instruction is accepted only when
/// `span` is exactly granted, initialized arguments match its
/// declared signature, and its destination is the trusted bound
/// canonical `Result[T, int]` symbol for its granted T while
/// retaining that canonical shape. Other targets — including
/// a forged span in an otherwise well-shaped call — is `E9000`.
/// [`verify_module`] and [`verify_module_with_env`] pass empty
/// foreign grants, so they reject every foreign call.
pub fn verify_module_with_grants(
    module: &MirModule,
    env: Option<&EnvGrants>,
    foreign: &ForeignGrants,
) -> Result<VerifiedMir, Vec<Diagnostic>> {
    verify_module_with_facts(module, env, foreign, &CollectionFacts::default())
}

/// Verify with independent checker identities in the module's symbol space.
/// Collection operations returning Option require both bindings; entry points
/// without facts reject those operations. Conflicts reject the entire context
/// before inspecting MIR, even when the conflicting symbols are unused.
pub fn verify_module_with_facts(
    module: &MirModule,
    env: Option<&EnvGrants>,
    foreign: &ForeignGrants,
    facts: &CollectionFacts,
) -> Result<VerifiedMir, Vec<Diagnostic>> {
    if facts.invalid {
        return Err(vec![Diagnostic::error(
            DiagnosticCode::INVALID_MIR,
            "conflicting collection identity facts",
        )]);
    }
    let mut verifier = Verifier::new_with_grants(env.cloned(), foreign.clone(), facts.clone());
    verifier.verify(module);
    if verifier.diagnostics.is_empty() {
        Ok(VerifiedMir {
            module: module.clone(),
            foreign: verifier.foreign_grants,
        })
    } else {
        Err(verifier.diagnostics)
    }
}

#[derive(Clone, Debug)]
struct FunctionSig {
    name: String,
    params: Vec<Type>,
    param_modes: Vec<ParamMode>,
    return_type: Type,
}

struct Verifier {
    signatures: HashMap<SymbolId, FunctionSig>,
    structs: HashMap<SymbolId, crate::ir::MirStruct>,
    enums: HashMap<SymbolId, crate::ir::MirEnum>,
    diagnostics: Vec<Diagnostic>,
    /// Function symbols claimed as resource destruction hooks
    /// (ADR-021), from either side of the verified correspondence.
    resource_hooks: HashSet<SymbolId>,
    /// Trusted `std.env` grant context (ADR-029), or `None` for
    /// default verification, which grants no env operations.
    env_grants: Option<EnvGrants>,
    /// Driver-only native foreign grants (ADR-034); empty outside
    /// [`verify_module_with_grants`], rejecting every foreign call.
    foreign_grants: ForeignGrants,
    collection_facts: CollectionFacts,
    untrusted_types: Option<HashSet<Type>>,
    /// Locals used as read-only loop bindings by `IterNext` in the
    /// function currently being verified (ADR-041). They share the
    /// borrowed-local representation with mutable projections, so the
    /// verifier tracks this distinct identity explicitly.
    read_loop_bindings: HashSet<LocalId>,
    /// Read loop bindings plus transitive handle views derived from them
    /// through `FieldLoad`/`IndexLoad`; mutation through any of these views
    /// is rejected.
    read_derived_views: HashSet<LocalId>,
}

/// The module's nominal metadata maps, passed together to the flow and
/// borrow-lifetime analyses.
#[derive(Clone, Copy)]
pub(super) struct NominalMaps<'a> {
    structs: &'a HashMap<SymbolId, crate::ir::MirStruct>,
    enums: &'a HashMap<SymbolId, crate::ir::MirEnum>,
}

impl Verifier {
    fn new_with_grants(
        env_grants: Option<EnvGrants>,
        foreign_grants: ForeignGrants,
        collection_facts: CollectionFacts,
    ) -> Self {
        Self {
            signatures: HashMap::new(),
            structs: HashMap::new(),
            enums: HashMap::new(),
            diagnostics: Vec::new(),
            resource_hooks: HashSet::new(),
            env_grants,
            foreign_grants,
            collection_facts,
            untrusted_types: None,
            read_loop_bindings: HashSet::new(),
            read_derived_views: HashSet::new(),
        }
    }

    fn error(&mut self, span: SourceSpan, message: impl Into<String>) {
        self.diagnostics.push(
            Diagnostic::error(
                DiagnosticCode::INVALID_MIR,
                format!("internal compiler error: invalid MIR: {}", message.into()),
            )
            .with_span(span),
        );
    }

    fn error_spanless(&mut self, message: impl Into<String>) {
        self.diagnostics.push(Diagnostic::error(
            DiagnosticCode::INVALID_MIR,
            format!("internal compiler error: invalid MIR: {}", message.into()),
        ));
    }

    fn verify(&mut self, module: &MirModule) {
        let mut function_names = HashSet::new();
        let mut test_names = HashSet::new();
        let mut struct_symbols = HashSet::new();
        for structure in &module.structs {
            if !struct_symbols.insert(structure.symbol) {
                self.error_spanless(format!(
                    "duplicate struct symbol {} (`{}`)",
                    structure.symbol, structure.name
                ));
            } else {
                self.structs.insert(structure.symbol, structure.clone());
            }
        }
        let mut enum_symbols = HashSet::new();
        for enumeration in &module.enums {
            if !enum_symbols.insert(enumeration.symbol) {
                self.error_spanless(format!(
                    "duplicate enum symbol {} (`{}`)",
                    enumeration.symbol, enumeration.name
                ));
            } else {
                self.enums.insert(enumeration.symbol, enumeration.clone());
            }
        }
        self.validate_struct_metadata(&module.structs);
        self.validate_enum_metadata(&module.enums);
        self.validate_nominal_cycles(&module.structs, &module.enums);
        self.validate_resource_hooks(module);

        // Pass 1: validate headers and collect callable signatures.
        for function in &module.functions {
            let signature = self.precheck_header(function);
            if !function_names.insert(function.name.clone()) {
                let span = function.span;
                let name = function.name.clone();
                self.error(span, format!("duplicate function name `{name}`"));
            }
            match function.symbol {
                None => {
                    let span = function.span;
                    let name = function.name.clone();
                    self.error(
                        span,
                        format!("module function `{name}` has no resolved symbol"),
                    );
                }
                Some(symbol) => match self.signatures.entry(symbol) {
                    std::collections::hash_map::Entry::Occupied(_) => {
                        let span = function.span;
                        self.error(span, format!("duplicate function symbol {symbol}"));
                    }
                    std::collections::hash_map::Entry::Vacant(entry) => {
                        if let Some(signature) = signature {
                            entry.insert(signature);
                        }
                    }
                },
            }
        }
        for test in &module.tests {
            if test.function.symbol.is_some() {
                let span = test.span;
                self.error(span, "test function must not have a module symbol");
            }
            if !test.function.params.is_empty() {
                let span = test.span;
                self.error(span, "test function must not have parameters");
            }
            if !test.function.return_type.is_void() {
                let span = test.span;
                self.error(span, "test function must return void");
            }
            if !test_names.insert(test.name.clone()) {
                let span = test.span;
                let name = test.name.clone();
                self.error(span, format!("duplicate test name `{name}`"));
            }
            let _ = self.precheck_header(&test.function);
        }

        // Granted `std.env` wrappers and the canonical enums they
        // need are validated against the complete signature and
        // enum tables before any body is checked (ADR-029).
        self.validate_env_grants(module);

        // Pass 2: verify bodies against the complete signature table.
        for function in &module.functions {
            self.verify_body(function);
        }
        for test in &module.tests {
            self.verify_body(&test.function);
        }
    }

    fn precheck_header(&mut self, function: &MirFunction) -> Option<FunctionSig> {
        if !function.return_type.is_void()
            && let Err(reason) = self.check_type_storage(function.return_type)
        {
            let span = function.span;
            let name = function.name.clone();
            self.error(
                span,
                format!("function `{name}` has an invalid return type: {reason}"),
            );
        }
        if function.name.is_empty() {
            let span = function.span;
            self.error(span, "function has an empty name");
        }
        for (index, local) in function.locals.iter().enumerate() {
            let storage_reason = self.check_type_storage(local.ty).err();
            let valid = !local.ty.is_error() && !local.ty.is_void() && storage_reason.is_none();
            if !valid {
                let span = local.span.unwrap_or(function.span);
                let ty = local.ty;
                match storage_reason {
                    Some(reason) => self.error(
                        span,
                        format!("local %{index} has invalid type `{ty}`: {reason}"),
                    ),
                    None => self.error(span, format!("local %{index} has invalid type `{ty}`")),
                }
            }
        }
        if function.blocks.is_empty() {
            let span = function.span;
            let name = function.name.clone();
            self.error(span, format!("function `{name}` has no basic blocks"));
        }

        let mut seen = HashSet::new();
        let mut param_types = Vec::with_capacity(function.params.len());
        let mut param_modes = Vec::with_capacity(function.params.len());
        for (position, param) in function.params.iter().enumerate() {
            let index = param.index();
            if index >= function.locals.len() {
                let span = function.span;
                self.error(span, format!("parameter {param} is not a defined local"));
                param_types.push(Type::Error);
                param_modes.push(ParamMode::Read);
                continue;
            }
            if !seen.insert(index) {
                let span = function.span;
                self.error(span, format!("parameter {param} is listed more than once"));
            }
            if !function.locals[index].is_param {
                let span = function.locals[index].span.unwrap_or(function.span);
                self.error(span, format!("parameter {param} is not marked `is_param`"));
            }
            if function.locals[index].is_borrowed {
                let span = function.locals[index].span.unwrap_or(function.span);
                self.error(
                    span,
                    format!("parameter {param} has inconsistent mode metadata: `is_borrowed` set"),
                );
            }
            // Shared mode-metadata rules (review B4): exclusive modes
            // (`Mut`/`MutReceiver`) are mutable bindings, read/`take`
            // parameters are not, and a mutable receiver may only be
            // the first (receiver) parameter.
            let local = &function.locals[index];
            let expected_mutable = local.param_mode.is_exclusive();
            if local.mutable != expected_mutable {
                let span = local.span.unwrap_or(function.span);
                self.error(
                    span,
                    format!(
                        "parameter {param} has inconsistent mode metadata: mutable={} for mode {:?}",
                        local.mutable, local.param_mode
                    ),
                );
            }
            if local.param_mode == ParamMode::MutReceiver && position != 0 {
                let span = local.span.unwrap_or(function.span);
                self.error(
                    span,
                    format!(
                        "parameter {param} has inconsistent mode metadata: receiver mode outside position 0"
                    ),
                );
            }
            param_types.push(function.locals[index].ty);
            param_modes.push(function.locals[index].param_mode);
        }
        for (index, local) in function.locals.iter().enumerate() {
            if local.is_param && !seen.contains(&index) {
                let span = local.span.unwrap_or(function.span);
                self.error(
                    span,
                    format!("local %{index} is marked `is_param` but is not listed in params"),
                );
            }
            if !local.is_param && local.param_mode != ParamMode::Read {
                let span = local.span.unwrap_or(function.span);
                self.error(
                    span,
                    format!(
                        "local %{index} has inconsistent mode metadata: non-parameter with mode {:?}",
                        local.param_mode
                    ),
                );
            }
        }

        Some(FunctionSig {
            name: function.name.clone(),
            params: param_types,
            param_modes,
            return_type: function.return_type,
        })
    }

    fn validate_struct_metadata(&mut self, structures: &[crate::ir::MirStruct]) {
        let mut errors = Vec::new();
        for structure in structures {
            if let Some(collection) = &structure.collection {
                if !structure.fields.is_empty()
                    || structure.destruction_hook.is_some()
                    || structure.copyable
                    || structure.layout != (Layout { size: 8, align: 8 })
                {
                    errors.push(format!(
                        "collection `{}` metadata must be an empty non-Copy 8-byte handle without a destruction hook",
                        structure.name
                    ));
                }
                if collection.arguments.len() != collection.kind.arity() {
                    errors.push(format!(
                        "collection `{}` has {} type argument(s), expected {}",
                        structure.name,
                        collection.arguments.len(),
                        collection.kind.arity()
                    ));
                }
                for argument in &collection.arguments {
                    if argument.is_error() || argument.is_void() {
                        errors.push(format!(
                            "collection `{}` has an invalid type argument `{argument}`",
                            structure.name
                        ));
                    } else if let Err(reason) = self.check_type_storage(*argument) {
                        errors.push(format!(
                            "collection `{}` type argument `{argument}` has invalid storage: {reason}",
                            structure.name
                        ));
                    }
                    let mut visiting = HashSet::new();
                    if self.type_contains_resource(*argument, &mut visiting) {
                        errors.push(format!(
                            "collection `{}` type argument `{argument}` stores a resource; nested resource storage is invalid",
                            structure.name
                        ));
                    }
                }
                continue;
            }
            if structure.layout.align == 0 || !structure.layout.align.is_power_of_two() {
                errors.push(format!(
                    "struct `{}` has invalid layout alignment {}",
                    structure.name, structure.layout.align
                ));
                continue;
            }
            if structure.layout.size > MAX_AGGREGATE_BYTES {
                errors.push(format!(
                    "struct `{}` layout size {} exceeds the Phase 2 limit",
                    structure.name, structure.layout.size
                ));
            }
            let mut field_types = Vec::with_capacity(structure.fields.len());
            let mut field_ranges = Vec::with_capacity(structure.fields.len());
            let mut types_valid = true;
            for (index, field) in structure.fields.iter().enumerate() {
                if structure.fields[..index]
                    .iter()
                    .any(|previous| previous.name == field.name)
                {
                    errors.push(format!(
                        "struct `{}` has duplicate field `{}`",
                        structure.name, field.name
                    ));
                }
                field_types.push(field.ty);
                let field_layout = match self.check_type_storage(field.ty) {
                    Ok(layout) => layout,
                    Err(reason) => {
                        types_valid = false;
                        errors.push(format!(
                            "struct `{}` field `{}` has invalid type or layout: {reason}",
                            structure.name, field.name
                        ));
                        continue;
                    }
                };
                if field.offset % field_layout.align != 0 {
                    errors.push(format!(
                        "struct `{}` field `{}` offset {} is not aligned to {}",
                        structure.name, field.name, field.offset, field_layout.align
                    ));
                }
                let end = field.offset.checked_add(field_layout.size);
                match end {
                    Some(end) if end <= structure.layout.size => {
                        field_ranges.push((field.name.as_str(), field.offset, end));
                    }
                    Some(_) | None => errors.push(format!(
                        "struct `{}` field `{}` at offset {} with size {} exceeds layout size {}",
                        structure.name,
                        field.name,
                        field.offset,
                        field_layout.size,
                        structure.layout.size
                    )),
                }
            }
            for (index, (name, start, end)) in field_ranges.iter().enumerate() {
                for (other_name, other_start, other_end) in field_ranges.iter().skip(index + 1) {
                    if start < other_end && other_start < end {
                        errors.push(format!(
                            "struct `{}` fields `{}` and `{}` overlap",
                            structure.name, name, other_name
                        ));
                    }
                }
            }
            if types_valid {
                match struct_slot_layout(&field_types) {
                    Ok((expected, offsets)) => {
                        if structure.layout.align != expected.align {
                            errors.push(format!(
                                "struct `{}` layout alignment {} does not match physical alignment {}",
                                structure.name, structure.layout.align, expected.align
                            ));
                        }
                        if structure.layout.size < expected.size {
                            errors.push(format!(
                                "struct `{}` layout size {} is undersized; physical layout requires {}",
                                structure.name, structure.layout.size, expected.size
                            ));
                        } else if structure.layout.size > expected.size {
                            errors.push(format!(
                                "struct `{}` layout size {} does not match physical size {}",
                                structure.name, structure.layout.size, expected.size
                            ));
                        }
                        for (field, expected_offset) in structure.fields.iter().zip(offsets) {
                            if field.offset != expected_offset {
                                errors.push(format!(
                                    "struct `{}` field `{}` offset {} does not match physical offset {}",
                                    structure.name, field.name, field.offset, expected_offset
                                ));
                            }
                        }
                    }
                    Err(error) => errors.push(format!(
                        "struct `{}` physical layout is invalid: {error}",
                        structure.name
                    )),
                }
            }
            // ADR-021: recompute copyability (a resource is never Copy)
            // and reject nested resource storage, without trusting the
            // stored `copyable` bit.
            let mut visiting = HashSet::new();
            let expected_copyable = structure.destruction_hook.is_none()
                && structure
                    .fields
                    .iter()
                    .all(|field| self.mir_copyable(field.ty, &mut visiting));
            if structure.copyable != expected_copyable {
                errors.push(format!(
                    "struct `{}` copyable {} does not match computed copyability {}",
                    structure.name, structure.copyable, expected_copyable
                ));
            }
            for field in &structure.fields {
                let mut visiting = HashSet::new();
                if self.type_contains_resource(field.ty, &mut visiting) {
                    errors.push(format!(
                        "struct `{}` field `{}` stores a resource; nested resource storage is invalid",
                        structure.name, field.name
                    ));
                }
            }
        }

        for error in errors {
            self.error_spanless(error);
        }
    }

    /// Independently recomputes every enum's physical layout from its
    /// payload types (ADR-012: 4-byte tag at offset 0 plus the aligned
    /// payload union of physical handle slots) and rejects any mismatch:
    /// empty or duplicate variants, duplicate discriminants, tag overlap,
    /// misaligned/overlapping/out-of-bounds fields, wrong payload offset,
    /// size or alignment, an unknown payload type, or a wrong copyable
    /// flag. Recursive by-value cycles are rejected separately by
    /// [`Self::validate_nominal_cycles`].
    fn validate_enum_metadata(&mut self, enumerations: &[crate::ir::MirEnum]) {
        let mut errors = Vec::new();
        for enumeration in enumerations {
            if enumeration.layout.align == 0 || !enumeration.layout.align.is_power_of_two() {
                errors.push(format!(
                    "enum `{}` has invalid layout alignment {}",
                    enumeration.name, enumeration.layout.align
                ));
                continue;
            }
            if enumeration.layout.size > MAX_AGGREGATE_BYTES {
                errors.push(format!(
                    "enum `{}` layout size {} exceeds the Phase 2 limit",
                    enumeration.name, enumeration.layout.size
                ));
            }
            if enumeration.variants.is_empty() {
                errors.push(format!("enum `{}` has no variants", enumeration.name));
            }
            let mut seen_names: HashSet<&str> = HashSet::new();
            let mut seen_discriminants: HashMap<u32, &str> = HashMap::new();
            for variant in &enumeration.variants {
                if !seen_names.insert(variant.name.as_str()) {
                    errors.push(format!(
                        "enum `{}` has duplicate variant `{}`",
                        enumeration.name, variant.name
                    ));
                }
                if let Some(earlier) = seen_discriminants.get(&variant.discriminant) {
                    errors.push(format!(
                        "enum `{}` has duplicate discriminant {} in variants `{earlier}` and `{}`",
                        enumeration.name, variant.discriminant, variant.name
                    ));
                } else {
                    seen_discriminants.insert(variant.discriminant, variant.name.as_str());
                }
            }
            let mut types_valid = true;
            let mut max_align = 1usize;
            let mut slot_layouts: Vec<Vec<Option<Layout>>> =
                Vec::with_capacity(enumeration.variants.len());
            let mut field_ranges: Vec<Vec<(usize, usize)>> =
                Vec::with_capacity(enumeration.variants.len());
            for variant in &enumeration.variants {
                let mut variant_layouts = Vec::with_capacity(variant.payload.len());
                let mut variant_ranges = Vec::with_capacity(variant.payload.len());
                for (index, field) in variant.payload.iter().enumerate() {
                    let layout = match self.check_type_storage(field.ty) {
                        Ok(layout) => {
                            max_align = max_align.max(layout.align);
                            Some(layout)
                        }
                        Err(reason) => {
                            types_valid = false;
                            errors.push(format!(
                                "enum `{}` variant `{}` field {index} has invalid type or layout: {reason}",
                                enumeration.name, variant.name
                            ));
                            None
                        }
                    };
                    if let Some(layout) = layout {
                        if field.offset % layout.align != 0 {
                            errors.push(format!(
                                "enum `{}` variant `{}` field {index} offset {} is not aligned to {}",
                                enumeration.name, variant.name, field.offset, layout.align
                            ));
                        }
                        if layout.size > 0 && field.offset < 4 {
                            errors.push(format!(
                                "enum `{}` variant `{}` field {index} at offset {} overlaps the discriminant tag",
                                enumeration.name, variant.name, field.offset
                            ));
                        }
                        match field.offset.checked_add(layout.size) {
                            Some(end) if end <= enumeration.layout.size => {
                                variant_ranges.push((field.offset, end));
                            }
                            _ => errors.push(format!(
                                "enum `{}` variant `{}` field {index} at offset {} with size {} exceeds layout size {}",
                                enumeration.name,
                                variant.name,
                                field.offset,
                                layout.size,
                                enumeration.layout.size
                            )),
                        }
                    }
                    variant_layouts.push(layout);
                    // ADR-021: a resource payload (including either
                    // Option/Result slot) is nested storage and invalid.
                    let mut visiting = HashSet::new();
                    if self.type_contains_resource(field.ty, &mut visiting) {
                        errors.push(format!(
                            "enum `{}` variant `{}` field {index} stores a resource; \
                             nested resource storage is invalid",
                            enumeration.name, variant.name
                        ));
                    }
                }
                // Fields of one variant must not overlap (different
                // variants legitimately share the payload union).
                for (a, (start_a, end_a)) in variant_ranges.iter().enumerate() {
                    for (b, (start_b, end_b)) in variant_ranges.iter().enumerate().skip(a + 1) {
                        if start_a < end_b && start_b < end_a {
                            errors.push(format!(
                                "enum `{}` variant `{}` fields {a} and {b} overlap",
                                enumeration.name, variant.name
                            ));
                        }
                    }
                }
                slot_layouts.push(variant_layouts);
                field_ranges.push(variant_ranges);
            }
            let _ = field_ranges;
            if types_valid {
                let expected_payload_offset = match align_up(4, max_align) {
                    Ok(offset) => offset,
                    Err(_) => {
                        errors.push(format!(
                            "enum `{}` has an invalid payload offset",
                            enumeration.name
                        ));
                        continue;
                    }
                };
                let mut payload_size = 0usize;
                let mut expected_offsets: Vec<Vec<usize>> =
                    Vec::with_capacity(enumeration.variants.len());
                let mut offsets_valid = true;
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
                                        offsets_valid = false;
                                        break;
                                    }
                                }
                            }
                            Err(_) => {
                                offsets_valid = false;
                                break;
                            }
                        }
                    }
                    if !offsets_valid {
                        break;
                    }
                    payload_size = payload_size.max(cursor - expected_payload_offset);
                    expected_offsets.push(offsets);
                }
                if !offsets_valid {
                    errors.push(format!(
                        "enum `{}` physical layout is invalid",
                        enumeration.name
                    ));
                    continue;
                }
                let expected_align = max_align.max(4);
                let expected_size = match expected_payload_offset
                    .checked_add(payload_size)
                    .and_then(|end| align_up(end, expected_align).ok())
                {
                    Some(size) => size,
                    None => {
                        errors.push(format!(
                            "enum `{}` physical layout is invalid",
                            enumeration.name
                        ));
                        continue;
                    }
                };
                if expected_size > MAX_AGGREGATE_BYTES {
                    errors.push(format!(
                        "enum `{}` layout size {expected_size} exceeds the Phase 2 limit",
                        enumeration.name
                    ));
                }
                if enumeration.payload_offset != expected_payload_offset {
                    errors.push(format!(
                        "enum `{}` payload offset {} does not match physical payload offset {}",
                        enumeration.name, enumeration.payload_offset, expected_payload_offset
                    ));
                }
                if enumeration.layout.align != expected_align {
                    errors.push(format!(
                        "enum `{}` layout alignment {} does not match physical alignment {}",
                        enumeration.name, enumeration.layout.align, expected_align
                    ));
                }
                if enumeration.layout.size < expected_size {
                    errors.push(format!(
                        "enum `{}` layout size {} is undersized; physical layout requires {}",
                        enumeration.name, enumeration.layout.size, expected_size
                    ));
                } else if enumeration.layout.size > expected_size {
                    errors.push(format!(
                        "enum `{}` layout size {} does not match physical size {}",
                        enumeration.name, enumeration.layout.size, expected_size
                    ));
                }
                for (variant, offsets) in enumeration.variants.iter().zip(expected_offsets.iter()) {
                    for (field_index, (field, expected_offset)) in
                        variant.payload.iter().zip(offsets.iter()).enumerate()
                    {
                        if field.offset != *expected_offset {
                            errors.push(format!(
                                "enum `{}` variant `{}` field {field_index} offset {} does not match physical offset {}",
                                enumeration.name, variant.name, field.offset, expected_offset
                            ));
                        }
                    }
                }
                let mut visiting = HashSet::new();
                let expected_copyable = enumeration.variants.iter().all(|variant| {
                    variant
                        .payload
                        .iter()
                        .all(|field| self.mir_copyable(field.ty, &mut visiting))
                });
                if enumeration.copyable != expected_copyable {
                    errors.push(format!(
                        "enum `{}` copyable {} does not match physical copyability {}",
                        enumeration.name, enumeration.copyable, expected_copyable
                    ));
                }
            }
        }
        for error in errors {
            self.error_spanless(error);
        }
    }

    /// Recomputed copyability for verifier metadata checks (ADR-021:
    /// computed from declaration kind and nested fields/payloads,
    /// never trusting the stored bits): scalars are Copy, heap handles
    /// are not (including the sealed `Arguments`/`ProcessOutput`
    /// owners of ADR-029, the sealed `JsonValue` owner of
    /// ADR-030 and the sealed `Child` owner of ADR-031, so
    /// aggregates containing them are never Copy), a resource
    /// struct is never Copy, and other nominal
    /// types are Copy exactly when every nested field/payload type is.
    /// Cycles and unknown symbols read as non-Copy here (the cycle and
    /// unknown-type checks reject those modules separately).
    fn mir_copyable(&self, ty: Type, visiting: &mut HashSet<(u8, SymbolId)>) -> bool {
        match ty {
            Type::Primitive(Primitive::String | Primitive::Buffer | Primitive::Void) => false,
            Type::Arguments | Type::ProcessOutput | Type::Child | Type::JsonValue => false,
            Type::Primitive(_) => true,
            Type::Struct(symbol) => {
                if !visiting.insert((0, symbol)) {
                    return false;
                }
                let result = self.structs.get(&symbol).is_some_and(|structure| {
                    structure.collection.is_none()
                        && structure.destruction_hook.is_none()
                        && structure
                            .fields
                            .iter()
                            .all(|field| self.mir_copyable(field.ty, visiting))
                });
                visiting.remove(&(0, symbol));
                result
            }
            Type::Enum(symbol) => {
                if !visiting.insert((1, symbol)) {
                    return false;
                }
                let result = self.enums.get(&symbol).is_some_and(|enumeration| {
                    enumeration.variants.iter().all(|variant| {
                        variant
                            .payload
                            .iter()
                            .all(|field| self.mir_copyable(field.ty, visiting))
                    })
                });
                visiting.remove(&(1, symbol));
                result
            }
            Type::Array { element, .. } => self.mir_copyable(element.to_type(), visiting),
            Type::Error => false,
        }
    }

    /// Returns whether `ty` is directly a resource struct type.
    fn is_resource_ty(&self, ty: Type) -> bool {
        match ty {
            Type::Struct(symbol) => self
                .structs
                .get(&symbol)
                .is_some_and(|structure| structure.destruction_hook.is_some()),
            _ => false,
        }
    }

    /// Returns whether `ty` stores a resource anywhere inside it
    /// (directly, as an array element, or through struct fields / enum
    /// payloads), cycle-safe. Nested resource storage is invalid MIR
    /// (ADR-021): descriptor cleanup cannot invoke nested hooks.
    fn type_contains_resource(&self, ty: Type, visiting: &mut HashSet<(u8, SymbolId)>) -> bool {
        match ty {
            Type::Struct(symbol) => {
                if !visiting.insert((0, symbol)) {
                    return false;
                }
                let result = self.structs.get(&symbol).is_some_and(|structure| {
                    structure.collection.as_ref().is_some_and(|collection| {
                        collection
                            .arguments
                            .iter()
                            .any(|argument| self.type_contains_resource(*argument, visiting))
                    }) || structure.destruction_hook.is_some()
                        || structure
                            .fields
                            .iter()
                            .any(|field| self.type_contains_resource(field.ty, visiting))
                });
                visiting.remove(&(0, symbol));
                result
            }
            Type::Enum(symbol) => {
                if !visiting.insert((1, symbol)) {
                    return false;
                }
                let result = self.enums.get(&symbol).is_some_and(|enumeration| {
                    enumeration.variants.iter().any(|variant| {
                        variant
                            .payload
                            .iter()
                            .any(|field| self.type_contains_resource(field.ty, visiting))
                    })
                });
                visiting.remove(&(1, symbol));
                result
            }
            Type::Array { element, .. } => self.type_contains_resource(element.to_type(), visiting),
            _ => false,
        }
    }

    /// Returns whether `ty` is the sealed `Child` owner (ADR-031) or
    /// stores one anywhere inside it (directly, as an array element,
    /// or through struct fields / enum payloads), cycle-safe. A
    /// `Child` is movable but never cloneable or copyable — including
    /// inside aggregates such as a struct field, an `Option[Child]`
    /// payload or the `Result[Child, ProcessError]` success payload —
    /// so forged `Clone`/`Copy`/`clone(...)` instructions naming any
    /// Child-containing destination type are rejected whatever the
    /// stored copyable bits claim.
    fn type_contains_child(&self, ty: Type, visiting: &mut HashSet<(u8, SymbolId)>) -> bool {
        match ty {
            Type::Child => true,
            Type::Struct(symbol) => {
                if !visiting.insert((0, symbol)) {
                    return false;
                }
                let result = self.structs.get(&symbol).is_some_and(|structure| {
                    structure.collection.as_ref().is_some_and(|collection| {
                        collection
                            .arguments
                            .iter()
                            .any(|argument| self.type_contains_child(*argument, visiting))
                    }) || structure
                        .fields
                        .iter()
                        .any(|field| self.type_contains_child(field.ty, visiting))
                });
                visiting.remove(&(0, symbol));
                result
            }
            Type::Enum(symbol) => {
                if !visiting.insert((1, symbol)) {
                    return false;
                }
                let result = self.enums.get(&symbol).is_some_and(|enumeration| {
                    enumeration.variants.iter().any(|variant| {
                        variant
                            .payload
                            .iter()
                            .any(|field| self.type_contains_child(field.ty, visiting))
                    })
                });
                visiting.remove(&(1, symbol));
                result
            }
            Type::Array { element, .. } => self.type_contains_child(element.to_type(), visiting),
            _ => false,
        }
    }

    /// Verifies the one-to-one destruction-hook correspondence
    /// (ADR-021): every resource struct names a present hook function
    /// and vice versa, function symbols are unique (pass 1), the hook
    /// has exactly one `MutReceiver` parameter of the owner type and
    /// returns `void`, and neither `main` nor a test body may be a
    /// hook. A same-signature ordinary helper is not a hook: only the
    /// mutual naming counts.
    fn validate_resource_hooks(&mut self, module: &MirModule) {
        for structure in &module.structs {
            let Some(hook) = structure.destruction_hook else {
                continue;
            };
            self.resource_hooks.insert(hook);
            let found: Vec<&MirFunction> = module
                .functions
                .iter()
                .filter(|function| function.symbol == Some(hook))
                .collect();
            if found.is_empty() {
                self.error_spanless(format!(
                    "resource `{}` names destruction hook symbol {hook}, but no function carries it; \
                     the hook symbol must be present",
                    structure.name
                ));
                continue;
            }
            if found.len() > 1 {
                // Duplicate function symbols are already reported in
                // pass 1; do not cascade here.
                continue;
            }
            let function = found[0];
            let span = function.span;
            if function.destruction_hook_for != Some(structure.symbol) {
                self.error(
                    span,
                    format!(
                        "function `{}` is named as the destruction hook of resource `{}` \
                         but does not claim it; hook identity must correspond one-to-one",
                        function.name, structure.name
                    ),
                );
            }
            if function.params.len() != 1 {
                self.error(
                    span,
                    format!(
                        "destruction hook `{}` of resource `{}` must have exactly one parameter, found {}",
                        function.name,
                        structure.name,
                        function.params.len()
                    ),
                );
            } else if let Some(entry) = function.locals.get(function.params[0].index())
                && (entry.param_mode != ParamMode::MutReceiver
                    || entry.ty != Type::Struct(structure.symbol))
            {
                self.error(
                    span,
                    format!(
                        "destruction hook `{}` of resource `{}` parameter zero must be a \
                         `mut self` receiver of the owner type, found mode {:?} and type `{}`",
                        function.name, structure.name, entry.param_mode, entry.ty
                    ),
                );
            }
            if !function.return_type.is_void() {
                self.error(
                    span,
                    format!(
                        "destruction hook `{}` of resource `{}` must return void, found `{}`",
                        function.name, structure.name, function.return_type
                    ),
                );
            }
        }
        let mut claimed_owners: HashSet<SymbolId> = HashSet::new();
        for function in &module.functions {
            let Some(owner) = function.destruction_hook_for else {
                continue;
            };
            if let Some(symbol) = function.symbol {
                self.resource_hooks.insert(symbol);
            }
            let span = function.span;
            match self.structs.get(&owner) {
                None => {
                    self.error(
                        span,
                        format!(
                            "function `{}` claims to be a destruction hook for unknown struct symbol {owner}",
                            function.name
                        ),
                    );
                }
                Some(structure) if function.symbol != structure.destruction_hook => {
                    self.error(
                        span,
                        format!(
                            "function `{}` claims to be the destruction hook of resource `{}` \
                             but the owner does not name it; hook identity must correspond one-to-one",
                            function.name, structure.name
                        ),
                    );
                }
                _ => {}
            }
            if function.name == "main" {
                self.error(span, "entry point `main` cannot be a destruction hook");
            }
            if !claimed_owners.insert(owner) {
                self.error(
                    span,
                    format!("duplicate destruction hook claim for struct symbol {owner}"),
                );
            }
        }
        for test in &module.tests {
            if test.function.destruction_hook_for.is_some() {
                self.error(test.span, "test body cannot be a destruction hook");
            }
        }
    }

    /// Rejects recursive by-value cycles across structs and enums
    /// (including self-recursion and cross-kind cycles) with the
    /// established per-kind messages.
    fn validate_nominal_cycles(
        &mut self,
        structures: &[crate::ir::MirStruct],
        enumerations: &[crate::ir::MirEnum],
    ) {
        #[derive(Clone, Copy, PartialEq, Eq, Hash)]
        enum Nominal {
            Struct(SymbolId),
            Enum(SymbolId),
        }
        fn nominal_edges(
            node: Nominal,
            structs: &HashMap<SymbolId, crate::ir::MirStruct>,
            enums: &HashMap<SymbolId, crate::ir::MirEnum>,
        ) -> Vec<Nominal> {
            let mut targets = Vec::new();
            let push_ty = |ty: Type, targets: &mut Vec<Nominal>| match ty {
                Type::Struct(target) => targets.push(Nominal::Struct(target)),
                Type::Enum(target) => targets.push(Nominal::Enum(target)),
                Type::Array {
                    element: ArrayElement::Struct(target),
                    ..
                } => targets.push(Nominal::Struct(target)),
                _ => {}
            };
            match node {
                Nominal::Struct(symbol) => {
                    if let Some(structure) = structs.get(&symbol) {
                        for field in &structure.fields {
                            push_ty(field.ty, &mut targets);
                        }
                    }
                }
                Nominal::Enum(symbol) => {
                    if let Some(enumeration) = enums.get(&symbol) {
                        for variant in &enumeration.variants {
                            for field in &variant.payload {
                                push_ty(field.ty, &mut targets);
                            }
                        }
                    }
                }
            }
            targets
        }
        fn nominal_name(
            node: Nominal,
            structs: &HashMap<SymbolId, crate::ir::MirStruct>,
            enums: &HashMap<SymbolId, crate::ir::MirEnum>,
        ) -> String {
            match node {
                Nominal::Struct(symbol) => structs
                    .get(&symbol)
                    .map(|structure| structure.name.clone())
                    .unwrap_or_else(|| format!("struct#{symbol}")),
                Nominal::Enum(symbol) => enums
                    .get(&symbol)
                    .map(|enumeration| enumeration.name.clone())
                    .unwrap_or_else(|| format!("enum#{symbol}")),
            }
        }
        fn visit(
            node: Nominal,
            structs: &HashMap<SymbolId, crate::ir::MirStruct>,
            enums: &HashMap<SymbolId, crate::ir::MirEnum>,
            states: &mut HashMap<Nominal, u8>,
            errors: &mut Vec<String>,
        ) {
            states.insert(node, 1);
            for target in nominal_edges(node, structs, enums) {
                let known = match target {
                    Nominal::Struct(symbol) => structs.contains_key(&symbol),
                    Nominal::Enum(symbol) => enums.contains_key(&symbol),
                };
                if !known {
                    continue;
                }
                match states.get(&target).copied().unwrap_or(0) {
                    1 => {
                        let (kind, noun) = match node {
                            Nominal::Struct(_) => ("struct", "field"),
                            Nominal::Enum(_) => ("enum", "payload"),
                        };
                        errors.push(format!(
                            "{kind} `{}` has a recursive by-value {noun} cycle involving `{}`",
                            nominal_name(node, structs, enums),
                            nominal_name(target, structs, enums)
                        ));
                    }
                    0 => visit(target, structs, enums, states, errors),
                    _ => {}
                }
            }
            states.insert(node, 2);
        }
        let mut states = HashMap::new();
        let mut errors = Vec::new();
        for structure in structures {
            let node = Nominal::Struct(structure.symbol);
            if states.get(&node).copied().unwrap_or(0) == 0
                && self.structs.contains_key(&structure.symbol)
            {
                visit(node, &self.structs, &self.enums, &mut states, &mut errors);
            }
        }
        for enumeration in enumerations {
            let node = Nominal::Enum(enumeration.symbol);
            if states.get(&node).copied().unwrap_or(0) == 0
                && self.enums.contains_key(&enumeration.symbol)
            {
                visit(node, &self.structs, &self.enums, &mut states, &mut errors);
            }
        }
        for error in errors {
            self.error_spanless(error);
        }
    }

    fn check_type_storage(&self, ty: Type) -> Result<Layout, String> {
        match ty {
            Type::Primitive(Primitive::Void) | Type::Error => {
                Err(format!("type `{ty}` has no physical storage layout"))
            }
            Type::Primitive(_) => slot_layout(ty).map_err(|error| error.to_string()),
            // Sealed owners (ADR-029/ADR-030/ADR-031): one native
            // pointer slot, like every other owned handle;
            // `slot_layout` owns the size.
            Type::Arguments | Type::ProcessOutput | Type::Child | Type::JsonValue => {
                slot_layout(ty).map_err(|error| error.to_string())
            }
            Type::Struct(symbol) => {
                let Some(structure) = self.structs.get(&symbol) else {
                    return Err(format!("references unknown struct symbol {symbol}"));
                };
                if structure.layout.align == 0 || !structure.layout.align.is_power_of_two() {
                    return Err(format!(
                        "struct `{}` has invalid layout alignment {}",
                        structure.name, structure.layout.align
                    ));
                }
                if structure.layout.size > MAX_AGGREGATE_BYTES {
                    return Err(format!(
                        "struct `{}` layout size {} exceeds the Phase 2 limit",
                        structure.name, structure.layout.size
                    ));
                }
                slot_layout(ty).map_err(|error| error.to_string())
            }
            Type::Enum(symbol) => {
                let Some(enumeration) = self.enums.get(&symbol) else {
                    return Err(format!("references unknown enum symbol {symbol}"));
                };
                if enumeration.layout.align == 0 || !enumeration.layout.align.is_power_of_two() {
                    return Err(format!(
                        "enum `{}` has invalid layout alignment {}",
                        enumeration.name, enumeration.layout.align
                    ));
                }
                if enumeration.layout.size > MAX_AGGREGATE_BYTES {
                    return Err(format!(
                        "enum `{}` layout size {} exceeds the Phase 2 limit",
                        enumeration.name, enumeration.layout.size
                    ));
                }
                slot_layout(ty).map_err(|error| error.to_string())
            }
            Type::Array { element, length } => {
                if length > MAX_ARRAY_LENGTH {
                    return Err(format!(
                        "array length {length} exceeds the Phase 2 limit of {MAX_ARRAY_LENGTH} elements"
                    ));
                }
                match element {
                    ArrayElement::Primitive(Primitive::Void) => {
                        return Err("array element type `void` is not valid".to_owned());
                    }
                    ArrayElement::Primitive(_) => {}
                    ArrayElement::Struct(symbol) => {
                        let Some(structure) = self.structs.get(&symbol) else {
                            return Err(format!(
                                "array element references unknown struct symbol {symbol}"
                            ));
                        };
                        if structure.layout.align == 0 || !structure.layout.align.is_power_of_two()
                        {
                            return Err(format!(
                                "struct `{}` has invalid layout alignment {}",
                                structure.name, structure.layout.align
                            ));
                        }
                        if structure.layout.size > MAX_AGGREGATE_BYTES {
                            return Err(format!(
                                "struct `{}` layout size {} exceeds the Phase 2 limit",
                                structure.name, structure.layout.size
                            ));
                        }
                        if structure.destruction_hook.is_some() {
                            return Err(format!(
                                "array element type `{}` stores a resource; \
                                 nested resource storage is invalid",
                                structure.name
                            ));
                        }
                    }
                }
                let payload =
                    array_slot_layout(element, length).map_err(|error| error.to_string())?;
                if payload.size > MAX_AGGREGATE_BYTES {
                    return Err(format!(
                        "array size {} exceeds the Phase 2 limit of {MAX_AGGREGATE_BYTES} bytes",
                        payload.size
                    ));
                }
                slot_layout(ty).map_err(|error| error.to_string())
            }
        }
    }

    /// Straight-line resource construction rule (ADR-021), checked
    /// structurally in every block including unreachable ones: a
    /// resource `StructAlloc` must be followed in the same block by
    /// exactly one initializing `FieldStore` per declared field — no
    /// intervening instruction (including flag updates), terminator,
    /// read, transfer, overwrite or drop — with distinct valid indices
    /// and correctly typed snapshotted operands (a constant, or a
    /// non-parameter immutable local such as an evaluation temporary).
    /// A zero-field allocation is complete immediately. No edge,
    /// including joins or back edges, can carry a partial resource.
    fn verify_resource_constructions(&mut self, function: &MirFunction) {
        for block in &function.blocks {
            for (index, instruction) in block.instructions.iter().enumerate() {
                let InstructionKind::StructAlloc {
                    dest,
                    struct_symbol,
                } = &instruction.kind
                else {
                    continue;
                };
                let Some(structure) = self.structs.get(struct_symbol) else {
                    continue;
                };
                if structure.destruction_hook.is_none() {
                    continue;
                }
                let name = structure.name.clone();
                let field_count = structure.fields.len();
                let mut seen: HashSet<usize> = HashSet::new();
                let mut failed = false;
                for offset in 0..field_count {
                    let Some(next) = block.instructions.get(index + 1 + offset) else {
                        self.error(
                            instruction.span,
                            format!(
                                "resource `{name}` allocation must be followed in the same \
                                 block by exactly one initializing field store per field; \
                                 the block ends before construction completes"
                            ),
                        );
                        failed = true;
                        break;
                    };
                    let InstructionKind::FieldStore {
                        object,
                        struct_symbol: store_symbol,
                        field_index,
                        value,
                    } = &next.kind
                    else {
                        self.error(
                            next.span,
                            format!(
                                "intervening instruction before resource `{name}` construction \
                                 completes; its field stores must follow the allocation \
                                 contiguously in the same block"
                            ),
                        );
                        failed = true;
                        break;
                    };
                    if *object != *dest || *store_symbol != *struct_symbol {
                        self.error(
                            next.span,
                            format!(
                                "initializing field store for resource `{name}` targets a \
                                 different destination or struct"
                            ),
                        );
                        failed = true;
                        break;
                    }
                    let Some(field) = structure.fields.get(*field_index) else {
                        self.error(
                            next.span,
                            format!(
                                "initializing field store index {field_index} is out of range \
                                 for resource `{name}`"
                            ),
                        );
                        failed = true;
                        break;
                    };
                    if !seen.insert(*field_index) {
                        self.error(
                            next.span,
                            format!(
                                "duplicate initializing field store for field {field_index} \
                                 of resource `{name}`"
                            ),
                        );
                        failed = true;
                        break;
                    }
                    let snapshot_ok = match value {
                        Operand::Const(constant) => constant.matches_type(field.ty),
                        Operand::Local(local) => {
                            function.locals.get(local.index()).is_some_and(|entry| {
                                entry.ty == field.ty && !entry.is_param && !entry.mutable
                            })
                        }
                    };
                    if !snapshot_ok {
                        self.error(
                            next.span,
                            format!(
                                "initializing field store for field {field_index} of resource \
                                 `{name}` does not carry a correctly typed snapshotted operand"
                            ),
                        );
                        failed = true;
                        break;
                    }
                }
                let _ = failed;
            }
        }
    }

    fn verify_body(&mut self, function: &MirFunction) {
        if function.blocks.is_empty() {
            return;
        }
        self.read_loop_bindings = function.read_loop_bindings();
        self.read_derived_views = function.read_loop_views();
        self.verify_resource_constructions(function);
        self.verify_iteration_structure(function);
        let param_init: Vec<bool> = (0..function.locals.len())
            .map(|index| {
                let id = LocalId::from_index(index);
                function.params.contains(&id)
            })
            .collect();
        let states = compute_flow_states(
            function,
            NominalMaps {
                structs: &self.structs,
                enums: &self.enums,
            },
            &self.signatures,
            &param_init,
        );
        let guarded_drops = guarded_drop_blocks(function);
        // Borrow lifetimes (P3.03) share the flow analysis's
        // reachable successors, so a statically known guarded-drop
        // branch that cannot execute never expires a view, and
        // unreachable blocks keep no lifetime state.
        let borrow_successors = borrow_successors(
            function,
            NominalMaps {
                structs: &self.structs,
                enums: &self.enums,
            },
            &self.signatures,
            &states,
        );
        let borrow_states = borrow_lifetimes::analyze(
            function,
            NominalMaps {
                structs: &self.structs,
                enums: &self.enums,
            },
            &self.signatures,
            &borrow_successors,
        );

        for (block_index, block) in function.blocks.iter().enumerate() {
            let mut init_state = states[block_index].clone();
            let mut borrow_state = borrow_states[block_index].clone();
            let guard = guarded_drops.get(&block_index).copied();
            for instruction in &block.instructions {
                if let Some(state) = borrow_state.as_ref() {
                    borrow_lifetimes::check_instruction(
                        function,
                        NominalMaps {
                            structs: &self.structs,
                            enums: &self.enums,
                        },
                        &self.signatures,
                        &instruction.kind,
                        state,
                        instruction.span,
                        &mut self.diagnostics,
                    );
                }
                let initialized = init_state.as_deref();
                self.verify_instruction(function, instruction, initialized, guard);
                if let Some(state) = init_state.as_mut() {
                    apply_flow_transition(
                        function,
                        NominalMaps {
                            structs: &self.structs,
                            enums: &self.enums,
                        },
                        &self.signatures,
                        state,
                        &instruction.kind,
                    );
                }
                if let Some(state) = borrow_state.as_mut() {
                    borrow_lifetimes::apply_transition(
                        function,
                        NominalMaps {
                            structs: &self.structs,
                            enums: &self.enums,
                        },
                        &self.signatures,
                        state,
                        &instruction.kind,
                    );
                }
            }
            borrow_lifetimes::check_terminator(
                function,
                &block.terminator,
                borrow_state.as_ref(),
                &mut self.diagnostics,
            );
            self.verify_terminator(function, &block.terminator, init_state.as_deref());
            // Borrow-marker structure is checked independently of the
            // reachable-path flow above, after the ordinary per-
            // instruction checks, so a marker mismatch never suppresses
            // the specific invalid-call diagnostics for the same block.
            self.verify_borrow_markers(function, block);
        }
    }

    /// Returns whether `ty` is structurally the reviewed
    /// `Result[string, InputError]` specialization (ADR-020): the
    /// enum name plus `Ok(string)`/`Err(InputError)` payloads with
    /// tags 0/1, where the error payload is the `InputError` enum.
    fn is_read_line_result_type(&self, ty: Type) -> bool {
        let Type::Enum(symbol) = ty else {
            return false;
        };
        let Some(info) = self.enums.get(&symbol) else {
            return false;
        };
        if info.name != "Result[string, InputError]" || info.variants.len() != 2 {
            return false;
        }
        let (Some(ok), Some(err)) = (
            info.variants.iter().find(|variant| variant.name == "Ok"),
            info.variants.iter().find(|variant| variant.name == "Err"),
        ) else {
            return false;
        };
        if ok.discriminant != 0 || err.discriminant != 1 {
            return false;
        }
        let ok_is_string =
            ok.payload.len() == 1 && ok.payload[0].ty == Type::primitive(Primitive::String);
        let err_is_input = err.payload.len() == 1
            && matches!(err.payload[0].ty, Type::Enum(err_symbol)
                if self.enums.get(&err_symbol).is_some_and(|e| e.name == "InputError"));
        ok_is_string && err_is_input
    }

    /// Only scalar results are Copy; owned Ok payloads require drop.
    /// Malformed metadata simply returns `false` (never panics).
    fn is_canonical_result(&self, ty: Option<Type>, signature: ForeignSignature) -> bool {
        let Some(Type::Enum(symbol)) = ty else {
            return false;
        };
        // Identity, not layout: the destination must be the trusted
        // merged symbol bound for this signature's successful
        // primitive. A missing binding or a same-layout substitute
        // symbol fails closed, whatever its shape.
        if self.foreign_grants.result_symbols.get(&signature.result()) != Some(&symbol) {
            return false;
        }
        let Some(info) = self.enums.get(&symbol) else {
            return false;
        };
        info.is_foreign_result(signature)
    }
}

impl crate::ir::MirEnum {
    /// Shared by verification and emission so ABI layout checks cannot drift.
    pub fn is_foreign_result(&self, signature: ForeignSignature) -> bool {
        let info = self;
        if info.variants.len() != 2
            || info.copyable != (signature.result() == Primitive::Int)
            || info.payload_offset != 8
            || info.layout.size != 16
            || info.layout.align != 8
        {
            return false;
        }
        let (Some(ok), Some(err)) = (
            info.variants.iter().find(|variant| variant.name == "Ok"),
            info.variants.iter().find(|variant| variant.name == "Err"),
        ) else {
            return false;
        };
        ok.discriminant == 0
            && err.discriminant == 1
            && ok.payload.len() == 1
            && err.payload.len() == 1
            && ok.payload.first().is_some_and(|field| {
                field.ty == Type::primitive(signature.result()) && field.offset == 8
            })
            && err
                .payload
                .first()
                .is_some_and(|field| field.ty == Type::int() && field.offset == 8)
    }
}

impl Verifier {
    /// Verifies one native foreign call: the virtual symbol
    /// span and signature must be driver-granted, and the destination must have
    /// the granted `Result[T, int]` shape. Every defect is E9000.
    fn verify_foreign_call(
        &mut self,
        function: &MirFunction,
        dest: &Option<LocalId>,
        foreign_span: SourceSpan,
        args: &[Operand],
        initialized: Option<&[LocalFlow]>,
        span: SourceSpan,
    ) {
        let Some(signature) = self.foreign_grants.signatures.get(&foreign_span).copied() else {
            self.error(span, "ungranted foreign call target");
            return;
        };
        let params = signature.params();
        if args.len() != params.len() {
            self.error(
                span,
                format!(
                    "foreign call expects {} argument(s), found {}",
                    params.len(),
                    args.len()
                ),
            );
        }
        for (arg, &param) in args.iter().zip(params) {
            self.check_operand(
                function,
                arg,
                Type::primitive(param),
                initialized,
                span,
                "foreign call argument",
            );
            self.check_value_complete(function, arg, initialized, span, "foreign call argument");
        }
        let dest_ty =
            dest.and_then(|local| function.locals.get(local.index()).map(|entry| entry.ty));
        if !self.is_canonical_result(dest_ty, signature) {
            self.error(
                span,
                format!(
                    "foreign call destination must be Result[{}, int], found `{}`",
                    Type::primitive(signature.result()),
                    dest_ty
                        .map(|ty| ty.to_string())
                        .unwrap_or_else(|| "none".to_owned())
                ),
            );
        }
    }

    fn local_type(
        &mut self,
        function: &MirFunction,
        local: LocalId,
        span: SourceSpan,
    ) -> Option<Type> {
        match function.locals.get(local.index()) {
            Some(entry) => Some(entry.ty),
            None => {
                self.error(span, format!("undefined local {local}"));
                None
            }
        }
    }

    /// Rejects a raw `ConstValue::String` operand. String literals are
    /// owned heap handles; executable MIR must obtain them through
    /// `MakeString`, never through a static raw constant (P2.26/R3).
    fn reject_raw_string_operand(&mut self, operand: &Operand, span: SourceSpan, context: &str) {
        if matches!(operand, Operand::Const(ConstValue::String(_))) {
            self.error(
                span,
                format!(
                    "raw string constant in {context}; string literals must be lowered to owned MakeString handles"
                ),
            );
        }
    }

    fn check_use_state(
        &mut self,
        local: LocalId,
        state: Option<&[LocalFlow]>,
        span: SourceSpan,
        context: &str,
    ) {
        if let Some(flow) = state.and_then(|state| state.get(local.index()))
            && !flow.live
        {
            if flow.consumed {
                self.error(
                    span,
                    format!("use of moved-from local {local} in {context}"),
                );
            } else {
                self.error(
                    span,
                    format!("use of uninitialized local {local} in {context}"),
                );
            }
        }
    }

    fn check_operand(
        &mut self,
        function: &MirFunction,
        operand: &Operand,
        expected: Type,
        initialized: Option<&[LocalFlow]>,
        span: SourceSpan,
        context: &str,
    ) {
        match operand {
            Operand::Local(local) => {
                let Some(entry) = function.locals.get(local.index()) else {
                    self.error(span, format!("undefined local {local} in {context}"));
                    return;
                };
                if entry.ty != expected {
                    let actual = entry.ty;
                    self.error(
                        span,
                        format!(
                            "type mismatch for local {local} in {context}: expected `{expected}`, found `{actual}`"
                        ),
                    );
                }
                self.check_use_state(*local, initialized, span, context);
            }
            Operand::Const(value) => {
                self.reject_raw_string_operand(operand, span, context);
                if !value.matches_type(expected) {
                    self.error(
                        span,
                        format!(
                            "{} constant does not match expected type `{expected}` in {context}",
                            value.kind_name()
                        ),
                    );
                }
            }
        }
    }

    fn check_operand_exists(
        &mut self,
        function: &MirFunction,
        operand: &Operand,
        initialized: Option<&[LocalFlow]>,
        span: SourceSpan,
        context: &str,
    ) {
        match operand {
            Operand::Local(local) => {
                if function.locals.get(local.index()).is_none() {
                    self.error(span, format!("undefined local {local} in {context}"));
                    return;
                }
                self.check_use_state(*local, initialized, span, context);
            }
            Operand::Const(_) => {
                self.reject_raw_string_operand(operand, span, context);
            }
        }
    }

    fn check_print_operand(
        &mut self,
        function: &MirFunction,
        operand: &Operand,
        initialized: Option<&[LocalFlow]>,
        span: SourceSpan,
    ) {
        self.check_display_operand(function, operand, initialized, span, "print argument");
    }

    fn check_display_operand(
        &mut self,
        function: &MirFunction,
        operand: &Operand,
        initialized: Option<&[LocalFlow]>,
        span: SourceSpan,
        context: &str,
    ) {
        match operand {
            Operand::Local(local) => {
                let Some(entry) = function.locals.get(local.index()) else {
                    self.error(span, format!("undefined local {local} in {context}"));
                    return;
                };
                if !entry.ty.is_printable() {
                    let ty = entry.ty;
                    self.error(
                        span,
                        format!("{context} local {local} has non-printable type `{ty}`"),
                    );
                }
                self.check_use_state(*local, initialized, span, context);
            }
            Operand::Const(_) => {
                self.reject_raw_string_operand(operand, span, context);
            }
        }
    }

    /// Rejects storing a borrowed handle into an aggregate slot: a
    /// non-Copy handle store transfers ownership (see
    /// `store_consumes_type`), so a parameter or borrowed local would
    /// escape its borrow. Copy/scalar stores duplicate the value and
    /// stay permitted, matching valid lowering through a Copy temp.
    fn check_store_transfer(
        &mut self,
        function: &MirFunction,
        value: &Operand,
        stored_ty: Type,
        span: SourceSpan,
        context: &str,
    ) {
        if !store_consumes_type(stored_ty) {
            return;
        }
        let Operand::Local(local) = value else {
            return;
        };
        let Some(entry) = function.locals.get(local.index()) else {
            return;
        };
        if entry.is_param && entry.param_mode != ParamMode::Take {
            self.error(
                span,
                format!("cannot move borrowed parameter local {local} into {context}"),
            );
        } else if entry.is_borrowed {
            self.error(
                span,
                format!("cannot move borrowed local {local} into {context}"),
            );
        }
    }

    /// Rejects using a tracked, possibly-incompletely constructed
    /// enum local (P3.07/F1): when `flow` carries stored-field flags
    /// from a local `EnumAlloc` construction, every payload field of
    /// every variant must be tracked complete (a variant reachable
    /// on some joined path with a missing store is possibly
    /// incomplete and is preserved by joins) before the value is
    /// dispatched, stored, cloned, passed or returned. Untracked
    /// values (`None`) contribute all-complete at joins because
    /// their producing boundary enforced completeness when they
    /// were tracked there (see `LocalFlow::enum_stored`).
    fn check_enum_complete(
        &mut self,
        local: LocalId,
        flow: &LocalFlow,
        span: SourceSpan,
        context: &str,
    ) {
        if let Some(stored) = &flow.enum_stored
            && !enum_flags_complete(stored)
        {
            self.error(
                span,
                format!(
                    "incompletely constructed enum local {local} in {context}; every payload field of its active variant must be stored before use"
                ),
            );
        }
    }

    /// Completeness check for an enum-typed operand value (see
    /// [`Self::check_enum_complete`]); non-enum and constant operands
    /// never carry tracked construction state.
    fn check_value_complete(
        &mut self,
        function: &MirFunction,
        value: &Operand,
        initialized: Option<&[LocalFlow]>,
        span: SourceSpan,
        context: &str,
    ) {
        let Operand::Local(local) = value else {
            return;
        };
        if !matches!(
            function.locals.get(local.index()).map(|entry| entry.ty),
            Some(Type::Enum(_))
        ) {
            return;
        }
        if let Some(flow) = initialized.and_then(|state| state.get(local.index())) {
            self.check_enum_complete(*local, flow, span, context);
        }
    }

    fn verify_instruction(
        &mut self,
        function: &MirFunction,
        instruction: &Instruction,
        initialized: Option<&[LocalFlow]>,
        guarded_drop: Option<GuardedDrop>,
    ) {
        let span = instruction.span;
        // A mutable receiver binding may change contents but may
        // never be replaced (ADR-009/B1): no instruction may write a
        // `MutReceiver` parameter local as its destination.
        if let Some(dest) = instruction_dest(&instruction.kind)
            && function
                .locals
                .get(dest.index())
                .is_some_and(|entry| entry.param_mode == ParamMode::MutReceiver)
        {
            self.error(
                span,
                format!("cannot replace receiver parameter local {dest}"),
            );
        }
        // A read-only iteration binding is assigned only by its own
        // `IterNext`; any other destination write (copy, constant, call
        // result, allocation, ...) would replace the borrowed view.
        if !matches!(&instruction.kind, InstructionKind::IterNext { .. })
            && let Some(dest) = instruction_dest(&instruction.kind)
            && self.read_loop_bindings.contains(&dest)
        {
            self.error(
                span,
                format!(
                    "cannot replace read-only iteration binding {dest}; read loop bindings are assigned only by IterNext"
                ),
            );
        }
        // ADR-021: a whole resource owner may not be replaced through
        // an ordinary `mut` borrow (copy-back does not support hooks);
        // the checker rejects this in source, and malformed MIR is
        // rejected here independently of any stored bit.
        if let Some(dest) = instruction_dest(&instruction.kind)
            && let Some(entry) = function.locals.get(dest.index())
            && entry.is_param
            && entry.param_mode == ParamMode::Mut
            && self.is_resource_ty(entry.ty)
        {
            self.error(
                span,
                format!("cannot replace resource parameter local {dest} through a mutable borrow"),
            );
        }
        if let InstructionKind::EnumUnpack { dests, .. } = &instruction.kind {
            for dest in dests {
                if function
                    .locals
                    .get(dest.index())
                    .is_some_and(|entry| entry.param_mode == ParamMode::MutReceiver)
                {
                    self.error(
                        span,
                        format!("cannot replace receiver parameter local {dest}"),
                    );
                }
                if self.read_loop_bindings.contains(dest) {
                    self.error(
                        span,
                        format!(
                            "cannot replace read-only iteration binding {dest}; read loop bindings are assigned only by IterNext"
                        ),
                    );
                }
            }
        }
        match &instruction.kind {
            InstructionKind::Const { dest, value } => {
                let Some(dest_ty) = self.local_type(function, *dest, span) else {
                    return;
                };
                if matches!(value, ConstValue::String(_)) {
                    self.error(
                        span,
                        format!(
                            "raw string constant in const destination for {dest}; string literals must be lowered to owned MakeString handles"
                        ),
                    );
                }
                if !value.matches_type(dest_ty) {
                    self.error(
                        span,
                        format!(
                            "{} constant does not match destination type `{dest_ty}` for {dest}",
                            value.kind_name()
                        ),
                    );
                }
            }
            InstructionKind::Copy { dest, source } => {
                let Some(dest_ty) = self.local_type(function, *dest, span) else {
                    return;
                };
                // ADR-021: copying a resource is malformed MIR — its
                // owner identity may never be duplicated, whatever a
                // forged stored copyable bit claims. (Ordinary `Copy`
                // of a heap value remains the deep-copy snapshot the
                // borrow-lifetime rules describe for non-resources.)
                let mut visiting = HashSet::new();
                if self.type_contains_resource(dest_ty, &mut visiting) {
                    self.error(
                        span,
                        format!(
                            "copy of resource type `{dest_ty}` into {dest} is invalid; \
                             resources are move-only"
                        ),
                    );
                }
                // ADR-031: a `Child` owner identity may never be
                // duplicated by a forged `Copy` either, directly or
                // transitively inside an aggregate.
                let mut visiting = HashSet::new();
                if self.type_contains_child(dest_ty, &mut visiting) {
                    self.error(
                        span,
                        format!(
                            "copy of type `{dest_ty}` containing `Child` into {dest} is \
                             invalid; Child values are move-only"
                        ),
                    );
                }
                self.check_operand(function, source, dest_ty, initialized, span, "copy");
            }
            InstructionKind::Move { dest, source } => {
                let Some(dest_ty) = self.local_type(function, *dest, span) else {
                    return;
                };
                let source_ty = self.local_type(function, *source, span);
                if let Some(source_ty) = source_ty
                    && source_ty != dest_ty
                {
                    self.error(
                        span,
                        format!("move type mismatch: `{dest_ty}` from `{source_ty}`"),
                    );
                }
                if self.read_derived_views.contains(source) {
                    self.error(
                        span,
                        format!("cannot move out of read-derived borrowed view {source}"),
                    );
                } else if let Some(entry) = function.locals.get(source.index()) {
                    if entry.is_param && entry.param_mode != ParamMode::Take {
                        self.error(
                            span,
                            format!("cannot move out of borrowed parameter local {source}"),
                        );
                    } else if entry.is_borrowed {
                        self.error(span, format!("cannot move out of borrowed local {source}"));
                    }
                }
                self.check_operand(
                    function,
                    &Operand::Local(*source),
                    dest_ty,
                    initialized,
                    span,
                    "move",
                );
            }
            InstructionKind::MakeString { dest, .. } => {
                if let Some(dest_ty) = self.local_type(function, *dest, span)
                    && dest_ty != Type::primitive(Primitive::String)
                {
                    self.error(
                        span,
                        format!("string literal destination has type `{dest_ty}`"),
                    );
                }
            }
            InstructionKind::Drop { local } => {
                let _ = self.local_type(function, *local, span);
                if let Some(entry) = function.locals.get(local.index()) {
                    // ADR-021: only an owner (including `take`) can be
                    // dropped. A resource-typed borrowed parameter —
                    // Read, Mut (even when immediately replaced), or
                    // MutReceiver including `self` — or a derived
                    // borrowed view may never be dropped here.
                    if self.is_resource_ty(entry.ty)
                        && entry.is_param
                        && entry.param_mode != ParamMode::Take
                    {
                        self.error(
                            span,
                            format!(
                                "cannot drop resource borrowed parameter local {local}; \
                                 only an owner or `take` parameter can be dropped"
                            ),
                        );
                    } else if self.is_resource_ty(entry.ty) && entry.is_borrowed {
                        self.error(
                            span,
                            format!(
                                "cannot drop derived resource borrowed view {local}; \
                                 dropping a view would release another owner's resource"
                            ),
                        );
                    } else if entry.param_mode == ParamMode::MutReceiver {
                        self.error(
                            span,
                            format!("cannot drop receiver parameter local {local}"),
                        );
                    } else if entry.is_param && entry.param_mode == ParamMode::Read {
                        self.error(
                            span,
                            format!("cannot drop borrowed parameter local {local}"),
                        );
                    } else if entry.is_borrowed || self.read_derived_views.contains(local) {
                        self.error(span, format!("cannot drop borrowed local {local}"));
                    }
                }
                // The guarded-drop exemption is narrow: this exact Drop
                // must be the single drop on a structurally proven
                // `$flag_N` branch edge (see `guarded_drop_blocks`), and
                // flow must prove the flag can only be true while this
                // local is live. A forged, stale or alternate-predecessor
                // guard never satisfies both, so the normal consumed /
                // uninitialized check below decides.
                let guarded_exempt = guarded_drop.is_some_and(|guard| {
                    guard.local == *local
                        && initialized
                            .and_then(|state| state.get(guard.flag.index()))
                            .is_some_and(|flag_flow| flag_flow.flag_implies_live)
                });
                if !guarded_exempt
                    && let Some(flow) = initialized.and_then(|state| state.get(local.index()))
                    && !flow.live
                {
                    if flow.consumed {
                        self.error(span, format!("drop of moved-from local {local}"));
                    } else {
                        self.error(span, format!("use of uninitialized local {local} in drop"));
                    }
                }
            }
            InstructionKind::StructAlloc {
                dest,
                struct_symbol,
            } => {
                if let Some(dest_ty) = self.local_type(function, *dest, span)
                    && dest_ty != Type::Struct(*struct_symbol)
                {
                    self.error(
                        span,
                        format!("struct allocation destination has type `{dest_ty}`"),
                    );
                }
                match self.structs.get(struct_symbol) {
                    None => self.error(
                        span,
                        format!("struct allocation has unknown symbol {struct_symbol}"),
                    ),
                    Some(structure) if structure.collection.is_some() => self.error(
                        span,
                        format!(
                            "struct allocation cannot construct collection `{}`; collection handles come from collection operations only",
                            structure.name
                        ),
                    ),
                    Some(_) => {}
                }
            }
            InstructionKind::FieldLoad {
                dest,
                object,
                struct_symbol,
                field_index,
            } => {
                let Some(field_ty) = self
                    .structs
                    .get(struct_symbol)
                    .and_then(|s| s.fields.get(*field_index))
                    .map(|f| f.ty)
                else {
                    self.reject_raw_string_operand(object, span, "field load object");
                    self.error(span, "field load has unknown struct/field");
                    return;
                };
                if let Some(dest_ty) = self.local_type(function, *dest, span)
                    && dest_ty != field_ty
                {
                    self.error(span, format!("field load destination has type `{dest_ty}`"));
                }
                self.check_operand(
                    function,
                    object,
                    Type::Struct(*struct_symbol),
                    initialized,
                    span,
                    "field load object",
                );
            }
            InstructionKind::FieldStore {
                object,
                struct_symbol,
                field_index,
                value,
            } => {
                if self.read_derived_views.contains(object) {
                    self.error(
                        span,
                        format!("cannot mutate field of read-only iteration view {object}"),
                    );
                }
                let Some(field_ty) = self
                    .structs
                    .get(struct_symbol)
                    .and_then(|s| s.fields.get(*field_index))
                    .map(|f| f.ty)
                else {
                    self.error(span, "field store has unknown struct/field");
                    return;
                };
                if let Some(object_ty) = self.local_type(function, *object, span)
                    && object_ty != Type::Struct(*struct_symbol)
                {
                    self.error(span, format!("field store object has type `{object_ty}`"));
                }
                self.check_operand(
                    function,
                    &Operand::Local(*object),
                    Type::Struct(*struct_symbol),
                    initialized,
                    span,
                    "field store object",
                );
                self.check_operand(
                    function,
                    value,
                    field_ty,
                    initialized,
                    span,
                    "field store value",
                );
                self.check_store_transfer(function, value, field_ty, span, "field store");
                self.check_value_complete(function, value, initialized, span, "field store value");
            }
            InstructionKind::EnumAlloc {
                dest,
                enum_symbol,
                variant_index,
            } => {
                if let Some(dest_ty) = self.local_type(function, *dest, span)
                    && dest_ty != Type::Enum(*enum_symbol)
                {
                    self.error(
                        span,
                        format!("enum allocation destination has type `{dest_ty}`"),
                    );
                }
                match self.enums.get(enum_symbol) {
                    None => {
                        self.error(
                            span,
                            format!("enum allocation has unknown symbol {enum_symbol}"),
                        );
                    }
                    Some(enumeration) if *variant_index >= enumeration.variants.len() => {
                        self.error(
                            span,
                            format!(
                                "enum allocation has unknown variant index {variant_index} for enum `{}`",
                                enumeration.name
                            ),
                        );
                    }
                    _ => {}
                }
            }
            InstructionKind::EnumFieldStore {
                object,
                enum_symbol,
                variant_index,
                field_index,
                value,
            } => {
                if self.read_derived_views.contains(object) {
                    self.error(
                        span,
                        format!("cannot mutate enum payload of read-only iteration view {object}"),
                    );
                }
                let Some(field_ty) = self
                    .enums
                    .get(enum_symbol)
                    .and_then(|enumeration| enumeration.variants.get(*variant_index))
                    .and_then(|variant| variant.payload.get(*field_index))
                    .map(|field| field.ty)
                else {
                    self.error(span, "enum field store has unknown enum/variant/field");
                    return;
                };
                if let Some(object_ty) = self.local_type(function, *object, span)
                    && object_ty != Type::Enum(*enum_symbol)
                {
                    self.error(
                        span,
                        format!("enum field store object has type `{object_ty}`"),
                    );
                }
                self.check_operand(
                    function,
                    &Operand::Local(*object),
                    Type::Enum(*enum_symbol),
                    initialized,
                    span,
                    "enum field store object",
                );
                self.check_operand(
                    function,
                    value,
                    field_ty,
                    initialized,
                    span,
                    "enum field store value",
                );
                self.check_store_transfer(function, value, field_ty, span, "enum field store");
                self.check_value_complete(
                    function,
                    value,
                    initialized,
                    span,
                    "enum field store value",
                );
                // The stored variant must be the object's known active
                // variant (set by `EnumAlloc`, propagated by
                // `Move`/`Copy`/`Clone`); an unknown or different active
                // variant would write through the wrong union arm (B1).
                if let Some(flow) = initialized.and_then(|state| state.get(object.index())) {
                    match flow.enum_variant {
                        Some(active) if active == *variant_index => {}
                        Some(active) => {
                            self.error(
                                span,
                                format!(
                                    "enum field store variant {variant_index} does not match active variant {active} of local {object}"
                                ),
                            );
                        }
                        None => {
                            self.error(
                                span,
                                format!(
                                    "enum field store variant {variant_index} has no known active variant for local {object}"
                                ),
                            );
                        }
                    }
                }
            }
            InstructionKind::EnumUnpack {
                object,
                enum_symbol,
                variant_index,
                dests,
            } => {
                let Some(enumeration) = self.enums.get(enum_symbol).cloned() else {
                    self.error(
                        span,
                        format!("enum unpack has unknown symbol {enum_symbol}"),
                    );
                    return;
                };
                let Some(variant) = enumeration.variants.get(*variant_index) else {
                    self.error(
                        span,
                        format!(
                            "enum unpack has unknown variant index {variant_index} for enum `{}`",
                            enumeration.name
                        ),
                    );
                    return;
                };
                if let Some(object_ty) = self.local_type(function, *object, span)
                    && object_ty != Type::Enum(*enum_symbol)
                {
                    self.error(span, format!("enum unpack object has type `{object_ty}`"));
                }
                self.check_operand(
                    function,
                    &Operand::Local(*object),
                    Type::Enum(*enum_symbol),
                    initialized,
                    span,
                    "enum unpack object",
                );
                // Atomic transfer consumes the shell, so the shell must
                // be an owned local: never a borrowed parameter view
                // (the caller's payload would be stolen) or a borrowed
                // projection temporary. Valid lowering unpacks only the
                // fresh match shell.
                if let Some(entry) = function.locals.get(object.index()) {
                    if entry.is_param && entry.param_mode != ParamMode::Take {
                        self.error(
                            span,
                            format!(
                                "cannot unpack borrowed parameter local {object}; unpacking consumes the enum shell"
                            ),
                        );
                    } else if entry.is_borrowed || self.read_derived_views.contains(object) {
                        self.error(
                            span,
                            format!(
                                "cannot unpack borrowed local {object}; unpacking consumes the enum shell"
                            ),
                        );
                    }
                }
                if dests.len() != variant.payload.len() {
                    self.error(
                        span,
                        format!(
                            "enum unpack has {} destination(s) for variant `{}` of enum `{}` with {} payload field(s); all fields transfer together",
                            dests.len(),
                            variant.name,
                            enumeration.name,
                            variant.payload.len()
                        ),
                    );
                }
                let mut seen_dests: HashSet<LocalId> = HashSet::new();
                for (dest, field) in dests.iter().zip(variant.payload.iter()) {
                    if !seen_dests.insert(*dest) {
                        self.error(span, format!("enum unpack destination {dest} is repeated"));
                    }
                    if dest == object {
                        self.error(
                            span,
                            format!(
                                "enum unpack destination {dest} aliases its object; unpacking consumes the shell"
                            ),
                        );
                    }
                    if let Some(dest_ty) = self.local_type(function, *dest, span)
                        && dest_ty != field.ty
                    {
                        self.error(
                            span,
                            format!(
                                "enum unpack destination {dest} has type `{dest_ty}`, expected payload type `{}`",
                                field.ty
                            ),
                        );
                    }
                }
                // Reachable-flow requirements: the object must be live,
                // refined to exactly this variant by the dispatch edge
                // that reached this block (never a stale refinement —
                // any slot replacement clears it), and completely
                // constructed when its construction is tracked.
                if let Some(flow) = initialized.and_then(|state| state.get(object.index())) {
                    match flow.enum_variant {
                        Some(active) if active == *variant_index => {}
                        Some(active) => {
                            self.error(
                                span,
                                format!(
                                    "enum unpack variant {variant_index} does not match active variant {active} of local {object}"
                                ),
                            );
                        }
                        None => {
                            self.error(
                                span,
                                format!(
                                    "enum unpack variant {variant_index} has no known active variant for local {object}; unpacking requires a preceding enum dispatch refinement"
                                ),
                            );
                        }
                    }
                    if let Some(stored) = &flow.enum_stored
                        && !stored.get(*variant_index).is_some_and(|flags| {
                            flags.len() == variant.payload.len()
                                && flags.iter().all(|stored_field| *stored_field)
                        })
                    {
                        self.error(
                            span,
                            format!(
                                "enum unpack of incompletely constructed enum local {object}; every payload field of variant `{}` must be stored before unpacking",
                                variant.name
                            ),
                        );
                    }
                }
            }
            InstructionKind::ArrayAlloc {
                dest,
                element,
                length,
            } => {
                let expected = Type::Array {
                    element: *element,
                    length: *length,
                };
                if let Err(reason) = self.check_type_storage(expected) {
                    self.error(
                        span,
                        format!("array allocation has invalid metadata: {reason}"),
                    );
                }
                if let Some(dest_ty) = self.local_type(function, *dest, span)
                    && dest_ty != expected
                {
                    self.error(
                        span,
                        format!("array allocation destination has type `{dest_ty}`"),
                    );
                }
            }
            InstructionKind::IndexLoad {
                dest,
                object,
                index,
                length,
            } => {
                let object_ty = match object {
                    Operand::Local(local) => function.locals.get(local.index()).map(|l| l.ty),
                    Operand::Const(_) => None,
                };
                let (element, actual_len) = match object_ty {
                    Some(Type::Array { element, length }) => (element, length),
                    _ => {
                        self.reject_raw_string_operand(object, span, "index load object");
                        self.error(span, "index load object is not an array handle");
                        return;
                    }
                };
                if actual_len != *length {
                    self.error(span, "index load length does not match array type");
                }
                if let Some(dest_ty) = self.local_type(function, *dest, span)
                    && dest_ty != element.to_type()
                {
                    self.error(span, format!("index load destination has type `{dest_ty}`"));
                }
                self.check_operand(
                    function,
                    object,
                    Type::Array {
                        element,
                        length: *length,
                    },
                    initialized,
                    span,
                    "index load object",
                );
                self.check_operand(function, index, Type::int(), initialized, span, "index");
            }
            InstructionKind::IndexStore {
                object,
                index,
                length,
                value,
            } => {
                if self.read_derived_views.contains(object) {
                    self.error(
                        span,
                        format!("cannot mutate element of read-only iteration view {object}"),
                    );
                }
                let object_ty = function.locals.get(object.index()).map(|l| l.ty);
                let (element, actual_len) = match object_ty {
                    Some(Type::Array { element, length }) => (element, length),
                    _ => {
                        self.error(span, "index store object is not an array handle");
                        return;
                    }
                };
                if actual_len != *length {
                    self.error(span, "index store length does not match array type");
                }
                self.check_operand(
                    function,
                    &Operand::Local(*object),
                    Type::Array {
                        element,
                        length: *length,
                    },
                    initialized,
                    span,
                    "index store object",
                );
                self.check_operand(function, index, Type::int(), initialized, span, "index");
                self.check_operand(
                    function,
                    value,
                    element.to_type(),
                    initialized,
                    span,
                    "index store value",
                );
                self.check_store_transfer(function, value, element.to_type(), span, "index store");
                self.check_value_complete(function, value, initialized, span, "index store value");
            }
            InstructionKind::Clone { dest, source } => {
                let Some(dest_ty) = self.local_type(function, *dest, span) else {
                    return;
                };
                if matches!(dest_ty, Type::Primitive(Primitive::Void)) {
                    self.error(span, "clone destination cannot be void");
                }
                // ADR-021: resources are move-only; cloning one would
                // duplicate the owner identity.
                let mut visiting = HashSet::new();
                if self.type_contains_resource(dest_ty, &mut visiting) {
                    self.error(
                        span,
                        format!(
                            "clone of resource type `{dest_ty}` into {dest} is invalid; \
                             resources are move-only"
                        ),
                    );
                }
                // ADR-031: `Child` is sealed and never cloneable,
                // including transitively inside aggregates (struct
                // fields and enum payloads such as `Option[Child]`
                // or `Result[Child, ProcessError]`).
                let mut visiting = HashSet::new();
                if self.type_contains_child(dest_ty, &mut visiting) {
                    self.error(
                        span,
                        format!(
                            "clone of type `{dest_ty}` containing `Child` into {dest} is \
                             invalid; Child values are move-only"
                        ),
                    );
                }
                self.check_operand(function, source, dest_ty, initialized, span, "clone");
                self.check_value_complete(function, source, initialized, span, "clone source");
            }
            InstructionKind::Unary { dest, op, operand } => {
                let Some(dest_ty) = self.local_type(function, *dest, span) else {
                    return;
                };
                match op {
                    UnaryOp::Not => {
                        if !matches!(dest_ty.as_primitive(), Some(Primitive::Bool)) {
                            self.error(
                                span,
                                format!("`not` requires bool destination, found `{dest_ty}`"),
                            );
                        }
                        self.check_operand(
                            function,
                            operand,
                            dest_ty,
                            initialized,
                            span,
                            "unary `not`",
                        );
                    }
                    UnaryOp::Neg => {
                        let valid = dest_ty.as_primitive().is_some_and(|primitive| {
                            primitive.is_signed_integer() || primitive.is_float()
                        });
                        if !valid {
                            self.error(span, format!("unary `-` is not valid for `{dest_ty}`"));
                        }
                        self.check_operand(
                            function,
                            operand,
                            dest_ty,
                            initialized,
                            span,
                            "unary `-`",
                        );
                    }
                }
            }
            InstructionKind::Binary {
                dest,
                op,
                operand_ty,
                lhs,
                rhs,
            } => {
                let dest_ty = self.local_type(function, *dest, span);
                if op.is_arithmetic() {
                    if *op == BinaryOp::Add && *operand_ty == Type::primitive(Primitive::String) {
                        if let Some(dest_ty) = dest_ty
                            && dest_ty != *operand_ty
                        {
                            self.error(span, "string concat destination type mismatch");
                        }
                    } else if let Some(dest_ty) = dest_ty
                        && dest_ty != *operand_ty
                    {
                        self.error(
                            span,
                            format!(
                                "arithmetic destination type `{dest_ty}` does not match operand type `{operand_ty}`"
                            ),
                        );
                    }
                    if *op == BinaryOp::Add && *operand_ty == Type::primitive(Primitive::String) {
                        // String concatenation is valid.
                    } else if !operand_ty.is_numeric() {
                        self.error(
                            span,
                            format!(
                                "arithmetic operator requires numeric operands, found `{operand_ty}`"
                            ),
                        );
                    } else if *op == BinaryOp::Rem && operand_ty.is_float() {
                        self.error(
                            span,
                            format!("`%` requires integer operands, found `{operand_ty}`"),
                        );
                    }
                } else {
                    if let Some(dest_ty) = dest_ty
                        && !matches!(dest_ty.as_primitive(), Some(Primitive::Bool))
                    {
                        self.error(
                            span,
                            format!("comparison destination must be bool, found `{dest_ty}`"),
                        );
                    }
                    let valid = match op {
                        BinaryOp::Eq | BinaryOp::Ne => operand_ty.is_value_type(),
                        _ => {
                            operand_ty.is_numeric()
                                || *operand_ty == Type::primitive(Primitive::String)
                        }
                    };
                    if !valid {
                        self.error(
                            span,
                            format!(
                                "comparison operator is not valid for operand type `{operand_ty}`"
                            ),
                        );
                    }
                }
                self.check_operand(
                    function,
                    lhs,
                    *operand_ty,
                    initialized,
                    span,
                    "binary left operand",
                );
                self.check_operand(
                    function,
                    rhs,
                    *operand_ty,
                    initialized,
                    span,
                    "binary right operand",
                );
            }
            InstructionKind::IterNext {
                dest,
                root,
                cursor,
                slot,
                found,
                source,
                mode,
            } => {
                self.verify_iter_next(
                    function,
                    *dest,
                    *root,
                    *cursor,
                    *slot,
                    *found,
                    *source,
                    *mode,
                    initialized,
                    span,
                );
            }
            InstructionKind::IterWriteBack {
                value,
                root,
                slot,
                source,
            } => {
                self.verify_iter_write_back(
                    function,
                    *value,
                    *root,
                    *slot,
                    *source,
                    initialized,
                    span,
                );
            }
            // Borrow markers are representation only here; their
            // exact placement is checked structurally per block in
            // `verify_borrow_markers`.
            InstructionKind::Borrow { .. }
            | InstructionKind::BorrowMut { .. }
            | InstructionKind::EndBorrow { .. } => {}
            InstructionKind::Call { dest, target, args } => match target {
                CallTarget::Print => {
                    if args.len() != 1 {
                        self.error(
                            span,
                            format!("`print` expects 1 argument, found {}", args.len()),
                        );
                    }
                    for arg in args {
                        self.check_print_operand(function, arg, initialized, span);
                    }
                    if dest.is_some() {
                        self.error(span, "`print` returns void but call has a destination");
                    }
                }
                CallTarget::Foreign(foreign_span) => {
                    self.verify_foreign_call(
                        function,
                        dest,
                        *foreign_span,
                        args,
                        initialized,
                        span,
                    );
                }
                CallTarget::Function(symbol) => {
                    // ADR-021: a destruction hook may be invoked only
                    // by the guarded drop path, never by an explicit
                    // MIR call — including from another hook.
                    if self.resource_hooks.contains(symbol) {
                        self.error(
                            span,
                            format!(
                                "explicit call to destruction hook symbol {symbol} is invalid; \
                                 hooks run only when the owner is dropped"
                            ),
                        );
                    }
                    let signature = self.signatures.get(symbol).cloned();
                    let Some(signature) = signature else {
                        let symbol = *symbol;
                        self.error(span, format!("call to unknown function symbol {symbol}"));
                        for arg in args {
                            self.check_operand_exists(function, arg, initialized, span, "call");
                        }
                        return;
                    };
                    if args.len() != signature.params.len() {
                        self.error(
                            span,
                            format!(
                                "function `{}` expects {} argument(s), found {}",
                                signature.name,
                                signature.params.len(),
                                args.len()
                            ),
                        );
                    }
                    for (index, arg) in args.iter().enumerate() {
                        match signature.params.get(index) {
                            Some(expected) => {
                                self.check_operand(
                                    function,
                                    arg,
                                    *expected,
                                    initialized,
                                    span,
                                    "call argument",
                                );
                                self.check_value_complete(
                                    function,
                                    arg,
                                    initialized,
                                    span,
                                    "call argument",
                                );
                            }
                            None => self.check_operand_exists(
                                function,
                                arg,
                                initialized,
                                span,
                                "call argument",
                            ),
                        }
                    }
                    // A `mut` argument local may not also be the call
                    // destination: copy-back and the result write would
                    // race (valid lowering always uses a fresh temp).
                    if let Some(dest) = dest {
                        for (index, arg) in args.iter().enumerate() {
                            if signature
                                .param_modes
                                .get(index)
                                .copied()
                                .is_some_and(|mode| mode.is_exclusive())
                                && *arg == Operand::Local(*dest)
                            {
                                self.error(
                                    span,
                                    format!(
                                        "call to `{}`: destination {dest} aliases a mut argument",
                                        signature.name
                                    ),
                                );
                            }
                        }
                    }
                    // Mode metadata consistency (P3.01): `mut`
                    // arguments must be locals that are not read-only
                    // parameters; `take` arguments must be owned locals
                    // (never borrowed views or borrowed parameters);
                    // and one local may not appear twice in a call
                    // unless every appearance is a read.
                    {
                        let mut seen_locals: HashMap<LocalId, ParamMode> = HashMap::new();
                        for (index, arg) in args.iter().enumerate() {
                            let Some(mode) = signature.param_modes.get(index).copied() else {
                                continue;
                            };
                            let Operand::Local(local) = arg else {
                                if mode != ParamMode::Read {
                                    self.error(
                                        span,
                                        format!(
                                            "call to `{}`: {:?} argument {} is not a local",
                                            signature.name, mode, index
                                        ),
                                    );
                                }
                                continue;
                            };
                            if let Some(entry) = function.locals.get(local.index()) {
                                match mode {
                                    ParamMode::Mut => {
                                        // Ordinary exclusive arguments
                                        // (review B4, shared with the
                                        // ownership pass): the operand
                                        // must be a mutable plain slot —
                                        // never a receiver (ADR-009),
                                        // read/`take` parameter, borrowed
                                        // view, or immutable local.
                                        if self.read_derived_views.contains(local) {
                                            self.error(
                                                span,
                                                format!(
                                                    "call to `{}`: cannot use read-only iteration view {local} as a mut argument",
                                                    signature.name
                                                ),
                                            );
                                        } else if entry.is_param
                                            && entry.param_mode == ParamMode::MutReceiver
                                        {
                                            self.error(
                                                span,
                                                format!(
                                                    "call to `{}`: cannot forward receiver local {local} as a mut argument",
                                                    signature.name
                                                ),
                                            );
                                        } else if entry.is_param
                                            && entry.param_mode != ParamMode::Mut
                                        {
                                            self.error(
                                                span,
                                                format!(
                                                    "call to `{}`: cannot mutably borrow read-only parameter local {local}",
                                                    signature.name
                                                ),
                                            );
                                        } else if entry.is_borrowed && !entry.mutable {
                                            self.error(
                                                span,
                                                format!(
                                                    "call to `{}`: cannot use borrowed local {local} as a mut argument",
                                                    signature.name
                                                ),
                                            );
                                        } else if !entry.mutable {
                                            self.error(
                                                span,
                                                format!(
                                                    "call to `{}`: cannot mutably borrow immutable local {local}",
                                                    signature.name
                                                ),
                                            );
                                        }
                                    }
                                    ParamMode::MutReceiver => {
                                        // Receiver position (distinct
                                        // from ordinary `mut`): projected
                                        // receivers arrive as borrowed
                                        // temps and are legitimate; plain
                                        // mutable slots and exclusive
                                        // parameters are too. Read/`take`
                                        // parameters, read-only iteration
                                        // bindings and immutable plain
                                        // locals are not.
                                        if self.read_derived_views.contains(local) {
                                            self.error(
                                                span,
                                                format!(
                                                    "call to `{}`: cannot call mutating method on read-only iteration view {local}",
                                                    signature.name
                                                ),
                                            );
                                        } else if entry.is_param && !entry.param_mode.is_exclusive()
                                        {
                                            self.error(
                                                span,
                                                format!(
                                                    "call to `{}`: cannot call mutating method through read-only parameter local {local}",
                                                    signature.name
                                                ),
                                            );
                                        } else if !entry.is_param
                                            && !entry.is_borrowed
                                            && !entry.mutable
                                        {
                                            self.error(
                                                span,
                                                format!(
                                                    "call to `{}`: cannot call mutating method on immutable local {local}",
                                                    signature.name
                                                ),
                                            );
                                        }
                                    }
                                    ParamMode::Take => {
                                        if entry.is_borrowed {
                                            self.error(
                                                span,
                                                format!(
                                                    "call to `{}`: cannot move borrowed local {local} into a take parameter",
                                                    signature.name
                                                ),
                                            );
                                        } else if entry.is_param
                                            && entry.param_mode != ParamMode::Take
                                        {
                                            self.error(
                                                span,
                                                format!(
                                                    "call to `{}`: cannot move out of borrowed parameter local {local}",
                                                    signature.name
                                                ),
                                            );
                                        }
                                    }
                                    ParamMode::Read => {}
                                }
                            }
                            match seen_locals.get(local).copied() {
                                Some(previous)
                                    if previous != ParamMode::Read || mode != ParamMode::Read =>
                                {
                                    self.error(
                                        span,
                                        format!(
                                            "call to `{}`: conflicting arguments for local {local} ({previous:?} and {mode:?} in one call)",
                                            signature.name
                                        ),
                                    );
                                }
                                Some(_) => {}
                                None => {
                                    seen_locals.insert(*local, mode);
                                }
                            }
                        }
                    }
                    if signature.return_type.is_void() {
                        if dest.is_some() {
                            self.error(
                                span,
                                format!(
                                    "call to void function `{}` has a destination",
                                    signature.name
                                ),
                            );
                        }
                    } else if let Some(dest) = dest
                        && let Some(dest_ty) = self.local_type(function, *dest, span)
                        && dest_ty != signature.return_type
                    {
                        self.error(
                            span,
                            format!(
                                "call destination type `{dest_ty}` does not match return type `{}` of `{}`",
                                signature.return_type, signature.name
                            ),
                        );
                    }
                }
                CallTarget::DiscardResult => {
                    // Dedicated acknowledgement target (ADR-019): one
                    // read argument, no destination, no runtime effect.
                    // The checker owns the `Result[T, E]` requirement;
                    // the verifier only enforces the MIR shape.
                    if args.len() != 1 {
                        self.error(
                            span,
                            format!("`discard_result` expects 1 argument, found {}", args.len()),
                        );
                    }
                    for arg in args {
                        self.check_operand_exists(
                            function,
                            arg,
                            initialized,
                            span,
                            "discard_result argument",
                        );
                        self.check_value_complete(
                            function,
                            arg,
                            initialized,
                            span,
                            "discard_result argument",
                        );
                    }
                    if dest.is_some() {
                        self.error(
                            span,
                            "`discard_result` returns void but call has a destination",
                        );
                    }
                }
                CallTarget::AssertEqInt | CallTarget::AssertNeInt => {
                    // Bundled `std.testing` assertions (ADR-027,
                    // P3.40): exactly two `int` read operands and no
                    // destination. The checker owns the call-site
                    // signature (`E2010`/`E2005` against the bundled
                    // declaration); the verifier only enforces the
                    // MIR shape, like `discard_result` above.
                    let helper = if matches!(*target, CallTarget::AssertEqInt) {
                        "assert_eq_int"
                    } else {
                        "assert_ne_int"
                    };
                    if args.len() != 2 {
                        self.error(
                            span,
                            format!("`{helper}` expects 2 arguments, found {}", args.len()),
                        );
                    }
                    if let Some(arg) = args.first() {
                        self.check_operand(
                            function,
                            arg,
                            Type::int(),
                            initialized,
                            span,
                            "testing assertion actual",
                        );
                    }
                    if let Some(arg) = args.get(1) {
                        self.check_operand(
                            function,
                            arg,
                            Type::int(),
                            initialized,
                            span,
                            "testing assertion expected",
                        );
                    }
                    if dest.is_some() {
                        self.error(
                            span,
                            format!("`{helper}` returns void but call has a destination"),
                        );
                    }
                }
                CallTarget::Clone => {
                    if args.len() != 1 {
                        self.error(
                            span,
                            format!("`clone` expects 1 argument, found {}", args.len()),
                        );
                    }
                    if let Some(dest) = dest {
                        if let Some(dest_ty) = self.local_type(function, *dest, span) {
                            if matches!(dest_ty, Type::Primitive(Primitive::Void)) {
                                self.error(span, "`clone` destination cannot be void");
                            }
                            let mut visiting = HashSet::new();
                            if self.type_contains_resource(dest_ty, &mut visiting) {
                                self.error(
                                    span,
                                    format!(
                                        "`clone` of resource type `{dest_ty}` is invalid; \
                                         resources are move-only"
                                    ),
                                );
                            }
                            // ADR-031: the builtin `clone(...)` call
                            // is rejected for `Child` destination
                            // types exactly like the `Clone`
                            // instruction, transitively through
                            // aggregates.
                            let mut visiting = HashSet::new();
                            if self.type_contains_child(dest_ty, &mut visiting) {
                                self.error(
                                    span,
                                    format!(
                                        "`clone` of type `{dest_ty}` containing `Child` is \
                                         invalid; Child values are move-only"
                                    ),
                                );
                            }
                            if let Some(arg) = args.first() {
                                self.check_operand(
                                    function,
                                    arg,
                                    dest_ty,
                                    initialized,
                                    span,
                                    "clone argument",
                                );
                            }
                        }
                    } else {
                        self.error(span, "`clone` call has no destination");
                    }
                }
                CallTarget::BufferNew => {
                    if !args.is_empty() {
                        self.error(span, "`buffer_new` takes no arguments");
                    }
                    if let Some(dest) = dest
                        && let Some(dest_ty) = self.local_type(function, *dest, span)
                        && dest_ty != Type::primitive(Primitive::Buffer)
                    {
                        self.error(span, "`buffer_new` destination must be buffer");
                    }
                }
                CallTarget::BufferPush => {
                    if args.len() != 2 {
                        self.error(
                            span,
                            format!("`buffer_push` expects 2 arguments, found {}", args.len()),
                        );
                    }
                    if let Some(arg) = args.first() {
                        if let Operand::Local(local) = arg
                            && self.read_derived_views.contains(local)
                        {
                            self.error(
                                span,
                                format!(
                                    "cannot mutate buffer through read-only iteration view {local}"
                                ),
                            );
                        }
                        self.check_operand(
                            function,
                            arg,
                            Type::primitive(Primitive::Buffer),
                            initialized,
                            span,
                            "buffer_push buffer",
                        );
                    }
                    if let Some(arg) = args.get(1) {
                        self.check_operand(
                            function,
                            arg,
                            Type::primitive(Primitive::U8),
                            initialized,
                            span,
                            "buffer_push byte",
                        );
                    }
                    if dest.is_some() {
                        self.error(
                            span,
                            "`buffer_push` returns void but call has a destination",
                        );
                    }
                }
                CallTarget::BufferGet => {
                    if args.len() != 2 {
                        self.error(
                            span,
                            format!("`buffer_get` expects 2 arguments, found {}", args.len()),
                        );
                    }
                    if let Some(arg) = args.first() {
                        self.check_operand(
                            function,
                            arg,
                            Type::primitive(Primitive::Buffer),
                            initialized,
                            span,
                            "buffer_get buffer",
                        );
                    }
                    if let Some(arg) = args.get(1) {
                        self.check_operand(
                            function,
                            arg,
                            Type::int(),
                            initialized,
                            span,
                            "buffer_get index",
                        );
                    }
                    if let Some(dest) = dest
                        && let Some(dest_ty) = self.local_type(function, *dest, span)
                        && dest_ty != Type::primitive(Primitive::U8)
                    {
                        self.error(span, "`buffer_get` destination must be u8");
                    }
                }
                CallTarget::DecodeUtf8 | CallTarget::EncodeUtf8 => {
                    let (input, output) = if matches!(target, CallTarget::DecodeUtf8) {
                        (Primitive::Buffer, Primitive::String)
                    } else {
                        (Primitive::String, Primitive::Buffer)
                    };
                    if let [arg] = args.as_slice() {
                        self.check_operand(
                            function,
                            arg,
                            Type::primitive(input),
                            initialized,
                            span,
                            "UTF-8 input",
                        );
                    } else {
                        self.error(span, "UTF-8 conversion expects one argument");
                    }
                    if dest.and_then(|id| self.local_type(function, id, span))
                        != Some(Type::primitive(output))
                    {
                        self.error(span, "UTF-8 conversion needs a matching owned destination");
                    }
                }
                CallTarget::BufferLen => {
                    if args.len() != 1 {
                        self.error(
                            span,
                            format!("`buffer_len` expects 1 argument, found {}", args.len()),
                        );
                    }
                    if let Some(arg) = args.first() {
                        self.check_operand(
                            function,
                            arg,
                            Type::primitive(Primitive::Buffer),
                            initialized,
                            span,
                            "buffer_len buffer",
                        );
                    }
                    if let Some(dest) = dest
                        && let Some(dest_ty) = self.local_type(function, *dest, span)
                        && dest_ty != Type::int()
                    {
                        self.error(span, "`buffer_len` destination must be int");
                    }
                }
                CallTarget::StringLen | CallTarget::WriteStdout | CallTarget::WriteStderr => {
                    if args.len() != 1 {
                        self.error(
                            span,
                            format!("{target:?} expects 1 argument, found {}", args.len()),
                        );
                    }
                    if let Some(arg) = args.first() {
                        self.check_operand(
                            function,
                            arg,
                            Type::primitive(Primitive::String),
                            initialized,
                            span,
                            "string input",
                        );
                    }
                    if let Some(dest) = dest
                        && let Some(dest_ty) = self.local_type(function, *dest, span)
                        && dest_ty != Type::int()
                    {
                        self.error(span, format!("{target:?} destination must be int"));
                    }
                }
                CallTarget::HashValue => {
                    if args.len() != 1 {
                        self.error(
                            span,
                            format!("primitive hash expects 1 argument, found {}", args.len()),
                        );
                    }
                    if let Some(arg) = args.first() {
                        let arg_ty = match arg {
                            Operand::Local(local) => {
                                function.locals.get(local.index()).map(|entry| entry.ty)
                            }
                            Operand::Const(_) => None,
                        };
                        match arg_ty {
                            Some(ty)
                                if matches!(
                                    ty,
                                    Type::Primitive(
                                        Primitive::Bool
                                            | Primitive::String
                                            | Primitive::I8
                                            | Primitive::I16
                                            | Primitive::I32
                                            | Primitive::I64
                                            | Primitive::Int
                                            | Primitive::U8
                                            | Primitive::U16
                                            | Primitive::U32
                                            | Primitive::U64
                                            | Primitive::Usize
                                    )
                                ) =>
                            {
                                self.check_operand(
                                    function,
                                    arg,
                                    ty,
                                    initialized,
                                    span,
                                    "primitive hash argument",
                                );
                            }
                            _ => {
                                self.reject_raw_string_operand(arg, span, "primitive hash");
                                self.error(span, "`hash` argument must be a hashable primitive");
                            }
                        }
                    }
                    if dest.is_none() {
                        self.error(span, "`hash` call requires a destination");
                    } else if let Some(dest) = dest
                        && let Some(dest_ty) = self.local_type(function, *dest, span)
                        && dest_ty != Type::int()
                    {
                        self.error(span, "`hash` destination must be int");
                    }
                }
                CallTarget::ArrayLen => {
                    if args.len() != 1 {
                        self.error(
                            span,
                            format!("`len` expects 1 argument, found {}", args.len()),
                        );
                    }
                    if let Some(arg) = args.first() {
                        let arg_ty = match arg {
                            Operand::Local(local) => {
                                function.locals.get(local.index()).map(|entry| entry.ty)
                            }
                            Operand::Const(_) => None,
                        };
                        match arg_ty {
                            Some(Type::Array { element, length }) => {
                                self.check_operand(
                                    function,
                                    arg,
                                    Type::Array { element, length },
                                    initialized,
                                    span,
                                    "len array",
                                );
                            }
                            _ => {
                                self.reject_raw_string_operand(arg, span, "len array");
                                self.error(span, "`len` argument is not a fixed-size array");
                            }
                        }
                    }
                    if let Some(dest) = dest
                        && let Some(dest_ty) = self.local_type(function, *dest, span)
                        && dest_ty != Type::int()
                    {
                        self.error(span, "`len` destination must be int");
                    }
                }
                CallTarget::IntToString => {
                    if args.len() != 1 {
                        self.error(
                            span,
                            format!("`to_string` expects 1 argument, found {}", args.len()),
                        );
                    }
                    if let Some(arg) = args.first() {
                        self.check_display_operand(
                            function,
                            arg,
                            initialized,
                            span,
                            "to_string argument",
                        );
                    }
                    if let Some(dest) = dest
                        && let Some(dest_ty) = self.local_type(function, *dest, span)
                        && dest_ty != Type::primitive(Primitive::String)
                    {
                        self.error(span, "`to_string` destination must be string");
                    }
                }
                CallTarget::MonotonicNs | CallTarget::UnixNs => {
                    // Trusted private clock reads (P3.40): no
                    // arguments, an `int` destination, like the
                    // memory-counter builtins.
                    if !args.is_empty() {
                        self.error(
                            span,
                            format!("clock operation takes no arguments, found {}", args.len()),
                        );
                    }
                    for arg in args {
                        self.check_operand_exists(
                            function,
                            arg,
                            initialized,
                            span,
                            "clock operation argument",
                        );
                    }
                    if let Some(dest) = dest
                        && let Some(dest_ty) = self.local_type(function, *dest, span)
                        && dest_ty != Type::int()
                    {
                        self.error(span, "clock operation destination must be int");
                    }
                }
                CallTarget::ReadLine => {
                    // Trusted private operation (ADR-020): no
                    // arguments, destination exactly the reviewed
                    // `Result[string, InputError]` specialization
                    // (recognized structurally by enum name and its
                    // payload types, never by symbol number).
                    if !args.is_empty() {
                        self.error(
                            span,
                            format!("`__read_line` takes no arguments, found {}", args.len()),
                        );
                    }
                    for arg in args {
                        self.check_operand_exists(
                            function,
                            arg,
                            initialized,
                            span,
                            "__read_line argument",
                        );
                    }
                    match dest {
                        Some(dest) => {
                            if let Some(dest_ty) = self.local_type(function, *dest, span)
                                && !self.is_read_line_result_type(dest_ty)
                            {
                                self.error(
                                    span,
                                    format!(
                                        "`__read_line` destination must be \
                                         `Result[string, InputError]`, found `{dest_ty}`"
                                    ),
                                );
                            }
                        }
                        None => {
                            self.error(span, "`__read_line` call has no destination");
                        }
                    }
                }
                CallTarget::StringByteAt => {
                    // Trusted private operation (ADR-020): checked
                    // UTF-8 byte access, like `buffer_get` with
                    // string/int arguments and an `int` destination.
                    if args.len() != 2 {
                        self.error(
                            span,
                            format!("`__byte_at` expects 2 arguments, found {}", args.len()),
                        );
                    }
                    if let Some(arg) = args.first() {
                        self.check_operand(
                            function,
                            arg,
                            Type::primitive(Primitive::String),
                            initialized,
                            span,
                            "__byte_at text",
                        );
                    }
                    if let Some(arg) = args.get(1) {
                        self.check_operand(
                            function,
                            arg,
                            Type::int(),
                            initialized,
                            span,
                            "__byte_at index",
                        );
                    }
                    if let Some(dest) = dest
                        && let Some(dest_ty) = self.local_type(function, *dest, span)
                        && dest_ty != Type::int()
                    {
                        self.error(span, "`__byte_at` destination must be int");
                    }
                }
                CallTarget::StringSlice => {
                    // Trusted private operation (ADR-027): checked
                    // UTF-8 byte-range slice, like `__byte_at` with
                    // string/int/int arguments and a `string`
                    // destination. Range and scalar-boundary
                    // failures trap at runtime in both backends.
                    if args.len() != 3 {
                        self.error(
                            span,
                            format!("`__slice` expects 3 arguments, found {}", args.len()),
                        );
                    }
                    if let Some(arg) = args.first() {
                        self.check_operand(
                            function,
                            arg,
                            Type::primitive(Primitive::String),
                            initialized,
                            span,
                            "__slice text",
                        );
                    }
                    if let Some(arg) = args.get(1) {
                        self.check_operand(
                            function,
                            arg,
                            Type::int(),
                            initialized,
                            span,
                            "__slice start",
                        );
                    }
                    if let Some(arg) = args.get(2) {
                        self.check_operand(
                            function,
                            arg,
                            Type::int(),
                            initialized,
                            span,
                            "__slice end",
                        );
                    }
                    if let Some(dest) = dest
                        && let Some(dest_ty) = self.local_type(function, *dest, span)
                        && dest_ty != Type::primitive(Primitive::String)
                    {
                        self.error(span, "`__slice` destination must be string");
                    }
                }
                CallTarget::Env(op) => {
                    // Private `std.env`/`std.fs`/`std.json`/`std.process` operation
                    // (ADR-029/ADR-030):
                    // authorized only inside its granted wrapper,
                    // with the ordinary call window projected from
                    // the shared descriptor (see `verify_env_call`).
                    self.verify_env_call(function, *dest, *op, args, span, initialized);
                }
                CallTarget::Collection {
                    op,
                    hash,
                    equals,
                    copy_a,
                    copy_b,
                } => {
                    self.verify_collection_call(
                        function,
                        *dest,
                        *op,
                        *hash,
                        *equals,
                        *copy_a,
                        *copy_b,
                        args,
                        span,
                        initialized,
                    );
                }
                CallTarget::AllocCount | CallTarget::FreeCount | CallTarget::LiveAllocations => {
                    if !args.is_empty() {
                        self.error(span, "memory counter builtin takes no arguments");
                    }
                    if let Some(dest) = dest
                        && let Some(dest_ty) = self.local_type(function, *dest, span)
                        && dest_ty != Type::int()
                    {
                        self.error(span, "memory counter destination must be int");
                    }
                }
            },
        }
    }

    /// Validates the granted `std.env`/`std.fs`/`std.json`/`std.process` context
    /// against this module (ADR-029/ADR-030): every granted wrapper
    /// present in the module must carry exactly the reviewed
    /// operation signature, and the canonical enums the present
    /// wrappers (or any env call) need — including nested shapes,
    /// the unit success of `Result[void, FileError]` and the
    /// nested `JsonError`/`Option[JsonValue]` shapes of the JSON
    /// results — must be granted and match their reviewed shapes
    /// and layouts. With no grants this is a no-op; each env call
    /// is then rejected at its own site by
    /// [`Self::verify_env_call`].
    fn validate_env_grants(&mut self, module: &MirModule) {
        let Some(grants) = self.env_grants.clone() else {
            return;
        };
        let mut needed: HashSet<EnvOp> = HashSet::new();
        for function in &module.functions {
            let Some(symbol) = function.symbol else {
                continue;
            };
            let Some(op) = grants.wrappers.get(&symbol).copied() else {
                continue;
            };
            needed.insert(op);
            let Some(signature) = self.signatures.get(&symbol).cloned() else {
                continue;
            };
            let descriptor = env_calls::descriptor(op, function.span, Some(&grants));
            let return_matches = match descriptor.return_type {
                env_calls::EnvReturnShape::Void => signature.return_type.is_void(),
                env_calls::EnvReturnShape::Type(expected) => signature.return_type == expected,
                env_calls::EnvReturnShape::Unavailable => true,
            };
            if signature.params != descriptor.params
                || signature.param_modes != descriptor.modes
                || !return_matches
            {
                let span = function.span;
                self.error(
                    span,
                    format!(
                        "granted env wrapper `{}` (symbol {symbol}) signature does not \
                         match the reviewed `{}` operation signature",
                        signature.name,
                        env_calls::op_spelling(op)
                    ),
                );
            }
        }
        for function in module
            .functions
            .iter()
            .chain(module.tests.iter().map(|test| &test.function))
        {
            for block in &function.blocks {
                for instruction in &block.instructions {
                    if let InstructionKind::Call {
                        target: CallTarget::Env(op),
                        ..
                    } = &instruction.kind
                    {
                        needed.insert(*op);
                    }
                }
            }
        }
        let errors = env_calls::validate_canonical_shapes(&self.enums, &grants, &needed);
        for error in errors {
            self.error_spanless(error);
        }
    }

    /// Verifies one private `std.env`/`std.fs`/`std.json`/`std.process` operation
    /// call (ADR-029/ADR-030)
    /// through the ordinary function-call rules: the shared
    /// descriptor supplies arity, parameter types and modes; the
    /// call is authorized only inside its granted wrapper; mode
    /// rules mirror the user-call checks (a forwarded `mut`
    /// parameter is legitimate, an immutable or borrowed local is
    /// not; a `take` argument must be an owned local); and exactly
    /// one fresh destination is required unless the operation is
    /// void. The matching borrow markers and flow effects are
    /// handled by `expected_borrows_for` and
    /// `apply_flow_transition`.
    fn verify_env_call(
        &mut self,
        function: &MirFunction,
        dest: Option<LocalId>,
        op: EnvOp,
        args: &[Operand],
        span: SourceSpan,
        initialized: Option<&[LocalFlow]>,
    ) {
        let spelling = env_calls::op_spelling(op);
        match self.env_grants.as_ref() {
            None => {
                self.error(
                    span,
                    format!(
                        "env operation `{spelling}` has no grant; default verification \
                         grants no env operations"
                    ),
                );
            }
            Some(grants) => {
                let authorized = function
                    .symbol
                    .is_some_and(|symbol| grants.wrappers.get(&symbol) == Some(&op));
                if !authorized {
                    let wrapper = grants
                        .wrappers
                        .iter()
                        .find(|(_, granted)| **granted == op)
                        .map(|(symbol, _)| *symbol);
                    match (function.symbol, wrapper) {
                        (Some(symbol), Some(wrapper)) => {
                            self.error(
                                span,
                                format!(
                                    "env operation `{spelling}` is not authorized in \
                                     function symbol {symbol}; only its granted wrapper \
                                     symbol {wrapper} may call it"
                                ),
                            );
                        }
                        (Some(symbol), None) => {
                            self.error(
                                span,
                                format!(
                                    "env operation `{spelling}` is not authorized in \
                                     function symbol {symbol}; no granted wrapper for \
                                     it is present in the verifier context"
                                ),
                            );
                        }
                        (None, Some(wrapper)) => {
                            self.error(
                                span,
                                format!(
                                    "env operation `{spelling}` is not authorized in a \
                                     test body; only its granted wrapper symbol \
                                     {wrapper} may call it"
                                ),
                            );
                        }
                        (None, None) => {
                            self.error(
                                span,
                                format!(
                                    "env operation `{spelling}` is not authorized in a \
                                     test body; no granted wrapper for it is present \
                                     in the verifier context"
                                ),
                            );
                        }
                    }
                }
            }
        }
        let descriptor = env_calls::descriptor(op, span, self.env_grants.as_ref());
        if descriptor.modes != descriptor.signature_modes {
            self.error(
                span,
                format!(
                    "env operation `{spelling}` descriptor modes {:?} do not match its \
                     signature modes {:?}",
                    descriptor.modes, descriptor.signature_modes
                ),
            );
        }
        let (expected_params, expected_return) = env_calls::expected_canonical(op);
        if descriptor.canonical_params != expected_params
            || descriptor.canonical_return != expected_return
        {
            self.error(
                span,
                format!(
                    "env operation `{spelling}` descriptor signature does not match the \
                     reviewed ADR-029/ADR-030 signature"
                ),
            );
        }
        if args.len() != descriptor.params.len() {
            self.error(
                span,
                format!(
                    "env operation `{spelling}` expects {} argument(s), found {}",
                    descriptor.params.len(),
                    args.len()
                ),
            );
        }
        for (index, arg) in args.iter().enumerate() {
            match descriptor.params.get(index) {
                Some(expected) => {
                    self.check_operand(
                        function,
                        arg,
                        *expected,
                        initialized,
                        span,
                        "env call argument",
                    );
                    self.check_value_complete(
                        function,
                        arg,
                        initialized,
                        span,
                        "env call argument",
                    );
                }
                None => {
                    self.check_operand_exists(function, arg, initialized, span, "env call argument")
                }
            }
        }
        // Mode metadata consistency, mirroring the user-call rules
        // in `verify_instruction`: `mut` arguments must be mutable
        // plain slots or forwarded `mut` parameters; `take`
        // arguments must be owned locals; one local may not appear
        // twice unless every appearance is a read.
        {
            let mut seen_locals: HashMap<LocalId, ParamMode> = HashMap::new();
            for (index, arg) in args.iter().enumerate() {
                let Some(mode) = descriptor.modes.get(index).copied() else {
                    continue;
                };
                let Operand::Local(local) = arg else {
                    if mode != ParamMode::Read {
                        self.error(
                            span,
                            format!(
                                "env operation `{spelling}`: {mode:?} argument {index} \
                                 is not a local"
                            ),
                        );
                    }
                    continue;
                };
                if let Some(entry) = function.locals.get(local.index()) {
                    match mode {
                        ParamMode::Mut => {
                            if self.read_derived_views.contains(local) {
                                self.error(
                                    span,
                                    format!(
                                        "env operation `{spelling}`: cannot use \
                                         read-only iteration view {local} as a mut argument"
                                    ),
                                );
                            } else if entry.is_param && entry.param_mode == ParamMode::MutReceiver {
                                self.error(
                                    span,
                                    format!(
                                        "env operation `{spelling}`: cannot forward \
                                         receiver local {local} as a mut argument"
                                    ),
                                );
                            } else if entry.is_param && entry.param_mode != ParamMode::Mut {
                                self.error(
                                    span,
                                    format!(
                                        "env operation `{spelling}`: cannot mutably \
                                         borrow read-only parameter local {local}"
                                    ),
                                );
                            } else if entry.is_borrowed && !entry.mutable {
                                self.error(
                                    span,
                                    format!(
                                        "env operation `{spelling}`: cannot use \
                                         borrowed local {local} as a mut argument"
                                    ),
                                );
                            } else if !entry.mutable {
                                self.error(
                                    span,
                                    format!(
                                        "env operation `{spelling}`: cannot mutably \
                                         borrow immutable local {local}"
                                    ),
                                );
                            }
                        }
                        ParamMode::MutReceiver => {
                            if self.read_derived_views.contains(local) {
                                self.error(
                                    span,
                                    format!(
                                        "env operation `{spelling}`: cannot call \
                                         mutating method on read-only iteration \
                                         view {local}"
                                    ),
                                );
                            } else if entry.is_param && !entry.param_mode.is_exclusive() {
                                self.error(
                                    span,
                                    format!(
                                        "env operation `{spelling}`: cannot call \
                                         mutating method through read-only parameter \
                                         local {local}"
                                    ),
                                );
                            } else if !entry.is_param && !entry.is_borrowed && !entry.mutable {
                                self.error(
                                    span,
                                    format!(
                                        "env operation `{spelling}`: cannot call \
                                         mutating method on immutable local {local}"
                                    ),
                                );
                            }
                        }
                        ParamMode::Take => {
                            if entry.is_borrowed {
                                self.error(
                                    span,
                                    format!(
                                        "env operation `{spelling}`: cannot move \
                                         borrowed local {local} into a take argument"
                                    ),
                                );
                            } else if entry.is_param && entry.param_mode != ParamMode::Take {
                                self.error(
                                    span,
                                    format!(
                                        "env operation `{spelling}`: cannot move out \
                                         of borrowed parameter local {local}"
                                    ),
                                );
                            }
                        }
                        ParamMode::Read => {}
                    }
                }
                match seen_locals.get(local).copied() {
                    Some(previous) if previous != ParamMode::Read || mode != ParamMode::Read => {
                        self.error(
                            span,
                            format!(
                                "env operation `{spelling}`: conflicting arguments for \
                                 local {local} ({previous:?} and {mode:?} in one call)"
                            ),
                        );
                    }
                    Some(_) => {}
                    None => {
                        seen_locals.insert(*local, mode);
                    }
                }
            }
        }
        match descriptor.return_type {
            env_calls::EnvReturnShape::Void => {
                if dest.is_some() {
                    self.error(
                        span,
                        format!(
                            "env operation `{spelling}` returns void but call has a \
                             destination"
                        ),
                    );
                }
            }
            env_calls::EnvReturnShape::Unavailable => {
                if dest.is_none() {
                    self.error(
                        span,
                        format!(
                            "env operation `{spelling}` requires exactly one \
                             destination but call has none"
                        ),
                    );
                }
            }
            env_calls::EnvReturnShape::Type(expected) => match dest {
                None => {
                    self.error(
                        span,
                        format!(
                            "env operation `{spelling}` requires exactly one \
                             destination but call has none"
                        ),
                    );
                }
                Some(dest) => {
                    if let Some(dest_ty) = self.local_type(function, dest, span)
                        && dest_ty != expected
                    {
                        self.error(
                            span,
                            format!(
                                "env operation `{spelling}` destination type \
                                 `{dest_ty}` does not match expected `{expected}`"
                            ),
                        );
                    }
                }
            },
        }
        // A destination may not alias an exclusive argument: the
        // result write would race the borrow. With the reviewed
        // env signatures the only exclusive argument belongs to
        // the void operation, so this is defense in depth.
        if let Some(dest) = dest {
            for (index, arg) in args.iter().enumerate() {
                if descriptor
                    .modes
                    .get(index)
                    .copied()
                    .is_some_and(|mode| mode.is_exclusive())
                    && *arg == Operand::Local(dest)
                {
                    self.error(
                        span,
                        format!(
                            "env operation `{spelling}`: destination {dest} aliases a \
                             mut argument"
                        ),
                    );
                }
            }
        }
    }

    /// Expected start markers for a call instruction: `None` only for
    /// a user call whose signature is unknown (its dedicated
    /// unknown-symbol diagnostic stands alone); builtin calls expect
    /// no markers at all. Private `std.env`/`std.fs`/`std.json`/`std.process`
    /// operations are not builtins for this purpose: ADR-029/
    /// ADR-030 project the ordinary function-call window from the
    /// shared descriptor, so an append takes `BorrowMut` on
    /// argument 0, count/at and the read-only JSON operations take
    /// `Borrow` on each handle argument 0 (and argument 1 where it
    /// is a string), and `take`/scalar arguments take none —
    /// exactly as `expected_borrows` derives from a user signature
    /// with the same modes and types.
    fn expected_borrows_for(
        &mut self,
        function: &MirFunction,
        kind: &InstructionKind,
        span: SourceSpan,
    ) -> Option<Vec<BorrowMarker>> {
        match kind {
            InstructionKind::Call {
                target: CallTarget::Function(symbol),
                args,
                ..
            } => {
                let signature = self.signatures.get(symbol)?;
                Some(expected_borrows(
                    args,
                    &signature.params,
                    &signature.param_modes,
                ))
            }
            InstructionKind::Call {
                target: CallTarget::Env(op),
                args,
                ..
            } => {
                let descriptor = env_calls::descriptor(*op, span, self.env_grants.as_ref());
                Some(expected_borrows(
                    args,
                    &descriptor.params,
                    &descriptor.modes,
                ))
            }
            InstructionKind::Call {
                target: CallTarget::Foreign(target),
                args,
                ..
            } => {
                let params = self.foreign_grants.signatures.get(target)?.params();
                let mut types = [Type::int(); ForeignSignature::MAX_PARAMS];
                for (ty, &param) in types.iter_mut().zip(params) {
                    *ty = Type::primitive(param);
                }
                Some(expected_borrows(
                    args,
                    &types[..params.len()],
                    &[ParamMode::Read; ForeignSignature::MAX_PARAMS][..params.len()],
                ))
            }
            InstructionKind::Call {
                target:
                    CallTarget::Collection {
                        op, copy_a, copy_b, ..
                    },
                args,
                ..
            } => {
                let modes = op.modes_with(*copy_a, *copy_b);
                if modes.is_empty() {
                    return Some(Vec::new());
                }
                let receiver_ty = match args.first() {
                    Some(Operand::Local(local)) => self
                        .local_type(function, *local, span)
                        .unwrap_or(Type::Error),
                    _ => Type::Error,
                };
                let info = self.collection_info_of_type(receiver_ty);
                let element = info
                    .as_ref()
                    .and_then(|info| info.element().or_else(|| info.key()))
                    .unwrap_or(Type::Error);
                let key = info
                    .as_ref()
                    .and_then(|info| info.key().or_else(|| info.element()))
                    .unwrap_or(Type::Error);
                let value = info
                    .as_ref()
                    .and_then(|info| info.value())
                    .unwrap_or(Type::Error);
                let mut params = Vec::with_capacity(modes.len());
                params.push(receiver_ty);
                match op {
                    yom_types::CollectionOp::ListPush
                    | yom_types::CollectionOp::ListContains
                    | yom_types::CollectionOp::SetInsert
                    | yom_types::CollectionOp::SetRemove
                    | yom_types::CollectionOp::SetContains => params.push(element),
                    yom_types::CollectionOp::ListRemoveAt
                    | yom_types::CollectionOp::ListGetCopy => params.push(Type::int()),
                    yom_types::CollectionOp::ListInsert => {
                        params.push(Type::int());
                        params.push(element);
                    }
                    yom_types::CollectionOp::ListSetCopy => {
                        params.push(Type::int());
                        params.push(element);
                    }
                    yom_types::CollectionOp::MapInsert => {
                        params.push(key);
                        params.push(value);
                    }
                    yom_types::CollectionOp::MapRemove
                    | yom_types::CollectionOp::MapContainsKey
                    | yom_types::CollectionOp::MapGetCopy => params.push(key),
                    _ => {}
                }
                Some(expected_borrows(args, &params, modes))
            }
            InstructionKind::Call { .. } => Some(Vec::new()),
            _ => None,
        }
    }

    /// Structural P3.02 marker check for one block: start markers
    /// must form one consecutive run immediately before their user
    /// `Call` in this block, matching the resolved signature and
    /// operands exactly (kind, argument index and local, in order),
    /// and `EndBorrow` markers must form the reverse run immediately
    /// after it. Orphaned, missing, duplicated, reordered,
    /// mismatched or interleaved markers are rejected in a single
    /// linear scan, including in unreachable blocks, without
    /// indexing locals by marker fields.
    fn verify_borrow_markers(&mut self, function: &MirFunction, block: &BasicBlock) {
        let instructions = &block.instructions;
        // Reuse scratch storage across calls. Spans already live in the
        // contiguous instruction run; only diagnostics need those spans.
        let mut actual = Vec::new();
        let mut ends = Vec::new();
        let mut index = 0;
        while index < instructions.len() {
            match &instructions[index].kind {
                InstructionKind::Borrow { .. } | InstructionKind::BorrowMut { .. } => {
                    let start = index;
                    actual.clear();
                    while index < instructions.len() {
                        let marker = match &instructions[index].kind {
                            InstructionKind::Borrow { arg_index, local } => BorrowMarker {
                                arg_index: *arg_index,
                                mutable: false,
                                local: *local,
                            },
                            InstructionKind::BorrowMut { arg_index, local } => BorrowMarker {
                                arg_index: *arg_index,
                                mutable: true,
                                local: *local,
                            },
                            _ => break,
                        };
                        actual.push(marker);
                        index += 1;
                    }
                    if index >= instructions.len()
                        || !matches!(instructions[index].kind, InstructionKind::Call { .. })
                    {
                        for (marker, instruction) in actual.iter().zip(&instructions[start..index])
                        {
                            self.error(
                                instruction.span,
                                format!(
                                    "orphaned borrow marker {} must immediately precede a call in the same block",
                                    format_borrow_marker(marker)
                                ),
                            );
                        }
                        continue;
                    }
                    let call_span = instructions[index].span;
                    let expected =
                        self.expected_borrows_for(function, &instructions[index].kind, call_span);
                    if let Some(expected) = &expected
                        && *expected != actual
                    {
                        self.error(
                            call_span,
                            format!(
                                "borrow markers before call do not match the callee signature: expected {}, found {}",
                                format_borrow_markers(expected),
                                format_borrow_markers(&actual)
                            ),
                        );
                    }
                    index += 1;
                    ends.clear();
                    while index < instructions.len() {
                        match &instructions[index].kind {
                            InstructionKind::EndBorrow { arg_index, local } => {
                                ends.push((*arg_index, *local));
                                index += 1;
                            }
                            _ => break,
                        }
                    }
                    if let Some(expected) = &expected {
                        let expected_ends = expected
                            .iter()
                            .rev()
                            .map(|marker| (marker.arg_index, marker.local));
                        if !ends.iter().copied().eq(expected_ends.clone()) {
                            let expected_ends: Vec<_> = expected_ends.collect();
                            self.error(
                                call_span,
                                format!(
                                    "EndBorrow markers after call do not match the callee signature: expected {}, found {}",
                                    format_end_borrows(&expected_ends),
                                    format_end_borrows(&ends)
                                ),
                            );
                        }
                    }
                }
                InstructionKind::EndBorrow { arg_index, local } => {
                    let span = instructions[index].span;
                    let (arg_index, local) = (*arg_index, *local);
                    self.error(
                        span,
                        format!(
                            "orphaned EndBorrow({arg_index}, {local}) must immediately follow a call in the same block"
                        ),
                    );
                    index += 1;
                }
                InstructionKind::Call { .. } => {
                    let span = instructions[index].span;
                    if let Some(expected) =
                        self.expected_borrows_for(function, &instructions[index].kind, span)
                        && !expected.is_empty()
                    {
                        self.error(
                            span,
                            format!(
                                "missing borrow markers before call: expected {}",
                                format_borrow_markers(&expected)
                            ),
                        );
                    }
                    index += 1;
                }
                _ => {
                    index += 1;
                }
            }
        }
    }

    fn verify_terminator(
        &mut self,
        function: &MirFunction,
        terminator: &Terminator,
        initialized: Option<&[LocalFlow]>,
    ) {
        let span = terminator.span;
        let block_count = function.blocks.len();
        match &terminator.kind {
            TerminatorKind::Goto { target } => {
                if target.index() >= block_count {
                    self.error(span, format!("goto target {target} is not a defined block"));
                }
            }
            TerminatorKind::Branch {
                condition,
                then_block,
                else_block,
            } => {
                self.check_operand(
                    function,
                    condition,
                    Type::bool(),
                    initialized,
                    span,
                    "branch condition",
                );
                if then_block.index() >= block_count {
                    self.error(
                        span,
                        format!("branch target {then_block} is not a defined block"),
                    );
                }
                if else_block.index() >= block_count {
                    self.error(
                        span,
                        format!("branch target {else_block} is not a defined block"),
                    );
                }
            }
            TerminatorKind::Return { value } => {
                // Every exclusive (`mut`/receiver) parameter must be
                // live at every normal return: a drop/move without
                // reinitialization would copy a stale handle back to
                // the caller (review B3). Flow joins make this hold
                // on guarded and branched paths alike.
                if let Some(state) = initialized {
                    for param in &function.params {
                        let exclusive = function
                            .locals
                            .get(param.index())
                            .is_some_and(|entry| entry.param_mode.is_exclusive());
                        if exclusive && state.get(param.index()).is_some_and(|flow| !flow.live) {
                            self.error(
                                span,
                                format!(
                                    "exclusive parameter local {param} is not live at return; a replacement must reinitialize it"
                                ),
                            );
                        }
                    }
                }
                // Structural borrow escape (P3.05): a borrowed
                // handle parameter does not own its payload, so
                // returning the parameter local itself would hand
                // the caller's handle to this function's caller.
                // Like the other structural return checks this
                // applies in unreachable blocks too; `Take`
                // parameters own their value and scalar parameters
                // are copied by value, so both stay returnable.
                // Valid lowering never returns a borrowed handle
                // parameter directly (owned values travel through
                // owned temporaries, and Copy results through a
                // `Copy` temporary).
                if let Some(Operand::Local(local)) = value
                    && let Some(entry) = function.locals.get(local.index())
                    && entry.is_param
                    && entry.param_mode != ParamMode::Take
                    && needs_drop_type(entry.ty)
                {
                    self.error(
                        span,
                        format!(
                            "cannot return borrowed parameter local {local}; \
                             returning a borrowed handle would escape its caller's payload"
                        ),
                    );
                }
                if let Some(Operand::Local(local)) = value
                    && let Some(entry) = function.locals.get(local.index())
                    && !entry.is_param
                    && (entry.is_borrowed || self.read_derived_views.contains(local))
                    && needs_drop_type(entry.ty)
                {
                    self.error(
                        span,
                        format!(
                            "cannot return borrowed local {local}; \
                             returning a borrowed handle would escape its owner's payload"
                        ),
                    );
                }
                if function.return_type.is_void() {
                    if let Some(value) = value {
                        self.error(span, "void function returns a value");
                        self.check_operand_exists(
                            function,
                            value,
                            initialized,
                            span,
                            "return value",
                        );
                    }
                } else {
                    match value {
                        None => {
                            let name = &function.name;
                            self.error(
                                span,
                                format!("non-void function `{name}` returns without a value"),
                            );
                        }
                        Some(value) => {
                            self.check_operand(
                                function,
                                value,
                                function.return_type,
                                initialized,
                                span,
                                "return value",
                            );
                            self.check_value_complete(
                                function,
                                value,
                                initialized,
                                span,
                                "return value",
                            );
                        }
                    }
                }
            }
            TerminatorKind::EnumDispatch {
                object,
                enum_symbol,
                edges,
            } => {
                let enumeration = self.enums.get(enum_symbol).cloned();
                if enumeration.is_none() {
                    self.error(
                        span,
                        format!("enum dispatch has unknown symbol {enum_symbol}"),
                    );
                }
                match object {
                    Operand::Local(_) => {
                        self.check_operand(
                            function,
                            object,
                            Type::Enum(*enum_symbol),
                            initialized,
                            span,
                            "enum dispatch object",
                        );
                        self.check_value_complete(
                            function,
                            object,
                            initialized,
                            span,
                            "enum dispatch object",
                        );
                    }
                    Operand::Const(_) => {
                        self.error(span, "enum dispatch object must be a local");
                    }
                }
                if let Some(enumeration) = enumeration {
                    if edges.len() != enumeration.variants.len() {
                        self.error(
                            span,
                            format!(
                                "enum dispatch has {} edge(s) for enum `{}` with {} variant(s); exactly one edge per variant is required",
                                edges.len(),
                                enumeration.name,
                                enumeration.variants.len()
                            ),
                        );
                    }
                    let mut seen_variants: HashSet<usize> = HashSet::new();
                    for edge in edges {
                        if edge.variant_index >= enumeration.variants.len() {
                            self.error(
                                span,
                                format!(
                                    "enum dispatch edge has unknown variant index {} for enum `{}`",
                                    edge.variant_index, enumeration.name
                                ),
                            );
                        } else if !seen_variants.insert(edge.variant_index) {
                            self.error(
                                span,
                                format!(
                                    "enum dispatch has a duplicate edge for variant {} of enum `{}`",
                                    edge.variant_index, enumeration.name
                                ),
                            );
                        }
                        if edge.target.index() >= block_count {
                            self.error(
                                span,
                                format!(
                                    "enum dispatch target {} is not a defined block",
                                    edge.target
                                ),
                            );
                        }
                    }
                } else {
                    for edge in edges {
                        if edge.target.index() >= block_count {
                            self.error(
                                span,
                                format!(
                                    "enum dispatch target {} is not a defined block",
                                    edge.target
                                ),
                            );
                        }
                    }
                }
            }
            TerminatorKind::Trap { .. } => {}
            TerminatorKind::ContractTrap {
                kind,
                left,
                right,
                operand_ty,
                inputs,
            } => {
                // P3.33 (ADR-025): only a `requires`/`ensures`
                // failure may carry detail, its comparison operands
                // must match one integer type, and its inputs are at
                // most four unique, validly labelled integer scalars.
                // Operand availability is the ordinary live check on
                // this edge (`initialized` is the fail block's flow
                // state), so a moved/uninitialized preserved operand
                // is rejected exactly like any other terminator read.
                if !matches!(
                    kind,
                    crate::ir::TrapKind::PreconditionFailed
                        | crate::ir::TrapKind::PostconditionFailed
                ) {
                    self.error(
                        span,
                        format!(
                            "contract trap kind {kind:?} is invalid; only precondition or postcondition failures may carry detail"
                        ),
                    );
                }
                if operand_ty
                    .as_primitive()
                    .is_some_and(|primitive| primitive.is_integer())
                {
                    self.check_operand(
                        function,
                        left,
                        *operand_ty,
                        initialized,
                        span,
                        "contract trap left operand",
                    );
                    self.check_operand(
                        function,
                        right,
                        *operand_ty,
                        initialized,
                        span,
                        "contract trap right operand",
                    );
                } else {
                    self.error(
                        span,
                        format!(
                            "contract trap comparison type `{operand_ty}` is not an integer type"
                        ),
                    );
                    self.check_operand_exists(
                        function,
                        left,
                        initialized,
                        span,
                        "contract trap left operand",
                    );
                    self.check_operand_exists(
                        function,
                        right,
                        initialized,
                        span,
                        "contract trap right operand",
                    );
                }
                if inputs.len() > MAX_CONTRACT_DETAIL_INPUTS {
                    self.error(
                        span,
                        format!(
                            "contract trap has {} inputs; at most {MAX_CONTRACT_DETAIL_INPUTS} are allowed",
                            inputs.len()
                        ),
                    );
                }
                let mut seen_labels: HashSet<&str> = HashSet::new();
                for input in inputs {
                    if !is_valid_contract_detail_label(&input.label) {
                        self.error(
                            span,
                            format!("contract trap input label `{}` is invalid", input.label),
                        );
                    } else if !seen_labels.insert(input.label.as_str()) {
                        self.error(
                            span,
                            format!(
                                "contract trap has a duplicate input label `{}`",
                                input.label
                            ),
                        );
                    }
                    if input
                        .ty
                        .as_primitive()
                        .is_some_and(|primitive| primitive.is_integer())
                    {
                        self.check_operand(
                            function,
                            &input.operand,
                            input.ty,
                            initialized,
                            span,
                            "contract trap input operand",
                        );
                    } else {
                        self.error(
                            span,
                            format!(
                                "contract trap input `{}` type `{}` is not an integer type",
                                input.label, input.ty
                            ),
                        );
                        self.check_operand_exists(
                            function,
                            &input.operand,
                            initialized,
                            span,
                            "contract trap input operand",
                        );
                    }
                }
            }
        }
    }
}

fn format_borrow_marker(marker: &BorrowMarker) -> String {
    if marker.mutable {
        format!("BorrowMut({}, {})", marker.arg_index, marker.local)
    } else {
        format!("Borrow({}, {})", marker.arg_index, marker.local)
    }
}

fn format_borrow_markers(markers: &[BorrowMarker]) -> String {
    if markers.is_empty() {
        "none".to_owned()
    } else {
        markers
            .iter()
            .map(format_borrow_marker)
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn format_end_borrows(ends: &[(usize, LocalId)]) -> String {
    if ends.is_empty() {
        "none".to_owned()
    } else {
        ends.iter()
            .map(|(arg_index, local)| format!("EndBorrow({arg_index}, {local})"))
            .collect::<Vec<_>>()
            .join(", ")
    }
}

fn instruction_dest(kind: &InstructionKind) -> Option<LocalId> {
    match kind {
        InstructionKind::Const { dest, .. }
        | InstructionKind::Move { dest, .. }
        | InstructionKind::MakeString { dest, .. }
        | InstructionKind::StructAlloc { dest, .. }
        | InstructionKind::EnumAlloc { dest, .. }
        | InstructionKind::FieldLoad { dest, .. }
        | InstructionKind::ArrayAlloc { dest, .. }
        | InstructionKind::IndexLoad { dest, .. }
        | InstructionKind::Clone { dest, .. }
        | InstructionKind::Copy { dest, .. }
        | InstructionKind::Unary { dest, .. }
        | InstructionKind::Binary { dest, .. } => Some(*dest),
        InstructionKind::Call { dest, .. } => *dest,
        InstructionKind::IterNext { dest, .. } => Some(*dest),
        InstructionKind::Borrow { .. }
        | InstructionKind::BorrowMut { .. }
        | InstructionKind::EndBorrow { .. }
        | InstructionKind::IterWriteBack { .. }
        | InstructionKind::Drop { .. }
        | InstructionKind::FieldStore { .. }
        | InstructionKind::EnumFieldStore { .. }
        | InstructionKind::EnumUnpack { .. }
        | InstructionKind::IndexStore { .. } => None,
    }
}

/// Successors for flow computation, pruning a branch on a
/// compiler-generated drop flag (`$flag_N`) whose value is statically
/// known at the end of the block (mirroring the ownership pass). All
/// other branches keep both successors. Pruning is restricted to
/// actual flag locals (`flag_target`: a bool local named for a
/// distinct, in-range target), as defense in depth on top of the
/// transition rules that clear known values from slots a callee
/// may replace.
fn flow_successors(
    function: &MirFunction,
    state: &[LocalFlow],
    terminator: &Terminator,
) -> Vec<usize> {
    if let TerminatorKind::Branch {
        condition: Operand::Local(flag),
        then_block,
        else_block,
    } = &terminator.kind
        && flag_target(function, *flag).is_some()
        && let Some(known) = state.get(flag.index()).and_then(|slot| slot.bool_value)
    {
        return vec![if known {
            then_block.index()
        } else {
            else_block.index()
        }];
    }
    terminator_successors(terminator)
}

fn terminator_successors(terminator: &Terminator) -> Vec<usize> {
    match &terminator.kind {
        TerminatorKind::Goto { target } => vec![target.index()],
        TerminatorKind::Branch {
            then_block,
            else_block,
            ..
        } => vec![then_block.index(), else_block.index()],
        TerminatorKind::EnumDispatch { edges, .. } => {
            edges.iter().map(|edge| edge.target.index()).collect()
        }
        TerminatorKind::Return { .. }
        | TerminatorKind::Trap { .. }
        | TerminatorKind::ContractTrap { .. } => Vec::new(),
    }
}

/// A structurally proven compiler-generated guarded drop: the target
/// block of a `$flag_N` branch containing exactly
/// `Drop %N; Const %flag_N = false` and ending in `Goto`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct GuardedDrop {
    local: LocalId,
    flag: LocalId,
}

/// Computes the set of blocks eligible for the guarded-drop exemption in
/// [`Verifier::verify_instruction`]. Eligibility is structural only; the
/// flow check there additionally requires provenance
/// (`LocalFlow::flag_implies_live`). A block qualifies only when:
///
/// - its instructions are exactly `Drop %N` followed by clearing the
///   flag (`Const %flag_N = false`) — so repeated drops inside one
///   block, or drops in a block without the flag clear, never qualify;
/// - it ends in a `Goto`, mirroring `emit_conditional_drop`;
/// - `%flag_N` is the bool local named for local `%N`, and `%N` is an
///   owned local or an ordinary `mut`/`take` parameter (never a read
///   parameter, a mutable receiver, or a borrowed view);
/// - it has exactly one predecessor, a branch on `%flag_N` whose
///   then-edge is this block — alternate predecessors entered by `Goto`
///   or another branch cannot inherit the exemption.
///
/// A second guarded drop of the same local qualifies only as its own
/// edge when flow provenance is re-established (for example after
/// reinitialization sets the flag again while the local is live);
/// repeating the drop without that provenance is rejected.
fn guarded_drop_blocks(function: &MirFunction) -> HashMap<usize, GuardedDrop> {
    let mut predecessors: Vec<Vec<usize>> = vec![Vec::new(); function.blocks.len()];
    for (index, block) in function.blocks.iter().enumerate() {
        for successor in terminator_successors(&block.terminator) {
            if successor < function.blocks.len() && !predecessors[successor].contains(&index) {
                predecessors[successor].push(index);
            }
        }
    }

    let mut guarded = HashMap::new();
    for (block_index, block) in function.blocks.iter().enumerate() {
        if block.instructions.len() != 2 {
            continue;
        }
        let InstructionKind::Drop { local } = &block.instructions[0].kind else {
            continue;
        };
        let InstructionKind::Const {
            dest: flag,
            value: ConstValue::Bool(false),
        } = &block.instructions[1].kind
        else {
            continue;
        };
        if !matches!(block.terminator.kind, TerminatorKind::Goto { .. }) {
            continue;
        }
        if flag_target(function, *flag) != Some(*local) {
            continue;
        }
        let Some(entry) = function.locals.get(local.index()) else {
            continue;
        };
        // Owned locals and ordinary `mut`/`take` parameters (whose
        // drop blocks are flag-guarded exactly like owned locals)
        // qualify; read parameters, mutable receivers, and borrowed
        // views never drop.
        if entry.is_borrowed
            || (entry.is_param
                && matches!(entry.param_mode, ParamMode::Read | ParamMode::MutReceiver))
        {
            continue;
        }
        let [predecessor] = predecessors[block_index].as_slice() else {
            continue;
        };
        let TerminatorKind::Branch {
            condition: Operand::Local(pred_flag),
            then_block,
            else_block,
        } = &function.blocks[*predecessor].terminator.kind
        else {
            continue;
        };
        if pred_flag != flag
            || then_block.index() != block_index
            || else_block.index() == block_index
        {
            continue;
        }
        guarded.insert(
            block_index,
            GuardedDrop {
                local: *local,
                flag: *flag,
            },
        );
    }
    guarded
}

/// Per-local definite-state on a CFG path (P2.26/R2).
///
/// `live` is the definite-initialization bit: the local is initialized
/// and not consumed on every path reaching the point. `consumed` records
/// that a `Move` source or `Drop` consumed the local on some path, which
/// keeps use-after-move/drop diagnostics distinct from uninitialized
/// reads after joins. Joins take `live` by conjunction and `consumed` by
/// disjunction, so a local consumed on one branch is rejected afterwards
/// even though it remains live on the other branch.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LocalFlow {
    live: bool,
    consumed: bool,
    /// Statically known `bool` value for compiler-generated drop flags
    /// (`$flag_N` locals), tracked like the ownership pass so guarded
    /// drop branches whose outcome is known can be pruned. This matters
    /// for valid lowering: a return-value temporary is flag-retired and
    /// its conditional drop is emitted before the `Return`, relying on
    /// the known-false flag to skip the drop at runtime. Unknown flag
    /// values keep both successors, staying conservative.
    bool_value: Option<bool>,
    /// For a drop-flag local `$flag_N`, provenance: this slot being
    /// `true` implies local `N` is live on this path. It is established
    /// only by writing the flag `false` (vacuous), writing it `true`
    /// while `N` is live, or copying it from the flag for the same `N`;
    /// consuming `N` (Move/Drop/store) or writing the flag from any
    /// unknown source clears it, and joins take conjunction. The
    /// guarded-drop exemption requires it, so a forged `$flag_N = true`
    /// on an uninitialized or consumed local never qualifies.
    flag_implies_live: bool,
    /// Known active variant index for an enum local (P3.06/B1): set by
    /// `EnumAlloc`, propagated by `Move`/`Copy`/`Clone`, preserved by a
    /// matching `EnumFieldStore`, and cleared on drop, consumption, any
    /// other write, and exclusive (`Take`/`Mut`/`MutReceiver`) call
    /// arguments whose callee may replace the slot. Joins keep the value
    /// only when both predecessors agree, else unknown (`None`).
    /// `EnumFieldStore` requires `Some(its variant_index)` here.
    /// `EnumDispatch` (P3.07) refines this per edge: along the edge for
    /// variant `v` the successor state carries `Some(v)` for the
    /// dispatched local, so a stale refinement from before the dispatch
    /// (or from any slot replacement, which clears it) can never be
    /// observed by the `EnumUnpack` the refinement licenses.
    enum_variant: Option<usize>,
    /// Tracked payload-field initialization for an enum local whose
    /// construction is being built in this function (P3.07): `Some`
    /// flags indexed by variant, one flag vector per variant of the
    /// local's enum (a variant is complete when all its flags are
    /// true), initialized by `EnumAlloc` (the allocated variant all
    /// false, every other variant vacuously all true because this
    /// value can never arrive wearing another variant until the slot
    /// is replaced, which resets the flags), updated by matching
    /// `EnumFieldStore`s, and propagated by `Move`/`Copy`/`Clone`.
    /// `None` means untracked (parameters, call results,
    /// field/element loads): such a value contributes all-complete
    /// at a join. Joins (F1) conjoin the per-variant flags of two
    /// tracked sides — regardless of whether the known variants
    /// agree — and keep a tracked side's flags against an untracked
    /// side, so a possibly-incomplete variant that reaches a join
    /// on any path (branch, loop back edge, tracked/untracked merge)
    /// stays possibly incomplete until a whole-value use rejects
    /// it; refinement never clears the flags. Every transfer out
    /// of a tracked local is completeness-checked, so an incomplete
    /// value cannot be laundered into an untracked one either.
    enum_stored: Option<Vec<Vec<bool>>>,
    /// Definite element initialization for a local created by
    /// `ArrayAlloc`: `Some(flags)` tracks each slot, `None` means
    /// untracked (parameters, call results, loads) and contributes
    /// complete at joins. Iteration over an array requires every
    /// element definitely initialized so native iteration can never
    /// read or move an uninitialized slot.
    array_stored: Option<Vec<bool>>,
}

/// Returns the local a drop flag tracks: `%N` for a bool local named
/// `$flag_N` (`N` is another local's index).
fn flag_target(function: &MirFunction, flag: LocalId) -> Option<LocalId> {
    let entry = function.locals.get(flag.index())?;
    if entry.ty != Type::bool() {
        return None;
    }
    let target = entry.name.strip_prefix("$flag_")?.parse::<usize>().ok()?;
    if target == flag.index() || target >= function.locals.len() {
        return None;
    }
    Some(LocalId::from_index(target))
}

fn needs_drop_type(ty: Type) -> bool {
    matches!(
        ty,
        Type::Struct(_)
            | Type::Enum(_)
            | Type::Array { .. }
            | Type::Arguments
            | Type::ProcessOutput
            | Type::Child
            | Type::JsonValue
            | Type::Primitive(Primitive::String | Primitive::Buffer)
    )
}

/// Whether storing a value of `ty` transfers ownership of its slot.
/// A MIR store writes the operand's handle slot into the aggregate, so
/// every handle type that needs dropping (string, buffer, struct,
/// array, sealed `Arguments`/`ProcessOutput`/`Child`/`JsonValue`) is
/// consumed by the store — including copyable aggregates, whose
/// lowering first
/// materializes a distinct `Copy` temp for the store to consume while
/// the original source stays live. Scalar (Copy) stores duplicate
/// the value and consume nothing.
fn store_consumes_type(ty: Type) -> bool {
    needs_drop_type(ty)
}

/// The local consumed by `kind`, if any: a `Move` source, a `Drop`
/// local, or a `FieldStore`/`IndexStore` value local whose stored type
/// is a handle type. Scalar stores consume nothing.
fn consumed_local(
    function: &MirFunction,
    maps: NominalMaps<'_>,
    kind: &InstructionKind,
) -> Option<LocalId> {
    match kind {
        InstructionKind::EnumUnpack { object, .. } => Some(*object),
        InstructionKind::Move { source, .. } => Some(*source),
        InstructionKind::Drop { local } => Some(*local),
        InstructionKind::FieldStore {
            struct_symbol,
            field_index,
            value,
            ..
        } => {
            let Operand::Local(local) = value else {
                return None;
            };
            let field_ty = maps
                .structs
                .get(struct_symbol)
                .and_then(|structure| structure.fields.get(*field_index))
                .map(|field| field.ty)?;
            store_consumes_type(field_ty).then_some(*local)
        }
        InstructionKind::EnumFieldStore {
            enum_symbol,
            variant_index,
            field_index,
            value,
            ..
        } => {
            let Operand::Local(local) = value else {
                return None;
            };
            let field_ty = maps
                .enums
                .get(enum_symbol)
                .and_then(|enumeration| enumeration.variants.get(*variant_index))
                .and_then(|variant| variant.payload.get(*field_index))
                .map(|field| field.ty)?;
            store_consumes_type(field_ty).then_some(*local)
        }
        InstructionKind::IndexStore { object, value, .. } => {
            let Operand::Local(local) = value else {
                return None;
            };
            let element_ty = match function.locals.get(object.index()).map(|entry| entry.ty) {
                Some(Type::Array { element, .. }) => element.to_type(),
                _ => return None,
            };
            store_consumes_type(element_ty).then_some(*local)
        }
        _ => None,
    }
}

/// Provenance for a flag written with a known value (`known`) or copied
/// from another flag for the same target (`inherited`), evaluated on
/// the pre-instruction state.
fn flag_write_implication(
    function: &MirFunction,
    state: &[LocalFlow],
    dest: LocalId,
    known: Option<bool>,
    inherited: bool,
) -> bool {
    let Some(target) = flag_target(function, dest) else {
        return false;
    };
    match known {
        Some(false) => true,
        Some(true) => state.get(target.index()).is_some_and(|slot| slot.live),
        None => inherited,
    }
}

/// Whether `source` carries the provenance of the flag `dest` tracks.
fn flag_inherited(
    function: &MirFunction,
    state: &[LocalFlow],
    dest: LocalId,
    source: LocalId,
) -> bool {
    let Some(target) = flag_target(function, dest) else {
        return false;
    };
    flag_target(function, source) == Some(target)
        && state
            .get(source.index())
            .is_some_and(|slot| slot.flag_implies_live)
}

/// Clears the flag provenance of every `$flag_<consumed>` local after
/// `consumed` is consumed (except a flag just written by the same
/// instruction, whose provenance was computed from the pre-state).
fn invalidate_flag_implications(
    function: &MirFunction,
    state: &mut [LocalFlow],
    consumed: LocalId,
    except: Option<LocalId>,
) {
    for index in 0..function.locals.len() {
        let flag = LocalId::from_index(index);
        if Some(flag) == except {
            continue;
        }
        if flag_target(function, flag) == Some(consumed)
            && let Some(slot) = state.get_mut(index)
        {
            slot.flag_implies_live = false;
        }
    }
}

/// Applies one instruction's flow effect (P2.26/R2).
///
/// A `Move` consumes its source and initializes its destination; a
/// `Drop` consumes its local; a `FieldStore`/`IndexStore` of a handle
/// type consumes its value local (valid lowering then retires
/// the source through its drop flag); every other destination
/// instruction (re)initializes its destination, clearing any consumed
/// mark so valid reinitialization after a move verifies. Flag writes
/// maintain `flag_implies_live` provenance; consuming a local clears
/// the provenance of its drop flag, and an exclusive call argument
/// clears its own known bool value and provenance because the
/// callee may replace that slot.
fn flow_bool_value(function: &MirFunction, dest: LocalId, value: Option<bool>) -> Option<bool> {
    let dest_is_bool = function
        .locals
        .get(dest.index())
        .is_some_and(|entry| entry.ty == Type::bool());
    if dest_is_bool { value } else { None }
}

/// Applies the per-argument flow effects shared by every call target
/// whose parameter modes are known (`Function`, `Env` and `Collection`):
/// `take` arguments are consumed, exclusive slots keep their liveness but
/// lose any statically known value, and read arguments are unchanged.
fn apply_call_argument_modes(
    function: &MirFunction,
    state: &mut [LocalFlow],
    modes: &[ParamMode],
    args: &[Operand],
    written: Option<LocalId>,
) {
    for (index, arg) in args.iter().enumerate() {
        let Operand::Local(local) = arg else {
            continue;
        };
        match modes.get(index).copied() {
            Some(ParamMode::Take) => {
                if let Some(slot) = state.get_mut(local.index()) {
                    *slot = LocalFlow {
                        live: false,
                        consumed: true,
                        bool_value: None,
                        flag_implies_live: false,
                        enum_variant: None,
                        enum_stored: None,
                        array_stored: None,
                    };
                }
                invalidate_flag_implications(function, state, *local, written);
            }
            Some(ParamMode::Mut | ParamMode::MutReceiver) => {
                if let Some(slot) = state.get_mut(local.index()) {
                    slot.bool_value = None;
                    slot.flag_implies_live = false;
                    slot.enum_variant = None;
                    slot.enum_stored = None;
                    slot.array_stored = None;
                }
            }
            _ => {}
        }
    }
}

fn apply_flow_transition(
    function: &MirFunction,
    maps: NominalMaps<'_>,
    signatures: &HashMap<SymbolId, FunctionSig>,
    state: &mut [LocalFlow],
    kind: &InstructionKind,
) {
    let consumed = consumed_local(function, maps, kind);
    let written = instruction_dest(kind);
    match kind {
        InstructionKind::Move { dest, source } => {
            let moved_bool = state.get(source.index()).and_then(|slot| slot.bool_value);
            let moved_variant = state.get(source.index()).and_then(|slot| slot.enum_variant);
            let moved_stored = state
                .get(source.index())
                .and_then(|slot| slot.enum_stored.clone());
            let moved_array = state
                .get(source.index())
                .and_then(|slot| slot.array_stored.clone());
            let implication = flag_write_implication(
                function,
                state,
                *dest,
                moved_bool,
                flag_inherited(function, state, *dest, *source),
            );
            if let Some(slot) = state.get_mut(source.index()) {
                *slot = LocalFlow {
                    live: false,
                    consumed: true,
                    bool_value: None,
                    flag_implies_live: false,
                    enum_variant: None,
                    enum_stored: None,
                    array_stored: None,
                };
            }
            if let Some(slot) = state.get_mut(dest.index()) {
                *slot = LocalFlow {
                    live: true,
                    consumed: false,
                    bool_value: flow_bool_value(function, *dest, moved_bool),
                    flag_implies_live: implication,
                    enum_variant: moved_variant,
                    enum_stored: moved_stored,
                    array_stored: moved_array,
                };
            }
        }
        InstructionKind::Drop { local } => {
            if let Some(slot) = state.get_mut(local.index()) {
                *slot = LocalFlow {
                    live: false,
                    consumed: true,
                    bool_value: None,
                    flag_implies_live: false,
                    enum_variant: None,
                    enum_stored: None,
                    array_stored: None,
                };
            }
        }
        InstructionKind::EnumUnpack { object, dests, .. } => {
            // The unpack consumes the shell and initializes every
            // destination as an untracked fresh value (its
            // construction completeness is the shell's, already
            // checked structurally by the unpack's own validation).
            if let Some(slot) = state.get_mut(object.index()) {
                *slot = LocalFlow {
                    live: false,
                    consumed: true,
                    bool_value: None,
                    flag_implies_live: false,
                    enum_variant: None,
                    enum_stored: None,
                    array_stored: None,
                };
            }
            for dest in dests {
                if let Some(slot) = state.get_mut(dest.index()) {
                    *slot = LocalFlow {
                        live: true,
                        consumed: false,
                        bool_value: None,
                        flag_implies_live: false,
                        enum_variant: None,
                        enum_stored: None,
                        array_stored: None,
                    };
                }
            }
        }
        InstructionKind::EnumFieldStore {
            object,
            enum_symbol,
            variant_index,
            field_index,
            ..
        } => {
            if let Some(local) = consumed
                && let Some(slot) = state.get_mut(local.index())
            {
                *slot = LocalFlow {
                    live: false,
                    consumed: true,
                    bool_value: None,
                    flag_implies_live: false,
                    enum_variant: None,
                    enum_stored: None,
                    array_stored: None,
                };
            }
            // A matching store completes one tracked payload field
            // of the stored variant's flag vector.
            let payload_len = maps
                .enums
                .get(enum_symbol)
                .and_then(|enumeration| enumeration.variants.get(*variant_index))
                .map(|variant| variant.payload.len());
            if let (Some(slot), Some(payload_len)) = (state.get_mut(object.index()), payload_len)
                && slot.enum_variant == Some(*variant_index)
                && let Some(stored) = slot.enum_stored.as_mut()
                && let Some(variant_flags) = stored.get_mut(*variant_index)
                && variant_flags.len() == payload_len
                && let Some(field) = variant_flags.get_mut(*field_index)
            {
                *field = true;
            }
        }
        InstructionKind::FieldStore { .. } => {
            if let Some(local) = consumed
                && let Some(slot) = state.get_mut(local.index())
            {
                *slot = LocalFlow {
                    live: false,
                    consumed: true,
                    bool_value: None,
                    flag_implies_live: false,
                    enum_variant: None,
                    enum_stored: None,
                    array_stored: None,
                };
            }
        }
        InstructionKind::IndexStore {
            object,
            index,
            length,
            ..
        } => {
            if let Some(local) = consumed
                && let Some(slot) = state.get_mut(local.index())
            {
                *slot = LocalFlow {
                    live: false,
                    consumed: true,
                    bool_value: None,
                    flag_implies_live: false,
                    enum_variant: None,
                    enum_stored: None,
                    array_stored: None,
                };
            }
            if let Some(slot) = state.get_mut(object.index())
                && let Some(flags) = slot.array_stored.as_mut()
                && flags.len() == *length
                && let Operand::Const(ConstValue::Int(index)) = index
                && let Ok(index) = usize::try_from(*index)
                && let Some(stored) = flags.get_mut(index)
            {
                *stored = true;
            }
        }
        InstructionKind::Const { dest, value } => {
            let known = match value {
                ConstValue::Bool(value) => Some(*value),
                _ => None,
            };
            let implication = flag_write_implication(function, state, *dest, known, false);
            if let Some(slot) = state.get_mut(dest.index()) {
                *slot = LocalFlow {
                    live: true,
                    consumed: false,
                    bool_value: flow_bool_value(function, *dest, known),
                    flag_implies_live: implication,
                    enum_variant: None,
                    enum_stored: None,
                    array_stored: None,
                };
            }
        }
        InstructionKind::Copy { dest, source } => {
            let known = match source {
                Operand::Const(ConstValue::Bool(value)) => Some(*value),
                Operand::Local(source) => {
                    state.get(source.index()).and_then(|slot| slot.bool_value)
                }
                _ => None,
            };
            let inherited = match source {
                Operand::Local(source) => flag_inherited(function, state, *dest, *source),
                Operand::Const(_) => false,
            };
            let implication = flag_write_implication(function, state, *dest, known, inherited);
            let copied_variant = match source {
                Operand::Local(source) => {
                    state.get(source.index()).and_then(|slot| slot.enum_variant)
                }
                Operand::Const(_) => None,
            };
            let copied_stored = match source {
                Operand::Local(source) => state
                    .get(source.index())
                    .and_then(|slot| slot.enum_stored.clone()),
                Operand::Const(_) => None,
            };
            let copied_array = match source {
                Operand::Local(source) => state
                    .get(source.index())
                    .and_then(|slot| slot.array_stored.clone()),
                Operand::Const(_) => None,
            };
            if let Some(slot) = state.get_mut(dest.index()) {
                *slot = LocalFlow {
                    live: true,
                    consumed: false,
                    bool_value: flow_bool_value(function, *dest, known),
                    flag_implies_live: implication,
                    enum_variant: copied_variant,
                    enum_stored: copied_stored,
                    array_stored: copied_array,
                };
            }
        }
        InstructionKind::Call {
            target: CallTarget::Env(op),
            args,
            ..
        } => {
            // Private `std.env`/`std.fs`/`std.json`/`std.process` operations
            // project the ordinary call window (ADR-029/ADR-030):
            // a `take` argument (append's
            // string) transfers ownership and is consumed here, an
            // exclusive argument (append's list) stays live with
            // unknown contents, and read arguments (count/at) are
            // unchanged. The destination, when the operation is
            // not void, is a fresh initialized value.
            apply_call_argument_modes(function, state, op.modes(), args, written);
            if let Some(dest) = instruction_dest(kind)
                && let Some(slot) = state.get_mut(dest.index())
            {
                *slot = LocalFlow {
                    live: true,
                    consumed: false,
                    bool_value: None,
                    flag_implies_live: false,
                    enum_variant: None,
                    enum_stored: None,
                    array_stored: None,
                };
            }
        }
        InstructionKind::Call {
            target: CallTarget::Collection {
                op, copy_a, copy_b, ..
            },
            args,
            ..
        } => {
            // Collection `take` slots consume their moved source exactly
            // like user-function and trusted-env calls; exclusive receivers
            // lose statically known flow facts across the call.
            let modes = op.modes_with(*copy_a, *copy_b);
            apply_call_argument_modes(function, state, modes, args, written);
            if let Some(dest) = instruction_dest(kind)
                && let Some(slot) = state.get_mut(dest.index())
            {
                *slot = LocalFlow {
                    live: true,
                    consumed: false,
                    bool_value: None,
                    flag_implies_live: false,
                    enum_variant: None,
                    enum_stored: None,
                    array_stored: None,
                };
            }
        }
        InstructionKind::Call {
            target: CallTarget::Function(symbol),
            args,
            ..
        } => {
            // A `take` argument transfers ownership to the callee:
            // the caller's local is consumed here (valid lowering
            // usually moves it into a temporary first, which this
            // also covers). Read arguments stay live and unchanged.
            // An exclusive (`mut`/`MutReceiver`) argument aliases
            // the caller's slot, which the callee may replace
            // (contents for a receiver, the slot value otherwise),
            // so any statically known `bool` value or flag
            // provenance recorded for that slot cannot survive the
            // call: clear both while keeping the slot live, since
            // exclusive parameters are live again at every normal
            // return. Retaining a stale known value would let
            // `flow_successors` prune a reachable branch on a
            // `$flag_N` local passed this way.
            if let Some(signature) = signatures.get(symbol) {
                apply_call_argument_modes(function, state, &signature.param_modes, args, written);
            }
            if let Some(dest) = instruction_dest(kind)
                && let Some(slot) = state.get_mut(dest.index())
            {
                *slot = LocalFlow {
                    live: true,
                    consumed: false,
                    bool_value: None,
                    flag_implies_live: false,
                    enum_variant: None,
                    enum_stored: None,
                    array_stored: None,
                };
            }
        }
        InstructionKind::IterNext {
            dest,
            cursor,
            slot,
            found,
            ..
        } => {
            // `cursor` and `found` are written unconditionally; `dest` and
            // `slot` are initialized only on the found-true branch edge.
            // Leaving them uninitialized here makes any straight-line use
            // (or the found-false edge) invalid; `compute_flow_states`
            // refines the found-true successor.
            for local in [*cursor, *found] {
                if let Some(slot_flow) = state.get_mut(local.index()) {
                    *slot_flow = LocalFlow {
                        live: true,
                        consumed: false,
                        bool_value: None,
                        flag_implies_live: false,
                        enum_variant: None,
                        enum_stored: None,
                        array_stored: None,
                    };
                }
            }
            for local in [*dest, *slot] {
                if let Some(slot_flow) = state.get_mut(local.index()) {
                    *slot_flow = LocalFlow {
                        live: false,
                        consumed: false,
                        bool_value: None,
                        flag_implies_live: false,
                        enum_variant: None,
                        enum_stored: None,
                        array_stored: None,
                    };
                }
            }
        }
        InstructionKind::IterWriteBack { .. } => {}
        _ => {
            if let Some(dest) = instruction_dest(kind) {
                // `EnumAlloc` installs its variant with that variant's
                // fields unstored and every other variant vacuously
                // complete; `Clone` preserves the source's active
                // variant and stored flags; `ArrayAlloc` starts with every
                // element uninitialized; every other write unknowns all.
                let (dest_variant, dest_stored, dest_array) = match kind {
                    InstructionKind::EnumAlloc {
                        enum_symbol,
                        variant_index,
                        ..
                    } => {
                        let dest_stored = maps.enums.get(enum_symbol).map(|enumeration| {
                            enumeration
                                .variants
                                .iter()
                                .enumerate()
                                .map(|(index, variant)| {
                                    vec![index != *variant_index; variant.payload.len()]
                                })
                                .collect::<Vec<_>>()
                        });
                        (Some(*variant_index), dest_stored, None)
                    }
                    InstructionKind::Clone {
                        source: Operand::Local(source),
                        ..
                    } => (
                        state.get(source.index()).and_then(|slot| slot.enum_variant),
                        state
                            .get(source.index())
                            .and_then(|slot| slot.enum_stored.clone()),
                        state
                            .get(source.index())
                            .and_then(|slot| slot.array_stored.clone()),
                    ),
                    InstructionKind::ArrayAlloc { length, .. } if *length <= MAX_ARRAY_LENGTH => {
                        (None, None, Some(vec![false; *length]))
                    }
                    _ => (None, None, None),
                };
                if let Some(slot) = state.get_mut(dest.index()) {
                    *slot = LocalFlow {
                        live: true,
                        consumed: false,
                        bool_value: None,
                        flag_implies_live: false,
                        enum_variant: dest_variant,
                        enum_stored: dest_stored,
                        array_stored: dest_array,
                    };
                }
            }
        }
    }
    if let Some(consumed) = consumed {
        invalidate_flag_implications(function, state, consumed, written);
    }
}

/// Reachable successors for the borrow-lifetime analysis: the same
/// edges `compute_flow_states` propagates along, including pruning
/// a branch on a drop flag whose value is statically known at the
/// block exit. Blocks with no flow entry state are unreachable and
/// contribute no successors.
fn borrow_successors(
    function: &MirFunction,
    maps: NominalMaps<'_>,
    signatures: &HashMap<SymbolId, FunctionSig>,
    states: &[Option<Vec<LocalFlow>>],
) -> Vec<Vec<usize>> {
    function
        .blocks
        .iter()
        .enumerate()
        .map(|(index, block)| {
            let Some(entry) = &states[index] else {
                return Vec::new();
            };
            let mut exit = entry.clone();
            for instruction in &block.instructions {
                apply_flow_transition(function, maps, signatures, &mut exit, &instruction.kind);
            }
            flow_successors(function, &exit, &block.terminator)
                .into_iter()
                .filter(|successor| *successor < function.blocks.len())
                .collect()
        })
        .collect()
}

/// Whether tracked per-variant flags are complete for every
/// variant (all fields stored on every path the flags summarize).
fn enum_flags_complete(flags: &[Vec<bool>]) -> bool {
    flags
        .iter()
        .all(|variant_flags| variant_flags.iter().all(|stored| *stored))
}

/// Joins two tracked-flag states at a CFG merge (F1): per-variant
/// conjunction for same-shaped flags, so a variant that is possibly
/// incomplete on either predecessor (different known variants, loop
/// back edges) stays possibly incomplete; an untracked side
/// contributes all-complete and therefore keeps the tracked side's
/// flags. Mismatched shapes can only arise from type-punning
/// malformed MIR (a local's enum type is fixed, and every flags
/// vector is built from that enum's metadata); there the
/// possibly-incomplete side is kept rather than dropped, and the
/// module is already rejected for the punning moves themselves.
fn join_array_stored(left: &Option<Vec<bool>>, right: &Option<Vec<bool>>) -> Option<Vec<bool>> {
    match (left, right) {
        (Some(a), Some(b)) if a.len() == b.len() => Some(
            a.iter()
                .zip(b.iter())
                .map(|(left, right)| *left && *right)
                .collect(),
        ),
        (Some(a), Some(_)) => Some(a.clone()),
        (Some(a), None) => Some(a.clone()),
        (None, Some(b)) => Some(b.clone()),
        (None, None) => None,
    }
}

fn join_enum_stored(
    left: &Option<Vec<Vec<bool>>>,
    right: &Option<Vec<Vec<bool>>>,
) -> Option<Vec<Vec<bool>>> {
    match (left, right) {
        (Some(a), Some(b)) => {
            let same_shape = a.len() == b.len()
                && a.iter()
                    .zip(b.iter())
                    .all(|(left_flags, right_flags)| left_flags.len() == right_flags.len());
            if same_shape {
                Some(
                    a.iter()
                        .zip(b.iter())
                        .map(|(left_flags, right_flags)| {
                            left_flags
                                .iter()
                                .zip(right_flags.iter())
                                .map(|(l, r)| *l && *r)
                                .collect()
                        })
                        .collect(),
                )
            } else if !enum_flags_complete(a) {
                Some(a.clone())
            } else if !enum_flags_complete(b) {
                Some(b.clone())
            } else {
                None
            }
        }
        (Some(a), None) => Some(a.clone()),
        (None, Some(b)) => Some(b.clone()),
        (None, None) => None,
    }
}

/// Refines one `EnumDispatch` edge's incoming state for the
/// dispatched local: the known active variant becomes the edge's
/// variant. Tracked per-variant stored flags are carried unchanged
/// (F1): refinement never clears possibly-incomplete tracking, so
/// an unpack on this edge still sees every incompleteness the
/// pre-dispatch value carried for the edge variant, and the
/// dispatch's own whole-value completeness check has already run
/// on the unrefined state.
fn refine_enum_edge(state: &mut [LocalFlow], local: LocalId, variant_index: usize) {
    if let Some(slot) = state.get_mut(local.index()) {
        slot.enum_variant = Some(variant_index);
    }
}

fn compute_flow_states(
    function: &MirFunction,
    maps: NominalMaps<'_>,
    signatures: &HashMap<SymbolId, FunctionSig>,
    param_init: &[bool],
) -> Vec<Option<Vec<LocalFlow>>> {
    let block_count = function.blocks.len();
    let mut states: Vec<Option<Vec<LocalFlow>>> = vec![None; block_count];
    if block_count == 0 {
        return states;
    }
    states[0] = Some(
        param_init
            .iter()
            .map(|live| LocalFlow {
                live: *live,
                consumed: false,
                bool_value: None,
                flag_implies_live: false,
                enum_variant: None,
                enum_stored: None,
                array_stored: None,
            })
            .collect(),
    );
    let mut queue = VecDeque::new();
    queue.push_back(0usize);
    let mut queued = vec![false; block_count];
    queued[0] = true;

    while let Some(block_index) = queue.pop_front() {
        queued[block_index] = false;
        let Some(in_state) = states[block_index].clone() else {
            continue;
        };
        let mut out_state = in_state;
        for instruction in &function.blocks[block_index].instructions {
            apply_flow_transition(
                function,
                maps,
                signatures,
                &mut out_state,
                &instruction.kind,
            );
        }
        // Successors with their incoming states: an `EnumDispatch`
        // edge refines the dispatched local's known active variant to
        // that edge's variant (and adjusts tracked stored flags) for
        // that successor only, so the refinement can never leak to a
        // sibling edge or survive a later slot replacement (which
        // clears the variant again in `apply_flow_transition`).
        let terminator = &function.blocks[block_index].terminator;
        let iteration_branch =
            function.blocks[block_index]
                .instructions
                .last()
                .and_then(|instruction| match &instruction.kind {
                    InstructionKind::IterNext {
                        dest, slot, found, ..
                    } => Some((*dest, *slot, *found)),
                    _ => None,
                });
        let mut incoming_edges: Vec<(usize, Vec<LocalFlow>)> = Vec::new();
        if let TerminatorKind::EnumDispatch {
            object: Operand::Local(local),
            edges,
            ..
        } = &terminator.kind
        {
            for edge in edges {
                let mut refined = out_state.clone();
                refine_enum_edge(&mut refined, *local, edge.variant_index);
                incoming_edges.push((edge.target.index(), refined));
            }
        } else if let (
            Some((dest, slot, found)),
            TerminatorKind::Branch {
                condition: Operand::Local(condition),
                then_block,
                else_block,
            },
        ) = (iteration_branch, &terminator.kind)
            && *condition == found
        {
            // `dest` and `slot` are initialized only on the found-true edge.
            // The other edge keeps the uninitialized state written by
            // `apply_flow_transition`, so a false-edge use is rejected.
            let mut found_state = out_state.clone();
            for local in [dest, slot] {
                if let Some(flow) = found_state.get_mut(local.index()) {
                    *flow = LocalFlow {
                        live: true,
                        consumed: false,
                        bool_value: None,
                        flag_implies_live: false,
                        enum_variant: None,
                        enum_stored: None,
                        array_stored: None,
                    };
                }
            }
            incoming_edges.push((then_block.index(), found_state));
            incoming_edges.push((else_block.index(), out_state.clone()));
        } else {
            for successor in flow_successors(function, &out_state, terminator) {
                incoming_edges.push((successor, out_state.clone()));
            }
        }
        for (successor, incoming_state) in incoming_edges {
            if successor >= block_count || successor == 0 {
                continue;
            }
            let changed = match &mut states[successor] {
                None => {
                    states[successor] = Some(incoming_state);
                    true
                }
                Some(existing) => {
                    let mut changed = false;
                    for (slot, incoming) in existing.iter_mut().zip(incoming_state.iter()) {
                        let joined = LocalFlow {
                            live: slot.live && incoming.live,
                            consumed: slot.consumed || incoming.consumed,
                            bool_value: match (slot.bool_value, incoming.bool_value) {
                                (Some(left), Some(right)) if left == right => Some(left),
                                _ => None,
                            },
                            flag_implies_live: slot.flag_implies_live && incoming.flag_implies_live,
                            enum_variant: if slot.enum_variant == incoming.enum_variant {
                                slot.enum_variant
                            } else {
                                None
                            },
                            enum_stored: join_enum_stored(&slot.enum_stored, &incoming.enum_stored),
                            array_stored: join_array_stored(
                                &slot.array_stored,
                                &incoming.array_stored,
                            ),
                        };
                        if *slot != joined {
                            *slot = joined;
                            changed = true;
                        }
                    }
                    changed
                }
            };
            if changed && !queued[successor] {
                queued[successor] = true;
                queue.push_back(successor);
            }
        }
    }
    states
}
