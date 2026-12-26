//! Ownership validation for lowered Yom MIR (Phase 2 P2.05/P2.06).
//!
//! The pass performs forward path-sensitive dataflow over each MIR CFG before
//! MIR verification. It tracks move/initialization state, aggregate field and
//! array-element initialization, borrowed-local moves, borrowed returns and
//! implicit copies of non-Copy values, reporting user diagnostics (`E2001`,
//! `E2015`, `E2016`) instead of internal verifier errors.

use std::collections::{HashMap, VecDeque};

use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_mir::{
    CallTarget, Instruction, InstructionKind, LocalId, MirFunction, MirModule, MirStruct, Operand,
    Terminator, TerminatorKind,
};
use yom_resolve::SymbolId;
use yom_source::SourceSpan;
use yom_types::{ArrayElement, ConstValue, Primitive, Type};

const UNINIT: u8 = 1;
const LIVE: u8 = 2;
const MOVED: u8 = 4;

/// Validates ownership, moves, initialization and implicit copies for `module`.
pub fn validate_module(module: &MirModule) -> Vec<Diagnostic> {
    let mut structs = HashMap::new();
    for structure in &module.structs {
        structs.insert(structure.symbol, structure.clone());
    }
    let mut diagnostics = Vec::new();
    for function in &module.functions {
        check_function(&structs, function, &mut diagnostics);
    }
    for test in &module.tests {
        check_function(&structs, &test.function, &mut diagnostics);
    }
    diagnostics
}

#[derive(Clone, Debug, PartialEq)]
struct LocalState {
    status: u8,
    bool_value: Option<bool>,
    aggregate: Option<Vec<u8>>,
}

impl LocalState {
    fn uninit() -> Self {
        Self {
            status: UNINIT,
            bool_value: None,
            aggregate: None,
        }
    }

