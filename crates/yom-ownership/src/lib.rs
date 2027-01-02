//! Ownership validation for lowered Yom MIR (Phase 2 P2.05/P2.06).
//!
//! The pass performs forward path-sensitive dataflow over each MIR CFG before
//! MIR verification. It tracks move/initialization state, aggregate field and
//! array-element initialization, borrowed-local moves, borrowed returns and
//! implicit copies of non-Copy values, reporting user diagnostics (`E2001`,
//! `E2015`, `E2016`) instead of internal verifier errors.

use std::collections::{HashMap, HashSet, VecDeque};

use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_mir::{
    CallTarget, Instruction, InstructionKind, LocalId, MirEnum, MirFunction, MirModule, MirStruct,
    Operand, ParamMode, Terminator, TerminatorKind,
};
use yom_resolve::SymbolId;
use yom_source::SourceSpan;
use yom_types::{ArrayElement, ConstValue, Primitive, Type};

mod result_handling;

pub use result_handling::validate_result_handling;

const UNINIT: u8 = 1;
const LIVE: u8 = 2;
const MOVED: u8 = 4;

/// Validates ownership, moves, initialization and implicit copies for `module`.
pub fn validate_module(module: &MirModule) -> Vec<Diagnostic> {
    let mut structs = HashMap::new();
    for structure in &module.structs {
        structs.insert(structure.symbol, structure.clone());
    }
    let mut enums = HashMap::new();
    for enumeration in &module.enums {
        enums.insert(enumeration.symbol, enumeration.clone());
    }
    let mut param_modes: HashMap<SymbolId, Vec<ParamMode>> = HashMap::new();
    for function in &module.functions {
        if let Some(symbol) = function.symbol {
            param_modes.insert(
                symbol,
                function
                    .params
                    .iter()
                    .map(|param| {
                        function
                            .locals
                            .get(param.index())
                            .map(|local| local.param_mode)
                            .unwrap_or(ParamMode::Read)
                    })
                    .collect(),
            );
        }
    }
    let mut diagnostics = Vec::new();
    // Shared mode-metadata rules (review B4; the verifier enforces the
    // same rules independently with `E9000`): exclusive modes are
    // mutable bindings, read/`take` parameters are not, receivers sit
    // at position 0, and non-parameters carry no mode.
    let all_functions = module
        .functions
        .iter()
        .chain(module.tests.iter().map(|test| &test.function));
    for function in all_functions {
        for (position, param) in function.params.iter().enumerate() {
            let Some(local) = function.locals.get(param.index()) else {
                continue;
            };
            let span = local.span.unwrap_or(function.span);
            let inconsistent = !local.is_param
                || local.is_borrowed
                || local.mutable != local.param_mode.is_exclusive()
                || (local.param_mode == ParamMode::MutReceiver && position != 0);
            if inconsistent {
                diagnostics.push(
                    Diagnostic::error(
                        DiagnosticCode::INVALID_MIR,
                        format!(
                            "internal compiler error: invalid MIR: parameter {param} has inconsistent mode metadata"
                        ),
                    )
                    .with_span(span),
                );
            }
        }
        for local in &function.locals {
            if !local.is_param && local.param_mode != ParamMode::Read {
                diagnostics.push(
                    Diagnostic::error(
                        DiagnosticCode::INVALID_MIR,
                        format!(
                            "internal compiler error: invalid MIR: local `{}` has inconsistent mode metadata",
                            local.name
                        ),
                    )
                    .with_span(local.span.unwrap_or(function.span)),
                );
            }
        }
    }
    for function in &module.functions {
        check_function(&structs, &enums, &param_modes, function, &mut diagnostics);
    }
    for test in &module.tests {
        check_function(
            &structs,
            &enums,
            &param_modes,
            &test.function,
            &mut diagnostics,
        );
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
        // Differing lengths arise from enum values whose payload
        // length depends on the active variant (struct and array
        // shapes are fixed by their local's type). The joined
        // aggregate is possibly incomplete exactly when either side
        // is: statuses combine by union per position, with a missing
        // position counting as complete (`LIVE`), so any `UNINIT` or
        // `MOVED` bit on either path survives the join (F1) while
        // two complete values of different variants stay complete.
        (Some(a), Some(b)) => {
            let len = a.len().max(b.len());
            Some(
                (0..len)
                    .map(|index| {
                        join_status(
                            a.get(index).copied().unwrap_or(LIVE),
                            b.get(index).copied().unwrap_or(LIVE),
                        )
                    })
                    .collect(),
            )
        }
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
            | Type::Enum(_)
            | Type::Array { .. }
            | Type::Arguments
            | Type::ProcessOutput
            | Type::JsonValue
            | Type::Child
            | Type::Primitive(Primitive::String | Primitive::Buffer)
    )
}

/// Computed copyability (ADR-021): derived from declaration kind and
/// nested fields/payloads, never from the stored `copyable` bits, so
/// a forged bit cannot make a resource (or a type storing one) Copy.
/// Cycle-safe: a symbol already being computed reads as non-Copy.
fn is_copy_type(
    ty: Type,
    structs: &HashMap<SymbolId, MirStruct>,
    enums: &HashMap<SymbolId, MirEnum>,
) -> bool {
    fn computed(
        ty: Type,
        structs: &HashMap<SymbolId, MirStruct>,
        enums: &HashMap<SymbolId, MirEnum>,
        visiting: &mut std::collections::HashSet<(u8, SymbolId)>,
    ) -> bool {
        match ty {
            Type::Arguments | Type::ProcessOutput | Type::JsonValue | Type::Child => false,
            Type::Primitive(Primitive::String | Primitive::Buffer | Primitive::Void) => false,
            Type::Primitive(_) => true,
            Type::Struct(symbol) => {
                if !visiting.insert((0, symbol)) {
                    return false;
                }
                let result = structs.get(&symbol).is_some_and(|structure| {
                    structure.collection.is_none()
                        && structure.destruction_hook.is_none()
                        && structure
                            .fields
                            .iter()
                            .all(|field| computed(field.ty, structs, enums, visiting))
                });
                visiting.remove(&(0, symbol));
                result
            }
            Type::Enum(symbol) => {
                if !visiting.insert((1, symbol)) {
                    return false;
                }
                let result = enums.get(&symbol).is_some_and(|enumeration| {
                    enumeration.variants.iter().all(|variant| {
                        variant
                            .payload
                            .iter()
                            .all(|field| computed(field.ty, structs, enums, visiting))
                    })
                });
                visiting.remove(&(1, symbol));
                result
            }
            Type::Array { element, .. } => match element {
                ArrayElement::Primitive(
                    Primitive::String | Primitive::Buffer | Primitive::Void,
                ) => false,
                ArrayElement::Primitive(_) => true,
                ArrayElement::Struct(symbol) => {
                    computed(Type::Struct(symbol), structs, enums, visiting)
                }
            },
            Type::Error => true,
        }
    }
    computed(ty, structs, enums, &mut std::collections::HashSet::new())
}

/// Computed `Child` containment (ADR-031): derived from the
/// declaration fields/payloads, never from stored bits, so a
/// forged `copyable` bit cannot hide a `Child`. Cycle-safe: a
/// symbol already being computed reads as not containing `Child`
/// along that edge.
fn type_contains_child(
    ty: Type,
    structs: &HashMap<SymbolId, MirStruct>,
    enums: &HashMap<SymbolId, MirEnum>,
) -> bool {
    fn contains(
        ty: Type,
        structs: &HashMap<SymbolId, MirStruct>,
        enums: &HashMap<SymbolId, MirEnum>,
        visiting: &mut std::collections::HashSet<(u8, SymbolId)>,
    ) -> bool {
        match ty {
            Type::Child => true,
            Type::Primitive(_)
            | Type::Arguments
            | Type::ProcessOutput
            | Type::JsonValue
            | Type::Error => false,
            Type::Struct(symbol) => {
                if !visiting.insert((0, symbol)) {
                    return false;
                }
                let result = structs.get(&symbol).is_some_and(|structure| {
                    structure.collection.as_ref().is_some_and(|collection| {
                        collection
                            .arguments
                            .iter()
                            .any(|argument| contains(*argument, structs, enums, visiting))
                    }) || structure
                        .fields
                        .iter()
                        .any(|field| contains(field.ty, structs, enums, visiting))
                });
                visiting.remove(&(0, symbol));
                result
            }
            Type::Enum(symbol) => {
                if !visiting.insert((1, symbol)) {
                    return false;
                }
                let result = enums.get(&symbol).is_some_and(|enumeration| {
                    enumeration.variants.iter().any(|variant| {
                        variant
                            .payload
                            .iter()
                            .any(|field| contains(field.ty, structs, enums, visiting))
                    })
                });
                visiting.remove(&(1, symbol));
                result
            }
            Type::Array { element, .. } => contains(element.to_type(), structs, enums, visiting),
        }
    }
    contains(ty, structs, enums, &mut std::collections::HashSet::new())
}

