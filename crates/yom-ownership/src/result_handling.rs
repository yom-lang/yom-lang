//! Mandatory `Result` handling (P3.30, ADR-019).
//!
//! A separate analysis over merged MIR that runs in the driver
//! after ordinary ownership succeeds and before MIR verification.
//! The fixed point is factored per single outstanding outcome:
//! for each potential production site (parameter entry, call
//! destination, completed constructor shell, owned extraction,
//! unpacked binding, or a `mut`-replacement transfer back from a
//! callee) one independent run propagates each possible
//! `(origin, pending representative set)` fact — deduplicated by
//! fact, never by whole execution history — so unrelated outcomes,
//! branches and flags never multiply into cross-products, and
//! successive executions of the same site (loop iterations) spawn
//! distinct representative sets that handling one never discharges
//! for another. Copy/clone add a representative to the instance
//! they copy; move transfers it; exhaustive `match`/`?` dispatch,
//! return, explicit `discard_result`, aggregate store, and a
//! completed `take` or Copy-result read call discharge the whole
//! dynamic instance on that path. Losing the last pending
//! representative at an overwrite, temporary cleanup, scope exit,
//! or normal return is `E2025`, reported at the outcome's origin
//! with the loss site as a related location; distinct loss sites
//! for one origin are all retained.
//!
//! Borrowed field/element views start no obligation; an owned copy
//! extracted from an untracked borrowed value spawns a fresh
//! outcome at the extraction site (classified by a separate
//! path-insensitive may-provenance analysis: tracked vs untracked
//! per local, needed only to tell extraction from transfer of an
//! already tracked value). `take` parameters and Copy `Result`
//! read parameters start a fresh obligation in the callee even
//! without callers; other borrowed parameters start none. A direct
//! `mut` argument may be replaced by the callee: per-parameter
//! replacement summaries (unchanged / replaced-pending /
//! replaced-handled on normal returns, propagated through
//! forwarding calls to a fixed point) retire the caller's old
//! representative on possible overwrite and spawn the replacement
//! as a fresh caller obligation. Abort-only trap terminators are
//! not normal returns and never report a loss. Compiler drop-flag
//! branches are pruned by known per-path values for the locals an
//! origin actually tracks (as in ordinary ownership), so a guarded
//! drop that cannot execute is never mistaken for a loss.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};

use yom_diagnostics::{Diagnostic, DiagnosticCode, RelatedDiagnostic};
use yom_mir::{
    CallTarget, Instruction, InstructionKind, LocalId, MirEnum, MirFunction, MirModule, MirStruct,
    Operand, ParamMode, TerminatorKind,
};
use yom_resolve::SymbolId;
use yom_source::SourceSpan;
use yom_types::{ConstValue, Type};

/// Provenance bits from the may-analysis: a local may hold an
/// untracked borrowed value, a tracked outcome value, or both.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Bit {
    Tracked,
    Untracked,
}

/// What a callee may do to a direct `mut` parameter slot on a
/// normal return (also the slot disposition in summary runs).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Effect {
    Unchanged,
    ReplacedPending,
    ReplacedHandled,
}

type Summaries = HashMap<(SymbolId, usize), BTreeSet<Effect>>;

/// Validates mandatory `Result` handling for every function, method
/// and test body in `module`, returning `E2025` diagnostics in
/// deterministic (origin span, message, loss span) order.
pub fn validate_result_handling(module: &MirModule) -> Vec<Diagnostic> {
    let ctx = ModuleCtx::new(module);
    let summaries = compute_summaries(&ctx);
    let mut diagnostics = Vec::new();
    for function in ctx.all_functions() {
        let may = may_classes_for(&ctx, function, &summaries);
        let mut analyzer = Analyzer::new(&ctx, function, may, &summaries);
        let _runs = analyzer.run_all_origins();
        diagnostics.extend(analyzer.diagnostics());
    }
    let sort_key = |diagnostic: &Diagnostic| {
        (
            diagnostic
                .span
                .map(|span| (span.file(), span.start(), span.end())),
            diagnostic.message.clone(),
            diagnostic
                .related
                .first()
                .and_then(|related| related.span)
                .map(|span| (span.file(), span.start(), span.end())),
            diagnostic
                .related
                .first()
                .map(|related| related.message.clone()),
        )
    };
    diagnostics.sort_by_key(|diagnostic| sort_key(diagnostic));
    diagnostics.dedup();
    diagnostics
}

/// Shared module-level metadata for the factored runs.
struct ModuleCtx {
    enums: HashMap<SymbolId, MirEnum>,
    structs: HashMap<SymbolId, MirStruct>,
    signatures: HashMap<SymbolId, (Vec<ParamMode>, Type)>,
    functions: Vec<MirFunction>,
    test_functions: Vec<MirFunction>,
}

impl ModuleCtx {
    fn new(module: &MirModule) -> Self {
        let enums = module
            .enums
            .iter()
            .map(|enumeration| (enumeration.symbol, enumeration.clone()))
            .collect();
        let structs = module
            .structs
            .iter()
            .map(|structure| (structure.symbol, structure.clone()))
            .collect();
        let mut signatures = HashMap::new();
        for function in &module.functions {
            if let Some(symbol) = function.symbol {
                signatures.insert(symbol, (param_modes(function), function.return_type));
            }
        }
        Self {
            enums,
            structs,
            signatures,
            functions: module.functions.clone(),
            test_functions: module
                .tests
                .iter()
                .map(|test| test.function.clone())
                .collect(),
        }
    }

    fn all_functions(&self) -> Vec<&MirFunction> {
        self.functions
            .iter()
            .chain(self.test_functions.iter())
            .collect()
    }

    fn is_result_type(&self, ty: Type) -> bool {
        match ty {
            Type::Enum(symbol) => self
                .enums
                .get(&symbol)
                .is_some_and(|enumeration| enumeration.name.starts_with("Result[")),
            _ => false,
        }
    }

    fn is_copy_type(&self, ty: Type) -> bool {
        match ty {
            Type::Enum(symbol) => self
                .enums
                .get(&symbol)
                .is_some_and(|enumeration| enumeration.copyable),
            _ => false,
        }
    }

    fn display_type(&self, ty: Type) -> String {
        match ty {
            Type::Enum(symbol) => self
                .enums
                .get(&symbol)
                .map(|enumeration| enumeration.name.clone())
                .unwrap_or_else(|| ty.name()),
            other => other.name(),
        }
    }

    fn result_error_type(&self, ty: Type) -> Option<Type> {
        let Type::Enum(symbol) = ty else {
            return None;
        };
        let enumeration = self.enums.get(&symbol)?;
        let err_variant = enumeration
            .variants
            .iter()
            .find(|variant| variant.name == "Err")?;
        err_variant.payload.first().map(|field| field.ty)
    }
}

fn param_modes(function: &MirFunction) -> Vec<ParamMode> {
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
        .collect()
}

fn local_ty(function: &MirFunction, local: LocalId) -> Type {
    function
        .locals
        .get(local.index())
        .map(|entry| entry.ty)
        .unwrap_or(Type::Error)
}

fn local_meta(function: &MirFunction, local: LocalId) -> Option<&yom_mir::MirLocal> {
    function.locals.get(local.index())
}

/// The `mut` Result parameters of a function, as
/// `(parameter index, parameter local)` pairs.
fn mut_result_params(ctx: &ModuleCtx, function: &MirFunction) -> Vec<(usize, LocalId)> {
    function
        .params
        .iter()
        .enumerate()
        .filter_map(|(index, param)| {
            let local = local_meta(function, *param)?;
            if local.param_mode == ParamMode::Mut && ctx.is_result_type(local.ty) {
                Some((index, *param))
            } else {
                None
            }
        })
        .collect()
}

/// Computes `mut` replacement summaries as a least fixed point
/// by ascending Kleene iteration from the empty assignment.
///
/// Termination needs no round cap: summaries only ever grow
/// (each round unions newly observed normal-return effects into
/// the current sets), and the lattice is finite — each parameter
/// admits only the three `Effect` values — so every round that
/// does not stop adds at least one previously absent
/// `(parameter, effect)` pair, bounding the rounds by the lattice
/// height `3 * (#mut parameters)` plus one confirming round,
/// regardless of forwarding-chain depth or recursion. Starting
/// from empty (rather than assuming `Unchanged`) is what keeps
/// unconditional overwrites exact: `Unchanged` enters a summary
/// only when a normal return actually observes the slot
/// unchanged, and a forwarded call whose summary is not yet
/// known contributes no paths this round and is revisited as its
/// summary grows.
fn compute_summaries(ctx: &ModuleCtx) -> Summaries {
    let mut summaries: Summaries = HashMap::new();
    for function in &ctx.functions {
        let Some(symbol) = function.symbol else {
            continue;
        };
        for (index, _) in mut_result_params(ctx, function) {
            summaries.insert((symbol, index), BTreeSet::new());
        }
    }
    if summaries.is_empty() {
        return summaries;
    }
    loop {
        let mut changed = false;
        for function in ctx.all_functions() {
            let Some(symbol) = function.symbol else {
                continue;
            };
            let params = mut_result_params(ctx, function);
            if params.is_empty() {
                continue;
            }
            let observed: Vec<((SymbolId, usize), BTreeSet<Effect>)> = {
                let may = may_classes_for(ctx, function, &summaries);
                let mut analyzer = Analyzer::new(ctx, function, may, &summaries);
                let runs = analyzer.run_all_origins();
                params
                    .iter()
                    .map(|(index, slot)| {
                        (
                            (symbol, *index),
                            analyzer.compute_summary(&runs, *slot, symbol, *index),
                        )
                    })
                    .collect()
            };
            for (key, effects) in observed {
                let entry = summaries.entry(key).or_default();
                let before = entry.len();
                entry.extend(effects);
                if entry.len() != before {
                    changed = true;
                }
            }
        }
        if !changed {
            return summaries;
        }
    }
}

// ---------------------------------------------------------------------------
// May-provenance (tracked vs untracked per Result local)
// ---------------------------------------------------------------------------

/// Path-insensitive may-classes per block entry, plus the operand
/// class recorded at each copy/clone/move instruction.
struct MayInfo {
    in_classes: Vec<BTreeMap<LocalId, BTreeSet<Bit>>>,
    operand_class: HashMap<(usize, usize), BTreeSet<Bit>>,
}

