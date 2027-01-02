//! Lowering typed HIR into non-SSA control-flow MIR (Phase 1 + Phase 2).

use std::collections::HashMap;

use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_hir::{
    AssignOp, BinaryOp as HirBinaryOp, CallTarget, ConstValue, ContractKind, HirBlock,
    HirContractClause, HirExpr, HirExprKind, HirForAccess, HirForSource, HirFunction, HirInvariant,
    HirLValue, HirMatchArm, HirModule, HirResultTag, HirStmt, HirStmtKind, HirTest, ParamMode,
};
use yom_resolve::SymbolId;
use yom_source::SourceSpan;
use yom_types::{
    ArrayElement, MAX_AGGREGATE_BYTES, MAX_ARRAY_LENGTH, Primitive, Type, struct_slot_layout,
};

use crate::borrow::borrow_marker;
use crate::ir::{
    BasicBlock, BinaryOp, BlockId, BlockLexicalMutLoops, ContractTrapInput, EnumEdge, Instruction,
    InstructionKind, IterMode, IterSourceKind, LexicalMutLoopBinding, LocalId,
    MAX_CONTRACT_DETAIL_INPUTS, MirEnum, MirEnumField, MirField, MirFunction, MirLocal, MirModule,
    MirStruct, MirTest, MirVariant, Operand, Terminator, TerminatorKind, TrapKind,
    is_valid_contract_detail_label,
};

/// Lowers a typed HIR module into MIR functions, methods, tests and struct
/// layout metadata.
pub fn lower_module(module: &HirModule) -> Result<MirModule, Box<Diagnostic>> {
    lower_module_with_bindings(
        module,
        &HashMap::new(),
        &mut crate::SignatureFacts::default(),
    )
}

/// Bind source declarations to allocated slots while lowering. The caller
/// retains the checker table and the resulting facts outside candidate MIR.
pub fn lower_module_with_bindings(
    module: &HirModule,
    types: &HashMap<SymbolId, Type>,
    facts: &mut crate::SignatureFacts,
) -> Result<MirModule, Box<Diagnostic>> {
    if !module.instances.is_empty() {
        return Err(Box::new(
            Diagnostic::error(
                DiagnosticCode::INTERNAL_ERROR,
                "generic instances must be specialized before MIR lowering",
            )
            .with_span(module.span),
        ));
    }
    let mut structs = Vec::with_capacity(module.structs.len());
    for structure in &module.structs {
        if structure.collection.is_some() {
            structs.push(MirStruct {
                symbol: structure.symbol,
                name: structure.name.clone(),
                fields: Vec::new(),
                destruction_hook: None,
                copyable: false,
                collection: structure.collection.clone(),
                layout: structure.layout,
            });
            continue;
        }
        let field_types: Vec<Type> = structure.fields.iter().map(|field| field.ty).collect();
        let (layout, offsets) = struct_slot_layout(&field_types).map_err(|error| {
            internal_layout_diagnostic(
                structure.span,
                format!("cannot lay out struct `{}`: {error}", structure.name),
            )
        })?;
        if layout.size > MAX_AGGREGATE_BYTES {
            return Err(internal_layout_diagnostic(
                structure.span,
                format!(
                    "struct `{}` physical size {} exceeds the Phase 2 limit of {MAX_AGGREGATE_BYTES} bytes",
                    structure.name, layout.size
                ),
            ));
        }
        let fields = structure
            .fields
            .iter()
            .zip(offsets)
            .map(|(field, offset)| MirField {
                name: field.name.clone(),
                ty: field.ty,
                offset,
            })
            .collect();
        structs.push(MirStruct {
            symbol: structure.symbol,
            name: structure.name.clone(),
            fields,
            destruction_hook: structure.destruction_hook,
            copyable: structure.copyable,
            collection: None,
            layout,
        });
    }
    let mut enums = Vec::with_capacity(module.enums.len());
    for enumeration in &module.enums {
        if enumeration.layout.size > MAX_AGGREGATE_BYTES {
            return Err(internal_layout_diagnostic(
                enumeration.span,
                format!(
                    "enum `{}` physical size {} exceeds the Phase 2 limit of {MAX_AGGREGATE_BYTES} bytes",
                    enumeration.name, enumeration.layout.size
                ),
            ));
        }
        let variants = enumeration
            .variants
            .iter()
            .map(|variant| MirVariant {
                name: variant.name.clone(),
                discriminant: variant.discriminant,
                payload: variant
                    .payload
                    .iter()
                    .map(|field| MirEnumField {
                        ty: field.ty,
                        offset: field.offset,
                    })
                    .collect(),
            })
            .collect();
        enums.push(MirEnum {
            symbol: enumeration.symbol,
            // `Result[` identifies compiler Results to MIR ownership checks.
            // Keep user specializations in a distinct internal namespace.
            name: if enumeration.is_specialization {
                format!("user.{}", enumeration.name)
            } else {
                enumeration.name.clone()
            },
            variants,
            copyable: enumeration.copyable,
            payload_offset: enumeration.payload_offset,
            layout: enumeration.layout,
        });
    }
    let mut functions = Vec::with_capacity(module.functions.len());
    for function in &module.functions {
        functions.push(lower_function(module, function, types, facts)?);
    }
    let mut tests = Vec::with_capacity(module.tests.len());
    for (index, test) in module.tests.iter().enumerate() {
        tests.push(lower_test(module, index, test, types, facts)?);
    }
    Ok(MirModule {
        structs,
        enums,
        functions,
        tests,
    })
}

fn internal_layout_diagnostic(span: SourceSpan, message: String) -> Box<Diagnostic> {
    Box::new(
        Diagnostic::error(
            DiagnosticCode::INTERNAL_ERROR,
            format!("internal compiler error: {message}"),
        )
        .with_span(span),
    )
}

fn lower_function(
    module: &HirModule,
    function: &HirFunction,
    types: &HashMap<SymbolId, Type>,
    facts: &mut crate::SignatureFacts,
) -> Result<MirFunction, Box<Diagnostic>> {
    let requires: Vec<HirContractClause> = function
        .contracts
        .iter()
        .filter(|clause| clause.kind == ContractKind::Requires)
        .cloned()
        .collect();
    let ensures: Vec<HirContractClause> = function
        .contracts
        .iter()
        .filter(|clause| clause.kind == ContractKind::Ensures)
        .cloned()
        .collect();
    let return_void = function.return_type.is_void();
    // The verified destruction-hook identity (never the `close`
    // spelling) excludes the hook from owner-invariant checks at both
    // boundaries (P3.17, ADR-024 section B): a hook may leave the
    // owner in a state its invariant would reject, because no live
    // value is exposed after destruction. Ordinary methods the hook
    // calls keep their own checks.
    let is_destruction_hook = function.destruction_hook_for.is_some();
    let has_owner_invariants = !is_destruction_hook
        && function.owner_struct.is_some_and(|symbol| {
            module
                .structs
                .iter()
                .find(|structure| structure.symbol == symbol)
                .is_some_and(|structure| !structure.invariants.is_empty())
        });
    let mut lowerer = FunctionLowerer::new(
        module,
        function.return_type,
        function.span,
        ensures,
        function.owner_struct,
    );
    lowerer.destruction_hook = is_destruction_hook;

    let mut params = Vec::with_capacity(function.params.len());
    let mut receiver_local = None;
    for (index, param) in function.params.iter().enumerate() {
        if lowerer.symbols.contains_key(&param.symbol) {
            return Err(lowerer.internal(
                param.span,
                format!("duplicate parameter symbol for `{}`", param.name),
            ));
        }
        // `mut` parameters are mutable bindings in the callee (their
        // symbol is mutable); read/take parameters are not.
        let local = lowerer.add_local(
            param.ty,
            &param.name,
            Some(param.span),
            LocalFlags::param(param.mode, param.mode.is_exclusive()),
        );
        lowerer.symbols.insert(param.symbol, local);
        if param.mode == ParamMode::Take {
            lowerer.take_params.push(local);
        }
        if index == 0 && function.receiver.is_some() {
            receiver_local = Some(local);
        }
        params.push(local);
    }
    lowerer.receiver_local = receiver_local;

    // ADR-028: non-receiver `mut` parameters must still satisfy their
    // invariants when control returns to the caller, because the callee can
    // replace the whole value (for example `other = self` while the receiver
    // is temporarily invalid). The shared exit path rechecks them before
    // copy-out. A method with owner invariants may also have copied its
    // temporarily invalid receiver into a return value, so its return value
    // is checked before being handed back.
    let exit_param_checks: Vec<LocalId> = function
        .params
        .iter()
        .enumerate()
        .filter(|(index, param)| {
            !(function.receiver.is_some() && *index == 0)
                && param.mode == ParamMode::Mut
                && lowerer.type_may_have_invariants(param.ty)
        })
        .map(|(index, _)| params[index])
        .collect();
    let check_return_invariant = has_owner_invariants
        && !return_void
        && lowerer.type_may_have_invariants(function.return_type);
    lowerer.exit_param_checks = exit_param_checks;
    lowerer.check_return_invariant = check_return_invariant;
    let has_exit_checks = !lowerer.ensures.is_empty()
        || has_owner_invariants
        || !lowerer.exit_param_checks.is_empty()
        || check_return_invariant;

    if !return_void && has_exit_checks {
        let result_local = lowerer.add_local(
            function.return_type,
            "$result",
            Some(function.span),
            LocalFlags::local(false),
        );
        lowerer.result_local = Some(result_local);
        if let Some(result_symbol) = function.result_symbol
            && lowerer
                .symbols
                .insert(result_symbol, result_local)
                .is_some()
        {
            return Err(lowerer.internal(
                function.span,
                "result pseudo-binding symbol conflicts with a parameter",
            ));
        }
    }
    if has_exit_checks {
        let exit_entry = lowerer.new_block(function.span);
        lowerer.exit_entry = Some(exit_entry);
    }

    // Entry structure invariants precede method preconditions. The
    // destruction hook is excluded by identity (P3.17): destroying a
    // partially torn-down owner must not evaluate invariants.
    if !is_destruction_hook
        && let (Some(struct_symbol), Some(receiver)) = (function.owner_struct, receiver_local)
    {
        lowerer.emit_value_invariants(Type::Struct(struct_symbol), receiver, function.span)?;
    }
    // ADR-028: every parameter whose type carries invariants (directly or
    // through by-value struct fields and fixed-array elements) must satisfy
    // them before the callee's preconditions and body execute. The receiver
    // (parameter zero of a method) was already checked above.
    for (index, param) in function.params.iter().enumerate() {
        if function.receiver.is_some() && index == 0 {
            continue;
        }
        lowerer.emit_value_invariants(param.ty, params[index], param.span)?;
    }
    // Preconditions execute in source order before body instructions.
    for clause in &requires {
        lowerer.lower_contract_check(clause, TrapKind::PreconditionFailed)?;
    }
    // `old(...)` captures are evaluated once at entry after preconditions and
    // before any body effects, in clause/source order.
    let mut old_captures = Vec::new();
    for clause in &lowerer.ensures {
        collect_old_captures(&clause.expr, &mut old_captures);
    }
    for (old_span, inner) in old_captures {
        let capture = lowerer.add_local(inner.ty, "$old", Some(old_span), LocalFlags::local(false));
        let Some(operand) = lowerer.lower_expr(&inner)? else {
            return Err(lowerer.internal(old_span, "void old capture expression"));
        };
        lowerer.emit(
            InstructionKind::Copy {
                dest: capture,
                source: operand,
            },
            old_span,
        );
        lowerer.old_locals.insert(old_span, capture);
    }

    lowerer.lower_block(&function.body)?;
    // Fallthrough drops of `take` parameters happen here when there is
    // no shared exit block; with exit checks the exit block drops them
    // after `ensures`/invariants (see `finish`).
    if lowerer.exit_entry.is_none() {
        lowerer.emit_take_drops(function.span);
    }
    lowerer.bind_declarations(Some(function.symbol), types, facts);
    let lowered = lowerer.finish(facts)?;
    Ok(MirFunction {
        symbol: Some(function.symbol),
        name: function.name.clone(),
        params,
        locals: lowered.locals,
        blocks: lowered.blocks,
        return_type: function.return_type,
        span: function.span,
        destruction_hook_for: function.destruction_hook_for,
        lexical_mut_loops: lowered.lexical_mut_loops,
    })
}

fn lower_test(
    module: &HirModule,
    index: usize,
    test: &HirTest,
    types: &HashMap<SymbolId, Type>,
    facts: &mut crate::SignatureFacts,
) -> Result<MirTest, Box<Diagnostic>> {
    let mut lowerer = FunctionLowerer::new(module, Type::void(), test.span, Vec::new(), None);
    lowerer.lower_block(&test.body)?;
    lowerer.bind_declarations(None, types, facts);
    let lowered = lowerer.finish(facts)?;
    let function = MirFunction {
        symbol: None,
        name: format!("test #{index}"),
        params: Vec::new(),
        locals: lowered.locals,
        blocks: lowered.blocks,
        return_type: Type::void(),
        span: test.span,
        destruction_hook_for: None,
        lexical_mut_loops: lowered.lexical_mut_loops,
    };
    Ok(MirTest {
        name: test.name.clone(),
        span: test.span,
        function,
    })
}

/// Whether `ty` is a Copy scalar primitive (bool/numeric/float) whose
/// value can be snapshotted by a plain copy at its evaluation point.
fn is_scalar_copy_type(ty: Type) -> bool {
    matches!(
        ty,
        Type::Primitive(
            Primitive::Bool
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
                | Primitive::F32
                | Primitive::F64
                | Primitive::Float
        )
    )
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

fn collect_old_captures(expr: &HirExpr, output: &mut Vec<(SourceSpan, HirExpr)>) {
    match &expr.kind {
        HirExprKind::Old(inner) => {
            output.push((expr.span, (**inner).clone()));
        }
        HirExprKind::Literal(_) | HirExprKind::Local(_) | HirExprKind::FunctionRef(_) => {}
        HirExprKind::Unary { operand, .. } => collect_old_captures(operand, output),
        HirExprKind::Binary { left, right, .. } => {
            collect_old_captures(left, output);
            collect_old_captures(right, output);
        }
        HirExprKind::Call { args, .. } => {
            for arg in args {
                collect_old_captures(arg, output);
            }
        }
        HirExprKind::Member { object, .. } => collect_old_captures(object, output),
        HirExprKind::Index { object, index } => {
            collect_old_captures(object, output);
            collect_old_captures(index, output);
        }
        HirExprKind::StructLit { fields, .. } => {
            for (_, value) in fields {
                collect_old_captures(value, output);
            }
        }
        HirExprKind::EnumLit { args, .. } => {
            for arg in args {
                collect_old_captures(arg, output);
            }
        }
        HirExprKind::ArrayLit(elements) => {
            for element in elements {
                collect_old_captures(element, output);
            }
        }
        HirExprKind::ArrayRepeat { value, .. } => collect_old_captures(value, output),
        HirExprKind::MutArg(inner) | HirExprKind::MoveArg(inner) => {
            collect_old_captures(inner, output)
        }
        HirExprKind::Propagate { operand, .. } => collect_old_captures(operand, output),
    }
}

/// A resolved P3.33 detail plan for one eligible contract clause:
/// the shared integer comparison type plus the eligible input drafts
/// in predicate use order, before their snapshot locals are created.
struct ContractDetailPlan {
    operand_ty: Type,
    inputs: Vec<ContractDetailDraft>,
}

/// One eligible input before snapshotting: its label and declared
/// type, and the already-live scalar source (the parameter local or
/// the `old` capture local) whose value the snapshot preserves.
struct ContractDetailDraft {
    label: String,
    ty: Type,
    source: Operand,
}

struct OpenBlock {
    instructions: Vec<Instruction>,
    terminator: Option<Terminator>,
    span: SourceSpan,
    lexical_mut_loops: Vec<LexicalMutLoopBinding>,
}

struct LoweredFunction {
    locals: Vec<MirLocal>,
    blocks: Vec<BasicBlock>,
    lexical_mut_loops: Vec<BlockLexicalMutLoops>,
}

impl OpenBlock {
    fn new(span: SourceSpan, lexical_mut_loops: Vec<LexicalMutLoopBinding>) -> Self {
        Self {
            instructions: Vec::new(),
            terminator: None,
            span,
            lexical_mut_loops,
        }
    }
}

#[derive(Clone, Copy)]
struct LoopTargets {
    break_block: BlockId,
    continue_block: BlockId,
    scope_depth: usize,
}

#[derive(Clone, Copy)]
struct MutLoopBinding {
    root: LocalId,
    slot: LocalId,
    source: IterSourceKind,
}

/// Kind flags for a freshly allocated MIR local.
#[derive(Clone, Copy)]
struct LocalFlags {
    mutable: bool,
    is_param: bool,
    is_borrowed: bool,
    param_mode: ParamMode,
}

impl LocalFlags {
    fn local(mutable: bool) -> Self {
        Self {
            mutable,
            is_param: false,
            is_borrowed: false,
            param_mode: ParamMode::Read,
        }
    }

    fn param(mode: ParamMode, mutable: bool) -> Self {
        Self {
            mutable,
            is_param: true,
            is_borrowed: false,
            param_mode: mode,
        }
    }
}

struct FunctionLowerer<'a> {
    module: &'a HirModule,
    declarations: Vec<(SymbolId, LocalId)>,
    // Captured at HIR dispatch, before constructing the candidate instruction.
    foreign_sites: Vec<(usize, usize, crate::OperationId, LocalId)>,
    frame_scopes: Vec<(usize, LocalId)>,
    frame_releases: Vec<(usize, usize, LocalId)>,
    locals: Vec<MirLocal>,
    blocks: Vec<OpenBlock>,
    current: usize,
    symbols: HashMap<SymbolId, LocalId>,
    loops: Vec<LoopTargets>,
    mut_loop_bindings: HashMap<LocalId, MutLoopBinding>,
    return_type: Type,
    ensures: Vec<HirContractClause>,
    exit_entry: Option<BlockId>,
    result_local: Option<LocalId>,
    drop_flags: HashMap<LocalId, LocalId>,
    flag_inits: Vec<(LocalId, bool)>,
    /// `take` parameter locals owned by this function; dropped exactly
    /// once on every normal exit (after postconditions when present).
    take_params: Vec<LocalId>,
    scopes: Vec<Vec<LocalId>>,
    pending_temps: Vec<LocalId>,
    owner_struct: Option<SymbolId>,
    receiver_local: Option<LocalId>,
    /// Whether this function is the verified destruction hook of a
    /// resource (by symbol identity, never spelling). Hooks skip
    /// owner-invariant checks at entry and on the shared exit path
    /// (P3.17, ADR-024 section B).
    destruction_hook: bool,
    old_locals: HashMap<SourceSpan, LocalId>,
    /// Non-receiver `mut` parameter locals whose invariants are rechecked
    /// on the shared exit path (ADR-028).
    exit_param_checks: Vec<LocalId>,
    /// Whether the shared exit path checks the return value's invariants
    /// (ADR-028): a method with owner invariants may have copied its
    /// temporarily invalid receiver into a returned aggregate.
    check_return_invariant: bool,
}