fn check_function(
    structs: &HashMap<SymbolId, MirStruct>,
    enums: &HashMap<SymbolId, MirEnum>,
    param_modes: &HashMap<SymbolId, Vec<ParamMode>>,
    function: &MirFunction,
    diagnostics: &mut Vec<Diagnostic>,
) {
    if function.blocks.is_empty() || function.locals.is_empty() {
        return;
    }
    let read_bindings = function.read_loop_bindings();
    let read_views = function.read_loop_views();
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
            apply_instruction(
                structs,
                enums,
                param_modes,
                function,
                &read_bindings,
                &read_views,
                &mut state,
                instruction,
                None,
            );
        }
        for (successor, successor_state) in successor_states(structs, function, &state, block) {
            let changed = match in_states[successor].clone() {
                None => {
                    in_states[successor] = Some(successor_state.clone());
                    true
                }
                Some(existing) => {
                    let joined = join_state(&existing, &successor_state);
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
                enums,
                param_modes,
                function,
                &read_bindings,
                &read_views,
                &mut state,
                instruction,
                Some(diagnostics),
            );
        }
        check_terminator(
            structs,
            enums,
            function,
            &read_views,
            &mut state,
            &block.terminator,
            diagnostics,
        );
    }
}

/// Successor states, refining an `IterNext` branch on its `found` local:
/// `dest` and `slot` are initialized only on the found-true edge.
fn successor_states(
    structs: &HashMap<SymbolId, MirStruct>,
    function: &MirFunction,
    state: &FuncState,
    block: &yom_mir::BasicBlock,
) -> Vec<(usize, FuncState)> {
    let iteration_branch =
        block
            .instructions
            .last()
            .and_then(|instruction| match &instruction.kind {
                InstructionKind::IterNext {
                    dest, slot, found, ..
                } => Some((*dest, *slot, *found)),
                _ => None,
            });
    if let (
        Some((dest, slot, found)),
        TerminatorKind::Branch {
            condition: Operand::Local(condition),
            then_block,
            else_block,
        },
    ) = (iteration_branch, &block.terminator.kind)
        && *condition == found
    {
        let mut found_state = state.clone();
        for local in [dest, slot] {
            if let Some(entry) = found_state.locals.get_mut(local.index()) {
                *entry = LocalState::live();
            }
        }
        let mut missing_state = state.clone();
        for local in [dest, slot] {
            if let Some(entry) = missing_state.locals.get_mut(local.index()) {
                *entry = LocalState::uninit();
            }
        }
        return vec![
            (then_block.index(), found_state),
            (else_block.index(), missing_state),
        ];
    }
    successors(structs, function, state, &block.terminator)
        .into_iter()
        .map(|successor| (successor, state.clone()))
        .collect()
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
            // Pruning is restricted to actual flag locals (same helper
            // semantics as the verifier): a bool local named `$flag_N`
            // for a distinct, in-range target `N`.
            let flag_condition = matches!(
                condition,
                Operand::Local(local) if is_flag_local(function, *local)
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
        TerminatorKind::EnumDispatch { edges, .. } => {
            edges.iter().map(|edge| edge.target.index()).collect()
        }
        TerminatorKind::Return { .. }
        | TerminatorKind::Trap { .. }
        | TerminatorKind::ContractTrap { .. } => Vec::new(),
    }
}