fn may_classes_for(ctx: &ModuleCtx, function: &MirFunction, summaries: &Summaries) -> MayInfo {
    let mut in_classes: Vec<Option<BTreeMap<LocalId, BTreeSet<Bit>>>> =
        vec![None; function.blocks.len()];
    let mut operand_class: HashMap<(usize, usize), BTreeSet<Bit>> = HashMap::new();
    if function.blocks.is_empty() {
        return MayInfo {
            in_classes: Vec::new(),
            operand_class,
        };
    }
    let mut initial: BTreeMap<LocalId, BTreeSet<Bit>> = BTreeMap::new();
    for (index, local) in function.locals.iter().enumerate() {
        if !ctx.is_result_type(local.ty) {
            continue;
        }
        let local_id = LocalId::from_index(index);
        let bits: BTreeSet<Bit> = if local.is_borrowed {
            BTreeSet::from([Bit::Untracked])
        } else if local.is_param {
            if local.param_mode == ParamMode::Take
                || (local.param_mode == ParamMode::Read && ctx.is_copy_type(local.ty))
            {
                BTreeSet::from([Bit::Tracked])
            } else {
                BTreeSet::from([Bit::Untracked])
            }
        } else {
            BTreeSet::new()
        };
        if !bits.is_empty() {
            initial.insert(local_id, bits);
        }
    }
    in_classes[0] = Some(initial);
    let mut worklist: VecDeque<usize> = VecDeque::new();
    let mut queued: HashSet<usize> = HashSet::new();
    worklist.push_back(0);
    queued.insert(0);
    while let Some(block_index) = worklist.pop_front() {
        queued.remove(&block_index);
        let Some(mut state) = in_classes[block_index].clone() else {
            continue;
        };
        let block = &function.blocks[block_index];
        for (instruction_index, instruction) in block.instructions.iter().enumerate() {
            if let InstructionKind::Copy { source, .. } | InstructionKind::Clone { source, .. } =
                &instruction.kind
            {
                operand_class.insert(
                    (block_index, instruction_index),
                    operand_bits(&state, source),
                );
            } else if let InstructionKind::Move { source, .. } = &instruction.kind {
                operand_class.insert(
                    (block_index, instruction_index),
                    state.get(source).cloned().unwrap_or_default(),
                );
            }
            may_apply(ctx, function, summaries, &mut state, instruction);
        }
        let mut joined_any = false;
        for successor in block_successors(&block.terminator) {
            if successor >= function.blocks.len() {
                continue;
            }
            let changed = match &in_classes[successor] {
                None => {
                    in_classes[successor] = Some(state.clone());
                    true
                }
                Some(existing) => {
                    let mut joined = existing.clone();
                    for (local, bits) in &state {
                        joined
                            .entry(*local)
                            .or_default()
                            .extend(bits.iter().copied());
                    }
                    if joined != *existing {
                        in_classes[successor] = Some(joined);
                        true
                    } else {
                        false
                    }
                }
            };
            if changed {
                joined_any = true;
                if queued.insert(successor) {
                    worklist.push_back(successor);
                }
            }
        }
        let _ = joined_any;
    }
    MayInfo {
        in_classes: in_classes
            .into_iter()
            .map(Option::unwrap_or_default)
            .collect(),
        operand_class,
    }
}

fn operand_bits(state: &BTreeMap<LocalId, BTreeSet<Bit>>, operand: &Operand) -> BTreeSet<Bit> {
    match operand {
        Operand::Local(local) => state.get(local).cloned().unwrap_or_default(),
        Operand::Const(_) => BTreeSet::new(),
    }
}

fn may_set(
    ctx: &ModuleCtx,
    function: &MirFunction,
    state: &mut BTreeMap<LocalId, BTreeSet<Bit>>,
    local: LocalId,
    bits: BTreeSet<Bit>,
) {
    if ctx.is_result_type(local_ty(function, local)) && !bits.is_empty() {
        state.insert(local, bits);
    } else {
        state.remove(&local);
    }
}

/// One instruction's may-provenance transfer (also used to replay
/// a block prefix when answering class queries).
fn may_apply(
    ctx: &ModuleCtx,
    function: &MirFunction,
    summaries: &Summaries,
    state: &mut BTreeMap<LocalId, BTreeSet<Bit>>,
    instruction: &Instruction,
) {
    match &instruction.kind {
        InstructionKind::Const { dest, .. }
        | InstructionKind::MakeString { dest, .. }
        | InstructionKind::StructAlloc { dest, .. }
        | InstructionKind::ArrayAlloc { dest, .. }
        | InstructionKind::Unary { dest, .. }
        | InstructionKind::Binary { dest, .. } => {
            may_set(ctx, function, state, *dest, BTreeSet::new())
        }
        InstructionKind::EnumAlloc { dest, .. } | InstructionKind::Convert { dest, .. } => {
            may_set(ctx, function, state, *dest, BTreeSet::from([Bit::Tracked]));
        }
        InstructionKind::Copy { dest, source } | InstructionKind::Clone { dest, source } => {
            let bits = operand_bits(state, source);
            may_set(ctx, function, state, *dest, bits);
        }
        InstructionKind::Move { dest, source } => {
            let bits = state.get(source).cloned().unwrap_or_default();
            may_set(ctx, function, state, *dest, bits);
        }
        InstructionKind::FieldLoad { dest, .. } | InstructionKind::IndexLoad { dest, .. } => {
            may_set(
                ctx,
                function,
                state,
                *dest,
                BTreeSet::from([Bit::Untracked]),
            );
        }
        InstructionKind::EnumUnpack { dests, .. } => {
            for dest in dests {
                may_set(ctx, function, state, *dest, BTreeSet::from([Bit::Tracked]));
            }
        }
        InstructionKind::FieldStore { .. }
        | InstructionKind::EnumFieldStore { .. }
        | InstructionKind::IndexStore { .. }
        | InstructionKind::Drop { .. }
        | InstructionKind::Borrow { .. }
        | InstructionKind::BorrowMut { .. }
        | InstructionKind::EndBorrow { .. }
        | InstructionKind::IterWriteBack { .. } => {
            if let InstructionKind::Drop { local } = &instruction.kind {
                state.remove(local);
            }
        }
        InstructionKind::IterNext { dest, .. } => {
            may_set(ctx, function, state, *dest, BTreeSet::new());
        }
        InstructionKind::Call { dest, target, args } => {
            if let CallTarget::Function(symbol) = target
                && let Some((modes, _)) = ctx.signatures.get(symbol)
            {
                for (index, arg) in args.iter().enumerate() {
                    // Only a direct-slot mut argument can be replaced
                    // in the caller; borrowed projections are interior.
                    if modes.get(index).copied() != Some(ParamMode::Mut) {
                        continue;
                    }
                    let Operand::Local(local) = arg else {
                        continue;
                    };
                    let Some(meta) = local_meta(function, *local) else {
                        continue;
                    };
                    if meta.is_borrowed || !ctx.is_result_type(meta.ty) {
                        continue;
                    }
                    let effects = summaries
                        .get(&(*symbol, index))
                        .cloned()
                        .unwrap_or_else(|| BTreeSet::from([Effect::Unchanged]));
                    let mut bits: BTreeSet<Bit> = BTreeSet::new();
                    if effects.contains(&Effect::Unchanged) {
                        bits.extend(state.get(local).cloned().unwrap_or_default());
                    }
                    if effects.contains(&Effect::ReplacedPending)
                        || effects.contains(&Effect::ReplacedHandled)
                    {
                        bits.insert(Bit::Tracked);
                    }
                    may_set(ctx, function, state, *local, bits);
                }
            }
            if let Some(dest) = dest {
                may_set(ctx, function, state, *dest, BTreeSet::from([Bit::Tracked]));
            }
        }
    }
}

fn block_successors(terminator: &yom_mir::Terminator) -> Vec<usize> {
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

// ---------------------------------------------------------------------------
// Per-origin factored analysis
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OriginKind {
    Parameter,
    Call,
    Constructor,
    CopyExtract,
    CloneExtract,
    MoveExtract,
    Unpack,
    Replacement,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum OriginKey {
    Parameter(LocalId),
    Site {
        block: usize,
        instruction: usize,
        dest: Option<LocalId>,
    },
}

#[derive(Clone, Debug)]
struct OriginInfo {
    kind: OriginKind,
    span: SourceSpan,
    ty: Type,
    display: String,
    binding: Option<String>,
    key: OriginKey,
    /// Source local for extraction origins.
    source_local: Option<LocalId>,
}

impl OriginInfo {
    fn is_site(
        &self,
        kind: OriginKind,
        block: usize,
        instruction: usize,
        dest: Option<LocalId>,
    ) -> bool {
        self.kind == kind
            && self.key
                == OriginKey::Site {
                    block,
                    instruction,
                    dest,
                }
    }
}

/// A `Result` shell under construction: allocation site, active
/// variant, and payload fields stored so far.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct BuiltShell {
    alloc_block: usize,
    alloc_instruction: usize,
    variant_index: usize,
    stored_fields: BTreeSet<usize>,
}

/// One factored possibility for a single origin: disjoint pending
/// representative sets (one per live dynamic outcome from this
/// site), disjoint handled sets, known drop-flag values for
/// tracked locals, shells under construction (constructor origin
/// only), and the extraction source class (extraction origins).
#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Possibility {
    pending: BTreeSet<BTreeSet<LocalId>>,
    handled: BTreeSet<BTreeSet<LocalId>>,
    flags: BTreeMap<LocalId, bool>,
    built: BTreeMap<LocalId, BuiltShell>,
    source_class: BTreeSet<Bit>,
}

#[derive(Clone, Debug)]
struct Loss {
    origin: usize,
    loss_span: SourceSpan,
    binding: Option<String>,
    trigger: Option<LocalId>,
}

struct OriginRun {
    in_states: Vec<BTreeSet<Possibility>>,
}

struct Analyzer<'a> {
    ctx: &'a ModuleCtx,
    function: &'a MirFunction,
    may: MayInfo,
    summaries: &'a Summaries,
    origins: Vec<OriginInfo>,
    losses: HashMap<(usize, SourceSpan), Loss>,
    read_locals: HashSet<LocalId>,
    max_possibilities: usize,
    suppress_losses: bool,
}

