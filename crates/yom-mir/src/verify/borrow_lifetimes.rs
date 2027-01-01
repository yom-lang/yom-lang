//! Reachable borrow-lifetime analysis for handle projections (P3.03),
//! plus the same-call exclusive-alias check (P3.04) and the
//! borrow-escape checks (P3.05).
//!
//! A `FieldLoad`/`IndexLoad` whose destination type is a handle
//! (string, buffer, struct or array — including a Copy aggregate,
//! whose payload is still a handle slot) copies the owner's handle
//! into the destination local: the destination is a dependent view
//! of the object it was loaded from, not an independent value.
//! Scalar loads copy the scalar itself, and `Copy`/`Clone` deep-copy
//! heap values on both backends, so those destinations are
//! independent snapshots. Provenance is derived from the load
//! instructions themselves, never from the trusted `is_borrowed`
//! metadata flag.
//!
//! The analysis is a forward may-analysis over the reachable CFG:
//! every local carries the set of owner locals it may depend on
//! (`roots`) and whether it may already be expired on some reaching
//! path (`expired`). Joins take the union of roots and the
//! disjunction of expiry, so a view that is stale on one predecessor
//! (a branch, or a loop back edge) is rejected at a later use even
//! though it is still live on another predecessor. Expiry is sticky
//! per local: reinitialising an owner does not resurrect views
//! loaded from its previous value, because expiry is recorded on
//! the view local, not recomputed from the owner's current state.
//! Redefining a local (a fresh load, a move destination, ...) kills
//! its old provenance before the new one is installed, which is
//! what makes a reload in a loop body valid on the next iteration.
//!
//! Invalidation is conservative at whole-root granularity (the
//! alias unit of ADR-005 `INV-BORROW-2`): consuming a local (move
//! source, drop, consumed store value, `take` argument), replacing
//! a slot (any destination write, a field/element store into a
//! container, an ordinary `mut` call argument whose slot the
//! callee may replace, or a `mut self`/`buffer_push` target whose
//! contents the callee may replace) expires every view that
//! depends on the affected local or on one of its roots. The
//! trusted `std.env` intrinsics (ADR-029) follow the same rule from
//! `EnvOp::modes`: `append`'s `mut` slot 0 and `take` slot 1
//! replace/consume (its `mut` argument may be replaced through the
//! ordinary call path), while the read slots of `count`/`at` leave
//! views live. A plain owner local itself is not a view, so it
//! stays usable after a mutating call through it, and a fresh load
//! from it after the call is a new, live view. `Borrow`/`BorrowMut`/`EndBorrow`
//! markers are not uses and have no effect here: `EndBorrow` ends
//! only the callee access window (P3.02), not the projection's
//! lifetime, which ends when its owner is lost.
//!
//! A derived handle (a local whose value still carries view
//! provenance: non-empty roots, or already expired) may only be
//! read: passing it to a `take` or ordinary `mut` parameter, or
//! storing it into a container through a handle-valued
//! field/element store, is rejected at that use, because the
//! callee or container would take over a payload the original
//! owner still points at. A `mut self` receiver is exempt — it
//! never replaces the receiver slot, so projected receivers stay
//! valid — and owned handles (empty roots: owners, moves of
//! owners, copies and clones) pass and store freely.
//!
//! Exclusive mutation (P3.04) reuses the same reachable states: for
//! each local `l` its alias set is `A(l) = {l} union roots(l)`. Two
//! distinct local operands of one reachable `Call` are rejected with
//! `E9000` at the call when their alias sets intersect and at least
//! one operand is exclusive (`Mut`, `MutReceiver` or `Take` in the
//! resolved signature — for `std.env` intrinsics, in
//! `EnvOp::modes`, so both `append` operands are exclusive and the
//! read operands of `count`/`at` never are — or argument 0 of
//! `buffer_push`). A view that
//! merely exists but is not an operand of the call is not a
//! conflict, read/read pairs and disjoint roots stay valid, and
//! unknown signatures, operands beyond the signature and invalid
//! local ids are skipped (the structural verifier reports those).
//! This is verifier-only: the source checker keeps reporting
//! `E2021` for user programs, and the P3.02 markers and P3.03
//! expiry checks above are unchanged. A derived handle passed to
//! an ordinary `mut`/`take` parameter is still rejected by the
//! expiry rules, while a `MutReceiver` is exempt there but counts
//! as exclusive for this same-call check.
//!
//! Borrow escapes (P3.05) reuse the same reachable states at
//! function exits and at `Drop` instructions. A reachable
//! `Return Some(local)` whose local is expired keeps the P3.03
//! expiry diagnostic, while a still-live local with non-empty
//! roots is rejected at the `Return` with a distinct live-view
//! escape diagnostic, because the caller would receive a payload
//! still owned by a callee local. At every reachable `Return`
//! (including `Return None`) an exclusive (`Mut`/`MutReceiver`)
//! parameter slot that is derived or expired is rejected, because
//! copy-back of that slot to the caller would escape the view;
//! an unused live local view by itself is not rejected at a void
//! return. Dropping a derived handle local is rejected at the
//! `Drop`, because dropping a view would free its owner's
//! payload; owner locals have empty roots and keep their normal
//! cleanup. The structural counterpart — returning a borrowed
//! handle parameter local directly — lives in `verify_terminator`
//! (see `verify.rs`) and applies to unreachable blocks as well,
//! like the other structural return checks; `Take` parameters and
//! scalar parameters are exempt there. Owned returns (fresh
//! `MakeString`/`StructAlloc`/`ArrayAlloc` values, `Copy`/`Clone`
//! snapshots, moves of owners, `take` parameters and scalar
//! results) carry empty roots and stay valid, as do
//! Copy-aggregate projections that valid lowering materialises
//! through a `Copy` temporary before returning them.
//!
//! Reachability and guarded-drop pruning are shared with the
//! definite-initialisation flow: the caller passes the successors
//! that flow proved reachable (a branch on a statically known
//! drop flag keeps only the taken edge), and blocks with no flow
//! state are unreachable and unchecked here. All indices are
//! guarded through `locals.get(...)`; malformed locals, blocks,
//! struct symbols and field indices simply contribute no
//! provenance and no diagnostics from this pass (the structural
//! verifier reports them). Roots only grow and expiry only flips
//! false-to-true at joins, and each local has finitely many
//! possible roots, so the worklist reaches a fixpoint without
//! enumerating paths.