impl<'a> FunctionLowerer<'a> {
    fn new(
        module: &'a HirModule,
        return_type: Type,
        entry_span: SourceSpan,
        ensures: Vec<HirContractClause>,
        owner_struct: Option<SymbolId>,
    ) -> Self {
        Self {
            module,
            declarations: Vec::new(),
            foreign_sites: Vec::new(),
            frame_scopes: Vec::new(),
            frame_releases: Vec::new(),
            locals: Vec::new(),
            blocks: vec![OpenBlock::new(entry_span, Vec::new())],
            current: 0,
            symbols: HashMap::new(),
            loops: Vec::new(),
            mut_loop_bindings: HashMap::new(),
            return_type,
            ensures,
            exit_entry: None,
            result_local: None,
            drop_flags: HashMap::new(),
            flag_inits: Vec::new(),
            take_params: Vec::new(),
            scopes: Vec::new(),
            pending_temps: Vec::new(),
            owner_struct,
            receiver_local: None,
            destruction_hook: false,
            old_locals: HashMap::new(),
            exit_param_checks: Vec::new(),
            check_return_invariant: false,
        }
    }

    fn internal(&self, span: SourceSpan, message: impl Into<String>) -> Box<Diagnostic> {
        Box::new(
            Diagnostic::error(
                DiagnosticCode::INTERNAL_ERROR,
                format!("internal compiler error: {}", message.into()),
            )
            .with_span(span),
        )
    }

    fn bind_declarations(
        &mut self,
        owner: Option<SymbolId>,
        types: &HashMap<SymbolId, Type>,
        facts: &mut crate::SignatureFacts,
    ) {
        let rows = self
            .declarations
            .drain(..)
            .map(|(symbol, slot)| {
                // Missing checker facts cannot be repaired by the candidate type.
                (slot, types.get(&symbol).copied().unwrap_or(Type::Error))
            })
            .collect();
        facts.bind_locals(owner, rows);
    }

    fn add_local(
        &mut self,
        ty: Type,
        name: &str,
        span: Option<SourceSpan>,
        flags: LocalFlags,
    ) -> LocalId {
        let id = LocalId::from_index(self.locals.len());
        self.locals.push(MirLocal {
            ty,
            name: name.to_owned(),
            span,
            mutable: flags.mutable,
            is_param: flags.is_param,
            is_borrowed: flags.is_borrowed,
            param_mode: flags.param_mode,
        });
        // Owned locals and `take` parameters get a drop flag initialised
        // to `false`/`true` respectively at entry; `mut` parameters also
        // get one initialised to `true` meaning "the slot currently
        // holds a value that a reassignment through the exclusive
        // borrow may drop exactly once" (the caller-owned value copied
        // in, then each replacement). Read parameters and borrowed
        // views never own a drop.
        let owns_flag = !flags.is_borrowed
            && (!flags.is_param || matches!(flags.param_mode, ParamMode::Mut | ParamMode::Take));
        if owns_flag && needs_drop_type(ty) {
            let flag = LocalId::from_index(self.locals.len());
            self.locals.push(MirLocal {
                ty: Type::bool(),
                name: format!("$flag_{}", id.index()),
                span,
                mutable: true,
                is_param: false,
                is_borrowed: false,
                param_mode: ParamMode::Read,
            });
            self.drop_flags.insert(id, flag);
            let initially_live =
                flags.is_param && matches!(flags.param_mode, ParamMode::Mut | ParamMode::Take);
            self.flag_inits.push((flag, initially_live));
        }
        id
    }

    fn temp_local(&mut self, ty: Type, span: SourceSpan, label: &str) -> LocalId {
        let id = self.add_local(ty, label, Some(span), LocalFlags::local(false));
        if needs_drop_type(ty) {
            self.pending_temps.push(id);
        }
        id
    }

    fn borrowed_temp(&mut self, ty: Type, span: SourceSpan, label: &str) -> LocalId {
        self.add_local(
            ty,
            label,
            Some(span),
            LocalFlags {
                mutable: false,
                is_param: false,
                is_borrowed: true,
                param_mode: ParamMode::Read,
            },
        )
    }

    fn lookup_symbol(
        &self,
        symbol: SymbolId,
        span: SourceSpan,
    ) -> Result<LocalId, Box<Diagnostic>> {
        self.symbols
            .get(&symbol)
            .copied()
            .ok_or_else(|| self.internal(span, format!("no MIR local for symbol {symbol}")))
    }

    fn new_block(&mut self, span: SourceSpan) -> BlockId {
        let id = BlockId::from_index(self.blocks.len());
        let mut lexical_mut_loops: Vec<LexicalMutLoopBinding> = self
            .mut_loop_bindings
            .iter()
            .map(|(binding, metadata)| LexicalMutLoopBinding {
                binding: *binding,
                root: metadata.root,
                slot: metadata.slot,
                source: metadata.source,
            })
            .collect();
        lexical_mut_loops.sort_by_key(|binding| binding.binding.index());
        self.blocks.push(OpenBlock::new(span, lexical_mut_loops));
        id
    }

    fn set_current(&mut self, block: BlockId) {
        self.current = block.index();
    }

    fn current_terminated(&self) -> bool {
        self.blocks[self.current].terminator.is_some()
    }

    fn ensure_open(&mut self, span: SourceSpan) {
        if self.current_terminated() {
            let block = self.new_block(span);
            self.current = block.index();
        }
    }

    fn emit(&mut self, kind: InstructionKind, span: SourceSpan) {
        self.blocks[self.current]
            .instructions
            .push(Instruction { kind, span });
    }

    fn terminate(&mut self, kind: TerminatorKind, span: SourceSpan) {
        if self.blocks[self.current].terminator.is_none() {
            self.blocks[self.current].terminator = Some(Terminator { kind, span });
        }
    }

    fn set_flag(&mut self, local: LocalId, value: bool, span: SourceSpan) {
        if let Some(flag) = self.drop_flags.get(&local).copied() {
            self.emit(
                InstructionKind::Const {
                    dest: flag,
                    value: ConstValue::Bool(value),
                },
                span,
            );
        }
    }

    fn consume_local(&mut self, local: LocalId, span: SourceSpan) {
        self.set_flag(local, false, span);
    }

    fn emit_move(&mut self, dest: LocalId, source: LocalId, span: SourceSpan) {
        self.emit(InstructionKind::Move { dest, source }, span);
        self.consume_local(source, span);
        self.set_flag(dest, true, span);
    }

    fn emit_mut_loop_writeback(&mut self, local: LocalId, span: SourceSpan) {
        if let Some(binding) = self.mut_loop_bindings.get(&local).copied() {
            self.emit(
                InstructionKind::IterWriteBack {
                    value: local,
                    root: binding.root,
                    slot: binding.slot,
                    source: binding.source,
                },
                span,
            );
        }
    }

    /// Returns whether `symbol` is a resource struct (ADR-021): its
    /// checked HIR carries a destruction hook.
    fn is_resource_struct(&self, symbol: SymbolId) -> bool {
        self.module
            .structs
            .iter()
            .find(|structure| structure.symbol == symbol)
            .is_some_and(|structure| structure.destruction_hook.is_some())
    }

    fn is_copy_type(&self, ty: Type) -> bool {
        match ty {
            Type::Primitive(Primitive::String | Primitive::Buffer) => false,
            // Sealed owners (ADR-029/030/031): uniquely owned handles,
            // never Copy (`Child` is also never cloneable).
            Type::Arguments | Type::ProcessOutput | Type::Child | Type::JsonValue => false,
            Type::Primitive(Primitive::Void) => false,
            Type::Primitive(_) => true,
            Type::Struct(symbol) => self
                .module
                .structs
                .iter()
                .find(|structure| structure.symbol == symbol)
                .is_some_and(|structure| structure.copyable),
            Type::Enum(symbol) => self
                .module
                .enums
                .iter()
                .find(|enumeration| enumeration.symbol == symbol)
                .is_some_and(|enumeration| enumeration.copyable),
            Type::Array { element, .. } => match element {
                ArrayElement::Primitive(Primitive::String | Primitive::Buffer) => false,
                ArrayElement::Primitive(Primitive::Void) => false,
                ArrayElement::Primitive(_) => true,
                ArrayElement::Struct(symbol) => self
                    .module
                    .structs
                    .iter()
                    .find(|structure| structure.symbol == symbol)
                    .is_some_and(|structure| structure.copyable),
            },
            Type::Error => true,
        }
    }

    fn enum_payload_type(
        &self,
        enum_symbol: SymbolId,
        variant_index: usize,
        field_index: usize,
        span: SourceSpan,
    ) -> Result<Type, Box<Diagnostic>> {
        self.module
            .enums
            .iter()
            .find(|enumeration| enumeration.symbol == enum_symbol)
            .and_then(|enumeration| enumeration.variants.get(variant_index))
            .and_then(|variant| variant.payload.get(field_index))
            .map(|field| field.ty)
            .ok_or_else(|| self.internal(span, "missing enum payload type in MIR lowering"))
    }

    fn field_type(
        &self,
        struct_symbol: SymbolId,
        index: usize,
        span: SourceSpan,
    ) -> Result<Type, Box<Diagnostic>> {
        self.module
            .structs
            .iter()
            .find(|structure| structure.symbol == struct_symbol)
            .and_then(|structure| structure.fields.get(index))
            .map(|field| field.ty)
            .ok_or_else(|| self.internal(span, "missing struct field type in MIR lowering"))
    }

    fn emit_conditional_drop(&mut self, local: LocalId, span: SourceSpan) {
        let Some(flag) = self.drop_flags.get(&local).copied() else {
            return;
        };
        self.ensure_open(span);
        let drop_block = self.new_block(span);
        let cont = self.new_block(span);
        self.terminate(
            TerminatorKind::Branch {
                condition: Operand::Local(flag),
                then_block: drop_block,
                else_block: cont,
            },
            span,
        );
        self.set_current(drop_block);
        self.emit(InstructionKind::Drop { local }, span);
        self.emit(
            InstructionKind::Const {
                dest: flag,
                value: ConstValue::Bool(false),
            },
            span,
        );
        self.terminate(TerminatorKind::Goto { target: cont }, span);
        self.set_current(cont);
    }

    fn emit_drop_list(&mut self, locals: &[LocalId], span: SourceSpan) {
        if self.current_terminated() {
            return;
        }
        for local in locals.iter().rev() {
            self.emit_conditional_drop(*local, span);
        }
    }

    /// Drops every live `take` parameter exactly once (drop-flag
    /// guarded, so a parameter already moved into a return value or a
    /// forwarded `move` call is skipped). No-op on a terminated block.
    fn emit_take_drops(&mut self, span: SourceSpan) {
        if self.current_terminated() || self.take_params.is_empty() {
            return;
        }
        let take_params = self.take_params.clone();
        self.emit_drop_list(&take_params, span);
    }

    fn emit_drop_temps(&mut self, span: SourceSpan) {
        if self.pending_temps.is_empty() {
            return;
        }
        let temps = std::mem::take(&mut self.pending_temps);
        self.emit_drop_list(&temps, span);
    }

    fn emit_drop_temps_since(&mut self, mark: usize, span: SourceSpan) {
        if self.pending_temps.len() <= mark {
            return;
        }
        let temps = self.pending_temps.split_off(mark);
        self.emit_drop_list(&temps, span);
    }

    fn emit_drop_scopes_down_to(&mut self, depth: usize, span: SourceSpan) {
        // Collect in declaration order across scopes and let `emit_drop_list`
        // perform the single reversal: inner-scope locals drop in reverse
        // declaration order before outer-scope locals.
        let locals: Vec<LocalId> = self
            .scopes
            .iter()
            .skip(depth)
            .flat_map(|scope| scope.iter().copied())
            .collect();
        self.emit_drop_list(&locals, span);
        // Return paths drain the remaining slots after exit contracts and
        // take-parameter cleanup. Break/continue instead end nested scopes.
        if depth != 0 {
            let mark = self
                .frame_scopes
                .partition_point(|(level, _)| *level <= depth);
            self.release_frames_since(mark);
        }
    }

    fn lower_contract_check(
        &mut self,
        clause: &HirContractClause,
        trap_kind: TrapKind,
    ) -> Result<(), Box<Diagnostic>> {
        // P3.33 (ADR-025): an eligible top-level integer equality in a
        // `requires`/`ensures` clause takes the additive
        // `ContractTrap` false edge with preserved scalar operands;
        // every other check keeps the ordinary `Trap` edge below.
        if let Some(plan) = self.contract_detail_plan(clause, trap_kind) {
            return self.lower_contract_detail_check(clause, trap_kind, plan);
        }
        self.ensure_open(clause.span);
        let mark = self.pending_temps.len();
        let Some(condition) = self.lower_expr(&clause.expr)? else {
            return Err(self.internal(clause.span, "void contract predicate in HIR"));
        };
        self.emit_drop_temps_since(mark, clause.span);
        let ok_block = self.new_block(clause.span);
        let fail_block = self.new_block(clause.span);
        self.terminate(
            TerminatorKind::Branch {
                condition,
                then_block: ok_block,
                else_block: fail_block,
            },
            clause.span,
        );
        self.set_current(fail_block);
        self.terminate(TerminatorKind::Trap { kind: trap_kind }, clause.span);
        self.set_current(ok_block);
        Ok(())
    }

    /// Lowers one postcondition clause on the shared exit path
    /// (P3.32, ADR-025). An unconditional clause is the ordinary
    /// `lower_contract_check`. A guarded clause (`Result.Ok:` /
    /// `Result.Err:`) first branches on the snapshotted return slot's
    /// stored tag with the existing `EnumDispatch` terminator — both
    /// variant edges present, no `EnumUnpack`, so nothing is extracted,
    /// dropped or consumed and the payload still transfers to the
    /// caller exactly once — then runs the predicate only on the
    /// matching edge and bypasses it on the other, rejoining before
    /// the next clause. A non-matching predicate is therefore never
    /// evaluated (its `old(...)` captures were still taken eagerly at
    /// entry with every other clause's, and it was fully type-checked),
    /// while selected predicates run exactly once in source order,
    /// after ordinary body cleanup and before exit invariants and
    /// still-owned `take` drops, exactly like unconditional clauses.
    /// The dispatch also discharges the callee's outgoing outcome for
    /// mandatory Result handling (ADR-019): the value is already
    /// committed to this return (or to a contract abort), and the
    /// caller receives a fresh obligation for the value it gets back.
    fn lower_ensures_clause(&mut self, clause: &HirContractClause) -> Result<(), Box<Diagnostic>> {
        let Some(selector) = clause.selector else {
            return self.lower_contract_check(clause, TrapKind::PostconditionFailed);
        };
        self.ensure_open(clause.span);
        let result_local = self.result_local.ok_or_else(|| {
            self.internal(clause.span, "guarded ensures clause without a result local")
        })?;
        let enumeration = self
            .module
            .enums
            .iter()
            .find(|enumeration| enumeration.symbol == selector.enum_symbol)
            .ok_or_else(|| {
                self.internal(
                    clause.span,
                    format!(
                        "guarded ensures clause has unknown Result symbol {}",
                        selector.enum_symbol
                    ),
                )
            })?;
        let variant_index = |name: &str| {
            enumeration
                .variants
                .iter()
                .position(|variant| variant.name == name)
                .ok_or_else(|| {
                    self.internal(
                        clause.span,
                        format!(
                            "guarded ensures Result symbol `{}` has no `{name}` variant",
                            enumeration.name
                        ),
                    )
                })
        };
        let ok_variant = variant_index("Ok")?;
        let err_variant = variant_index("Err")?;
        let matching_block = self.new_block(clause.span);
        let bypass_block = self.new_block(clause.span);
        let join_block = self.new_block(clause.span);
        let (ok_target, err_target) = match selector.tag {
            HirResultTag::Ok => (matching_block, bypass_block),
            HirResultTag::Err => (bypass_block, matching_block),
        };
        self.terminate(
            TerminatorKind::EnumDispatch {
                object: Operand::Local(result_local),
                enum_symbol: selector.enum_symbol,
                edges: vec![
                    EnumEdge {
                        variant_index: ok_variant,
                        target: ok_target,
                    },
                    EnumEdge {
                        variant_index: err_variant,
                        target: err_target,
                    },
                ],
            },
            clause.span,
        );
        self.set_current(matching_block);
        self.lower_contract_check(clause, TrapKind::PostconditionFailed)?;
        self.terminate(TerminatorKind::Goto { target: join_block }, clause.span);
        self.set_current(bypass_block);
        self.terminate(TerminatorKind::Goto { target: join_block }, clause.span);
        self.set_current(join_block);
        Ok(())
    }

