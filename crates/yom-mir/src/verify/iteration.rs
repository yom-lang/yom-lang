//! MIR verification for iteration instructions and scoped loop borrows
//! (ADR-041).

use super::*;
use crate::ir::{IterMode, IterSourceKind, LexicalMutLoopBinding};
use std::collections::{HashSet, VecDeque};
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
        if matches!(source, IterSourceKind::Array { .. })
            && let Some(flow) = initialized.and_then(|state| state.get(root.index()))
            && let Some(stored) = &flow.array_stored
            && stored.iter().any(|initialized| !*initialized)
        {
            self.error(
                span,
                format!(
                    "iteration root array {root} is not fully initialized; initialize every element before iterating"
                ),
            );
        }
        let non_copy_dest = needs_drop_type(dest_ty) && {
            let mut visiting = HashSet::new();
            !self.mir_copyable(dest_ty, &mut visiting)
        };
        if mode == IterMode::Take
            && non_copy_dest
            && initialized
                .and_then(|state| state.get(dest.index()))
                .is_some_and(|flow| flow.live)
        {
            self.error(
                span,
                format!(
                    "take iteration destination {dest} is already live; move or drop its previous owned value before reinitializing it"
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

    fn validate_lexical_mut_loops(&mut self, function: &MirFunction) {
        if function.lexical_mut_loops.is_empty() {
            return;
        }
        let mut seen = HashSet::new();
        for entry in &function.lexical_mut_loops {
            let block_index = entry.block;
            if block_index >= function.blocks.len() {
                self.error(
                    function.span,
                    format!("lexical mut-loop context names undefined basic block {block_index}"),
                );
                continue;
            }
            if !seen.insert(block_index) {
                self.error(
                    function.blocks[block_index].span,
                    format!("duplicate lexical mut-loop context for block {block_index}"),
                );
                continue;
            }
            let block = &function.blocks[block_index];
            for binding in &entry.bindings {
                let matching_span = function
                    .blocks
                    .iter()
                    .flat_map(|header| header.instructions.iter())
                    .find_map(|instruction| match &instruction.kind {
                        InstructionKind::IterNext {
                            dest,
                            root,
                            slot,
                            source,
                            mode: IterMode::Mut,
                            ..
                        } if *dest == binding.binding
                            && *root == binding.root
                            && *slot == binding.slot
                            && *source == binding.source =>
                        {
                            Some(instruction.span)
                        }
                        _ => None,
                    });
                let Some(iter_span) = matching_span else {
                    self.error(
                        block.span,
                        format!(
                            "lexical mut-loop context for block {block_index} names binding {} without a matching mutable IterNext",
                            binding.binding
                        ),
                    );
                    continue;
                };
                let inside = iter_span.file() == block.span.file()
                    && iter_span.start() <= block.span.start()
                    && block.span.end() <= iter_span.end()
                    && (iter_span.start() < block.span.start()
                        || block.span.end() < iter_span.end());
                if !inside {
                    self.error(
                        block.span,
                        format!(
                            "lexical mut-loop context for block {block_index} names binding {} outside its enclosing loop span",
                            binding.binding
                        ),
                    );
                }
            }
        }
    }

    /// Validates the function-wide coupling between `IterNext` and
    /// `IterWriteBack`: every writeback must name the currently active
    /// mutable iteration binding (same root, slot and source), and every
    /// mutation of such a binding must be followed by a writeback in the same
    /// block before the next mutation, iteration advance or terminator.
    /// Lowering emits writeback immediately after each assignment or `mut`
    /// call on the loop binding, so missing, duplicated, out-of-order, reused
    /// or forged writebacks are rejected structurally.
    pub(super) fn verify_iteration_structure(&mut self, function: &MirFunction) {
        self.validate_lexical_mut_loops(function);
        let entry_states = iteration_entry_states(function);
        let mut_bindings: HashSet<LocalId> = function
            .blocks
            .iter()
            .flat_map(|block| block.instructions.iter())
            .filter_map(|instruction| match &instruction.kind {
                InstructionKind::IterNext {
                    dest,
                    mode: IterMode::Mut,
                    ..
                } => Some(*dest),
                _ => None,
            })
            .collect();
        for (block_index, block) in function.blocks.iter().enumerate() {
            let mut active = entry_states[block_index].clone();
            let mut pending: HashSet<LocalId> = HashSet::new();
            for instruction in &block.instructions {
                let span = instruction.span;
                match &instruction.kind {
                    InstructionKind::IterNext {
                        dest,
                        root,
                        slot,
                        source,
                        mode,
                        ..
                    } => {
                        if let Some(local) = pending.iter().next().copied() {
                            self.error(
                                span,
                                format!(
                                    "mut iteration binding {local} is mutated without a writeback before the next iteration advance"
                                ),
                            );
                        }
                        if *mode == IterMode::Mut {
                            if active.contains_key(dest) {
                                self.error(
                                    span,
                                    format!(
                                        "mut iteration binding {dest} is reused by another IterNext; each `for mut` binding has one active iteration"
                                    ),
                                );
                            }
                            if active.iter().any(|(binding, metadata)| {
                                binding != dest && metadata.slot == *slot
                            }) {
                                self.error(
                                    span,
                                    format!(
                                        "iteration slot {slot} is shared by active `for mut` bindings"
                                    ),
                                );
                            }
                            active.insert(
                                *dest,
                                ActiveMutIteration {
                                    root: *root,
                                    slot: *slot,
                                    source: *source,
                                    body: Some(iteration_body_entry(function, block_index)),
                                },
                            );
                        } else {
                            if active.contains_key(dest) {
                                self.error(
                                    span,
                                    format!(
                                        "IterNext reuses active mut iteration binding {dest} in a different iteration context"
                                    ),
                                );
                            }
                            if active.values().any(|metadata| metadata.slot == *slot) {
                                self.error(
                                    span,
                                    format!(
                                        "iteration slot {slot} is shared by an active `for mut` binding"
                                    ),
                                );
                            }
                            active.remove(dest);
                        }
                    }
                    InstructionKind::IterWriteBack {
                        value,
                        root,
                        slot,
                        source,
                    } => {
                        let matches_active = active.get(value).is_some_and(|metadata| {
                            metadata.root == *root
                                && metadata.slot == *slot
                                && metadata.source == *source
                        });
                        if !matches_active {
                            self.error(
                                span,
                                format!(
                                    "iteration writeback for {value} does not match a `for mut` iteration binding, root, slot and source that is active here"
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
                    InstructionKind::Call { dest, target, args } => {
                        if let Some(dest) = dest
                            && let Err(message) =
                                record_iteration_write(&active, &mut_bindings, &mut pending, *dest)
                        {
                            self.error(span, message);
                        }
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
                                if !matches!(
                                    mode,
                                    ParamMode::Mut | ParamMode::MutReceiver | ParamMode::Take
                                ) {
                                    continue;
                                }
                                let Operand::Local(local) = arg else {
                                    continue;
                                };
                                if let Err(message) = record_iteration_write(
                                    &active,
                                    &mut_bindings,
                                    &mut pending,
                                    *local,
                                ) {
                                    self.error(span, message);
                                }
                            }
                        }
                    }
                    InstructionKind::EnumUnpack { dests, .. } => {
                        for dest in dests {
                            if let Err(message) =
                                record_iteration_write(&active, &mut_bindings, &mut pending, *dest)
                            {
                                self.error(span, message);
                            }
                        }
                    }
                    _ => {
                        if let Some(dest) = instruction_dest(&instruction.kind)
                            && let Err(message) =
                                record_iteration_write(&active, &mut_bindings, &mut pending, dest)
                        {
                            self.error(span, message);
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

/// The single active `for mut` iteration associated with an MIR binding.
#[derive(Clone, Debug, PartialEq, Eq)]
struct ActiveMutIteration {
    root: LocalId,
    slot: LocalId,
    source: IterSourceKind,
    /// The found-true successor that starts this loop body region, or `None`
    /// for a binding lexically enclosing a disconnected dead-code block
    /// lowered inside a `for mut` body.
    body: Option<usize>,
}

fn iteration_body_entry(function: &MirFunction, block_index: usize) -> usize {
    let block = &function.blocks[block_index];
    let found = block
        .instructions
        .last()
        .and_then(|instruction| match &instruction.kind {
            InstructionKind::IterNext { found, .. } => Some(*found),
            _ => None,
        });
    match &block.terminator.kind {
        TerminatorKind::Branch {
            condition: Operand::Local(condition),
            then_block,
            ..
        } if found == Some(*condition) && then_block.index() < function.blocks.len() => {
            then_block.index()
        }
        _ => block_index,
    }
}

fn step_active_iterations(
    active: &mut HashMap<LocalId, ActiveMutIteration>,
    kind: &InstructionKind,
    body: usize,
) {
    if let InstructionKind::IterNext {
        dest,
        root,
        slot,
        source,
        mode,
        ..
    } = kind
    {
        if *mode == IterMode::Mut {
            active.insert(
                *dest,
                ActiveMutIteration {
                    root: *root,
                    slot: *slot,
                    source: *source,
                    body: Some(body),
                },
            );
        } else {
            active.remove(dest);
        }
    }
}

fn meet_active_iterations(
    existing: &HashMap<LocalId, ActiveMutIteration>,
    incoming: &HashMap<LocalId, ActiveMutIteration>,
) -> HashMap<LocalId, ActiveMutIteration> {
    existing
        .iter()
        .filter(|(binding, metadata)| incoming.get(*binding) == Some(*metadata))
        .map(|(binding, metadata)| (*binding, metadata.clone()))
        .collect()
}

fn lexical_bindings_for_block(
    function: &MirFunction,
    block_index: usize,
) -> Option<&[LexicalMutLoopBinding]> {
    function
        .lexical_mut_loops
        .iter()
        .find(|entry| entry.block == block_index)
        .map(|entry| entry.bindings.as_slice())
}

fn lexical_binding_present(
    function: &MirFunction,
    block_index: usize,
    binding: LocalId,
    metadata: &ActiveMutIteration,
) -> bool {
    lexical_bindings_for_block(function, block_index).is_some_and(|bindings| {
        bindings.iter().any(|lexical| {
            lexical.binding == binding
                && lexical.root == metadata.root
                && lexical.slot == metadata.slot
                && lexical.source == metadata.source
        })
    })
}

/// CFG components used by the structural active-iteration analysis.
///
/// Component 0 is the entry block's forward-reachable component, rooted at
/// block 0; its dominance ignores incoming edges from unreachable blocks.
/// Every unreachable block shares component 1, whose roots are all
/// predecessor-free unreachable blocks plus an arbitrary uncovered block for
/// each unreachable cycle source. Treating the roots like a virtual super
/// root ensures every unreachable path participates in dominance and active
/// state merges, so valid dead-code loops verify while cross-root bypasses
/// cannot launder forged writebacks.
struct CfgComponents {
    roots: Vec<usize>,
    component: Vec<usize>,
}

fn cfg_components(function: &MirFunction) -> CfgComponents {
    let block_count = function.blocks.len();
    if block_count == 0 {
        return CfgComponents {
            roots: Vec::new(),
            component: Vec::new(),
        };
    }
    let mut successors = vec![Vec::new(); block_count];
    let mut predecessors = vec![Vec::new(); block_count];
    for (block_index, block) in function.blocks.iter().enumerate() {
        for successor in terminator_successors(&block.terminator) {
            if successor >= block_count {
                continue;
            }
            if !successors[block_index].contains(&successor) {
                successors[block_index].push(successor);
                predecessors[successor].push(block_index);
            }
        }
    }
    let mut reachable = vec![false; block_count];
    let mut stack = vec![0usize];
    reachable[0] = true;
    while let Some(block_index) = stack.pop() {
        for &successor in &successors[block_index] {
            if !reachable[successor] {
                reachable[successor] = true;
                stack.push(successor);
            }
        }
    }
    let component: Vec<usize> = reachable
        .iter()
        .map(|is_reachable| usize::from(!is_reachable))
        .collect();
    let mut roots = vec![0usize];
    if reachable.iter().all(|is_reachable| *is_reachable) {
        return CfgComponents { roots, component };
    }

    // Only unreachable-to-unreachable predecessors make an unreachable
    // block non-root; incoming edges from the reachable component are
    // impossible by forward closure, and edges into the reachable
    // component do not affect unreachable roots.
    let has_unreachable_predecessor: Vec<bool> = predecessors
        .iter()
        .enumerate()
        .map(|(block_index, block_predecessors)| {
            !reachable[block_index]
                && block_predecessors
                    .iter()
                    .any(|predecessor| !reachable[*predecessor])
        })
        .collect();
    let mut covered = reachable;
    let add_root = |root: usize, roots: &mut Vec<usize>, covered: &mut Vec<bool>| {
        roots.push(root);
        let mut stack = vec![root];
        covered[root] = true;
        while let Some(block_index) = stack.pop() {
            for &successor in &successors[block_index] {
                if !covered[successor] {
                    covered[successor] = true;
                    stack.push(successor);
                }
            }
        }
    };
    for block_index in 0..block_count {
        if !covered[block_index] && !has_unreachable_predecessor[block_index] {
            add_root(block_index, &mut roots, &mut covered);
        }
    }
    for block_index in 0..block_count {
        if !covered[block_index] {
            add_root(block_index, &mut roots, &mut covered);
        }
    }
    CfgComponents { roots, component }
}

/// Computes standard CFG dominator sets per component:
/// `dominators[block][dominator]` is true when every path from the
/// component root to `block` passes through `dominator`.
fn compute_dominators(function: &MirFunction, components: &CfgComponents) -> Vec<Vec<bool>> {
    let block_count = function.blocks.len();
    if block_count == 0 {
        return Vec::new();
    }
    let mut predecessors = vec![Vec::new(); block_count];
    for (block_index, block) in function.blocks.iter().enumerate() {
        for successor in terminator_successors(&block.terminator) {
            if successor < block_count {
                predecessors[successor].push(block_index);
            }
        }
    }
    let mut is_root = vec![false; block_count];
    let mut dominators = vec![vec![false; block_count]; block_count];
    for dominators_row in &mut dominators {
        dominators_row.fill(true);
    }
    for &root in &components.roots {
        is_root[root] = true;
        dominators[root].fill(false);
        dominators[root][root] = true;
    }
    loop {
        let mut changed = false;
        for block_index in 0..block_count {
            if is_root[block_index] {
                continue;
            }
            let component_predecessors: Vec<usize> = predecessors[block_index]
                .iter()
                .copied()
                .filter(|predecessor| {
                    components.component[*predecessor] == components.component[block_index]
                })
                .collect();
            let mut next = if let Some((first, rest)) = component_predecessors.split_first() {
                let mut set = dominators[*first].clone();
                for predecessor in rest {
                    for dominator in 0..block_count {
                        set[dominator] = set[dominator] && dominators[*predecessor][dominator];
                    }
                }
                set
            } else {
                vec![false; block_count]
            };
            next[block_index] = true;
            if next != dominators[block_index] {
                dominators[block_index] = next;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    dominators
}

fn iteration_entry_states(function: &MirFunction) -> Vec<HashMap<LocalId, ActiveMutIteration>> {
    let block_count = function.blocks.len();
    let mut entries: Vec<Option<HashMap<LocalId, ActiveMutIteration>>> = vec![None; block_count];
    if block_count == 0 {
        return Vec::new();
    }
    let components = cfg_components(function);
    let dominators = compute_dominators(function, &components);
    let mut queue = VecDeque::new();
    let mut queued = vec![false; block_count];
    for &root in &components.roots {
        let mut initial = HashMap::new();
        if components.component[root] == 1
            && let Some(lexical_bindings) = lexical_bindings_for_block(function, root)
        {
            for binding in lexical_bindings {
                initial.insert(
                    binding.binding,
                    ActiveMutIteration {
                        root: binding.root,
                        slot: binding.slot,
                        source: binding.source,
                        body: None,
                    },
                );
            }
        }
        entries[root] = Some(initial);
        queued[root] = true;
        queue.push_back(root);
    }
    while let Some(block_index) = queue.pop_front() {
        queued[block_index] = false;
        let Some(entry) = entries[block_index].clone() else {
            continue;
        };
        let block = &function.blocks[block_index];
        let body = iteration_body_entry(function, block_index);
        let mut active = entry;
        for instruction in &block.instructions {
            step_active_iterations(&mut active, &instruction.kind, body);
        }
        let iteration_branch = block
            .instructions
            .last()
            .and_then(|instruction| match &instruction.kind {
                InstructionKind::IterNext { dest, found, .. } => Some((*dest, *found)),
                _ => None,
            });
        let iteration_edge = match &block.terminator.kind {
            TerminatorKind::Branch {
                condition: Operand::Local(condition),
                else_block,
                ..
            } => iteration_branch.and_then(|(dest, found)| {
                (*condition == found).then_some((dest, else_block.index()))
            }),
            _ => None,
        };
        for successor in terminator_successors(&block.terminator) {
            if successor >= block_count
                || components.component[successor] != components.component[block_index]
            {
                continue;
            }
            let mut incoming = active.clone();
            if let Some((dest, false_successor)) = iteration_edge
                && successor == false_successor
            {
                incoming.remove(&dest);
            }
            // CFG-active status belongs to the loop-body region dominated
            // by the found-true successor. Lexical dead-code context belongs
            // to blocks lowered inside the same loop body. Blocks reached
            // through a found-false exit or any other bypassing path lose the
            // binding.
            incoming.retain(|binding, metadata| match metadata.body {
                Some(body) => dominators
                    .get(successor)
                    .and_then(|row| row.get(body))
                    .copied()
                    .unwrap_or(false),
                None => lexical_binding_present(function, successor, *binding, metadata),
            });
            let changed = match &mut entries[successor] {
                None => {
                    entries[successor] = Some(incoming);
                    true
                }
                Some(existing) => {
                    let merged = meet_active_iterations(existing, &incoming);
                    let changed = merged != *existing;
                    *existing = merged;
                    changed
                }
            };
            if changed && !queued[successor] {
                queued[successor] = true;
                queue.push_back(successor);
            }
        }
    }
    entries
        .into_iter()
        .map(|entry| entry.unwrap_or_default())
        .collect()
}

fn record_iteration_write(
    active: &HashMap<LocalId, ActiveMutIteration>,
    mut_bindings: &HashSet<LocalId>,
    pending: &mut HashSet<LocalId>,
    local: LocalId,
) -> Result<(), String> {
    if active.contains_key(&local) {
        if !pending.insert(local) {
            return Err(format!(
                "mut iteration binding {local} is mutated again before its writeback"
            ));
        }
    } else if mut_bindings.contains(&local) {
        return Err(format!(
            "mut iteration binding {local} is mutated while its iteration is not active"
        ));
    } else if active.values().any(|metadata| metadata.slot == local) {
        return Err(format!(
            "cannot modify active iteration slot {local}; the slot is written only by its IterNext and read by IterWriteBack"
        ));
    }
    Ok(())
}