use std::collections::{BTreeSet, HashMap, VecDeque};

use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_hir::CallTarget;
use yom_resolve::SymbolId;
use yom_source::SourceSpan;
use yom_types::Type;

use crate::ir::{
    InstructionKind, LocalId, MirEnum, MirFunction, MirStruct, Operand, ParamMode, Terminator,
    TerminatorKind,
};

use super::{FunctionSig, NominalMaps, instruction_dest, needs_drop_type, store_consumes_type};

/// Per-local borrowed-projection state at one program point.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct BorrowState {
    /// Owner locals each local's current value may depend on.
    roots: Vec<BTreeSet<usize>>,
    /// Whether the local may be an expired projection on some path.
    expired: Vec<bool>,
}

impl BorrowState {
    fn new(local_count: usize) -> Self {
        Self {
            roots: vec![BTreeSet::new(); local_count],
            expired: vec![false; local_count],
        }
    }

    fn roots_of(&self, index: usize) -> &BTreeSet<usize> {
        static EMPTY: BTreeSet<usize> = BTreeSet::new();
        self.roots.get(index).unwrap_or(&EMPTY)
    }
}

fn lifetime_error(span: SourceSpan, message: String) -> Diagnostic {
    Diagnostic::error(
        DiagnosticCode::INVALID_MIR,
        format!("internal compiler error: invalid MIR: {}", message),
    )
    .with_span(span)
}

fn valid_local(function: &MirFunction, local: LocalId) -> Option<usize> {
    function.locals.get(local.index()).map(|_| local.index())
}

fn local_type(function: &MirFunction, local: LocalId) -> Option<Type> {
    function.locals.get(local.index()).map(|entry| entry.ty)
}

fn operand_local_index(function: &MirFunction, operand: &Operand) -> Option<usize> {
    match operand {
        Operand::Local(local) => valid_local(function, *local),
        Operand::Const(_) => None,
    }
}

/// Whether values written to `dest` are handle slots that can carry
/// projection provenance: string/buffer handles and struct/array
/// payloads (Copy aggregates included). Scalar destinations are
/// snapshots by value and never carry provenance.
fn dest_is_handle(function: &MirFunction, dest: LocalId, fallback: Option<Type>) -> bool {
    local_type(function, dest)
        .or(fallback)
        .is_some_and(needs_drop_type)
}

fn operand_uses(operand: &Operand, context: &'static str) -> Vec<(LocalId, &'static str)> {
    match operand {
        Operand::Local(local) => vec![(*local, context)],
        Operand::Const(_) => Vec::new(),
    }
}

/// The local reads performed by one instruction, for the expiry
/// check. Borrow markers are representation only (P3.02) and are
/// deliberately not uses.
fn instruction_uses(kind: &InstructionKind) -> Vec<(LocalId, &'static str)> {
    match kind {
        InstructionKind::Const { .. }
        | InstructionKind::MakeString { .. }
        | InstructionKind::StructAlloc { .. }
        | InstructionKind::EnumAlloc { .. }
        | InstructionKind::ArrayAlloc { .. }
        | InstructionKind::Borrow { .. }
        | InstructionKind::BorrowMut { .. }
        | InstructionKind::EndBorrow { .. } => Vec::new(),
        InstructionKind::Copy { source, .. } => operand_uses(source, "copy source"),
        InstructionKind::Move { source, .. } => vec![(*source, "move source")],
        InstructionKind::Drop { local } => vec![(*local, "drop")],
        InstructionKind::FieldLoad { object, .. } => operand_uses(object, "field load object"),
        InstructionKind::FieldStore { object, value, .. } => {
            let mut uses = vec![(*object, "field store object")];
            uses.extend(operand_uses(value, "field store value"));
            uses
        }
        InstructionKind::EnumFieldStore { object, value, .. } => {
            let mut uses = vec![(*object, "enum field store object")];
            uses.extend(operand_uses(value, "enum field store value"));
            uses
        }
        InstructionKind::EnumUnpack { object, .. } => {
            vec![(*object, "enum unpack object")]
        }
        InstructionKind::IndexLoad { object, index, .. } => {
            let mut uses = operand_uses(object, "index load object");
            uses.extend(operand_uses(index, "index"));
            uses
        }
        InstructionKind::IndexStore {
            object,
            index,
            value,
            ..
        } => {
            let mut uses = vec![(*object, "index store object")];
            uses.extend(operand_uses(index, "index"));
            uses.extend(operand_uses(value, "index store value"));
            uses
        }
        InstructionKind::Clone { source, .. } => operand_uses(source, "clone source"),
        InstructionKind::Unary { operand, .. } => operand_uses(operand, "unary operand"),
        InstructionKind::Convert { operand, .. } => vec![(*operand, "conversion operand")],
        InstructionKind::Binary { lhs, rhs, .. } => {
            let mut uses = operand_uses(lhs, "binary left operand");
            uses.extend(operand_uses(rhs, "binary right operand"));
            uses
        }
        InstructionKind::Call { args, .. } => args
            .iter()
            .flat_map(|arg| operand_uses(arg, "call argument"))
            .collect(),
        InstructionKind::IterNext { root, cursor, .. } => {
            vec![(*root, "iteration root"), (*cursor, "iteration cursor")]
        }
        InstructionKind::IterWriteBack {
            value, root, slot, ..
        } => vec![
            (*value, "writeback binding"),
            (*root, "writeback root"),
            (*slot, "writeback slot"),
        ],
    }
}