/// Whether `local` is an actual compiler-generated drop flag: a
/// bool local named `$flag_N` where `N` is a distinct local index
/// in range. Mirrors the verifier's `flag_target` rule.
fn is_flag_local(function: &MirFunction, local: LocalId) -> bool {
    let Some(entry) = function.locals.get(local.index()) else {
        return false;
    };
    if entry.ty != Type::bool() {
        return false;
    }
    let Some(target) = entry
        .name
        .strip_prefix("$flag_")
        .and_then(|suffix| suffix.parse::<usize>().ok())
    else {
        return false;
    };
    target != local.index() && target < function.locals.len()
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

fn display_type(
    ty: Type,
    structs: &HashMap<SymbolId, MirStruct>,
    enums: &HashMap<SymbolId, MirEnum>,
) -> String {
    match ty {
        Type::Primitive(primitive) => primitive.name().to_owned(),
        Type::Arguments | Type::ProcessOutput | Type::JsonValue | Type::Child => ty.name(),
        Type::Struct(symbol) => structs
            .get(&symbol)
            .map(|structure| structure.name.clone())
            .unwrap_or_else(|| ty.name()),
        Type::Enum(symbol) => enums
            .get(&symbol)
            .map(|enumeration| enumeration.name.clone())
            .unwrap_or_else(|| ty.name()),
        Type::Array { element, length } => {
            format!(
                "[{}; {length}]",
                display_type(element.to_type(), structs, enums)
            )
        }
        Type::Error => "<error>".to_owned(),
    }
}

fn local_type(function: &MirFunction, local: LocalId) -> Option<Type> {
    function.locals.get(local.index()).map(|entry| entry.ty)
}

/// Destination local written by `kind`, if any (mirrors the verifier).
fn dest_local(kind: &InstructionKind) -> Option<LocalId> {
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
        | InstructionKind::Convert { dest, .. }
        | InstructionKind::Binary { dest, .. } => Some(*dest),
        InstructionKind::Call { dest, .. } => *dest,
        InstructionKind::IterNext { dest, .. } => Some(*dest),
        // P3.02 borrow markers describe the callee access window
        // only; borrower state does not change here (the earlier
        // source-operand holds remain the checker's concern).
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

#[allow(clippy::too_many_arguments)]
fn apply_instruction(
    structs: &HashMap<SymbolId, MirStruct>,
    enums: &HashMap<SymbolId, MirEnum>,
    param_modes: &HashMap<SymbolId, Vec<ParamMode>>,
    function: &MirFunction,
    read_bindings: &HashSet<LocalId>,
    read_views: &HashSet<LocalId>,
    state: &mut FuncState,
    instruction: &Instruction,
    mut diagnostics: Option<&mut Vec<Diagnostic>>,
) {
    let span = instruction.span;
    // A mutable receiver may change contents but never be replaced
    // (ADR-009/B1): no instruction writes a `MutReceiver` local.
    if let Some(dest) = dest_local(&instruction.kind)
        && function
            .locals
            .get(dest.index())
            .is_some_and(|entry| entry.param_mode == ParamMode::MutReceiver)
    {
        diag(
            diagnostics.as_deref_mut(),
            DiagnosticCode::IMMUTABLE_ASSIGNMENT,
            "cannot replace the receiver `self`; assign to a field instead",
            span,
        );
    }
    if !matches!(&instruction.kind, InstructionKind::IterNext { .. })
        && let Some(dest) = dest_local(&instruction.kind)
        && read_bindings.contains(&dest)
    {
        diag(
            diagnostics.as_deref_mut(),
            DiagnosticCode::IMMUTABLE_ASSIGNMENT,
            format!(
                "cannot replace read-only iteration binding `{}`; read loop bindings are assigned only by IterNext",
                local_name(function, dest)
            ),
            span,
        );
    }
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
            if needs_drop_type(dest_ty) && !is_copy_type(dest_ty, structs, enums) {
                let dest_display = display_type(dest_ty, structs, enums);
                // ADR-031: `Child` (directly or inside an
                // aggregate) is movable but never cloneable, so
                // `clone(...)` must not be suggested for it.
                let message = if type_contains_child(dest_ty, structs, enums) {
                    format!(
                        "implicit copy of non-Copy value of type `{dest_display}`; \
                         `Child` is movable but never cloneable or copyable — \
                         move the value to transfer ownership"
                    )
                } else {
                    format!(
                        "implicit copy of non-Copy value of type `{dest_display}`; use `clone(...)`"
                    )
                };
                diag(
                    diagnostics.as_deref_mut(),
                    DiagnosticCode::IMPLICIT_COPY,
                    message,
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
            let read_view_source = read_views.contains(source);
            if read_view_source {
                diag(
                    diagnostics.as_deref_mut(),
                    DiagnosticCode::USE_AFTER_MOVE,
                    format!("cannot move out of read-only iteration view `{name}`"),
                    span,
                );
            } else if let Some(meta) = &source_meta {
                if meta.is_borrowed {
                    diag(
                        diagnostics.as_deref_mut(),
                        DiagnosticCode::USE_AFTER_MOVE,
                        format!(
                            "cannot move out of borrowed field or array element `{name}` (partial moves are rejected)"
                        ),
                        span,
                    );
                } else if meta.is_param && meta.param_mode != ParamMode::Take {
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
            let mut borrowed_source = read_view_source;
            if let Some(meta) = &source_meta {
                borrowed_source = borrowed_source
                    || meta.is_borrowed
                    || (meta.is_param && meta.param_mode != ParamMode::Take);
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
            if function
                .locals
                .get(local.index())
                .is_some_and(|entry| entry.param_mode == ParamMode::MutReceiver)
            {
                diag(
                    diagnostics.as_deref_mut(),
                    DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                    "cannot drop the receiver `self`; it is owned by the caller",
                    span,
                );
            }
            if read_views.contains(local) {
                diag(
                    diagnostics.as_deref_mut(),
                    DiagnosticCode::USE_AFTER_MOVE,
                    format!(
                        "cannot drop read-only iteration view `{}`",
                        local_name(function, *local)
                    ),
                    span,
                );
            }
            // Dropping a non-live local (duplicate drop, or drop after
            // move without reinitialization) is rejected; guarded
            // conditional drops stay legal because their joined state
            // retains the `LIVE` bit from the owning path.
            let live = state
                .locals
                .get(local.index())
                .is_some_and(|entry| entry.status & LIVE != 0);
            if !live {
                diag(
                    diagnostics.as_deref_mut(),
                    DiagnosticCode::USE_AFTER_MOVE,
                    format!(
                        "drop of moved or uninitialized value `{}`",
                        local_name(function, *local)
                    ),
                    span,
                );
            }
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
        InstructionKind::EnumAlloc {
            dest,
            enum_symbol,
            variant_index,
        } => {
            // The whole enum handle is live from allocation, and its
            // payload fields are tracked like struct fields (P3.07):
            // whole-value reads (dispatch, unpack, transfers) require
            // every field of the active variant to be stored first.
            let payload_len = enums
                .get(enum_symbol)
                .and_then(|enumeration| enumeration.variants.get(*variant_index))
                .map(|variant| variant.payload.len());
            if let Some(entry) = state.locals.get_mut(dest.index()) {
                entry.status = LIVE;
                entry.bool_value = None;
                entry.aggregate = payload_len.map(|len| vec![UNINIT; len]);
            }
        }
        InstructionKind::EnumFieldStore {
            object,
            field_index,
            value,
            ..
        } => {
            if read_views.contains(object) {
                diag(
                    diagnostics.as_deref_mut(),
                    DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                    format!(
                        "cannot mutate enum payload of read-only iteration view `{}`",
                        local_name(function, *object)
                    ),
                    span,
                );
            }
            check_readable(
                function,
                state,
                *object,
                diagnostics.as_deref_mut(),
                span,
                "enum field store",
            );
            read_operand(
                function,
                state,
                value,
                diagnostics.as_deref_mut(),
                span,
                "enum field store",
            );
            consume_store_value(
                function,
                state,
                value,
                diagnostics.as_deref_mut(),
                span,
                "enum field",
            );
            if let Some(entry) = state.locals.get_mut(object.index())
                && let Some(aggregate) = &mut entry.aggregate
                && let Some(slot) = aggregate.get_mut(*field_index)
            {
                *slot = LIVE;
            }
        }
        InstructionKind::EnumUnpack { object, dests, .. } => {
            // Atomic transfer (P3.07): the shell is consumed exactly
            // like a move source (borrowed shells are rejected), and
            // every destination becomes a fresh live owner. The
            // verifier additionally checks the refined variant and
            // destination types; this pass owns the user-facing
            // move/initialization diagnostics.
            let name = local_name(function, *object);
            let source_meta = function.locals.get(object.index()).cloned();
            let read_view_source = read_views.contains(object);
            let mut borrowed_source = read_view_source;
            if read_view_source {
                diag(
                    diagnostics.as_deref_mut(),
                    DiagnosticCode::USE_AFTER_MOVE,
                    format!("cannot unpack read-only iteration view `{name}` in `match`"),
                    span,
                );
            }
            if let Some(meta) = &source_meta {
                borrowed_source = borrowed_source
                    || meta.is_borrowed
                    || (meta.is_param && meta.param_mode != ParamMode::Take);
                if !read_view_source && meta.is_borrowed {
                    diag(
                        diagnostics.as_deref_mut(),
                        DiagnosticCode::USE_AFTER_MOVE,
                        format!(
                            "cannot unpack borrowed field or array element `{name}` in `match`; partial moves are rejected"
                        ),
                        span,
                    );
                } else if !read_view_source && meta.is_param && meta.param_mode != ParamMode::Take {
                    diag(
                        diagnostics.as_deref_mut(),
                        DiagnosticCode::USE_AFTER_MOVE,
                        format!("cannot unpack borrowed parameter `{name}` in `match`"),
                        span,
                    );
                }
            }
            check_readable(
                function,
                state,
                *object,
                diagnostics.as_deref_mut(),
                span,
                "enum unpack",
            );
            check_whole_aggregate_read(
                function,
                state,
                *object,
                diagnostics.as_deref_mut(),
                span,
                "enum unpack",
            );
            if let Some(entry) = state.locals.get_mut(object.index())
                && !borrowed_source
                && entry.status & LIVE != 0
            {
                entry.status = MOVED;
                entry.aggregate = None;
                entry.bool_value = None;
            }
            for dest in dests {
                if function
                    .locals
                    .get(dest.index())
                    .is_some_and(|entry| entry.param_mode == ParamMode::MutReceiver)
                {
                    diag(
                        diagnostics.as_deref_mut(),
                        DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                        "cannot replace the receiver `self`; assign to a field instead",
                        span,
                    );
                }
                if read_bindings.contains(dest) {
                    diag(
                        diagnostics.as_deref_mut(),
                        DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                        format!(
                            "cannot replace read-only iteration binding `{}`; read loop bindings are assigned only by IterNext",
                            local_name(function, *dest)
                        ),
                        span,
                    );
                }
                set_live(function, state, *dest, None);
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
            if read_views.contains(object) {
                diag(
                    diagnostics.as_deref_mut(),
                    DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                    format!(
                        "cannot mutate field of read-only iteration view `{}`",
                        local_name(function, *object)
                    ),
                    span,
                );
            }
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
            if read_views.contains(object) {
                diag(
                    diagnostics.as_deref_mut(),
                    DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                    format!(
                        "cannot mutate element of read-only iteration view `{}`",
                        local_name(function, *object)
                    ),
                    span,
                );
            }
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
                        // A dynamic index cannot prove which slot was
                        // initialized; only a single-slot array has a
                        // guaranteed slot for every in-bounds index.
                        if *length <= 1 {
                            for slot in aggregate.iter_mut() {
                                *slot |= LIVE;
                            }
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
            // ADR-031: `Child` is sealed and never cloneable,
            // including transitively inside aggregates; a forged
            // clone of such a value would duplicate the single
            // child owner. Mirrors the checker diagnostic.
            if let Operand::Local(source_local) = source
                && let Some(source_ty) = local_type(function, *source_local)
                && type_contains_child(source_ty, structs, enums)
            {
                let source_display = display_type(source_ty, structs, enums);
                diag(
                    diagnostics.as_deref_mut(),
                    DiagnosticCode::TYPE_MISMATCH,
                    format!(
                        "cannot clone a value of type `{source_display}`; \
                         `Child` is never cloneable, even inside \
                         aggregates — move the value to transfer ownership"
                    ),
                    span,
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
        InstructionKind::Convert { dest, operand, .. } => {
            read_operand(
                function,
                state,
                &Operand::Local(*operand),
                diagnostics.as_deref_mut(),
                span,
                "numeric conversion",
            );
            set_live(function, state, *dest, None);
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
        // P3.02 borrow markers are representation only: no state change.
        InstructionKind::Borrow { .. }
        | InstructionKind::BorrowMut { .. }
        | InstructionKind::EndBorrow { .. } => {}
        InstructionKind::IterNext {
            dest,
            root,
            cursor,
            slot,
            found,
            source,
            mode,
        } => {
            read_operand(
                function,
                state,
                &Operand::Local(*root),
                diagnostics.as_deref_mut(),
                span,
                "iteration root",
            );
            read_operand(
                function,
                state,
                &Operand::Local(*cursor),
                diagnostics.as_deref_mut(),
                span,
                "iteration cursor",
            );
            if matches!(source, yom_mir::IterSourceKind::Array { .. }) {
                check_whole_aggregate_read(
                    function,
                    state,
                    *root,
                    diagnostics.as_deref_mut(),
                    span,
                    "iteration root",
                );
            }
            if *mode == yom_mir::IterMode::Take
                && let Some(dest_ty) = local_type(function, *dest)
                && needs_drop_type(dest_ty)
                && !is_copy_type(dest_ty, structs, enums)
                && state
                    .locals
                    .get(dest.index())
                    .is_some_and(|entry| entry.status & LIVE != 0)
            {
                diag(
                    diagnostics.as_deref_mut(),
                    DiagnosticCode::USE_AFTER_MOVE,
                    format!(
                        "take iteration would overwrite live owned value `{}`; move or drop it before reinitializing",
                        local_name(function, *dest)
                    ),
                    span,
                );
            }
            set_live(function, state, *cursor, None);
            set_live(function, state, *found, None);
            // `dest` and `slot` are initialized only on the found-true
            // branch edge; `successor_states` installs them there.
            if let Some(entry) = state.locals.get_mut(dest.index()) {
                *entry = LocalState::uninit();
            }
            if let Some(entry) = state.locals.get_mut(slot.index()) {
                *entry = LocalState::uninit();
            }
        }
        InstructionKind::IterWriteBack {
            value, root, slot, ..
        } => {
            for (local, context) in [
                (*value, "writeback binding"),
                (*root, "writeback root"),
                (*slot, "writeback slot"),
            ] {
                read_operand(
                    function,
                    state,
                    &Operand::Local(local),
                    diagnostics.as_deref_mut(),
                    span,
                    context,
                );
            }
        }
        InstructionKind::Call { dest, target, args } => {
            if matches!(target, CallTarget::BufferPush)
                && let Some(Operand::Local(buffer_local)) = args.first()
                && read_views.contains(buffer_local)
            {
                diag(
                    diagnostics.as_deref_mut(),
                    DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                    format!(
                        "cannot mutate a buffer through read-only iteration view `{}`",
                        local_name(function, *buffer_local)
                    ),
                    span,
                );
            }
            for arg in args {
                read_operand(
                    function,
                    state,
                    arg,
                    diagnostics.as_deref_mut(),
                    span,
                    match target {
                        CallTarget::Function(_)
                        | CallTarget::Env(_)
                        | CallTarget::Foreign(_)
                        | CallTarget::Collection { .. } => "call argument",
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
            // P3.01 call modes: a `take` argument transfers ownership
            // (the caller's local is moved-from afterwards); a `mut`
            // argument through a read-only parameter is rejected.
            // Valid lowering moves take arguments into a temporary
            // first, so this also covers direct hand-written MIR.
            // The trusted `std.env` intrinsics (ADR-029) resolve
            // their modes from the one descriptor table instead of a
            // callee body and then take this identical path:
            // `append`'s `mut` list slot stays live and mutable-
            // checked, its `take` string slot is consumed, and the
            // `count`/`at` reads do neither.
            let call_modes: Option<Vec<ParamMode>> = match target {
                CallTarget::Function(symbol) => param_modes.get(symbol).cloned(),
                CallTarget::Env(op) => Some(op.modes().to_vec()),
                // Native exports only read arguments for the call.
                CallTarget::Foreign(_) => Some(vec![ParamMode::Read; args.len()]),
                CallTarget::Collection {
                    op, copy_a, copy_b, ..
                } => Some(op.modes_with(*copy_a, *copy_b).to_vec()),
                _ => None,
            };
            if let Some(modes) = &call_modes {
                // Duplicate/destination conflicts are validated before
                // any take marking below (review R2.2, mirroring the
                // verifier): one local may not appear twice in a call
                // unless every appearance is a read (receiver
                // included), and the destination may not alias an
                // exclusive argument.
                {
                    let mut seen: HashMap<LocalId, ParamMode> = HashMap::new();
                    for (index, arg) in args.iter().enumerate() {
                        let Some(mode) = modes.get(index).copied() else {
                            continue;
                        };
                        let Operand::Local(local) = arg else {
                            continue;
                        };
                        match seen.get(local).copied() {
                            Some(previous)
                                if previous != ParamMode::Read || mode != ParamMode::Read =>
                            {
                                diag(
                                    diagnostics.as_deref_mut(),
                                    DiagnosticCode::CONFLICTING_BORROW,
                                    format!(
                                        "conflicting arguments for `{}` in one call",
                                        local_name(function, *local)
                                    ),
                                    span,
                                );
                            }
                            Some(_) => {}
                            None => {
                                seen.insert(*local, mode);
                            }
                        }
                        if mode.is_exclusive()
                            && dest.is_some_and(|dest_local| dest_local == *local)
                        {
                            diag(
                                diagnostics.as_deref_mut(),
                                DiagnosticCode::CONFLICTING_BORROW,
                                format!(
                                    "call destination aliases the exclusive argument `{}`",
                                    local_name(function, *local)
                                ),
                                span,
                            );
                        }
                    }
                }
                for (index, arg) in args.iter().enumerate() {
                    let Some(mode) = modes.get(index).copied() else {
                        continue;
                    };
                    let Operand::Local(local) = arg else {
                        if mode != ParamMode::Read {
                            diag(
                                diagnostics.as_deref_mut(),
                                DiagnosticCode::INVALID_CALL,
                                format!("a {:?} argument must be a local binding", mode),
                                span,
                            );
                        }
                        continue;
                    };
                    let Some(meta) = function.locals.get(local.index()).cloned() else {
                        continue;
                    };
                    match mode {
                        ParamMode::Take => {
                            if meta.is_borrowed
                                || (meta.is_param && meta.param_mode != ParamMode::Take)
                            {
                                diag(
                                    diagnostics.as_deref_mut(),
                                    DiagnosticCode::USE_AFTER_MOVE,
                                    format!(
                                        "cannot move out of borrowed value `{}` into a take parameter",
                                        meta.name
                                    ),
                                    span,
                                );
                            } else if let Some(entry) = state.locals.get_mut(local.index()) {
                                entry.status = MOVED;
                                entry.aggregate = None;
                                entry.bool_value = None;
                            }
                        }
                        ParamMode::Mut => {
                            // Shared rules with the verifier (B4):
                            // plain mutable slots only — never a
                            // receiver, read/`take` parameter, borrowed
                            // view, or immutable local.
                            if read_views.contains(local) {
                                diag(
                                    diagnostics.as_deref_mut(),
                                    DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                                    format!(
                                        "cannot use read-only iteration view `{}` as a mut argument",
                                        meta.name
                                    ),
                                    span,
                                );
                            } else if meta.is_param && meta.param_mode == ParamMode::MutReceiver {
                                diag(
                                    diagnostics.as_deref_mut(),
                                    DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                                    format!(
                                        "cannot forward receiver `{}` as a mut argument",
                                        meta.name
                                    ),
                                    span,
                                );
                            } else if meta.is_param && meta.param_mode != ParamMode::Mut {
                                diag(
                                    diagnostics.as_deref_mut(),
                                    DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                                    format!(
                                        "cannot mutably borrow read-only parameter `{}`",
                                        meta.name
                                    ),
                                    span,
                                );
                            } else if meta.is_borrowed && !meta.mutable {
                                diag(
                                    diagnostics.as_deref_mut(),
                                    DiagnosticCode::INVALID_CALL,
                                    format!(
                                        "cannot use borrowed value `{}` as a mut argument",
                                        meta.name
                                    ),
                                    span,
                                );
                            } else if !meta.mutable {
                                diag(
                                    diagnostics.as_deref_mut(),
                                    DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                                    format!(
                                        "cannot mutably borrow immutable binding `{}`",
                                        meta.name
                                    ),
                                    span,
                                );
                            }
                            // The callee may replace this slot
                            // (mirroring the verifier): no known
                            // bool value survives the call, while
                            // the slot stays live.
                            if let Some(entry) = state.locals.get_mut(local.index()) {
                                entry.bool_value = None;
                            }
                        }
                        ParamMode::MutReceiver => {
                            if read_views.contains(local) {
                                diag(
                                    diagnostics.as_deref_mut(),
                                    DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                                    format!(
                                        "cannot call a mutating method on read-only iteration view `{}`",
                                        meta.name
                                    ),
                                    span,
                                );
                            } else if meta.is_param && !meta.param_mode.is_exclusive() {
                                diag(
                                    diagnostics.as_deref_mut(),
                                    DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                                    format!(
                                        "cannot call a mutating method through read-only parameter `{}`",
                                        meta.name
                                    ),
                                    span,
                                );
                            } else if !meta.is_param && !meta.is_borrowed && !meta.mutable {
                                diag(
                                    diagnostics.as_deref_mut(),
                                    DiagnosticCode::IMMUTABLE_ASSIGNMENT,
                                    format!(
                                        "cannot call a mutating method on immutable binding `{}`",
                                        meta.name
                                    ),
                                    span,
                                );
                            }
                            // Contents may be replaced through a
                            // mutable receiver (mirroring the
                            // verifier): clear any known bool value
                            // while preserving live status.
                            if let Some(entry) = state.locals.get_mut(local.index()) {
                                entry.bool_value = None;
                            }
                        }
                        ParamMode::Read => {}
                    }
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
    if meta.is_param && meta.param_mode != ParamMode::Take {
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
    enums: &HashMap<SymbolId, MirEnum>,
    function: &MirFunction,
    read_views: &HashSet<LocalId>,
    state: &mut FuncState,
    terminator: &Terminator,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let _ = (structs, enums);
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
            // Every exclusive (`mut`/receiver) parameter must be live
            // at every normal return (review B3): a drop/move without
            // reinitialization on any joined path would copy a stale
            // handle back to the caller.
            for param in &function.params {
                let exclusive = function
                    .locals
                    .get(param.index())
                    .is_some_and(|entry| entry.param_mode.is_exclusive());
                if !exclusive {
                    continue;
                }
                let live = state
                    .locals
                    .get(param.index())
                    .is_some_and(|entry| entry.status == LIVE);
                if !live {
                    diag(
                        Some(diagnostics),
                        DiagnosticCode::USE_AFTER_MOVE,
                        format!(
                            "parameter `{}` is not live at return; a replacement must reinitialize it",
                            local_name(function, *param)
                        ),
                        span,
                    );
                }
            }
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
                        if needs_drop_type(return_ty)
                            && (meta.is_borrowed
                                || read_views.contains(local)
                                || (meta.is_param && meta.param_mode != ParamMode::Take))
                        {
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
        TerminatorKind::EnumDispatch { object, .. } => {
            read_operand(
                function,
                state,
                object,
                Some(diagnostics),
                span,
                "enum dispatch",
            );
            if let Operand::Local(local) = object {
                check_whole_aggregate_read(
                    function,
                    state,
                    *local,
                    Some(diagnostics),
                    span,
                    "enum dispatch",
                );
            }
        }
        TerminatorKind::Trap { .. } => {}
        TerminatorKind::ContractTrap {
            left,
            right,
            inputs,
            ..
        } => {
            // P3.33: the preserved comparison/input scalars are
            // plain reads on this terminal edge, exactly like a
            // branch condition; they are never consumed or moved.
            read_operand(
                function,
                state,
                left,
                Some(diagnostics),
                span,
                "contract trap left operand",
            );
            read_operand(
                function,
                state,
                right,
                Some(diagnostics),
                span,
                "contract trap right operand",
            );
            for input in inputs {
                read_operand(
                    function,
                    state,
                    &input.operand,
                    Some(diagnostics),
                    span,
                    "contract trap input operand",
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::validate_module;
    use yom_diagnostics::DiagnosticCode;
    use yom_mir::{
        BasicBlock, CallTarget, Instruction, InstructionKind, LocalId, MirFunction, MirLocal,
        MirModule, MirStruct, Operand, ParamMode, Terminator, TerminatorKind,
    };
    use yom_resolve::SymbolId;
    use yom_source::{SourceId, SourceSpan};
    use yom_types::{ConstValue, EnvOp, Layout, Type};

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
            param_mode: ParamMode::Read,
        };
        let module = MirModule {
            enums: Vec::new(),
            structs: vec![MirStruct {
                symbol,
                name: "Holder".to_owned(),
                // A string field makes Holder genuinely non-Copy under
                // computed copyability (ADR-021: stored bits are never
                // trusted), whatever the bit below claimed.
                fields: vec![yom_mir::MirField {
                    name: "text".to_owned(),
                    ty: Type::primitive(yom_types::Primitive::String),
                    offset: 0,
                }],
                copyable: false,
                layout: Layout { size: 8, align: 8 },
                destruction_hook: None,
                collection: None,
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
                destruction_hook_for: None,
                lexical_mut_loops: Vec::new(),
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

    fn mode_module(param_mode: ParamMode, move_source: bool) -> MirModule {
        let span = SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("span");
        let ty = Type::primitive(yom_types::Primitive::String);
        let local = |name: &str, is_param: bool, mode: ParamMode| MirLocal {
            ty,
            name: name.to_owned(),
            span: Some(span),
            mutable: is_param && mode.is_exclusive(),
            is_param,
            is_borrowed: false,
            param_mode: mode,
        };
        let instruction = if move_source {
            Instruction {
                kind: InstructionKind::Move {
                    dest: LocalId::from_index(1),
                    source: LocalId::from_index(0),
                },
                span,
            }
        } else {
            Instruction {
                kind: InstructionKind::Copy {
                    dest: LocalId::from_index(1),
                    source: Operand::Local(LocalId::from_index(0)),
                },
                span,
            }
        };
        MirModule {
            enums: Vec::new(),
            structs: Vec::new(),
            functions: vec![MirFunction {
                symbol: Some(SymbolId::from_index(0)),
                name: "main".to_owned(),
                params: vec![LocalId::from_index(0)],
                locals: vec![
                    local("param", true, param_mode),
                    local("dest", false, ParamMode::Read),
                ],
                blocks: vec![BasicBlock {
                    instructions: vec![instruction],
                    terminator: Terminator {
                        kind: TerminatorKind::Return { value: None },
                        span,
                    },
                    span,
                }],
                return_type: Type::void(),
                span,
                destruction_hook_for: None,
                lexical_mut_loops: Vec::new(),
            }],
            tests: Vec::new(),
        }
    }

    #[test]
    fn moving_a_take_parameter_is_owned_but_borrowed_parameters_are_not() {
        // `take` parameters are owned by the callee and may move out.
        let clean = validate_module(&mode_module(ParamMode::Take, true));
        assert!(clean.is_empty(), "{clean:?}");
        // Read and `mut` parameters are borrowed: moving out is E2001.
        for mode in [ParamMode::Read, ParamMode::Mut] {
            let diagnostics = validate_module(&mode_module(mode, true));
            assert!(
                diagnostics
                    .iter()
                    .any(|diagnostic| diagnostic.code == DiagnosticCode::USE_AFTER_MOVE),
                "{mode:?}: {diagnostics:?}"
            );
        }
    }

    #[test]
    fn take_call_argument_is_consumed_in_the_caller() {
        let span = SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("span");
        let ty = Type::primitive(yom_types::Primitive::String);
        let local = |name: &str, is_param: bool, mode: ParamMode| MirLocal {
            ty,
            name: name.to_owned(),
            span: Some(span),
            mutable: false,
            is_param,
            is_borrowed: false,
            param_mode: mode,
        };
        let block = |instructions: Vec<Instruction>| BasicBlock {
            instructions,
            terminator: Terminator {
                kind: TerminatorKind::Return { value: None },
                span,
            },
            span,
        };
        let instruction = |kind: InstructionKind| Instruction { kind, span };
        let module = MirModule {
            enums: Vec::new(),
            structs: Vec::new(),
            functions: vec![
                MirFunction {
                    symbol: Some(SymbolId::from_index(0)),
                    name: "main".to_owned(),
                    params: Vec::new(),
                    locals: vec![
                        local("owned", false, ParamMode::Read),
                        local("after", false, ParamMode::Read),
                    ],
                    blocks: vec![block(vec![
                        instruction(InstructionKind::MakeString {
                            dest: LocalId::from_index(0),
                            value: "x".to_owned(),
                        }),
                        instruction(InstructionKind::Call {
                            dest: None,
                            target: CallTarget::Function(SymbolId::from_index(1)),
                            args: vec![Operand::Local(LocalId::from_index(0))],
                        }),
                        instruction(InstructionKind::Copy {
                            dest: LocalId::from_index(1),
                            source: Operand::Local(LocalId::from_index(0)),
                        }),
                    ])],
                    return_type: Type::void(),
                    span,
                    destruction_hook_for: None,
                    lexical_mut_loops: Vec::new(),
                },
                MirFunction {
                    symbol: Some(SymbolId::from_index(1)),
                    name: "consume".to_owned(),
                    params: vec![LocalId::from_index(0)],
                    locals: vec![local("message", true, ParamMode::Take)],
                    blocks: vec![block(Vec::new())],
                    return_type: Type::void(),
                    span,
                    destruction_hook_for: None,
                    lexical_mut_loops: Vec::new(),
                },
            ],
            tests: Vec::new(),
        };
        let diagnostics = validate_module(&module);
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == DiagnosticCode::USE_AFTER_MOVE),
            "reading a take-consumed local must be E2001: {diagnostics:?}"
        );
    }

    fn hand_fn(
        name: &str,
        symbol: usize,
        param_mode: ParamMode,
        instructions: Vec<Instruction>,
    ) -> MirFunction {
        let span = SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("span");
        let ty = Type::primitive(yom_types::Primitive::String);
        let local = |name: &str, is_param: bool, mode: ParamMode, mutable: bool| MirLocal {
            ty,
            name: name.to_owned(),
            span: Some(span),
            mutable,
            is_param,
            is_borrowed: false,
            param_mode: mode,
        };
        MirFunction {
            symbol: Some(SymbolId::from_index(symbol)),
            name: name.to_owned(),
            params: vec![LocalId::from_index(0)],
            locals: vec![
                local("param", true, param_mode, param_mode.is_exclusive()),
                local("temp", false, ParamMode::Read, true),
            ],
            blocks: vec![BasicBlock {
                instructions,
                terminator: Terminator {
                    kind: TerminatorKind::Return { value: None },
                    span,
                },
                span,
            }],
            return_type: Type::void(),
            span,
            destruction_hook_for: None,
            lexical_mut_loops: Vec::new(),
        }
    }

    fn inst(kind: InstructionKind) -> Instruction {
        Instruction {
            kind,
            span: SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("span"),
        }
    }

    #[test]
    fn mut_parameter_must_be_live_at_return() {
        // Drop without reinitialization: rejected (stale copy-back).
        let dead = MirModule {
            enums: Vec::new(),
            structs: Vec::new(),
            functions: vec![hand_fn(
                "f",
                0,
                ParamMode::Mut,
                vec![inst(InstructionKind::Drop {
                    local: LocalId::from_index(0),
                })],
            )],
            tests: Vec::new(),
        };
        let diagnostics = validate_module(&dead);
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::USE_AFTER_MOVE
                    && diagnostic.message.contains("not live at return")
            }),
            "{diagnostics:?}"
        );
        // Drop plus reinitialization is a replacement: accepted.
        let replaced = MirModule {
            enums: Vec::new(),
            structs: Vec::new(),
            functions: vec![hand_fn(
                "f",
                0,
                ParamMode::Mut,
                vec![
                    inst(InstructionKind::MakeString {
                        dest: LocalId::from_index(1),
                        value: "new".to_owned(),
                    }),
                    inst(InstructionKind::Drop {
                        local: LocalId::from_index(0),
                    }),
                    inst(InstructionKind::Move {
                        dest: LocalId::from_index(0),
                        source: LocalId::from_index(1),
                    }),
                ],
            )],
            tests: Vec::new(),
        };
        let diagnostics = validate_module(&replaced);
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }

    #[test]
    fn receiver_replacement_is_rejected_in_ownership() {
        let module = MirModule {
            enums: Vec::new(),
            structs: Vec::new(),
            functions: vec![hand_fn(
                "m",
                0,
                ParamMode::MutReceiver,
                vec![
                    inst(InstructionKind::MakeString {
                        dest: LocalId::from_index(1),
                        value: "new".to_owned(),
                    }),
                    inst(InstructionKind::Move {
                        dest: LocalId::from_index(0),
                        source: LocalId::from_index(1),
                    }),
                ],
            )],
            tests: Vec::new(),
        };
        let diagnostics = validate_module(&module);
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::IMMUTABLE_ASSIGNMENT
                    && diagnostic.message.contains("cannot replace")
            }),
            "{diagnostics:?}"
        );
    }

    #[test]
    fn duplicate_call_arguments_and_dest_aliases_are_rejected() {
        let span = SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("span");
        let ty = Type::primitive(yom_types::Primitive::String);
        let local = |name: &str, is_param: bool, mode: ParamMode, mutable: bool| MirLocal {
            ty,
            name: name.to_owned(),
            span: Some(span),
            mutable,
            is_param,
            is_borrowed: false,
            param_mode: mode,
        };
        let module_for = |modes: &[ParamMode], dest: Option<LocalId>| {
            let callee_params: Vec<LocalId> = (0..modes.len()).map(LocalId::from_index).collect();
            let callee_locals: Vec<MirLocal> = modes
                .iter()
                .map(|mode| local("arg", true, *mode, mode.is_exclusive()))
                .collect();
            let args: Vec<Operand> = modes
                .iter()
                .map(|_| Operand::Local(LocalId::from_index(0)))
                .collect();
            MirModule {
                enums: Vec::new(),
                structs: Vec::new(),
                functions: vec![
                    MirFunction {
                        symbol: Some(SymbolId::from_index(0)),
                        name: "main".to_owned(),
                        params: Vec::new(),
                        locals: vec![
                            local("owned", false, ParamMode::Read, true),
                            local("flag", false, ParamMode::Read, true),
                        ],
                        blocks: vec![BasicBlock {
                            instructions: vec![
                                inst(InstructionKind::MakeString {
                                    dest: LocalId::from_index(0),
                                    value: "x".to_owned(),
                                }),
                                inst(InstructionKind::Call {
                                    dest,
                                    target: CallTarget::Function(SymbolId::from_index(1)),
                                    args,
                                }),
                            ],
                            terminator: Terminator {
                                kind: TerminatorKind::Return { value: None },
                                span,
                            },
                            span,
                        }],
                        return_type: Type::void(),
                        span,
                        destruction_hook_for: None,
                        lexical_mut_loops: Vec::new(),
                    },
                    MirFunction {
                        symbol: Some(SymbolId::from_index(1)),
                        name: "callee".to_owned(),
                        params: callee_params,
                        locals: callee_locals,
                        blocks: vec![BasicBlock {
                            instructions: Vec::new(),
                            terminator: Terminator {
                                kind: TerminatorKind::Return { value: None },
                                span,
                            },
                            span,
                        }],
                        return_type: Type::void(),
                        span,
                        destruction_hook_for: None,
                        lexical_mut_loops: Vec::new(),
                    },
                ],
                tests: Vec::new(),
            }
        };
        for modes in [
            vec![ParamMode::Take, ParamMode::Take],
            vec![ParamMode::Take, ParamMode::Read],
            vec![ParamMode::Read, ParamMode::Take],
            vec![ParamMode::Mut, ParamMode::Mut],
            vec![ParamMode::Mut, ParamMode::Read],
            vec![ParamMode::Read, ParamMode::Mut],
            vec![ParamMode::MutReceiver, ParamMode::Read],
            vec![ParamMode::Read, ParamMode::Take],
        ] {
            let diagnostics = validate_module(&module_for(&modes, None));
            assert!(
                diagnostics.iter().any(|diagnostic| {
                    diagnostic.code == DiagnosticCode::CONFLICTING_BORROW
                        && diagnostic.message.contains("conflicting arguments")
                }),
                "{modes:?}: {diagnostics:?}"
            );
        }
        // Duplicate reads are fine.
        let clean = validate_module(&module_for(&[ParamMode::Read, ParamMode::Read], None));
        assert!(
            !clean
                .iter()
                .any(|diagnostic| diagnostic.code == DiagnosticCode::CONFLICTING_BORROW),
            "{clean:?}"
        );
        // Destination aliasing an exclusive argument is rejected.
        let aliased = validate_module(&module_for(&[ParamMode::Mut], Some(LocalId::from_index(0))));
        assert!(
            aliased.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::CONFLICTING_BORROW
                    && diagnostic.message.contains("aliases")
            }),
            "{aliased:?}"
        );
    }

    #[test]
    fn duplicate_drop_is_rejected_in_ownership() {
        let module = MirModule {
            enums: Vec::new(),
            structs: Vec::new(),
            functions: vec![hand_fn(
                "f",
                0,
                ParamMode::Mut,
                vec![
                    inst(InstructionKind::Drop {
                        local: LocalId::from_index(0),
                    }),
                    inst(InstructionKind::Drop {
                        local: LocalId::from_index(0),
                    }),
                ],
            )],
            tests: Vec::new(),
        };
        let diagnostics = validate_module(&module);
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::USE_AFTER_MOVE
                    && diagnostic
                        .message
                        .contains("drop of moved or uninitialized")
            }),
            "{diagnostics:?}"
        );
    }

    #[test]
    fn mut_arguments_through_invalid_operands_are_rejected_in_ownership() {
        let call = inst(InstructionKind::Call {
            dest: None,
            target: CallTarget::Function(SymbolId::from_index(1)),
            args: vec![Operand::Local(LocalId::from_index(0))],
        });
        let callee = || hand_fn("m", 1, ParamMode::Mut, Vec::new());
        let module_with = |caller: MirFunction| MirModule {
            enums: Vec::new(),
            structs: Vec::new(),
            functions: vec![caller, callee()],
            tests: Vec::new(),
        };
        // Through a read parameter.
        let read_caller = hand_fn("main", 0, ParamMode::Read, vec![call.clone()]);
        let diagnostics = validate_module(&module_with(read_caller));
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::IMMUTABLE_ASSIGNMENT
                    && diagnostic.message.contains("read-only parameter")
            }),
            "{diagnostics:?}"
        );
        // Through an immutable plain local.
        let mut immutable = hand_fn(
            "main",
            0,
            ParamMode::Read,
            vec![
                inst(InstructionKind::MakeString {
                    dest: LocalId::from_index(0),
                    value: "x".to_owned(),
                }),
                call.clone(),
            ],
        );
        immutable.params = Vec::new();
        immutable.locals[0].is_param = false;
        immutable.locals[0].mutable = false;
        let diagnostics = validate_module(&module_with(immutable));
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::IMMUTABLE_ASSIGNMENT
                    && diagnostic.message.contains("immutable binding")
            }),
            "{diagnostics:?}"
        );
        // Through a borrowed temporary.
        let mut borrowed = hand_fn("main", 0, ParamMode::Read, vec![call.clone()]);
        borrowed.params = Vec::new();
        borrowed.locals[0].is_param = false;
        borrowed.locals[0].is_borrowed = true;
        let diagnostics = validate_module(&module_with(borrowed));
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::INVALID_CALL
                    && diagnostic.message.contains("borrowed value")
            }),
            "{diagnostics:?}"
        );
        // Forwarding a receiver as an ordinary `mut` argument.
        let receiver = hand_fn("main", 0, ParamMode::MutReceiver, vec![call]);
        let diagnostics = validate_module(&module_with(receiver));
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::IMMUTABLE_ASSIGNMENT
                    && diagnostic.message.contains("forward receiver")
            }),
            "{diagnostics:?}"
        );
    }

    #[test]
    fn inconsistent_mutable_metadata_is_rejected_in_ownership() {
        let mut function = hand_fn("f", 0, ParamMode::Mut, Vec::new());
        function.locals[0].mutable = false;
        let module = MirModule {
            enums: Vec::new(),
            structs: Vec::new(),
            functions: vec![function],
            tests: Vec::new(),
        };
        let diagnostics = validate_module(&module);
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::INVALID_MIR
                    && diagnostic.message.contains("inconsistent mode metadata")
            }),
            "{diagnostics:?}"
        );
    }

    fn env_test_local(
        ty: Type,
        name: &str,
        mutable: bool,
        is_param: bool,
        param_mode: ParamMode,
        is_borrowed: bool,
    ) -> MirLocal {
        let span = SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("valid span");
        MirLocal {
            ty,
            name: name.to_owned(),
            span: Some(span),
            mutable,
            is_param,
            is_borrowed,
            param_mode,
        }
    }

    fn env_main_module(
        params: Vec<LocalId>,
        locals: Vec<MirLocal>,
        instructions: Vec<Instruction>,
    ) -> MirModule {
        let span = SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("valid span");
        MirModule {
            enums: Vec::new(),
            structs: Vec::new(),
            functions: vec![MirFunction {
                symbol: Some(SymbolId::from_index(0)),
                name: "main".to_owned(),
                params,
                locals,
                blocks: vec![BasicBlock {
                    instructions,
                    terminator: Terminator {
                        kind: TerminatorKind::Return { value: None },
                        span,
                    },
                    span,
                }],
                return_type: Type::void(),
                span,
                destruction_hook_for: None,
                lexical_mut_loops: Vec::new(),
            }],
            tests: Vec::new(),
        }
    }

    fn env_call(op: EnvOp, dest: Option<usize>, args: Vec<Operand>) -> Instruction {
        inst(InstructionKind::Call {
            dest: dest.map(LocalId::from_index),
            target: CallTarget::Env(op),
            args,
        })
    }

    fn env_local(index: usize) -> Operand {
        Operand::Local(LocalId::from_index(index))
    }

    #[test]
    fn env_append_consumes_the_take_value_but_not_the_mut_list() {
        let string_ty = Type::primitive(yom_types::Primitive::String);
        // 0 `args`, 1 `value`, 2 `count`, 3 `after`.
        let locals = vec![
            env_test_local(Type::Arguments, "args", true, false, ParamMode::Read, false),
            env_test_local(string_ty, "value", false, false, ParamMode::Read, false),
            env_test_local(Type::int(), "count", false, false, ParamMode::Read, false),
            env_test_local(string_ty, "after", false, false, ParamMode::Read, false),
        ];
        let build = |use_value_after: bool| {
            let mut instructions = vec![
                env_call(EnvOp::EmptyArgs, Some(0), Vec::new()),
                inst(InstructionKind::MakeString {
                    dest: LocalId::from_index(1),
                    value: "x".to_owned(),
                }),
                inst(InstructionKind::BorrowMut {
                    arg_index: 0,
                    local: LocalId::from_index(0),
                }),
                env_call(EnvOp::Append, None, vec![env_local(0), env_local(1)]),
                inst(InstructionKind::EndBorrow {
                    arg_index: 0,
                    local: LocalId::from_index(0),
                }),
                // The list is still live and readable after the
                // `mut`/`take` call.
                env_call(EnvOp::Count, Some(2), vec![env_local(0)]),
            ];
            if use_value_after {
                instructions.push(inst(InstructionKind::Copy {
                    dest: LocalId::from_index(3),
                    source: env_local(1),
                }));
            }
            env_main_module(Vec::new(), locals.clone(), instructions)
        };
        // Clean: no diagnostic at all once the taken value is not
        // read again.
        let clean = validate_module(&build(false));
        assert!(clean.is_empty(), "{clean:?}");
        // Reading the taken string afterwards is E2001 in the
        // ordinary take-transfer wording.
        let diagnostics = validate_module(&build(true));
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::USE_AFTER_MOVE
                    && diagnostic.message.contains("`value`")
                    && diagnostic.message.contains("in copy")
            }),
            "{diagnostics:?}"
        );
    }

    #[test]
    fn env_call_mode_violations_are_rejected_in_ownership() {
        let string_ty = Type::primitive(yom_types::Primitive::String);
        let args_local = |mutable: bool, is_param: bool, mode: ParamMode| {
            env_test_local(Type::Arguments, "args", mutable, is_param, mode, false)
        };
        let value_local = |is_borrowed: bool| {
            env_test_local(
                string_ty,
                "value",
                false,
                false,
                ParamMode::Read,
                is_borrowed,
            )
        };
        // Through an immutable plain binding: E2004 wording.
        let immutable = validate_module(&env_main_module(
            Vec::new(),
            vec![
                args_local(false, false, ParamMode::Read),
                value_local(false),
            ],
            vec![
                env_call(EnvOp::EmptyArgs, Some(0), Vec::new()),
                inst(InstructionKind::MakeString {
                    dest: LocalId::from_index(1),
                    value: "x".to_owned(),
                }),
                env_call(EnvOp::Append, None, vec![env_local(0), env_local(1)]),
            ],
        ));
        assert!(
            immutable.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::IMMUTABLE_ASSIGNMENT
                    && diagnostic
                        .message
                        .contains("cannot mutably borrow immutable binding")
            }),
            "{immutable:?}"
        );
        // Through a read parameter: also E2004 wording.
        let read_param = validate_module(&env_main_module(
            vec![LocalId::from_index(0)],
            vec![args_local(false, true, ParamMode::Read), value_local(false)],
            vec![
                inst(InstructionKind::MakeString {
                    dest: LocalId::from_index(1),
                    value: "x".to_owned(),
                }),
                env_call(EnvOp::Append, None, vec![env_local(0), env_local(1)]),
            ],
        ));
        assert!(
            read_param.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::IMMUTABLE_ASSIGNMENT
                    && diagnostic
                        .message
                        .contains("cannot mutably borrow read-only parameter")
            }),
            "{read_param:?}"
        );
        // A borrowed view as the `take` value: E2001 take wording.
        let borrowed_take = validate_module(&env_main_module(
            Vec::new(),
            vec![args_local(true, false, ParamMode::Read), value_local(true)],
            vec![
                env_call(EnvOp::EmptyArgs, Some(0), Vec::new()),
                inst(InstructionKind::MakeString {
                    dest: LocalId::from_index(1),
                    value: "x".to_owned(),
                }),
                env_call(EnvOp::Append, None, vec![env_local(0), env_local(1)]),
            ],
        ));
        assert!(
            borrowed_take.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::USE_AFTER_MOVE
                    && diagnostic.message.contains("into a take parameter")
            }),
            "{borrowed_take:?}"
        );
        // A non-local `mut` operand.
        let nonlocal = validate_module(&env_main_module(
            Vec::new(),
            vec![args_local(true, false, ParamMode::Read), value_local(false)],
            vec![
                inst(InstructionKind::MakeString {
                    dest: LocalId::from_index(1),
                    value: "x".to_owned(),
                }),
                env_call(
                    EnvOp::Append,
                    None,
                    vec![Operand::Const(ConstValue::Int(0)), env_local(1)],
                ),
            ],
        ));
        assert!(
            nonlocal.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::INVALID_CALL
                    && diagnostic.message.contains("must be a local binding")
            }),
            "{nonlocal:?}"
        );
        // One local in both exclusive slots of one call.
        let duplicate = validate_module(&env_main_module(
            Vec::new(),
            vec![args_local(true, false, ParamMode::Read), value_local(false)],
            vec![
                env_call(EnvOp::EmptyArgs, Some(0), Vec::new()),
                env_call(EnvOp::Append, None, vec![env_local(0), env_local(0)]),
            ],
        ));
        assert!(
            duplicate.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::CONFLICTING_BORROW
                    && diagnostic
                        .message
                        .contains("conflicting arguments for `args`")
            }),
            "{duplicate:?}"
        );
    }

    #[test]
    fn json_value_is_move_only_cloneable_and_read_borrowed_by_json_ops() {
        let string_ty = Type::primitive(yom_types::Primitive::String);
        // 0 `text`, 1 `value`, 2 `snapshot`, 3 `moved`, 4 `flag`,
        // 5 `after`.
        let locals = vec![
            env_test_local(string_ty, "text", false, false, ParamMode::Read, false),
            env_test_local(
                Type::JsonValue,
                "value",
                false,
                false,
                ParamMode::Read,
                false,
            ),
            env_test_local(
                Type::JsonValue,
                "snapshot",
                false,
                false,
                ParamMode::Read,
                false,
            ),
            env_test_local(
                Type::JsonValue,
                "moved",
                false,
                false,
                ParamMode::Read,
                false,
            ),
            env_test_local(Type::bool(), "flag", false, false, ParamMode::Read, false),
            env_test_local(
                Type::JsonValue,
                "after",
                false,
                false,
                ParamMode::Read,
                false,
            ),
        ];
        let build = |tail: InstructionKind| {
            env_main_module(
                Vec::new(),
                locals.clone(),
                vec![
                    inst(InstructionKind::MakeString {
                        dest: LocalId::from_index(0),
                        value: "{}".to_owned(),
                    }),
                    env_call(EnvOp::JsonParse, Some(1), vec![env_local(0)]),
                    inst(tail),
                ],
            )
        };

        // Clean: explicit clone deep-copies (source stays live), a
        // move transfers the single owner, and the all-read JSON
        // operations neither consume nor mutably borrow it.
        let clean = validate_module(&env_main_module(
            Vec::new(),
            locals.clone(),
            vec![
                inst(InstructionKind::MakeString {
                    dest: LocalId::from_index(0),
                    value: "{}".to_owned(),
                }),
                env_call(EnvOp::JsonParse, Some(1), vec![env_local(0)]),
                inst(InstructionKind::Clone {
                    dest: LocalId::from_index(2),
                    source: env_local(1),
                }),
                inst(InstructionKind::Move {
                    dest: LocalId::from_index(3),
                    source: LocalId::from_index(1),
                }),
                env_call(EnvOp::JsonIsNull, Some(4), vec![env_local(3)]),
                inst(InstructionKind::Drop {
                    local: LocalId::from_index(3),
                }),
            ],
        ));
        assert!(clean.is_empty(), "{clean:?}");

        // A second drop of the same owner is rejected: the single
        // drop releases the value exactly once.
        let double_drop = validate_module(&env_main_module(
            Vec::new(),
            locals.clone(),
            vec![
                inst(InstructionKind::MakeString {
                    dest: LocalId::from_index(0),
                    value: "{}".to_owned(),
                }),
                env_call(EnvOp::JsonParse, Some(1), vec![env_local(0)]),
                inst(InstructionKind::Drop {
                    local: LocalId::from_index(1),
                }),
                inst(InstructionKind::Drop {
                    local: LocalId::from_index(1),
                }),
            ],
        ));
        assert!(
            double_drop.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::USE_AFTER_MOVE
                    && diagnostic
                        .message
                        .contains("drop of moved or uninitialized value `value`")
            }),
            "{double_drop:?}"
        );

        // Implicit copy of the non-Copy owner is rejected.
        let copied = validate_module(&build(InstructionKind::Copy {
            dest: LocalId::from_index(5),
            source: env_local(1),
        }));
        assert!(
            copied.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::IMPLICIT_COPY
                    && diagnostic.message.contains("`JsonValue`")
                    && diagnostic.message.contains("use `clone(...)`")
            }),
            "{copied:?}"
        );

        // Reading the moved-from owner afterwards is use-after-move.
        let moved_use = validate_module(&env_main_module(
            Vec::new(),
            locals.clone(),
            vec![
                inst(InstructionKind::MakeString {
                    dest: LocalId::from_index(0),
                    value: "{}".to_owned(),
                }),
                env_call(EnvOp::JsonParse, Some(1), vec![env_local(0)]),
                inst(InstructionKind::Move {
                    dest: LocalId::from_index(3),
                    source: LocalId::from_index(1),
                }),
                env_call(EnvOp::JsonIsNull, Some(4), vec![env_local(1)]),
            ],
        ));
        assert!(
            moved_use.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::USE_AFTER_MOVE
                    && diagnostic.message.contains("use of moved value `value`")
            }),
            "{moved_use:?}"
        );
    }

    #[test]
    fn child_is_move_only_never_cloneable_and_mut_borrowed_by_pump() {
        let string_ty = Type::primitive(yom_types::Primitive::String);
        let buffer_ty = Type::primitive(yom_types::Primitive::Buffer);
        // 0 `executable`, 1 `args`, 2 `child`, 3 `input`,
        // 4 `accepted`, 5 `chunk`, 6 `flag`, 7 `moved`, 8 `after`.
        let locals = vec![
            env_test_local(
                string_ty,
                "executable",
                false,
                false,
                ParamMode::Read,
                false,
            ),
            env_test_local(
                Type::Arguments,
                "args",
                false,
                false,
                ParamMode::Read,
                false,
            ),
            env_test_local(Type::Child, "child", true, false, ParamMode::Read, false),
            env_test_local(buffer_ty, "input", false, false, ParamMode::Read, false),
            env_test_local(
                Type::int(),
                "accepted",
                false,
                false,
                ParamMode::Read,
                false,
            ),
            env_test_local(buffer_ty, "chunk", false, false, ParamMode::Read, false),
            env_test_local(Type::bool(), "flag", false, false, ParamMode::Read, false),
            env_test_local(Type::Child, "moved", false, false, ParamMode::Read, false),
            env_test_local(Type::Child, "after", false, false, ParamMode::Read, false),
        ];
        let spawn_prefix = || {
            vec![
                inst(InstructionKind::MakeString {
                    dest: LocalId::from_index(0),
                    value: "tool".to_owned(),
                }),
                env_call(EnvOp::EmptyArgs, Some(1), Vec::new()),
                inst(InstructionKind::Call {
                    dest: Some(LocalId::from_index(3)),
                    target: CallTarget::BufferNew,
                    args: Vec::new(),
                }),
                env_call(
                    EnvOp::ProcessSpawn,
                    Some(2),
                    vec![env_local(0), env_local(1)],
                ),
            ]
        };

        // Clean: the mutating pump borrows `child` without
        // consuming it, the read queries borrow it, a move
        // transfers the single owner, and one drop releases it.
        let mut clean_instructions = spawn_prefix();
        clean_instructions.extend([
            inst(InstructionKind::BorrowMut {
                arg_index: 0,
                local: LocalId::from_index(2),
            }),
            env_call(
                EnvOp::ProcessPump,
                Some(4),
                vec![
                    env_local(2),
                    env_local(3),
                    Operand::Const(ConstValue::Int(0)),
                    Operand::Const(ConstValue::Int(-1)),
                ],
            ),
            inst(InstructionKind::EndBorrow {
                arg_index: 0,
                local: LocalId::from_index(2),
            }),
            env_call(EnvOp::ProcessStdoutChunk, Some(5), vec![env_local(2)]),
            env_call(EnvOp::ProcessExited, Some(6), vec![env_local(2)]),
            inst(InstructionKind::Move {
                dest: LocalId::from_index(7),
                source: LocalId::from_index(2),
            }),
            inst(InstructionKind::Drop {
                local: LocalId::from_index(7),
            }),
        ]);
        let clean = validate_module(&env_main_module(
            Vec::new(),
            locals.clone(),
            clean_instructions,
        ));
        assert!(clean.is_empty(), "{clean:?}");

        // ADR-031: an explicit clone of a `Child` is rejected —
        // unlike `JsonValue`/`ProcessOutput`, never cloneable.
        let mut clone_instructions = spawn_prefix();
        clone_instructions.push(inst(InstructionKind::Clone {
            dest: LocalId::from_index(8),
            source: env_local(2),
        }));
        let cloned = validate_module(&env_main_module(
            Vec::new(),
            locals.clone(),
            clone_instructions,
        ));
        assert!(
            cloned.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::TYPE_MISMATCH
                    && diagnostic.message.contains("cannot clone")
                    && diagnostic.message.contains("`Child`")
            }),
            "{cloned:?}"
        );

        // An implicit copy is rejected too, without suggesting
        // `clone(...)` as the remedy.
        let mut copy_instructions = spawn_prefix();
        copy_instructions.push(inst(InstructionKind::Copy {
            dest: LocalId::from_index(8),
            source: env_local(2),
        }));
        let copied = validate_module(&env_main_module(
            Vec::new(),
            locals.clone(),
            copy_instructions,
        ));
        assert!(
            copied.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::IMPLICIT_COPY
                    && diagnostic.message.contains("`Child`")
                    && !diagnostic.message.contains("use `clone(...)`")
            }),
            "{copied:?}"
        );

        // Reading the moved-from owner afterwards is use-after-move.
        let mut moved_instructions = spawn_prefix();
        moved_instructions.extend([
            inst(InstructionKind::Move {
                dest: LocalId::from_index(7),
                source: LocalId::from_index(2),
            }),
            env_call(EnvOp::ProcessExited, Some(6), vec![env_local(2)]),
        ]);
        let moved_use = validate_module(&env_main_module(
            Vec::new(),
            locals.clone(),
            moved_instructions,
        ));
        assert!(
            moved_use.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::USE_AFTER_MOVE
                    && diagnostic.message.contains("use of moved value `child`")
            }),
            "{moved_use:?}"
        );

        // A second drop of the same owner is rejected: the single
        // drop releases the child exactly once.
        let mut double_instructions = spawn_prefix();
        double_instructions.extend([
            inst(InstructionKind::Drop {
                local: LocalId::from_index(2),
            }),
            inst(InstructionKind::Drop {
                local: LocalId::from_index(2),
            }),
        ]);
        let double_drop = validate_module(&env_main_module(
            Vec::new(),
            locals.clone(),
            double_instructions,
        ));
        assert!(
            double_drop.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::USE_AFTER_MOVE
                    && diagnostic
                        .message
                        .contains("drop of moved or uninitialized value `child`")
            }),
            "{double_drop:?}"
        );
    }

    #[test]
    fn child_inside_a_struct_is_never_cloneable_in_ownership() {
        // Transitive containment is computed from the declaration,
        // never from the stored `copyable` bit: even a forged
        // `copyable: true` Holder cannot hide its `Child` field
        // from the clone check (ADR-031).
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
            param_mode: ParamMode::Read,
        };
        let module = MirModule {
            enums: Vec::new(),
            structs: vec![MirStruct {
                symbol,
                name: "Holder".to_owned(),
                fields: vec![yom_mir::MirField {
                    name: "child".to_owned(),
                    ty: Type::Child,
                    offset: 0,
                }],
                copyable: true,
                layout: Layout { size: 8, align: 8 },
                destruction_hook: None,
                collection: None,
            }],
            functions: vec![MirFunction {
                symbol: Some(symbol),
                name: "main".to_owned(),
                params: Vec::new(),
                locals: vec![local("source"), local("dest")],
                blocks: vec![BasicBlock {
                    instructions: vec![Instruction {
                        kind: InstructionKind::Clone {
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
                destruction_hook_for: None,
                lexical_mut_loops: Vec::new(),
            }],
            tests: Vec::new(),
        };
        let diagnostics = validate_module(&module);
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.code == DiagnosticCode::TYPE_MISMATCH
                    && diagnostic.message.contains("cannot clone")
                    && diagnostic.message.contains("`Holder`")
                    && diagnostic.message.contains("`Child`")
            }),
            "{diagnostics:?}"
        );
    }
}
