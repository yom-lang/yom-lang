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
//!   expected parameter and field path, followed immediately by
//!   a copy of the call result into the capture local at the
//!   `old(...)` span, before any other effect; both locals are
//!   written exactly once and are non-mutable temporaries, the
//!   capture precedes every reachable body effect (by the
//!   trusted HIR body boundary, entry invariants and
//!   preconditions legitimately excepted), the entry source
//!   place is provably unchanged on every reachable path to
//!   the call — pure entry work never pushes, exclusively
//!   borrows or calls mutating operations, stores before the
//!   call are legal only as proven fresh aggregate
//!   initialization, and definitions/moves/drops/unpacks of
//!   the parameter are rejected outright, all without
//!   consulting candidate spans — the capture dominates every
//!   reachable normal exit, the capture local dominates every
//!   reachable use, and it is used on a reachable path to a
//!   normal exit at least once;
//! * a guard must be present exactly once as a reachable
//!   `EnumDispatch` at the clause span on the function's actual
//!   result local (the local every `Return` returns), over the
//!   expected `Result` specialization, dominating every
//!   reachable normal exit after body effects and scope cleanup;
//!   its non-reentrant selected-variant edge must
//!   dominate the clause's postcondition trap and every trusted
//!   live (non-`old`) length occurrence in the predicate —
//!   each bound by span, target and place from checked HIR and
//!   required exactly once — the other
//!   edge must never reach the trap, and the result local may
//!   not be replaced after the dispatch. Dominance is answered
//!   by linear-space block-removal reachability, shared per
//!   function, never by quadratic dominator sets.
//!
//! Removing or bypassing a capture, substituting its source,
//! bypassing or inverting a guard, or retagging its edges is
//! therefore `E9000` invalid MIR even when the mutated module is
//! otherwise structurally well-formed. Rows are keyed by resolved
//! function symbol and source spans from the trusted HIR; a
//! missing, duplicate or redirected obligation fails closed.

use std::collections::{HashMap, HashSet};

use yom_hir::{
    CallTarget, ContractKind, HirBlock, HirExpr, HirExprKind, HirModule, HirResultTag, HirStmtKind,
};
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
    clause_span: SourceSpan,
    target: CallTarget,
    param_index: usize,
    fields: Vec<(SymbolId, usize)>,
    /// Trusted spans of the owning function's body statements
    /// (the HIR body boundary): entry invariants and
    /// preconditions live outside these intervals, body effects
    /// inside them.
    body_spans: Vec<SourceSpan>,
}

/// Root of a live observation's trusted place: a function
/// parameter (by position) or the `result` pseudo-binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LiveRoot {
    Param(usize),
    Result,
}

/// Trusted provenance of a live observation's operand, bound
/// from checked HIR for every operand shape: a plain
/// parameter/`result` field path, a string literal's bytes, an
/// integer constant, an indexing of two bound operands, or an
/// opaque computed operand (bound by occurrence identity and
/// trap dependency alone).
#[derive(Clone, Debug, PartialEq, Eq)]
enum LiveOperand {
    Place(LiveRoot, Vec<(SymbolId, usize)>),
    Literal(Vec<u8>),
    Int(i128),
    Bool(bool),
    Float(u64),
    Index(Box<LiveOperand>, Box<LiveOperand>),
    Binary(yom_hir::BinaryOp, Box<LiveOperand>, Box<LiveOperand>),
    Unary(yom_hir::UnaryOp, Box<LiveOperand>),
    Call(CallTarget, Vec<LiveOperand>),
    Member(Box<LiveOperand>, SymbolId, usize),
    StructLit(SymbolId, Vec<(usize, LiveOperand)>),
    EnumLit(SymbolId, usize, Vec<LiveOperand>),
    ArrayLit(Vec<LiveOperand>),
    ArrayRepeat(Box<LiveOperand>, usize),
    /// Shapes that cannot occur in a checked live operand
    /// position (`old(...)`, `?`, function references, float
    /// array repeats): never accepted as a match.
    Opaque,
}

/// One trusted live (post-state) length observation in a
/// guarded predicate: its call span and resolved target, plus
/// its operand provenance. Eager `old(...)` captures are bound
/// separately by capture rows and never appear here.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LiveOccurrence {
    call_span: SourceSpan,
    target: CallTarget,
    operand: LiveOperand,
}