impl<'a> Analyzer<'a> {
    fn new(
        ctx: &'a ModuleCtx,
        function: &'a MirFunction,
        may: MayInfo,
        summaries: &'a Summaries,
    ) -> Self {
        let origins = enumerate_origins(ctx, function);
        Self {
            ctx,
            function,
            may,
            summaries,
            origins,
            losses: HashMap::new(),
            read_locals: collect_read_locals(function),
            max_possibilities: 0,
            suppress_losses: false,
        }
    }

    fn run_all_origins(&mut self) -> Vec<OriginRun> {
        let mut runs = Vec::with_capacity(self.origins.len());
        for origin in 0..self.origins.len() {
            runs.push(self.run_origin(origin));
        }
        runs
    }

    fn run_origin(&mut self, origin: usize) -> OriginRun {
        let block_count = self.function.blocks.len();
        let mut in_states: Vec<BTreeSet<Possibility>> = vec![BTreeSet::new(); block_count];
        let mut processed: Vec<BTreeSet<Possibility>> = vec![BTreeSet::new(); block_count];
        if block_count == 0 {
            return OriginRun { in_states };
        }
        let info = self.origins[origin].clone();
        let mut initial = Possibility::default();
        if let OriginKey::Parameter(param) = info.key {
            initial.pending.insert(BTreeSet::from([param]));
        }
        if matches!(
            info.kind,
            OriginKind::CopyExtract | OriginKind::CloneExtract | OriginKind::MoveExtract
        ) && let Some(source) = info.source_local
        {
            initial.source_class = self
                .may
                .in_classes
                .first()
                .and_then(|classes| classes.get(&source).cloned())
                .unwrap_or_default();
        }
        in_states[0].insert(initial);
        self.max_possibilities = self.max_possibilities.max(1);
        let mut worklist: VecDeque<usize> = VecDeque::new();
        let mut queued: HashSet<usize> = HashSet::new();
        worklist.push_back(0);
        queued.insert(0);
        while let Some(block_index) = worklist.pop_front() {
            queued.remove(&block_index);
            let fresh: Vec<Possibility> = in_states[block_index]
                .difference(&processed[block_index])
                .cloned()
                .collect();
            if fresh.is_empty() {
                continue;
            }
            for state in fresh {
                processed[block_index].insert(state.clone());
                for (successor, out_state) in self.process_block(origin, block_index, &state) {
                    if successor < block_count && in_states[successor].insert(out_state) {
                        self.max_possibilities =
                            self.max_possibilities.max(in_states[successor].len());
                        if queued.insert(successor) {
                            worklist.push_back(successor);
                        }
                    }
                }
            }
        }
        OriginRun { in_states }
    }