    /// Builds the P3.33 detail plan for an eligible clause, or `None`
    /// when the clause is not a top-level integer equality in a
    /// `requires`/`ensures` check (the ordinary path then applies,
    /// byte for byte). Eligibility is purely structural on the
    /// checked HIR predicate: `Binary(Eq)` with matching integer
    /// operand types. Non-integer comparisons, inequalities, nested
    /// equalities (inside `and`/`or` or arithmetic) and invariants
    /// never qualify.
    fn contract_detail_plan(
        &self,
        clause: &HirContractClause,
        trap_kind: TrapKind,
    ) -> Option<ContractDetailPlan> {
        if !matches!(
            trap_kind,
            TrapKind::PreconditionFailed | TrapKind::PostconditionFailed
        ) {
            return None;
        }
        let HirExprKind::Binary {
            op: HirBinaryOp::Eq,
            left,
            right,
        } = &clause.expr.kind
        else {
            return None;
        };
        let operand_ty = left.ty;
        if operand_ty != right.ty
            || !operand_ty
                .as_primitive()
                .is_some_and(|primitive| primitive.is_integer())
        {
            return None;
        }
        let mut inputs = Vec::new();
        self.collect_contract_detail_inputs(left, &mut inputs);
        self.collect_contract_detail_inputs(right, &mut inputs);
        Some(ContractDetailPlan { operand_ty, inputs })
    }

    /// Collects eligible contract-detail inputs from one predicate
    /// operand in left-to-right use order: direct integer parameter
    /// reads and uses of integer `old(...)` captures of parameters
    /// or field paths. Current field projections, `result`, indexing
    /// loads, constants and synthetic temporaries introduce no input
    /// of their own (a direct integer parameter read that computes
    /// an index is still a direct read). Reads inside an `old(...)`
    /// are the capture use itself, never separate current inputs.
    /// The first four distinct valid labels win.
    fn collect_contract_detail_inputs(
        &self,
        expr: &HirExpr,
        inputs: &mut Vec<ContractDetailDraft>,
    ) {
        fn push(inputs: &mut Vec<ContractDetailDraft>, label: String, ty: Type, source: Operand) {
            if inputs.len() >= MAX_CONTRACT_DETAIL_INPUTS
                || !is_valid_contract_detail_label(&label)
                || inputs.iter().any(|draft| draft.label == label)
            {
                return;
            }
            inputs.push(ContractDetailDraft { label, ty, source });
        }
        match &expr.kind {
            HirExprKind::Local(symbol) => {
                let Some(local) = self.symbols.get(symbol).copied() else {
                    return;
                };
                let Some(entry) = self.locals.get(local.index()) else {
                    return;
                };
                if entry.is_param && expr.ty.is_integer() {
                    push(inputs, entry.name.clone(), expr.ty, Operand::Local(local));
                }
            }
            HirExprKind::Old(inner) => {
                if let Some((label, ty, source)) = self.contract_old_input(expr, inner) {
                    push(inputs, label, ty, source);
                }
            }
            HirExprKind::Binary { left, right, .. } => {
                self.collect_contract_detail_inputs(left, inputs);
                self.collect_contract_detail_inputs(right, inputs);
            }
            HirExprKind::Unary { operand, .. } => {
                self.collect_contract_detail_inputs(operand, inputs);
            }
            HirExprKind::Member { object, .. } => {
                self.collect_contract_detail_inputs(object, inputs);
            }
            HirExprKind::Index { object, index } => {
                self.collect_contract_detail_inputs(object, inputs);
                self.collect_contract_detail_inputs(index, inputs);
            }
            HirExprKind::Call { args, .. } => {
                for arg in args {
                    self.collect_contract_detail_inputs(arg, inputs);
                }
            }
            HirExprKind::StructLit { fields, .. } => {
                for (_, value) in fields {
                    self.collect_contract_detail_inputs(value, inputs);
                }
            }
            HirExprKind::EnumLit { args, .. } => {
                for arg in args {
                    self.collect_contract_detail_inputs(arg, inputs);
                }
            }
            HirExprKind::ArrayLit(elements) => {
                for element in elements {
                    self.collect_contract_detail_inputs(element, inputs);
                }
            }
            HirExprKind::ArrayRepeat { value, .. } => {
                self.collect_contract_detail_inputs(value, inputs);
            }
            HirExprKind::MutArg(inner) | HirExprKind::MoveArg(inner) => {
                self.collect_contract_detail_inputs(inner, inputs);
            }
            HirExprKind::Propagate { operand, .. } => {
                self.collect_contract_detail_inputs(operand, inputs);
            }
            HirExprKind::Literal(_) | HirExprKind::FunctionRef(_) => {}
        }
    }

    /// Resolves one `old(inner)` use to its detail label and preserved
    /// capture local, when the capture is an integer parameter or a
    /// dot-separated field path rooted at a parameter (for example
    /// `old(sender.balance)`). Anything else (indexing, arithmetic,
    /// `result`, a non-parameter root) is unsupported and omitted.
    fn contract_old_input(
        &self,
        old_expr: &HirExpr,
        inner: &HirExpr,
    ) -> Option<(String, Type, Operand)> {
        if !inner.ty.is_integer() {
            return None;
        }
        let capture = self.old_locals.get(&old_expr.span).copied()?;
        let path = self.contract_old_path(inner)?;
        Some((format!("old({path})"), inner.ty, Operand::Local(capture)))
    }

    fn contract_old_path(&self, expr: &HirExpr) -> Option<String> {
        match &expr.kind {
            HirExprKind::Local(symbol) => {
                let local = self.symbols.get(symbol).copied()?;
                let entry = self.locals.get(local.index())?;
                entry.is_param.then(|| entry.name.clone())
            }
            HirExprKind::Member { object, field, .. } => {
                Some(format!("{}.{}", self.contract_old_path(object)?, field))
            }
            _ => None,
        }
    }

    /// Lowers an eligible contract check (ADR-025, P3.33): eligible
    /// inputs are snapshotted into fresh scalar locals immediately
    /// before the predicate evaluates (contract predicates are pure,
    /// so this is their original evaluation point and no later
    /// cleanup, drop or move can change them), the comparison
    /// operands evaluate exactly once through the ordinary operand
    /// snapshot path and are copied into preserved scalar detail
    /// locals before any predicate temporary drops, and the false
    /// edge terminates in `ContractTrap` instead of `Trap`. The
    /// predicate itself (operands, order, traps and spans) is
    /// otherwise lowered exactly as the ordinary binary path.
    fn lower_contract_detail_check(
        &mut self,
        clause: &HirContractClause,
        trap_kind: TrapKind,
        plan: ContractDetailPlan,
    ) -> Result<(), Box<Diagnostic>> {
        let HirExprKind::Binary { left, right, .. } = &clause.expr.kind else {
            return Err(self.internal(clause.span, "contract detail plan lost its equality"));
        };
        let (left, right) = (left.clone(), right.clone());
        self.ensure_open(clause.span);
        let mark = self.pending_temps.len();
        let mut inputs = Vec::with_capacity(plan.inputs.len());
        for draft in plan.inputs {
            let detail_local = self.add_local(
                draft.ty,
                "$detail_input",
                Some(clause.span),
                LocalFlags::local(false),
            );
            self.emit(
                InstructionKind::Copy {
                    dest: detail_local,
                    source: draft.source,
                },
                clause.span,
            );
            inputs.push(ContractTrapInput {
                label: draft.label,
                operand: Operand::Local(detail_local),
                ty: draft.ty,
            });
        }
        let lhs = self.lower_operand_snapshot(&left)?;
        let rhs = self.lower_operand_snapshot(&right)?;
        let condition_local = self.temp_local(Type::bool(), clause.expr.span, "binary");
        self.emit(
            InstructionKind::Binary {
                dest: condition_local,
                op: BinaryOp::Eq,
                operand_ty: plan.operand_ty,
                lhs: lhs.clone(),
                rhs: rhs.clone(),
            },
            clause.expr.span,
        );
        let left_local = self.add_local(
            plan.operand_ty,
            "$detail_left",
            Some(clause.span),
            LocalFlags::local(false),
        );
        self.emit(
            InstructionKind::Copy {
                dest: left_local,
                source: lhs,
            },
            clause.expr.span,
        );
        let right_local = self.add_local(
            plan.operand_ty,
            "$detail_right",
            Some(clause.span),
            LocalFlags::local(false),
        );
        self.emit(
            InstructionKind::Copy {
                dest: right_local,
                source: rhs,
            },
            clause.expr.span,
        );
        self.emit_drop_temps_since(mark, clause.span);
        let ok_block = self.new_block(clause.span);
        let fail_block = self.new_block(clause.span);
        self.terminate(
            TerminatorKind::Branch {
                condition: Operand::Local(condition_local),
                then_block: ok_block,
                else_block: fail_block,
            },
            clause.span,
        );
        self.set_current(fail_block);
        self.terminate(
            TerminatorKind::ContractTrap {
                kind: trap_kind,
                left: Operand::Local(left_local),
                right: Operand::Local(right_local),
                operand_ty: plan.operand_ty,
                inputs,
            },
            clause.span,
        );
        self.set_current(ok_block);
        Ok(())
    }

    fn emit_invariant_check_expr(
        &mut self,
        expr: &HirExpr,
        span: SourceSpan,
    ) -> Result<(), Box<Diagnostic>> {
        self.ensure_open(span);
        let mark = self.pending_temps.len();
        let Some(condition) = self.lower_expr(expr)? else {
            return Err(self.internal(span, "void invariant predicate in HIR"));
        };
        self.emit_drop_temps_since(mark, span);
        let ok_block = self.new_block(span);
        let fail_block = self.new_block(span);
        self.terminate(
            TerminatorKind::Branch {
                condition,
                then_block: ok_block,
                else_block: fail_block,
            },
            span,
        );
        self.set_current(fail_block);
        self.terminate(
            TerminatorKind::Trap {
                kind: TrapKind::InvariantFailed,
            },
            span,
        );
        self.set_current(ok_block);
        Ok(())
    }

    fn emit_loop_invariants(
        &mut self,
        invariants: &[HirInvariant],
        span: SourceSpan,
    ) -> Result<(), Box<Diagnostic>> {
        for invariant in invariants {
            self.emit_invariant_check_expr(&invariant.expr, invariant.span)?;
        }
        let _ = span;
        Ok(())
    }

    fn emit_struct_invariants(
        &mut self,
        struct_symbol: SymbolId,
        object_local: LocalId,
        span: SourceSpan,
    ) -> Result<(), Box<Diagnostic>> {
        let invariants: Vec<HirInvariant> = self
            .module
            .structs
            .iter()
            .find(|structure| structure.symbol == struct_symbol)
            .map(|structure| structure.invariants.clone())
            .unwrap_or_default();
        for invariant in invariants {
            let saved = invariant
                .self_symbol
                .map(|symbol| (symbol, self.symbols.insert(symbol, object_local)));
            let result = self.emit_invariant_check_expr(&invariant.expr, invariant.span);
            if let Some((symbol, previous)) = saved {
                match previous {
                    Some(local) => {
                        self.symbols.insert(symbol, local);
                    }
                    None => {
                        self.symbols.remove(&symbol);
                    }
                }
            }
            result?;
        }
        let _ = span;
        Ok(())
    }

    /// Returns whether `ty` is, or by value contains, a struct or resource
    /// with declared invariants (ADR-028). Fixed-array elements may be
    /// structs; enum payloads are validated when they are constructed, so
    /// they carry no unchecked invariant-bearing values at a boundary.
    fn type_may_have_invariants(&self, ty: Type) -> bool {
        let mut pending = vec![ty];
        let mut seen: Vec<SymbolId> = Vec::new();
        while let Some(current) = pending.pop() {
            match current {
                Type::Struct(symbol) => {
                    if seen.contains(&symbol) {
                        continue;
                    }
                    seen.push(symbol);
                    let Some(structure) = self
                        .module
                        .structs
                        .iter()
                        .find(|structure| structure.symbol == symbol)
                    else {
                        continue;
                    };
                    if !structure.invariants.is_empty() {
                        return true;
                    }
                    for field in &structure.fields {
                        pending.push(field.ty);
                    }
                }
                Type::Array {
                    element: ArrayElement::Struct(symbol),
                    ..
                } => pending.push(Type::Struct(symbol)),
                Type::Array {
                    element: ArrayElement::Primitive(_),
                    ..
                }
                | Type::Enum(_)
                | Type::Arguments
                | Type::ProcessOutput
                | Type::Child
                | Type::JsonValue
                | Type::Primitive(_)
                | Type::Error => {}
            }
        }
        false
    }

    /// Emits the declared invariants for `value` (ADR-028), recursing through
    /// by-value struct fields and fixed-array elements. Enum payloads are
    /// checked at their construction sites, so an enum value can never carry
    /// an unchecked invariant-bearing payload across this boundary.
    fn emit_value_invariants(
        &mut self,
        ty: Type,
        value: LocalId,
        span: SourceSpan,
    ) -> Result<(), Box<Diagnostic>> {
        match ty {
            Type::Struct(struct_symbol) => {
                self.emit_struct_invariants(struct_symbol, value, span)?;
                let fields: Vec<(usize, Type)> = self
                    .module
                    .structs
                    .iter()
                    .find(|structure| structure.symbol == struct_symbol)
                    .map(|structure| {
                        structure
                            .fields
                            .iter()
                            .enumerate()
                            .map(|(index, field)| (index, field.ty))
                            .collect()
                    })
                    .unwrap_or_default();
                for (field_index, field_ty) in fields {
                    if !self.type_may_have_invariants(field_ty) {
                        continue;
                    }
                    let dest = self.borrowed_temp(field_ty, span, "invariant_field");
                    self.emit(
                        InstructionKind::FieldLoad {
                            dest,
                            object: Operand::Local(value),
                            struct_symbol,
                            field_index,
                        },
                        span,
                    );
                    self.emit_value_invariants(field_ty, dest, span)?;
                }
            }
            Type::Array {
                element: ArrayElement::Struct(struct_symbol),
                length,
            } => {
                let element_ty = Type::Struct(struct_symbol);
                if length == 0 || !self.type_may_have_invariants(element_ty) {
                    return Ok(());
                }
                self.emit_array_element_invariants(value, element_ty, length, span)?;
            }
            _ => {}
        }
        Ok(())
    }

    /// Emits a bounded index loop checking every element of an invariant-bearing
    /// fixed array (ADR-028). Arrays may be up to `MAX_ARRAY_LENGTH`, so the
    /// check is a loop rather than unrolled per element.
    fn emit_array_element_invariants(
        &mut self,
        array: LocalId,
        element_ty: Type,
        length: usize,
        span: SourceSpan,
    ) -> Result<(), Box<Diagnostic>> {
        let index = self.add_local(
            Type::int(),
            "$invariant_index",
            Some(span),
            LocalFlags::local(true),
        );
        self.emit(
            InstructionKind::Const {
                dest: index,
                value: ConstValue::Int(0),
            },
            span,
        );
        let condition_block = self.new_block(span);
        let body_block = self.new_block(span);
        let exit_block = self.new_block(span);
        self.terminate(
            TerminatorKind::Goto {
                target: condition_block,
            },
            span,
        );
        self.set_current(condition_block);
        let in_bounds = self.add_local(
            Type::bool(),
            "$invariant_in_bounds",
            Some(span),
            LocalFlags::local(false),
        );
        self.emit(
            InstructionKind::Binary {
                dest: in_bounds,
                op: BinaryOp::Lt,
                operand_ty: Type::int(),
                lhs: Operand::Local(index),
                rhs: Operand::Const(ConstValue::Int(length as i64)),
            },
            span,
        );
        self.terminate(
            TerminatorKind::Branch {
                condition: Operand::Local(in_bounds),
                then_block: body_block,
                else_block: exit_block,
            },
            span,
        );
        self.set_current(body_block);
        let element = self.borrowed_temp(element_ty, span, "invariant_element");
        self.emit(
            InstructionKind::IndexLoad {
                dest: element,
                object: Operand::Local(array),
                index: Operand::Local(index),
                length,
            },
            span,
        );
        self.emit_value_invariants(element_ty, element, span)?;
        let next = self.add_local(
            Type::int(),
            "$invariant_next",
            Some(span),
            LocalFlags::local(false),
        );
        self.emit(
            InstructionKind::Binary {
                dest: next,
                op: BinaryOp::Add,
                operand_ty: Type::int(),
                lhs: Operand::Local(index),
                rhs: Operand::Const(ConstValue::Int(1)),
            },
            span,
        );
        self.emit(
            InstructionKind::Copy {
                dest: index,
                source: Operand::Local(next),
            },
            span,
        );
        self.terminate(
            TerminatorKind::Goto {
                target: condition_block,
            },
            span,
        );
        self.set_current(exit_block);
        Ok(())
    }