/// One trusted guarded-clause obligation for a clause whose
/// predicate contains a length observation.
#[derive(Clone, Debug, PartialEq, Eq)]
struct GuardRow {
    function: SymbolId,
    clause_span: SourceSpan,
    body_spans: Vec<SourceSpan>,
    enum_symbol: SymbolId,
    ok_variant: usize,
    err_variant: usize,
    selected: HirResultTag,
    live: Vec<LiveOccurrence>,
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
    predicate_helpers: HashSet<SymbolId>,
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
        for structure in &module.structs {
            for invariant in &structure.invariants {
                predicate_calls(&invariant.expr, &mut facts.predicate_helpers);
            }
        }
        for function in &module.functions {
            let param_symbols: Vec<SymbolId> =
                function.params.iter().map(|param| param.symbol).collect();
            let body_spans = body_statement_spans(&function.body);
            for clause in &function.contracts {
                if clause.kind == ContractKind::Ensures {
                    collect_captures(
                        &clause.expr,
                        function.symbol,
                        &param_symbols,
                        &body_spans,
                        clause.span,
                        &mut facts,
                    );
                }
                if clause.kind == ContractKind::Ensures
                    && predicate_calls(&clause.expr, &mut facts.predicate_helpers)
                    && let Some(selector) = clause.selector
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
                            let mut live = Vec::new();
                            collect_live_observations(
                                &clause.expr,
                                &param_symbols,
                                function.result_symbol,
                                &mut live,
                            );
                            facts.push_guard(GuardRow {
                                function: function.symbol,
                                clause_span: clause.span,
                                body_spans: body_spans.clone(),
                                enum_symbol: selector.enum_symbol,
                                ok_variant,
                                err_variant,
                                selected: selector.tag,
                                live,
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
        if let Some(existing) = self.guards.iter().find(|existing| {
            existing.function == row.function && existing.clause_span == row.clause_span
        }) {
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
        // One linear-space reachability analysis per function,
        // shared by every capture and guard row for it (never a
        // quadratic dominator-set computation per capture).
        let mut analyses: HashMap<SymbolId, FunctionAnalysis<'_>> = HashMap::new();
        for (symbol, definition) in &definitions {
            if let Some(function) = definition {
                analyses.insert(*symbol, FunctionAnalysis::new(function));
            }
        }
        for row in &self.captures {
            match analyses.get(&row.function) {
                Some(analysis) => verify_capture(analysis, row, verifier),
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
            match analyses.get(&row.function) {
                Some(analysis) => verify_guard(analysis, row, &self.predicate_helpers, verifier),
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

/// Checked predicates admit only resolved pure helpers (ADR-024).
/// Visit every argument and selected field default, even after finding
/// a length call. Candidate MIR spans cannot grant helper eligibility.
fn predicate_calls(expr: &HirExpr, helpers: &mut HashSet<SymbolId>) -> bool {
    let mut length = false;
    let mut pending = vec![expr];
    while let Some(expr) = pending.pop() {
        match &expr.kind {
            HirExprKind::Call { target, args } => {
                match target {
                    CallTarget::Function(symbol) => {
                        helpers.insert(*symbol);
                    }
                    CallTarget::BufferLen | CallTarget::StringLen => length = true,
                    _ => {}
                }
                pending.extend(args);
            }
            HirExprKind::Unary { operand, .. }
            | HirExprKind::Member {
                object: operand, ..
            }
            | HirExprKind::Old(operand)
            | HirExprKind::MutArg(operand)
            | HirExprKind::MoveArg(operand)
            | HirExprKind::Propagate { operand, .. } => pending.push(operand),
            HirExprKind::Binary { left, right, .. }
            | HirExprKind::Index {
                object: left,
                index: right,
            } => {
                pending.push(left);
                pending.push(right);
            }
            HirExprKind::StructLit { fields, .. } => {
                pending.extend(fields.iter().map(|(_, value)| value));
            }
            HirExprKind::EnumLit { args, .. } | HirExprKind::ArrayLit(args) => {
                pending.extend(args);
            }
            HirExprKind::ArrayRepeat { value, .. } => pending.push(value),
            HirExprKind::Literal(_) | HirExprKind::Local(_) | HirExprKind::FunctionRef(_) => {}
        }
    }
    length
}

/// Collects the trusted live (post-state) length observations
/// of one guarded predicate in source traversal order. `old(...)`
/// subtrees are skipped: their calls are eager entry captures,
/// bound by capture rows, and must stay reachable before the
/// guard. Every other resolved length call is bound by span,
/// target and (where the operand is a plain place) place, so
/// deleting, duplicating, retargeting or bypassing it — under
/// any forged span — fails the guard row.
fn collect_live_observations(
    expr: &HirExpr,
    param_symbols: &[SymbolId],
    result_symbol: Option<SymbolId>,
    out: &mut Vec<LiveOccurrence>,
) {
    match &expr.kind {
        HirExprKind::Call { target, args } => {
            if matches!(target, CallTarget::BufferLen | CallTarget::StringLen) {
                let operand = if args.len() == 1 {
                    classify_live_operand(&args[0], param_symbols, result_symbol)
                } else {
                    LiveOperand::Opaque
                };
                out.push(LiveOccurrence {
                    call_span: expr.span,
                    target: *target,
                    operand,
                });
            }
            for arg in args {
                collect_live_observations(arg, param_symbols, result_symbol, out);
            }
        }
        HirExprKind::Old(_) => {}
        HirExprKind::Unary { operand, .. } => {
            collect_live_observations(operand, param_symbols, result_symbol, out)
        }
        HirExprKind::Binary { left, right, .. } => {
            collect_live_observations(left, param_symbols, result_symbol, out);
            collect_live_observations(right, param_symbols, result_symbol, out);
        }
        HirExprKind::Member { object, .. } => {
            collect_live_observations(object, param_symbols, result_symbol, out)
        }
        HirExprKind::Index { object, index } => {
            collect_live_observations(object, param_symbols, result_symbol, out);
            collect_live_observations(index, param_symbols, result_symbol, out);
        }
        HirExprKind::StructLit { fields, .. } => {
            for (_, value) in fields {
                collect_live_observations(value, param_symbols, result_symbol, out);
            }
        }
        HirExprKind::EnumLit { args, .. } => {
            for arg in args {
                collect_live_observations(arg, param_symbols, result_symbol, out);
            }
        }
        HirExprKind::ArrayLit(elements) => {
            for element in elements {
                collect_live_observations(element, param_symbols, result_symbol, out);
            }
        }
        HirExprKind::ArrayRepeat { value, .. } => {
            collect_live_observations(value, param_symbols, result_symbol, out)
        }
        HirExprKind::MutArg(inner) | HirExprKind::MoveArg(inner) => {
            collect_live_observations(inner, param_symbols, result_symbol, out)
        }
        HirExprKind::Propagate { operand, .. } => {
            collect_live_observations(operand, param_symbols, result_symbol, out)
        }
        HirExprKind::Literal(_) | HirExprKind::Local(_) | HirExprKind::FunctionRef(_) => {}
    }
}

/// Classifies a live observation operand's trusted
/// provenance from checked HIR for every operand shape:
/// plain parameter/`result` field paths, string-literal bytes,
/// integer constants (including negated literals), indexing of
/// two classified operands, and opaque computed operands.
fn classify_live_operand(
    expr: &HirExpr,
    param_symbols: &[SymbolId],
    result_symbol: Option<SymbolId>,
) -> LiveOperand {
    match &expr.kind {
        HirExprKind::Local(symbol) => {
            if let Some(index) = param_symbols
                .iter()
                .position(|candidate| candidate == symbol)
            {
                LiveOperand::Place(LiveRoot::Param(index), Vec::new())
            } else if result_symbol == Some(*symbol) {
                LiveOperand::Place(LiveRoot::Result, Vec::new())
            } else {
                LiveOperand::Opaque
            }
        }
        HirExprKind::Member {
            object,
            struct_symbol,
            field_index,
            ..
        } => match classify_live_operand(object, param_symbols, result_symbol) {
            LiveOperand::Place(root, mut fields) => {
                fields.push((*struct_symbol, *field_index));
                LiveOperand::Place(root, fields)
            }
            other => LiveOperand::Member(Box::new(other), *struct_symbol, *field_index),
        },
        HirExprKind::Literal(yom_types::ConstValue::String(value)) => {
            LiveOperand::Literal(value.as_bytes().to_vec())
        }
        HirExprKind::Literal(yom_types::ConstValue::Int(value)) => LiveOperand::Int(*value as i128),
        HirExprKind::Literal(yom_types::ConstValue::Uint(value)) => {
            LiveOperand::Int(i128::from(*value))
        }
        HirExprKind::Literal(yom_types::ConstValue::Bool(value)) => LiveOperand::Bool(*value),
        HirExprKind::Literal(yom_types::ConstValue::Float32(value)) => {
            LiveOperand::Float((*value as f64).to_bits())
        }
        HirExprKind::Literal(yom_types::ConstValue::Float64(value)) => {
            LiveOperand::Float(value.to_bits())
        }
        HirExprKind::Unary { op, operand } => {
            let inner = classify_live_operand(operand, param_symbols, result_symbol);
            match inner {
                LiveOperand::Int(value) if *op == yom_hir::UnaryOp::Neg => LiveOperand::Int(-value),
                other => LiveOperand::Unary(*op, Box::new(other)),
            }
        }
        HirExprKind::Binary { op, left, right } => LiveOperand::Binary(
            *op,
            Box::new(classify_live_operand(left, param_symbols, result_symbol)),
            Box::new(classify_live_operand(right, param_symbols, result_symbol)),
        ),
        HirExprKind::Call { target, args } => LiveOperand::Call(
            *target,
            args.iter()
                .map(|arg| classify_live_operand(arg, param_symbols, result_symbol))
                .collect(),
        ),
        HirExprKind::Index { object, index } => LiveOperand::Index(
            Box::new(classify_live_operand(object, param_symbols, result_symbol)),
            Box::new(classify_live_operand(index, param_symbols, result_symbol)),
        ),
        HirExprKind::StructLit {
            struct_symbol,
            fields,
            ..
        } => LiveOperand::StructLit(
            *struct_symbol,
            fields
                .iter()
                .map(|(index, value)| {
                    (
                        *index,
                        classify_live_operand(value, param_symbols, result_symbol),
                    )
                })
                .collect(),
        ),
        HirExprKind::EnumLit {
            enum_symbol,
            variant_index,
            args,
        } => LiveOperand::EnumLit(
            *enum_symbol,
            *variant_index,
            args.iter()
                .map(|arg| classify_live_operand(arg, param_symbols, result_symbol))
                .collect(),
        ),
        HirExprKind::ArrayLit(elements) => LiveOperand::ArrayLit(
            elements
                .iter()
                .map(|element| classify_live_operand(element, param_symbols, result_symbol))
                .collect(),
        ),
        HirExprKind::ArrayRepeat { value, count } => LiveOperand::ArrayRepeat(
            Box::new(classify_live_operand(value, param_symbols, result_symbol)),
            *count,
        ),
        HirExprKind::MutArg(inner) | HirExprKind::MoveArg(inner) => {
            classify_live_operand(inner, param_symbols, result_symbol)
        }
        _ => LiveOperand::Opaque,
    }
}

/// Collects `old(length(place))` capture rows from one clause
/// expression in source traversal order.
fn collect_captures(
    expr: &HirExpr,
    function: SymbolId,
    param_symbols: &[SymbolId],
    body_spans: &[SourceSpan],
    clause_span: SourceSpan,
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
                    clause_span,
                    target: *target,
                    param_index,
                    fields,
                    body_spans: body_spans.to_vec(),
                }),
                None => facts.invalid = true,
            }
        }
        HirExprKind::Unary { operand, .. } => collect_captures(
            operand,
            function,
            param_symbols,
            body_spans,
            clause_span,
            facts,
        ),
        HirExprKind::Binary { left, right, .. } => {
            collect_captures(
                left,
                function,
                param_symbols,
                body_spans,
                clause_span,
                facts,
            );
            collect_captures(
                right,
                function,
                param_symbols,
                body_spans,
                clause_span,
                facts,
            );
        }
        HirExprKind::Call { args, .. } => {
            for arg in args {
                collect_captures(arg, function, param_symbols, body_spans, clause_span, facts);
            }
        }
        HirExprKind::Member { object, .. } => collect_captures(
            object,
            function,
            param_symbols,
            body_spans,
            clause_span,
            facts,
        ),
        HirExprKind::Index { object, index } => {
            collect_captures(
                object,
                function,
                param_symbols,
                body_spans,
                clause_span,
                facts,
            );
            collect_captures(
                index,
                function,
                param_symbols,
                body_spans,
                clause_span,
                facts,
            );
        }
        HirExprKind::StructLit { fields, .. } => {
            for (_, value) in fields {
                collect_captures(
                    value,
                    function,
                    param_symbols,
                    body_spans,
                    clause_span,
                    facts,
                );
            }
        }
        HirExprKind::EnumLit { args, .. } => {
            for arg in args {
                collect_captures(arg, function, param_symbols, body_spans, clause_span, facts);
            }
        }
        HirExprKind::ArrayLit(elements) => {
            for element in elements {
                collect_captures(
                    element,
                    function,
                    param_symbols,
                    body_spans,
                    clause_span,
                    facts,
                );
            }
        }
        HirExprKind::ArrayRepeat { value, .. } => collect_captures(
            value,
            function,
            param_symbols,
            body_spans,
            clause_span,
            facts,
        ),
        HirExprKind::MutArg(inner) | HirExprKind::MoveArg(inner) => collect_captures(
            inner,
            function,
            param_symbols,
            body_spans,
            clause_span,
            facts,
        ),
        HirExprKind::Propagate { operand, .. } => collect_captures(
            operand,
            function,
            param_symbols,
            body_spans,
            clause_span,
            facts,
        ),
        HirExprKind::Literal(_) | HirExprKind::Local(_) | HirExprKind::FunctionRef(_) => {}
    }
}

/// Trusted body-boundary spans for one function: every
/// statement span in its HIR body, recursively through nested
/// blocks. Entry invariants and preconditions are evaluated
/// from spans outside these intervals (struct declarations and
/// the contract prefix), so an instruction whose span lies
/// inside a body interval is a body instruction by construction,
/// in defining, imported, inherited and specialized alike.
fn body_statement_spans(block: &HirBlock) -> Vec<SourceSpan> {
    fn collect_block(block: &HirBlock, out: &mut Vec<SourceSpan>) {
        for statement in &block.statements {
            out.push(statement.span);
            match &statement.kind {
                HirStmtKind::If {
                    then_block,
                    else_block,
                    ..
                } => {
                    collect_block(then_block, out);
                    if let Some(else_block) = else_block {
                        collect_block(else_block, out);
                    }
                }
                HirStmtKind::While { body, .. } | HirStmtKind::For { body, .. } => {
                    collect_block(body, out)
                }
                HirStmtKind::Match { arms, .. } => {
                    for arm in arms {
                        collect_block(&arm.body, out);
                    }
                }
                _ => {}
            }
        }
    }
    let mut spans = Vec::new();
    collect_block(block, &mut spans);
    spans
}

/// Whether `kind` is an observable body effect (a call, store,
/// transfer, allocation or drop) rather than a pure temporary
/// computation (loads, arithmetic, conversions, borrow markers).
fn is_body_effect(kind: &InstructionKind) -> bool {
    matches!(
        kind,
        InstructionKind::Call { .. }
            | InstructionKind::Copy { .. }
            | InstructionKind::Move { .. }
            | InstructionKind::Const { .. }
            | InstructionKind::MakeString { .. }
            | InstructionKind::Drop { .. }
            | InstructionKind::StructAlloc { .. }
            | InstructionKind::FieldStore { .. }
            | InstructionKind::EnumAlloc { .. }
            | InstructionKind::EnumFieldStore { .. }
            | InstructionKind::EnumUnpack { .. }
            | InstructionKind::ArrayAlloc { .. }
            | InstructionKind::IndexStore { .. }
            | InstructionKind::Clone { .. }
            | InstructionKind::IterNext { .. }
            | InstructionKind::IterWriteBack { .. }
    )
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
        format!(
            "length observation capture obligation is not satisfied: {}",
            message.into()
        ),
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

/// Linear-space reachability for one function, shared across
/// every capture and guard row that names it.
///
/// Dominance is answered by block removal, never by materialized
/// dominator sets: a reachable block `a` dominates a reachable
/// block `b` exactly when `b` becomes unreachable from the entry
/// when `a` is removed. Each query costs one `O(blocks)` visited
/// vector — linear space, computed over the raw terminator
/// successors so a forged branch edge cannot manufacture
/// dominance — instead of quadratic dominator memory recomputed
/// per capture.
struct FunctionAnalysis<'a> {
    function: &'a MirFunction,
    reachable: Vec<bool>,
    /// Blocks from which a reachable `Return` block is
    /// reachable (reverse reachability, linear space).
    can_reach_return: Vec<bool>,
    /// Predecessor blocks, built once and shared by every
    /// reverse walk (linear space in the graph size).
    predecessors: Vec<Vec<usize>>,
}

impl<'a> FunctionAnalysis<'a> {
    fn new(function: &'a MirFunction) -> Self {
        let reachable = reachability(function, None);
        let count = function.blocks.len();
        let mut predecessors: Vec<Vec<usize>> = vec![Vec::new(); count];
        for (index, block) in function.blocks.iter().enumerate() {
            for successor in terminator_successors(&block.terminator) {
                if successor < count {
                    predecessors[successor].push(index);
                }
            }
        }
        let return_blocks: Vec<usize> = function
            .blocks
            .iter()
            .enumerate()
            .filter(|(index, block)| {
                matches!(block.terminator.kind, TerminatorKind::Return { .. }) && reachable[*index]
            })
            .map(|(index, _)| index)
            .collect();
        let can_reach_return = reverse_reachable(&predecessors, &return_blocks);
        Self {
            function,
            reachable,
            can_reach_return,
            predecessors,
        }
    }

    /// Blocks that can reach `target`, by one reverse walk from
    /// it over the shared predecessor lists (linear space).
    fn blocks_that_can_reach(&self, target: usize) -> Vec<bool> {
        reverse_reachable(&self.predecessors, &[target])
    }

    /// Whether block `a` dominates block `b`: every entry path
    /// to `b` passes through `a`. Unreachable blocks are
    /// dominated by nothing (they never execute).
    fn dominates(&self, a: usize, b: usize) -> bool {
        if a >= self.function.blocks.len() || b >= self.function.blocks.len() {
            return false;
        }
        if a == b {
            return self.reachable[b];
        }
        if !self.reachable[b] {
            return false;
        }
        !reachability(self.function, Some(a))[b]
    }

    /// Whether `earlier` strictly precedes `later` on every
    /// path: same block in instruction order, or an earlier
    /// block that dominates the later block.
    fn precedes(&self, earlier: (usize, usize), later: (usize, usize)) -> bool {
        if earlier.0 == later.0 {
            earlier.1 < later.1
        } else {
            self.dominates(earlier.0, later.0)
        }
    }

    /// Whether `block` lies on a reachable directed cycle
    /// (including a self-edge): some successor of `block` can
    /// reach `block` again, computed by one reverse walk from
    /// `block` over the shared predecessor lists. An entry
    /// capture block is never on a cycle in valid lowering,
    /// even when the body contains loops downstream of it.
    fn block_on_cycle(&self, block: usize) -> bool {
        if block >= self.function.blocks.len() || !self.reachable[block] {
            return false;
        }
        let ancestors = self.blocks_that_can_reach(block);
        terminator_successors(&self.function.blocks[block].terminator)
            .iter()
            .any(|successor| *successor < ancestors.len() && ancestors[*successor])
    }

    /// The immediate dominator of `block`: the strict
    /// dominator dominated by every other strict dominator.
    fn immediate_dominator(&self, block: usize) -> Option<usize> {
        let strict: Vec<usize> = (0..self.function.blocks.len())
            .filter(|candidate| *candidate != block && self.dominates(*candidate, block))
            .collect();
        strict.iter().copied().find(|candidate| {
            strict
                .iter()
                .all(|other| other == candidate || self.dominates(*other, *candidate))
        })
    }
}

/// Reverse reachability from `seeds` over predecessor lists:
/// the set of blocks that can reach any seed, in one walk.
fn reverse_reachable(predecessors: &[Vec<usize>], seeds: &[usize]) -> Vec<bool> {
    let mut seen = vec![false; predecessors.len()];
    let mut pending: Vec<usize> = Vec::new();
    for seed in seeds {
        if *seed < predecessors.len() && !seen[*seed] {
            seen[*seed] = true;
            pending.push(*seed);
        }
    }
    while let Some(block) = pending.pop() {
        for predecessor in &predecessors[block] {
            if !seen[*predecessor] {
                seen[*predecessor] = true;
                pending.push(*predecessor);
            }
        }
    }
    seen
}

/// Entry reachability with one block removed (`None` removes
/// nothing), over the raw terminator successors.
fn reachability(function: &MirFunction, removed: Option<usize>) -> Vec<bool> {
    let count = function.blocks.len();
    let mut seen = vec![false; count];
    if count == 0 || removed == Some(0) {
        return seen;
    }
    let mut pending = vec![0usize];
    seen[0] = true;
    while let Some(block) = pending.pop() {
        for successor in terminator_successors(&function.blocks[block].terminator) {
            if successor < count && Some(successor) != removed && !seen[successor] {
                seen[successor] = true;
                pending.push(successor);
            }
        }
    }
    seen
}

/// Whether `kind` defines `local` anywhere it can be written:
/// its destination, an `EnumUnpack` destination, or an
/// `IterNext` dest/slot/found output.
fn instruction_defines(kind: &InstructionKind, local: LocalId) -> bool {
    match kind {
        InstructionKind::EnumUnpack { dests, .. } => dests.contains(&local),
        InstructionKind::IterNext {
            dest, slot, found, ..
        } => *dest == local || *slot == local || *found == local,
        _ => instruction_dest(kind) == Some(local),
    }
}

/// How many instructions in `function` define `local` (see
/// [`instruction_defines`]).
fn definition_count(function: &MirFunction, local: LocalId) -> usize {
    function
        .blocks
        .iter()
        .flat_map(|block| &block.instructions)
        .filter(|instruction| instruction_defines(&instruction.kind, local))
        .count()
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
    analysis: &FunctionAnalysis<'_>,
    source: LocalId,
    bound: (usize, usize),
) -> Option<(usize, Vec<(SymbolId, usize)>)> {
    let function = analysis.function;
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
                if instruction_defines(&instruction.kind, current)
                    && analysis.precedes((block_index, instruction_index), bound)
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

/// Whether `local` is proven to be a freshly allocated
/// aggregate: its unique dominating definition chain (through
/// copies/moves only) ends at a `StructAlloc`/`EnumAlloc`/
/// `ArrayAlloc`. Anything else — a parameter, a load, a call
/// result, a clone, or an ambiguous/missing definition — is
/// not proven fresh and is never treated as safe to store
/// into before a capture. This never consults candidate spans
/// and keeps linear space (one visited set, no recursion).
fn is_proven_fresh_object(
    analysis: &FunctionAnalysis<'_>,
    local: LocalId,
    bound: (usize, usize),
) -> bool {
    fresh_object_after(analysis, local, bound, None)
}

fn fresh_object_after(
    analysis: &FunctionAnalysis<'_>,
    local: LocalId,
    bound: (usize, usize),
    dispatch: Option<usize>,
) -> bool {
    let function = analysis.function;
    let mut current = local;
    let mut bound = bound;
    let mut visited: HashSet<LocalId> = HashSet::new();
    loop {
        if !visited.insert(current) {
            return false;
        }
        let mut definitions = Vec::new();
        for (block_index, block) in function.blocks.iter().enumerate() {
            for (instruction_index, instruction) in block.instructions.iter().enumerate() {
                if instruction_defines(&instruction.kind, current)
                    && analysis.precedes((block_index, instruction_index), bound)
                {
                    definitions.push((block_index, instruction_index, &instruction.kind));
                }
            }
        }
        if definitions.len() != 1 {
            return false;
        }
        let (def_block, def_index, kind) = definitions[0];
        match kind {
            InstructionKind::Copy { source, .. } => {
                let Some(next) = operand_local(source) else {
                    return false;
                };
                current = next;
            }
            InstructionKind::Move { source, .. } => {
                current = *source;
            }
            InstructionKind::StructAlloc { .. }
            | InstructionKind::EnumAlloc { .. }
            | InstructionKind::ArrayAlloc { .. } => {
                return dispatch.is_none_or(|guard| {
                    guard != def_block && analysis.dominates(guard, def_block)
                });
            }
            _ => return false,
        }
        bound = (def_block, def_index);
    }
}

/// Position key of one store into a fresh allocation.
#[derive(Clone, Debug, PartialEq)]
enum FreshStoreKey {
    Field(SymbolId, usize),
    EnumField(usize),
    IndexConst(i128),
    IndexDyn(Operand),
}

/// One proven-fresh store into an allocation.
#[derive(Clone, Debug)]
struct FreshStore<'a> {
    pos: (usize, usize),
    kind: &'a InstructionKind,
    key: FreshStoreKey,
}

/// Whether a later store at `later` definitely overwrites an
/// earlier store at `earlier` (same field/position, or the
/// same dynamic index operand).
fn store_key_overwrites(later: &FreshStoreKey, earlier: &FreshStoreKey) -> bool {
    match (later, earlier) {
        (FreshStoreKey::Field(symbol, field), FreshStoreKey::Field(other, other_field)) => {
            symbol == other && field == other_field
        }
        (FreshStoreKey::EnumField(field), FreshStoreKey::EnumField(other)) => field == other,
        (FreshStoreKey::IndexConst(index), FreshStoreKey::IndexConst(other)) => index == other,
        (FreshStoreKey::IndexDyn(operand), FreshStoreKey::IndexDyn(other)) => operand == other,
        _ => false,
    }
}

/// All stores into proven-fresh allocation `alloc_local`
/// preceding `bound`, including constant-valued stores. This
/// is the one shared fresh-initialization inventory used by
/// trap-dependency memory following and aggregate provenance:
/// unknown or parameter objects contribute nothing.
fn fresh_store_candidates<'a>(
    analysis: &FunctionAnalysis<'a>,
    alloc_local: LocalId,
    bound: (usize, usize),
) -> Vec<FreshStore<'a>> {
    let function: &'a MirFunction = analysis.function;
    let mut candidates = Vec::new();
    for (block_index, block) in function.blocks.iter().enumerate() {
        for (instruction_index, instruction) in block.instructions.iter().enumerate() {
            let store_pos = (block_index, instruction_index);
            if !analysis.precedes(store_pos, bound)
                || !is_proven_fresh_object(analysis, alloc_local, store_pos)
            {
                continue;
            }
            let key = match &instruction.kind {
                InstructionKind::FieldStore {
                    object,
                    struct_symbol,
                    field_index,
                    ..
                } if *object == alloc_local => FreshStoreKey::Field(*struct_symbol, *field_index),
                InstructionKind::EnumFieldStore {
                    object,
                    field_index,
                    ..
                } if *object == alloc_local => FreshStoreKey::EnumField(*field_index),
                InstructionKind::IndexStore { object, index, .. } if *object == alloc_local => {
                    match resolve_int_operand(analysis, index, store_pos) {
                        Some(value) => FreshStoreKey::IndexConst(value),
                        None => FreshStoreKey::IndexDyn(index.clone()),
                    }
                }
                _ => continue,
            };
            candidates.push(FreshStore {
                pos: store_pos,
                kind: &instruction.kind,
                key,
            });
        }
    }
    candidates
}

/// The effective (not definitely overwritten) subset of
/// [`fresh_store_candidates`]: a store is effective unless a
/// later definite-overwrite store to the same position
/// precedes `bound`. Constant-valued stores count as
/// overwrites, so a capture store overwritten by a constant
/// before the load does not reach it.
fn effective_fresh_stores<'a>(
    analysis: &FunctionAnalysis<'a>,
    alloc_local: LocalId,
    bound: (usize, usize),
) -> Vec<FreshStore<'a>> {
    let candidates = fresh_store_candidates(analysis, alloc_local, bound);
    candidates
        .iter()
        .filter(|candidate| {
            !candidates.iter().any(|other| {
                other.pos != candidate.pos
                    && store_key_overwrites(&other.key, &candidate.key)
                    && analysis.precedes(candidate.pos, other.pos)
                    && analysis.precedes(other.pos, bound)
            })
        })
        .cloned()
        .collect()
}