/// Whether a local's current value still carries projection
/// provenance: it may depend on owner locals, or it is already
/// expired on some reaching path.
fn is_derived(state: &BorrowState, index: usize) -> bool {
    !state.roots_of(index).is_empty() || state.expired.get(index).copied().unwrap_or(false)
}

/// Alias set `A(l) = {l} union roots(l)` for the P3.04 same-call
/// check: a local aliases itself, every owner it may be a view of,
/// and (through those roots) sibling views of the same owners.
fn alias_set(state: &BorrowState, index: usize) -> BTreeSet<usize> {
    let mut aliases = state.roots_of(index).clone();
    aliases.insert(index);
    aliases
}

/// P3.04: rejects a reachable call whose distinct local operands
/// alias the same root while at least one of them is exclusive.
///
/// Exclusive means a resolved `Mut`, `MutReceiver` or `Take`
/// parameter (note `Take` counts here even though
/// `ParamMode::is_exclusive` excludes it for slot copy-back), a
/// `Mut`/`Take` slot of a `std.env` intrinsic in `EnvOp::modes`
/// (both `append` operands; the `count`/`at` reads never count),
/// or argument 0 of `buffer_push`. Unknown callee signatures,
/// operands beyond the signature, non-local operands and invalid
/// local ids are skipped safely; the structural verifier reports
/// those separately. At most one diagnostic is emitted per call,
/// for the first conflicting pair in argument order.
fn check_exclusive_aliases(
    function: &MirFunction,
    signatures: &HashMap<SymbolId, FunctionSig>,
    kind: &InstructionKind,
    state: &BorrowState,
    span: SourceSpan,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let InstructionKind::Call { target, args, .. } = kind else {
        return;
    };
    // (argument index, local index, exclusive)
    let mut operands: Vec<(usize, usize, bool)> = Vec::new();
    match target {
        CallTarget::Function(symbol) => {
            // Unknown signatures are already rejected structurally;
            // never guess exclusivity for their operands.
            let Some(signature) = signatures.get(symbol) else {
                return;
            };
            for (index, arg) in args.iter().enumerate() {
                let Some(mode) = signature.param_modes.get(index).copied() else {
                    continue;
                };
                let exclusive = matches!(
                    mode,
                    ParamMode::Mut | ParamMode::MutReceiver | ParamMode::Take
                );
                if let Some(local_index) = operand_local_index(function, arg) {
                    operands.push((index, local_index, exclusive));
                }
            }
        }
        CallTarget::BufferPush => {
            for (index, arg) in args.iter().enumerate() {
                if let Some(local_index) = operand_local_index(function, arg) {
                    operands.push((index, local_index, index == 0));
                }
            }
        }
        CallTarget::Env(op) => {
            // Trusted `std.env` intrinsics (ADR-029): exclusivity
            // comes from the one descriptor table, exactly as for a
            // resolved user signature. `append`'s `mut`/`take`
            // operands are exclusive; `count`/`at` reads are not.
            for (index, arg) in args.iter().enumerate() {
                let Some(mode) = op.modes().get(index).copied() else {
                    continue;
                };
                let exclusive = matches!(
                    mode,
                    ParamMode::Mut | ParamMode::MutReceiver | ParamMode::Take
                );
                if let Some(local_index) = operand_local_index(function, arg) {
                    operands.push((index, local_index, exclusive));
                }
            }
        }
        CallTarget::Collection {
            op, copy_a, copy_b, ..
        } => {
            let modes = op.modes_with(*copy_a, *copy_b);
            for (index, arg) in args.iter().enumerate() {
                let Some(mode) = modes.get(index).copied() else {
                    continue;
                };
                let exclusive = matches!(
                    mode,
                    ParamMode::Mut | ParamMode::MutReceiver | ParamMode::Take
                );
                if let Some(local_index) = operand_local_index(function, arg) {
                    operands.push((index, local_index, exclusive));
                }
            }
        }
        _ => return,
    }
    for (position, operand) in operands.iter().enumerate() {
        for other in operands.iter().skip(position + 1) {
            // The same local repeated in one call is the existing
            // duplicate-argument rule's business, not this check.
            if operand.1 == other.1 {
                continue;
            }
            if !operand.2 && !other.2 {
                continue;
            }
            let shared: Vec<usize> = alias_set(state, operand.1)
                .intersection(&alias_set(state, other.1))
                .copied()
                .collect();
            if let Some(root) = shared.first() {
                diagnostics.push(lifetime_error(
                    span,
                    format!(
                        "conflicting exclusive call arguments: local {} in argument {} \
                         and local {} in argument {} alias the same root {root} in one \
                         call; an exclusive argument may not alias another argument \
                         of the same call",
                        LocalId::from_index(operand.1),
                        operand.0,
                        LocalId::from_index(other.1),
                        other.0,
                    ),
                ));
                return;
            }
        }
    }
}

