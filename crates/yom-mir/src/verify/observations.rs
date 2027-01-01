//! Length-observation capture and outcome-guard obligations
//! (ADR-045, F05-04A), bound independently of candidate MIR.
//!
//! The trusted rows are projected from the checked HIR module
//! before MIR lowering (see [`ObservationFacts::from_hir_module`]):
//! for every `old(buffer_len(place))` / `old(string_len(place))`
//! capture, the owning function, the `old(...)` and call spans, the
//! resolved length target, and the entry place as a parameter
//! position plus a field-index path; and for every guarded
//! `ensures` clause whose predicate contains a length observation,
//! the owning function, clause span, `Result` specialization and
//! the `Ok`/`Err` variant indices with the selected tag. The
//! verifier then checks the candidate MIR against those rows by
//! structure, never by local name or span alone:
//!
//! * a capture must be present exactly once as a call to the
//!   expected length target whose single argument traces, through
//!   dominating `Copy`/`Move`/`FieldLoad` definitions only, to the
//!   expected parameter and field path, followed by a copy of the
//!   call result into the capture local at the `old(...)` span;
//!   that local must be initialized before every use, dominate
//!   every use, and be used at least once;
//! * a guard must be present exactly once as an `EnumDispatch` at
//!   the clause span on the function's actual result local (the
//!   local every `Return` returns), over the expected `Result`
//!   specialization, whose selected-variant edge reaches the
//!   clause's postcondition trap while the other edge cannot.
//!
//! Removing or bypassing a capture, substituting its source,
//! bypassing or inverting a guard, or retagging its edges is
//! therefore `E9000` invalid MIR even when the mutated module is
//! otherwise structurally well-formed. Rows are keyed by resolved
//! function symbol and source spans from the trusted HIR; a
//! missing, duplicate or redirected obligation fails closed.

use std::collections::{HashMap, HashSet};

use yom_hir::{CallTarget, ContractKind, HirExpr, HirExprKind, HirModule, HirResultTag};
use yom_resolve::SymbolId;
use yom_source::SourceSpan;
use yom_types::Type;

use crate::ir::{
    InstructionKind, LocalId, MirFunction, MirModule, Operand, TerminatorKind, TrapKind,
};

use super::{Verifier, terminator_successors};

/// One trusted `old(length(place))` capture obligation.
#[derive(Clone, Debug, PartialEq, Eq)]
struct CaptureRow {
    function: SymbolId,
    old_span: SourceSpan,
    call_span: SourceSpan,
    target: CallTarget,
    param_index: usize,
    fields: Vec<(SymbolId, usize)>,
}

/// One trusted guarded-clause obligation for a clause whose
/// predicate contains a length observation.
#[derive(Clone, Debug, PartialEq, Eq)]
struct GuardRow {
    function: SymbolId,
    clause_span: SourceSpan,
    enum_symbol: SymbolId,
    ok_variant: usize,
    err_variant: usize,
    selected: HirResultTag,
}

/// Trusted length-observation obligations for one module, projected
/// from checked HIR before MIR lowering and relocated with it.
/// Conflicting rows for the same capture or guard mark the whole
/// fact set invalid, which verification rejects before inspecting
/// candidate MIR (the same fail-closed rule as the signature and
/// aggregate facts).
#[derive(Clone, Debug, Default)]
pub struct ObservationFacts {
    captures: Vec<CaptureRow>,
    guards: Vec<GuardRow>,
    pub(super) invalid: bool,
}