    fn finish(
        mut self,
        facts: &mut crate::SignatureFacts,
    ) -> Result<LoweredFunction, Box<Diagnostic>> {
        let return_void = self.return_type.is_void();
        let exit_entry = self.exit_entry;
        let exit_index = exit_entry.map(BlockId::index);

        // Route implicit void fallthrough through the shared exit block when
        // exit checks exist; non-void reachable fallthrough is unreachable.
        for index in 0..self.blocks.len() {
            if Some(index) == exit_index || self.blocks[index].terminator.is_some() {
                continue;
            }
            let kind = if return_void {
                match exit_entry {
                    Some(target) => TerminatorKind::Goto { target },
                    None => TerminatorKind::Return { value: None },
                }
            } else {
                TerminatorKind::Trap {
                    kind: TrapKind::Unreachable,
                }
            };
            let span = self.blocks[index].span;
            self.blocks[index].terminator = Some(Terminator { kind, span });
        }

        if let Some(entry) = exit_entry {
            self.set_current(entry);
            let ensures = std::mem::take(&mut self.ensures);
            for clause in &ensures {
                self.lower_ensures_clause(clause)?;
            }
            // Exit owner invariants run after `ensures` on every
            // normal return (including propagated `Err`, which shares
            // this exit block) — except in the destruction hook,
            // excluded by verified identity (P3.17).
            if !self.destruction_hook
                && let (Some(struct_symbol), Some(receiver)) =
                    (self.owner_struct, self.receiver_local)
            {
                self.emit_value_invariants(
                    Type::Struct(struct_symbol),
                    receiver,
                    self.blocks[0].span,
                )?;
            }
            // ADR-028: recheck `mut` parameters on normal exit before
            // copy-out returns them to the caller.
            let exit_param_checks = std::mem::take(&mut self.exit_param_checks);
            for local in exit_param_checks {
                let ty = self.locals[local.index()].ty;
                self.emit_value_invariants(ty, local, self.blocks[0].span)?;
            }
            // ADR-028: a method with owner invariants may have copied its
            // temporarily invalid receiver into a return value; check the
            // return value before handing it back.
            if self.check_return_invariant
                && let Some(result_local) = self.result_local
            {
                self.emit_value_invariants(self.return_type, result_local, self.blocks[0].span)?;
            }
            // `take` parameters are owned by the callee: drop any that
            // were not moved out, after postconditions/invariants have
            // had their look at the final state.
            let exit_span = self.blocks[0].span;
            self.emit_take_drops(exit_span);
            let return_value = if return_void {
                None
            } else {
                let Some(result_local) = self.result_local else {
                    return Err(
                        self.internal(self.blocks[0].span, "missing result local for exit checks")
                    );
                };
                Some(Operand::Local(result_local))
            };
            let span = self.blocks[0].span;
            self.terminate(
                TerminatorKind::Return {
                    value: return_value,
                },
                span,
            );
        }

        // Initialize all drop flags at function entry before any branch
        // can read them: `false` for owned locals, `true` for the
        // `mut`/`take` parameter flags whose slots arrive holding a
        // live value (see `add_local`).
        let flag_init_instructions: Vec<Instruction> = self
            .flag_inits
            .iter()
            .map(|(flag, initially_live)| Instruction {
                kind: InstructionKind::Const {
                    dest: *flag,
                    value: ConstValue::Bool(*initially_live),
                },
                span: self.blocks[0].span,
            })
            .collect();
        // The entry prologue shifts every entry-block instruction equally.
        for (block, index, _, _) in &mut self.foreign_sites {
            if *block == 0 {
                *index += flag_init_instructions.len();
            }
        }
        self.foreign_sites.sort_by_key(|site| (site.0, site.1));
        for (block, index, _) in &mut self.frame_releases {
            if *block == 0 {
                *index += flag_init_instructions.len();
            }
        }
        if !flag_init_instructions.is_empty() {
            let mut existing = std::mem::take(&mut self.blocks[0].instructions);
            let mut combined = flag_init_instructions;
            combined.append(&mut existing);
            self.blocks[0].instructions = combined;
        }

        let mut blocks = Vec::with_capacity(self.blocks.len());
        let mut lexical_mut_loops = Vec::new();
        for (block_index, open) in self.blocks.drain(..).enumerate() {
            let terminator = open.terminator.unwrap_or(Terminator {
                kind: TerminatorKind::Trap {
                    kind: TrapKind::Unreachable,
                },
                span: open.span,
            });
            if !open.lexical_mut_loops.is_empty() {
                lexical_mut_loops.push(BlockLexicalMutLoops {
                    block: block_index,
                    bindings: open.lexical_mut_loops,
                });
            }
            blocks.push(BasicBlock {
                instructions: open.instructions,
                terminator,
                span: open.span,
            });
        }
        facts.bind_foreign_sites(self.foreign_sites, self.frame_releases, &blocks);
        Ok(LoweredFunction {
            locals: self.locals,
            blocks,
            lexical_mut_loops,
        })
    }

    // A scratch cleanup has no Yom operand. Keep its lexical lifetime in
    // trusted lowering facts, inaccessible to code that can edit MIR locals.
    fn release_frames_since(&mut self, mark: usize) {
        let gap = self.blocks[self.current].instructions.len();
        for &(_, slot) in self.frame_scopes[mark..].iter().rev() {
            self.frame_releases.push((self.current, gap, slot));
        }
    }

    fn lower_block(&mut self, block: &HirBlock) -> Result<(), Box<Diagnostic>> {
        let mark = self.frame_scopes.len();
        self.scopes.push(Vec::new());
        for statement in &block.statements {
            self.ensure_open(statement.span);
            self.lower_statement(statement)?;
            if self.current_terminated() {
                self.pending_temps.clear();
            } else {
                self.emit_drop_temps(statement.span);
            }
        }
        if self.current_terminated() {
            self.scopes.pop();
        } else {
            let scope = self.scopes.pop().unwrap_or_default();
            self.emit_drop_list(&scope, block.span);
            if !self.scopes.is_empty() {
                self.release_frames_since(mark);
            }
        }
        self.frame_scopes.truncate(mark);
        Ok(())
    }

    fn lower_statement(&mut self, statement: &HirStmt) -> Result<(), Box<Diagnostic>> {
        match &statement.kind {
            HirStmtKind::Let {
                symbol,
                name,
                mutable,
                ty,
                value,
            } => {
                if self.symbols.contains_key(symbol) {
                    return Err(self.internal(
                        statement.span,
                        format!("duplicate local symbol for `{name}`"),
                    ));
                }
                if ty.is_error() || ty.is_void() {
                    return Err(self.internal(statement.span, format!("invalid local type `{ty}`")));
                }
                let local =
                    self.add_local(*ty, name, Some(statement.span), LocalFlags::local(*mutable));
                self.symbols.insert(*symbol, local);
                self.declarations.push((*symbol, local));
                if let Some(scope) = self.scopes.last_mut()
                    && needs_drop_type(*ty)
                {
                    scope.push(local);
                }
                match value {
                    Some(value) => self.initialize_local(local, *ty, value, statement.span)?,
                    None => {
                        // Uninitialized aggregate locals still own an empty
                        // zeroed block so field/element initialization and
                        // partial drops are well-defined. Enum locals are
                        // the exception (ADR-012): no placeholder value is
                        // allocated and the drop flag stays false until an
                        // assignment initializes the slot.
                        if matches!(ty, Type::Struct(_)) {
                            if let Type::Struct(struct_symbol) = ty {
                                self.emit(
                                    InstructionKind::StructAlloc {
                                        dest: local,
                                        struct_symbol: *struct_symbol,
                                    },
                                    statement.span,
                                );
                                self.set_flag(local, true, statement.span);
                            }
                        } else if let Type::Array { element, length } = ty {
                            if *length > MAX_ARRAY_LENGTH {
                                return Err(self.internal(
                                    statement.span,
                                    "array length exceeds the Phase 2 compiler limit",
                                ));
                            }
                            self.emit(
                                InstructionKind::ArrayAlloc {
                                    dest: local,
                                    element: *element,
                                    length: *length,
                                },
                                statement.span,
                            );
                            self.set_flag(local, true, statement.span);
                        }
                    }
                }
            }
            HirStmtKind::Assign {
                target,
                target_ty,
                op,
                value,
            } => self.lower_assignment(target, *target_ty, *op, value, statement.span)?,
            HirStmtKind::Expr(expr) => {
                let _ = self.lower_expr(expr)?;
            }
            HirStmtKind::Return { value } => self.lower_return(value.as_ref(), statement.span)?,
            HirStmtKind::Assert { condition } => {
                let Some(condition) = self.lower_expr(condition)? else {
                    return Err(self.internal(statement.span, "void assert condition"));
                };
                self.emit_drop_temps(statement.span);
                let ok_block = self.new_block(statement.span);
                let fail_block = self.new_block(statement.span);
                self.terminate(
                    TerminatorKind::Branch {
                        condition,
                        then_block: ok_block,
                        else_block: fail_block,
                    },
                    statement.span,
                );
                self.set_current(fail_block);
                self.terminate(
                    TerminatorKind::Trap {
                        kind: TrapKind::AssertionFailed,
                    },
                    statement.span,
                );
                self.set_current(ok_block);
            }
            HirStmtKind::If {
                condition,
                then_block,
                else_block,
            } => {
                let Some(condition) = self.lower_expr(condition)? else {
                    return Err(self.internal(statement.span, "void if condition"));
                };
                self.emit_drop_temps(statement.span);
                let then_id = self.new_block(statement.span);
                let else_id = self.new_block(statement.span);
                let join_id = self.new_block(statement.span);
                self.terminate(
                    TerminatorKind::Branch {
                        condition,
                        then_block: then_id,
                        else_block: else_id,
                    },
                    statement.span,
                );
                self.set_current(then_id);
                self.lower_block(then_block)?;
                if !self.current_terminated() {
                    self.terminate(TerminatorKind::Goto { target: join_id }, statement.span);
                }
                self.set_current(else_id);
                if let Some(else_block) = else_block {
                    self.lower_block(else_block)?;
                }
                if !self.current_terminated() {
                    self.terminate(TerminatorKind::Goto { target: join_id }, statement.span);
                }
                self.set_current(join_id);
            }
            HirStmtKind::While {
                condition,
                invariants,
                body,
            } => {
                self.ensure_open(statement.span);
                self.emit_loop_invariants(invariants, statement.span)?;
                let cond_id = self.new_block(statement.span);
                let body_id = self.new_block(statement.span);
                let back_check_id = self.new_block(statement.span);
                let exit_check_id = self.new_block(statement.span);
                let exit_id = self.new_block(statement.span);
                self.terminate(TerminatorKind::Goto { target: cond_id }, statement.span);
                self.set_current(cond_id);
                let condition_mark = self.frame_scopes.len();
                let Some(condition) = self.lower_expr(condition)? else {
                    return Err(self.internal(statement.span, "void while condition"));
                };
                self.emit_drop_temps(statement.span);
                self.release_frames_since(condition_mark);
                self.frame_scopes.truncate(condition_mark);
                self.terminate(
                    TerminatorKind::Branch {
                        condition,
                        then_block: body_id,
                        else_block: exit_check_id,
                    },
                    statement.span,
                );
                self.set_current(body_id);
                let scope_depth = self.scopes.len();
                self.loops.push(LoopTargets {
                    break_block: exit_check_id,
                    continue_block: back_check_id,
                    scope_depth,
                });
                self.lower_block(body)?;
                self.loops.pop();
                if !self.current_terminated() {
                    self.terminate(
                        TerminatorKind::Goto {
                            target: back_check_id,
                        },
                        statement.span,
                    );
                }
                self.set_current(back_check_id);
                self.emit_loop_invariants(invariants, statement.span)?;
                self.terminate(TerminatorKind::Goto { target: cond_id }, statement.span);
                self.set_current(exit_check_id);
                self.emit_loop_invariants(invariants, statement.span)?;
                self.terminate(TerminatorKind::Goto { target: exit_id }, statement.span);
                self.set_current(exit_id);
            }
            HirStmtKind::With {
                symbol,
                name,
                ty,
                value,
                body,
            } => {
                // A scoped resource block (P3.12, ADR-023) is an
                // ordinary lexical block whose first local is the
                // specially checked scoped owner: the initializer
                // evaluates (and its temporaries finish) before the
                // first suite statement, the suite runs in its own
                // nested scope, and on fallthrough the suite locals
                // drop in reverse order before the scoped owner —
                // exactly the drop order `lower_block` produces for
                // nested blocks. Returns, propagated errors, break
                // and continue inside the suite drop every live
                // scope in reverse order through the shared exit
                // paths (`lower_return`, the `?` Err edge, and the
                // loop-control drop), so the owner is released
                // exactly once (guarded by its drop flag) and an
                // inner loop control never closes an enclosing
                // owner. An initializer `?` exits before the owner
                // is initialized: its drop flag is still false, so
                // the guarded drop on that edge is a no-op and no
                // hook runs on the absent owner. No new instruction
                // or ABI: whole-owner transfer was rejected before
                // lowering, so the local lowers like any mutable
                // initialized local.
                if self.symbols.contains_key(symbol) {
                    return Err(self.internal(
                        statement.span,
                        format!("duplicate local symbol for `{name}`"),
                    ));
                }
                if ty.is_error() || ty.is_void() {
                    return Err(self.internal(statement.span, format!("invalid local type `{ty}`")));
                }
                let local =
                    self.add_local(*ty, name, Some(statement.span), LocalFlags::local(true));
                self.symbols.insert(*symbol, local);
                self.declarations.push((*symbol, local));
                self.scopes.push(Vec::new());
                if needs_drop_type(*ty)
                    && let Some(scope) = self.scopes.last_mut()
                {
                    scope.push(local);
                }
                self.initialize_local(local, *ty, value, statement.span)?;
                if !self.current_terminated() {
                    self.emit_drop_temps(statement.span);
                }
                self.lower_block(body)?;
                if self.current_terminated() {
                    self.scopes.pop();
                } else {
                    let scope = self.scopes.pop().unwrap_or_default();
                    self.emit_drop_list(&scope, statement.span);
                }
            }
            HirStmtKind::For {
                symbol,
                name,
                binding_type,
                binding_mutable,
                access,
                source,
                invariants,
                body,
            } => self.lower_for(
                *symbol,
                name,
                *binding_type,
                *binding_mutable,
                *access,
                source,
                invariants,
                body,
                statement.span,
            )?,
            HirStmtKind::Match { scrutinee, arms } => {
                self.lower_match(scrutinee, arms, statement.span)?;
            }
            HirStmtKind::Break => {
                let Some(target) = self.loops.last().copied() else {
                    return Err(self.internal(statement.span, "`break` outside loop in HIR"));
                };
                self.emit_drop_temps(statement.span);
                self.emit_drop_scopes_down_to(target.scope_depth, statement.span);
                self.terminate(
                    TerminatorKind::Goto {
                        target: target.break_block,
                    },
                    statement.span,
                );
            }
            HirStmtKind::Continue => {
                let Some(target) = self.loops.last().copied() else {
                    return Err(self.internal(statement.span, "`continue` outside loop in HIR"));
                };
                self.emit_drop_temps(statement.span);
                self.emit_drop_scopes_down_to(target.scope_depth, statement.span);
                self.terminate(
                    TerminatorKind::Goto {
                        target: target.continue_block,
                    },
                    statement.span,
                );
            }
        }
        Ok(())
    }

    fn initialize_local(
        &mut self,
        local: LocalId,
        ty: Type,
        value: &HirExpr,
        span: SourceSpan,
    ) -> Result<(), Box<Diagnostic>> {
        if needs_drop_type(ty) {
            if self.is_copy_type(ty) {
                let Some(operand) = self.lower_expr(value)? else {
                    return Err(self.internal(span, "void expression in binding initializer"));
                };
                self.emit(
                    InstructionKind::Copy {
                        dest: local,
                        source: operand,
                    },
                    span,
                );
                self.set_flag(local, true, span);
            } else {
                let source = self.lower_owned(value, ty)?;
                self.emit_move(local, source, span);
            }
        } else {
            let Some(operand) = self.lower_expr(value)? else {
                return Err(self.internal(span, "void expression in binding initializer"));
            };
            self.emit(
                InstructionKind::Copy {
                    dest: local,
                    source: operand,
                },
                span,
            );
        }
        Ok(())
    }

    /// The dispatch shell survives statement cleanup until the selected
    /// edge unpacks it. Other pending temporaries belong to the caller.
    fn dispatch_shell(
        &mut self,
        expr: &HirExpr,
        ty: Type,
        span: SourceSpan,
        label: &str,
    ) -> Result<LocalId, Box<Diagnostic>> {
        let shell = self.temp_local(ty, span, label);
        if self.needs_owned_copy(expr) {
            let Some(source) = self.lower_expr(expr)? else {
                return Err(self.internal(span, "void enum dispatch operand"));
            };
            self.emit(
                InstructionKind::Copy {
                    dest: shell,
                    source,
                },
                span,
            );
            self.set_flag(shell, true, span);
        } else {
            let source = self.lower_owned(expr, ty)?;
            self.emit_move(shell, source, span);
        }
        if let Some(position) = self.pending_temps.iter().position(|temp| *temp == shell) {
            self.pending_temps.remove(position);
        }
        Ok(shell)
    }