/// Reports every use of a possibly-expired projection in `kind`,
/// plus consumption/replacement of a derived handle by a `take`
/// or ordinary `mut` call argument or a handle-valued store.
/// Each local is reported at most once per instruction.
pub(super) fn check_instruction(
    function: &MirFunction,
    maps: NominalMaps<'_>,
    signatures: &HashMap<SymbolId, FunctionSig>,
    kind: &InstructionKind,
    state: &BorrowState,
    span: SourceSpan,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let mut seen: Vec<LocalId> = Vec::new();
    let mut reported: Vec<LocalId> = Vec::new();
    for (local, context) in instruction_uses(kind) {
        if seen.contains(&local) {
            continue;
        }
        seen.push(local);
        if state
            .expired
            .get(local.index())
            .is_some_and(|expired| *expired)
        {
            reported.push(local);
            diagnostics.push(lifetime_error(
                span,
                format!(
                    "use of expired borrowed projection {local} in {context}; \
                     its owner was dropped, moved or replaced"
                ),
            ));
        }
    }

    // A derived handle may be read (including through a `mut
    // self` receiver, which never replaces the receiver slot),
    // but a `take`/`mut` argument or a handle store would let the
    // callee or container take over a payload the original owner
    // still points at, leaving that owner dangling. Reject at
    // the consuming use; owned handles have empty roots and are
    // unaffected. Locals already reported expired above keep
    // their single diagnostic.
    let mut derived_rejection =
        |value_index: usize, context: &str, diagnostics: &mut Vec<Diagnostic>| {
            let local = LocalId::from_index(value_index);
            if !reported.contains(&local) && is_derived(state, value_index) {
                reported.push(local);
                diagnostics.push(lifetime_error(
                    span,
                    format!(
                        "use of expired borrowed projection {local} in {context}; \
                     consuming or replacing a derived handle would leave its owner dangling"
                    ),
                ));
            }
        };
    match kind {
        // Dropping a derived handle would free the payload its
        // owner still points at, so a view may never be dropped:
        // valid lowering flags and drops owners only (borrowed
        // projection temps carry no drop flag). An already-expired
        // local keeps its single expiry diagnostic above.
        InstructionKind::Drop { local } => {
            if let Some(local_index) = valid_local(function, *local)
                && !reported.contains(local)
                && is_derived(state, local_index)
            {
                reported.push(*local);
                diagnostics.push(lifetime_error(
                    span,
                    format!(
                        "cannot drop derived borrowed projection {local} in drop; \
                         dropping a view would free its owner's payload"
                    ),
                ));
            }
        }
        InstructionKind::FieldStore {
            struct_symbol,
            field_index,
            value,
            ..
        } => {
            if let Some(value_ty) = field_type(maps.structs, *struct_symbol, *field_index)
                && store_consumes_type(value_ty)
                && let Some(value_index) = operand_local_index(function, value)
            {
                derived_rejection(value_index, "field store value", diagnostics);
            }
        }
        InstructionKind::IndexStore { object, value, .. } => {
            if let Some(element_ty) = element_type(function, *object)
                && store_consumes_type(element_ty)
                && let Some(value_index) = operand_local_index(function, value)
            {
                derived_rejection(value_index, "index store value", diagnostics);
            }
        }
        InstructionKind::EnumFieldStore {
            enum_symbol,
            variant_index,
            field_index,
            value,
            ..
        } => {
            if let Some(value_ty) =
                enum_payload_type(maps.enums, *enum_symbol, *variant_index, *field_index)
                && store_consumes_type(value_ty)
                && let Some(value_index) = operand_local_index(function, value)
            {
                derived_rejection(value_index, "enum field store value", diagnostics);
            }
        }
        InstructionKind::EnumUnpack { object, .. } => {
            // Unpacking transfers the shell's fields, so a derived
            // shell (a view of a container field) may not be unpacked:
            // the destinations would alias the owner's payload. Owned
            // shells (empty roots) transfer freely.
            if let Some(object_index) = valid_local(function, *object) {
                derived_rejection(object_index, "enum unpack object", diagnostics);
            }
        }
        InstructionKind::Call { target, args, .. } => {
            // Resolved parameter modes for the two call shapes that
            // carry them: a user function by symbol, and a trusted
            // `std.env` intrinsic from `EnvOp::modes` (ADR-029), so
            // a derived handle fed to `append`'s `mut`/`take`
            // operands is rejected exactly like a derived `mut`/
            // `take` user argument, while its reads stay readable.
            let modes: Option<&[ParamMode]> = match target {
                CallTarget::Function(symbol) => signatures
                    .get(symbol)
                    .map(|signature| signature.param_modes.as_slice()),
                CallTarget::Env(op) => Some(op.modes()),
                CallTarget::Collection {
                    op, copy_a, copy_b, ..
                } => Some(op.modes_with(*copy_a, *copy_b)),
                _ => None,
            };
            if let Some(modes) = modes {
                for (index, arg) in args.iter().enumerate() {
                    // `MutReceiver` is deliberately exempt: the
                    // receiver slot is never replaced, and
                    // projected receivers are valid lowering.
                    let context = match modes.get(index).copied() {
                        Some(ParamMode::Take) => "take call argument",
                        Some(ParamMode::Mut) => "mut call argument",
                        _ => continue,
                    };
                    if let Some(value_index) = operand_local_index(function, arg) {
                        derived_rejection(value_index, context, diagnostics);
                    }
                }
            }
        }
        _ => {}
    }

    // P3.04 same-call exclusive aliasing, independent of the
    // derived-handle rejection above (a `MutReceiver` view is
    // exempt there but exclusive here). Reachable states only:
    // `check_instruction` is called with no state for unreachable
    // blocks, so conflicts there are not reported.
    check_exclusive_aliases(function, signatures, kind, state, span, diagnostics);
}