/// Whether the instruction at `pos` may execute before the
/// capture at `capture_pos` on some reachable path: same block
/// earlier, or a reachable block that can reach the capture
/// block (marked by one reverse walk from the capture block
/// per row, `can_reach_capture`) without the capture preceding
/// it on every path.
fn may_execute_before(
    analysis: &FunctionAnalysis<'_>,
    pos: (usize, usize),
    capture_pos: (usize, usize),
    can_reach_capture: &[bool],
) -> bool {
    if !analysis.reachable[pos.0] {
        return false;
    }
    if pos.0 == capture_pos.0 {
        return pos.1 < capture_pos.1;
    }
    if analysis.precedes(capture_pos, pos) {
        return false;
    }
    can_reach_capture[pos.0]
}

/// Blocks whose terminator is this clause's postcondition
/// trap (ordinary or contract-detail form).
fn trap_blocks_for(function: &MirFunction, clause_span: SourceSpan) -> HashSet<usize> {
    function
        .blocks
        .iter()
        .enumerate()
        .filter(|(_, block)| {
            block.terminator.span == clause_span
                && matches!(
                    &block.terminator.kind,
                    TerminatorKind::Trap {
                        kind: TrapKind::PostconditionFailed,
                    } | TerminatorKind::ContractTrap {
                        kind: TrapKind::PostconditionFailed,
                        ..
                    }
                )
        })
        .map(|(index, _)| index)
        .collect()
}