    /// Lowers a `match` statement (P3.07, ADR-013): the scrutinee is
    /// evaluated exactly once into a fresh shell temporary. Move
    /// fresh enum temporaries and non-Copy owners; copy other Copy
    /// values to preserve reuse. An `EnumDispatch` terminator
    /// then branches per variant; each arm first atomically unpacks
    /// the whole shell into its immutable binding locals (retiring
    /// the shell and clearing its drop flag) and then runs its body
    /// in a scope holding those bindings, so early returns, breaks
    /// and continues drop the bindings through the usual scope
    /// machinery while the retired shell is never dropped again.
    fn lower_match(
        &mut self,
        scrutinee: &HirExpr,
        arms: &[HirMatchArm],
        span: SourceSpan,
    ) -> Result<(), Box<Diagnostic>> {
        self.ensure_open(span);
        let Type::Enum(enum_symbol) = scrutinee.ty else {
            return Err(self.internal(span, "match scrutinee is not an enum in HIR"));
        };
        let shell = self.dispatch_shell(scrutinee, scrutinee.ty, span, "$match_shell")?;
        self.emit_drop_temps(span);
        let join_id = self.new_block(span);
        let mut edges = Vec::with_capacity(arms.len());
        let mut arm_blocks = Vec::with_capacity(arms.len());
        for arm in arms {
            let block = self.new_block(arm.span);
            arm_blocks.push(block);
            edges.push(EnumEdge {
                variant_index: arm.variant_index,
                target: block,
            });
        }
        self.terminate(
            TerminatorKind::EnumDispatch {
                object: Operand::Local(shell),
                enum_symbol,
                edges,
            },
            span,
        );
        for (arm, block) in arms.iter().zip(arm_blocks.iter()) {
            self.set_current(*block);
            let mut binding_locals = Vec::with_capacity(arm.bindings.len());
            let mut dests = Vec::with_capacity(arm.bindings.len());
            for binding in &arm.bindings {
                if self.symbols.contains_key(&binding.symbol) {
                    return Err(self.internal(
                        binding.span,
                        format!("duplicate local symbol for `{}`", binding.name),
                    ));
                }
                if binding.ty.is_error() || binding.ty.is_void() {
                    return Err(self.internal(
                        binding.span,
                        format!("invalid match binding type `{}`", binding.ty),
                    ));
                }
                let local = self.add_local(
                    binding.ty,
                    &binding.name,
                    Some(binding.span),
                    LocalFlags::local(false),
                );
                self.symbols.insert(binding.symbol, local);
                self.declarations.push((binding.symbol, local));
                dests.push(local);
                if needs_drop_type(binding.ty) {
                    binding_locals.push(local);
                }
            }
            self.scopes.push(binding_locals);
            self.emit(
                InstructionKind::EnumUnpack {
                    object: shell,
                    enum_symbol: arm.enum_symbol,
                    variant_index: arm.variant_index,
                    dests,
                },
                arm.pattern_span,
            );
            self.consume_local(shell, arm.pattern_span);
            for binding in &arm.bindings {
                if needs_drop_type(binding.ty)
                    && let Some(local) = self.symbols.get(&binding.symbol).copied()
                {
                    self.set_flag(local, true, arm.pattern_span);
                }
            }
            for statement in &arm.body.statements {
                self.ensure_open(statement.span);
                self.lower_statement(statement)?;
                if self.current_terminated() {
                    self.pending_temps.clear();
                } else {
                    self.emit_drop_temps(statement.span);
                }
            }
            if self.current_terminated() {
                self.scopes.pop();
            } else {
                let scope = self.scopes.pop().unwrap_or_default();
                self.emit_drop_list(&scope, arm.body.span);
                if !self.current_terminated() {
                    self.terminate(TerminatorKind::Goto { target: join_id }, span);
                }
            }
        }
        self.set_current(join_id);
        Ok(())
    }