/// Reports uses of expired projections by a terminator operand
/// (branch condition or return value) on a reachable path, plus
/// the P3.05 escape checks at reachable returns: a still-live
/// derived handle returned by value, and an exclusive parameter
/// slot holding a derived or expired handle that copy-back would
/// carry to the caller. The expired-return diagnostic keeps its
/// exact P3.03 wording; live escapes and copy-back escapes use
/// distinct messages. A `Return None` in a void function is not
/// rejected merely because an unused live view exists: only the
/// returned operand and the exclusive parameter slots are
/// inspected here.
pub(super) fn check_terminator(
    function: &MirFunction,
    terminator: &Terminator,
    state: Option<&BorrowState>,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Some(state) = state else {
        return;
    };
    match &terminator.kind {
        TerminatorKind::Branch { condition, .. } => {
            for (local, context) in operand_uses(condition, "branch condition") {
                if state
                    .expired
                    .get(local.index())
                    .is_some_and(|expired| *expired)
                {
                    diagnostics.push(lifetime_error(
                        terminator.span,
                        format!(
                            "use of expired borrowed projection {local} in {context}; \
                             its owner was dropped, moved or replaced"
                        ),
                    ));
                }
            }
        }
        TerminatorKind::Return { value } => {
            if let Some(value) = value {
                for (local, context) in operand_uses(value, "return value") {
                    if state
                        .expired
                        .get(local.index())
                        .is_some_and(|expired| *expired)
                    {
                        diagnostics.push(lifetime_error(
                            terminator.span,
                            format!(
                                "use of expired borrowed projection {local} in {context}; \
                                 its owner was dropped, moved or replaced"
                            ),
                        ));
                    } else if !state.roots_of(local.index()).is_empty() {
                        diagnostics.push(lifetime_error(
                            terminator.span,
                            format!(
                                "live borrowed view {local} escapes in {context}; \
                                 a derived projection may not be returned while \
                                 its owner is still live"
                            ),
                        ));
                    }
                }
            }
            // Copy-back escape: interpreter and native code store
            // every exclusive parameter's final value into the
            // caller's slot on normal return, so a derived or
            // expired handle in a `Mut`/`MutReceiver` slot would
            // escape to the caller exactly like a returned view.
            // This applies to `Return None` as well; slots remain
            // subject to the structural live-at-return check too.
            for param in &function.params {
                let Some(entry) = function.locals.get(param.index()) else {
                    continue;
                };
                if entry.param_mode.is_exclusive() && is_derived(state, param.index()) {
                    diagnostics.push(lifetime_error(
                        terminator.span,
                        format!(
                            "exclusive parameter local {param} holds a derived borrowed \
                             view at return; copy-back would escape a borrowed handle \
                             to the caller"
                        ),
                    ));
                }
            }
        }
        TerminatorKind::EnumDispatch { object, .. } => {
            // Reading the tag of a still-live view is a plain read;
            // only an already-expired projection is rejected here.
            // Consuming transfer is policed at the `EnumUnpack`.
            for (local, context) in operand_uses(object, "enum dispatch object") {
                if state
                    .expired
                    .get(local.index())
                    .is_some_and(|expired| *expired)
                {
                    diagnostics.push(lifetime_error(
                        terminator.span,
                        format!(
                            "use of expired borrowed projection {local} in {context}; \
                             its owner was dropped, moved or replaced"
                        ),
                    ));
                }
            }
        }
        TerminatorKind::ContractTrap {
            left,
            right,
            inputs,
            ..
        } => {
            // P3.33 preserved comparison/input scalars are plain
            // reads like a branch condition; only an already-expired
            // projection operand is rejected on this edge.
            let mut operands: Vec<(&Operand, &str)> = vec![
                (left, "contract trap left operand"),
                (right, "contract trap right operand"),
            ];
            operands.extend(
                inputs
                    .iter()
                    .map(|input| (&input.operand, "contract trap input operand")),
            );
            for (operand, context) in operands {
                for (local, context) in operand_uses(operand, context) {
                    if state
                        .expired
                        .get(local.index())
                        .is_some_and(|expired| *expired)
                    {
                        diagnostics.push(lifetime_error(
                            terminator.span,
                            format!(
                                "use of expired borrowed projection {local} in {context}; \
                                 its owner was dropped, moved or replaced"
                            ),
                        ));
                    }
                }
            }
        }
        TerminatorKind::Goto { .. } | TerminatorKind::Trap { .. } => {}
    }
}

fn field_type(
    structs: &HashMap<SymbolId, MirStruct>,
    struct_symbol: SymbolId,
    field_index: usize,
) -> Option<Type> {
    structs
        .get(&struct_symbol)
        .and_then(|structure| structure.fields.get(field_index))
        .map(|field| field.ty)
}

fn enum_payload_type(
    enums: &HashMap<SymbolId, MirEnum>,
    enum_symbol: SymbolId,
    variant_index: usize,
    field_index: usize,
) -> Option<Type> {
    enums
        .get(&enum_symbol)
        .and_then(|enumeration| enumeration.variants.get(variant_index))
        .and_then(|variant| variant.payload.get(field_index))
        .map(|field| field.ty)
}

fn element_type(function: &MirFunction, object: LocalId) -> Option<Type> {
    match local_type(function, object) {
        Some(Type::Array { element, .. }) => Some(element.to_type()),
        _ => None,
    }
}

/// Adds `local` and the roots it depends on to a kill set, so every
/// view of `local` (and every sibling view sharing its roots)
/// expires.
fn kill_local(state: &BorrowState, kill: &mut BTreeSet<usize>, local: usize) {
    kill.insert(local);
    kill.extend(state.roots_of(local).iter().copied());
}