impl ObservationFacts {
    /// Projects capture and guard obligations from a checked HIR
    /// module. Only `old(...)` captures whose inner call is a
    /// resolved `buffer_len`/`string_len` target and guarded
    /// clauses whose predicates contain such a call produce rows;
    /// every other clause keeps its existing structural checks.
    /// A length capture whose place is not a plain parameter or
    /// field path cannot occur in checked HIR (the checker reports
    /// it `E2019`); projecting one here marks the facts invalid
    /// instead of silently dropping the obligation.
    pub fn from_hir_module(module: &HirModule) -> Self {
        let mut facts = Self::default();
        for function in &module.functions {
            let param_symbols: Vec<SymbolId> =
                function.params.iter().map(|param| param.symbol).collect();
            for clause in &function.contracts {
                if clause.kind == ContractKind::Ensures {
                    collect_captures(&clause.expr, function.symbol, &param_symbols, &mut facts);
                }
                if let Some(selector) = clause.selector
                    && clause.kind == ContractKind::Ensures
                    && contains_length_observation(&clause.expr)
                {
                    let variants = module
                        .enums
                        .iter()
                        .find(|enumeration| enumeration.symbol == selector.enum_symbol)
                        .map(|enumeration| {
                            (
                                enumeration
                                    .variants
                                    .iter()
                                    .position(|variant| variant.name == "Ok"),
                                enumeration
                                    .variants
                                    .iter()
                                    .position(|variant| variant.name == "Err"),
                            )
                        });
                    match variants {
                        Some((Some(ok_variant), Some(err_variant))) => {
                            facts.push_guard(GuardRow {
                                function: function.symbol,
                                clause_span: clause.span,
                                enum_symbol: selector.enum_symbol,
                                ok_variant,
                                err_variant,
                                selected: selector.tag,
                            });
                        }
                        _ => facts.invalid = true,
                    }
                }
            }
        }
        facts
    }

    fn push_capture(&mut self, row: CaptureRow) {
        if let Some(existing) = self
            .captures
            .iter()
            .find(|existing| existing.function == row.function && existing.old_span == row.old_span)
        {
            self.invalid |= *existing != row;
            return;
        }
        self.captures.push(row);
    }

    fn push_guard(&mut self, row: GuardRow) {
        if let Some(existing) = self
            .guards
            .iter()
            .find(|existing| {
                existing.function == row.function && existing.clause_span == row.clause_span
            })
        {
            self.invalid |= *existing != row;
            return;
        }
        self.guards.push(row);
    }

    pub(super) fn is_empty(&self) -> bool {
        self.captures.is_empty() && self.guards.is_empty()
    }

    pub(super) fn verify(&self, module: &MirModule, verifier: &mut Verifier) {
        if self.is_empty() {
            return;
        }
        // As in the signature facts, a duplicated definition is
        // recorded permanently instead of resolving to either copy.
        let mut definitions: HashMap<SymbolId, Option<&MirFunction>> = HashMap::new();
        for function in &module.functions {
            if let Some(symbol) = function.symbol {
                definitions
                    .entry(symbol)
                    .and_modify(|entry| *entry = None)
                    .or_insert(Some(function));
            }
        }
        for row in &self.captures {
            match definitions.get(&row.function) {
                Some(Some(function)) => verify_capture(function, row, verifier),
                _ => verifier.error(
                    row.old_span,
                    format!(
                        "length observation capture obligation has no unique function \
                         definition for symbol {}",
                        row.function
                    ),
                ),
            }
        }
        for row in &self.guards {
            match definitions.get(&row.function) {
                Some(Some(function)) => verify_guard(function, row, verifier),
                _ => verifier.error(
                    row.clause_span,
                    format!(
                        "guarded length observation clause obligation has no unique \
                         function definition for symbol {}",
                        row.function
                    ),
                ),
            }
        }
    }
}

