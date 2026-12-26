//! MIR verifier: the only constructor of [`VerifiedMir`].

use std::collections::{HashMap, HashSet, VecDeque};

use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_hir::CallTarget;
use yom_resolve::SymbolId;
use yom_source::SourceSpan;
use yom_types::{
    ArrayElement, Layout, MAX_AGGREGATE_BYTES, MAX_ARRAY_LENGTH, Primitive, Type,
    array_slot_layout, slot_layout, struct_slot_layout,
};

use crate::ir::{
    BinaryOp, Instruction, InstructionKind, LocalId, MirFunction, MirModule, Operand, Terminator,
    TerminatorKind, UnaryOp,
};

/// An opaque token proving that a [`MirModule`] passed [`verify_module`].
///
/// Codegen and the MIR interpreter accept only this token; its field is
/// private so malformed MIR cannot bypass verification.
#[derive(Clone, Debug)]
pub struct VerifiedMir {
    module: MirModule,
}

impl VerifiedMir {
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
/// every path from entry (including loops and joins). Malformed MIR is
/// reported as `E9000` diagnostics. Unreachable blocks are allowed when they
/// are structurally and type-correct, but reads inside them are not subject to
/// the reachable-path initialization analysis.
pub fn verify_module(module: &MirModule) -> Result<VerifiedMir, Vec<Diagnostic>> {
    let mut verifier = Verifier::new();
    verifier.verify(module);
    if verifier.diagnostics.is_empty() {
        Ok(VerifiedMir {
            module: module.clone(),
        })
    } else {
        Err(verifier.diagnostics)
    }
}

#[derive(Clone, Debug)]
struct FunctionSig {
    name: String,
    params: Vec<Type>,
    return_type: Type,
}

struct Verifier {
    signatures: HashMap<SymbolId, FunctionSig>,
    structs: HashMap<SymbolId, crate::ir::MirStruct>,
    diagnostics: Vec<Diagnostic>,
}

impl Verifier {
    fn new() -> Self {
        Self {
            signatures: HashMap::new(),
            structs: HashMap::new(),
            diagnostics: Vec::new(),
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
        self.validate_struct_metadata(&module.structs);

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

        // Pass 2: verify bodies against the complete signature table.
        for function in &module.functions {
            self.verify_body(function);
        }
        for test in &module.tests {
            self.verify_body(&test.function);
        }
    }

    fn precheck_header(&mut self, function: &MirFunction) -> Option<FunctionSig> {
        if !function.return_type.is_void() && self.check_type_storage(function.return_type).is_err()
        {
            let span = function.span;
            let name = function.name.clone();
            self.error(
                span,
                format!("function `{name}` has an invalid return type"),
            );
        }
        if function.name.is_empty() {
            let span = function.span;
            self.error(span, "function has an empty name");
        }
        for (index, local) in function.locals.iter().enumerate() {
            let valid = !local.ty.is_error()
                && !local.ty.is_void()
                && self.check_type_storage(local.ty).is_ok();
            if !valid {
                let span = local.span.unwrap_or(function.span);
                let ty = local.ty;
                self.error(span, format!("local %{index} has invalid type `{ty}`"));
            }
        }
        if function.blocks.is_empty() {
            let span = function.span;
            let name = function.name.clone();
            self.error(span, format!("function `{name}` has no basic blocks"));
        }

        let mut seen = HashSet::new();
        let mut param_types = Vec::with_capacity(function.params.len());
        for param in &function.params {
            let index = param.index();
            if index >= function.locals.len() {
                let span = function.span;
                self.error(span, format!("parameter {param} is not a defined local"));
                param_types.push(Type::Error);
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
            param_types.push(function.locals[index].ty);
        }
        for (index, local) in function.locals.iter().enumerate() {
            if local.is_param && !seen.contains(&index) {
                let span = local.span.unwrap_or(function.span);
                self.error(
                    span,
                    format!("local %{index} is marked `is_param` but is not listed in params"),
                );
            }
        }

        Some(FunctionSig {
            name: function.name.clone(),
            params: param_types,
            return_type: function.return_type,
        })
    }

    fn validate_struct_metadata(&mut self, structures: &[crate::ir::MirStruct]) {
        let mut errors = Vec::new();
        for structure in structures {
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
        }

        let mut states = HashMap::new();
        for structure in structures {
            if states.get(&structure.symbol).copied().unwrap_or(0) == 0
                && self.structs.contains_key(&structure.symbol)
            {
                Self::check_struct_cycle(structure.symbol, &self.structs, &mut states, &mut errors);
            }
        }
        for error in errors {
            self.error_spanless(error);
        }
    }

    fn check_struct_cycle(
        symbol: SymbolId,
        structs: &HashMap<SymbolId, crate::ir::MirStruct>,
        states: &mut HashMap<SymbolId, u8>,
        errors: &mut Vec<String>,
    ) {
        states.insert(symbol, 1);
        if let Some(structure) = structs.get(&symbol) {
            for field in &structure.fields {
                let target = match field.ty {
                    Type::Struct(target) => Some(target),
                    Type::Array {
                        element: ArrayElement::Struct(target),
                        ..
                    } => Some(target),
                    _ => None,
                };
                let Some(target) = target else {
                    continue;
                };
                let Some(target_structure) = structs.get(&target) else {
                    continue;
                };
                match states.get(&target).copied().unwrap_or(0) {
                    1 => errors.push(format!(
                        "struct `{}` has a recursive by-value field cycle involving `{}`",
                        structure.name, target_structure.name
                    )),
                    0 => Self::check_struct_cycle(target, structs, states, errors),
                    _ => {}
                }
            }
        }
        states.insert(symbol, 2);
    }

    fn check_type_storage(&self, ty: Type) -> Result<Layout, String> {
        match ty {
            Type::Primitive(Primitive::Void) | Type::Error => {
                Err(format!("type `{ty}` has no physical storage layout"))
            }
            Type::Primitive(_) => slot_layout(ty).map_err(|error| error.to_string()),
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

    fn verify_body(&mut self, function: &MirFunction) {
        if function.blocks.is_empty() {
            return;
        }
        let param_init: Vec<bool> = (0..function.locals.len())
            .map(|index| {
                let id = LocalId::from_index(index);
                function.params.contains(&id)
            })
            .collect();
        let states = compute_initialization_states(function, &param_init);
        let guarded_drops = guarded_drop_blocks(function);

        for (block_index, block) in function.blocks.iter().enumerate() {
            let mut init_state = states[block_index].clone();
            let guard = guarded_drops.get(&block_index).copied();
            for instruction in &block.instructions {
                let initialized = init_state.as_deref();
                self.verify_instruction(function, instruction, initialized, guard);
                if let Some(state) = init_state.as_mut()
                    && let Some(dest) = instruction_dest(&instruction.kind)
                    && let Some(slot) = state.get_mut(dest.index())
                {
                    *slot = true;
                }
            }
            self.verify_terminator(function, &block.terminator, init_state.as_deref());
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

    fn check_operand(
        &mut self,
        function: &MirFunction,
        operand: &Operand,
        expected: Type,
        initialized: Option<&[bool]>,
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
                if let Some(state) = initialized
                    && let Some(is_initialized) = state.get(local.index())
                    && !*is_initialized
                {
                    self.error(
                        span,
                        format!("use of uninitialized local {local} in {context}"),
                    );
                }
            }
            Operand::Const(value) => {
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
        initialized: Option<&[bool]>,
        span: SourceSpan,
        context: &str,
    ) {
        if let Operand::Local(local) = operand {
            if function.locals.get(local.index()).is_none() {
                self.error(span, format!("undefined local {local} in {context}"));
                return;
            }
            if let Some(state) = initialized
                && let Some(is_initialized) = state.get(local.index())
                && !*is_initialized
            {
                self.error(
                    span,
                    format!("use of uninitialized local {local} in {context}"),
                );
            }
        }
    }

    fn check_print_operand(
        &mut self,
        function: &MirFunction,
        operand: &Operand,
        initialized: Option<&[bool]>,
        span: SourceSpan,
    ) {
        match operand {
            Operand::Local(local) => {
                let Some(entry) = function.locals.get(local.index()) else {
                    self.error(span, format!("undefined local {local} in print argument"));
                    return;
                };
                if !entry.ty.is_printable() {
                    let ty = entry.ty;
                    self.error(
                        span,
                        format!("print argument local {local} has non-printable type `{ty}`"),
                    );
                }
                if let Some(state) = initialized
                    && let Some(is_initialized) = state.get(local.index())
                    && !*is_initialized
                {
                    self.error(
                        span,
                        format!("use of uninitialized local {local} in print argument"),
                    );
                }
            }
            Operand::Const(_) => {}
        }
    }

    fn verify_instruction(
        &mut self,
        function: &MirFunction,
        instruction: &Instruction,
        initialized: Option<&[bool]>,
        guarded_drop: Option<LocalId>,
    ) {
        let span = instruction.span;
        match &instruction.kind {
            InstructionKind::Const { dest, value } => {
                let Some(dest_ty) = self.local_type(function, *dest, span) else {
                    return;
                };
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
                if guarded_drop != Some(*local)
                    && let Some(state) = initialized
                    && let Some(is_initialized) = state.get(local.index())
                    && !*is_initialized
                {
                    self.error(span, format!("use of uninitialized local {local} in drop"));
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
                if !self.structs.contains_key(struct_symbol) {
                    self.error(
                        span,
                        format!("struct allocation has unknown symbol {struct_symbol}"),
                    );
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
            }
            InstructionKind::Clone { dest, source } => {
                let Some(dest_ty) = self.local_type(function, *dest, span) else {
                    return;
                };
                if matches!(dest_ty, Type::Primitive(Primitive::Void)) {
                    self.error(span, "clone destination cannot be void");
                }
                self.check_operand(function, source, dest_ty, initialized, span, "clone");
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
                        _ => operand_ty.is_numeric(),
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
                CallTarget::Function(symbol) => {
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
                            Some(expected) => self.check_operand(
                                function,
                                arg,
                                *expected,
                                initialized,
                                span,
                                "call argument",
                            ),
                            None => self.check_operand_exists(
                                function,
                                arg,
                                initialized,
                                span,
                                "call argument",
                            ),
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
                CallTarget::StringLen => {
                    if args.len() != 1 {
                        self.error(
                            span,
                            format!("`string_len` expects 1 argument, found {}", args.len()),
                        );
                    }
                    if let Some(arg) = args.first() {
                        self.check_operand(
                            function,
                            arg,
                            Type::primitive(Primitive::String),
                            initialized,
                            span,
                            "string_len string",
                        );
                    }
                    if let Some(dest) = dest
                        && let Some(dest_ty) = self.local_type(function, *dest, span)
                        && dest_ty != Type::int()
                    {
                        self.error(span, "`string_len` destination must be int");
                    }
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

    fn verify_terminator(
        &mut self,
        function: &MirFunction,
        terminator: &Terminator,
        initialized: Option<&[bool]>,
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
                        Some(value) => self.check_operand(
                            function,
                            value,
                            function.return_type,
                            initialized,
                            span,
                            "return value",
                        ),
                    }
                }
            }
            TerminatorKind::Trap { .. } => {}
        }
    }
}

fn instruction_dest(kind: &InstructionKind) -> Option<LocalId> {
    match kind {
        InstructionKind::Const { dest, .. }
        | InstructionKind::Move { dest, .. }
        | InstructionKind::MakeString { dest, .. }
        | InstructionKind::StructAlloc { dest, .. }
        | InstructionKind::FieldLoad { dest, .. }
        | InstructionKind::ArrayAlloc { dest, .. }
        | InstructionKind::IndexLoad { dest, .. }
        | InstructionKind::Clone { dest, .. }
        | InstructionKind::Copy { dest, .. }
        | InstructionKind::Unary { dest, .. }
        | InstructionKind::Binary { dest, .. } => Some(*dest),
        InstructionKind::Call { dest, .. } => *dest,
        InstructionKind::Drop { .. }
        | InstructionKind::FieldStore { .. }
        | InstructionKind::IndexStore { .. } => None,
    }
}

fn terminator_successors(terminator: &Terminator) -> Vec<usize> {
    match &terminator.kind {
        TerminatorKind::Goto { target } => vec![target.index()],
        TerminatorKind::Branch {
            then_block,
            else_block,
            ..
        } => vec![then_block.index(), else_block.index()],
        TerminatorKind::Return { .. } | TerminatorKind::Trap { .. } => Vec::new(),
    }
}

fn guarded_drop_blocks(function: &MirFunction) -> HashMap<usize, LocalId> {
    let mut guarded = HashMap::new();
    for block in &function.blocks {
        if let TerminatorKind::Branch {
            condition: Operand::Local(flag),
            then_block,
            ..
        } = &block.terminator.kind
            && let Some(entry) = function.locals.get(flag.index())
            && let Some(index_text) = entry.name.strip_prefix("$flag_")
            && let Ok(index) = index_text.parse::<usize>()
            && index < function.locals.len()
        {
            // Only mark the branch block when it directly guards a `Drop` of
            // the flagged local.
            let target_block = function.blocks.get(then_block.index());
            let drops_local = target_block.is_some_and(|target| {
                target.instructions.first().is_some_and(|instruction| {
                    matches!(
                        &instruction.kind,
                        InstructionKind::Drop { local }
                            if local.index() == index
                    )
                })
            });
            if drops_local {
                guarded.insert(then_block.index(), LocalId::from_index(index));
            }
        }
    }
    guarded
}

fn compute_initialization_states(
    function: &MirFunction,
    param_init: &[bool],
) -> Vec<Option<Vec<bool>>> {
    let block_count = function.blocks.len();
    let mut states: Vec<Option<Vec<bool>>> = vec![None; block_count];
    if block_count == 0 {
        return states;
    }
    states[0] = Some(param_init.to_vec());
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
            if let Some(dest) = instruction_dest(&instruction.kind)
                && let Some(slot) = out_state.get_mut(dest.index())
            {
                *slot = true;
            }
        }
        for successor in terminator_successors(&function.blocks[block_index].terminator) {
            if successor >= block_count || successor == 0 {
                continue;
            }
            let changed = match &mut states[successor] {
                None => {
                    states[successor] = Some(out_state.clone());
                    true
                }
                Some(existing) => {
                    let mut changed = false;
                    for (slot, incoming) in existing.iter_mut().zip(out_state.iter()) {
                        if *slot && !*incoming {
                            *slot = false;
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