/// Applies one instruction's provenance effect to `state`.
///
/// Uses are checked separately against the pre-instruction state;
/// this transition first expires views of any slot the instruction
/// overwrites or consumes, then installs the destination's fresh
/// provenance computed from the pre-instruction state.
pub(super) fn apply_transition(
    function: &MirFunction,
    maps: NominalMaps<'_>,
    signatures: &HashMap<SymbolId, FunctionSig>,
    state: &mut BorrowState,
    kind: &InstructionKind,
) {
    // Atomic unpack (P3.07): consuming the shell expires views loaded
    // from it (and from its own roots), and each handle destination
    // inherits the shell's provenance — an owned shell (empty roots)
    // transfers as fresh owners, a derived shell was already rejected
    // at the unpack use, and scalar destinations are snapshots.
    if let InstructionKind::EnumUnpack { object, dests, .. } = kind {
        let mut kill: BTreeSet<usize> = BTreeSet::new();
        let object_index = valid_local(function, *object);
        if let Some(index) = object_index {
            kill_local(state, &mut kill, index);
        }
        for dest in dests {
            if let Some(index) = valid_local(function, *dest) {
                kill.insert(index);
            }
        }
        let object_roots = object_index
            .map(|index| state.roots_of(index).clone())
            .unwrap_or_default();
        let object_expired = object_index
            .and_then(|index| state.expired.get(index).copied())
            .unwrap_or(false);
        let dest_set: BTreeSet<usize> = dests
            .iter()
            .filter_map(|dest| valid_local(function, *dest))
            .collect();
        for index in 0..state.roots.len() {
            if dest_set.contains(&index) {
                continue;
            }
            if !state.roots[index].is_disjoint(&kill) {
                state.expired[index] = true;
            }
        }
        for dest in dests {
            let Some(index) = valid_local(function, *dest) else {
                continue;
            };
            if dest_is_handle(function, *dest, None) {
                state.roots[index] = object_roots.clone();
                state.expired[index] = object_expired;
            } else {
                state.roots[index].clear();
                state.expired[index] = false;
            }
        }
        return;
    }
    let dest = instruction_dest(kind).filter(|dest| valid_local(function, *dest).is_some());
    let dest_index = dest.map(LocalId::index);

    let mut kill: BTreeSet<usize> = BTreeSet::new();
    // Overwriting a slot ends the previous value's payload: views
    // loaded from it expire before the fresh provenance installs.
    if let Some(index) = dest_index {
        kill.insert(index);
    }
    let mut extra_expire: Vec<usize> = Vec::new();
    let mut dest_roots: BTreeSet<usize> = BTreeSet::new();
    let mut dest_expired = false;

    match kind {
        InstructionKind::Move { dest: d, source } => {
            if let Some(source_index) = valid_local(function, *source) {
                kill_local(state, &mut kill, source_index);
                dest_expired = state.expired.get(source_index).copied().unwrap_or(false);
                // A move transfers the source value itself: a
                // handle moved from a view stays a view of the
                // same roots; a handle moved from an owner is a
                // fresh owner and does not depend on the source
                // slot, so later reinitialisation of the source
                // cannot expire it.
                if dest_is_handle(function, *d, local_type(function, *source)) {
                    dest_roots = state.roots_of(source_index).clone();
                }
            }
        }
        InstructionKind::Drop { local } => {
            if let Some(index) = valid_local(function, *local) {
                kill_local(state, &mut kill, index);
                // Dropping an alias frees the shared payload, so
                // the roots it was loaded from are expired too.
                // Valid lowering never drops a projection local;
                // owner locals have empty roots and are unaffected
                // beyond the kill above.
                extra_expire = state.roots_of(index).iter().copied().collect();
            }
        }
        InstructionKind::FieldLoad {
            dest: d,
            object,
            struct_symbol,
            field_index,
        } => {
            let fallback = field_type(maps.structs, *struct_symbol, *field_index);
            if dest_is_handle(function, *d, fallback)
                && let Some(object_index) = operand_local_index(function, object)
            {
                dest_roots = state.roots_of(object_index).clone();
                dest_roots.insert(object_index);
                // Loading through an already-expired container
                // yields an expired projection (scalar dests are
                // reset to snapshots below).
                dest_expired = state.expired.get(object_index).copied().unwrap_or(false);
            }
        }
        InstructionKind::IndexLoad {
            dest: d, object, ..
        } => {
            let fallback = operand_local_index(function, object)
                .and_then(|index| element_type(function, LocalId::from_index(index)));
            if dest_is_handle(function, *d, fallback)
                && let Some(object_index) = operand_local_index(function, object)
            {
                dest_roots = state.roots_of(object_index).clone();
                dest_roots.insert(object_index);
                dest_expired = state.expired.get(object_index).copied().unwrap_or(false);
            }
        }
        InstructionKind::FieldStore {
            object,
            struct_symbol,
            field_index,
            value,
        } => {
            // Storing replaces the slot's previous contents (the
            // interpreter drops the old field value), ending every
            // view loaded from the container at whole-root grain.
            if let Some(object_index) = valid_local(function, *object) {
                kill_local(state, &mut kill, object_index);
            }
            // A handle store also consumes its value local. A
            // derived value is rejected at the store by
            // `check_instruction`; owned values (empty roots)
            // store normally here.
            if let Some(value_ty) = field_type(maps.structs, *struct_symbol, *field_index)
                && store_consumes_type(value_ty)
                && let Some(value_index) = operand_local_index(function, value)
            {
                kill_local(state, &mut kill, value_index);
            }
        }
        InstructionKind::EnumFieldStore {
            object,
            enum_symbol,
            variant_index,
            field_index,
            value,
        } => {
            // Like `FieldStore`: storing replaces the slot's previous
            // contents (the interpreter drops the old payload value),
            // ending every view loaded from the enum at whole-root grain,
            // and a handle store consumes its value local.
            if let Some(object_index) = valid_local(function, *object) {
                kill_local(state, &mut kill, object_index);
            }
            if let Some(value_ty) =
                enum_payload_type(maps.enums, *enum_symbol, *variant_index, *field_index)
                && store_consumes_type(value_ty)
                && let Some(value_index) = operand_local_index(function, value)
            {
                kill_local(state, &mut kill, value_index);
            }
        }
        InstructionKind::IndexStore { object, value, .. } => {
            if let Some(object_index) = valid_local(function, *object) {
                kill_local(state, &mut kill, object_index);
            }
            if let Some(element_ty) = element_type(function, *object)
                && store_consumes_type(element_ty)
                && let Some(value_index) = operand_local_index(function, value)
            {
                kill_local(state, &mut kill, value_index);
            }
        }
        InstructionKind::Call { target, args, .. } => match target {
            CallTarget::Function(symbol) => {
                if let Some(signature) = signatures.get(symbol) {
                    for (index, arg) in args.iter().enumerate() {
                        let replaces = matches!(
                            signature.param_modes.get(index).copied(),
                            Some(ParamMode::Take | ParamMode::Mut | ParamMode::MutReceiver)
                        );
                        // `take` consumes the argument; `mut`
                        // may replace the caller's slot; a
                        // `mut self` receiver keeps its slot
                        // (ADR-009) but its contents may be
                        // replaced. All three end views loaded
                        // from the argument beforehand, while a
                        // read stays live across the call.
                        if replaces && let Some(arg_index) = operand_local_index(function, arg) {
                            kill_local(state, &mut kill, arg_index);
                        }
                    }
                }
            }
            CallTarget::BufferPush => {
                if let Some(arg) = args.first()
                    && let Some(arg_index) = operand_local_index(function, arg)
                {
                    kill_local(state, &mut kill, arg_index);
                }
            }
            CallTarget::Env(op) => {
                // Trusted `std.env` intrinsics (ADR-029): the
                // ordinary `mut`/`take` transition from
                // `EnvOp::modes`. `append`'s `mut` slot may be
                // replaced through the call path and its `take`
                // slot is consumed, so views loaded from either
                // operand expire; the read slots of `count`/`at`
                // leave views of the list live across the call.
                for (index, arg) in args.iter().enumerate() {
                    let replaces = matches!(
                        op.modes().get(index).copied(),
                        Some(ParamMode::Take | ParamMode::Mut | ParamMode::MutReceiver)
                    );
                    if replaces && let Some(arg_index) = operand_local_index(function, arg) {
                        kill_local(state, &mut kill, arg_index);
                    }
                }
            }
            CallTarget::Collection {
                op, copy_a, copy_b, ..
            } => {
                let modes = op.modes_with(*copy_a, *copy_b);
                for (index, arg) in args.iter().enumerate() {
                    let replaces = matches!(
                        modes.get(index).copied(),
                        Some(ParamMode::Take | ParamMode::Mut | ParamMode::MutReceiver)
                    );
                    if replaces && let Some(arg_index) = operand_local_index(function, arg) {
                        kill_local(state, &mut kill, arg_index);
                    }
                }
            }
            _ => {}
        },
        _ => {}
    }

    // Scalar destinations are value snapshots: they never carry
    // provenance, whatever the source was.
    if let Some(d) = dest
        && !dest_is_handle(function, d, None)
        && local_type(function, d).is_some()
    {
        dest_roots.clear();
        dest_expired = false;
    }

    for index in 0..state.roots.len() {
        if Some(index) == dest_index {
            continue;
        }
        if !state.roots[index].is_disjoint(&kill) {
            state.expired[index] = true;
        }
    }
    for index in extra_expire {
        if let Some(expired) = state.expired.get_mut(index) {
            *expired = true;
        }
    }
    if let Some(index) = dest_index {
        state.roots[index] = dest_roots;
        state.expired[index] = dest_expired;
    }
}