/// Whether `value` actually feeds the trap predicate: a
/// backward slice seeded only from the final branch condition
/// targeting the trap (contract-detail operands are diagnostic
/// snapshots, not predicate uses, and arbitrary body branches
/// that merely reach the trap are never seeds), following only
/// definitions that may reach each use (dominating definitions
/// when they exist, otherwise may-reach definitions at control
/// joins, where the slice also expands through the branch
/// conditions dominating the join arms so true short-circuit
/// left operands are control dependencies) through operand
/// uses and field/index store-load roundtrips. A merely
/// reachable use elsewhere (a decoy copy or reconverging body
/// branch) never enters this slice.
fn value_feeds_trap(
    analysis: &FunctionAnalysis<'_>,
    value: LocalId,
    trap_blocks: &HashSet<usize>,
) -> bool {
    let function = analysis.function;
    let mut stack: Vec<(LocalId, (usize, usize))> = Vec::new();
    // Predicate-region roots (one per final branch block):
    // immediate dominators of the final branch targeting each
    // trap. Join control expansion below seeds only branches
    // dominated by a root, so true short-circuit predicate
    // branches count but reconverging body branches do not.
    let mut region_roots: Vec<usize> = Vec::new();
    for trap_block in trap_blocks {
        // Seed only the final predicate condition: branch
        // blocks targeting this trap. Short-circuit left
        // operands enter below through join control expansion.
        for predecessor in &analysis.predecessors[*trap_block] {
            if let TerminatorKind::Branch {
                condition,
                then_block,
                else_block,
            } = &function.blocks[*predecessor].terminator.kind
                && (then_block.index() == *trap_block || else_block.index() == *trap_block)
                && let Some(local) = operand_local(condition)
            {
                stack.push((
                    local,
                    (
                        *predecessor,
                        function.blocks[*predecessor].instructions.len(),
                    ),
                ));
                if let Some(root) = analysis.immediate_dominator(*predecessor)
                    && !region_roots.contains(&root)
                {
                    region_roots.push(root);
                }
            }
        }
    }
    let mut visited: HashSet<(LocalId, (usize, usize))> = HashSet::new();
    while let Some((local, use_pos)) = stack.pop() {
        if local == value {
            return true;
        }
        if !visited.insert((local, use_pos)) {
            continue;
        }
        // Definitions of `local` that may reach this use:
        // dominating definitions when any exist, otherwise
        // may-reach definitions (logical-join destinations).
        let mut dominating_defs = Vec::new();
        let mut may_defs = Vec::new();
        let mut may_marks: Option<Vec<bool>> = None;
        for (block_index, block) in function.blocks.iter().enumerate() {
            for (instruction_index, instruction) in block.instructions.iter().enumerate() {
                let def_pos = (block_index, instruction_index);
                if !instruction_defines(&instruction.kind, local) {
                    continue;
                }
                if analysis.precedes(def_pos, use_pos) {
                    dominating_defs.push((def_pos, &instruction.kind));
                } else if def_pos.0 != use_pos.0 {
                    let marks =
                        may_marks.get_or_insert_with(|| analysis.blocks_that_can_reach(use_pos.0));
                    if marks[def_pos.0] {
                        may_defs.push((def_pos, &instruction.kind));
                    }
                }
            }
        }
        let used_may_reach = dominating_defs.is_empty();
        let defs = if used_may_reach {
            may_defs
        } else {
            dominating_defs
        };
        if used_may_reach {
            // Control dependence at a join (short-circuit
            // predicate): branch conditions dominating each
            // may-reach definition block and lying inside the
            // predicate region (dominated by a region root)
            // steer which definition executes, so they are
            // dependencies too. This only triggers on may-reach
            // (join) definitions — a simple predicate with a
            // dominating definition never expands, and body
            // branches before the region are never seeded.
            for (def_pos, _) in &defs {
                for (block_index, block) in function.blocks.iter().enumerate() {
                    if analysis.dominates(block_index, def_pos.0)
                        && region_roots
                            .iter()
                            .any(|root| analysis.dominates(*root, block_index))
                        && let TerminatorKind::Branch { condition, .. } = &block.terminator.kind
                        && let Some(local) = operand_local(condition)
                    {
                        stack.push((local, (block_index, block.instructions.len())));
                    }
                }
            }
        }
        for (def_pos, kind) in defs {
            let mut operand_locals = Vec::new();
            collect_instruction_uses(kind, &mut operand_locals);
            for operand_local in operand_locals {
                stack.push((operand_local, def_pos));
            }
            // Memory roundtrip, precisely: a load whose dest
            // feeds the trap also depends only on the reaching
            // store into the same proven-fresh aggregate object
            // and field/element (exact index) before it — never
            // on stores into parameters or other objects, wrong
            // indices, or stores overwritten before the load.
            // Genuine predicate aggregate construction
            // (struct/array literals) is the only store source.
            match kind {
                InstructionKind::FieldLoad {
                    dest,
                    object: Operand::Local(object),
                    struct_symbol,
                    field_index,
                    ..
                } if *dest == local => {
                    // Only the effective (reaching, not
                    // overwritten — constants included) store into
                    // this proven-fresh field feeds the load.
                    for store in effective_fresh_stores(analysis, *object, def_pos) {
                        if store.key == FreshStoreKey::Field(*struct_symbol, *field_index)
                            && let InstructionKind::FieldStore { value, .. } = store.kind
                            && let Some(store_local) = operand_local(value)
                        {
                            stack.push((store_local, store.pos));
                        }
                    }
                }
                InstructionKind::IndexLoad {
                    dest,
                    object: Operand::Local(object),
                    index: load_index,
                    ..
                } if *dest == local => {
                    // Effective stores only. A constant load
                    // index reads exactly its effective store; a
                    // dynamic index may read any effective const
                    // element (or the effective store at the same
                    // dynamic operand), so all possible elements
                    // are dependencies.
                    let load_const = resolve_int_operand(analysis, load_index, def_pos);
                    for store in effective_fresh_stores(analysis, *object, def_pos) {
                        let key_matches = match (&store.key, load_const) {
                            (FreshStoreKey::IndexConst(index), Some(load)) => *index == load,
                            (FreshStoreKey::IndexConst(_), None) => true,
                            (FreshStoreKey::IndexDyn(operand), _) => operand == load_index,
                            _ => false,
                        };
                        if key_matches
                            && let InstructionKind::IndexStore { value, .. } = store.kind
                            && let Some(store_local) = operand_local(value)
                        {
                            stack.push((store_local, store.pos));
                        }
                    }
                }
                _ => {}
            }
        }
    }
    false
}

/// The unique instruction defining `local` strictly before
/// `bound` (dominating def), if exactly one exists.
fn single_preceding_def<'a>(
    analysis: &FunctionAnalysis<'a>,
    local: LocalId,
    bound: (usize, usize),
) -> Option<((usize, usize), &'a InstructionKind)> {
    let function: &'a MirFunction = analysis.function;
    let mut found = None;
    for (block_index, block) in function.blocks.iter().enumerate() {
        for (instruction_index, instruction) in block.instructions.iter().enumerate() {
            let def_pos = (block_index, instruction_index);
            if instruction_defines(&instruction.kind, local) && analysis.precedes(def_pos, bound) {
                if found.is_some() {
                    return None;
                }
                found = Some((def_pos, &instruction.kind));
            }
        }
    }
    found
}