    /// Lowers postfix Result propagation `operand?` (P3.10, ADR-018).
    ///
    /// The operand is evaluated exactly once into a fresh shell
    /// temporary using the same transfer rule as `match`, then an
    /// `EnumDispatch` branches on the stored tag. The `Ok` edge
    /// unpacks the success payload into a fresh local and resumes the
    /// enclosing expression on the continuation block — which is the
    /// only edge that can reach any later operand, initializer,
    /// argument or store. The `Err` edge unpacks the error payload,
    /// builds the enclosing specialization's `Err` value around it,
    /// drops the still-pending expression temporaries captured at the
    /// dispatch (earlier call results, partially built aggregates —
    /// their zeroed unstored slots are skipped by the runtime drop
    /// descriptors) and every live scope/callee-owned local, and then
    /// takes the ordinary shared normal-return path: move into the
    /// `result` local and jump to the exit block when postconditions
    /// or owner invariants exist (so `ensures` runs exactly once), or
    /// `Return` directly (after dropping `take` parameters) otherwise.
    /// The transferred payload is stored into the return value and its
    /// source flag retired, so it is never dropped on this path.
    fn lower_propagate(&mut self, expr: &HirExpr) -> Result<Option<Operand>, Box<Diagnostic>> {
        let HirExprKind::Propagate {
            operand,
            operand_enum,
            ok_variant,
            err_variant,
            return_enum,
            return_err_variant,
        } = &expr.kind
        else {
            return Err(self.internal(expr.span, "expected a propagation expression"));
        };
        let (operand_enum, ok_variant, err_variant, return_enum, return_err_variant) = (
            *operand_enum,
            *ok_variant,
            *err_variant,
            *return_enum,
            *return_err_variant,
        );
        let success_ty = expr.ty;
        let span = expr.span;
        self.ensure_open(span);
        if self.exit_entry.is_some() && self.result_local.is_none() {
            return Err(self.internal(
                span,
                "propagation in a non-void function with exit checks but no result local",
            ));
        }
        let operand_ty = Type::Enum(operand_enum);
        let return_ty = Type::Enum(return_enum);
        let err_ty = self.enum_payload_type(operand_enum, err_variant, 0, span)?;
        let shell = self.dispatch_shell(operand, operand_ty, span, "$try_shell")?;
        // Temporaries live at the dispatch on the Err edge: everything
        // the enclosing expression produced before this `?` (including
        // temporaries from evaluating the operand itself) and has not
        // yet consumed. The Ok continuation keeps the same Rust-side
        // list untouched; the Err block drops its snapshot copy only.
        let err_temps = self.pending_temps.clone();
        let success_dest = if success_ty.is_void() {
            None
        } else {
            Some(self.add_local(success_ty, "$try_ok", Some(span), LocalFlags::local(false)))
        };
        let err_dest = self.add_local(err_ty, "$try_err", Some(span), LocalFlags::local(false));
        let ok_block = self.new_block(span);
        let err_block = self.new_block(span);
        self.terminate(
            TerminatorKind::EnumDispatch {
                object: Operand::Local(shell),
                enum_symbol: operand_enum,
                edges: vec![
                    EnumEdge {
                        variant_index: ok_variant,
                        target: ok_block,
                    },
                    EnumEdge {
                        variant_index: err_variant,
                        target: err_block,
                    },
                ],
            },
            span,
        );

        // Err edge: transfer the payload into the enclosing return
        // value, clean up, and take the shared normal-return path.
        self.set_current(err_block);
        self.emit(
            InstructionKind::EnumUnpack {
                object: shell,
                enum_symbol: operand_enum,
                variant_index: err_variant,
                dests: vec![err_dest],
            },
            span,
        );
        self.consume_local(shell, span);
        if needs_drop_type(err_ty) {
            self.set_flag(err_dest, true, span);
        }
        let return_dest = self.temp_local(return_ty, span, "$try_return");
        self.emit(
            InstructionKind::EnumAlloc {
                dest: return_dest,
                enum_symbol: return_enum,
                variant_index: return_err_variant,
            },
            span,
        );
        self.set_flag(return_dest, true, span);
        self.emit_value_invariants(err_ty, err_dest, span)?;
        self.emit(
            InstructionKind::EnumFieldStore {
                object: return_dest,
                enum_symbol: return_enum,
                variant_index: return_err_variant,
                field_index: 0,
                value: Operand::Local(err_dest),
            },
            span,
        );
        if needs_drop_type(err_ty) {
            self.consume_local(err_dest, span);
        }
        if let (Some(exit), Some(result_local)) = (self.exit_entry, self.result_local) {
            self.emit_move(result_local, return_dest, span);
            self.emit_drop_list(&err_temps, span);
            self.emit_drop_scopes_down_to(0, span);
            self.terminate(TerminatorKind::Goto { target: exit }, span);
        } else {
            self.consume_local(return_dest, span);
            self.emit_drop_list(&err_temps, span);
            self.emit_drop_scopes_down_to(0, span);
            self.emit_take_drops(span);
            self.terminate(
                TerminatorKind::Return {
                    value: Some(Operand::Local(return_dest)),
                },
                span,
            );
        }
        // The return temporary is owned by the Err edge alone (moved
        // into the result local or returned directly); it must not
        // stay on the Ok continuation's pending-temporary list.
        if let Some(position) = self
            .pending_temps
            .iter()
            .position(|temp| *temp == return_dest)
        {
            self.pending_temps.remove(position);
        }

        // Ok edge: unpack the success payload and resume here. The
        // payload local joins the pending temporaries so a discarded
        // `operand?;` success drops at the statement boundary exactly
        // like any other temporary; consuming positions retire its
        // flag as usual.
        self.set_current(ok_block);
        let ok_dests = match success_dest {
            Some(dest) => vec![dest],
            None => Vec::new(),
        };
        self.emit(
            InstructionKind::EnumUnpack {
                object: shell,
                enum_symbol: operand_enum,
                variant_index: ok_variant,
                dests: ok_dests,
            },
            span,
        );
        self.consume_local(shell, span);
        match success_dest {
            Some(dest) => {
                if needs_drop_type(success_ty) {
                    self.set_flag(dest, true, span);
                    self.pending_temps.push(dest);
                }
                Ok(Some(Operand::Local(dest)))
            }
            None => Ok(None),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_for(
        &mut self,
        symbol: SymbolId,
        name: &str,
        binding_type: Type,
        binding_mutable: bool,
        access: HirForAccess,
        source: &HirForSource,
        invariants: &[HirInvariant],
        body: &HirBlock,
        span: SourceSpan,
    ) -> Result<(), Box<Diagnostic>> {
        if self.symbols.contains_key(&symbol) {
            return Err(self.internal(span, format!("duplicate local symbol for `{name}`")));
        }
        if binding_type.is_error() || binding_type.is_void() {
            return Err(self.internal(span, format!("invalid loop binding type `{binding_type}`")));
        }
        self.ensure_open(span);
        match source {
            HirForSource::Range { ty, start, end } => {
                let Some(start_operand) = self.lower_expr(start)? else {
                    return Err(self.internal(span, "void range start"));
                };
                let Some(end_operand) = self.lower_expr(end)? else {
                    return Err(self.internal(span, "void range end"));
                };
                let cursor =
                    self.add_local(*ty, "$for_cursor", Some(span), LocalFlags::local(true));
                self.emit(
                    InstructionKind::Copy {
                        dest: cursor,
                        source: start_operand,
                    },
                    span,
                );
                let end_local =
                    self.add_local(*ty, "$for_end", Some(span), LocalFlags::local(false));
                self.emit(
                    InstructionKind::Copy {
                        dest: end_local,
                        source: end_operand,
                    },
                    span,
                );
                let binding = self.add_local(*ty, name, Some(span), LocalFlags::local(false));
                self.emit_drop_temps(span);
                self.symbols.insert(symbol, binding);
                let head = self.new_block(span);
                let body_block = self.new_block(span);
                let back_check = self.new_block(span);
                let exit_check = self.new_block(span);
                let exit = self.new_block(span);
                self.emit_loop_invariants(invariants, span)?;
                self.terminate(TerminatorKind::Goto { target: head }, span);
                self.set_current(head);
                let condition = self.add_local(
                    Type::bool(),
                    "$for_cond",
                    Some(span),
                    LocalFlags::local(false),
                );
                self.emit(
                    InstructionKind::Binary {
                        dest: condition,
                        op: BinaryOp::Lt,
                        operand_ty: *ty,
                        lhs: Operand::Local(cursor),
                        rhs: Operand::Local(end_local),
                    },
                    span,
                );
                self.terminate(
                    TerminatorKind::Branch {
                        condition: Operand::Local(condition),
                        then_block: body_block,
                        else_block: exit_check,
                    },
                    span,
                );
                self.set_current(body_block);
                self.emit(
                    InstructionKind::Copy {
                        dest: binding,
                        source: Operand::Local(cursor),
                    },
                    span,
                );
                let scope_depth = self.scopes.len();
                self.loops.push(LoopTargets {
                    break_block: exit_check,
                    continue_block: back_check,
                    scope_depth,
                });
                self.lower_block(body)?;
                self.loops.pop();
                if !self.current_terminated() {
                    self.terminate(TerminatorKind::Goto { target: back_check }, span);
                }
                self.set_current(back_check);
                let step = match ty.as_primitive() {
                    Some(primitive) if primitive.is_unsigned_integer() => ConstValue::Uint(1),
                    _ => ConstValue::Int(1),
                };
                self.emit(
                    InstructionKind::Binary {
                        dest: cursor,
                        op: BinaryOp::Add,
                        operand_ty: *ty,
                        lhs: Operand::Local(cursor),
                        rhs: Operand::Const(step),
                    },
                    span,
                );
                self.emit_loop_invariants(invariants, span)?;
                self.terminate(TerminatorKind::Goto { target: head }, span);
                self.set_current(exit_check);
                self.emit_loop_invariants(invariants, span)?;
                self.terminate(TerminatorKind::Goto { target: exit }, span);
                self.set_current(exit);
                self.symbols.remove(&symbol);
                Ok(())
            }
            HirForSource::Array { length, value } => {
                let iter_source = IterSourceKind::Array { length: *length };
                self.lower_collection_for(
                    symbol,
                    name,
                    binding_type,
                    binding_mutable,
                    access,
                    value,
                    iter_source,
                    invariants,
                    body,
                    span,
                )
            }
            HirForSource::List { value } => self.lower_collection_for(
                symbol,
                name,
                binding_type,
                binding_mutable,
                access,
                value,
                IterSourceKind::List,
                invariants,
                body,
                span,
            ),
            HirForSource::MapKeys { value } => self.lower_collection_for(
                symbol,
                name,
                binding_type,
                binding_mutable,
                access,
                value,
                IterSourceKind::MapKeys,
                invariants,
                body,
                span,
            ),
            HirForSource::Set { value } => self.lower_collection_for(
                symbol,
                name,
                binding_type,
                binding_mutable,
                access,
                value,
                IterSourceKind::Set,
                invariants,
                body,
                span,
            ),
            HirForSource::Iterator {
                item,
                next_method,
                option_type,
                value,
            } => self.lower_iterator_for(
                symbol,
                name,
                *item,
                binding_mutable,
                *next_method,
                *option_type,
                value,
                invariants,
                body,
                span,
            ),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_for_iteration_body(
        &mut self,
        symbol: SymbolId,
        name: &str,
        binding_local: LocalId,
        binding_type: Type,
        access: HirForAccess,
        body: &HirBlock,
        back_check: BlockId,
        break_target: BlockId,
        span: SourceSpan,
    ) -> Result<(), Box<Diagnostic>> {
        if access == HirForAccess::Owned && needs_drop_type(binding_type) {
            self.scopes.push(vec![binding_local]);
        }
        let outer_scope_depth = self.scopes.len()
            - usize::from(access == HirForAccess::Owned && needs_drop_type(binding_type));
        if self.symbols.insert(symbol, binding_local).is_some() {
            return Err(self.internal(span, format!("duplicate local symbol for `{name}`")));
        }
        self.declarations.push((symbol, binding_local));
        let scope_depth = outer_scope_depth;
        self.loops.push(LoopTargets {
            break_block: break_target,
            continue_block: back_check,
            scope_depth,
        });
        let lowered = self.lower_block(body);
        self.loops.pop();
        self.symbols.remove(&symbol);
        if self.scopes.len() > outer_scope_depth {
            if self.current_terminated() {
                self.scopes.pop();
            } else {
                let scope = self.scopes.pop().unwrap_or_default();
                self.emit_drop_list(&scope, span);
            }
        }
        lowered
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_collection_for(
        &mut self,
        symbol: SymbolId,
        name: &str,
        binding_type: Type,
        binding_mutable: bool,
        access: HirForAccess,
        value: &HirExpr,
        iter_source: IterSourceKind,
        invariants: &[HirInvariant],
        body: &HirBlock,
        span: SourceSpan,
    ) -> Result<(), Box<Diagnostic>> {
        let mode = match access {
            HirForAccess::Read => IterMode::Read,
            HirForAccess::Mut => IterMode::Mut,
            HirForAccess::Owned => IterMode::Take,
        };
        let Some(value_operand) = self.lower_expr(value)? else {
            return Err(self.internal(span, "void for source"));
        };
        let (root, hidden_owner) = if access == HirForAccess::Owned {
            let Operand::Local(source_local) = value_operand else {
                return Err(self.internal(span, "owned for source is not a local"));
            };
            let owner =
                self.add_local(value.ty, "$for_owner", Some(span), LocalFlags::local(false));
            self.emit_move(owner, source_local, span);
            if let Some(scope) = self.scopes.last_mut() {
                scope.push(owner);
            }
            (owner, Some(owner))
        } else {
            let Operand::Local(root) = value_operand else {
                return Err(self.internal(span, "borrowed for source is not a local"));
            };
            (root, None)
        };
        self.emit_drop_temps(span);
        let binding_local = if access == HirForAccess::Owned {
            self.add_local(
                binding_type,
                name,
                Some(span),
                LocalFlags::local(binding_mutable),
            )
        } else {
            self.add_local(
                binding_type,
                name,
                Some(span),
                LocalFlags {
                    mutable: binding_mutable && access == HirForAccess::Mut,
                    is_param: false,
                    is_borrowed: true,
                    param_mode: ParamMode::Read,
                },
            )
        };
        let cursor = self.add_local(
            Type::int(),
            "$for_cursor",
            Some(span),
            LocalFlags::local(true),
        );
        self.emit(
            InstructionKind::Const {
                dest: cursor,
                value: ConstValue::Int(0),
            },
            span,
        );
        let slot = self.add_local(
            Type::int(),
            "$for_slot",
            Some(span),
            LocalFlags::local(true),
        );
        self.emit(
            InstructionKind::Const {
                dest: slot,
                value: ConstValue::Int(0),
            },
            span,
        );
        let found = self.add_local(
            Type::bool(),
            "$for_found",
            Some(span),
            LocalFlags::local(false),
        );
        self.emit(
            InstructionKind::Const {
                dest: found,
                value: ConstValue::Bool(false),
            },
            span,
        );
        let head = self.new_block(span);
        let body_entry = self.new_block(span);
        let back_check = self.new_block(span);
        let exit_cleanup = self.new_block(span);
        let exit_check = self.new_block(span);
        let exit = self.new_block(span);
        self.emit_loop_invariants(invariants, span)?;
        self.terminate(TerminatorKind::Goto { target: head }, span);
        self.set_current(head);
        self.emit(
            InstructionKind::IterNext {
                dest: binding_local,
                root,
                cursor,
                slot,
                found,
                source: iter_source,
                mode,
            },
            span,
        );
        self.terminate(
            TerminatorKind::Branch {
                condition: Operand::Local(found),
                then_block: body_entry,
                else_block: exit_cleanup,
            },
            span,
        );
        self.set_current(body_entry);
        if access == HirForAccess::Owned && needs_drop_type(binding_type) {
            self.set_flag(binding_local, true, span);
        }
        if access == HirForAccess::Mut {
            self.mut_loop_bindings.insert(
                binding_local,
                MutLoopBinding {
                    root,
                    slot,
                    source: iter_source,
                },
            );
        }
        let body_result = self.lower_for_iteration_body(
            symbol,
            name,
            binding_local,
            binding_type,
            access,
            body,
            back_check,
            exit_cleanup,
            span,
        );
        if access == HirForAccess::Mut {
            self.mut_loop_bindings.remove(&binding_local);
        }
        body_result?;
        if !self.current_terminated() {
            self.terminate(TerminatorKind::Goto { target: back_check }, span);
        }
        self.set_current(back_check);
        self.emit_loop_invariants(invariants, span)?;
        self.terminate(TerminatorKind::Goto { target: head }, span);
        self.set_current(exit_cleanup);
        if let Some(owner) = hidden_owner {
            self.emit_conditional_drop(owner, span);
        }
        self.terminate(TerminatorKind::Goto { target: exit_check }, span);
        self.set_current(exit_check);
        self.emit_loop_invariants(invariants, span)?;
        self.terminate(TerminatorKind::Goto { target: exit }, span);
        self.set_current(exit);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn lower_iterator_for(
        &mut self,
        symbol: SymbolId,
        name: &str,
        item: Type,
        binding_mutable: bool,
        next_method: SymbolId,
        option_type: Type,
        value: &HirExpr,
        invariants: &[HirInvariant],
        body: &HirBlock,
        span: SourceSpan,
    ) -> Result<(), Box<Diagnostic>> {
        let Some(value_operand) = self.lower_expr(value)? else {
            return Err(self.internal(span, "void iterator for source"));
        };
        let Operand::Local(source_local) = value_operand else {
            return Err(self.internal(span, "iterator for source is not a local"));
        };
        let iterator = self.add_local(
            value.ty,
            "$for_iterator",
            Some(span),
            LocalFlags::local(true),
        );
        self.emit_move(iterator, source_local, span);
        if let Some(scope) = self.scopes.last_mut() {
            scope.push(iterator);
        }
        self.emit_drop_temps(span);
        let binding_local =
            self.add_local(item, name, Some(span), LocalFlags::local(binding_mutable));
        let Type::Enum(option_enum) = option_type else {
            return Err(self.internal(span, "iterator Option shell is not an enum"));
        };
        let Some(enumeration) = self
            .module
            .enums
            .iter()
            .find(|enumeration| enumeration.symbol == option_enum)
        else {
            return Err(self.internal(span, "missing iterator Option enum metadata"));
        };
        let none_variant = enumeration
            .variants
            .iter()
            .position(|variant| variant.name == "None")
            .ok_or_else(|| self.internal(span, "iterator Option has no None variant"))?;
        let some_variant = enumeration
            .variants
            .iter()
            .position(|variant| variant.name == "Some")
            .ok_or_else(|| self.internal(span, "iterator Option has no Some variant"))?;
        let head = self.new_block(span);
        let some_block = self.new_block(span);
        let none_block = self.new_block(span);
        let back_check = self.new_block(span);
        let exit_cleanup = self.new_block(span);
        let exit_check = self.new_block(span);
        let exit = self.new_block(span);
        self.emit_loop_invariants(invariants, span)?;
        self.terminate(TerminatorKind::Goto { target: head }, span);
        self.set_current(head);
        let option_local = self.add_local(
            option_type,
            "$for_next",
            Some(span),
            LocalFlags::local(false),
        );
        self.emit(
            InstructionKind::BorrowMut {
                arg_index: 0,
                local: iterator,
            },
            span,
        );
        self.emit(
            InstructionKind::Call {
                dest: Some(option_local),
                target: CallTarget::Function(next_method),
                args: vec![Operand::Local(iterator)],
            },
            span,
        );
        self.emit(
            InstructionKind::EndBorrow {
                arg_index: 0,
                local: iterator,
            },
            span,
        );
        if needs_drop_type(option_type) {
            self.set_flag(option_local, true, span);
        }
        self.terminate(
            TerminatorKind::EnumDispatch {
                object: Operand::Local(option_local),
                enum_symbol: option_enum,
                edges: vec![
                    EnumEdge {
                        variant_index: none_variant,
                        target: none_block,
                    },
                    EnumEdge {
                        variant_index: some_variant,
                        target: some_block,
                    },
                ],
            },
            span,
        );
        self.set_current(some_block);
        self.emit(
            InstructionKind::EnumUnpack {
                object: option_local,
                enum_symbol: option_enum,
                variant_index: some_variant,
                dests: vec![binding_local],
            },
            span,
        );
        self.consume_local(option_local, span);
        if needs_drop_type(item) {
            self.set_flag(binding_local, true, span);
        }
        let body_result = self.lower_for_iteration_body(
            symbol,
            name,
            binding_local,
            item,
            HirForAccess::Owned,
            body,
            back_check,
            exit_cleanup,
            span,
        );
        body_result?;
        if !self.current_terminated() {
            self.terminate(TerminatorKind::Goto { target: back_check }, span);
        }
        self.set_current(none_block);
        self.emit(
            InstructionKind::EnumUnpack {
                object: option_local,
                enum_symbol: option_enum,
                variant_index: none_variant,
                dests: Vec::new(),
            },
            span,
        );
        self.consume_local(option_local, span);
        self.terminate(
            TerminatorKind::Goto {
                target: exit_cleanup,
            },
            span,
        );
        self.set_current(back_check);
        self.emit_loop_invariants(invariants, span)?;
        self.terminate(TerminatorKind::Goto { target: head }, span);
        self.set_current(exit_cleanup);
        self.emit_conditional_drop(iterator, span);
        self.terminate(TerminatorKind::Goto { target: exit_check }, span);
        self.set_current(exit_check);
        self.emit_loop_invariants(invariants, span)?;
        self.terminate(TerminatorKind::Goto { target: exit }, span);
        self.set_current(exit);
        Ok(())
    }

    fn lower_assignment(
        &mut self,
        target: &HirLValue,
        target_ty: Type,
        op: AssignOp,
        value: &HirExpr,
        span: SourceSpan,
    ) -> Result<(), Box<Diagnostic>> {
        match target {
            HirLValue::Local(symbol) => {
                let local = self.lookup_symbol(*symbol, span)?;
                if op != AssignOp::Assign {
                    // Snapshot the old scalar value before evaluating
                    // the RHS, which may mutate this binding through a
                    // nested `mut` call (review B2).
                    let lhs = if is_scalar_copy_type(target_ty) {
                        let old = self.temp_local(target_ty, span, "assign_old");
                        self.emit(
                            InstructionKind::Copy {
                                dest: old,
                                source: Operand::Local(local),
                            },
                            span,
                        );
                        Operand::Local(old)
                    } else {
                        Operand::Local(local)
                    };
                    let Some(rhs) = self.lower_expr(value)? else {
                        return Err(self.internal(span, "void expression in assignment"));
                    };
                    let binary_op = if op == AssignOp::AddAssign {
                        BinaryOp::Add
                    } else {
                        BinaryOp::Sub
                    };
                    let temp = self.temp_local(target_ty, span, "assign_tmp");
                    self.emit(
                        InstructionKind::Binary {
                            dest: temp,
                            op: binary_op,
                            operand_ty: target_ty,
                            lhs,
                            rhs,
                        },
                        span,
                    );
                    if needs_drop_type(target_ty) {
                        self.set_flag(temp, true, span);
                        if self.drop_flags.contains_key(&local) {
                            self.emit_conditional_drop(local, span);
                        }
                        self.emit_move(local, temp, span);
                    } else {
                        self.emit(
                            InstructionKind::Copy {
                                dest: local,
                                source: Operand::Local(temp),
                            },
                            span,
                        );
                    }
                    self.emit_mut_loop_writeback(local, span);
                    return Ok(());
                }
                if needs_drop_type(target_ty) {
                    if self.is_copy_type(target_ty) {
                        let Some(rhs) = self.lower_expr(value)? else {
                            return Err(self.internal(span, "void expression in assignment"));
                        };
                        let temp = self.temp_local(target_ty, span, "assign_copy");
                        self.emit(
                            InstructionKind::Copy {
                                dest: temp,
                                source: rhs,
                            },
                            span,
                        );
                        self.set_flag(temp, true, span);
                        if self.drop_flags.contains_key(&local) {
                            self.emit_conditional_drop(local, span);
                        }
                        self.emit_move(local, temp, span);
                    } else {
                        let source = self.lower_owned(value, target_ty)?;
                        if self.drop_flags.contains_key(&local) {
                            self.emit_conditional_drop(local, span);
                        }
                        self.emit_move(local, source, span);
                    }
                } else {
                    let Some(rhs) = self.lower_expr(value)? else {
                        return Err(self.internal(span, "void expression in assignment"));
                    };
                    self.emit(
                        InstructionKind::Copy {
                            dest: local,
                            source: rhs,
                        },
                        span,
                    );
                }
                self.emit_mut_loop_writeback(local, span);
            }
            HirLValue::Field {
                object,
                struct_symbol,
                field_index,
                span: target_span,
            } => {
                let span = *target_span;
                let Some(Operand::Local(object_local)) = self.lower_expr(object)? else {
                    return Err(self.internal(span, "field assignment object is not a handle"));
                };
                if op != AssignOp::Assign {
                    let borrowed = self.borrowed_temp(target_ty, span, "field_old");
                    self.emit(
                        InstructionKind::FieldLoad {
                            dest: borrowed,
                            object: Operand::Local(object_local),
                            struct_symbol: *struct_symbol,
                            field_index: *field_index,
                        },
                        span,
                    );
                    let Some(rhs) = self.lower_expr(value)? else {
                        return Err(self.internal(span, "void expression in assignment"));
                    };
                    let binary_op = if op == AssignOp::AddAssign {
                        BinaryOp::Add
                    } else {
                        BinaryOp::Sub
                    };
                    let result = self.temp_local(target_ty, span, "field_assign_tmp");
                    self.emit(
                        InstructionKind::Binary {
                            dest: result,
                            op: binary_op,
                            operand_ty: target_ty,
                            lhs: Operand::Local(borrowed),
                            rhs,
                        },
                        span,
                    );
                    if needs_drop_type(target_ty) {
                        self.set_flag(result, true, span);
                    }
                    self.emit(
                        InstructionKind::FieldStore {
                            object: object_local,
                            struct_symbol: *struct_symbol,
                            field_index: *field_index,
                            value: Operand::Local(result),
                        },
                        span,
                    );
                    if needs_drop_type(target_ty) {
                        self.consume_local(result, span);
                    }
                } else {
                    let field_ty = target_ty;
                    let operand = self.lower_store_value(value, field_ty, span)?;
                    let consumed = match &operand {
                        Operand::Local(local) if needs_drop_type(field_ty) => Some(*local),
                        _ => None,
                    };
                    self.emit(
                        InstructionKind::FieldStore {
                            object: object_local,
                            struct_symbol: *struct_symbol,
                            field_index: *field_index,
                            value: operand,
                        },
                        span,
                    );
                    if let Some(local) = consumed {
                        self.consume_local(local, span);
                    }
                }
            }
            HirLValue::Index {
                object,
                index,
                span: target_span,
            } => {
                let span = *target_span;
                let Some(Operand::Local(object_local)) = self.lower_expr(object)? else {
                    return Err(self.internal(span, "array assignment object is not a handle"));
                };
                let index_operand = self.lower_operand_snapshot(index)?;
                let length = match object.ty {
                    Type::Array { length, .. } => length,
                    _ => {
                        return Err(
                            self.internal(span, "indexed assignment object is not an array")
                        );
                    }
                };
                if op != AssignOp::Assign {
                    let borrowed = self.borrowed_temp(target_ty, span, "index_old");
                    self.emit(
                        InstructionKind::IndexLoad {
                            dest: borrowed,
                            object: Operand::Local(object_local),
                            index: index_operand.clone(),
                            length,
                        },
                        span,
                    );
                    let Some(rhs) = self.lower_expr(value)? else {
                        return Err(self.internal(span, "void expression in assignment"));
                    };
                    let binary_op = if op == AssignOp::AddAssign {
                        BinaryOp::Add
                    } else {
                        BinaryOp::Sub
                    };
                    let result = self.temp_local(target_ty, span, "index_assign_tmp");
                    self.emit(
                        InstructionKind::Binary {
                            dest: result,
                            op: binary_op,
                            operand_ty: target_ty,
                            lhs: Operand::Local(borrowed),
                            rhs,
                        },
                        span,
                    );
                    if needs_drop_type(target_ty) {
                        self.set_flag(result, true, span);
                    }
                    self.emit(
                        InstructionKind::IndexStore {
                            object: object_local,
                            index: index_operand.clone(),
                            length,
                            value: Operand::Local(result),
                        },
                        span,
                    );
                    if needs_drop_type(target_ty) {
                        self.consume_local(result, span);
                    }
                } else {
                    let operand = self.lower_store_value(value, target_ty, span)?;
                    let consumed = match &operand {
                        Operand::Local(local) if needs_drop_type(target_ty) => Some(*local),
                        _ => None,
                    };
                    self.emit(
                        InstructionKind::IndexStore {
                            object: object_local,
                            index: index_operand,
                            length,
                            value: operand,
                        },
                        span,
                    );
                    if let Some(local) = consumed {
                        self.consume_local(local, span);
                    }
                }
            }
        }
        Ok(())
    }

    fn lower_return(
        &mut self,
        value: Option<&HirExpr>,
        span: SourceSpan,
    ) -> Result<(), Box<Diagnostic>> {
        let exit_entry = self.exit_entry;
        let return_void = self.return_type.is_void();
        let mut return_operand: Option<Operand> = None;
        if let Some(expr) = value {
            if return_void {
                return Err(self.internal(span, "void return with value in HIR"));
            }
            let return_type = self.return_type;
            let handle = if needs_drop_type(return_type) {
                if self.needs_owned_copy(expr) {
                    let Some(operand) = self.lower_expr(expr)? else {
                        return Err(self.internal(span, "void return value"));
                    };
                    let temp = self.temp_local(return_type, span, "return_copy");
                    self.emit(
                        InstructionKind::Copy {
                            dest: temp,
                            source: operand,
                        },
                        span,
                    );
                    self.set_flag(temp, true, span);
                    Some(temp)
                } else {
                    Some(self.lower_owned(expr, return_type)?)
                }
            } else {
                None
            };
            if let (Some(exit), Some(result_local), Some(source)) =
                (exit_entry, self.result_local, handle)
            {
                self.emit_move(result_local, source, span);
                self.emit_drop_temps(span);
                self.emit_drop_scopes_down_to(0, span);
                self.terminate(TerminatorKind::Goto { target: exit }, span);
                return Ok(());
            }
            if let Some(source) = handle {
                self.consume_local(source, span);
                return_operand = Some(Operand::Local(source));
            } else if let Some(exit) = exit_entry {
                let Some(operand) = self.lower_expr(expr)? else {
                    return Err(self.internal(span, "void return value"));
                };
                let Some(result_local) = self.result_local else {
                    return Err(self.internal(span, "missing result local"));
                };
                self.emit(
                    InstructionKind::Copy {
                        dest: result_local,
                        source: operand,
                    },
                    span,
                );
                self.emit_drop_temps(span);
                self.emit_drop_scopes_down_to(0, span);
                self.terminate(TerminatorKind::Goto { target: exit }, span);
                return Ok(());
            } else {
                return_operand = self.lower_expr(expr)?;
            }
        }
        if return_void && let Some(exit_entry) = exit_entry {
            self.emit_drop_temps(span);
            self.emit_drop_scopes_down_to(0, span);
            self.terminate(TerminatorKind::Goto { target: exit_entry }, span);
            return Ok(());
        }
        self.emit_drop_temps(span);
        self.emit_drop_scopes_down_to(0, span);
        // No shared exit block: owned `take` parameters drop here,
        // exactly once and only if not already moved into the result.
        self.emit_take_drops(span);
        self.terminate(
            TerminatorKind::Return {
                value: return_operand,
            },
            span,
        );
        Ok(())
    }

    fn lower_store_value(
        &mut self,
        expr: &HirExpr,
        target_ty: Type,
        span: SourceSpan,
    ) -> Result<Operand, Box<Diagnostic>> {
        if !needs_drop_type(target_ty) {
            return self
                .lower_expr(expr)?
                .ok_or_else(|| self.internal(span, "void value in store"));
        }
        if self.needs_owned_copy(expr) {
            let Some(operand) = self.lower_expr(expr)? else {
                return Err(self.internal(span, "void value in store"));
            };
            let temp = self.temp_local(target_ty, span, "store_copy");
            self.emit(
                InstructionKind::Copy {
                    dest: temp,
                    source: operand,
                },
                span,
            );
            self.set_flag(temp, true, span);
            Ok(Operand::Local(temp))
        } else {
            let source = self.lower_owned(expr, target_ty)?;
            if matches!(expr.kind, HirExprKind::Local(_)) {
                let temp = self.temp_local(target_ty, span, "store_move");
                self.emit_move(temp, source, span);
                Ok(Operand::Local(temp))
            } else {
                Ok(Operand::Local(source))
            }
        }
    }

    /// Lowers a resource construction (ADR-021) with deferred
    /// allocation: every field initializer evaluates left to right
    /// (explicit initializers, then selected defaults — HIR already
    /// orders them), and every operand is snapshotted at its
    /// evaluation point (owned temporaries stay live in
    /// `pending_temps`; scalar locals are copied so a later field
    /// cannot mutate an earlier field's value). Only then is the
    /// destination temporary created, the shell allocated, and the
    /// fields stored contiguously; source and destination drop flags
    /// update after the stores, before any exit. An early `?` during
    /// evaluation therefore cleans only the evaluated temporaries —
    /// no partial resource shell exists to drop or hook. A zero-field
    /// allocation is complete immediately.
    fn lower_resource_struct_lit(
        &mut self,
        struct_symbol: SymbolId,
        fields: &[(usize, HirExpr)],
        expr: &HirExpr,
    ) -> Result<Option<Operand>, Box<Diagnostic>> {
        let mut evaluated: Vec<(usize, Operand, Option<LocalId>)> =
            Vec::with_capacity(fields.len());
        for (field_index, value) in fields {
            let field_ty = self.field_type(struct_symbol, *field_index, expr.span)?;
            let mut operand = self.lower_store_value(value, field_ty, expr.span)?;
            if is_scalar_copy_type(field_ty)
                && let Operand::Local(source) = operand
            {
                let snapshot = self.temp_local(field_ty, expr.span, "resource_snapshot");
                self.emit(
                    InstructionKind::Copy {
                        dest: snapshot,
                        source: Operand::Local(source),
                    },
                    expr.span,
                );
                operand = Operand::Local(snapshot);
            }
            let consumed = match &operand {
                Operand::Local(local) if needs_drop_type(field_ty) => Some(*local),
                _ => None,
            };
            evaluated.push((*field_index, operand, consumed));
        }
        let dest = self.temp_local(expr.ty, expr.span, "resource");
        self.emit(
            InstructionKind::StructAlloc {
                dest,
                struct_symbol,
            },
            expr.span,
        );
        for (field_index, operand, _) in &evaluated {
            self.emit(
                InstructionKind::FieldStore {
                    object: dest,
                    struct_symbol,
                    field_index: *field_index,
                    value: operand.clone(),
                },
                expr.span,
            );
        }
        for (_, _, consumed) in &evaluated {
            if let Some(local) = consumed {
                self.consume_local(*local, expr.span);
            }
        }
        self.set_flag(dest, true, expr.span);
        // Resource invariants (P3.17, ADR-024 section B) check here:
        // after the last contiguous initialization store (immediately
        // after allocation for zero fields), before the owner is
        // exposed. The stores above stay contiguous in this block for
        // the straight-line construction verifier; the check branches
        // only after construction is complete. A partial shell can
        // never reach this point (allocation happens only after every
        // initializer evaluated). A move or transfer itself emits no
        // check; a callee receiving the owner as an invariant-bearing
        // parameter performs its own entry check (ADR-028).
        self.emit_struct_invariants(struct_symbol, dest, expr.span)?;
        Ok(Some(Operand::Local(dest)))
    }

    /// At a consuming site, a direct enum constructor or function result
    /// already supplies a unique, drop-tracked temporary. Transfer it just
    /// like a non-Copy owner. A local or projection may still be in use;
    /// builtin calls (including explicit clone) keep their usual semantics.
    fn needs_owned_copy(&self, expr: &HirExpr) -> bool {
        let fresh_enum = matches!(expr.ty, Type::Enum(_))
            && matches!(
                expr.kind,
                HirExprKind::EnumLit { .. }
                    | HirExprKind::Call {
                        target: CallTarget::Function(_),
                        ..
                    }
            );
        !fresh_enum && self.is_copy_type(expr.ty)
    }

    fn lower_owned(&mut self, expr: &HirExpr, expected: Type) -> Result<LocalId, Box<Diagnostic>> {
        if let HirExprKind::Local(symbol) = &expr.kind {
            let local = self.lookup_symbol(*symbol, expr.span)?;
            if self.locals[local.index()].ty != expected {
                return Err(self.internal(expr.span, "owned local type mismatch"));
            }
            return Ok(local);
        }
        match self.lower_expr(expr)? {
            Some(Operand::Local(local)) => {
                if self.locals[local.index()].ty != expected {
                    return Err(self.internal(expr.span, "owned expression type mismatch"));
                }
                Ok(local)
            }
            Some(Operand::Const(_)) => Err(self.internal(
                expr.span,
                "owned expression unexpectedly produced a scalar constant",
            )),
            None => Err(self.internal(expr.span, "void expression where owned value required")),
        }
    }

    fn store_array_element(
        &mut self,
        object: LocalId,
        length: usize,
        index: usize,
        element_ty: Type,
        value: &HirExpr,
        span: SourceSpan,
    ) -> Result<(), Box<Diagnostic>> {
        let operand = self.lower_store_value(value, element_ty, span)?;
        let consumed = match &operand {
            Operand::Local(local) if needs_drop_type(element_ty) => Some(*local),
            _ => None,
        };
        self.emit(
            InstructionKind::IndexStore {
                object,
                index: Operand::Const(ConstValue::Int(index as i64)),
                length,
                value: operand,
            },
            span,
        );
        if let Some(local) = consumed {
            self.consume_local(local, span);
        }
        Ok(())
    }

    fn lower_expr(&mut self, expr: &HirExpr) -> Result<Option<Operand>, Box<Diagnostic>> {
        match &expr.kind {
            HirExprKind::Literal(ConstValue::String(value)) => {
                let dest = self.temp_local(Type::Primitive(Primitive::String), expr.span, "string");
                self.emit(
                    InstructionKind::MakeString {
                        dest,
                        value: value.clone(),
                    },
                    expr.span,
                );
                self.set_flag(dest, true, expr.span);
                Ok(Some(Operand::Local(dest)))
            }
            HirExprKind::Literal(value) => Ok(Some(Operand::Const(value.clone()))),
            HirExprKind::Old(_) => {
                let capture = self.old_locals.get(&expr.span).copied().ok_or_else(|| {
                    self.internal(expr.span, "old capture was not lowered at function entry")
                })?;
                Ok(Some(Operand::Local(capture)))
            }
            // Explicit argument wrappers are consumed by `lower_call`;
            // anywhere else they simply evaluate their operand.
            HirExprKind::MutArg(inner) | HirExprKind::MoveArg(inner) => self.lower_expr(inner),
            HirExprKind::Local(symbol) => {
                let local = self.lookup_symbol(*symbol, expr.span)?;
                Ok(Some(Operand::Local(local)))
            }
            HirExprKind::FunctionRef(_) => {
                Err(self.internal(expr.span, "function reference used as a value"))
            }
            HirExprKind::Unary { op, operand } => {
                let Some(operand) = self.lower_expr(operand)? else {
                    return Err(self.internal(expr.span, "void unary operand"));
                };
                let dest = self.temp_local(expr.ty, expr.span, "unary");
                self.emit(
                    InstructionKind::Unary {
                        dest,
                        op: *op,
                        operand,
                    },
                    expr.span,
                );
                Ok(Some(Operand::Local(dest)))
            }
            HirExprKind::Binary { op, left, right } => match op {
                HirBinaryOp::And | HirBinaryOp::Or => {
                    let result = self.lower_logical(*op, left, right, expr.ty, expr.span)?;
                    Ok(Some(result))
                }
                other => {
                    let Some(op) = convert_binary(*other) else {
                        return Err(self.internal(expr.span, "unsupported binary operator in HIR"));
                    };
                    let lhs = self.lower_operand_snapshot(left)?;
                    let rhs = self.lower_operand_snapshot(right)?;
                    let dest = self.temp_local(expr.ty, expr.span, "binary");
                    self.emit(
                        InstructionKind::Binary {
                            dest,
                            op,
                            operand_ty: left.ty,
                            lhs,
                            rhs,
                        },
                        expr.span,
                    );
                    if needs_drop_type(expr.ty) {
                        self.set_flag(dest, true, expr.span);
                    }
                    Ok(Some(Operand::Local(dest)))
                }
            },
            HirExprKind::Call { target, args } => {
                self.lower_call(*target, args, expr.ty, expr.span)
            }
            HirExprKind::Member {
                object,
                struct_symbol,
                field_index,
                ..
            } => {
                let Some(object_operand) = self.lower_expr(object)? else {
                    return Err(self.internal(expr.span, "void struct object in member access"));
                };
                let dest = self.borrowed_temp(expr.ty, expr.span, "field");
                self.emit(
                    InstructionKind::FieldLoad {
                        dest,
                        object: object_operand,
                        struct_symbol: *struct_symbol,
                        field_index: *field_index,
                    },
                    expr.span,
                );
                Ok(Some(Operand::Local(dest)))
            }
            HirExprKind::Index { object, index } => {
                let Some(object_operand) = self.lower_expr(object)? else {
                    return Err(self.internal(expr.span, "void array object in index"));
                };
                let index_operand = self.lower_operand_snapshot(index)?;
                let length = match object.ty {
                    Type::Array { length, .. } => length,
                    _ => {
                        return Err(
                            self.internal(expr.span, "index expression is not over an array")
                        );
                    }
                };
                let dest = self.borrowed_temp(expr.ty, expr.span, "element");
                self.emit(
                    InstructionKind::IndexLoad {
                        dest,
                        object: object_operand,
                        index: index_operand,
                        length,
                    },
                    expr.span,
                );
                Ok(Some(Operand::Local(dest)))
            }
            HirExprKind::StructLit {
                struct_symbol,
                fields,
            } => {
                if self.is_resource_struct(*struct_symbol) {
                    return self.lower_resource_struct_lit(*struct_symbol, fields, expr);
                }
                let dest = self.temp_local(expr.ty, expr.span, "struct");
                self.emit(
                    InstructionKind::StructAlloc {
                        dest,
                        struct_symbol: *struct_symbol,
                    },
                    expr.span,
                );
                self.set_flag(dest, true, expr.span);
                for (field_index, value) in fields {
                    let field_ty = self.field_type(*struct_symbol, *field_index, expr.span)?;
                    let operand = self.lower_store_value(value, field_ty, expr.span)?;
                    let consumed = match &operand {
                        Operand::Local(local) if needs_drop_type(field_ty) => Some(*local),
                        _ => None,
                    };
                    self.emit(
                        InstructionKind::FieldStore {
                            object: dest,
                            struct_symbol: *struct_symbol,
                            field_index: *field_index,
                            value: operand,
                        },
                        expr.span,
                    );
                    if let Some(local) = consumed {
                        self.consume_local(local, expr.span);
                    }
                }
                self.emit_struct_invariants(*struct_symbol, dest, expr.span)?;
                Ok(Some(Operand::Local(dest)))
            }
            HirExprKind::EnumLit {
                enum_symbol,
                variant_index,
                args,
            } => {
                let dest = self.temp_local(expr.ty, expr.span, "enum");
                self.emit(
                    InstructionKind::EnumAlloc {
                        dest,
                        enum_symbol: *enum_symbol,
                        variant_index: *variant_index,
                    },
                    expr.span,
                );
                self.set_flag(dest, true, expr.span);
                // Payload arguments evaluate left to right exactly once,
                // each stored before the next evaluates (like struct
                // literal fields).
                for (field_index, value) in args.iter().enumerate() {
                    let field_ty = self.enum_payload_type(
                        *enum_symbol,
                        *variant_index,
                        field_index,
                        expr.span,
                    )?;
                    let operand = self.lower_store_value(value, field_ty, expr.span)?;
                    if let Operand::Local(local) = &operand {
                        self.emit_value_invariants(field_ty, *local, expr.span)?;
                    }
                    let consumed = match &operand {
                        Operand::Local(local) if needs_drop_type(field_ty) => Some(*local),
                        _ => None,
                    };
                    self.emit(
                        InstructionKind::EnumFieldStore {
                            object: dest,
                            enum_symbol: *enum_symbol,
                            variant_index: *variant_index,
                            field_index,
                            value: operand,
                        },
                        expr.span,
                    );
                    if let Some(local) = consumed {
                        self.consume_local(local, expr.span);
                    }
                }
                Ok(Some(Operand::Local(dest)))
            }
            HirExprKind::Propagate { .. } => self.lower_propagate(expr),
            HirExprKind::ArrayLit(elements) => {
                let (element, length) = match expr.ty {
                    Type::Array { element, length } => (element, length),
                    _ => return Err(self.internal(expr.span, "array literal has non-array type")),
                };
                if length > MAX_ARRAY_LENGTH {
                    return Err(
                        self.internal(expr.span, "array length exceeds the Phase 2 compiler limit")
                    );
                }
                let dest = self.temp_local(expr.ty, expr.span, "array");
                self.emit(
                    InstructionKind::ArrayAlloc {
                        dest,
                        element,
                        length,
                    },
                    expr.span,
                );
                self.set_flag(dest, true, expr.span);
                let element_ty = element.to_type();
                for (index, value) in elements.iter().enumerate() {
                    self.store_array_element(dest, length, index, element_ty, value, expr.span)?;
                }
                Ok(Some(Operand::Local(dest)))
            }
            HirExprKind::ArrayRepeat { value, count } => {
                let (element, length) = match expr.ty {
                    Type::Array { element, length } => (element, length),
                    _ => return Err(self.internal(expr.span, "array repeat has non-array type")),
                };
                if length > MAX_ARRAY_LENGTH || *count > MAX_ARRAY_LENGTH {
                    return Err(self.internal(
                        expr.span,
                        "array repeat count exceeds the Phase 2 compiler limit",
                    ));
                }
                let dest = self.temp_local(expr.ty, expr.span, "array");
                self.emit(
                    InstructionKind::ArrayAlloc {
                        dest,
                        element,
                        length,
                    },
                    expr.span,
                );
                self.set_flag(dest, true, expr.span);
                let element_ty = element.to_type();
                if needs_drop_type(element_ty) {
                    let Some(source) = self.lower_expr(value)? else {
                        return Err(self.internal(expr.span, "void array repeat value"));
                    };
                    for index in 0..*count {
                        let copy_temp = self.temp_local(element_ty, expr.span, "repeat_copy");
                        self.emit(
                            InstructionKind::Copy {
                                dest: copy_temp,
                                source: source.clone(),
                            },
                            expr.span,
                        );
                        self.set_flag(copy_temp, true, expr.span);
                        self.emit(
                            InstructionKind::IndexStore {
                                object: dest,
                                index: Operand::Const(ConstValue::Int(index as i64)),
                                length,
                                value: Operand::Local(copy_temp),
                            },
                            expr.span,
                        );
                        self.consume_local(copy_temp, expr.span);
                    }
                } else {
                    let Some(operand) = self.lower_expr(value)? else {
                        return Err(self.internal(expr.span, "void array repeat value"));
                    };
                    for index in 0..*count {
                        self.emit(
                            InstructionKind::IndexStore {
                                object: dest,
                                index: Operand::Const(ConstValue::Int(index as i64)),
                                length,
                                value: operand.clone(),
                            },
                            expr.span,
                        );
                    }
                }
                Ok(Some(Operand::Local(dest)))
            }
        }
    }

    /// Lowers `expr` and, when it is a plain scalar (Copy primitive)
    /// name read, snapshots the value into a fresh temporary at this
    /// evaluation point (review B2 / ADR-009 left-to-right rule).
    /// Operand positions that evaluate further siblings before
    /// consuming this operand (call arguments, binary operands, index
    /// operands) use this so `pair(n, bump(mut n))` captures the
    /// earlier `n` before the nested call mutates it. Handle-typed
    /// names are never snapshotted (that would copy/alias ownership);
    /// the checker rejects those against later root effects instead.
    fn lower_operand_snapshot(&mut self, expr: &HirExpr) -> Result<Operand, Box<Diagnostic>> {
        let Some(operand) = self.lower_expr(expr)? else {
            return Err(self.internal(expr.span, "void operand in HIR"));
        };
        Ok(self.snapshot_scalar_local(expr, operand))
    }

    fn snapshot_scalar_local(&mut self, expr: &HirExpr, operand: Operand) -> Operand {
        if matches!(&expr.kind, HirExprKind::Local(_)) && is_scalar_copy_type(expr.ty) {
            let dest = self.temp_local(expr.ty, expr.span, "snapshot");
            self.emit(
                InstructionKind::Copy {
                    dest,
                    source: operand,
                },
                expr.span,
            );
            Operand::Local(dest)
        } else {
            operand
        }
    }

    /// Lowers a call to a user function/method with P3.01 argument
    /// modes and P3.02 caller-side borrow markers bracketing the
    /// call (see `borrow` module): a `take` argument is moved exactly once into a fresh
    /// temporary (invalidating the caller's binding, Copy included)
    /// whose ownership the call consumes; a `mut` argument passes the
    /// caller's own local slot so the callee's copy-in/copy-out
    /// mutation is caller-visible; a read argument is an ordinary
    /// operand. Method receivers arrive as the first argument with the
    /// receiver's read/`mut` mode and no explicit wrapper.
    fn lower_function_call(
        &mut self,
        target: CallTarget,
        args: &[HirExpr],
        result_ty: Type,
        span: SourceSpan,
    ) -> Result<Option<Operand>, Box<Diagnostic>> {
        let symbol = match target {
            CallTarget::Function(symbol) => symbol,
            _ => unreachable!("lower_function_call requires a function target"),
        };
        let callee_modes: Vec<ParamMode> = self
            .module
            .functions
            .iter()
            .find(|function| function.symbol == symbol)
            .map(|function| function.params.iter().map(|param| param.mode).collect())
            .ok_or_else(|| self.internal(span, format!("call to unknown function {symbol}")))?;
        self.lower_call_with_modes(target, &callee_modes, args, result_ty, span)
    }

    /// The shared P3.01/P3.02 call lowering for a target whose
    /// parameter modes are known without a callee body: user
    /// functions (modes from the resolved declaration) and the
    /// trusted `std.env` intrinsics (modes from
    /// [`yom_types::EnvOp::modes`], ADR-029 argument-bindings
    /// checkpoint). Both project the same signature into the
    /// ordinary call window — `BorrowMut`/`Borrow` markers before
    /// the call and matching `EndBorrow`s after, a `take` argument
    /// moved once into a fresh temporary the call consumes, a `mut`
    /// argument passed as the caller's own slot, and a read
    /// argument as an ordinary (scalar-snapshotted) operand — so
    /// `env.append(mut args, move value)` leaves the list slot and
    /// its caller cleanup untouched while retiring `value`, and
    /// `env.count`/`env.at` only read theirs. Operand and result
    /// types come from the checked HIR expressions, exactly as for
    /// user calls; arity and type agreement with the descriptor
    /// are the checker's and verifier's business.
    fn lower_call_with_modes(
        &mut self,
        target: CallTarget,
        callee_modes: &[ParamMode],
        args: &[HirExpr],
        result_ty: Type,
        span: SourceSpan,
    ) -> Result<Option<Operand>, Box<Diagnostic>> {
        let mut operands = Vec::with_capacity(args.len());
        let mut take_temps: Vec<LocalId> = Vec::new();
        let mut markers = Vec::new();
        let mut loop_writebacks: Vec<LocalId> = Vec::new();
        for (index, arg) in args.iter().enumerate() {
            let mode = callee_modes.get(index).copied().ok_or_else(|| {
                self.internal(arg.span, "call argument index out of range for callee")
            })?;
            let operand_expr = unwrap_hir_argument(arg);
            let Some(operand) = self.lower_expr(operand_expr)? else {
                return Err(self.internal(arg.span, "void call argument in HIR"));
            };
            match mode {
                ParamMode::Take => {
                    let Operand::Local(source) = operand else {
                        return Err(self.internal(
                            arg.span,
                            "`move` argument did not lower to a local binding",
                        ));
                    };
                    let temp = self.temp_local(arg.ty, arg.span, "take_arg");
                    self.emit_move(temp, source, arg.span);
                    take_temps.push(temp);
                    operands.push(Operand::Local(temp));
                }
                ParamMode::Mut | ParamMode::MutReceiver => {
                    let Operand::Local(local) = operand else {
                        return Err(self.internal(
                            arg.span,
                            "`mut` argument did not lower to a local binding",
                        ));
                    };
                    if self.mut_loop_bindings.contains_key(&local) {
                        loop_writebacks.push(local);
                    }
                    operands.push(Operand::Local(local));
                }
                ParamMode::Read => {
                    if matches!(arg.kind, HirExprKind::MutArg(_) | HirExprKind::MoveArg(_)) {
                        return Err(self.internal(
                            arg.span,
                            "explicit argument mode on a read parameter in HIR",
                        ));
                    }
                    operands.push(self.snapshot_scalar_local(operand_expr, operand));
                }
            }
            // P3.02: record this argument's call-window marker, if
            // any, from the final operand actually passed. Arguments
            // (including scalar snapshots and nested calls) are all
            // evaluated first; markers are emitted below, immediately
            // before the Call in argument order.
            if let Some(marker) = borrow_marker(
                index,
                mode,
                operand_expr.ty,
                operands.last().expect("operand"),
            ) {
                markers.push(marker);
            }
        }
        for marker in &markers {
            let kind = if marker.mutable {
                InstructionKind::BorrowMut {
                    arg_index: marker.arg_index,
                    local: marker.local,
                }
            } else {
                InstructionKind::Borrow {
                    arg_index: marker.arg_index,
                    local: marker.local,
                }
            };
            self.emit(kind, args[marker.arg_index].span);
        }
        let dest_local = if result_ty.is_void() {
            self.emit(
                InstructionKind::Call {
                    dest: None,
                    target,
                    args: operands,
                },
                span,
            );
            None
        } else {
            let dest = self.temp_local(result_ty, span, "call");
            if let CallTarget::Foreign(id) = target {
                self.frame_scopes.push((self.scopes.len(), dest));
                self.foreign_sites.push((
                    self.current,
                    self.blocks[self.current].instructions.len(),
                    id,
                    dest,
                ));
            }
            self.emit(
                InstructionKind::Call {
                    dest: Some(dest),
                    target,
                    args: operands,
                },
                span,
            );
            Some(dest)
        };
        // P3.02: end markers immediately after the Call on the normal
        // continuation, in reverse order, before flag updates or
        // take-temporary cleanup below.
        for marker in markers.iter().rev() {
            self.emit(
                InstructionKind::EndBorrow {
                    arg_index: marker.arg_index,
                    local: marker.local,
                },
                span,
            );
        }
        for local in loop_writebacks {
            self.emit_mut_loop_writeback(local, span);
        }
        let result = dest_local.map(|dest| {
            if needs_drop_type(result_ty) {
                self.set_flag(dest, true, span);
            }
            Operand::Local(dest)
        });
        // The callee now owns each take temporary: retire its drop
        // flag so the caller's pending-temp cleanup skips it.
        for temp in take_temps {
            self.consume_local(temp, span);
        }
        Ok(result)
    }

    fn lower_call(
        &mut self,
        target: CallTarget,
        args: &[HirExpr],
        result_ty: Type,
        span: SourceSpan,
    ) -> Result<Option<Operand>, Box<Diagnostic>> {
        if matches!(target, CallTarget::Function(_)) {
            return self.lower_function_call(target, args, result_ty, span);
        }
        if matches!(target, CallTarget::Foreign(_)) {
            // Native-package exports read arguments for the call only, so
            // it takes the ordinary read-mode call path (borrow
            // markers, Result destination and drop flag included).
            return self.lower_call_with_modes(
                target,
                &vec![ParamMode::Read; args.len()],
                args,
                result_ty,
                span,
            );
        }
        if let CallTarget::Env(op) = target {
            // Trusted `std.env` intrinsics (ADR-029): the ordinary
            // function-call mode path with the descriptor modes, so
            // the explicit `mut`/`move` argument wrappers the
            // fixture wrappers forward are honoured (and a wrapper
            // on a read parameter is rejected) exactly as for user
            // calls, before the builtin path below rejects wrappers.
            return self.lower_call_with_modes(target, op.modes(), args, result_ty, span);
        }
        if let CallTarget::Collection {
            op, copy_a, copy_b, ..
        } = target
        {
            return self.lower_call_with_modes(
                target,
                op.modes_with(copy_a, copy_b),
                args,
                result_ty,
                span,
            );
        }
        for arg in args {
            if matches!(arg.kind, HirExprKind::MutArg(_) | HirExprKind::MoveArg(_)) {
                return Err(
                    self.internal(arg.span, "explicit argument mode on a builtin call in HIR")
                );
            }
        }
        let mut operands = Vec::with_capacity(args.len());
        for arg in args {
            operands.push(self.lower_operand_snapshot(arg)?);
        }
        match target {
            CallTarget::Convert(row) => {
                let [source] = operands.as_slice() else {
                    return Err(self.internal(span, "conversion requires one operand"));
                };
                let operand = match source {
                    Operand::Local(id) => *id,
                    _ => {
                        let dest = self.temp_local(Type::Primitive(row.source()), span, "integer");
                        self.emit(
                            InstructionKind::Copy {
                                dest,
                                source: source.clone(),
                            },
                            span,
                        );
                        dest
                    }
                };
                let dest = self.temp_local(result_ty, span, "conversion");
                self.emit(
                    InstructionKind::Convert {
                        source: row.source(),
                        destination: row.destination(),
                        mode: row.mode(),
                        operand,
                        dest,
                    },
                    span,
                );
                if needs_drop_type(result_ty) {
                    self.set_flag(dest, true, span);
                }
                Ok(Some(Operand::Local(dest)))
            }
            CallTarget::Collection { .. } => {
                unreachable!("collection calls use lower_call_with_modes")
            }
            CallTarget::Print => {
                self.emit(
                    InstructionKind::Call {
                        dest: None,
                        target: CallTarget::Print,
                        args: operands,
                    },
                    span,
                );
                Ok(None)
            }
            CallTarget::Clone => {
                let source = operands
                    .into_iter()
                    .next()
                    .ok_or_else(|| self.internal(span, "clone without argument"))?;
                let dest = self.temp_local(result_ty, span, "clone");
                self.emit(InstructionKind::Clone { dest, source }, span);
                if needs_drop_type(result_ty) {
                    self.set_flag(dest, true, span);
                }
                Ok(Some(Operand::Local(dest)))
            }
            CallTarget::DiscardResult => {
                // The argument was evaluated exactly once above as an
                // ordinary read; the dedicated target carries the
                // acknowledgement for the ownership pass and has no
                // runtime effect (no ABI addition, ADR-019).
                self.emit(
                    InstructionKind::Call {
                        dest: None,
                        target: CallTarget::DiscardResult,
                        args: operands,
                    },
                    span,
                );
                Ok(None)
            }
            CallTarget::AssertEqInt | CallTarget::AssertNeInt => {
                // Bundled `std.testing` assertions (ADR-027, P3.40):
                // both arguments were evaluated exactly once above, in
                // source order, as ordinary reads (with scalar
                // snapshots). The call instruction keeps the caller's
                // span, so both backends trap at the call site with
                // the actual/expected values instead of entering the
                // bundled helper body.
                self.emit(
                    InstructionKind::Call {
                        dest: None,
                        target,
                        args: operands,
                    },
                    span,
                );
                Ok(None)
            }
            CallTarget::BufferNew => {
                let dest = self.temp_local(result_ty, span, "buffer");
                self.emit(
                    InstructionKind::Call {
                        dest: Some(dest),
                        target: CallTarget::BufferNew,
                        args: operands,
                    },
                    span,
                );
                if needs_drop_type(result_ty) {
                    self.set_flag(dest, true, span);
                }
                Ok(Some(Operand::Local(dest)))
            }
            CallTarget::BufferPush => {
                self.emit(
                    InstructionKind::Call {
                        dest: None,
                        target: CallTarget::BufferPush,
                        args: operands,
                    },
                    span,
                );
                Ok(None)
            }
            CallTarget::Function(_) => {
                if result_ty.is_void() {
                    self.emit(
                        InstructionKind::Call {
                            dest: None,
                            target,
                            args: operands,
                        },
                        span,
                    );
                    Ok(None)
                } else {
                    let dest = self.temp_local(result_ty, span, "call");
                    self.emit(
                        InstructionKind::Call {
                            dest: Some(dest),
                            target,
                            args: operands,
                        },
                        span,
                    );
                    if needs_drop_type(result_ty) {
                        self.set_flag(dest, true, span);
                    }
                    Ok(Some(Operand::Local(dest)))
                }
            }
            other => {
                if result_ty.is_void() {
                    self.emit(
                        InstructionKind::Call {
                            dest: None,
                            target: other,
                            args: operands,
                        },
                        span,
                    );
                    Ok(None)
                } else {
                    let dest = self.temp_local(result_ty, span, "builtin");
                    self.emit(
                        InstructionKind::Call {
                            dest: Some(dest),
                            target: other,
                            args: operands,
                        },
                        span,
                    );
                    if needs_drop_type(result_ty) {
                        self.set_flag(dest, true, span);
                    }
                    Ok(Some(Operand::Local(dest)))
                }
            }
        }
    }

    fn lower_logical(
        &mut self,
        op: HirBinaryOp,
        left: &HirExpr,
        right: &HirExpr,
        ty: Type,
        span: SourceSpan,
    ) -> Result<Operand, Box<Diagnostic>> {
        let left_mark = self.pending_temps.len();
        let Some(lhs) = self.lower_expr(left)? else {
            return Err(self.internal(span, "void logical operand"));
        };
        // Left-operand temporaries are dead before the branch and must be
        // dropped on both the short-circuit and right-hand paths.
        self.emit_drop_temps_since(left_mark, span);
        let dest = self.temp_local(ty, span, "logical");
        let rhs_block = self.new_block(span);
        let short_block = self.new_block(span);
        let join_block = self.new_block(span);
        let (then_block, else_block) = if op == HirBinaryOp::And {
            (rhs_block, short_block)
        } else {
            (short_block, rhs_block)
        };
        self.terminate(
            TerminatorKind::Branch {
                condition: lhs,
                then_block,
                else_block,
            },
            span,
        );

        self.set_current(rhs_block);
        let right_mark = self.pending_temps.len();
        let Some(rhs) = self.lower_expr(right)? else {
            return Err(self.internal(span, "void logical operand"));
        };
        self.emit_drop_temps_since(right_mark, span);
        self.emit(InstructionKind::Copy { dest, source: rhs }, span);
        self.terminate(TerminatorKind::Goto { target: join_block }, span);

        self.set_current(short_block);
        self.emit(
            InstructionKind::Const {
                dest,
                value: ConstValue::Bool(op == HirBinaryOp::Or),
            },
            span,
        );
        self.terminate(TerminatorKind::Goto { target: join_block }, span);

        self.set_current(join_block);
        Ok(Operand::Local(dest))
    }
}

/// The operand under an explicit `mut`/`move` HIR argument wrapper, or
/// the expression itself for a plain argument.
fn unwrap_hir_argument(expr: &HirExpr) -> &HirExpr {
    match &expr.kind {
        HirExprKind::MutArg(inner) | HirExprKind::MoveArg(inner) => inner,
        _ => expr,
    }
}

fn convert_binary(op: HirBinaryOp) -> Option<BinaryOp> {
    match op {
        HirBinaryOp::Add => Some(BinaryOp::Add),
        HirBinaryOp::Sub => Some(BinaryOp::Sub),
        HirBinaryOp::Mul => Some(BinaryOp::Mul),
        HirBinaryOp::Div => Some(BinaryOp::Div),
        HirBinaryOp::Rem => Some(BinaryOp::Rem),
        HirBinaryOp::Eq => Some(BinaryOp::Eq),
        HirBinaryOp::Ne => Some(BinaryOp::Ne),
        HirBinaryOp::Lt => Some(BinaryOp::Lt),
        HirBinaryOp::Le => Some(BinaryOp::Le),
        HirBinaryOp::Gt => Some(BinaryOp::Gt),
        HirBinaryOp::Ge => Some(BinaryOp::Ge),
        HirBinaryOp::And | HirBinaryOp::Or => None,
    }
}