fn join_into(existing: &mut BorrowState, incoming: &BorrowState) -> bool {
    let mut changed = false;
    for (roots, incoming_roots) in existing.roots.iter_mut().zip(&incoming.roots) {
        let before = roots.len();
        roots.extend(incoming_roots.iter().copied());
        if roots.len() != before {
            changed = true;
        }
    }
    for (expired, incoming_expired) in existing.expired.iter_mut().zip(&incoming.expired) {
        if *incoming_expired && !*expired {
            *expired = true;
            changed = true;
        }
    }
    changed
}

/// Computes the entry state of every block by fixpoint over the
/// caller-supplied reachable successors. Blocks never reached
/// keep `None` and are not lifetime-checked.
pub(super) fn analyze(
    function: &MirFunction,
    maps: NominalMaps<'_>,
    signatures: &HashMap<SymbolId, FunctionSig>,
    successors: &[Vec<usize>],
) -> Vec<Option<BorrowState>> {
    let block_count = function.blocks.len();
    let mut states: Vec<Option<BorrowState>> = vec![None; block_count];
    if block_count == 0 {
        return states;
    }
    states[0] = Some(BorrowState::new(function.locals.len()));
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
            apply_transition(
                function,
                maps,
                signatures,
                &mut out_state,
                &instruction.kind,
            );
        }
        let Some(block_successors) = successors.get(block_index) else {
            continue;
        };
        for &successor in block_successors {
            if successor >= block_count {
                continue;
            }
            let changed = match &mut states[successor] {
                None => {
                    states[successor] = Some(out_state.clone());
                    true
                }
                Some(existing) => join_into(existing, &out_state),
            };
            if changed && !queued[successor] {
                queued[successor] = true;
                queue.push_back(successor);
            }
        }
    }
    states
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ir::{BasicBlock, MirLocal};
    use yom_source::SourceId;
    use yom_types::{EnvOp, Primitive};

    // Local indices shared by the Env cases below.
    const ARGS: usize = 0;
    const VALUE: usize = 1;
    const DEST: usize = 2;
    const HOLDER: usize = 3;
    const VIEW: usize = 4;

    fn test_span() -> SourceSpan {
        SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("valid span")
    }

    fn test_local(ty: Type, name: &str, mutable: bool) -> MirLocal {
        MirLocal {
            ty,
            name: name.to_owned(),
            span: Some(test_span()),
            mutable,
            is_param: false,
            is_borrowed: false,
            param_mode: ParamMode::Read,
        }
    }

    fn test_function() -> MirFunction {
        MirFunction {
            symbol: Some(SymbolId::from_index(900)),
            name: "env_modes".to_owned(),
            params: Vec::new(),
            locals: vec![
                test_local(Type::Arguments, "args", true),
                test_local(Type::primitive(Primitive::String), "value", false),
                test_local(Type::int(), "dest", false),
                test_local(Type::int(), "holder", false),
                test_local(Type::int(), "view", false),
            ],
            blocks: vec![BasicBlock {
                instructions: Vec::new(),
                terminator: Terminator {
                    kind: TerminatorKind::Return { value: None },
                    span: test_span(),
                },
                span: test_span(),
            }],
            return_type: Type::void(),
            span: test_span(),
            destruction_hook_for: None,
            lexical_mut_loops: Vec::new(),
        }
    }

    fn test_state(roots: &[(usize, &[usize])], expired: &[usize]) -> BorrowState {
        let mut state = BorrowState::new(5);
        for (local, local_roots) in roots {
            state.roots[*local] = local_roots.iter().copied().collect();
        }
        for local in expired {
            state.expired[*local] = true;
        }
        state
    }

    fn env_call(op: EnvOp, dest: Option<usize>, args: &[usize]) -> InstructionKind {
        InstructionKind::Call {
            dest: dest.map(LocalId::from_index),
            target: CallTarget::Env(op),
            args: args
                .iter()
                .map(|arg| Operand::Local(LocalId::from_index(*arg)))
                .collect(),
        }
    }

    #[test]
    fn env_append_expires_views_of_mut_and_take_but_reads_do_not() {
        let function = test_function();
        let structs: HashMap<SymbolId, MirStruct> = HashMap::new();
        let enums: HashMap<SymbolId, MirEnum> = HashMap::new();
        let maps = NominalMaps {
            structs: &structs,
            enums: &enums,
        };
        let signatures = HashMap::new();
        // A view of both `append` operands expires across the call:
        // the `mut` slot may be replaced and the `take` slot is
        // consumed, exactly as for user `mut`/`take` arguments.
        let mut state = test_state(&[(VIEW, &[ARGS, VALUE])], &[]);
        apply_transition(
            &function,
            maps,
            &signatures,
            &mut state,
            &env_call(EnvOp::Append, None, &[ARGS, VALUE]),
        );
        assert!(state.expired[VIEW], "{state:?}");
        // The read slots of `count`/`at` leave a view of the list
        // live across the call.
        let mut state = test_state(&[(VIEW, &[ARGS])], &[]);
        apply_transition(
            &function,
            maps,
            &signatures,
            &mut state,
            &env_call(EnvOp::Count, Some(DEST), &[ARGS]),
        );
        assert!(!state.expired[VIEW], "{state:?}");
        assert_eq!(state.roots_of(VIEW), &BTreeSet::from([ARGS]));
        let mut state = test_state(&[(VIEW, &[ARGS])], &[]);
        apply_transition(
            &function,
            maps,
            &signatures,
            &mut state,
            &env_call(EnvOp::At, Some(DEST), &[ARGS, VIEW]),
        );
        assert!(!state.expired[VIEW], "{state:?}");
    }

    #[test]
    fn env_derived_mut_and_take_operands_are_rejected_but_reads_are_not() {
        let function = test_function();
        let structs: HashMap<SymbolId, MirStruct> = HashMap::new();
        let enums: HashMap<SymbolId, MirEnum> = HashMap::new();
        let maps = NominalMaps {
            structs: &structs,
            enums: &enums,
        };
        let signatures = HashMap::new();
        // A derived string fed to `append`'s `take` slot, like a
        // derived `take` user argument.
        let mut diagnostics = Vec::new();
        check_instruction(
            &function,
            maps,
            &signatures,
            &env_call(EnvOp::Append, None, &[ARGS, VALUE]),
            &test_state(&[(VALUE, &[HOLDER])], &[]),
            test_span(),
            &mut diagnostics,
        );
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("take call argument")),
            "{diagnostics:?}"
        );
        // A derived list fed to `append`'s `mut` slot, like a
        // derived ordinary `mut` user argument.
        let mut diagnostics = Vec::new();
        check_instruction(
            &function,
            maps,
            &signatures,
            &env_call(EnvOp::Append, None, &[ARGS, VALUE]),
            &test_state(&[(ARGS, &[HOLDER])], &[]),
            test_span(),
            &mut diagnostics,
        );
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("mut call argument")),
            "{diagnostics:?}"
        );
        // A read of a still-live derived list is fine...
        let mut diagnostics = Vec::new();
        check_instruction(
            &function,
            maps,
            &signatures,
            &env_call(EnvOp::Count, Some(DEST), &[ARGS]),
            &test_state(&[(ARGS, &[HOLDER])], &[]),
            test_span(),
            &mut diagnostics,
        );
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
        // ...but an already-expired one is reported at the use.
        let mut diagnostics = Vec::new();
        check_instruction(
            &function,
            maps,
            &signatures,
            &env_call(EnvOp::Count, Some(DEST), &[ARGS]),
            &test_state(&[], &[ARGS]),
            test_span(),
            &mut diagnostics,
        );
        assert!(
            diagnostics.iter().any(|diagnostic| {
                diagnostic.message.contains("expired borrowed projection")
                    && diagnostic.message.contains("call argument")
            }),
            "{diagnostics:?}"
        );
    }

    #[test]
    fn env_exclusive_aliases_follow_the_descriptor_modes() {
        let function = test_function();
        let structs: HashMap<SymbolId, MirStruct> = HashMap::new();
        let enums: HashMap<SymbolId, MirEnum> = HashMap::new();
        let maps = NominalMaps {
            structs: &structs,
            enums: &enums,
        };
        let signatures = HashMap::new();
        // Both `append` operands are exclusive, so distinct locals
        // aliasing the same root conflict in one call.
        let aliased = test_state(&[(ARGS, &[HOLDER]), (VALUE, &[HOLDER])], &[]);
        let mut diagnostics = Vec::new();
        check_instruction(
            &function,
            maps,
            &signatures,
            &env_call(EnvOp::Append, None, &[ARGS, VALUE]),
            &aliased,
            test_span(),
            &mut diagnostics,
        );
        assert!(
            diagnostics
                .iter()
                .any(|diagnostic| diagnostic.message.contains("conflicting exclusive")),
            "{diagnostics:?}"
        );
        // Both `at` operands are reads, so aliasing between them
        // is not an exclusive conflict.
        let aliased_reads = test_state(&[(ARGS, &[HOLDER]), (VIEW, &[HOLDER])], &[]);
        let mut diagnostics = Vec::new();
        check_instruction(
            &function,
            maps,
            &signatures,
            &env_call(EnvOp::At, Some(DEST), &[ARGS, VIEW]),
            &aliased_reads,
            test_span(),
            &mut diagnostics,
        );
        assert!(diagnostics.is_empty(), "{diagnostics:?}");
    }
}