/// Whether `expr` contains a resolved length observation call
/// anywhere, including inside an `old(...)` capture.
fn contains_length_observation(expr: &HirExpr) -> bool {
    fn walk(expr: &HirExpr) -> bool {
        match &expr.kind {
            HirExprKind::Call { target, args } => {
                matches!(target, CallTarget::BufferLen | CallTarget::StringLen)
                    || args.iter().any(walk)
            }
            HirExprKind::Unary { operand, .. } => walk(operand),
            HirExprKind::Binary { left, right, .. } => walk(left) || walk(right),
            HirExprKind::Member { object, .. } => walk(object),
            HirExprKind::Index { object, index } => walk(object) || walk(index),
            HirExprKind::StructLit { fields, .. } => fields.iter().any(|(_, value)| walk(value)),
            HirExprKind::EnumLit { args, .. } => args.iter().any(walk),
            HirExprKind::ArrayLit(elements) => elements.iter().any(walk),
            HirExprKind::ArrayRepeat { value, .. } => walk(value),
            HirExprKind::Old(inner) => walk(inner),
            HirExprKind::MutArg(inner) | HirExprKind::MoveArg(inner) => walk(inner),
            HirExprKind::Propagate { operand, .. } => walk(operand),
            HirExprKind::Literal(_) | HirExprKind::Local(_) | HirExprKind::FunctionRef(_) => false,
        }
    }
    walk(expr)
}

/// Collects `old(length(place))` capture rows from one clause
/// expression in source traversal order.
fn collect_captures(
    expr: &HirExpr,
    function: SymbolId,
    param_symbols: &[SymbolId],
    facts: &mut ObservationFacts,
) {
    match &expr.kind {
        HirExprKind::Old(inner) => {
            let HirExprKind::Call { target, args } = &inner.kind else {
                return;
            };
            if !matches!(target, CallTarget::BufferLen | CallTarget::StringLen) {
                return;
            }
            if args.len() != 1 {
                facts.invalid = true;
                return;
            }
            match capture_place(&args[0], param_symbols) {
                Some((param_index, fields)) => facts.push_capture(CaptureRow {
                    function,
                    old_span: expr.span,
                    call_span: inner.span,
                    target: *target,
                    param_index,
                    fields,
                }),
                None => facts.invalid = true,
            }
        }
        HirExprKind::Unary { operand, .. } => {
            collect_captures(operand, function, param_symbols, facts)
        }
        HirExprKind::Binary { left, right, .. } => {
            collect_captures(left, function, param_symbols, facts);
            collect_captures(right, function, param_symbols, facts);
        }
        HirExprKind::Call { args, .. } => {
            for arg in args {
                collect_captures(arg, function, param_symbols, facts);
            }
        }
        HirExprKind::Member { object, .. } => {
            collect_captures(object, function, param_symbols, facts)
        }
        HirExprKind::Index { object, index } => {
            collect_captures(object, function, param_symbols, facts);
            collect_captures(index, function, param_symbols, facts);
        }
        HirExprKind::StructLit { fields, .. } => {
            for (_, value) in fields {
                collect_captures(value, function, param_symbols, facts);
            }
        }
        HirExprKind::EnumLit { args, .. } => {
            for arg in args {
                collect_captures(arg, function, param_symbols, facts);
            }
        }
        HirExprKind::ArrayLit(elements) => {
            for element in elements {
                collect_captures(element, function, param_symbols, facts);
            }
        }
        HirExprKind::ArrayRepeat { value, .. } => {
            collect_captures(value, function, param_symbols, facts)
        }
        HirExprKind::MutArg(inner) | HirExprKind::MoveArg(inner) => {
            collect_captures(inner, function, param_symbols, facts)
        }
        HirExprKind::Propagate { operand, .. } => {
            collect_captures(operand, function, param_symbols, facts)
        }
        HirExprKind::Literal(_) | HirExprKind::Local(_) | HirExprKind::FunctionRef(_) => {}
    }
}

/// Resolves a capture place to its parameter position and
/// root-to-leaf `(struct symbol, field index)` path, or `None`
/// for any computed or non-parameter shape.
fn capture_place(
    expr: &HirExpr,
    param_symbols: &[SymbolId],
) -> Option<(usize, Vec<(SymbolId, usize)>)> {
    match &expr.kind {
        HirExprKind::Local(symbol) => param_symbols
            .iter()
            .position(|candidate| candidate == symbol)
            .map(|index| (index, Vec::new())),
        HirExprKind::Member {
            object,
            struct_symbol,
            field_index,
            ..
        } => {
            let (index, mut fields) = capture_place(object, param_symbols)?;
            fields.push((*struct_symbol, *field_index));
            Some((index, fields))
        }
        _ => None,
    }
}