/// Resolves an integer operand (constant, or a unique
/// dominating copy/move/negation chain) to its value.
fn resolve_int_operand(
    analysis: &FunctionAnalysis<'_>,
    operand: &Operand,
    bound: (usize, usize),
) -> Option<i128> {
    match operand {
        Operand::Const(yom_types::ConstValue::Int(value)) => Some(i128::from(*value)),
        Operand::Const(yom_types::ConstValue::Uint(value)) => Some(i128::from(*value)),
        Operand::Local(local) => {
            let (def_pos, kind) = single_preceding_def(analysis, *local, bound)?;
            match kind {
                InstructionKind::Const {
                    value: yom_types::ConstValue::Int(value),
                    ..
                } => Some(i128::from(*value)),
                InstructionKind::Const {
                    value: yom_types::ConstValue::Uint(value),
                    ..
                } => Some(i128::from(*value)),
                InstructionKind::Copy { source, .. } => {
                    resolve_int_operand(analysis, source, def_pos)
                }
                InstructionKind::Move { source, .. } => {
                    resolve_int_operand(analysis, &Operand::Local(*source), def_pos)
                }
                InstructionKind::Unary {
                    op: crate::ir::UnaryOp::Neg,
                    operand,
                    ..
                } => resolve_int_operand(analysis, operand, def_pos).map(|value| -value),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Follows a unique dominating copy/move chain from `local`
/// to the terminal defining instruction, returning that local,
/// its definition position, and the defining instruction.
fn follow_copy_chain<'a>(
    analysis: &FunctionAnalysis<'a>,
    local: LocalId,
    bound: (usize, usize),
) -> Option<(LocalId, (usize, usize), &'a InstructionKind)> {
    let mut current = local;
    let mut bound = bound;
    loop {
        let (def_pos, kind) = single_preceding_def(analysis, current, bound)?;
        match kind {
            InstructionKind::Copy { source, .. } => {
                current = operand_local(source)?;
                bound = def_pos;
            }
            InstructionKind::Move { source, .. } => {
                current = *source;
                bound = def_pos;
            }
            _ => return Some((current, def_pos, kind)),
        }
    }
}

/// Whether every definition in the operand's derivation chain
/// was evaluated inside the selected edge's region (blocks
/// dominated by `region_root`): an entry snapshot copy (of an
/// index parameter, a field read, or any intermediate) used as
/// the exit operand after the source mutated in the body is
/// stale and rejected, while a chain evaluated in the
/// predicate itself — including through aggregate stores into
/// proven-fresh locals — is preserved.
fn operand_chain_in_region(
    analysis: &FunctionAnalysis<'_>,
    operand: &Operand,
    bound: (usize, usize),
    result_local: LocalId,
    region_root: usize,
) -> bool {
    let function = analysis.function;
    let Some(local) = operand_local(operand) else {
        return true;
    };
    let mut stack: Vec<(LocalId, (usize, usize))> = vec![(local, bound)];
    let mut visited: HashSet<(LocalId, (usize, usize))> = HashSet::new();
    while let Some((current, use_pos)) = stack.pop() {
        if current == result_local || function.params.contains(&current) {
            continue;
        }
        if !visited.insert((current, use_pos)) {
            continue;
        }
        let Some((def_pos, kind)) = single_preceding_def(analysis, current, use_pos) else {
            return false;
        };
        if !analysis.dominates(region_root, def_pos.0) {
            return false;
        }
        let mut operand_locals = Vec::new();
        collect_instruction_uses(kind, &mut operand_locals);
        for operand_local in operand_locals {
            stack.push((operand_local, def_pos));
        }
        // Through aggregate stores: values stored into the
        // loaded object before the load are part of the chain.
        match kind {
            InstructionKind::FieldLoad {
                object: Operand::Local(object),
                struct_symbol,
                field_index,
                ..
            } => {
                for (bi, block) in function.blocks.iter().enumerate() {
                    for (ii, instruction) in block.instructions.iter().enumerate() {
                        let InstructionKind::FieldStore {
                            object: store_object,
                            struct_symbol: store_symbol,
                            field_index: store_field,
                            value: store_value,
                        } = &instruction.kind
                        else {
                            continue;
                        };
                        if *store_object == *object
                            && *store_symbol == *struct_symbol
                            && *store_field == *field_index
                            && analysis.precedes((bi, ii), def_pos)
                            && is_proven_fresh_object(analysis, *object, (bi, ii))
                        {
                            if !analysis.dominates(region_root, bi) {
                                return false;
                            }
                            if let Some(store_local) = operand_local(store_value) {
                                stack.push((store_local, (bi, ii)));
                            }
                        }
                    }
                }
            }
            InstructionKind::IndexLoad {
                object: Operand::Local(object),
                ..
            } => {
                for (bi, block) in function.blocks.iter().enumerate() {
                    for (ii, instruction) in block.instructions.iter().enumerate() {
                        let InstructionKind::IndexStore {
                            object: store_object,
                            value: store_value,
                            ..
                        } = &instruction.kind
                        else {
                            continue;
                        };
                        if *store_object == *object
                            && analysis.precedes((bi, ii), def_pos)
                            && is_proven_fresh_object(analysis, *object, (bi, ii))
                        {
                            if !analysis.dominates(region_root, bi) {
                                return false;
                            }
                            if let Some(store_local) = operand_local(store_value) {
                                stack.push((store_local, (bi, ii)));
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    true
}

/// Stores into one allocation grouped by constant index:
/// each entry is a store position and its value operand.
type IndexStoresByIndex<'a> = HashMap<i128, Vec<((usize, usize), &'a Operand)>>;

/// Whether a candidate operand matches trusted live-operand
/// provenance for every operand shape: places trace to their
/// root, literals trace through copies/moves to their
/// `MakeString` bytes, constants resolve, and indexing,
/// arithmetic, negation, calls, member loads and aggregate
/// constructions trace to their defining instructions and
/// recurse on every sub-operand. There is no wildcard
/// acceptance: opaque shapes never match.
fn operand_matches(
    analysis: &FunctionAnalysis<'_>,
    operand: &Operand,
    expected: &LiveOperand,
    bound: (usize, usize),
    result_local: LocalId,
) -> bool {
    match expected {
        LiveOperand::Opaque => false,
        LiveOperand::Place(root, fields) => operand_local(operand).is_some_and(|local| {
            trace_live_place(analysis, local, bound, result_local).is_some_and(
                |(traced_root, traced_fields)| traced_root == *root && traced_fields == *fields,
            )
        }),
        LiveOperand::Literal(bytes) => {
            let Some(local) = operand_local(operand) else {
                return false;
            };
            let Some((_, _, kind)) = follow_copy_chain(analysis, local, bound) else {
                return false;
            };
            matches!(kind, InstructionKind::MakeString { value, .. } if value.as_bytes() == bytes.as_slice())
        }
        LiveOperand::Bool(expected_value) => {
            let const_value = match operand {
                Operand::Const(value) => Some(value.clone()),
                Operand::Local(local) => {
                    let Some((_, _, kind)) = follow_copy_chain(analysis, *local, bound) else {
                        return false;
                    };
                    match kind {
                        InstructionKind::Const { value, .. } => Some(value.clone()),
                        _ => None,
                    }
                }
            };
            matches!(const_value, Some(yom_types::ConstValue::Bool(value)) if value == *expected_value)
        }
        LiveOperand::Float(expected_bits) => {
            let const_value = match operand {
                Operand::Const(value) => Some(value.clone()),
                Operand::Local(local) => {
                    let Some((_, _, kind)) = follow_copy_chain(analysis, *local, bound) else {
                        return false;
                    };
                    match kind {
                        InstructionKind::Const { value, .. } => Some(value.clone()),
                        _ => None,
                    }
                }
            };
            match const_value {
                Some(yom_types::ConstValue::Float32(value)) => {
                    (value as f64).to_bits() == *expected_bits
                }
                Some(yom_types::ConstValue::Float64(value)) => value.to_bits() == *expected_bits,
                _ => false,
            }
        }
        LiveOperand::Int(value) => resolve_int_operand(analysis, operand, bound) == Some(*value),
        LiveOperand::Index(object_expected, index_expected) => {
            let Some(local) = operand_local(operand) else {
                return false;
            };
            let Some((_, def_pos, kind)) = follow_copy_chain(analysis, local, bound) else {
                return false;
            };
            let InstructionKind::IndexLoad {
                object,
                index,
                length,
                ..
            } = kind
            else {
                return false;
            };
            // Exact extent: a literal/repeat object's load must
            // carry its construction length, not a forged one.
            let extent_ok = match &**object_expected {
                LiveOperand::ArrayLit(elements) => *length == elements.len(),
                LiveOperand::ArrayRepeat(_, count) => *length == *count,
                _ => true,
            };
            extent_ok
                && operand_matches(analysis, object, object_expected, def_pos, result_local)
                && operand_matches(analysis, index, index_expected, def_pos, result_local)
        }
        LiveOperand::Binary(op, left, right) => {
            let mir_op = match op {
                yom_hir::BinaryOp::Add => crate::ir::BinaryOp::Add,
                yom_hir::BinaryOp::Sub => crate::ir::BinaryOp::Sub,
                yom_hir::BinaryOp::Mul => crate::ir::BinaryOp::Mul,
                yom_hir::BinaryOp::Div => crate::ir::BinaryOp::Div,
                yom_hir::BinaryOp::Rem => crate::ir::BinaryOp::Rem,
                yom_hir::BinaryOp::Eq => crate::ir::BinaryOp::Eq,
                yom_hir::BinaryOp::Ne => crate::ir::BinaryOp::Ne,
                yom_hir::BinaryOp::Lt => crate::ir::BinaryOp::Lt,
                yom_hir::BinaryOp::Le => crate::ir::BinaryOp::Le,
                yom_hir::BinaryOp::Gt => crate::ir::BinaryOp::Gt,
                yom_hir::BinaryOp::Ge => crate::ir::BinaryOp::Ge,
                // Logical operands lower to branches, never to a
                // single binary instruction; they cannot occur in
                // a checked length/index operand position.
                yom_hir::BinaryOp::And | yom_hir::BinaryOp::Or => return false,
            };
            let Some(local) = operand_local(operand) else {
                return false;
            };
            let Some((_, def_pos, kind)) = follow_copy_chain(analysis, local, bound) else {
                return false;
            };
            let InstructionKind::Binary {
                op: actual_op,
                lhs,
                rhs,
                ..
            } = kind
            else {
                return false;
            };
            *actual_op == mir_op
                && operand_matches(analysis, lhs, left, def_pos, result_local)
                && operand_matches(analysis, rhs, right, def_pos, result_local)
        }
        LiveOperand::Unary(op, inner) => {
            let Some(local) = operand_local(operand) else {
                return false;
            };
            let Some((_, def_pos, kind)) = follow_copy_chain(analysis, local, bound) else {
                return false;
            };
            let InstructionKind::Unary {
                op: actual_op,
                operand,
                ..
            } = kind
            else {
                return false;
            };
            *actual_op == *op && operand_matches(analysis, operand, inner, def_pos, result_local)
        }
        LiveOperand::Call(target, args) => {
            let Some(local) = operand_local(operand) else {
                return false;
            };
            let Some((_, def_pos, kind)) = follow_copy_chain(analysis, local, bound) else {
                return false;
            };
            let InstructionKind::Call {
                target: actual_target,
                args: actual_args,
                ..
            } = kind
            else {
                return false;
            };
            *actual_target == *target
                && actual_args.len() == args.len()
                && actual_args
                    .iter()
                    .zip(args.iter())
                    .all(|(actual, expected)| {
                        operand_matches(analysis, actual, expected, def_pos, result_local)
                    })
        }
        LiveOperand::Member(object_expected, struct_symbol, field_index) => {
            let Some(local) = operand_local(operand) else {
                return false;
            };
            let Some((_, def_pos, kind)) = follow_copy_chain(analysis, local, bound) else {
                return false;
            };
            let InstructionKind::FieldLoad {
                object,
                struct_symbol: actual_symbol,
                field_index: actual_field,
                ..
            } = kind
            else {
                return false;
            };
            *actual_symbol == *struct_symbol
                && *actual_field == *field_index
                && operand_matches(analysis, object, object_expected, def_pos, result_local)
        }
        LiveOperand::StructLit(symbol, fields) => {
            let Some(local) = operand_local(operand) else {
                return false;
            };
            let Some((alloc_local, _, kind)) = follow_copy_chain(analysis, local, bound) else {
                return false;
            };
            let InstructionKind::StructAlloc {
                struct_symbol: actual_symbol,
                ..
            } = kind
            else {
                return false;
            };
            if *actual_symbol != *symbol {
                return false;
            }
            // Unambiguous single initialization per field (as
            // lowering guarantees): exactly one proven-fresh
            // store per expected field, with a matching value.
            // A merely existential earlier store overwritten by
            // a later one does not match.
            let candidates = fresh_store_candidates(analysis, alloc_local, bound);
            fields.iter().all(|(field_index, expected)| {
                let mut matching = candidates
                    .iter()
                    .filter(|store| store.key == FreshStoreKey::Field(*symbol, *field_index));
                let Some(store) = matching.next() else {
                    return false;
                };
                if matching.next().is_some() {
                    return false;
                }
                let InstructionKind::FieldStore { value, .. } = store.kind else {
                    return false;
                };
                operand_matches(analysis, value, expected, store.pos, result_local)
            })
        }
        LiveOperand::EnumLit(symbol, variant_index, args) => {
            let Some(local) = operand_local(operand) else {
                return false;
            };
            let Some((alloc_local, _, kind)) = follow_copy_chain(analysis, local, bound) else {
                return false;
            };
            let InstructionKind::EnumAlloc {
                enum_symbol: actual_symbol,
                variant_index: actual_variant,
                ..
            } = kind
            else {
                return false;
            };
            if *actual_symbol != *symbol || *actual_variant != *variant_index {
                return false;
            }
            // Unambiguous single initialization per payload
            // position, as for struct fields above.
            let candidates = fresh_store_candidates(analysis, alloc_local, bound);
            args.iter().enumerate().all(|(position, expected)| {
                let mut matching = candidates
                    .iter()
                    .filter(|store| store.key == FreshStoreKey::EnumField(position));
                let Some(store) = matching.next() else {
                    return false;
                };
                if matching.next().is_some() {
                    return false;
                }
                let InstructionKind::EnumFieldStore { value, .. } = store.kind else {
                    return false;
                };
                operand_matches(analysis, value, expected, store.pos, result_local)
            })
        }
        LiveOperand::ArrayLit(elements) => {
            let Some(local) = operand_local(operand) else {
                return false;
            };
            let Some((alloc_local, _, kind)) = follow_copy_chain(analysis, local, bound) else {
                return false;
            };
            let InstructionKind::ArrayAlloc {
                length: alloc_length,
                ..
            } = kind
            else {
                return false;
            };
            if *alloc_length != elements.len() {
                return false;
            }
            // Exact construction: one store per position, each
            // at its constant index with a matching value —
            // swapped, missing or duplicated stores all fail.
            let mut by_index: IndexStoresByIndex<'_> = HashMap::new();
            for (bi, block) in analysis.function.blocks.iter().enumerate() {
                for (ii, instruction) in block.instructions.iter().enumerate() {
                    let InstructionKind::IndexStore {
                        object,
                        index,
                        value,
                        ..
                    } = &instruction.kind
                    else {
                        continue;
                    };
                    if *object == alloc_local && analysis.precedes((bi, ii), bound) {
                        let Some(index_value) = resolve_int_operand(analysis, index, (bi, ii))
                        else {
                            return false;
                        };
                        by_index
                            .entry(index_value)
                            .or_default()
                            .push(((bi, ii), value));
                    }
                }
            }
            by_index.len() == elements.len()
                && elements.iter().enumerate().all(|(position, expected)| {
                    let Some(entries) = by_index.get(&(position as i128)) else {
                        return false;
                    };
                    entries.len() == 1
                        && operand_matches(
                            analysis,
                            entries[0].1,
                            expected,
                            entries[0].0,
                            result_local,
                        )
                })
        }
        LiveOperand::ArrayRepeat(value_expected, count) => {
            let Some(local) = operand_local(operand) else {
                return false;
            };
            let Some((alloc_local, _, kind)) = follow_copy_chain(analysis, local, bound) else {
                return false;
            };
            let InstructionKind::ArrayAlloc {
                length: alloc_length,
                ..
            } = kind
            else {
                return false;
            };
            if *alloc_length != *count {
                return false;
            }
            // Exact extent: one store per index in `0..count`,
            // each with a matching value.
            let mut by_index: IndexStoresByIndex<'_> = HashMap::new();
            for (bi, block) in analysis.function.blocks.iter().enumerate() {
                for (ii, instruction) in block.instructions.iter().enumerate() {
                    let InstructionKind::IndexStore {
                        object,
                        index,
                        value,
                        ..
                    } = &instruction.kind
                    else {
                        continue;
                    };
                    if *object == alloc_local && analysis.precedes((bi, ii), bound) {
                        let Some(index_value) = resolve_int_operand(analysis, index, (bi, ii))
                        else {
                            return false;
                        };
                        by_index
                            .entry(index_value)
                            .or_default()
                            .push(((bi, ii), value));
                    }
                }
            }
            by_index.len() == *count
                && (0..*count).all(|position| {
                    let Some(entries) = by_index.get(&(position as i128)) else {
                        return false;
                    };
                    entries.len() == 1
                        && operand_matches(
                            analysis,
                            entries[0].1,
                            value_expected,
                            entries[0].0,
                            result_local,
                        )
                })
        }
    }
}

fn verify_capture(analysis: &FunctionAnalysis<'_>, row: &CaptureRow, verifier: &mut Verifier) {
    let function = analysis.function;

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
    // The call result local is written exactly once — by this
    // call — and is a plain non-mutable temporary. Any second
    // definition (or a forged mutable temporary) could overwrite
    // the observed entry length before the capture copy reads it.
    if definition_count(function, call_dest) != 1
        || function
            .locals
            .get(call_dest.index())
            .is_none_or(|local| local.mutable)
    {
        capture_fail(
            verifier,
            row,
            "the capture call result local is redefined or mutable; the entry \
             observation can be overwritten before it is captured",
        );
        return;
    }
    if call_args.len() != 1 {
        capture_fail(
            verifier,
            row,
            "the capture call must take exactly one argument",
        );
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
        trace_source(analysis, source_local, (call_block, call_index))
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

    // The entry source must be unchanged on every reachable
    // path to the capture, independently of candidate spans.
    // Pure entry work never mutates, so the scan is outright
    // and destination-blind: before the call, no instruction
    // may define or consume the traced parameter, unpack or
    // drop it, exclusively borrow anything, or call anything
    // other than a length observation or a plain user function
    // (checked helpers, whose read-only arguments carry no
    // exclusive borrow — any `BorrowMut` is already rejected
    // above). Stores are the one conditional case: they are
    // legal only as proven fresh aggregate initialization
    // (object traced through a unique definition chain to a
    // fresh allocation); every other store — into the source,
    // an ambiguous alias, or an unknown object — is rejected,
    // never treated as safe by default.
    {
        let param_local = function.params[row.param_index];
        let capture_pos = (call_block, call_index);
        let can_reach_capture = analysis.blocks_that_can_reach(call_block);
        let mut entry_mutated = false;
        'scan: for (block_index, block) in function.blocks.iter().enumerate() {
            if !analysis.reachable[block_index] {
                continue;
            }
            for (instruction_index, instruction) in block.instructions.iter().enumerate() {
                let pos = (block_index, instruction_index);
                if !may_execute_before(analysis, pos, capture_pos, &can_reach_capture) {
                    continue;
                }
                let mutated = instruction_defines(&instruction.kind, param_local)
                    || matches!(
                        &instruction.kind,
                        InstructionKind::Move { source, .. } if *source == param_local
                    )
                    || matches!(
                        &instruction.kind,
                        InstructionKind::Drop { local } if *local == param_local
                    )
                    || matches!(
                        &instruction.kind,
                        InstructionKind::EnumUnpack { object, .. } if *object == param_local
                    )
                    || matches!(&instruction.kind, InstructionKind::BorrowMut { .. })
                    || matches!(
                        &instruction.kind,
                        InstructionKind::Call { target, .. }
                            if !matches!(
                                target,
                                CallTarget::BufferLen
                                    | CallTarget::StringLen
                                    | CallTarget::Function(_)
                            )
                    )
                    || matches!(
                        &instruction.kind,
                        InstructionKind::FieldStore { object, .. }
                        | InstructionKind::EnumFieldStore { object, .. }
                        | InstructionKind::IndexStore { object, .. }
                            if !is_proven_fresh_object(analysis, *object, pos)
                    );
                if mutated {
                    entry_mutated = true;
                    break 'scan;
                }
            }
        }
        if entry_mutated {
            capture_fail(
                verifier,
                row,
                "the entry source place is mutated before the capture call; \
                 the captured length is not the entry length",
            );
            return;
        }
    }

    // The entry copy of the call result into the capture local,
    // exactly once at the trusted `old(...)` span, immediately
    // after the call in the same entry block: no intervening
    // instruction may run an effect (or overwrite anything)
    // between observing the entry length and snapshotting it.
    let mut copies = Vec::new();
    for (block_index, block) in function.blocks.iter().enumerate() {
        for (instruction_index, instruction) in block.instructions.iter().enumerate() {
            if let InstructionKind::Copy { dest, source } = &instruction.kind
                && operand_local(source) == Some(call_dest)
                && instruction.span == row.old_span
                && block_index == call_block
                && instruction_index == call_index + 1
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
             `old(...)` span immediately after the call, before any other effect",
        );
        return;
    }
    let (copy_block, copy_index, capture_local) = copies[0];
    if !analysis.reachable[copy_block] {
        capture_fail(verifier, row, "the capture copy is in an unreachable block");
        return;
    }
    // An entry capture block is never on a reachable cycle in
    // valid lowering (loops live downstream of it): an intact
    // call+copy pair moved into a loop header (including a
    // self-edge) would observe post-effect state on later
    // iterations and is rejected here.
    if analysis.block_on_cycle(call_block) {
        capture_fail(
            verifier,
            row,
            "the capture block is on a reachable cycle; an entry capture moved \
             into a loop header does not observe entry state",
        );
        return;
    }
    // The capture local likewise is written exactly once — by
    // that entry copy — and is a plain non-mutable temporary, so
    // no later body effect can rewrite the entry value the
    // postcondition observes.
    if definition_count(function, capture_local) != 1 {
        capture_fail(
            verifier,
            row,
            "the capture local is redefined after its entry copy; the captured \
             entry value can be overwritten before the postcondition reads it",
        );
        return;
    }
    match function.locals.get(capture_local.index()) {
        Some(local) if local.ty == Type::int() && !local.mutable => {}
        _ => {
            capture_fail(
                verifier,
                row,
                "the capture local must be a non-mutable `int` temporary",
            );
            return;
        }
    }

    // The capture is an entry capture: adjacency alone would
    // still accept the intact call+copy pair moved after a body
    // effect in the same block, observing post-effect state.
    // The trusted HIR body boundary separates the legitimate
    // entry region (receiver/parameter invariants and
    // preconditions, whose spans lie outside every body
    // statement) from body effects inside it: the capture must
    // strictly precede every reachable body effect, and its
    // block must dominate every reachable normal exit, so no
    // exit — including a guarded clause's eager capture — can
    // bypass it.
    let exits_bypass_capture = function
        .blocks
        .iter()
        .enumerate()
        .any(|(block_index, block)| {
            matches!(block.terminator.kind, TerminatorKind::Return { .. })
                && analysis.reachable[block_index]
                && !analysis.dominates(call_block, block_index)
        });
    if exits_bypass_capture {
        capture_fail(
            verifier,
            row,
            "a reachable normal exit is not dominated by the entry capture; \
             the capture can be bypassed on that exit",
        );
        return;
    }
    let body_effect_before_capture =
        function
            .blocks
            .iter()
            .enumerate()
            .any(|(block_index, block)| {
                analysis.reachable[block_index]
                    && block.instructions.iter().enumerate().any(
                        |(instruction_index, instruction)| {
                            is_body_effect(&instruction.kind)
                                && row.body_spans.iter().any(|body_span| {
                                    instruction.span.file() == body_span.file()
                                        && instruction.span.start() >= body_span.start()
                                        && instruction.span.end() <= body_span.end()
                                })
                                && !analysis.precedes(
                                    (call_block, call_index),
                                    (block_index, instruction_index),
                                )
                        },
                    )
            });
    if body_effect_before_capture {
        capture_fail(
            verifier,
            row,
            "a body effect executes before the entry capture; the captured length \
             is not the entry length",
        );
        return;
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
    // A use counts only where it can actually be observed: on a
    // reachable path that can still reach a reachable normal
    // exit. Dead-block decoy uses do not satisfy the obligation.
    // When no normal exit is reachable at all (for example a
    // non-terminating void body under an unreachable shared
    // exit), any use keeps the obligation — the postcondition
    // never runs either way.
    let any_reachable_exit = function.blocks.iter().enumerate().any(|(index, block)| {
        matches!(block.terminator.kind, TerminatorKind::Return { .. }) && analysis.reachable[index]
    });
    let has_live_use = uses.iter().any(|use_position| {
        analysis.reachable[use_position.0]
            && (!any_reachable_exit || analysis.can_reach_return[use_position.0])
    });
    if !has_live_use {
        capture_fail(
            verifier,
            row,
            "the capture local has no reachable use on a path to a normal exit; \
             the predicate does not observe the entry capture",
        );
        return;
    }
    // Reachable uses must be dominated by the entry copy; uses
    // in unreachable blocks (for example a shared exit path no
    // return can reach) never execute and keep only the
    // structural checks, exactly as elsewhere in the verifier.
    if uses.iter().any(|use_position| {
        analysis.reachable[use_position.0]
            && !analysis.precedes((copy_block, copy_index), *use_position)
    }) {
        capture_fail(
            verifier,
            row,
            "a use of the capture local is not dominated by its entry copy",
        );
        return;
    }
    // The captured value must actually feed this clause's
    // postcondition trap predicate (backward slice from the
    // trap condition), not merely be used somewhere reachable:
    // a constant-substituted predicate with a decoy copy in
    // the body or the shared exit does not satisfy this row.
    // When no normal exit is reachable the postcondition never
    // runs and the dependency check is vacuous — but trap
    // uniqueness is not: exactly one effective trap block at
    // this clause span may exist, reachable or not, so a fake
    // sibling trap cannot feed the slice while the real
    // predicate is replaced with a constant.
    let trap_blocks = trap_blocks_for(function, row.clause_span);
    if trap_blocks.len() != 1 {
        capture_fail(
            verifier,
            row,
            format!(
                "expected exactly one effective postcondition trap for this clause, found {}",
                trap_blocks.len()
            ),
        );
        return;
    }
    if any_reachable_exit && !value_feeds_trap(analysis, capture_local, &trap_blocks) {
        capture_fail(
            verifier,
            row,
            "the captured value does not feed its postcondition trap predicate; \
             the predicate does not observe the entry capture",
        );
    }
}

/// Traces a live observation argument back through the unique
/// dominating `Copy`/`Move`/`FieldLoad` chain to its trusted
/// root: a parameter local or the actual result local.
fn trace_live_place(
    analysis: &FunctionAnalysis<'_>,
    source: LocalId,
    bound: (usize, usize),
    result_local: LocalId,
) -> Option<(LiveRoot, Vec<(SymbolId, usize)>)> {
    let function = analysis.function;
    let mut fields_reversed = Vec::new();
    let mut current = source;
    let mut bound = bound;
    let mut visited: HashSet<LocalId> = HashSet::new();
    loop {
        if current == result_local {
            fields_reversed.reverse();
            return Some((LiveRoot::Result, fields_reversed));
        }
        if let Some(position) = function.params.iter().position(|param| *param == current) {
            fields_reversed.reverse();
            return Some((LiveRoot::Param(position), fields_reversed));
        }
        if !visited.insert(current) {
            return None;
        }
        let mut definitions = Vec::new();
        for (block_index, block) in function.blocks.iter().enumerate() {
            for (instruction_index, instruction) in block.instructions.iter().enumerate() {
                if instruction_defines(&instruction.kind, current)
                    && analysis.precedes((block_index, instruction_index), bound)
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

/// The shared exit can still evaluate other contracts and invariants,
/// construct and retire their temporaries, and finally drop take parameters.
/// A body owner, however, cannot be retired there. Check provenance even
/// when a moved instruction has been given a clause span.
fn late_body_effect(
    analysis: &FunctionAnalysis<'_>,
    row: &GuardRow,
    helpers: &HashSet<SymbolId>,
    dispatch: usize,
    pos: (usize, usize),
) -> bool {
    let function = analysis.function;
    let instruction = &function.blocks[pos.0].instructions[pos.1];
    let in_body = |span: SourceSpan| {
        row.body_spans.iter().any(|body| {
            span.file() == body.file() && span.start() >= body.start() && span.end() <= body.end()
        })
    };
    if is_body_effect(&instruction.kind) && in_body(instruction.span) {
        return true;
    }
    match &instruction.kind {
        InstructionKind::BorrowMut { .. }
        | InstructionKind::IterNext { .. }
        | InstructionKind::IterWriteBack { .. }
        | InstructionKind::EnumUnpack { .. } => true,
        InstructionKind::Call { target, .. } => match target {
            CallTarget::BufferLen | CallTarget::StringLen => false,
            CallTarget::Function(symbol) => !helpers.contains(symbol),
            _ => true,
        },
        InstructionKind::FieldStore { object, .. }
        | InstructionKind::EnumFieldStore { object, .. }
        | InstructionKind::IndexStore { object, .. } => {
            !fresh_object_after(analysis, *object, pos, Some(dispatch))
        }
        InstructionKind::Drop { local } => {
            let Some(slot) = function.locals.get(local.index()) else {
                return true;
            };
            if function.params.contains(local) {
                return slot.param_mode != crate::ParamMode::Take;
            }
            if slot.span.is_some_and(in_body) {
                return true;
            }
            // Conditional cleanup can join paths on which a temporary
            // was never created. Require all its reachable definitions
            // to be exit work, not one definition dominating the drop.
            let mut defined = false;
            for (index, block) in function.blocks.iter().enumerate() {
                if analysis.reachable[index]
                    && block
                        .instructions
                        .iter()
                        .any(|inst| instruction_defines(&inst.kind, *local))
                {
                    if index == dispatch || !analysis.dominates(dispatch, index) {
                        return true;
                    }
                    defined = true;
                }
            }
            !defined
        }
        _ => false,
    }
}

/// Work backwards from returns. A cleanup suffix consists only of
/// conditional take drops, flag clears and control flow to return.
/// Require *all* successors to qualify, so a cycle, dispatch or possible
/// trap (including a later unconditional clause) ends the suffix. Check
/// instruction positions too: the dispatch block itself is not final.
fn take_drops_are_final(analysis: &FunctionAnalysis<'_>) -> bool {
    let function = analysis.function;
    let take_drop = |kind: &InstructionKind| {
        matches!(kind, InstructionKind::Drop { local }
            if function.params.contains(local)
                && function.locals.get(local.index())
                    .is_some_and(|slot| slot.param_mode == crate::ParamMode::Take))
    };
    let cleanup = |inst: &crate::Instruction| {
        take_drop(&inst.kind)
            || matches!(
                inst.kind,
                InstructionKind::Const {
                    value: yom_types::ConstValue::Bool(false),
                    ..
                }
            )
    };
    let mut pending = Vec::new();
    let mut remaining = Vec::with_capacity(function.blocks.len());
    for (index, block) in function.blocks.iter().enumerate() {
        if matches!(block.terminator.kind, TerminatorKind::Return { .. }) {
            pending.push(index);
        }
        remaining.push(terminator_successors(&block.terminator).len());
    }
    let mut final_terminator = vec![false; function.blocks.len()];
    while let Some(index) = pending.pop() {
        let block = &function.blocks[index];
        if !matches!(
            block.terminator.kind,
            TerminatorKind::Return { .. }
                | TerminatorKind::Goto { .. }
                | TerminatorKind::Branch { .. }
        ) {
            continue;
        }
        final_terminator[index] = true;
        if block.instructions.iter().all(cleanup) {
            for &pred in &analysis.predecessors[index] {
                remaining[pred] -= 1;
                if remaining[pred] == 0 {
                    pending.push(pred);
                }
            }
        }
    }
    function.blocks.iter().enumerate().all(|(index, block)| {
        if !analysis.reachable[index] {
            return true;
        }
        let Some(first) = block
            .instructions
            .iter()
            .position(|inst| take_drop(&inst.kind))
        else {
            return true;
        };
        final_terminator[index] && block.instructions[first..].iter().all(cleanup)
    })
}

fn verify_guard(
    analysis: &FunctionAnalysis<'_>,
    row: &GuardRow,
    helpers: &HashSet<SymbolId>,
    verifier: &mut Verifier,
) {
    let function = analysis.function;
    if !take_drops_are_final(analysis) {
        guard_fail(
            verifier,
            row,
            "a take parameter drops before final post-contract cleanup",
        );
        return;
    }
    // The dispatch for this clause, exactly once at its span.
    let mut dispatches = Vec::new();
    for (block_index, block) in function.blocks.iter().enumerate() {
        if let TerminatorKind::EnumDispatch {
            object,
            enum_symbol,
            edges,
        } = &block.terminator.kind
            && block.terminator.span == row.clause_span
        {
            dispatches.push((block_index, object.clone(), *enum_symbol, edges.clone()));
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
    let (dispatch_block, object, enum_symbol, edges) =
        dispatches.into_iter().next().expect("one dispatch");
    // A kept-but-unreachable dispatch guards nothing: it must
    // lie on every normal exit path (checked below), starting
    // with being reachable at all.
    if !analysis.reachable[dispatch_block] {
        guard_fail(
            verifier,
            row,
            "the outcome dispatch is unreachable; every normal exit bypasses the guard",
        );
        return;
    }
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
    if result_locals.is_empty() || result_locals.iter().any(|local| *local != result_locals[0]) {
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
            guard_fail(
                verifier,
                row,
                "the actual result local type differs from the return type",
            );
            return;
        }
    }

    // The dispatch must dominate every reachable normal exit:
    // no return may be reached without passing through it, so
    // detaching the dispatch block while keeping the predicate
    // (a kept-but-bypassed guard) cannot satisfy this row.
    let exits_bypass_dispatch = function
        .blocks
        .iter()
        .enumerate()
        .any(|(block_index, block)| {
            matches!(block.terminator.kind, TerminatorKind::Return { .. })
                && analysis.reachable[block_index]
                && !analysis.dominates(dispatch_block, block_index)
        });
    if exits_bypass_dispatch {
        guard_fail(
            verifier,
            row,
            "a reachable normal exit is not dominated by the outcome dispatch; \
             the guard is bypassed on that exit",
        );
        return;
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
    // Target dominance implies edge dominance only if this exact edge
    // is the sole reachable entrance (including implicit function entry).
    // A backedge through the dispatch would also repeat the check.
    if selected_target == 0
        || selected_target == other_target
        || analysis.predecessors[selected_target]
            .iter()
            .any(|&pred| analysis.reachable[pred] && pred != dispatch_block)
        || analysis.block_on_cycle(dispatch_block)
    {
        guard_fail(
            verifier,
            row,
            "the selected predicate has an alternate entry or re-enters the dispatch",
        );
        return;
    }
    let trap_blocks = trap_blocks_for(function, row.clause_span);
    if trap_blocks.len() != 1 {
        guard_fail(
            verifier,
            row,
            format!(
                "expected exactly one effective postcondition trap for the guarded \
                 clause, found {}",
                trap_blocks.len()
            ),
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
        return;
    }

    // The selected edge must dominate the guarded check itself:
    // every path to the trap (and to each live, post-state
    // length observation in this predicate) must enter through
    // the selected target block. Eager `old(...)` captures are
    // excluded — they are evaluated at entry, before the guard,
    // by design — but no other entry into the predicate may
    // bypass the selected edge.
    if trap_blocks
        .iter()
        .any(|trap_block| !analysis.dominates(selected_target, *trap_block))
    {
        guard_fail(
            verifier,
            row,
            "the selected-variant edge does not dominate the guarded predicate trap; \
             the predicate can be entered without the selected edge",
        );
        return;
    }
    // Every trusted live occurrence must be present exactly
    // once (by trusted span and target, never by a candidate
    // span alone), in a reachable block dominated by the
    // selected edge, reading its trusted operand provenance
    // and feeding the trap predicate. Deleting, duplicating,
    // retargeting or bypassing a
    // live observation — under a capture span or any forged
    // span — therefore fails here, while eager `old(...)`
    // captures stay bound (and entry-evaluated) separately.
    for occurrence in &row.live {
        let mut found = Vec::new();
        for (block_index, block) in function.blocks.iter().enumerate() {
            for (instruction_index, instruction) in block.instructions.iter().enumerate() {
                if let InstructionKind::Call {
                    dest: Some(dest),
                    target,
                    args,
                } = &instruction.kind
                    && *target == occurrence.target
                    && instruction.span == occurrence.call_span
                {
                    found.push((block_index, instruction_index, *dest, args.clone()));
                }
            }
        }
        if found.len() != 1 {
            guard_fail(
                verifier,
                row,
                format!(
                    "expected exactly one live length observation at its trusted span \
                     in function `{}`, found {}",
                    function.name,
                    found.len()
                ),
            );
            return;
        }
        let (call_block, call_index, call_dest, call_args) =
            found.into_iter().next().expect("one live occurrence");
        if !analysis.reachable[call_block]
            || !analysis.dominates(selected_target, call_block)
            || analysis.block_on_cycle(call_block)
        {
            guard_fail(
                verifier,
                row,
                "a live length observation is unreachable or not dominated by the \
                 selected-variant edge; the predicate can be entered without it",
            );
            return;
        }
        if definition_count(function, call_dest) != 1 {
            guard_fail(
                verifier,
                row,
                "a live length observation result local is redefined; its value \
                 can be replaced after observation",
            );
            return;
        }
        let operand_ok = call_args.len() == 1
            && operand_matches(
                analysis,
                &call_args[0],
                &occurrence.operand,
                (call_block, call_index),
                result_local,
            );
        if !operand_ok {
            guard_fail(
                verifier,
                row,
                "a live length observation reads a different operand than its \
                 trusted provenance",
            );
            return;
        }
        if !operand_chain_in_region(
            analysis,
            &call_args[0],
            (call_block, call_index),
            result_local,
            selected_target,
        ) {
            guard_fail(
                verifier,
                row,
                "a live length observation operand chain was evaluated outside \
                 the selected edge; it may be a stale entry copy",
            );
            return;
        }
        // The observed value must actually feed this clause's
        // trap predicate (backward slice from the trap
        // condition), not merely exist under the selected edge:
        // a dead live call whose result the predicate replaces
        // with a constant does not satisfy this row.
        if !value_feeds_trap(analysis, call_dest, &trap_blocks) {
            guard_fail(
                verifier,
                row,
                "a live length observation result does not feed the guarded \
                 predicate trap; the predicate does not observe it",
            );
            return;
        }
    }

    // The dispatched-on result may not be replaced after the
    // dispatch: on every path leaving the dispatch block (other
    // than instructions before its terminator in that block),
    // no definition, store, unpack or drop may rewrite the
    // actual result local whose tag was just guarded.
    let after_dispatch = reachable_from(function, dispatch_block);
    if after_dispatch.iter().any(|&index| {
        index != dispatch_block
            && (0..function.blocks[index].instructions.len())
                .any(|i| late_body_effect(analysis, row, helpers, dispatch_block, (index, i)))
    }) {
        guard_fail(
            verifier,
            row,
            "body effects or body cleanup can execute after the outcome dispatch",
        );
        return;
    }
    let result_replaced = function
        .blocks
        .iter()
        .enumerate()
        .any(|(block_index, block)| {
            block_index != dispatch_block
                && after_dispatch.contains(&block_index)
                && block.instructions.iter().any(|instruction| {
                    instruction_defines(&instruction.kind, result_local)
                        || matches!(
                            &instruction.kind,
                            InstructionKind::FieldStore { object, .. }
                            | InstructionKind::EnumFieldStore { object, .. }
                            | InstructionKind::IndexStore { object, .. }
                            | InstructionKind::EnumUnpack { object, .. }
                                if *object == result_local
                        )
                        || matches!(
                            &instruction.kind,
                            InstructionKind::Drop { local } if *local == result_local
                        )
                })
        });
    if result_replaced {
        guard_fail(
            verifier,
            row,
            "the actual result local is replaced after the outcome dispatch; \
             the returned tag can differ from the guarded tag",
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
        InstructionKind::FieldStore { object, value, .. } => {
            out.push(*object);
            collect_operand_uses(value, out);
        }
        InstructionKind::EnumFieldStore { object, value, .. } => {
            out.push(*object);
            collect_operand_uses(value, out);
        }
        InstructionKind::EnumUnpack { object, .. } => out.push(*object),
        InstructionKind::ArrayAlloc { .. } => {}
        InstructionKind::IndexLoad { object, index, .. } => {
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