    fn live() -> Self {
        Self {
            status: LIVE,
            bool_value: None,
            aggregate: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct FuncState {
    locals: Vec<LocalState>,
}

fn initial_state(function: &MirFunction) -> FuncState {
    let mut locals = vec![LocalState::uninit(); function.locals.len()];
    for param in &function.params {
        if let Some(slot) = locals.get_mut(param.index()) {
            *slot = LocalState::live();
        }
    }
    FuncState { locals }
}

fn join_status(left: u8, right: u8) -> u8 {
    left | right
}

fn join_optional_bool(left: Option<bool>, right: Option<bool>) -> Option<bool> {
    match (left, right) {
        (Some(a), Some(b)) if a == b => Some(a),
        _ => None,
    }
}

fn join_aggregate(left: &Option<Vec<u8>>, right: &Option<Vec<u8>>) -> Option<Vec<u8>> {
    match (left, right) {
        (Some(a), Some(b)) if a.len() == b.len() => Some(
            a.iter()
                .zip(b.iter())
                .map(|(x, y)| join_status(*x, *y))
                .collect(),
        ),
        (Some(a), Some(b)) => Some(vec![UNINIT | MOVED | LIVE; a.len().max(b.len())]),
        // `None` represents an aggregate whose parts are all assumed LIVE on
        // that path (parameters, call results). Joining with a tracked
        // aggregate preserves every UNINIT/MOVED bit from the other path.
        (Some(values), None) | (None, Some(values)) => {
            Some(values.iter().map(|status| *status | LIVE).collect())
        }
        (None, None) => None,
    }
}

fn join_state(existing: &FuncState, incoming: &FuncState) -> FuncState {
    let locals = existing
        .locals
        .iter()
        .zip(incoming.locals.iter())
        .map(|(left, right)| LocalState {
            status: join_status(left.status, right.status),
            bool_value: join_optional_bool(left.bool_value, right.bool_value),
            aggregate: join_aggregate(&left.aggregate, &right.aggregate),
        })
        .collect();
    FuncState { locals }
}

fn needs_drop_type(ty: Type) -> bool {
    matches!(
        ty,
        Type::Struct(_)
            | Type::Array { .. }
            | Type::Primitive(Primitive::String | Primitive::Buffer)
    )
}

fn is_copy_type(ty: Type, structs: &HashMap<SymbolId, MirStruct>) -> bool {
    match ty {
        Type::Primitive(Primitive::String | Primitive::Buffer | Primitive::Void) => false,
        Type::Primitive(_) => true,
        Type::Struct(symbol) => structs
            .get(&symbol)
            .is_some_and(|structure| structure.copyable),
        Type::Array { element, .. } => match element {
            ArrayElement::Primitive(Primitive::String | Primitive::Buffer | Primitive::Void) => {
                false
            }
            ArrayElement::Primitive(_) => true,
            ArrayElement::Struct(symbol) => structs
                .get(&symbol)
                .is_some_and(|structure| structure.copyable),
        },
        Type::Error => true,
    }
}

fn check_function(
    structs: &HashMap<SymbolId, MirStruct>,
    function: &MirFunction,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if function.blocks.is_empty() || function.locals.is_empty() {
        return;
    }
    let initial = initial_state(function);
    let mut in_states: Vec<Option<FuncState>> = vec![None; function.blocks.len()];
    in_states[0] = Some(initial);
    let mut worklist = VecDeque::new();
    worklist.push_back(0usize);

    while let Some(block_index) = worklist.pop_front() {
        let Some(mut state) = in_states[block_index].clone() else {
            continue;
        };
        let block = &function.blocks[block_index];
        for instruction in &block.instructions {
            apply_instruction(structs, function, &mut state, instruction, None);
        }
        for successor in successors(structs, function, &state, &block.terminator) {
            let changed = match in_states[successor].clone() {
                None => {
                    in_states[successor] = Some(state.clone());
                    true
                }
                Some(existing) => {
                    let joined = join_state(&existing, &state);
                    if joined != existing {
                        in_states[successor] = Some(joined);
                        true
                    } else {
                        false
                    }
                }
            };
            if changed {
                worklist.push_back(successor);
            }
        }
    }

    for (block_index, block) in function.blocks.iter().enumerate() {
        let Some(mut state) = in_states[block_index].clone() else {
            continue;
        };
        for instruction in &block.instructions {
            apply_instruction(
                structs,
                function,
                &mut state,
                instruction,
                Some(diagnostics),
            );
        }
        check_terminator(
            structs,
            function,
            &mut state,
            &block.terminator,
            diagnostics,
        );
    }
}

fn successors(
    structs: &HashMap<SymbolId, MirStruct>,
    function: &MirFunction,
    state: &FuncState,
    terminator: &Terminator,
) -> Vec<usize> {
    let _ = structs;
    match &terminator.kind {
        TerminatorKind::Goto { target } => vec![target.index()],
        TerminatorKind::Branch {
            condition,
            then_block,
            else_block,
        } => {
            // Only compiler-generated drop-flag branches are pruned using
            // known boolean values; user branches retain full CFG path
            // precision consistent with definite-initialization analysis.
            let flag_condition = matches!(
                condition,
                Operand::Local(local)
                    if function
                        .locals
                        .get(local.index())
                        .is_some_and(|entry| entry.name.starts_with("$flag_"))
            );
            let known = if flag_condition {
                known_bool(function, state, condition)
            } else {
                None
            };
            match known {
                Some(true) => vec![then_block.index()],
                Some(false) => vec![else_block.index()],
                None => vec![then_block.index(), else_block.index()],
            }
        }
        TerminatorKind::Return { .. } | TerminatorKind::Trap { .. } => Vec::new(),
    }
}

fn known_bool(function: &MirFunction, state: &FuncState, operand: &Operand) -> Option<bool> {
    match operand {
        Operand::Const(ConstValue::Bool(value)) => Some(*value),
        Operand::Const(_) => None,
        Operand::Local(local) => {
            let entry = function.locals.get(local.index())?;
            if entry.ty != Type::bool() {
                return None;
            }
            state
                .locals
                .get(local.index())
                .and_then(|slot| slot.bool_value)
        }
    }
}

fn diag(
    diagnostics: Option<&mut Vec<Diagnostic>>,
    code: DiagnosticCode,
    message: impl Into<String>,
    span: SourceSpan,
) {
    if let Some(diagnostics) = diagnostics {
        diagnostics.push(Diagnostic::error(code, message).with_span(span));
    }
}

fn local_name(function: &MirFunction, local: LocalId) -> String {
    function
        .locals
        .get(local.index())
        .map(|entry| entry.name.clone())
        .unwrap_or_else(|| format!("{local}"))
}

fn check_readable(
    function: &MirFunction,
    state: &FuncState,
    local: LocalId,
    diagnostics: Option<&mut Vec<Diagnostic>>,
    span: SourceSpan,
    context: &str,
) {
    let Some(entry) = state.locals.get(local.index()) else {
        return;
    };
    let name = local_name(function, local);
    if entry.status & MOVED != 0 {
        diag(
            diagnostics,
            DiagnosticCode::USE_AFTER_MOVE,
            format!("use of moved value `{name}` in {context}"),
            span,
        );
    } else if entry.status & UNINIT != 0 {
        diag(
            diagnostics,
            DiagnosticCode::UNINITIALIZED_USE,
            format!("use of possibly uninitialized value `{name}` in {context}"),
            span,
        );
    }
}

fn read_operand(
    function: &MirFunction,
    state: &FuncState,
    operand: &Operand,
    diagnostics: Option<&mut Vec<Diagnostic>>,
    span: SourceSpan,
    context: &str,
) {
    if let Operand::Local(local) = operand {
        check_readable(function, state, *local, diagnostics, span, context);
    }
}

fn check_whole_aggregate_read(
    function: &MirFunction,
    state: &FuncState,
    local: LocalId,
    diagnostics: Option<&mut Vec<Diagnostic>>,
    span: SourceSpan,
    context: &str,
) {
    let Some(entry) = state.locals.get(local.index()) else {
        return;
    };
    let Some(aggregate) = &entry.aggregate else {
        return;
    };
    let name = local_name(function, local);
    if aggregate.iter().any(|status| *status & MOVED != 0) {
        diag(
            diagnostics,
            DiagnosticCode::USE_AFTER_MOVE,
            format!("use of moved aggregate part in `{name}` in {context}"),
            span,
        );
    } else if aggregate.iter().any(|status| *status & UNINIT != 0) {
        diag(
            diagnostics,
            DiagnosticCode::UNINITIALIZED_USE,
            format!("use of partially initialized aggregate `{name}` in {context}"),
            span,
        );
    }
}

fn check_aggregate_read(
    function: &MirFunction,
    state: &FuncState,
    local: LocalId,
    index: Option<usize>,
    diagnostics: Option<&mut Vec<Diagnostic>>,
    span: SourceSpan,
    field: bool,
) {
    let Some(entry) = state.locals.get(local.index()) else {
        return;
    };
    let Some(aggregate) = &entry.aggregate else {
        return;
    };
    let name = local_name(function, local);
    if let Some(index) = index {
        if let Some(status) = aggregate.get(index) {
            if *status & MOVED != 0 {
                diag(
                    diagnostics,
                    DiagnosticCode::USE_AFTER_MOVE,
                    format!("use of moved aggregate part in `{name}`"),
                    span,
                );
            } else if *status & UNINIT != 0 {
                let what = if field { "field" } else { "array element" };
                diag(
                    diagnostics,
                    DiagnosticCode::UNINITIALIZED_USE,
                    format!("use of uninitialized {what} in `{name}`"),
                    span,
                );
            }
        }
    } else if aggregate.iter().any(|status| *status & MOVED != 0) {
        diag(
            diagnostics,
            DiagnosticCode::USE_AFTER_MOVE,
            format!("use of moved array element in `{name}`"),
            span,
        );
    } else if aggregate.iter().any(|status| *status & UNINIT != 0) {
        diag(
            diagnostics,
            DiagnosticCode::UNINITIALIZED_USE,
            format!("use of possibly uninitialized array element in `{name}`"),
            span,
        );
    }
}

fn display_type(ty: Type, structs: &HashMap<SymbolId, MirStruct>) -> String {
    match ty {
        Type::Primitive(primitive) => primitive.name().to_owned(),
        Type::Struct(symbol) => structs
            .get(&symbol)
            .map(|structure| structure.name.clone())
            .unwrap_or_else(|| ty.name()),
        Type::Array { element, length } => {
            format!("[{}; {length}]", display_type(element.to_type(), structs))
        }
        Type::Error => "<error>".to_owned(),
    }
}

fn local_type(function: &MirFunction, local: LocalId) -> Option<Type> {
    function.locals.get(local.index()).map(|entry| entry.ty)
}

fn apply_instruction(
    structs: &HashMap<SymbolId, MirStruct>,
    function: &MirFunction,
    state: &mut FuncState,
    instruction: &Instruction,
    mut diagnostics: Option<&mut Vec<Diagnostic>>,
) {
    let span = instruction.span;
    match &instruction.kind {
        InstructionKind::Const { dest, value } => {
            if let Some(entry) = state.locals.get_mut(dest.index()) {
                entry.status = LIVE;
                entry.aggregate = None;
                entry.bool_value = match value {
                    ConstValue::Bool(value) if entry_is_bool(function, *dest) => Some(*value),
                    _ => None,
                };
            }
        }
        InstructionKind::Copy { dest, source } => {
            read_operand(
                function,
                state,
                source,
                diagnostics.as_deref_mut(),
                span,
                "copy",
            );
            if let Operand::Local(source_local) = source {
                check_whole_aggregate_read(
                    function,
                    state,
                    *source_local,
                    diagnostics.as_deref_mut(),
                    span,
                    "copy",
                );
            }
            let dest_ty = local_type(function, *dest).unwrap_or(Type::Error);
            if needs_drop_type(dest_ty) && !is_copy_type(dest_ty, structs) {
                let dest_display = display_type(dest_ty, structs);
                diag(
                    diagnostics.as_deref_mut(),
                    DiagnosticCode::IMPLICIT_COPY,
                    format!(
                        "implicit copy of non-Copy value of type `{dest_display}`; use `clone(...)`"
                    ),
                    span,
                );
            }
            let bool_value = source_bool(function, state, source);
            let aggregate = match source {
                Operand::Local(source) => state
                    .locals
                    .get(source.index())
                    .and_then(|entry| entry.aggregate.clone()),
                Operand::Const(_) => None,
            };
            if let Some(entry) = state.locals.get_mut(dest.index()) {
                entry.status = LIVE;
                entry.bool_value = if entry_is_bool(function, *dest) {
                    bool_value
                } else {
                    None
                };
                entry.aggregate = aggregate;
            }
        }
        InstructionKind::Move { dest, source } => {
            let source_entry = state.locals.get(source.index()).cloned();
            let Some(source_entry) = source_entry else {
                return;
            };
            let source_meta = function.locals.get(source.index()).cloned();
            let name = local_name(function, *source);
            if let Some(meta) = &source_meta {
                if meta.is_borrowed {
                    diag(
                        diagnostics.as_deref_mut(),
                        DiagnosticCode::USE_AFTER_MOVE,
                        format!(
                            "cannot move out of borrowed field or array element `{name}` (partial moves are rejected)"
                        ),
                        span,
                    );
                } else if meta.is_param {
                    diag(
                        diagnostics.as_deref_mut(),
                        DiagnosticCode::USE_AFTER_MOVE,
                        format!("cannot move out of borrowed parameter `{name}`"),
                        span,
                    );
                }
            }
            if source_entry.status & MOVED != 0 {
                diag(
                    diagnostics.as_deref_mut(),
                    DiagnosticCode::USE_AFTER_MOVE,
                    format!("use of moved value `{name}` in move"),
                    span,
                );
            } else if source_entry.status & UNINIT != 0 {
                diag(
                    diagnostics.as_deref_mut(),
                    DiagnosticCode::UNINITIALIZED_USE,
                    format!("use of possibly uninitialized value `{name}` in move"),
                    span,
                );
            }
            check_whole_aggregate_read(
                function,
                state,
                *source,
                diagnostics.as_deref_mut(),
                span,
                "move",
            );
            let inherit = if source_entry.status & LIVE != 0 {
                source_entry.aggregate.clone()
            } else {
                None
            };
            let mut borrowed_source = false;
            if let Some(meta) = &source_meta {
                borrowed_source = meta.is_borrowed || meta.is_param;
            }
            if let Some(entry) = state.locals.get_mut(source.index())
                && !borrowed_source
                && entry.status & LIVE != 0
            {
                entry.status = MOVED;
                entry.aggregate = None;
                entry.bool_value = None;
            }
            if let Some(entry) = state.locals.get_mut(dest.index()) {
                entry.status = LIVE;
                entry.aggregate = inherit;
                entry.bool_value = None;
            }
        }
        InstructionKind::MakeString { dest, .. } => {
            set_live(function, state, *dest, None);
        }
        InstructionKind::Drop { local } => {
            if let Some(entry) = state.locals.get_mut(local.index())
                && entry.status & LIVE != 0
            {
                entry.status = (entry.status & !LIVE) | MOVED;
                entry.aggregate = None;
            }
        }
        InstructionKind::StructAlloc {
            dest,
            struct_symbol,
        } => {
            let field_count = structs
                .get(struct_symbol)
                .map(|structure| structure.fields.len())
                .unwrap_or(0);
            if let Some(entry) = state.locals.get_mut(dest.index()) {
                entry.status = LIVE;
                entry.bool_value = None;
                entry.aggregate = Some(vec![UNINIT; field_count]);
            }
        }
        InstructionKind::FieldLoad {
            dest,
            object,
            struct_symbol,
            field_index,
        } => {
            read_operand(
                function,
                state,
                object,
                diagnostics.as_deref_mut(),
                span,
                "field access",
            );
            if let Operand::Local(object_local) = object {
                check_aggregate_read(
                    function,
                    state,
                    *object_local,
                    Some(*field_index),
                    diagnostics.as_deref_mut(),
                    span,
                    true,
                );
            }
            let _ = struct_symbol;
            set_live(function, state, *dest, None);
        }
        InstructionKind::FieldStore {
            object,
            field_index,
            value,
            ..
        } => {
            check_readable(
                function,
                state,
                *object,
                diagnostics.as_deref_mut(),
                span,
                "field store",
            );
            read_operand(
                function,
                state,
                value,
                diagnostics.as_deref_mut(),
                span,
                "field store",
            );
            consume_store_value(
                function,
                state,
                value,
                diagnostics.as_deref_mut(),
                span,
                "field",
            );
            if let Some(entry) = state.locals.get_mut(object.index())
                && let Some(aggregate) = &mut entry.aggregate
                && let Some(slot) = aggregate.get_mut(*field_index)
            {
                *slot = LIVE;
            }
        }
        InstructionKind::ArrayAlloc { dest, length, .. } => {
            if let Some(entry) = state.locals.get_mut(dest.index()) {
                entry.status = LIVE;
                entry.bool_value = None;
                if *length <= yom_types::MAX_ARRAY_LENGTH {
                    entry.aggregate = Some(vec![UNINIT; *length]);
                } else {
                    entry.status = LIVE | UNINIT;
                    entry.aggregate = None;
                }
            }
        }
        InstructionKind::IndexLoad {
            dest,
            object,
            index,
            length,
        } => {
            read_operand(
                function,
                state,
                index,
                diagnostics.as_deref_mut(),
                span,
                "index load",
            );
            read_operand(
                function,
                state,
                object,
                diagnostics.as_deref_mut(),
                span,
                "index load",
            );
            if let Operand::Local(object_local) = object {
                let index_value = constant_index(index, *length);
                check_aggregate_read(
                    function,
                    state,
                    *object_local,
                    index_value,
                    diagnostics.as_deref_mut(),
                    span,
                    false,
                );
            }
            set_live(function, state, *dest, None);
        }
        InstructionKind::IndexStore {
            object,
            index,
            length,
            value,
        } => {
            check_readable(
                function,
                state,
                *object,
                diagnostics.as_deref_mut(),
                span,
                "index store",
            );
            read_operand(
                function,
                state,
                index,
                diagnostics.as_deref_mut(),
                span,
                "index store",
            );
            read_operand(
                function,
                state,
                value,
                diagnostics.as_deref_mut(),
                span,
                "index store",
            );
            consume_store_value(
                function,
                state,
                value,
                diagnostics.as_deref_mut(),
                span,
                "array element",
            );
            let index_value = constant_index(index, *length);
            if let Some(entry) = state.locals.get_mut(object.index())
                && let Some(aggregate) = &mut entry.aggregate
            {
                match index_value {
                    Some(index) => {
                        if let Some(slot) = aggregate.get_mut(index) {
                            *slot = LIVE;
                        }
                    }
                    None => {
                        for slot in aggregate.iter_mut() {
                            *slot |= LIVE;
                        }
                    }
                }
            }
        }
        InstructionKind::Clone { dest, source } => {
            read_operand(
                function,
                state,
                source,
                diagnostics.as_deref_mut(),
                span,
                "clone",
            );
            if let Operand::Local(source_local) = source {
                check_whole_aggregate_read(
                    function,
                    state,
                    *source_local,
                    diagnostics.as_deref_mut(),
                    span,
                    "clone",
                );
            }
            let aggregate = match source {
                Operand::Local(source) => state
                    .locals
                    .get(source.index())
                    .and_then(|entry| entry.aggregate.clone()),
                Operand::Const(_) => None,
            };
            if let Some(entry) = state.locals.get_mut(dest.index()) {
                entry.status = LIVE;
                entry.bool_value = None;
                entry.aggregate = aggregate;
            }
        }
        InstructionKind::Unary { dest, operand, .. } => {
            read_operand(
                function,
                state,
                operand,
                diagnostics.as_deref_mut(),
                span,
                "unary operation",
            );
            set_live(function, state, *dest, None);
        }
        InstructionKind::Binary { dest, lhs, rhs, .. } => {
            read_operand(
                function,
                state,
                lhs,
                diagnostics.as_deref_mut(),
                span,
                "binary operation",
            );
            read_operand(
                function,
                state,
                rhs,
                diagnostics.as_deref_mut(),
                span,
                "binary operation",
            );
            set_live(function, state, *dest, None);
        }
        InstructionKind::Call { dest, target, args } => {
            for arg in args {
                read_operand(
                    function,
                    state,
                    arg,
                    diagnostics.as_deref_mut(),
                    span,
                    match target {
                        CallTarget::Function(_) => "call argument",
                        CallTarget::Print => "print argument",
                        _ => "builtin argument",
                    },
                );
                if let Operand::Local(arg_local) = arg {
                    check_whole_aggregate_read(
                        function,
                        state,
                        *arg_local,
                        diagnostics.as_deref_mut(),
                        span,
                        "call argument",
                    );
                }
            }
            if let Some(dest) = dest {
                set_live(function, state, *dest, None);
            }
        }
    }
}

fn entry_is_bool(function: &MirFunction, local: LocalId) -> bool {
    function
        .locals
        .get(local.index())
        .is_some_and(|entry| entry.ty == Type::bool())
}

fn source_bool(function: &MirFunction, state: &FuncState, source: &Operand) -> Option<bool> {
    known_bool(function, state, source)
}

fn set_live(
    function: &MirFunction,
    state: &mut FuncState,
    dest: LocalId,
    bool_value: Option<bool>,
) {
    if let Some(entry) = state.locals.get_mut(dest.index()) {
        entry.status = LIVE;
        entry.aggregate = None;
        entry.bool_value = if entry_is_bool(function, dest) {
            bool_value
        } else {
            None
        };
    }
}

fn consume_store_value(
    function: &MirFunction,
    state: &mut FuncState,
    value: &Operand,
    mut diagnostics: Option<&mut Vec<Diagnostic>>,
    span: SourceSpan,
    place: &str,
) {
    let Operand::Local(local) = value else {
        return;
    };
    let Some(meta) = function.locals.get(local.index()).cloned() else {
        return;
    };
    if !needs_drop_type(meta.ty) {
        return;
    }
    if meta.is_borrowed {
        diag(
            diagnostics.as_deref_mut(),
            DiagnosticCode::USE_AFTER_MOVE,
            format!("cannot move borrowed value into {place} (partial moves are rejected)"),
            span,
        );
        return;
    }
    if meta.is_param {
        diag(
            diagnostics,
            DiagnosticCode::USE_AFTER_MOVE,
            format!("cannot move borrowed parameter into {place}"),
            span,
        );
        return;
    }
    check_whole_aggregate_read(function, state, *local, diagnostics, span, "store");
    if let Some(entry) = state.locals.get_mut(local.index()) {
        entry.status = MOVED;
        entry.aggregate = None;
        entry.bool_value = None;
    }
}

fn constant_index(operand: &Operand, length: usize) -> Option<usize> {
    match operand {
        Operand::Const(ConstValue::Int(value)) if *value >= 0 => {
            usize::try_from(*value).ok().filter(|index| *index < length)
        }
        Operand::Const(ConstValue::Uint(value)) => {
            usize::try_from(*value).ok().filter(|index| *index < length)
        }
        _ => None,
    }
}

fn check_terminator(
    structs: &HashMap<SymbolId, MirStruct>,
    function: &MirFunction,
    state: &mut FuncState,
    terminator: &Terminator,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let _ = structs;
    let span = terminator.span;
    match &terminator.kind {
        TerminatorKind::Goto { .. } => {}
        TerminatorKind::Branch { condition, .. } => {
            read_operand(
                function,
                state,
                condition,
                Some(diagnostics),
                span,
                "branch condition",
            );
        }
        TerminatorKind::Return { value } => {
            if let Some(operand) = value {
                read_operand(
                    function,
                    state,
                    operand,
                    Some(diagnostics),
                    span,
                    "return value",
                );
                if let Operand::Local(local) = operand {
                    check_whole_aggregate_read(
                        function,
                        state,
                        *local,
                        Some(diagnostics),
                        span,
                        "return value",
                    );
                    if let Some(meta) = function.locals.get(local.index()) {
                        let return_ty = function.return_type;
                        let non_copy =
                            needs_drop_type(return_ty) && !is_copy_type(return_ty, structs);
                        if non_copy && (meta.is_borrowed || meta.is_param) {
                            let name = local_name(function, *local);
                            diag(
                                Some(diagnostics),
                                DiagnosticCode::USE_AFTER_MOVE,
                                format!(
                                    "cannot return borrowed value `{name}`; clone it to produce an owned return value"
                                ),
                                span,
                            );
                        }
                    }
                }
            }
        }
        TerminatorKind::Trap { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use super::validate_module;
    use yom_diagnostics::DiagnosticCode;
    use yom_mir::{
        BasicBlock, Instruction, InstructionKind, LocalId, MirFunction, MirLocal, MirModule,
        MirStruct, Operand, Terminator, TerminatorKind,
    };
    use yom_resolve::SymbolId;
    use yom_source::{SourceId, SourceSpan};
    use yom_types::{Layout, Type};

    #[test]
    fn implicit_copy_diagnostic_uses_struct_name() {
        let span = SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("span");
        let symbol = SymbolId::from_index(0);
        let ty = Type::Struct(symbol);
        let local = |name: &str| MirLocal {
            ty,
            name: name.to_owned(),
            span: Some(span),
            mutable: false,
            is_param: false,
            is_borrowed: false,
        };
        let module = MirModule {
            structs: vec![MirStruct {
                symbol,
                name: "Holder".to_owned(),
                fields: Vec::new(),
                copyable: false,
                layout: Layout { size: 8, align: 8 },
            }],
            functions: vec![MirFunction {
                symbol: Some(symbol),
                name: "main".to_owned(),
                params: Vec::new(),
                locals: vec![local("source"), local("dest")],
                blocks: vec![BasicBlock {
                    instructions: vec![Instruction {
                        kind: InstructionKind::Copy {
                            dest: LocalId::from_index(1),
                            source: Operand::Local(LocalId::from_index(0)),
                        },
                        span,
                    }],
                    terminator: Terminator {
                        kind: TerminatorKind::Return { value: None },
                        span,
                    },
                    span,
                }],
                return_type: Type::void(),
                span,
            }],
            tests: Vec::new(),
        };
        let diagnostics = validate_module(&module);
        let message = diagnostics
            .iter()
            .find(|diagnostic| diagnostic.code == DiagnosticCode::IMPLICIT_COPY)
            .map(|diagnostic| diagnostic.message.as_str())
            .expect("E2016 diagnostic");
        assert!(message.contains("`Holder`"), "{message}");
        assert!(!message.contains("struct#"), "{message}");
    }
}