fn capture_fail(verifier: &mut Verifier, row: &CaptureRow, message: impl Into<String>) {
    verifier.error(
        row.old_span,
        format!("length observation capture obligation is not satisfied: {}", message.into()),
    );
}

fn guard_fail(verifier: &mut Verifier, row: &GuardRow, message: impl Into<String>) {
    verifier.error(
        row.clause_span,
        format!(
            "guarded length observation clause obligation is not satisfied: {}",
            message.into()
        ),
    );
}

/// Dominators (including each reachable block itself) plus the
/// reachable set, computed over the raw terminator successors so
/// a forged branch edge cannot manufacture dominance.
fn dominators(function: &MirFunction) -> (Vec<HashSet<usize>>, Vec<bool>) {
    let count = function.blocks.len();
    let mut predecessors: Vec<Vec<usize>> = vec![Vec::new(); count];
    let mut reachable = vec![false; count];
    if count > 0 {
        let mut pending = vec![0usize];
        reachable[0] = true;
        while let Some(block) = pending.pop() {
            for successor in terminator_successors(&function.blocks[block].terminator) {
                if successor < count && !reachable[successor] {
                    reachable[successor] = true;
                    pending.push(successor);
                }
            }
        }
    }
    for (index, block) in function.blocks.iter().enumerate() {
        for successor in terminator_successors(&block.terminator) {
            if successor < count && !predecessors[successor].contains(&index) {
                predecessors[successor].push(index);
            }
        }
    }
    let all: HashSet<usize> = (0..count).filter(|index| reachable[*index]).collect();
    let mut dom: Vec<HashSet<usize>> = (0..count)
        .map(|index| if reachable[index] { all.clone() } else { HashSet::new() })
        .collect();
    if count > 0 && reachable[0] {
        dom[0] = HashSet::from([0]);
    }
    loop {
        let mut changed = false;
        for index in 1..count {
            if !reachable[index] {
                continue;
            }
            let mut next: Option<HashSet<usize>> = None;
            for predecessor in &predecessors[index] {
                if !reachable[*predecessor] {
                    continue;
                }
                next = Some(match next {
                    None => dom[*predecessor].clone(),
                    Some(current) => current.intersection(&dom[*predecessor]).copied().collect(),
                });
            }
            let Some(mut next) = next else {
                continue;
            };
            next.insert(index);
            if next != dom[index] {
                dom[index] = next;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    (dom, reachable)
}

fn dominates(dom: &[HashSet<usize>], a: usize, b: usize) -> bool {
    a == b || dom.get(b).is_some_and(|set| set.contains(&a))
}

/// Whether `earlier` strictly precedes `later` on every path:
/// same block in instruction order, or an earlier block that
/// dominates the later block.
fn precedes(dom: &[HashSet<usize>], earlier: (usize, usize), later: (usize, usize)) -> bool {
    if earlier.0 == later.0 {
        earlier.1 < later.1
    } else {
        dominates(dom, earlier.0, later.0)
    }
}

fn instruction_dest(kind: &InstructionKind) -> Option<LocalId> {
    match kind {
        InstructionKind::Convert { dest, .. }
        | InstructionKind::Const { dest, .. }
        | InstructionKind::Copy { dest, .. }
        | InstructionKind::Move { dest, .. }
        | InstructionKind::MakeString { dest, .. }
        | InstructionKind::StructAlloc { dest, .. }
        | InstructionKind::FieldLoad { dest, .. }
        | InstructionKind::EnumAlloc { dest, .. }
        | InstructionKind::ArrayAlloc { dest, .. }
        | InstructionKind::IndexLoad { dest, .. }
        | InstructionKind::Clone { dest, .. }
        | InstructionKind::Unary { dest, .. }
        | InstructionKind::Binary { dest, .. } => Some(*dest),
        InstructionKind::Call { dest, .. } => *dest,
        InstructionKind::IterNext { dest, .. } => Some(*dest),
        InstructionKind::Borrow { .. }
        | InstructionKind::BorrowMut { .. }
        | InstructionKind::EndBorrow { .. }
        | InstructionKind::Drop { .. }
        | InstructionKind::FieldStore { .. }
        | InstructionKind::EnumFieldStore { .. }
        | InstructionKind::EnumUnpack { .. }
        | InstructionKind::IndexStore { .. }
        | InstructionKind::IterWriteBack { .. } => None,
    }
}

fn operand_local(operand: &Operand) -> Option<LocalId> {
    match operand {
        Operand::Local(local) => Some(*local),
        Operand::Const(_) => None,
    }
}

/// Traces a capture call argument back through the unique
/// dominating `Copy`/`Move` chain and `FieldLoad` projections to
/// a parameter local, returning its parameter position and the
/// root-to-leaf field path. Any other definition (a call, a
/// constant, an unpack, an index load, a missing or ambiguous
/// definition) is not a plain entry place.
fn trace_source(
    function: &MirFunction,
    dom: &[HashSet<usize>],
    source: LocalId,
    bound: (usize, usize),
) -> Option<(usize, Vec<(SymbolId, usize)>)> {
    let mut fields_reversed = Vec::new();
    let mut current = source;
    let mut bound = bound;
    let mut visited: HashSet<LocalId> = HashSet::new();
    loop {
        if let Some(position) = function.params.iter().position(|param| *param == current) {
            fields_reversed.reverse();
            return Some((position, fields_reversed));
        }
        if !visited.insert(current) {
            return None;
        }
        // Exactly one definition may strictly precede the bound
        // (same block earlier, or in a dominating block); a
        // definition in the bound block at or after the bound, or
        // in a block that does not dominate it, is not a
        // predecessor on every path.
        let mut definitions = Vec::new();
        for (block_index, block) in function.blocks.iter().enumerate() {
            for (instruction_index, instruction) in block.instructions.iter().enumerate() {
                if instruction_dest(&instruction.kind) == Some(current)
                    && precedes(dom, (block_index, instruction_index), bound)
                {
                    definitions.push((block_index, instruction_index, &instruction.kind));
                }
            }
        }
        if definitions.len() != 1 {
            return None;
        }
        let (def_block, def_index, kind) = definitions[0];
        match kind {
            InstructionKind::Copy { source, .. } => {
                current = operand_local(source)?;
            }
            InstructionKind::Move { source, .. } => {
                current = *source;
            }
            InstructionKind::FieldLoad {
                object,
                struct_symbol,
                field_index,
                ..
            } => {
                fields_reversed.push((*struct_symbol, *field_index));
                current = operand_local(object)?;
            }
            _ => return None,
        }
        bound = (def_block, def_index);
    }
}

fn verify_capture(function: &MirFunction, row: &CaptureRow, verifier: &mut Verifier) {
    let (dom, reachable) = dominators(function);

    // The expected length call, exactly once at its trusted span.
    let mut calls = Vec::new();
    for (block_index, block) in function.blocks.iter().enumerate() {
        for (instruction_index, instruction) in block.instructions.iter().enumerate() {
            if let InstructionKind::Call {
                dest: Some(dest),
                target,
                args,
            } = &instruction.kind
                && *target == row.target
                && instruction.span == row.call_span
            {
                calls.push((block_index, instruction_index, *dest, args.clone()));
            }
        }
    }
    if calls.len() != 1 {
        capture_fail(
            verifier,
            row,
            format!(
                "expected exactly one `{row_target}` call at the capture span in function `{}`, found {}",
                function.name,
                calls.len(),
                row_target = match row.target {
                    CallTarget::BufferLen => "buffer_len",
                    CallTarget::StringLen => "string_len",
                    _ => "length",
                },
            ),
        );
        return;
    }
    let (call_block, call_index, call_dest, call_args) =
        calls.into_iter().next().expect("one call");
    if call_args.len() != 1 {
        capture_fail(verifier, row, "the capture call must take exactly one argument");
        return;
    }
    let Some(source_local) = operand_local(&call_args[0]) else {
        capture_fail(
            verifier,
            row,
            "the capture call argument must be a local place, not a constant",
        );
        return;
    };
    let Some((param_index, fields)) =
        trace_source(function, &dom, source_local, (call_block, call_index))
    else {
        capture_fail(
            verifier,
            row,
            "the capture call argument does not trace to a plain parameter or field place",
        );
        return;
    };
    if param_index != row.param_index || fields != row.fields {
        capture_fail(
            verifier,
            row,
            "the capture call argument traces to a different parameter or field path \
             than the trusted entry place",
        );
        return;
    }

    // The entry copy of the call result into the capture local,
    // exactly once at the trusted `old(...)` span, after the call.
    let call_position = (call_block, call_index);
    let mut copies = Vec::new();
    for (block_index, block) in function.blocks.iter().enumerate() {
        for (instruction_index, instruction) in block.instructions.iter().enumerate() {
            if let InstructionKind::Copy { dest, source } = &instruction.kind
                && operand_local(source) == Some(call_dest)
                && instruction.span == row.old_span
                && precedes(&dom, call_position, (block_index, instruction_index))
            {
                copies.push((block_index, instruction_index, *dest));
            }
        }
    }
    if copies.len() != 1 {
        capture_fail(
            verifier,
            row,
            "expected exactly one entry copy of the capture call result at the \
             `old(...)` span after the call",
        );
        return;
    }
    let (copy_block, copy_index, capture_local) = copies[0];
    if !reachable[copy_block] {
        capture_fail(verifier, row, "the capture copy is in an unreachable block");
        return;
    }
    match function.locals.get(capture_local.index()) {
        Some(local) if local.ty == Type::int() => {}
        _ => {
            capture_fail(verifier, row, "the capture local must have type `int`");
            return;
        }
    }

    // The capture local must be used, and every use must be
    // dominated by (and later than) its entry copy.
    let mut uses = Vec::new();
    for (block_index, block) in function.blocks.iter().enumerate() {
        for (instruction_index, instruction) in block.instructions.iter().enumerate() {
            if (block_index, instruction_index) == (copy_block, copy_index) {
                continue;
            }
            let mut found = Vec::new();
            collect_instruction_uses(&instruction.kind, &mut found);
            if found.contains(&capture_local) {
                uses.push((block_index, instruction_index));
            }
        }
        let mut found = Vec::new();
        collect_terminator_uses(&block.terminator.kind, &mut found);
        if found.contains(&capture_local) {
            uses.push((block_index, block.instructions.len()));
        }
    }
    if uses.is_empty() {
        capture_fail(
            verifier,
            row,
            "the capture local is never used; the predicate does not observe the entry capture",
        );
        return;
    }
    // Reachable uses must be dominated by the entry copy; uses
    // in unreachable blocks (for example a shared exit path no
    // return can reach) never execute and keep only the
    // structural checks, exactly as elsewhere in the verifier.
    if uses.iter().any(|use_position| {
        reachable[use_position.0] && !precedes(&dom, (copy_block, copy_index), *use_position)
    }) {
        capture_fail(
            verifier,
            row,
            "a use of the capture local is not dominated by its entry copy",
        );
    }
}

fn verify_guard(function: &MirFunction, row: &GuardRow, verifier: &mut Verifier) {
    // The dispatch for this clause, exactly once at its span.
    let mut dispatches = Vec::new();
    for block in &function.blocks {
        if let TerminatorKind::EnumDispatch {
            object,
            enum_symbol,
            edges,
        } = &block.terminator.kind
            && block.terminator.span == row.clause_span
        {
            dispatches.push((object.clone(), *enum_symbol, edges.clone()));
        }
    }
    if dispatches.len() != 1 {
        guard_fail(
            verifier,
            row,
            format!(
                "expected exactly one outcome dispatch at the clause span in function \
                 `{}`, found {}",
                function.name,
                dispatches.len()
            ),
        );
        return;
    }
    let (object, enum_symbol, edges) = dispatches.into_iter().next().expect("one dispatch");
    if enum_symbol != row.enum_symbol {
        guard_fail(
            verifier,
            row,
            "the dispatch specialization differs from the trusted `Result` symbol",
        );
        return;
    }

    // The actual result: the local every value-returning exit
    // returns. A dispatch on any other local — however similar
    // its type — does not guard this function's outcome.
    let mut result_locals: Vec<LocalId> = Vec::new();
    for block in &function.blocks {
        if let TerminatorKind::Return {
            value: Some(Operand::Local(local)),
        } = &block.terminator.kind
        {
            result_locals.push(*local);
        }
    }
    if result_locals.is_empty()
        || result_locals.iter().any(|local| *local != result_locals[0])
    {
        guard_fail(
            verifier,
            row,
            "the function has no single actual result local for the dispatch to guard",
        );
        return;
    }
    let result_local = result_locals[0];
    if object != Operand::Local(result_local) {
        guard_fail(
            verifier,
            row,
            "the dispatch object is not the function's actual result local",
        );
        return;
    }
    match function.locals.get(result_local.index()) {
        Some(local) if local.ty == function.return_type => {}
        _ => {
            guard_fail(verifier, row, "the actual result local type differs from the return type");
            return;
        }
    }

    // Exactly the two trusted variant edges, with the selected
    // tag reaching the clause trap and the other edge never
    // reaching it.
    let selected_variant = match row.selected {
        HirResultTag::Ok => row.ok_variant,
        HirResultTag::Err => row.err_variant,
    };
    let other_variant = match row.selected {
        HirResultTag::Ok => row.err_variant,
        HirResultTag::Err => row.ok_variant,
    };
    let selected: Vec<_> = edges
        .iter()
        .filter(|edge| edge.variant_index == selected_variant)
        .collect();
    let other: Vec<_> = edges
        .iter()
        .filter(|edge| edge.variant_index == other_variant)
        .collect();
    if edges.len() != 2 || selected.len() != 1 || other.len() != 1 {
        guard_fail(
            verifier,
            row,
            "the dispatch must carry exactly the trusted `Ok` and `Err` variant edges",
        );
        return;
    }
    let selected_target = selected[0].target.index();
    let other_target = other[0].target.index();
    if selected_target >= function.blocks.len() || other_target >= function.blocks.len() {
        guard_fail(verifier, row, "a dispatch edge targets a missing block");
        return;
    }
    let trap_blocks: HashSet<usize> = function
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, block)| {
            block.terminator.span == row.clause_span
                && match &block.terminator.kind {
                    TerminatorKind::Trap {
                        kind: TrapKind::PostconditionFailed,
                    }
                    | TerminatorKind::ContractTrap {
                        kind: TrapKind::PostconditionFailed,
                        ..
                    } => true,
                    _ => false,
                }
        })
        .map(|(index, _)| index)
        .collect();
    if trap_blocks.is_empty() {
        guard_fail(
            verifier,
            row,
            "the guarded predicate has no postcondition trap at the clause span",
        );
        return;
    }
    if reachable_from(function, selected_target)
        .intersection(&trap_blocks)
        .next()
        .is_none()
    {
        guard_fail(
            verifier,
            row,
            "the selected-variant edge does not reach the guarded predicate trap; \
             the guard is bypassed or retagged",
        );
        return;
    }
    if reachable_from(function, other_target)
        .intersection(&trap_blocks)
        .next()
        .is_some()
    {
        guard_fail(
            verifier,
            row,
            "the non-selected edge reaches the guarded predicate trap; \
             the inactive clause would be evaluated",
        );
    }
}

fn reachable_from(function: &MirFunction, start: usize) -> HashSet<usize> {
    let mut seen: HashSet<usize> = HashSet::new();
    let mut pending = vec![start];
    while let Some(block) = pending.pop() {
        if block >= function.blocks.len() || !seen.insert(block) {
            continue;
        }
        for successor in terminator_successors(&function.blocks[block].terminator) {
            if successor < function.blocks.len() && !seen.contains(&successor) {
                pending.push(successor);
            }
        }
    }
    seen
}

fn collect_operand_uses(operand: &Operand, out: &mut Vec<LocalId>) {
    if let Operand::Local(local) = operand {
        out.push(*local);
    }
}

fn collect_instruction_uses(kind: &InstructionKind, out: &mut Vec<LocalId>) {
    match kind {
        InstructionKind::Convert { operand, .. } => out.push(*operand),
        InstructionKind::Const { .. } | InstructionKind::MakeString { .. } => {}
        InstructionKind::Copy { source, .. } => collect_operand_uses(source, out),
        InstructionKind::Move { source, .. } => out.push(*source),
        InstructionKind::Borrow { local, .. }
        | InstructionKind::BorrowMut { local, .. }
        | InstructionKind::EndBorrow { local, .. }
        | InstructionKind::Drop { local } => out.push(*local),
        InstructionKind::StructAlloc { .. } | InstructionKind::EnumAlloc { .. } => {}
        InstructionKind::FieldLoad { object, .. } => collect_operand_uses(object, out),
        InstructionKind::FieldStore {
            object, value, ..
        } => {
            out.push(*object);
            collect_operand_uses(value, out);
        }
        InstructionKind::EnumFieldStore {
            object, value, ..
        } => {
            out.push(*object);
            collect_operand_uses(value, out);
        }
        InstructionKind::EnumUnpack { object, .. } => out.push(*object),
        InstructionKind::ArrayAlloc { .. } => {}
        InstructionKind::IndexLoad {
            object, index, ..
        } => {
            collect_operand_uses(object, out);
            collect_operand_uses(index, out);
        }
        InstructionKind::IndexStore {
            object,
            index,
            value,
            ..
        } => {
            out.push(*object);
            collect_operand_uses(index, out);
            collect_operand_uses(value, out);
        }
        InstructionKind::Clone { source, .. } => collect_operand_uses(source, out),
        InstructionKind::Unary { operand, .. } => collect_operand_uses(operand, out),
        InstructionKind::Binary { lhs, rhs, .. } => {
            collect_operand_uses(lhs, out);
            collect_operand_uses(rhs, out);
        }
        InstructionKind::Call { args, .. } => {
            for arg in args {
                collect_operand_uses(arg, out);
            }
        }
        InstructionKind::IterNext {
            root, cursor, slot, ..
        } => {
            out.push(*root);
            out.push(*cursor);
            out.push(*slot);
        }
        InstructionKind::IterWriteBack {
            value, root, slot, ..
        } => {
            out.push(*value);
            out.push(*root);
            out.push(*slot);
        }
    }
}

fn collect_terminator_uses(kind: &TerminatorKind, out: &mut Vec<LocalId>) {
    match kind {
        TerminatorKind::Goto { .. } | TerminatorKind::Trap { .. } => {}
        TerminatorKind::Branch { condition, .. } => collect_operand_uses(condition, out),
        TerminatorKind::EnumDispatch { object, .. } => collect_operand_uses(object, out),
        TerminatorKind::Return { value } => {
            if let Some(value) = value {
                collect_operand_uses(value, out);
            }
        }
        TerminatorKind::ContractTrap {
            left,
            right,
            inputs,
            ..
        } => {
            collect_operand_uses(left, out);
            collect_operand_uses(right, out);
            for input in inputs {
                collect_operand_uses(&input.operand, out);
            }
        }
    }
}