    fn process_block(
        &mut self,
        origin: usize,
        block_index: usize,
        initial: &Possibility,
    ) -> Vec<(usize, Possibility)> {
        let block = &self.function.blocks[block_index];
        let mut states: Vec<Possibility> = vec![initial.clone()];
        for (instruction_index, instruction) in block.instructions.iter().enumerate() {
            let mut next: Vec<Possibility> = Vec::new();
            for state in states {
                next.extend(self.apply(origin, block_index, instruction_index, instruction, state));
            }
            states = next
                .into_iter()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            if states.is_empty() {
                break;
            }
        }
        let mut out = Vec::new();
        for mut state in states {
            match &block.terminator.kind {
                TerminatorKind::Goto { target } => {
                    out.push((target.index(), state));
                }
                TerminatorKind::Branch {
                    condition,
                    then_block,
                    else_block,
                } => {
                    let known = match condition {
                        Operand::Local(local) => state.flags.get(local).copied(),
                        Operand::Const(_) => None,
                    };
                    match known {
                        Some(true) => out.push((then_block.index(), state)),
                        Some(false) => out.push((else_block.index(), state)),
                        None => {
                            out.push((then_block.index(), state.clone()));
                            out.push((else_block.index(), state));
                        }
                    }
                }
                TerminatorKind::EnumDispatch { object, edges, .. } => {
                    if let Operand::Local(local) = object {
                        self.discharge_containing(&mut state, *local);
                    }
                    for edge in edges {
                        out.push((edge.target.index(), state.clone()));
                    }
                }
                TerminatorKind::Return { value } => {
                    if let Some(Operand::Local(local)) = value {
                        self.discharge_containing(&mut state, *local);
                    }
                    let instances: Vec<BTreeSet<LocalId>> = state.pending.iter().cloned().collect();
                    for instance in instances {
                        // A pending replacement still sitting in a
                        // direct `mut` slot copies back to the caller
                        // (tracked there as a replacement obligation);
                        // every other representative is lost here.
                        let effective: Vec<LocalId> = instance
                            .iter()
                            .copied()
                            .filter(|local| !self.is_mut_param(*local))
                            .collect();
                        if effective.is_empty() {
                            continue;
                        }
                        let trigger = effective
                            .iter()
                            .copied()
                            .filter(|local| self.named_local(*local).is_some())
                            .min()
                            .unwrap_or(effective[0]);
                        let reps: Vec<LocalId> = instance.iter().copied().collect();
                        self.record_loss(origin, block.terminator.span, Some(trigger), &reps);
                    }
                }
                TerminatorKind::Trap { .. } | TerminatorKind::ContractTrap { .. } => {}
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn apply(
        &mut self,
        origin: usize,
        block_index: usize,
        instruction_index: usize,
        instruction: &Instruction,
        state: Possibility,
    ) -> Vec<Possibility> {
        let span = instruction.span;
        let info = self.origins[origin].clone();
        match &instruction.kind {
            InstructionKind::Const { dest, value } => {
                let mut state = state;
                self.retire(origin, &mut state, *dest, span);
                self.set_flag(
                    origin,
                    &mut state,
                    *dest,
                    match value {
                        ConstValue::Bool(flag) => Some(*flag),
                        _ => None,
                    },
                );
                vec![state]
            }
            InstructionKind::MakeString { dest, .. }
            | InstructionKind::StructAlloc { dest, .. }
            | InstructionKind::ArrayAlloc { dest, .. }
            | InstructionKind::Unary { dest, .. }
            | InstructionKind::Binary { dest, .. }
            | InstructionKind::FieldLoad { dest, .. }
            | InstructionKind::IndexLoad { dest, .. } => {
                let mut state = state;
                self.retire(origin, &mut state, *dest, span);
                self.clear_flag(&mut state, *dest);
                self.update_source_class(
                    origin,
                    block_index,
                    instruction_index,
                    instruction,
                    &mut state,
                );
                vec![state]
            }
            InstructionKind::Convert { dest, .. } => {
                let mut state = state;
                self.retire(origin, &mut state, *dest, span);
                self.clear_flag(&mut state, *dest);
                if info.is_site(
                    OriginKind::Constructor,
                    block_index,
                    instruction_index,
                    Some(*dest),
                ) {
                    self.spawn(origin, &mut state, *dest, span);
                }
                self.update_source_class(
                    origin,
                    block_index,
                    instruction_index,
                    instruction,
                    &mut state,
                );
                vec![state]
            }
            InstructionKind::EnumAlloc {
                dest,
                enum_symbol,
                variant_index,
            } => {
                let mut state = state;
                self.retire(origin, &mut state, *dest, span);
                self.clear_flag(&mut state, *dest);
                if info.is_site(
                    OriginKind::Constructor,
                    block_index,
                    instruction_index,
                    Some(*dest),
                ) {
                    let payload_len = self
                        .ctx
                        .enums
                        .get(enum_symbol)
                        .and_then(|enumeration| enumeration.variants.get(*variant_index))
                        .map(|variant| variant.payload.len())
                        .unwrap_or(0);
                    if payload_len == 0 {
                        self.spawn(origin, &mut state, *dest, span);
                    } else {
                        state.built.insert(
                            *dest,
                            BuiltShell {
                                alloc_block: block_index,
                                alloc_instruction: instruction_index,
                                variant_index: *variant_index,
                                stored_fields: BTreeSet::new(),
                            },
                        );
                    }
                }
                self.update_source_class(
                    origin,
                    block_index,
                    instruction_index,
                    instruction,
                    &mut state,
                );
                vec![state]
            }
            InstructionKind::Copy { dest, source } => self.apply_copy_like(
                origin,
                block_index,
                instruction_index,
                instruction,
                state,
                *dest,
                source,
                false,
            ),
            InstructionKind::Clone { dest, source } => self.apply_copy_like(
                origin,
                block_index,
                instruction_index,
                instruction,
                state,
                *dest,
                source,
                false,
            ),
            InstructionKind::Move { dest, source } => self.apply_copy_like(
                origin,
                block_index,
                instruction_index,
                instruction,
                state,
                *dest,
                &Operand::Local(*source),
                true,
            ),
            InstructionKind::EnumUnpack { object, dests, .. } => {
                let mut state = state;
                self.discharge_containing(&mut state, *object);
                self.remove_from_handled(&mut state, *object);
                state.built.remove(object);
                for dest in dests {
                    if info.is_site(
                        OriginKind::Unpack,
                        block_index,
                        instruction_index,
                        Some(*dest),
                    ) {
                        self.spawn(origin, &mut state, *dest, span);
                    } else {
                        self.retire(origin, &mut state, *dest, span);
                    }
                    self.clear_flag(&mut state, *dest);
                }
                self.update_source_class(
                    origin,
                    block_index,
                    instruction_index,
                    instruction,
                    &mut state,
                );
                vec![state]
            }
            InstructionKind::FieldStore { value, .. }
            | InstructionKind::IndexStore { value, .. } => {
                let mut state = state;
                if let Operand::Local(local) = value {
                    self.discharge_containing(&mut state, *local);
                }
                vec![state]
            }
            InstructionKind::EnumFieldStore {
                object,
                value,
                field_index,
                ..
            } => {
                let mut state = state;
                if let Operand::Local(local) = value {
                    self.discharge_containing(&mut state, *local);
                }
                if info.kind == OriginKind::Constructor
                    && let Some(mut built) = state.built.remove(object)
                {
                    built.stored_fields.insert(*field_index);
                    let payload_len = match local_ty(self.function, *object) {
                        Type::Enum(symbol) => self
                            .ctx
                            .enums
                            .get(&symbol)
                            .and_then(|enumeration| enumeration.variants.get(built.variant_index))
                            .map(|variant| variant.payload.len())
                            .unwrap_or(0),
                        _ => 0,
                    };
                    if payload_len > 0 && built.stored_fields.len() >= payload_len {
                        self.spawn(origin, &mut state, *object, span);
                    } else {
                        state.built.insert(*object, built);
                    }
                }
                vec![state]
            }
            InstructionKind::Drop { local } => {
                let mut state = state;
                self.retire(origin, &mut state, *local, span);
                vec![state]
            }
            InstructionKind::Call { dest, target, args } => self.apply_call(
                origin,
                block_index,
                instruction_index,
                instruction,
                state,
                *dest,
                *target,
                args,
            ),
            InstructionKind::Borrow { .. }
            | InstructionKind::BorrowMut { .. }
            | InstructionKind::EndBorrow { .. }
            | InstructionKind::IterWriteBack { .. } => vec![state],
            InstructionKind::IterNext { dest, .. } => {
                let mut state = state;
                self.retire(origin, &mut state, *dest, span);
                self.clear_flag(&mut state, *dest);
                vec![state]
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_copy_like(
        &mut self,
        origin: usize,
        block_index: usize,
        instruction_index: usize,
        instruction: &Instruction,
        state: Possibility,
        dest: LocalId,
        source: &Operand,
        is_move: bool,
    ) -> Vec<Possibility> {
        let span = instruction.span;
        let info = self.origins[origin].clone();
        let kind = match &info.kind {
            OriginKind::CopyExtract => OriginKind::CopyExtract,
            OriginKind::CloneExtract => OriginKind::CloneExtract,
            _ => OriginKind::MoveExtract,
        };
        let _ = kind;
        let is_extraction_site =
            info.is_site(info.kind, block_index, instruction_index, Some(dest))
                && matches!(
                    info.kind,
                    OriginKind::CopyExtract | OriginKind::CloneExtract | OriginKind::MoveExtract
                );
        let source_local = match source {
            Operand::Local(local) => Some(*local),
            Operand::Const(_) => None,
        };
        let found = source_local.is_some_and(|local| {
            self.in_instance(&state, local, true) || self.in_instance(&state, local, false)
        });
        let finish = |analyzer: &mut Self, mut state: Possibility| -> Possibility {
            analyzer.update_source_class(
                origin,
                block_index,
                instruction_index,
                instruction,
                &mut state,
            );
            analyzer.propagate_flag_operand(&mut state, dest, source);
            state
        };
        if found {
            let mut state = state;
            let source_local = source_local.expect("found implies a local source");
            if is_move {
                self.move_rep(origin, &mut state, dest, source_local, span);
            } else {
                self.add_rep(origin, &mut state, dest, source_local, span);
            }
            return vec![finish(self, state)];
        }
        if is_extraction_site {
            let has_tracked = state.source_class.contains(&Bit::Tracked);
            let has_untracked = state.source_class.contains(&Bit::Untracked);
            if has_tracked && has_untracked {
                let mut spawned = state.clone();
                self.retire(origin, &mut spawned, dest, span);
                self.spawn(origin, &mut spawned, dest, span);
                let mut retired = state;
                self.retire(origin, &mut retired, dest, span);
                return vec![finish(self, spawned), finish(self, retired)];
            }
            let mut state = state;
            self.retire(origin, &mut state, dest, span);
            if has_untracked {
                self.spawn(origin, &mut state, dest, span);
            }
            return vec![finish(self, state)];
        }
        let mut state = state;
        self.retire(origin, &mut state, dest, span);
        vec![finish(self, state)]
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_call(
        &mut self,
        origin: usize,
        block_index: usize,
        instruction_index: usize,
        instruction: &Instruction,
        state: Possibility,
        dest: Option<LocalId>,
        target: CallTarget,
        args: &[Operand],
    ) -> Vec<Possibility> {
        let span = instruction.span;
        let mut states: Vec<Possibility> = vec![state];
        for (index, arg) in args.iter().enumerate() {
            let Operand::Local(local) = arg else {
                continue;
            };
            let local = *local;
            let mut next: Vec<Possibility> = Vec::new();
            for mut state in states {
                self.clear_flag(&mut state, local);
                let in_pending = self.in_instance(&state, local, true);
                let in_handled = self.in_instance(&state, local, false);
                let is_replacement_origin = self.origins[origin].is_site(
                    OriginKind::Replacement,
                    block_index,
                    instruction_index,
                    Some(local),
                );
                if in_pending && self.call_discharge(target, index, local) {
                    self.discharge_containing(&mut state, local);
                    next.push(state);
                    continue;
                }
                if let Some(effects) = self.mut_effects(target, index, local) {
                    let relevant = in_pending || in_handled || is_replacement_origin;
                    if !relevant {
                        next.push(state);
                        continue;
                    }
                    for effect in &effects {
                        let mut branch = state.clone();
                        match effect {
                            Effect::Unchanged => {}
                            Effect::ReplacedPending => {
                                self.retire(origin, &mut branch, local, span);
                                if is_replacement_origin {
                                    self.spawn(origin, &mut branch, local, span);
                                }
                                if self.origins[origin].source_local == Some(local) {
                                    branch.source_class = BTreeSet::from([Bit::Tracked]);
                                }
                            }
                            Effect::ReplacedHandled => {
                                self.retire(origin, &mut branch, local, span);
                                if self.origins[origin].source_local == Some(local) {
                                    branch.source_class = BTreeSet::from([Bit::Tracked]);
                                }
                            }
                        }
                        next.push(branch);
                    }
                    continue;
                }
                next.push(state);
            }
            states = next
                .into_iter()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            if states.is_empty() {
                break;
            }
        }
        let mut out = Vec::new();
        for mut state in states {
            match dest {
                Some(dest) => {
                    self.retire(origin, &mut state, dest, span);
                    self.clear_flag(&mut state, dest);
                    if self.origins[origin].is_site(
                        OriginKind::Call,
                        block_index,
                        instruction_index,
                        Some(dest),
                    ) {
                        self.spawn(origin, &mut state, dest, span);
                    }
                }
                None => {
                    if self.origins[origin].is_site(
                        OriginKind::Call,
                        block_index,
                        instruction_index,
                        None,
                    ) {
                        self.record_loss(origin, span, None, &[]);
                    }
                }
            }
            self.update_source_class(
                origin,
                block_index,
                instruction_index,
                instruction,
                &mut state,
            );
            out.push(state);
        }
        out
    }

    /// Replacement effects for a direct-slot `mut` argument, if
    /// this call position is one. `mut` receivers and borrowed
    /// projections never summarize.
    fn mut_effects(
        &self,
        target: CallTarget,
        index: usize,
        arg: LocalId,
    ) -> Option<BTreeSet<Effect>> {
        let CallTarget::Function(symbol) = target else {
            return None;
        };
        let (modes, _) = self.ctx.signatures.get(&symbol)?;
        if modes.get(index).copied() != Some(ParamMode::Mut) {
            return None;
        }
        let meta = local_meta(self.function, arg)?;
        if meta.is_borrowed || !self.ctx.is_result_type(meta.ty) {
            return None;
        }
        Some(
            self.summaries
                .get(&(symbol, index))
                .cloned()
                .unwrap_or_else(|| BTreeSet::from([Effect::Unchanged])),
        )
    }

    fn call_discharge(&self, target: CallTarget, index: usize, arg: LocalId) -> bool {
        match target {
            CallTarget::DiscardResult => true,
            CallTarget::Function(symbol) => {
                let Some((modes, _)) = self.ctx.signatures.get(&symbol) else {
                    return false;
                };
                match modes.get(index).copied().unwrap_or(ParamMode::Read) {
                    ParamMode::Take => true,
                    ParamMode::Read => local_meta(self.function, arg).is_some_and(|meta| {
                        self.ctx.is_result_type(meta.ty) && self.ctx.is_copy_type(meta.ty)
                    }),
                    ParamMode::Mut | ParamMode::MutReceiver => false,
                }
            }
            _ => false,
        }
    }

    // -- instance operations -------------------------------------------------

    fn in_instance(&self, state: &Possibility, local: LocalId, pending: bool) -> bool {
        let sets = if pending {
            &state.pending
        } else {
            &state.handled
        };
        sets.iter().any(|set| set.contains(&local))
    }

    fn discharge_containing(&self, state: &mut Possibility, local: LocalId) -> bool {
        if let Some(instance) = state
            .pending
            .iter()
            .find(|set| set.contains(&local))
            .cloned()
        {
            state.pending.remove(&instance);
            state.handled.insert(instance);
            true
        } else {
            false
        }
    }

    fn remove_from_handled(&self, state: &mut Possibility, local: LocalId) {
        if let Some(mut instance) = state
            .handled
            .iter()
            .find(|set| set.contains(&local))
            .cloned()
        {
            instance.remove(&local);
            // Remove the original, then reinsert the remainder.
            let originals: Vec<BTreeSet<LocalId>> = state
                .handled
                .iter()
                .filter(|set| set.contains(&local))
                .cloned()
                .collect();
            for original in originals {
                state.handled.remove(&original);
            }
            if !instance.is_empty() {
                state.handled.insert(instance);
            }
        }
    }

    /// Removes a local from whichever instance holds it, recording
    /// a loss when it was the last pending representative.
    fn retire(&mut self, origin: usize, state: &mut Possibility, local: LocalId, span: SourceSpan) {
        state.built.remove(&local);
        if let Some(mut instance) = state
            .pending
            .iter()
            .find(|set| set.contains(&local))
            .cloned()
        {
            let reps: Vec<LocalId> = instance.iter().copied().collect();
            instance.remove(&local);
            state
                .pending
                .remove(&reps.iter().copied().collect::<BTreeSet<LocalId>>());
            if instance.is_empty() {
                self.record_loss(origin, span, Some(local), &reps);
            } else {
                state.pending.insert(instance);
            }
            return;
        }
        self.remove_from_handled(state, local);
    }

    fn spawn(&mut self, origin: usize, state: &mut Possibility, dest: LocalId, span: SourceSpan) {
        self.retire(origin, state, dest, span);
        state.pending.insert(BTreeSet::from([dest]));
    }

    fn add_rep(
        &mut self,
        origin: usize,
        state: &mut Possibility,
        dest: LocalId,
        source: LocalId,
        span: SourceSpan,
    ) {
        let pending_source = self.in_instance(state, source, true);
        if dest != source {
            let dest_pending_other = state
                .pending
                .iter()
                .any(|set| set.contains(&dest) && !set.contains(&source));
            if dest_pending_other || !pending_source {
                self.retire(origin, state, dest, span);
            } else {
                self.remove_from_handled(state, dest);
            }
        }
        if pending_source {
            if let Some(mut instance) = state
                .pending
                .iter()
                .find(|set| set.contains(&source))
                .cloned()
            {
                state.pending.remove(&instance);
                instance.insert(dest);
                state.pending.insert(instance);
            }
        } else if self.in_instance(state, source, false)
            && let Some(mut instance) = state
                .handled
                .iter()
                .find(|set| set.contains(&source))
                .cloned()
        {
            state.handled.remove(&instance);
            instance.insert(dest);
            state.handled.insert(instance);
        }
    }

    fn move_rep(
        &mut self,
        origin: usize,
        state: &mut Possibility,
        dest: LocalId,
        source: LocalId,
        span: SourceSpan,
    ) {
        if dest == source {
            return;
        }
        let pending_source = self.in_instance(state, source, true);
        let handled_source = !pending_source && self.in_instance(state, source, false);
        if pending_source {
            let dest_pending_other = state
                .pending
                .iter()
                .any(|set| set.contains(&dest) && !set.contains(&source));
            if dest_pending_other {
                self.retire(origin, state, dest, span);
            } else {
                self.remove_from_handled(state, dest);
            }
            if let Some(mut instance) = state
                .pending
                .iter()
                .find(|set| set.contains(&source))
                .cloned()
            {
                state.pending.remove(&instance);
                instance.remove(&source);
                instance.insert(dest);
                state.pending.insert(instance);
            }
        } else if handled_source {
            self.retire(origin, state, dest, span);
            if let Some(mut instance) = state
                .handled
                .iter()
                .find(|set| set.contains(&source))
                .cloned()
            {
                state.handled.remove(&instance);
                instance.remove(&source);
                instance.insert(dest);
                state.handled.insert(instance);
            }
        }
    }

    fn record_loss(
        &mut self,
        origin: usize,
        loss_span: SourceSpan,
        trigger: Option<LocalId>,
        reps: &[LocalId],
    ) {
        if self.suppress_losses {
            return;
        }
        let binding = trigger
            .and_then(|local| self.named_local(local))
            .or_else(|| {
                reps.iter()
                    .filter_map(|local| self.named_local(*local))
                    .min()
            })
            .or_else(|| self.origins[origin].binding.clone());
        self.losses.entry((origin, loss_span)).or_insert(Loss {
            origin,
            loss_span,
            binding,
            trigger,
        });
    }

    // -- flags ---------------------------------------------------------------

    fn flag_target(&self, local: LocalId) -> Option<LocalId> {
        let entry = local_meta(self.function, local)?;
        if entry.ty != Type::bool() {
            return None;
        }
        let target = entry
            .name
            .strip_prefix("$flag_")
            .and_then(|suffix| suffix.parse::<usize>().ok())?;
        if target != local.index() && target < self.function.locals.len() {
            Some(LocalId::from_index(target))
        } else {
            None
        }
    }

    fn relevant(&self, state: &Possibility, origin: usize, target: LocalId) -> bool {
        state
            .pending
            .iter()
            .chain(state.handled.iter())
            .any(|set| set.contains(&target))
            || state.built.contains_key(&target)
            || self.origins[origin].source_local == Some(target)
    }

    fn set_flag(
        &self,
        origin: usize,
        state: &mut Possibility,
        local: LocalId,
        known: Option<bool>,
    ) {
        let Some(target) = self.flag_target(local) else {
            return;
        };
        match known {
            Some(value) if self.relevant(state, origin, target) => {
                state.flags.insert(local, value);
            }
            Some(_) => {}
            None => {
                state.flags.remove(&local);
            }
        }
    }

    fn clear_flag(&self, state: &mut Possibility, local: LocalId) {
        if self.flag_target(local).is_some() {
            state.flags.remove(&local);
        }
    }

    fn propagate_flag_operand(&self, state: &mut Possibility, dest: LocalId, source: &Operand) {
        if self.flag_target(dest).is_none() {
            return;
        }
        let known = match source {
            Operand::Local(local) => state.flags.get(local).copied(),
            Operand::Const(ConstValue::Bool(value)) => Some(*value),
            Operand::Const(_) => None,
        };
        match known {
            Some(value) => {
                state.flags.insert(dest, value);
            }
            None => {
                state.flags.remove(&dest);
            }
        }
    }

    // -- extraction source class --------------------------------------------

    fn update_source_class(
        &self,
        origin: usize,
        block_index: usize,
        instruction_index: usize,
        instruction: &Instruction,
        state: &mut Possibility,
    ) {
        let info = self.origins[origin].clone();
        if !matches!(
            info.kind,
            OriginKind::CopyExtract | OriginKind::CloneExtract | OriginKind::MoveExtract
        ) {
            return;
        }
        let Some(source_local) = info.source_local else {
            return;
        };
        match &instruction.kind {
            InstructionKind::Copy { dest, source } | InstructionKind::Clone { dest, source } => {
                if *dest == source_local
                    && !matches!(source, Operand::Local(local) if *local == source_local)
                {
                    state.source_class = self
                        .may
                        .operand_class
                        .get(&(block_index, instruction_index))
                        .cloned()
                        .unwrap_or_default();
                }
            }
            InstructionKind::Move { dest, source } => {
                if *dest == source_local && *source != source_local {
                    state.source_class = self
                        .may
                        .operand_class
                        .get(&(block_index, instruction_index))
                        .cloned()
                        .unwrap_or_default();
                }
            }
            InstructionKind::Call { dest, .. } => {
                if *dest == Some(source_local) {
                    state.source_class = BTreeSet::from([Bit::Tracked]);
                }
            }
            InstructionKind::EnumAlloc { dest, .. } | InstructionKind::Convert { dest, .. } => {
                if *dest == source_local {
                    state.source_class = BTreeSet::from([Bit::Tracked]);
                }
            }
            InstructionKind::EnumUnpack { dests, .. } => {
                if dests.contains(&source_local) {
                    state.source_class = BTreeSet::from([Bit::Tracked]);
                }
            }
            InstructionKind::EnumFieldStore { object, .. } => {
                if *object == source_local {
                    state.source_class = BTreeSet::from([Bit::Tracked]);
                }
            }
            InstructionKind::FieldLoad { dest, .. } | InstructionKind::IndexLoad { dest, .. } => {
                if *dest == source_local {
                    state.source_class = BTreeSet::from([Bit::Untracked]);
                }
            }
            InstructionKind::Const { dest, .. }
            | InstructionKind::MakeString { dest, .. }
            | InstructionKind::StructAlloc { dest, .. }
            | InstructionKind::ArrayAlloc { dest, .. }
            | InstructionKind::Unary { dest, .. }
            | InstructionKind::Binary { dest, .. } => {
                if *dest == source_local {
                    state.source_class = BTreeSet::new();
                }
            }
            InstructionKind::FieldStore { .. }
            | InstructionKind::IndexStore { .. }
            | InstructionKind::Drop { .. }
            | InstructionKind::Borrow { .. }
            | InstructionKind::BorrowMut { .. }
            | InstructionKind::EndBorrow { .. }
            | InstructionKind::IterNext { .. }
            | InstructionKind::IterWriteBack { .. } => {}
        }
    }

    // -- oracles and summaries ----------------------------------------------

    fn is_mut_param(&self, local: LocalId) -> bool {
        local_meta(self.function, local)
            .is_some_and(|entry| entry.is_param && entry.param_mode == ParamMode::Mut)
    }

    fn may_class_at(&self, block: usize, upto: usize, local: LocalId) -> BTreeSet<Bit> {
        let mut state = self.may.in_classes.get(block).cloned().unwrap_or_default();
        if let Some(block_data) = self.function.blocks.get(block) {
            for instruction in block_data.instructions.iter().take(upto) {
                may_apply(
                    self.ctx,
                    self.function,
                    self.summaries,
                    &mut state,
                    instruction,
                );
            }
        }
        state.get(&local).cloned().unwrap_or_default()
    }

    /// Possible statuses of a local at an instruction point,
    /// unioned over every origin run (replaying block prefixes
    /// with loss recording suppressed).
    fn oracle_status(
        &mut self,
        runs: &[OriginRun],
        block: usize,
        upto: usize,
        local: LocalId,
    ) -> BTreeSet<Status> {
        let was_suppressed = self.suppress_losses;
        self.suppress_losses = true;
        let mut out: BTreeSet<Status> = BTreeSet::new();
        if let Some(block_data) = self.function.blocks.get(block) {
            for (origin, run) in runs.iter().enumerate() {
                let Some(in_states) = run.in_states.get(block) else {
                    continue;
                };
                for initial in in_states {
                    let mut states: Vec<Possibility> = vec![initial.clone()];
                    for (index, instruction) in
                        block_data.instructions.iter().enumerate().take(upto)
                    {
                        let mut next: Vec<Possibility> = Vec::new();
                        for state in states {
                            next.extend(self.apply(origin, block, index, instruction, state));
                        }
                        states = next;
                        if states.is_empty() {
                            break;
                        }
                    }
                    for state in &states {
                        if self.in_instance(state, local, true) {
                            out.insert(Status::Pending);
                        } else if self.in_instance(state, local, false) {
                            out.insert(Status::Handled);
                        }
                    }
                }
            }
        }
        self.suppress_losses = was_suppressed;
        if self
            .may_class_at(block, upto, local)
            .contains(&Bit::Untracked)
            || out.is_empty()
        {
            out.insert(Status::Absent);
        }
        out
    }

    fn compute_summary(
        &mut self,
        runs: &[OriginRun],
        slot: LocalId,
        callee: SymbolId,
        param_index: usize,
    ) -> BTreeSet<Effect> {
        let _ = (callee, param_index);
        let block_count = self.function.blocks.len();
        let mut in_states: Vec<BTreeSet<SummaryState>> = vec![BTreeSet::new(); block_count];
        let mut processed: Vec<BTreeSet<SummaryState>> = vec![BTreeSet::new(); block_count];
        if block_count == 0 {
            return BTreeSet::new();
        }
        in_states[0].insert(SummaryState::default());
        let mut effects: BTreeSet<Effect> = BTreeSet::new();
        let mut worklist: VecDeque<usize> = VecDeque::new();
        let mut queued: HashSet<usize> = HashSet::new();
        worklist.push_back(0);
        queued.insert(0);
        while let Some(block_index) = worklist.pop_front() {
            queued.remove(&block_index);
            let fresh: Vec<SummaryState> = in_states[block_index]
                .difference(&processed[block_index])
                .cloned()
                .collect();
            if fresh.is_empty() {
                continue;
            }
            for state in fresh {
                processed[block_index].insert(state.clone());
                for (successor, out_state) in
                    self.summary_block(runs, block_index, &state, slot, &mut effects)
                {
                    if successor < block_count
                        && in_states[successor].insert(out_state)
                        && queued.insert(successor)
                    {
                        worklist.push_back(successor);
                    }
                }
            }
        }
        effects
    }

    fn summary_block(
        &mut self,
        runs: &[OriginRun],
        block_index: usize,
        initial: &SummaryState,
        slot: LocalId,
        effects: &mut BTreeSet<Effect>,
    ) -> Vec<(usize, SummaryState)> {
        let block = &self.function.blocks[block_index];
        let mut states: Vec<SummaryState> = vec![initial.clone()];
        for (instruction_index, instruction) in block.instructions.iter().enumerate() {
            let mut next: Vec<SummaryState> = Vec::new();
            for state in states {
                next.extend(self.summary_step(
                    runs,
                    block_index,
                    instruction_index,
                    instruction,
                    state,
                    slot,
                ));
            }
            states = next
                .into_iter()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            if states.is_empty() {
                break;
            }
        }
        let mut out = Vec::new();
        for state in states {
            match &block.terminator.kind {
                TerminatorKind::Return { .. } => {
                    // Union over every status a path can reach here
                    // (never precedence between them), which keeps
                    // the summary equations monotone in the callee
                    // summaries these runs were computed with.
                    let statuses = self.oracle_status(runs, block_index, usize::MAX, slot);
                    if statuses.contains(&Status::Pending) {
                        effects.insert(Effect::ReplacedPending);
                    }
                    if statuses.contains(&Status::Handled) {
                        effects.insert(Effect::ReplacedHandled);
                    }
                    if statuses.contains(&Status::Absent) {
                        effects.insert(match state.disp {
                            Disp::Unchanged => Effect::Unchanged,
                            Disp::ReplacedPending => Effect::ReplacedHandled,
                            Disp::ReplacedHandled => Effect::ReplacedHandled,
                        });
                    }
                }
                TerminatorKind::Trap { .. } | TerminatorKind::ContractTrap { .. } => {}
                _ => {
                    for successor in block_successors(&block.terminator) {
                        out.push((successor, state.clone()));
                    }
                }
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn summary_step(
        &mut self,
        runs: &[OriginRun],
        block_index: usize,
        instruction_index: usize,
        instruction: &Instruction,
        state: SummaryState,
        slot: LocalId,
    ) -> Vec<SummaryState> {
        let mut states: Vec<SummaryState> = vec![state];
        // Forwarded mut calls first: they rewrite their argument
        // slot (the tracked slot, or an override for other locals).
        if let InstructionKind::Call { target, args, .. } = &instruction.kind
            && let CallTarget::Function(symbol) = target
            && let Some((modes, _)) = self.ctx.signatures.get(symbol).cloned()
        {
            for (index, arg) in args.iter().enumerate() {
                if modes.get(index).copied() != Some(ParamMode::Mut) {
                    continue;
                }
                let Operand::Local(local) = arg else {
                    continue;
                };
                let local = *local;
                let Some(meta) = local_meta(self.function, local) else {
                    continue;
                };
                if meta.is_borrowed || !self.ctx.is_result_type(meta.ty) {
                    continue;
                }
                let effects = self
                    .summaries
                    .get(&(*symbol, index))
                    .cloned()
                    .unwrap_or_else(|| BTreeSet::from([Effect::Unchanged]));
                let mut next: Vec<SummaryState> = Vec::new();
                for current in states {
                    if local == slot {
                        for effect in &effects {
                            let mut branch = current.clone();
                            branch.disp = match effect {
                                Effect::Unchanged => current.disp,
                                Effect::ReplacedPending => Disp::ReplacedPending,
                                Effect::ReplacedHandled => Disp::ReplacedHandled,
                            };
                            next.push(branch);
                        }
                    } else {
                        let priors: BTreeSet<Class3> =
                            if let Some(class) = current.overrides.get(&local) {
                                BTreeSet::from([*class])
                            } else {
                                self.oracle_status(runs, block_index, instruction_index, local)
                                    .iter()
                                    .map(|status| match status {
                                        Status::Pending => Class3::Pending,
                                        Status::Handled => Class3::Handled,
                                        Status::Absent => Class3::Untracked,
                                    })
                                    .collect()
                            };
                        for prior in priors {
                            for effect in &effects {
                                let mut branch = current.clone();
                                branch.overrides.insert(
                                    local,
                                    match effect {
                                        Effect::Unchanged => prior,
                                        Effect::ReplacedPending => Class3::Pending,
                                        Effect::ReplacedHandled => Class3::Handled,
                                    },
                                );
                                next.push(branch);
                            }
                        }
                    }
                }
                states = next
                    .into_iter()
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect();
            }
        }
        // Direct writes to locals.
        let dests = dest_locals(&instruction.kind);
        for dest in dests {
            let mut next: Vec<SummaryState> = Vec::new();
            for current in states {
                if dest == slot {
                    let disps: BTreeSet<Disp> = match &instruction.kind {
                        InstructionKind::Copy { source, .. }
                        | InstructionKind::Clone { source, .. } => self.summary_source_disps(
                            runs,
                            block_index,
                            instruction_index,
                            source,
                            slot,
                            &current,
                        ),
                        InstructionKind::Move { source, .. } => self.summary_source_disps(
                            runs,
                            block_index,
                            instruction_index,
                            &Operand::Local(*source),
                            slot,
                            &current,
                        ),
                        _ => BTreeSet::from([Disp::ReplacedPending]),
                    };
                    for disp in disps {
                        let mut branch = current.clone();
                        branch.disp = disp;
                        next.push(branch);
                    }
                } else {
                    let mut branch = current;
                    branch.overrides.remove(&dest);
                    next.push(branch);
                }
            }
            states = next
                .into_iter()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            if states.is_empty() {
                break;
            }
        }
        states
    }

    fn summary_source_disps(
        &mut self,
        runs: &[OriginRun],
        block_index: usize,
        instruction_index: usize,
        source: &Operand,
        slot: LocalId,
        current: &SummaryState,
    ) -> BTreeSet<Disp> {
        let Operand::Local(local) = source else {
            return BTreeSet::from([Disp::ReplacedPending]);
        };
        if *local == slot {
            return BTreeSet::from([match current.disp {
                Disp::Unchanged => Disp::ReplacedPending,
                Disp::ReplacedPending => Disp::ReplacedPending,
                Disp::ReplacedHandled => Disp::ReplacedHandled,
            }]);
        }
        if let Some(class) = current.overrides.get(local) {
            return BTreeSet::from([match class {
                Class3::Pending | Class3::Untracked => Disp::ReplacedPending,
                Class3::Handled => Disp::ReplacedHandled,
            }]);
        }
        self.oracle_status(runs, block_index, instruction_index, *local)
            .iter()
            .map(|status| match status {
                Status::Pending | Status::Absent => Disp::ReplacedPending,
                Status::Handled => Disp::ReplacedHandled,
            })
            .collect()
    }

    // -- diagnostics ---------------------------------------------------------

    fn diagnostics(&self) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();
        for loss in self.losses.values() {
            diagnostics.push(self.diagnostic_for(loss));
        }
        diagnostics.extend(self.projection_diagnostics());
        diagnostics
    }

    fn projection_diagnostics(&self) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();
        let reachable = reachable_blocks(self.function);
        for (block_index, block) in self.function.blocks.iter().enumerate() {
            if !reachable[block_index] {
                continue;
            }
            for instruction in &block.instructions {
                let (dest, what) = match &instruction.kind {
                    InstructionKind::FieldLoad {
                        dest,
                        struct_symbol,
                        field_index,
                        ..
                    } => {
                        let field = self
                            .ctx
                            .structs
                            .get(struct_symbol)
                            .and_then(|structure| structure.fields.get(*field_index))
                            .map(|field| format!(" value of field `{}`", field.name))
                            .unwrap_or_default();
                        (*dest, format!("discarded{field}"))
                    }
                    InstructionKind::IndexLoad { dest, .. } => (*dest, "discarded".to_owned()),
                    _ => continue,
                };
                let Some(local) = local_meta(self.function, dest) else {
                    continue;
                };
                if local.is_borrowed
                    && self.ctx.is_result_type(local.ty)
                    && !self.read_locals.contains(&dest)
                {
                    let display = self.ctx.display_type(local.ty);
                    diagnostics.push(
                        Diagnostic::error(
                            DiagnosticCode::UNHANDLED_RESULT,
                            format!(
                                "unhandled `{display}` {what} is never handled before it is lost"
                            ),
                        )
                        .with_span(instruction.span)
                        .with_related(RelatedDiagnostic::new(
                            "handle it with an exhaustive `match`, pass it to a consumer, \
                             or call `discard_result(...)` on an owned copy instead of \
                             discarding the projection",
                            Some(instruction.span),
                        )),
                    );
                }
            }
        }
        diagnostics
    }

    fn diagnostic_for(&self, loss: &Loss) -> Diagnostic {
        let group = &self.origins[loss.origin];
        let display = &group.display;
        let message = match &loss.binding {
            Some(binding) => format!(
                "unhandled `{display}` value (binding `{binding}`) is never handled before it is lost"
            ),
            None => format!("unhandled `{display}` value is never handled before it is lost"),
        };
        let mut related_msg = "the value is lost here; handle it with an exhaustive `match`, \
             return it, pass it to a `take` consumer, or call `discard_result(...)`"
            .to_owned();
        if self.propagate_candidate(group, loss) {
            related_msg.push_str(
                "; or propagate the original call with `?` in this function, which returns \
                 a `Result` with the same error type",
            );
        }
        Diagnostic::error(DiagnosticCode::UNHANDLED_RESULT, message)
            .with_span(group.span)
            .with_related(RelatedDiagnostic::new(related_msg, Some(loss.loss_span)))
    }

    fn propagate_candidate(&self, group: &OriginInfo, loss: &Loss) -> bool {
        if group.kind != OriginKind::Call {
            return false;
        }
        let Some(trigger) = loss.trigger else {
            return false;
        };
        if self.named_local(trigger).is_some() || self.read_locals.contains(&trigger) {
            return false;
        }
        let Some(group_err) = self.ctx.result_error_type(group.ty) else {
            return false;
        };
        self.ctx.result_error_type(self.function.return_type) == Some(group_err)
    }

    fn named_local(&self, local: LocalId) -> Option<String> {
        let entry = local_meta(self.function, local)?;
        let name = entry.name.as_str();
        if name.starts_with('$') || TEMPORARY_LABELS.contains(&name) {
            return None;
        }
        Some(name.to_owned())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Status {
    Pending,
    Handled,
    Absent,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Disp {
    #[default]
    Unchanged,
    ReplacedPending,
    ReplacedHandled,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Class3 {
    Pending,
    Handled,
    Untracked,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
struct SummaryState {
    disp: Disp,
    overrides: BTreeMap<LocalId, Class3>,
}

fn dest_locals(kind: &InstructionKind) -> Vec<LocalId> {
    match kind {
        InstructionKind::Const { dest, .. }
        | InstructionKind::Copy { dest, .. }
        | InstructionKind::Move { dest, .. }
        | InstructionKind::MakeString { dest, .. }
        | InstructionKind::StructAlloc { dest, .. }
        | InstructionKind::EnumAlloc { dest, .. }
        | InstructionKind::Convert { dest, .. }
        | InstructionKind::FieldLoad { dest, .. }
        | InstructionKind::ArrayAlloc { dest, .. }
        | InstructionKind::IndexLoad { dest, .. }
        | InstructionKind::Clone { dest, .. }
        | InstructionKind::Unary { dest, .. }
        | InstructionKind::Binary { dest, .. } => vec![*dest],
        InstructionKind::EnumUnpack { dests, .. } => dests.clone(),
        InstructionKind::Call { dest, .. } => dest.iter().copied().collect(),
        InstructionKind::IterNext { dest, .. } => vec![*dest],
        InstructionKind::FieldStore { .. }
        | InstructionKind::EnumFieldStore { .. }
        | InstructionKind::IndexStore { .. }
        | InstructionKind::Drop { .. }
        | InstructionKind::Borrow { .. }
        | InstructionKind::BorrowMut { .. }
        | InstructionKind::EndBorrow { .. }
        | InstructionKind::IterWriteBack { .. } => Vec::new(),
    }
}

fn reachable_blocks(function: &MirFunction) -> Vec<bool> {
    let mut reachable = vec![false; function.blocks.len()];
    if function.blocks.is_empty() {
        return reachable;
    }
    let mut worklist: VecDeque<usize> = VecDeque::new();
    reachable[0] = true;
    worklist.push_back(0);
    while let Some(block_index) = worklist.pop_front() {
        for successor in block_successors(&function.blocks[block_index].terminator) {
            if successor < reachable.len() && !reachable[successor] {
                reachable[successor] = true;
                worklist.push_back(successor);
            }
        }
    }
    reachable
}

fn enumerate_origins(ctx: &ModuleCtx, function: &MirFunction) -> Vec<OriginInfo> {
    fn named(ctx: &ModuleCtx, function: &MirFunction, local: LocalId) -> Option<String> {
        let entry = local_meta(function, local)?;
        let name = entry.name.as_str();
        if name.starts_with('$') || TEMPORARY_LABELS.contains(&name) {
            return None;
        }
        let _ = ctx;
        Some(name.to_owned())
    }
    let mut origins: Vec<OriginInfo> = Vec::new();
    let mut seen: HashSet<OriginKey> = HashSet::new();
    let mut push = |info: OriginInfo, origins: &mut Vec<OriginInfo>| {
        if seen.insert(info.key.clone()) {
            origins.push(info);
        }
    };
    for param in &function.params {
        let Some(local) = local_meta(function, *param) else {
            continue;
        };
        let qualifying = local.param_mode == ParamMode::Take
            || (local.param_mode == ParamMode::Read && ctx.is_copy_type(local.ty));
        if qualifying && ctx.is_result_type(local.ty) {
            push(
                OriginInfo {
                    kind: OriginKind::Parameter,
                    span: local.span.unwrap_or(function.span),
                    ty: local.ty,
                    display: ctx.display_type(local.ty),
                    binding: named(ctx, function, *param),
                    key: OriginKey::Parameter(*param),
                    source_local: None,
                },
                &mut origins,
            );
        }
    }
    for (block_index, block) in function.blocks.iter().enumerate() {
        for (instruction_index, instruction) in block.instructions.iter().enumerate() {
            let site = |dest: Option<LocalId>| OriginKey::Site {
                block: block_index,
                instruction: instruction_index,
                dest,
            };
            match &instruction.kind {
                InstructionKind::EnumAlloc { dest, .. } | InstructionKind::Convert { dest, .. }
                    if ctx.is_result_type(local_ty(function, *dest)) =>
                {
                    push(
                        OriginInfo {
                            kind: OriginKind::Constructor,
                            span: instruction.span,
                            ty: local_ty(function, *dest),
                            display: ctx.display_type(local_ty(function, *dest)),
                            binding: named(ctx, function, *dest),
                            key: site(Some(*dest)),
                            source_local: None,
                        },
                        &mut origins,
                    );
                }
                InstructionKind::Copy { dest, source }
                    if ctx.is_result_type(local_ty(function, *dest)) =>
                {
                    push(
                        OriginInfo {
                            kind: OriginKind::CopyExtract,
                            span: instruction.span,
                            ty: local_ty(function, *dest),
                            display: ctx.display_type(local_ty(function, *dest)),
                            binding: named(ctx, function, *dest),
                            key: site(Some(*dest)),
                            source_local: match source {
                                Operand::Local(local) => Some(*local),
                                Operand::Const(_) => None,
                            },
                        },
                        &mut origins,
                    );
                }
                InstructionKind::Clone { dest, source }
                    if ctx.is_result_type(local_ty(function, *dest)) =>
                {
                    push(
                        OriginInfo {
                            kind: OriginKind::CloneExtract,
                            span: instruction.span,
                            ty: local_ty(function, *dest),
                            display: ctx.display_type(local_ty(function, *dest)),
                            binding: named(ctx, function, *dest),
                            key: site(Some(*dest)),
                            source_local: match source {
                                Operand::Local(local) => Some(*local),
                                Operand::Const(_) => None,
                            },
                        },
                        &mut origins,
                    );
                }
                InstructionKind::Move { dest, source }
                    if ctx.is_result_type(local_ty(function, *dest)) =>
                {
                    push(
                        OriginInfo {
                            kind: OriginKind::MoveExtract,
                            span: instruction.span,
                            ty: local_ty(function, *dest),
                            display: ctx.display_type(local_ty(function, *dest)),
                            binding: named(ctx, function, *dest),
                            key: site(Some(*dest)),
                            source_local: Some(*source),
                        },
                        &mut origins,
                    );
                }
                InstructionKind::EnumUnpack { dests, .. } => {
                    for dest in dests {
                        if ctx.is_result_type(local_ty(function, *dest)) {
                            push(
                                OriginInfo {
                                    kind: OriginKind::Unpack,
                                    span: instruction.span,
                                    ty: local_ty(function, *dest),
                                    display: ctx.display_type(local_ty(function, *dest)),
                                    binding: named(ctx, function, *dest),
                                    key: site(Some(*dest)),
                                    source_local: None,
                                },
                                &mut origins,
                            );
                        }
                    }
                }
                InstructionKind::Call { dest, target, args } => {
                    match dest {
                        Some(dest) if ctx.is_result_type(local_ty(function, *dest)) => {
                            push(
                                OriginInfo {
                                    kind: OriginKind::Call,
                                    span: instruction.span,
                                    ty: local_ty(function, *dest),
                                    display: ctx.display_type(local_ty(function, *dest)),
                                    binding: named(ctx, function, *dest),
                                    key: site(Some(*dest)),
                                    source_local: None,
                                },
                                &mut origins,
                            );
                        }
                        None => {
                            if let CallTarget::Function(symbol) = target
                                && let Some((_, return_ty)) = ctx.signatures.get(symbol)
                                && ctx.is_result_type(*return_ty)
                            {
                                push(
                                    OriginInfo {
                                        kind: OriginKind::Call,
                                        span: instruction.span,
                                        ty: *return_ty,
                                        display: ctx.display_type(*return_ty),
                                        binding: None,
                                        key: site(None),
                                        source_local: None,
                                    },
                                    &mut origins,
                                );
                            }
                        }
                        _ => {}
                    }
                    if let CallTarget::Function(symbol) = target
                        && let Some((modes, _)) = ctx.signatures.get(symbol)
                    {
                        for (index, arg) in args.iter().enumerate() {
                            if modes.get(index).copied() != Some(ParamMode::Mut) {
                                continue;
                            }
                            let Operand::Local(local) = arg else {
                                continue;
                            };
                            let Some(meta) = local_meta(function, *local) else {
                                continue;
                            };
                            if meta.is_borrowed || !ctx.is_result_type(meta.ty) {
                                continue;
                            }
                            push(
                                OriginInfo {
                                    kind: OriginKind::Replacement,
                                    span: instruction.span,
                                    ty: meta.ty,
                                    display: ctx.display_type(meta.ty),
                                    binding: named(ctx, function, *local),
                                    key: site(Some(*local)),
                                    source_local: None,
                                },
                                &mut origins,
                            );
                        }
                    }
                }
                _ => {}
            }
        }
    }
    origins
}

/// Labels `temp_local`/`borrowed_temp` give compiler temporaries in
/// MIR lowering; user locals and parameters keep their source names.
const TEMPORARY_LABELS: &[&str] = &[
    "array",
    "assign_copy",
    "assign_old",
    "assign_tmp",
    "binary",
    "buffer",
    "builtin",
    "call",
    "clone",
    "element",
    "enum",
    "field",
    "field_assign_tmp",
    "field_old",
    "logical",
    "repeat_copy",
    "return_copy",
    "snapshot",
    "store_copy",
    "store_move",
    "string",
    "struct",
    "take_arg",
    "unary",
];

/// Every local read as an operand anywhere in the function
/// (instructions and terminators; drops and destinations are not
/// reads).
fn collect_read_locals(function: &MirFunction) -> HashSet<LocalId> {
    fn operand(read: &mut HashSet<LocalId>, operand: &Operand) {
        if let Operand::Local(local) = operand {
            read.insert(*local);
        }
    }
    let mut read = HashSet::new();
    for block in &function.blocks {
        for instruction in &block.instructions {
            match &instruction.kind {
                InstructionKind::Copy { source, .. } | InstructionKind::Clone { source, .. } => {
                    operand(&mut read, source)
                }
                InstructionKind::Move { source, .. } => {
                    read.insert(*source);
                }
                InstructionKind::Unary { operand: inner, .. } => operand(&mut read, inner),
                InstructionKind::Convert { operand, .. } => {
                    read.insert(*operand);
                }
                InstructionKind::Binary { lhs, rhs, .. } => {
                    operand(&mut read, lhs);
                    operand(&mut read, rhs);
                }
                InstructionKind::FieldLoad { object, .. } => operand(&mut read, object),
                InstructionKind::IndexLoad { object, index, .. } => {
                    operand(&mut read, object);
                    operand(&mut read, index);
                }
                InstructionKind::FieldStore { object, value, .. } => {
                    read.insert(*object);
                    operand(&mut read, value);
                }
                InstructionKind::EnumFieldStore { object, value, .. } => {
                    read.insert(*object);
                    operand(&mut read, value);
                }
                InstructionKind::IndexStore {
                    object,
                    index,
                    value,
                    ..
                } => {
                    read.insert(*object);
                    operand(&mut read, index);
                    operand(&mut read, value);
                }
                InstructionKind::EnumUnpack { object, .. } => {
                    read.insert(*object);
                }
                InstructionKind::Call { args, .. } => {
                    for arg in args {
                        operand(&mut read, arg);
                    }
                }
                InstructionKind::Borrow { local, .. }
                | InstructionKind::BorrowMut { local, .. }
                | InstructionKind::EndBorrow { local, .. } => {
                    read.insert(*local);
                }
                InstructionKind::IterNext { root, cursor, .. } => {
                    read.insert(*root);
                    read.insert(*cursor);
                }
                InstructionKind::IterWriteBack {
                    value, root, slot, ..
                } => {
                    read.insert(*value);
                    read.insert(*root);
                    read.insert(*slot);
                }
                InstructionKind::Const { .. }
                | InstructionKind::MakeString { .. }
                | InstructionKind::StructAlloc { .. }
                | InstructionKind::EnumAlloc { .. }
                | InstructionKind::ArrayAlloc { .. }
                | InstructionKind::Drop { .. } => {}
            }
        }
        match &block.terminator.kind {
            TerminatorKind::Branch { condition, .. } => operand(&mut read, condition),
            TerminatorKind::EnumDispatch { object, .. } => operand(&mut read, object),
            TerminatorKind::Return { value: Some(value) } => operand(&mut read, value),
            TerminatorKind::ContractTrap {
                left,
                right,
                inputs,
                ..
            } => {
                operand(&mut read, left);
                operand(&mut read, right);
                for input in inputs {
                    operand(&mut read, &input.operand);
                }
            }
            TerminatorKind::Goto { .. }
            | TerminatorKind::Return { value: None }
            | TerminatorKind::Trap { .. } => {}
        }
    }
    read
}

#[cfg(test)]
mod tests {
    use super::*;
    use yom_mir::{
        BasicBlock, BlockId, MirEnumField, MirLocal, MirVariant, Terminator, TerminatorKind,
    };
    use yom_source::SourceId;
    use yom_types::{Layout, Primitive};

    fn span() -> SourceSpan {
        SourceSpan::from_bounds(SourceId::from_index(0), 0, 1).expect("valid span")
    }

    fn result_enum(symbol: SymbolId) -> MirEnum {
        let payload = |name: &str, discriminant: u32| MirVariant {
            name: name.to_owned(),
            discriminant,
            payload: vec![MirEnumField {
                ty: Type::Primitive(Primitive::Int),
                offset: 8,
            }],
        };
        MirEnum {
            symbol,
            name: "Result[int, int]".to_owned(),
            variants: vec![payload("Ok", 0), payload("Err", 1)],
            copyable: true,
            payload_offset: 8,
            layout: Layout { size: 16, align: 8 },
        }
    }

    fn local(ty: Type, name: &str, mutable: bool, is_param: bool) -> MirLocal {
        MirLocal {
            ty,
            name: name.to_owned(),
            span: None,
            mutable,
            is_param,
            is_borrowed: false,
            param_mode: ParamMode::Read,
        }
    }

    /// F2 regression: four independent outcomes, each conditionally
    /// discarded on its own branch and then discarded
    /// unconditionally. A whole-state analysis would hold 2^4 path
    /// combinations at the final join; the factored per-origin
    /// fixed point holds at most two possibilities (pending or
    /// handled) per origin at any block.
    #[test]
    fn independent_branch_facts_do_not_cross_multiply() {
        const N: usize = 4;
        let enum_symbol = SymbolId::from_index(50);
        let callee_symbol = SymbolId::from_index(1);
        let result_ty = Type::Enum(enum_symbol);
        let bool_ty = Type::Primitive(Primitive::Bool);

        let mut locals: Vec<MirLocal> = Vec::new();
        for index in 0..N {
            locals.push(local(bool_ty, &format!("flag{index}"), false, true));
        }
        for index in 0..N {
            locals.push(local(result_ty, &format!("r{index}"), true, false));
        }
        for _ in 0..N {
            locals.push(local(result_ty, "call", false, false));
        }
        let flag = |index: usize| LocalId::from_index(index);
        let slot = |index: usize| LocalId::from_index(N + index);
        let temp = |index: usize| LocalId::from_index(2 * N + index);

        let entry_instructions: Vec<Instruction> = (0..N)
            .flat_map(|index| {
                [
                    Instruction {
                        kind: InstructionKind::Call {
                            dest: Some(temp(index)),
                            target: CallTarget::Function(callee_symbol),
                            args: Vec::new(),
                        },
                        span: span(),
                    },
                    Instruction {
                        kind: InstructionKind::Move {
                            dest: slot(index),
                            source: temp(index),
                        },
                        span: span(),
                    },
                ]
            })
            .collect();
        let block = |instructions: Vec<Instruction>, kind: TerminatorKind| BasicBlock {
            instructions,
            terminator: Terminator { kind, span: span() },
            span: span(),
        };
        let mut blocks: Vec<BasicBlock> = Vec::new();
        blocks.push(block(
            entry_instructions,
            TerminatorKind::Branch {
                condition: Operand::Local(flag(0)),
                then_block: BlockId::from_index(1),
                else_block: BlockId::from_index(2),
            },
        ));
        for index in 0..N {
            let discard_block = 1 + 2 * index;
            let join_block = 2 + 2 * index;
            blocks.push(block(
                vec![Instruction {
                    kind: InstructionKind::Call {
                        dest: None,
                        target: CallTarget::DiscardResult,
                        args: vec![Operand::Local(slot(index))],
                    },
                    span: span(),
                }],
                TerminatorKind::Goto {
                    target: BlockId::from_index(join_block),
                },
            ));
            if index + 1 < N {
                blocks.push(block(
                    Vec::new(),
                    TerminatorKind::Branch {
                        condition: Operand::Local(flag(index + 1)),
                        then_block: BlockId::from_index(discard_block + 2),
                        else_block: BlockId::from_index(join_block + 2),
                    },
                ));
            } else {
                let discards: Vec<Instruction> = (0..N)
                    .map(|slot_index| Instruction {
                        kind: InstructionKind::Call {
                            dest: None,
                            target: CallTarget::DiscardResult,
                            args: vec![Operand::Local(slot(slot_index))],
                        },
                        span: span(),
                    })
                    .collect();
                blocks.push(block(discards, TerminatorKind::Return { value: None }));
            }
        }

        let callee = MirFunction {
            symbol: Some(callee_symbol),
            name: "make".to_owned(),
            params: Vec::new(),
            locals: Vec::new(),
            blocks: Vec::new(),
            return_type: result_ty,
            span: span(),
            destruction_hook_for: None,
            lexical_mut_loops: Vec::new(),
        };
        let caller = MirFunction {
            symbol: Some(SymbolId::from_index(2)),
            name: "exercise".to_owned(),
            params: (0..N).map(flag).collect(),
            locals,
            blocks,
            return_type: Type::Primitive(Primitive::Void),
            span: span(),
            destruction_hook_for: None,
            lexical_mut_loops: Vec::new(),
        };
        let module = MirModule {
            structs: Vec::new(),
            enums: vec![result_enum(enum_symbol)],
            functions: vec![callee, caller],
            tests: Vec::new(),
        };
        let ctx = ModuleCtx::new(&module);
        let summaries: Summaries = HashMap::new();
        let function = &module.functions[1];
        let may = may_classes_for(&ctx, function, &summaries);
        let mut analyzer = Analyzer::new(&ctx, function, may, &summaries);
        let _runs = analyzer.run_all_origins();
        assert!(
            analyzer.diagnostics().is_empty(),
            "{:?}",
            analyzer.diagnostics()
        );
        assert!(
            analyzer.max_possibilities <= 2,
            "per-origin possibilities multiplied: {}",
            analyzer.max_possibilities
        );
    }
}
