//! MIR verification for iteration instructions and scoped loop borrows
//! (ADR-041).

use super::*;
use crate::ir::{IterMode, IterSourceKind};
use std::collections::HashSet;
use yom_types::CollectionKind;

impl Verifier {
    fn iter_source_element(
        &mut self,
        root_ty: Type,
        source: IterSourceKind,
        span: SourceSpan,
    ) -> Option<Type> {
        match source {
            IterSourceKind::Array { length } => match root_ty {
                Type::Array {
                    element,
                    length: actual,
                } => {
                    if actual != length {
                        self.error(
                            span,
                            format!(
                                "iteration array length metadata {length} does not match type length {actual}"
                            ),
                        );
                        return None;
                    }
                    Some(element.to_type())
                }
                _ => {
                    self.error(
                        span,
                        format!("array iteration root `{root_ty}` is not an array"),
                    );
                    None
                }
            },
            IterSourceKind::List | IterSourceKind::Set => {
                let Some(info) = self.collection_info_of_type(root_ty) else {
                    self.error(
                        span,
                        format!("collection iteration root `{root_ty}` is not a collection"),
                    );
                    return None;
                };
                let expected = if source == IterSourceKind::List {
                    CollectionKind::List
                } else {
                    CollectionKind::Set
                };
                if info.kind != expected {
                    self.error(
                        span,
                        format!("iteration source kind does not match root `{root_ty}`"),
                    );
                    return None;
                }
                info.element()
            }
            IterSourceKind::MapKeys => {
                let Some(info) = self.collection_info_of_type(root_ty) else {
                    self.error(
                        span,
                        format!("Map iteration root `{root_ty}` is not a collection"),
                    );
                    return None;
                };
                if info.kind != CollectionKind::Map {
                    self.error(span, format!("Map iteration root `{root_ty}` is not a Map"));
                    return None;
                }
                info.key()
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn verify_iter_next(
        &mut self,
        function: &MirFunction,
        dest: LocalId,
        root: LocalId,
        cursor: LocalId,
        slot: LocalId,
        found: LocalId,
        source: IterSourceKind,
        mode: IterMode,
        initialized: Option<&[LocalFlow]>,
        span: SourceSpan,
    ) {
        self.check_use_state(root, initialized, span, "iteration root");
        self.check_value_complete(
            function,
            &Operand::Local(root),
            initialized,
            span,
            "iteration root",
        );
        self.check_use_state(cursor, initialized, span, "iteration cursor");
        let Some(root_ty) = self.local_type(function, root, span) else {
            return;
        };
        let Some(dest_ty) = self.local_type(function, dest, span) else {
            return;
        };
        let Some(item_ty) = self.iter_source_element(root_ty, source, span) else {
            return;
        };
        if dest_ty != item_ty {
            self.error(
                span,
                format!(
                    "iteration destination type `{dest_ty}` does not match source element `{item_ty}`"
                ),
            );
        }
        for (local, expected, label) in [
            (cursor, Type::int(), "iteration cursor"),
            (slot, Type::int(), "iteration slot"),
            (found, Type::bool(), "iteration found flag"),
        ] {
            if let Some(ty) = self.local_type(function, local, span)
                && ty != expected
            {
                self.error(
                    span,
                    format!("{label} must have type `{expected}`, found `{ty}`"),
                );
            }
        }
        if let Some(entry) = function.locals.get(dest.index()) {
            match mode {
                IterMode::Read => {
                    if !entry.is_borrowed || entry.mutable {
                        self.error(
                            span,
                            "read iteration destination must be an immutable borrowed local",
                        );
                    }
                }
                IterMode::Mut => {
                    if !entry.is_borrowed || !entry.mutable {
                        self.error(
                            span,
                            "mut iteration destination must be a mutable borrowed local",
                        );
                    }
                    if matches!(source, IterSourceKind::MapKeys | IterSourceKind::Set) {
                        self.error(span, "cannot mutably iterate hash keys");
                    }
                }
                IterMode::Take => {
                    if entry.is_borrowed || entry.is_param {
                        self.error(span, "take iteration destination must be an owned local");
                    }
                }
            }
        }
        if let Some(root_entry) = function.locals.get(root.index())
            && mode == IterMode::Take
            && (root_entry.is_borrowed || root_entry.is_param)
        {
            self.error(span, "take iteration root must be an owned local");
        }
        let mut locals = [root, dest, cursor, slot, found];
        locals.sort_by_key(|local| local.index());
        if locals.windows(2).any(|pair| pair[0] == pair[1]) {
            self.error(span, "iteration instruction aliases its local operands");
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn verify_iter_write_back(
        &mut self,
        function: &MirFunction,
        value: LocalId,
        root: LocalId,
        slot: LocalId,
        source: IterSourceKind,
        initialized: Option<&[LocalFlow]>,
        span: SourceSpan,
    ) {
        if matches!(source, IterSourceKind::MapKeys | IterSourceKind::Set) {
            self.error(span, "writeback is only valid for array/List iteration");
            return;
        }
        self.check_use_state(root, initialized, span, "writeback root");
        self.check_value_complete(
            function,
            &Operand::Local(root),
            initialized,
            span,
            "writeback root",
        );
        self.check_use_state(value, initialized, span, "writeback binding");
        self.check_use_state(slot, initialized, span, "writeback slot");
        let Some(root_ty) = self.local_type(function, root, span) else {
            return;
        };
        let Some(value_ty) = self.local_type(function, value, span) else {
            return;
        };
        let Some(item_ty) = self.iter_source_element(root_ty, source, span) else {
            return;
        };
        if value_ty != item_ty {
            self.error(
                span,
                format!("writeback binding type `{value_ty}` does not match element `{item_ty}`"),
            );
        }
        if let Some(entry) = function.locals.get(value.index())
            && (!entry.is_borrowed || !entry.mutable)
        {
            self.error(
                span,
                "writeback value must be a mutable borrowed loop binding",
            );
        }
        if let Some(ty) = self.local_type(function, slot, span)
            && ty != Type::int()
        {
            self.error(span, format!("writeback slot must be int, found `{ty}`"));
        }
        if value == root || value == slot || root == slot {
            self.error(span, "writeback instruction aliases its local operands");
        }
    }

    /// Validates the function-wide coupling between `IterNext` and
    /// `IterWriteBack`: every writeback must name a mutable iteration binding
    /// from a matching `IterNext` (same root, slot and source), and every
    /// mutation of such a binding must be followed by a writeback in the same
    /// block before the next mutation or terminator. Lowering emits writeback
    /// immediately after each assignment or `mut` call on the loop binding, so
    /// missing, duplicated or forged writebacks are rejected structurally.
    pub(super) fn verify_iteration_structure(&mut self, function: &MirFunction) {
        let mut mut_bindings: HashMap<LocalId, Vec<(LocalId, LocalId, IterSourceKind)>> =
            HashMap::new();
        for block in &function.blocks {
            for instruction in &block.instructions {
                if let InstructionKind::IterNext {
                    dest,
                    root,
                    slot,
                    source,
                    mode: IterMode::Mut,
                    ..
                } = &instruction.kind
                {
                    mut_bindings
                        .entry(*dest)
                        .or_default()
                        .push((*root, *slot, *source));
                }
            }
        }
        for block in &function.blocks {
            let mut pending: HashSet<LocalId> = HashSet::new();
            for instruction in &block.instructions {
                let span = instruction.span;
                match &instruction.kind {
                    InstructionKind::IterNext { .. } => {}
                    InstructionKind::IterWriteBack {
                        value,
                        root,
                        slot,
                        source,
                    } => {
                        let matching = mut_bindings.get(value).is_some_and(|entries| {
                            entries.iter().any(
                                |(candidate_root, candidate_slot, candidate_source)| {
                                    candidate_root == root
                                        && candidate_slot == slot
                                        && candidate_source == source
                                },
                            )
                        });
                        if !matching {
                            self.error(
                                span,
                                format!(
                                    "iteration writeback for {value} does not match a `for mut` iteration binding, root, slot and source"
                                ),
                            );
                        } else if !pending.remove(value) {
                            self.error(
                                span,
                                format!(
                                    "iteration writeback for {value} has no preceding mutation of that loop binding"
                                ),
                            );
                        }
                    }
                    InstructionKind::Call { target, args, .. } => {
                        let modes: Option<Vec<ParamMode>> = match target {
                            CallTarget::Function(symbol) => self
                                .signatures
                                .get(symbol)
                                .map(|signature| signature.param_modes.clone()),
                            CallTarget::Env(op) => Some(op.modes().to_vec()),
                            CallTarget::Collection {
                                op, copy_a, copy_b, ..
                            } => Some(op.modes_with(*copy_a, *copy_b).to_vec()),
                            _ => None,
                        };
                        if let Some(modes) = modes {
                            for (arg, mode) in args.iter().zip(modes) {
                                if !matches!(mode, ParamMode::Mut | ParamMode::MutReceiver) {
                                    continue;
                                }
                                let Operand::Local(local) = arg else {
                                    continue;
                                };
                                if mut_bindings.contains_key(local) && !pending.insert(*local) {
                                    self.error(
                                        span,
                                        format!(
                                            "mut iteration binding {local} is mutated again before its writeback"
                                        ),
                                    );
                                }
                            }
                        }
                    }
                    _ => {
                        if let Some(dest) = instruction_dest(&instruction.kind)
                            && mut_bindings.contains_key(&dest)
                            && !pending.insert(dest)
                        {
                            self.error(
                                span,
                                format!(
                                    "mut iteration binding {dest} is mutated again before its writeback"
                                ),
                            );
                        }
                    }
                }
            }
            if let Some(local) = pending.iter().next().copied() {
                self.error(
                    block.terminator.span,
                    format!(
                        "mut iteration binding {local} is mutated without a following writeback"
                    ),
                );
            }
        }
    }
}
