//! Lowering checked AST + resolution + type information into typed HIR.

use yom_ast::{
    BinaryOp, Block, ContractClause, EnumDecl, Expr, ExprKind, Function, Ident, Module, ParamMode,
    ReceiverMode, Stmt, StmtKind, StructDecl, Test, UnaryOp,
};
use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_resolve::{Resolution, SymbolId, SymbolKind};
use yom_source::SourceSpan;
use yom_types::{
    CollectionOp, ConstValue, EnvOp, ForSourceKind, Primitive, ProtocolPrimitiveFunction,
    ProtocolPrimitiveOp, Type, TypeInfo,
};

use crate::{
    CallTarget, ContractKind, HirBlock, HirContractClause, HirContractSelector, HirEnum,
    HirEnumField, HirEnumVariant, HirExpr, HirExprKind, HirField, HirForAccess, HirForSource,
    HirFunction, HirImport, HirInvariant, HirLValue, HirModule, HirParam, HirResultTag, HirStmt,
    HirStmtKind, HirStruct, HirTest,
};

/// Lowers a type-checked module into typed HIR.
///
/// The caller must only invoke this when lexing, parsing, resolution and type
/// checking produced no diagnostics. Inconsistent inputs (missing resolution
/// or type entries) are reported as an internal `E9001` diagnostic instead of
/// panicking.
pub fn lower_module(
    module: &Module,
    resolution: &Resolution,
    type_info: &TypeInfo,
) -> Result<HirModule, Box<Diagnostic>> {
    lower_module_with_foreign(
        module,
        resolution,
        type_info,
        &std::collections::HashMap::new(),
    )
}

/// Lowers a type-checked module into typed HIR, mapping each external
/// placeholder symbol present in `foreign_targets` to
/// [`CallTarget::Foreign`] with the mapped operation identity instead
/// of an ordinary function/testing-assert dispatch (ADR-034). All
/// other lowering is identical to [`lower_module`].
pub fn lower_module_with_foreign(
    module: &Module,
    resolution: &Resolution,
    type_info: &TypeInfo,
    foreign_targets: &std::collections::HashMap<SymbolId, crate::OperationId>,
) -> Result<HirModule, Box<Diagnostic>> {
    let mut lowerer = Lowerer {
        module,
        resolution,
        type_info,
        foreign_targets,
        instance_locals: Default::default(),
        contract_receivers: Default::default(),
        contract_symbol_overrides: Default::default(),
        symbolic_locals: Default::default(),
        invariant_instance: None,
        propagation_return: None,
    };
    let imports = module
        .imports
        .iter()
        .map(|import| HirImport {
            path: import.path.iter().map(|part| part.name.clone()).collect(),
            span: import.span,
        })
        .collect();
    let mut structs = Vec::with_capacity(module.structs.len());
    let mut enums = Vec::with_capacity(module.enums.len());
    let mut functions = Vec::with_capacity(module.functions.len());
    for structure in &module.structs {
        let symbol = lowerer.symbol_at(&structure.name, "struct")?;
        if structure.type_params.is_empty() {
            structs.push(lowerer.lower_struct_decl(structure, symbol)?);
        } else {
            for info in type_info
                .structs()
                .iter()
                .filter(|s| s.template == Some(symbol))
            {
                structs.push(lowerer.lower_struct_decl(structure, info.symbol)?);
            }
        }
    }
    for enumeration in &module.enums {
        if enumeration.type_params.is_empty() {
            enums.push(lowerer.lower_enum_decl(enumeration)?);
        }
    }
    // Interned `Option[T]`/`Result[T, E]` specializations (ADR-016,
    // P3.08/P3.09) have no AST declaration; carry every checked enum
    // without a declaration into HIR after the declared ones, in
    // interning order. Their checked metadata (variants,
    // discriminants, offsets, copyability, layout) is already exactly
    // the ADR-012 enum shape downstream expects.
    let declared: std::collections::HashSet<SymbolId> =
        enums.iter().map(|enumeration| enumeration.symbol).collect();
    for info in type_info.structs() {
        if let Some(collection) = &info.collection {
            structs.push(HirStruct {
                is_specialization: true,
                symbol: info.symbol,
                name: info.name.clone(),
                is_pub: false,
                fields: Vec::new(),
                invariants: Vec::new(),
                methods: Vec::new(),
                is_resource: false,
                destruction_hook: None,
                copyable: false,
                collection: Some(collection.clone()),
                layout: info.layout,
                span: module.span,
            });
        }
    }
    for info in type_info.enums() {
        if declared.contains(&info.symbol) {
            continue;
        }
        let variants = info
            .variants
            .iter()
            .map(|variant| HirEnumVariant {
                name: variant.name.clone(),
                discriminant: variant.discriminant,
                payload: variant
                    .payload
                    .iter()
                    .map(|field| HirEnumField {
                        ty: field.ty,
                        offset: field.offset,
                        span: field.span,
                    })
                    .collect(),
                span: variant.span,
            })
            .collect();
        let span = info
            .variants
            .first()
            .map(|variant| variant.span)
            .unwrap_or(module.span);
        enums.push(HirEnum {
            is_specialization: info.template.is_some(),
            symbol: info.symbol,
            name: info.name.clone(),
            is_pub: false,
            variants,
            copyable: info.copyable,
            payload_offset: info.payload_offset,
            layout: info.layout,
            span,
        });
    }
    for function in &module.functions {
        if function.type_params.is_empty() {
            functions.push(lowerer.lower_function(function, None, None)?);
        }
    }
    for structure in &module.structs {
        let struct_symbol = lowerer.symbol_at(&structure.name, "struct")?;
        let struct_name = structure.name.name.clone();
        for method in &structure.methods {
            functions.push(lowerer.lower_function(
                method,
                Some(struct_symbol),
                Some(&struct_name),
            )?);
        }
    }
    for implementation in &module.impls {
        if !implementation.type_params.is_empty() {
            continue;
        }
        let target_name = implementation.target.name.name.clone();
        for method in &implementation.methods {
            let Some(target) = method
                .receiver
                .and_then(|r| resolution.symbol_at(r.span))
                .and_then(|id| type_info.symbol_type(id))
            else {
                return Err(lowerer.internal(method.span, "missing implementation receiver"));
            };
            let owner = match target {
                Type::Struct(id) => Some(id),
                _ => None,
            };
            let mut lowered = lowerer.lower_function(method, owner, Some(&target_name))?;
            // Two traits may provide the same method name for one type; the
            // resolved symbol keeps verifier/linker identities distinct while
            // MirFunction::diagnostic_name still displays Type.method.
            lowered.name = format!("{}${}", lowered.name, lowered.symbol.index());
            functions.push(lowered);
        }
    }
    let mut tests = Vec::with_capacity(module.tests.len());
    for test in &module.tests {
        tests.push(lowerer.lower_test(test)?);
    }
    let mut instances = Vec::new();
    let mut templates = std::collections::HashMap::new();
    let methods = module.generic_impl_methods();
    for function in module.functions.iter().chain(&methods) {
        if !function.type_params.is_empty() {
            templates.insert(lowerer.symbol_at(&function.name, "template")?, function);
        }
    }
    for request in type_info.generic_instances() {
        let function = templates
            .get(&request.template)
            .ok_or_else(|| lowerer.internal(request.span, "missing generic declaration"))?;
        lowerer.instance_locals.clear();
        lowerer.symbolic_locals.clear();
        for (index, &(id, fresh, slot)) in request.locals.iter().enumerate() {
            lowerer.instance_locals.insert(id, fresh);
            if slot.is_some() {
                lowerer.symbolic_locals.insert(id, index);
            }
        }
        for (param, fresh) in function.params.iter().zip(&request.params) {
            let id = lowerer.symbol_at(&param.name, "parameter")?;
            lowerer.instance_locals.insert(id, fresh.symbol);
            if let Some(Type::Struct(symbol)) = request.resolve(fresh.slot) {
                lowerer.contract_receivers.insert(id, symbol);
            }
        }
        if let Some(id) = lowerer.result_symbol(function) {
            let fresh = request
                .result_symbol
                .ok_or_else(|| lowerer.internal(request.span, "missing generic result binding"))?;
            lowerer.instance_locals.insert(id, fresh);
            if let Some(Type::Struct(symbol)) = request.resolve(request.result) {
                lowerer.contract_receivers.insert(id, symbol);
            }
        }
        if let Some(id) = type_info
            .effective_contracts(request.template)
            .and_then(|contracts| contracts.result_symbol)
        {
            let fresh = request
                .result_symbol
                .ok_or_else(|| lowerer.internal(request.span, "missing generic result binding"))?;
            lowerer.instance_locals.insert(id, fresh);
            if let Some(Type::Struct(symbol)) = request.resolve(request.result) {
                lowerer.contract_receivers.insert(id, symbol);
            }
        }
        let return_type = request.resolve(request.result);
        let contracts = lowerer.lower_contracts(function, request.target, return_type)?;
        lowerer.contract_receivers.clear();
        let block = lowerer.template_block(&function.body, request)?;
        instances.push(crate::HirInstance {
            request: request.clone(),
            contracts,
            block,
        });
    }
    functions.extend(lower_protocol_functions(type_info));
    Ok(HirModule {
        instances,
        imports,
        structs,
        enums,
        functions,
        tests,
        span: module.span,
    })
}

fn lower_protocol_functions(type_info: &TypeInfo) -> Vec<HirFunction> {
    let mut functions = Vec::with_capacity(type_info.protocol_functions().len());
    for record in type_info.protocol_functions() {
        let ProtocolPrimitiveFunction {
            symbol,
            receiver,
            receiver_type,
            receiver_mode,
            params: explicit,
            return_type,
            operation,
            span,
        } = record;
        let receiver_local = || HirExpr {
            kind: HirExprKind::Local(*receiver),
            ty: *receiver_type,
            span: *span,
        };
        let return_expr = match operation {
            ProtocolPrimitiveOp::Equals | ProtocolPrimitiveOp::LessThan => {
                let op = if *operation == ProtocolPrimitiveOp::Equals {
                    BinaryOp::Eq
                } else {
                    BinaryOp::Lt
                };
                let other = explicit
                    .first()
                    .expect("protocol comparison has an explicit parameter");
                let right = HirExpr {
                    kind: HirExprKind::Local(other.0),
                    ty: other.2,
                    span: *span,
                };
                HirExpr {
                    kind: HirExprKind::Binary {
                        op,
                        left: Box::new(receiver_local()),
                        right: Box::new(right),
                    },
                    ty: Type::bool(),
                    span: *span,
                }
            }
            ProtocolPrimitiveOp::Hash => HirExpr {
                kind: HirExprKind::Call {
                    target: CallTarget::HashValue,
                    args: vec![receiver_local()],
                },
                ty: Type::int(),
                span: *span,
            },
            ProtocolPrimitiveOp::ToText => {
                let target = if *receiver_type == Type::Primitive(Primitive::String) {
                    CallTarget::Clone
                } else {
                    CallTarget::IntToString
                };
                HirExpr {
                    kind: HirExprKind::Call {
                        target,
                        args: vec![receiver_local()],
                    },
                    ty: Type::Primitive(Primitive::String),
                    span: *span,
                }
            }
        };
        let mut params = Vec::with_capacity(explicit.len() + 1);
        params.push(HirParam {
            symbol: *receiver,
            name: "self".to_owned(),
            mode: match receiver_mode {
                ReceiverMode::Mut => ParamMode::MutReceiver,
                ReceiverMode::Value => ParamMode::Read,
            },
            ty: *receiver_type,
            span: *span,
        });
        for (symbol, name, ty, mode) in explicit {
            params.push(HirParam {
                symbol: *symbol,
                name: name.clone(),
                mode: *mode,
                ty: *ty,
                span: *span,
            });
        }
        functions.push(HirFunction {
            symbol: *symbol,
            name: format!("protocol.{operation:?}${}", symbol.index()),
            is_pub: false,
            receiver: Some(*receiver_mode),
            owner_struct: None,
            destruction_hook_for: None,
            params,
            return_type: *return_type,
            contracts: Vec::new(),
            result_symbol: None,
            body: HirBlock {
                statements: vec![HirStmt {
                    kind: HirStmtKind::Return {
                        value: Some(return_expr),
                    },
                    span: *span,
                }],
                span: *span,
            },
            span: *span,
        });
    }
    functions
}

fn collect_result_symbol(expr: &Expr, resolution: &Resolution) -> Option<SymbolId> {
    match &expr.kind {
        ExprKind::Name(ident) => resolution.symbol_at(ident.span).filter(|symbol| {
            resolution
                .symbols()
                .get(*symbol)
                .is_some_and(|entry| entry.kind == SymbolKind::Result)
        }),
        ExprKind::Unary { operand, .. } => collect_result_symbol(operand, resolution),
        ExprKind::Binary { left, right, .. } => collect_result_symbol(left, resolution)
            .or_else(|| collect_result_symbol(right, resolution)),
        ExprKind::Call { callee, args, .. } => {
            collect_result_symbol(callee, resolution).or_else(|| {
                args.iter()
                    .find_map(|arg| collect_result_symbol(arg, resolution))
            })
        }
        ExprKind::Member { object, .. } => collect_result_symbol(object, resolution),
        ExprKind::Index { object, index } => collect_result_symbol(object, resolution)
            .or_else(|| collect_result_symbol(index, resolution)),
        ExprKind::StructLit { fields, .. } => fields
            .iter()
            .find_map(|field| collect_result_symbol(&field.value, resolution)),
        ExprKind::ArrayLit(elements) => elements
            .iter()
            .find_map(|element| collect_result_symbol(element, resolution)),
        ExprKind::ArrayRepeat { value, .. } => collect_result_symbol(value, resolution),
        ExprKind::Old(inner) => collect_result_symbol(inner, resolution),
        ExprKind::MutArg(inner) | ExprKind::MoveArg(inner) => {
            collect_result_symbol(inner, resolution)
        }
        ExprKind::Propagate(inner) => collect_result_symbol(inner, resolution),
        ExprKind::IntLit(_)
        | ExprKind::FloatLit(_)
        | ExprKind::BoolLit(_)
        | ExprKind::StringLit(_) => None,
    }
}

struct Lowerer<'a> {
    /// Template and concrete receiver while lowering a struct invariant.
    invariant_instance: Option<(SymbolId, SymbolId)>,
    instance_locals: std::collections::HashMap<SymbolId, SymbolId>,
    /// Key by binding, since two parameters may use different layouts of
    /// the same generic struct in one contract.
    contract_receivers: std::collections::HashMap<SymbolId, SymbolId>,
    contract_symbol_overrides: std::collections::HashMap<SymbolId, SymbolId>,
    symbolic_locals: std::collections::HashMap<SymbolId, usize>,
    module: &'a Module,
    resolution: &'a Resolution,
    type_info: &'a TypeInfo,
    foreign_targets: &'a std::collections::HashMap<SymbolId, crate::OperationId>,
    /// Checked return type of the function body currently being
    /// lowered (P3.10): `?` propagation needs the enclosing
    /// `Result[U, E]` specialization, which only the function context
    /// knows. `None` outside function bodies (contracts, invariants,
    /// field defaults, tests), where the checker has already rejected
    /// propagation, so reaching one here fails closed internally.
    propagation_return: Option<Type>,
}

impl Lowerer<'_> {
    fn symbolic_local(&self, name: &Ident) -> Option<usize> {
        let id = self.resolution.symbol_at(name.span)?;
        self.symbolic_locals.get(&id).copied()
    }

    fn template_binding(
        &self,
        expr: &Expr,
        request: &yom_types::GenericInstance,
    ) -> Option<crate::TemplateValue> {
        let ExprKind::Name(name) = &expr.kind else {
            return None;
        };
        if let Some(index) = self.symbolic_local(name) {
            return Some(crate::TemplateValue::Local(index, expr.span));
        }
        let id = self.resolution.symbol_at(name.span)?;
        let symbol = self.instance_locals.get(&id)?;
        let index = request.params.iter().position(|p| p.symbol == *symbol)?;
        Some(crate::TemplateValue::Parameter(index, expr.span))
    }

    fn template_value(
        &mut self,
        expr: &Expr,
        request: &yom_types::GenericInstance,
    ) -> Result<crate::TemplateValue, Box<Diagnostic>> {
        if let ExprKind::StructLit { fields, .. } = &expr.kind
            && let Some(&slot) = request.literals.get(&expr.span)
        {
            let Some(Type::Struct(symbol)) = request.resolve(slot) else {
                return Err(self.internal(expr.span, "missing generic struct layout"));
            };
            let info = self
                .type_info
                .struct_by_symbol(symbol)
                .ok_or_else(|| self.internal(expr.span, "missing generic struct metadata"))?;
            let mut ordered = Vec::with_capacity(fields.len());
            for field in fields {
                let index = info
                    .fields
                    .iter()
                    .position(|f| f.name == field.name.name)
                    .ok_or_else(|| self.internal(field.name.span, "missing generic field"))?;
                ordered.push((index, self.template_value(&field.value, request)?));
            }
            return Ok(crate::TemplateValue::Struct(expr.span, ordered));
        }
        if let ExprKind::Member { object, field } = &expr.kind
            && request.projections.contains_key(&expr.span)
        {
            return Ok(crate::TemplateValue::Member(
                expr.span,
                field.name.clone(),
                Box::new(self.template_value(object, request)?),
            ));
        }
        if let ExprKind::MoveArg(inner) | ExprKind::MutArg(inner) = &expr.kind {
            let mode = if matches!(expr.kind, ExprKind::MoveArg(_)) {
                yom_ast::ParamMode::Take
            } else {
                yom_ast::ParamMode::Mut
            };
            return Ok(crate::TemplateValue::Argument(
                expr.span,
                mode,
                Box::new(self.template_value(inner, request)?),
            ));
        }
        if let Some(row) = self.type_info.conversion(expr.span)
            && let ExprKind::Call { args, .. } = &expr.kind
        {
            let ty = self
                .type_info
                .expr_type(expr.span)
                .ok_or_else(|| self.internal(expr.span, "missing conversion type"))?;
            return Ok(crate::TemplateValue::Convert(
                expr.span,
                row,
                ty,
                Box::new(self.template_value(&args[0], request)?),
            ));
        }
        if let Some(symbol) = request.constructor(expr.span) {
            let (callee, args) = match &expr.kind {
                ExprKind::Call { callee, args, .. } => (callee.as_ref(), args.as_slice()),
                _ => (expr, &[][..]),
            };
            let ExprKind::Member { object, field } = &callee.kind else {
                return Err(self.internal(expr.span, "invalid generic constructor"));
            };
            let (_, variant) = self
                .enum_construction(object, field, Type::Enum(symbol))
                .ok_or_else(|| self.internal(expr.span, "missing generic constructor"))??;
            let args = args
                .iter()
                .map(|arg| self.template_value(arg, request))
                .collect::<Result<_, _>>()?;
            return Ok(crate::TemplateValue::Variant(expr.span, variant, args));
        }
        if let ExprKind::Call { callee, args, .. } = &expr.kind
            && let Some(call) = request.collection_call(expr.span)
        {
            let mut lowered = Vec::with_capacity(args.len() + 1);
            if call.op != CollectionOp::New {
                if let ExprKind::Member { object, .. } = &callee.kind {
                    lowered.push(self.template_value(object, request)?);
                } else {
                    return Err(
                        self.internal(expr.span, "collection method call without a receiver")
                    );
                }
            }
            for arg in args {
                lowered.push(self.template_value(arg, request)?);
            }
            return Ok(crate::TemplateValue::Call(expr.span, lowered));
        }
        if let ExprKind::Call { callee, args, .. } = &expr.kind
            && request.targets.contains_key(&expr.span)
        {
            if self.type_info.is_template_display_print(expr.span) && args.len() == 1 {
                let receiver = if let ExprKind::Call {
                    callee: inner,
                    args: inner_args,
                    type_args: None,
                } = &args[0].kind
                    && let ExprKind::Name(name) = &inner.kind
                    && name.name == "to_string"
                    && self
                        .resolution
                        .symbol_at(name.span)
                        .and_then(|symbol| self.resolution.symbols().get(symbol))
                        .is_some_and(|entry| entry.kind == SymbolKind::Builtin)
                    && inner_args.len() == 1
                {
                    &inner_args[0]
                } else {
                    &args[0]
                };
                return Ok(crate::TemplateValue::Print(
                    expr.span,
                    Box::new(self.template_value(receiver, request)?),
                ));
            }
            let mut lowered = Vec::with_capacity(args.len() + 1);
            if let ExprKind::Member { object, .. } = &callee.kind {
                lowered.push(self.template_value(object, request)?);
            }
            for arg in args {
                lowered.push(self.template_value(arg, request)?);
            }
            return Ok(crate::TemplateValue::Call(expr.span, lowered));
        }
        if let Some(binding) = self.template_binding(expr, request) {
            return Ok(binding);
        }
        Ok(crate::TemplateValue::Fixed(self.lower_expr(expr)?))
    }

    fn template_block(
        &mut self,
        block: &Block,
        request: &yom_types::GenericInstance,
    ) -> Result<crate::TemplateBlock, Box<Diagnostic>> {
        use crate::TemplateStmt;
        let mut statements = Vec::new();
        for stmt in &block.statements {
            let kind = match &stmt.kind {
                StmtKind::Let {
                    name,
                    mutable,
                    value: Some(value),
                    ..
                } if let Some(index) = self.symbolic_local(name) => TemplateStmt::Bind(
                    index,
                    name.name.clone(),
                    *mutable,
                    self.template_value(value, request)?,
                ),
                StmtKind::Assign {
                    target,
                    op: yom_ast::AssignOp::Assign,
                    value,
                } if let Some(binding) = self.template_binding(target, request) => {
                    TemplateStmt::Assign(Box::new(binding), self.template_value(value, request)?)
                }
                StmtKind::Let { .. } | StmtKind::Assign { .. } => {
                    let mut local = self.lower_statement(stmt)?;
                    let symbol = match &mut local.kind {
                        HirStmtKind::Let { symbol, .. }
                        | HirStmtKind::Assign {
                            target: HirLValue::Local(symbol),
                            ..
                        } => symbol,
                        _ => return Err(self.internal(stmt.span, "unexpected generic local")),
                    };
                    *symbol = *self
                        .instance_locals
                        .get(symbol)
                        .ok_or_else(|| self.internal(stmt.span, "missing generic local"))?;
                    TemplateStmt::Fixed(Box::new(local))
                }
                StmtKind::Expr(expr) => TemplateStmt::Expr(self.template_value(expr, request)?),
                StmtKind::Break | StmtKind::Continue | StmtKind::Return { value: None } => {
                    TemplateStmt::Fixed(Box::new(self.lower_statement(stmt)?))
                }
                StmtKind::While {
                    condition,
                    invariants,
                    body,
                } => TemplateStmt::While(
                    self.template_value(condition, request)?,
                    self.lower_loop_invariants(invariants)?,
                    self.template_block(body, request)?,
                ),
                StmtKind::For {
                    name,
                    binding_mutable,
                    move_source,
                    source,
                    invariants,
                    body,
                } => {
                    let symbol = self.symbol_at(name, "loop binding")?;
                    let local = *self
                        .symbolic_locals
                        .get(&symbol)
                        .ok_or_else(|| self.internal(name.span, "missing generic loop binding"))?;
                    let source = match source {
                        yom_ast::ForSource::Range { start, end } => {
                            crate::TemplateForSource::Range {
                                start: self.template_value(start, request)?,
                                end: self.template_value(end, request)?,
                            }
                        }
                        yom_ast::ForSource::Value(value) => {
                            crate::TemplateForSource::Value(self.template_value(value, request)?)
                        }
                    };
                    let access = if *move_source {
                        HirForAccess::Owned
                    } else if *binding_mutable {
                        HirForAccess::Mut
                    } else {
                        HirForAccess::Read
                    };
                    TemplateStmt::For {
                        local,
                        name: name.name.clone(),
                        mutable: *binding_mutable,
                        access,
                        source,
                        invariants: self.lower_loop_invariants(invariants)?,
                        body: self.template_block(body, request)?,
                    }
                }
                StmtKind::Return { value: Some(expr) } => {
                    TemplateStmt::Return(self.template_value(expr, request)?)
                }
                StmtKind::Assert { condition } => {
                    TemplateStmt::Assert(self.template_value(condition, request)?)
                }
                StmtKind::If {
                    condition,
                    then_block,
                    else_block,
                } => TemplateStmt::If(
                    self.template_value(condition, request)?,
                    self.template_block(then_block, request)?,
                    else_block
                        .as_ref()
                        .map(|b| self.template_block(b, request))
                        .transpose()?,
                ),
                StmtKind::Match { scrutinee, arms } => {
                    let scrutinee = self.template_value(scrutinee, request)?;
                    let mut lowered = Vec::with_capacity(arms.len());
                    for arm in arms {
                        let variant_index = if let Some(enum_template) =
                            self.resolution.symbol_at(arm.enum_name.span)
                        {
                            let declaration = self
                                .module
                                .enums
                                .iter()
                                .find(|decl| {
                                    self.resolution.symbol_at(decl.name.span) == Some(enum_template)
                                })
                                .ok_or_else(|| {
                                    self.internal(
                                        arm.enum_name.span,
                                        "missing generic enum declaration",
                                    )
                                })?;
                            declaration
                                .variants
                                .iter()
                                .position(|variant| variant.name.name == arm.variant.name)
                                .ok_or_else(|| {
                                    self.internal(arm.variant.span, "missing generic match variant")
                                })?
                        } else {
                            let names: &[&str] = match arm.enum_name.name.as_str() {
                                "Option" => &["None", "Some"],
                                "Result" => &["Ok", "Err"],
                                "InputError" => &yom_types::INPUT_ERROR_VARIANTS,
                                "ConversionError" => &["OutOfRange"],
                                "FloatConversionError" => {
                                    yom_types::CompilerNominal::FloatConversionError.variants()
                                }
                                "JsonError" => &yom_types::JSON_ERROR_VARIANTS,
                                other => {
                                    let Some(os) = yom_types::OsEnum::ALL
                                        .into_iter()
                                        .find(|os| os.name() == other)
                                    else {
                                        return Err(self.internal(
                                            arm.enum_name.span,
                                            "missing generic enum qualifier",
                                        ));
                                    };
                                    os.variants()
                                }
                            };
                            names
                                .iter()
                                .position(|name| *name == arm.variant.name)
                                .ok_or_else(|| {
                                    self.internal(arm.variant.span, "missing generic match variant")
                                })?
                        };
                        let mut bindings = Vec::with_capacity(arm.bindings.len());
                        for binding in &arm.bindings {
                            let source = self.symbol_at(binding, "match binding")?;
                            let (fresh, slot) = request
                                .locals
                                .iter()
                                .find(|(id, _, _)| *id == source)
                                .map(|(_, fresh, slot)| (*fresh, *slot))
                                .ok_or_else(|| {
                                    self.internal(binding.span, "missing generic match binding")
                                })?;
                            let ty =
                                slot.and_then(|slot| request.resolve(slot)).ok_or_else(|| {
                                    self.internal(binding.span, "unresolved match binding type")
                                })?;
                            bindings.push(crate::HirBinding {
                                symbol: fresh,
                                name: binding.name.clone(),
                                ty,
                                span: binding.span,
                            });
                        }
                        lowered.push(crate::TemplateMatchArm {
                            variant_index,
                            variant_name: arm.variant.name.clone(),
                            bindings,
                            body: self.template_block(&arm.body, request)?,
                            pattern_span: arm.pattern_span,
                            span: arm.span,
                        });
                    }
                    TemplateStmt::Match(scrutinee, lowered)
                }
                _ => return Err(self.internal(stmt.span, "unexpected generic statement")),
            };
            statements.push((stmt.span, kind));
        }
        Ok(crate::TemplateBlock {
            span: block.span,
            statements,
        })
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

    fn symbol_at(&self, ident: &Ident, what: &str) -> Result<SymbolId, Box<Diagnostic>> {
        self.resolution.symbol_at(ident.span).ok_or_else(|| {
            self.internal(
                ident.span,
                format!("missing resolved symbol for {what} `{}`", ident.name),
            )
        })
    }

    fn symbol_type(&self, symbol: SymbolId, span: SourceSpan) -> Result<Type, Box<Diagnostic>> {
        self.type_info
            .symbol_type(symbol)
            .ok_or_else(|| self.internal(span, format!("missing checked type for symbol {symbol}")))
    }

    fn expr_type(&self, expr: &Expr) -> Result<Type, Box<Diagnostic>> {
        if !self.contract_receivers.is_empty()
            && let ExprKind::Name(name) = &expr.kind
            && let Some(id) = self.resolution.symbol_at(name.span)
        {
            let id = self
                .contract_symbol_overrides
                .get(&id)
                .copied()
                .unwrap_or(id);
            if let Some(&symbol) = self.contract_receivers.get(&id) {
                return Ok(Type::Struct(symbol));
            }
        }
        match (self.type_info.expr_type(expr.span), self.invariant_instance) {
            (Some(Type::Struct(id)), Some((template, instance))) if id == template => {
                Ok(Type::Struct(instance))
            }
            (Some(ty), _) if !ty.is_error() => Ok(ty),
            (Some(_), _) => Err(self.internal(
                expr.span,
                "cannot lower an expression with the error recovery type",
            )),
            (None, _) => Err(self.internal(
                expr.span,
                format!(
                    "missing checked type for expression at bytes {}..{}",
                    expr.span.start(),
                    expr.span.end()
                ),
            )),
        }
    }

    fn lower_struct_decl(
        &mut self,
        structure: &StructDecl,
        symbol: SymbolId,
    ) -> Result<HirStruct, Box<Diagnostic>> {
        let info = self
            .type_info
            .struct_by_symbol(symbol)
            .cloned()
            .ok_or_else(|| {
                self.internal(
                    structure.name.span,
                    format!("missing struct info for `{}`", structure.name.name),
                )
            })?;
        let mut fields = Vec::with_capacity(structure.fields.len());
        for (index, field) in structure.fields.iter().enumerate() {
            let field_info = info
                .fields
                .get(index)
                .ok_or_else(|| self.internal(field.span, "missing checked field metadata"))?;
            let default = field
                .default
                .as_ref()
                .map(|expr| self.lower_expr(expr))
                .transpose()?;
            fields.push(HirField {
                name: field.name.name.clone(),
                ty: field_info.ty,
                offset: field_info.offset,
                default,
                span: field.span,
            });
        }
        let mut invariants = Vec::with_capacity(structure.invariants.len());
        self.invariant_instance = info.template.map(|template| (template, symbol));
        for invariant in &structure.invariants {
            let self_symbol = self.resolution.symbol_at(invariant.span);
            let expr = self.lower_expr(&invariant.expr)?;
            invariants.push(HirInvariant {
                self_symbol,
                expr,
                span: invariant.span,
            });
        }
        self.invariant_instance = None;
        let mut methods = Vec::with_capacity(structure.methods.len());
        for method in &structure.methods {
            methods.push(self.symbol_at(&method.name, "method")?);
        }
        Ok(HirStruct {
            is_specialization: info.template.is_some(),
            symbol,
            name: info.name,
            is_pub: structure.is_pub,
            fields,
            invariants,
            methods,
            is_resource: info.is_resource,
            destruction_hook: info.close_symbol,
            copyable: info.copyable,
            collection: info.collection,
            layout: info.layout,
            span: structure.span,
        })
    }

    fn lower_enum_decl(&mut self, enumeration: &EnumDecl) -> Result<HirEnum, Box<Diagnostic>> {
        let symbol = self.symbol_at(&enumeration.name, "enum")?;
        let info = self
            .type_info
            .enum_by_symbol(symbol)
            .cloned()
            .ok_or_else(|| {
                self.internal(
                    enumeration.name.span,
                    format!("missing enum info for `{}`", enumeration.name.name),
                )
            })?;
        let mut variants = Vec::with_capacity(info.variants.len());
        for variant in &info.variants {
            let mut payload = Vec::with_capacity(variant.payload.len());
            for field in &variant.payload {
                payload.push(HirEnumField {
                    ty: field.ty,
                    offset: field.offset,
                    span: field.span,
                });
            }
            variants.push(HirEnumVariant {
                name: variant.name.clone(),
                discriminant: variant.discriminant,
                payload,
                span: variant.span,
            });
        }
        Ok(HirEnum {
            is_specialization: false,
            symbol,
            name: enumeration.name.name.clone(),
            is_pub: enumeration.is_pub,
            variants,
            copyable: info.copyable,
            payload_offset: info.payload_offset,
            layout: info.layout,
            span: enumeration.span,
        })
    }

    /// Only adopt a specialization of this resolved declaration.
    fn concrete_enum(&self, declaration: SymbolId, ty: Type) -> SymbolId {
        if let Type::Enum(id) = ty
            && self.type_info.enum_by_symbol(id).and_then(|e| e.template) == Some(declaration)
        {
            return id;
        }
        declaration
    }

    /// Returns `(enum symbol, variant index)` when `object.field` is an
    /// enum construction (`Enum.Variant`), else `None`. Fallback
    /// `Option.Some`/`Option.None` and `Result.Ok`/`Result.Err`
    /// constructions (ADR-016) carry no resolved symbol for the
    /// qualifier name; their specialization is the checked type of
    /// the whole construction expression (`ty`), which the checker
    /// interned from the payload/expected type.
    fn enum_construction(
        &self,
        object: &Expr,
        field: &Ident,
        ty: Type,
    ) -> Option<Result<(SymbolId, usize), Box<Diagnostic>>> {
        let ExprKind::Name(ident) = &object.kind else {
            return None;
        };
        let symbol = match self.resolution.symbol_at(ident.span) {
            Some(symbol) => {
                let is_enum = self
                    .resolution
                    .symbols()
                    .get(symbol)
                    .is_some_and(|entry| entry.kind == SymbolKind::Enum);
                if !is_enum {
                    return None;
                }
                self.concrete_enum(symbol, ty)
            }
            None => {
                // Only the matching interned specialization may be
                // adopted from `ty`: an `Option[...]` type behind a
                // `Result` qualifier (or vice versa) is inconsistent
                // checked input and must fail closed below as an
                // internal error, never silently lower as the wrong
                // enum. Checker-accepted fallback constructions always
                // carry their own specialization name.
                // `InputError` (ADR-020) and `JsonError` (ADR-030)
                // adopt only the exact synthesized type;
                // `Option`/`Result` adopt their own checked
                // specialization by name prefix.
                let name_matches = |info_name: &str| match ident.name.as_str() {
                    "InputError" => info_name == "InputError",
                    "ConversionError" => info_name == "ConversionError",
                    "FloatConversionError" => info_name == "FloatConversionError",
                    "JsonError" => info_name == "JsonError",
                    "Option" => info_name.starts_with("Option["),
                    "Result" => info_name.starts_with("Result["),
                    name if name == info_name => matches!(
                        self.type_info.canonical_type_of(ty),
                        Some(yom_types::CanonicalType::Os(kind)) if kind.name() == name
                    ),
                    _ => false,
                };
                match ty {
                    Type::Enum(symbol)
                        if self.type_info.enum_by_symbol(symbol).is_some_and(|info| {
                            info.template.is_none() && name_matches(&info.name)
                        }) =>
                    {
                        symbol
                    }
                    _ => return None,
                }
            }
        };
        let index = self.type_info.enum_by_symbol(symbol).and_then(|info| {
            info.variants
                .iter()
                .position(|variant| variant.name == field.name)
        });
        Some(match index {
            Some(index) => Ok((symbol, index)),
            None => Err(self.internal(
                field.span,
                format!("missing enum variant `{}` in HIR lowering", field.name),
            )),
        })
    }

    /// Returns `(symbol, Ok index, Err index, Err payload type)` when
    /// `ty` is a compiler-known `Result[T, E]` specialization
    /// (P3.10), failing closed as an internal error on any other type:
    /// HIR lowering runs only on checker-accepted programs, where a
    /// propagation operand and its enclosing return are both such
    /// specializations with identical canonical error payloads.
    fn result_specialization(
        &self,
        ty: Type,
        span: SourceSpan,
        what: &str,
    ) -> Result<(SymbolId, usize, usize, Type), Box<Diagnostic>> {
        let Type::Enum(symbol) = ty else {
            return Err(self.internal(
                span,
                format!("{what} has non-enum type `{ty}` in HIR lowering"),
            ));
        };
        let info = self.type_info.enum_by_symbol(symbol).ok_or_else(|| {
            self.internal(
                span,
                format!("missing enum metadata for {what} in HIR lowering"),
            )
        })?;
        if info.template.is_some() || !info.name.starts_with("Result[") {
            return Err(self.internal(
                span,
                format!(
                    "{what} type `{}` is not a `Result` specialization",
                    info.name
                ),
            ));
        }
        let index_of = |variant_name: &str| {
            info.variants
                .iter()
                .position(|variant| variant.name == variant_name)
                .ok_or_else(|| {
                    self.internal(
                        span,
                        format!(
                            "`Result` specialization `{}` has no `{variant_name}` variant",
                            info.name
                        ),
                    )
                })
        };
        let ok_variant = index_of("Ok")?;
        let err_variant = index_of("Err")?;
        let err_ty = info
            .variants
            .get(err_variant)
            .and_then(|variant| variant.payload.first())
            .map(|field| field.ty)
            .ok_or_else(|| {
                self.internal(
                    span,
                    format!(
                        "`Result` specialization `{}` has a payload-free `Err` variant",
                        info.name
                    ),
                )
            })?;
        Ok((symbol, ok_variant, err_variant, err_ty))
    }

    /// Returns the placeholder symbol recorded for `qualifier.export`
    /// when `object` resolved to an import qualifier (ADR-015), or
    /// `None` for an ordinary member call.
    fn module_call_target(
        &self,
        object: &Expr,
        field: &Ident,
    ) -> Option<Result<SymbolId, Box<Diagnostic>>> {
        let ExprKind::Name(ident) = &object.kind else {
            return None;
        };
        let symbol = self.resolution.symbol_at(ident.span)?;
        let is_module = self
            .resolution
            .symbols()
            .get(symbol)
            .is_some_and(|entry| entry.kind == SymbolKind::Module);
        if !is_module {
            return None;
        }
        let placeholder = self
            .resolution
            .symbol_at(field.span)
            .filter(|target| self.resolution.external_function(*target).is_some());
        Some(match placeholder {
            Some(symbol) => Ok(symbol),
            None => Err(self.internal(
                field.span,
                format!(
                    "missing resolved export for module member `{}` in HIR lowering",
                    field.name
                ),
            )),
        })
    }

    /// Returns the caller-location assertion target for a placeholder
    /// symbol denoting a bundled `std.testing` assertion (ADR-027,
    /// P3.40), keyed by the resolved external identity recorded at
    /// resolution time (module path plus export name), never by the
    /// written spelling or the placeholder's local symbol number.
    /// Every other function — including a user function or another
    /// module's export with the same name — returns `None` and keeps
    /// ordinary function dispatch.
    fn testing_assert_target(&self, symbol: SymbolId) -> Option<CallTarget> {
        let external = self.resolution.external_function(symbol)?;
        if external.module_path.len() != 2
            || external.module_path[0] != "std"
            || external.module_path[1] != "testing"
        {
            return None;
        }
        match external.name.as_str() {
            "assert_eq_int" => Some(CallTarget::AssertEqInt),
            "assert_ne_int" => Some(CallTarget::AssertNeInt),
            _ => None,
        }
    }

    fn lower_function(
        &mut self,
        function: &Function,
        self_struct: Option<SymbolId>,
        struct_name: Option<&str>,
    ) -> Result<HirFunction, Box<Diagnostic>> {
        let symbol = self.symbol_at(&function.name, "function")?;
        let return_type = self.type_info.function_return_type(symbol).ok_or_else(|| {
            self.internal(
                function.name.span,
                format!("missing return type for function `{}`", function.name.name),
            )
        })?;
        let mut params = Vec::new();
        if let Some(receiver) = function.receiver {
            let receiver_symbol = self
                .resolution
                .symbol_at(receiver.span)
                .ok_or_else(|| self.internal(receiver.span, "missing receiver symbol"))?;
            let receiver_ty = self
                .type_info
                .symbol_type(receiver_symbol)
                .or_else(|| self_struct.map(Type::Struct))
                .ok_or_else(|| self.internal(receiver.span, "missing receiver type"))?;
            params.push(HirParam {
                symbol: receiver_symbol,
                name: "self".to_owned(),
                mode: match receiver.mode {
                    ReceiverMode::Mut => ParamMode::MutReceiver,
                    ReceiverMode::Value => ParamMode::Read,
                },
                ty: receiver_ty,
                span: receiver.span,
            });
        }
        for param in &function.params {
            let param_symbol = self.symbol_at(&param.name, "parameter")?;
            let ty = self.symbol_type(param_symbol, param.name.span)?;
            params.push(HirParam {
                symbol: param_symbol,
                name: param.name.name.clone(),
                mode: param.mode,
                ty,
                span: param.span,
            });
        }
        let result_symbol = self
            .type_info
            .effective_contracts(symbol)
            .and_then(|contracts| contracts.result_symbol)
            .or_else(|| self.result_symbol(function));
        let mut concrete_receivers = Vec::new();
        for param in &function.params {
            if let Some(id) = self.resolution.symbol_at(param.name.span)
                && let Some(Type::Struct(receiver)) = self.type_info.symbol_type(id)
            {
                self.contract_receivers.insert(id, receiver);
                concrete_receivers.push(id);
            }
        }
        if let Some(id) = result_symbol
            && let Type::Struct(receiver) = return_type
        {
            self.contract_receivers.insert(id, receiver);
            concrete_receivers.push(id);
        }
        let contracts = self.lower_contracts(function, symbol, Some(return_type));
        for id in concrete_receivers {
            self.contract_receivers.remove(&id);
        }
        let contracts = contracts?;
        let previous_return = self.propagation_return.replace(return_type);
        let body_result = self.lower_block(&function.body);
        self.propagation_return = previous_return;
        let body = body_result?;
        let name = if let Some(struct_name) = struct_name {
            format!("{struct_name}.{}", function.name.name)
        } else {
            function.name.name.clone()
        };
        // ADR-021: a function is a destruction hook exactly when it is
        // the checked close hook of its owner resource (identity from
        // the checker, never the `close` spelling).
        let destruction_hook_for = self_struct.filter(|owner| {
            self.type_info
                .struct_by_symbol(*owner)
                .is_some_and(|info| info.is_resource && info.close_symbol == Some(symbol))
        });
        Ok(HirFunction {
            symbol,
            name,
            is_pub: function.is_pub,
            receiver: function.receiver.map(|receiver| receiver.mode),
            owner_struct: self_struct,
            destruction_hook_for,
            params,
            return_type,
            contracts,
            result_symbol,
            body,
            span: function.span,
        })
    }

    fn result_symbol(&self, function: &Function) -> Option<SymbolId> {
        function
            .contracts
            .iter()
            .find_map(|clause| collect_result_symbol(&clause.expr, self.resolution))
    }

    fn lower_contracts(
        &mut self,
        function: &Function,
        symbol: SymbolId,
        return_type: Option<Type>,
    ) -> Result<Vec<HirContractClause>, Box<Diagnostic>> {
        let declaration_symbol = self.symbol_at(&function.name, "contract declaration")?;
        if let Some(effective) = self
            .type_info
            .effective_contracts(declaration_symbol)
            .cloned()
        {
            let mut contracts = Vec::with_capacity(effective.clauses.len());
            for (ordinal, inherited) in effective.clauses.iter().enumerate() {
                self.contract_symbol_overrides =
                    inherited.symbol_overrides.iter().copied().collect();
                let lowered =
                    self.lower_contract_clause(&inherited.clause, ordinal, symbol, return_type);
                self.contract_symbol_overrides.clear();
                contracts.push(lowered?);
            }
            return Ok(contracts);
        }
        let mut contracts = Vec::with_capacity(function.contracts.len());
        for (ordinal, clause) in function.contracts.iter().enumerate() {
            contracts.push(self.lower_contract_clause(clause, ordinal, symbol, return_type)?);
        }
        Ok(contracts)
    }

    fn lower_contract_clause(
        &mut self,
        clause: &ContractClause,
        ordinal: usize,
        symbol: SymbolId,
        return_type: Option<Type>,
    ) -> Result<HirContractClause, Box<Diagnostic>> {
        let expr = self.lower_expr(&clause.expr)?;
        // Guarded `ensures` selector (P3.32, ADR-025): the checker
        // has already rejected unknown tags and non-`Result`
        // returns with `E2027`, so re-adopt the return
        // specialization fail-closed (exactly like `?`
        // propagation) and carry its symbol as selector metadata
        // for MIR dispatch and module-merge relocation.
        let selector = match &clause.selector {
            None => None,
            Some(selector) => {
                let return_type = return_type
                    .ok_or_else(|| self.internal(selector.span, "unsupported generic selector"))?;
                if clause.kind != ContractKind::Ensures {
                    return Err(self.internal(
                        selector.span,
                        "outcome selector on a non-`ensures` clause in checked AST",
                    ));
                }
                let tag = match selector.tag.name.as_str() {
                    "Ok" => HirResultTag::Ok,
                    "Err" => HirResultTag::Err,
                    other => {
                        return Err(self.internal(
                            selector.span,
                            format!("unknown `Result` selector tag `{other}` in checked AST"),
                        ));
                    }
                };
                let (enum_symbol, _, _, _) = self.result_specialization(
                    return_type,
                    selector.span,
                    "guarded `ensures` return",
                )?;
                Some(HirContractSelector {
                    tag,
                    enum_symbol,
                    span: selector.span,
                })
            }
        };
        Ok(HirContractClause {
            owner: symbol,
            ordinal,
            kind: clause.kind,
            selector,
            expr,
            span: clause.span,
        })
    }

    fn lower_test(&mut self, test: &Test) -> Result<HirTest, Box<Diagnostic>> {
        let body = self.lower_block(&test.body)?;
        Ok(HirTest {
            name: test.name.clone(),
            body,
            span: test.span,
        })
    }

    fn lower_block(&mut self, block: &Block) -> Result<HirBlock, Box<Diagnostic>> {
        let mut statements = Vec::with_capacity(block.statements.len());
        for statement in &block.statements {
            statements.push(self.lower_statement(statement)?);
        }
        Ok(HirBlock {
            statements,
            span: block.span,
        })
    }

    fn lower_loop_invariants(
        &mut self,
        invariants: &[yom_ast::InvariantClause],
    ) -> Result<Vec<HirInvariant>, Box<Diagnostic>> {
        invariants
            .iter()
            .map(|invariant| {
                Ok(HirInvariant {
                    self_symbol: None,
                    expr: self.lower_expr(&invariant.expr)?,
                    span: invariant.span,
                })
            })
            .collect()
    }

    fn lower_statement(&mut self, statement: &Stmt) -> Result<HirStmt, Box<Diagnostic>> {
        let kind = match &statement.kind {
            StmtKind::Let {
                mutable,
                name,
                value,
                ..
            } => {
                let symbol = self.symbol_at(name, "binding")?;
                let ty = self.symbol_type(symbol, name.span)?;
                let value = value
                    .as_ref()
                    .map(|value| self.lower_expr(value))
                    .transpose()?;
                HirStmtKind::Let {
                    symbol,
                    name: name.name.clone(),
                    mutable: *mutable,
                    ty,
                    value,
                }
            }
            StmtKind::Assign { target, op, value } => {
                let lowered_target = self.lower_lvalue(target)?;
                let target_ty = self
                    .type_info
                    .expr_type(target.span)
                    .filter(|ty| !ty.is_error())
                    .or_else(|| match &lowered_target {
                        HirLValue::Local(symbol) => self.type_info.symbol_type(*symbol),
                        HirLValue::Field {
                            struct_symbol,
                            field_index,
                            ..
                        } => self
                            .type_info
                            .struct_by_symbol(*struct_symbol)
                            .and_then(|info| info.fields.get(*field_index))
                            .map(|field| field.ty),
                        HirLValue::Index { object, .. } => self
                            .type_info
                            .expr_type(object.span)
                            .and_then(|ty| match ty {
                                Type::Array { element, .. } => Some(element.to_type()),
                                _ => None,
                            }),
                    })
                    .unwrap_or(Type::Error);
                let value = self.lower_expr(value)?;
                HirStmtKind::Assign {
                    target: lowered_target,
                    target_ty,
                    op: *op,
                    value,
                }
            }
            StmtKind::Expr(expr) => HirStmtKind::Expr(self.lower_expr(expr)?),
            StmtKind::Return { value } => HirStmtKind::Return {
                value: value
                    .as_ref()
                    .map(|expr| self.lower_expr(expr))
                    .transpose()?,
            },
            StmtKind::Assert { condition } => HirStmtKind::Assert {
                condition: self.lower_expr(condition)?,
            },
            StmtKind::If {
                condition,
                then_block,
                else_block,
            } => HirStmtKind::If {
                condition: self.lower_expr(condition)?,
                then_block: self.lower_block(then_block)?,
                else_block: else_block
                    .as_ref()
                    .map(|block| self.lower_block(block))
                    .transpose()?,
            },
            StmtKind::For {
                name,
                binding_mutable,
                move_source,
                source,
                invariants,
                body,
            } => {
                let symbol = self.symbol_at(name, "loop binding")?;
                let binding_type = self.symbol_type(symbol, name.span)?;
                let info = self
                    .type_info
                    .for_source(statement.span)
                    .ok_or_else(|| self.internal(statement.span, "missing checked for source"))?;
                let access = if *move_source {
                    HirForAccess::Owned
                } else if *binding_mutable {
                    HirForAccess::Mut
                } else {
                    HirForAccess::Read
                };
                let source = match source {
                    yom_ast::ForSource::Range { start, end } => HirForSource::Range {
                        ty: info.item,
                        start: Box::new(self.lower_expr(start)?),
                        end: Box::new(self.lower_expr(end)?),
                    },
                    yom_ast::ForSource::Value(value) => {
                        let lowered = self.lower_expr(value)?;
                        match info.kind {
                            ForSourceKind::Array => {
                                let Type::Array { length, .. } = lowered.ty else {
                                    return Err(self.internal(
                                        statement.span,
                                        "for array source type changed",
                                    ));
                                };
                                HirForSource::Array {
                                    length,
                                    value: Box::new(lowered),
                                }
                            }
                            ForSourceKind::List => HirForSource::List {
                                value: Box::new(lowered),
                            },
                            ForSourceKind::MapKeys => HirForSource::MapKeys {
                                value: Box::new(lowered),
                            },
                            ForSourceKind::Set => HirForSource::Set {
                                value: Box::new(lowered),
                            },
                            ForSourceKind::Iterator => HirForSource::Iterator {
                                item: info.item,
                                next_method: info.next_method.ok_or_else(|| {
                                    self.internal(statement.span, "missing Iterator.next method")
                                })?,
                                option_type: info.option_type.ok_or_else(|| {
                                    self.internal(
                                        statement.span,
                                        "missing Option shell for Iterator",
                                    )
                                })?,
                                value: Box::new(lowered),
                            },
                            ForSourceKind::Range => {
                                return Err(self.internal(
                                    statement.span,
                                    "range metadata without range syntax",
                                ));
                            }
                        }
                    }
                };
                HirStmtKind::For {
                    symbol,
                    name: name.name.clone(),
                    binding_type,
                    binding_mutable: *binding_mutable,
                    access,
                    source,
                    invariants: self.lower_loop_invariants(invariants)?,
                    body: self.lower_block(body)?,
                }
            }
            StmtKind::With { name, value, body } => {
                let symbol = self.symbol_at(name, "scoped binding")?;
                let ty = self.symbol_type(symbol, name.span)?;
                HirStmtKind::With {
                    symbol,
                    name: name.name.clone(),
                    ty,
                    value: self.lower_expr(value)?,
                    body: self.lower_block(body)?,
                }
            }
            StmtKind::While {
                condition,
                invariants,
                body,
            } => HirStmtKind::While {
                condition: self.lower_expr(condition)?,
                invariants: self.lower_loop_invariants(invariants)?,
                body: self.lower_block(body)?,
            },
            StmtKind::Match { scrutinee, arms } => {
                let scrutinee = self.lower_expr(scrutinee)?;
                let mut lowered_arms = Vec::with_capacity(arms.len());
                for arm in arms {
                    // Fallback `Option`/`Result` qualifiers carry no
                    // resolved symbol at all (ADR-016); the matched
                    // specialization is the scrutinee's checked enum
                    // type. A resolved
                    // symbol is taken only when it is an enum: a
                    // non-enum shadow (parameter/local named like the
                    // enum) is checker-rejected `E2022` before lowering,
                    // so reaching it here means inconsistent inputs and
                    // fails closed as an internal error rather than
                    // silently adopting the shadowed symbol.
                    let enum_symbol = match self.resolution.symbol_at(arm.enum_name.span) {
                        Some(symbol)
                            if self
                                .resolution
                                .symbols()
                                .get(symbol)
                                .is_some_and(|entry| entry.kind == SymbolKind::Enum) =>
                        {
                            self.concrete_enum(symbol, scrutinee.ty)
                        }
                        Some(symbol) => {
                            return Err(self.internal(
                                arm.enum_name.span,
                                format!(
                                    "match arm enum qualifier resolved to non-enum symbol {symbol}"
                                ),
                            ));
                        }
                        None => match scrutinee.ty {
                            Type::Enum(symbol) => symbol,
                            _ => {
                                return Err(self.internal(
                                    arm.enum_name.span,
                                    "missing resolved symbol for match arm enum",
                                ));
                            }
                        },
                    };
                    let variant_index = self
                        .type_info
                        .enum_by_symbol(enum_symbol)
                        .and_then(|info| {
                            info.variants
                                .iter()
                                .position(|variant| variant.name == arm.variant.name)
                        })
                        .ok_or_else(|| {
                            self.internal(
                                arm.variant.span,
                                format!(
                                    "match arm variant `{}` not found in enum {enum_symbol}",
                                    arm.variant.name
                                ),
                            )
                        })?;
                    let mut bindings = Vec::with_capacity(arm.bindings.len());
                    for binding in &arm.bindings {
                        let symbol = self.symbol_at(binding, "match binding")?;
                        let ty = self.symbol_type(symbol, binding.span)?;
                        bindings.push(crate::HirBinding {
                            symbol,
                            name: binding.name.clone(),
                            ty,
                            span: binding.span,
                        });
                    }
                    lowered_arms.push(crate::HirMatchArm {
                        enum_symbol,
                        variant_index,
                        variant_name: arm.variant.name.clone(),
                        bindings,
                        body: self.lower_block(&arm.body)?,
                        pattern_span: arm.pattern_span,
                        span: arm.span,
                    });
                }
                HirStmtKind::Match {
                    scrutinee,
                    arms: lowered_arms,
                }
            }
            StmtKind::Break => HirStmtKind::Break,
            StmtKind::Continue => HirStmtKind::Continue,
        };
        Ok(HirStmt {
            kind,
            span: statement.span,
        })
    }

    fn lower_expr(&mut self, expr: &Expr) -> Result<HirExpr, Box<Diagnostic>> {
        let ty = self.expr_type(expr)?;
        let kind = match &expr.kind {
            ExprKind::IntLit(value) => {
                HirExprKind::Literal(self.integer_literal(*value, ty, expr.span)?)
            }
            ExprKind::FloatLit(value) => {
                HirExprKind::Literal(self.float_literal(*value, ty, expr.span)?)
            }
            ExprKind::BoolLit(value) => HirExprKind::Literal(ConstValue::Bool(*value)),
            ExprKind::StringLit(value) => HirExprKind::Literal(ConstValue::String(value.clone())),
            ExprKind::Name(ident) => {
                let resolved = self.symbol_at(ident, "name")?;
                let symbol = self
                    .contract_symbol_overrides
                    .get(&resolved)
                    .copied()
                    .unwrap_or(resolved);
                match self
                    .resolution
                    .symbols()
                    .get(symbol)
                    .map(|symbol| symbol.kind)
                {
                    Some(SymbolKind::Local | SymbolKind::Parameter | SymbolKind::Result) => {
                        HirExprKind::Local(*self.instance_locals.get(&symbol).unwrap_or(&symbol))
                    }
                    Some(SymbolKind::Function | SymbolKind::Builtin) => {
                        HirExprKind::FunctionRef(symbol)
                    }
                    Some(
                        SymbolKind::Struct
                        | SymbolKind::Enum
                        | SymbolKind::Trait
                        | SymbolKind::Method
                        | SymbolKind::TraitMethod
                        | SymbolKind::Module,
                    ) => {
                        return Err(self.internal(
                            ident.span,
                            format!("`{}` is not a value in HIR lowering", ident.name),
                        ));
                    }
                    None => {
                        return Err(self.internal(
                            ident.span,
                            format!("missing symbol record for `{}`", ident.name),
                        ));
                    }
                }
            }
            ExprKind::Unary { op, operand } => {
                if *op == UnaryOp::Neg
                    && let ExprKind::IntLit(magnitude) = &operand.kind
                {
                    let value = self.negative_integer_literal(*magnitude, ty, expr.span)?;
                    HirExprKind::Literal(value)
                } else {
                    HirExprKind::Unary {
                        op: *op,
                        operand: Box::new(self.lower_expr(operand)?),
                    }
                }
            }
            ExprKind::Binary { op, left, right } => HirExprKind::Binary {
                op: *op,
                left: Box::new(self.lower_expr(left)?),
                right: Box::new(self.lower_expr(right)?),
            },
            ExprKind::Call { callee, args, .. } => {
                if let Some(row) = self.type_info.conversion(expr.span) {
                    HirExprKind::Call {
                        target: CallTarget::Convert(row),
                        args: vec![self.lower_expr(&args[0])?],
                    }
                } else if let Some(call) = self.type_info.collection_call(expr.span).cloned() {
                    let mut lowered_args = Vec::new();
                    if call.op != CollectionOp::New {
                        if let ExprKind::Member { object, .. } = &callee.kind {
                            lowered_args.push(self.lower_expr(object)?);
                        } else {
                            return Err(self
                                .internal(expr.span, "collection method call without a receiver"));
                        }
                    }
                    for arg in args {
                        lowered_args.push(self.lower_expr(arg)?);
                    }
                    HirExprKind::Call {
                        target: CallTarget::Collection {
                            op: call.op,
                            hash: call.hash_method,
                            equals: call.equals_method,
                            copy_a: call.copy_a,
                            copy_b: call.copy_b,
                        },
                        args: lowered_args,
                    }
                } else if let ExprKind::Member { object, field } = &callee.kind
                    && let Some(construction) = self.enum_construction(object, field, ty)
                {
                    let (enum_symbol, variant_index) = construction?;
                    let mut lowered_args = Vec::with_capacity(args.len());
                    for arg in args {
                        lowered_args.push(self.lower_expr(arg)?);
                    }
                    HirExprKind::EnumLit {
                        enum_symbol,
                        variant_index,
                        args: lowered_args,
                    }
                } else if let ExprKind::Member { object, field } = &callee.kind
                    && let Some(target) = self.module_call_target(object, field)
                {
                    let target = target?;
                    // `qualifier.export(args...)` is an ordinary direct
                    // call to the exported function (ADR-015): the module
                    // qualifier is not a receiver and contributes no
                    // argument, so evaluation order and ownership are
                    // exactly those of the written arguments. The two
                    // bundled `std.testing` assertions are the one
                    // exception (ADR-027, P3.40): dispatched by the
                    // resolved external identity, they lower to the
                    // caller-location assertion targets below while
                    // keeping the written arguments and call span.
                    let target = match self.foreign_targets.get(&target) {
                        Some(id) => CallTarget::Foreign(*id),
                        None => self
                            .testing_assert_target(target)
                            .unwrap_or(CallTarget::Function(target)),
                    };
                    let mut lowered_args = Vec::with_capacity(args.len());
                    for arg in args {
                        lowered_args.push(self.lower_expr(arg)?);
                    }
                    HirExprKind::Call {
                        target,
                        args: lowered_args,
                    }
                } else if let ExprKind::Member { object, .. } = &callee.kind {
                    let method_symbol = self
                        .type_info
                        .method_target(expr.span)
                        .ok_or_else(|| self.internal(expr.span, "missing method call target"))?;
                    let mut lowered_args = Vec::with_capacity(args.len() + 1);
                    lowered_args.push(self.lower_expr(object)?);
                    for arg in args {
                        lowered_args.push(self.lower_expr(arg)?);
                    }
                    HirExprKind::Call {
                        target: CallTarget::Function(method_symbol),
                        args: lowered_args,
                    }
                } else if let Some(display_target) = self.type_info.display_target(expr.span) {
                    let method = HirExpr {
                        kind: HirExprKind::Call {
                            target: CallTarget::Function(display_target),
                            args: vec![self.lower_expr(&args[0])?],
                        },
                        ty: Type::Primitive(Primitive::String),
                        span: expr.span,
                    };
                    let print =
                        matches!(&callee.kind, ExprKind::Name(name) if name.name == "print");
                    if print {
                        HirExprKind::Call {
                            target: CallTarget::Print,
                            args: vec![method],
                        }
                    } else {
                        method.kind
                    }
                } else {
                    let target = match self.type_info.generic_target(expr.span) {
                        Some(symbol) => CallTarget::Function(symbol),
                        None => self.lower_call_target(callee)?,
                    };
                    let mut lowered_args = Vec::with_capacity(args.len());
                    for arg in args {
                        lowered_args.push(self.lower_expr(arg)?);
                    }
                    HirExprKind::Call {
                        target,
                        args: lowered_args,
                    }
                }
            }
            ExprKind::Member { object, field } => {
                if let Some(construction) = self.enum_construction(object, field, ty) {
                    let (enum_symbol, variant_index) = construction?;
                    HirExprKind::EnumLit {
                        enum_symbol,
                        variant_index,
                        args: Vec::new(),
                    }
                } else {
                    let lowered_object = self.lower_expr(object)?;
                    let (struct_symbol, field_index) = self.member_metadata(object, field)?;
                    HirExprKind::Member {
                        object: Box::new(lowered_object),
                        field: field.name.clone(),
                        struct_symbol,
                        field_index,
                    }
                }
            }
            ExprKind::Index { object, index } => HirExprKind::Index {
                object: Box::new(self.lower_expr(object)?),
                index: Box::new(self.lower_expr(index)?),
            },
            ExprKind::StructLit {
                type_name, fields, ..
            } => {
                let Type::Struct(symbol) = ty else {
                    return Err(self.internal(type_name.span, "missing struct literal type"));
                };
                let info = self
                    .type_info
                    .struct_by_symbol(symbol)
                    .cloned()
                    .ok_or_else(|| {
                        self.internal(
                            type_name.span,
                            format!("missing struct metadata for `{}`", type_name.name),
                        )
                    })?;
                let declaration = self
                    .module
                    .structs
                    .iter()
                    .find(|structure| structure.name.name == type_name.name)
                    .cloned()
                    .ok_or_else(|| self.internal(type_name.span, "missing struct declaration"))?;
                // ADR-008 evaluation order: explicit initializers are
                // evaluated once, left to right as written, then only the
                // omitted fields' defaults, once each in declaration order.
                // Each entry still carries its declaration index, so storage
                // layout, ownership/drop handling and the invariant checks
                // MIR emits after every field store are unchanged; only the
                // order in which MIR evaluates the initializers changes.
                let mut ordered: Vec<(usize, Expr)> = Vec::with_capacity(info.fields.len());
                for field in fields {
                    let index = info
                        .fields
                        .iter()
                        .position(|field_info| field_info.name == field.name.name)
                        .ok_or_else(|| {
                            self.internal(
                                field.name.span,
                                format!(
                                    "missing field `{}` on struct `{}`",
                                    field.name.name, type_name.name
                                ),
                            )
                        })?;
                    if ordered.iter().any(|(existing, _)| *existing == index) {
                        return Err(self.internal(
                            field.name.span,
                            format!(
                                "duplicate initializer for field `{}` on struct `{}`",
                                field.name.name, type_name.name
                            ),
                        ));
                    }
                    ordered.push((index, field.value.clone()));
                }
                for (index, field_info) in info.fields.iter().enumerate() {
                    if fields
                        .iter()
                        .any(|field| field.name.name == field_info.name)
                    {
                        continue;
                    }
                    let default = declaration
                        .fields
                        .get(index)
                        .and_then(|field| field.default.clone())
                        .ok_or_else(|| {
                            self.internal(
                                type_name.span,
                                format!("missing initializer for field `{}`", field_info.name),
                            )
                        })?;
                    ordered.push((index, default));
                }
                let mut declarations = Vec::with_capacity(ordered.len());
                for (index, value_expr) in &ordered {
                    declarations.push((*index, self.lower_expr(value_expr)?));
                }
                HirExprKind::StructLit {
                    struct_symbol: info.symbol,
                    fields: declarations,
                }
            }
            ExprKind::ArrayLit(elements) => {
                let mut lowered = Vec::with_capacity(elements.len());
                for element in elements {
                    lowered.push(self.lower_expr(element)?);
                }
                HirExprKind::ArrayLit(lowered)
            }
            ExprKind::ArrayRepeat { value, count } => HirExprKind::ArrayRepeat {
                value: Box::new(self.lower_expr(value)?),
                count: *count,
            },
            ExprKind::Old(inner) => HirExprKind::Old(Box::new(self.lower_expr(inner)?)),
            ExprKind::MutArg(inner) => HirExprKind::MutArg(Box::new(self.lower_expr(inner)?)),
            ExprKind::MoveArg(inner) => HirExprKind::MoveArg(Box::new(self.lower_expr(inner)?)),
            ExprKind::Propagate(operand) => {
                let operand_ty = self
                    .type_info
                    .expr_type(operand.span)
                    .filter(|operand_ty| !operand_ty.is_error())
                    .ok_or_else(|| {
                        self.internal(operand.span, "missing checked type for `?` operand")
                    })?;
                let (operand_enum, ok_variant, err_variant, operand_err_ty) =
                    self.result_specialization(operand_ty, operand.span, "`?` operand")?;
                let return_ty = self.propagation_return.ok_or_else(|| {
                    self.internal(expr.span, "`?` propagation outside a function body")
                })?;
                let (return_enum, _, return_err_variant, return_err_ty) =
                    self.result_specialization(return_ty, expr.span, "enclosing return")?;
                if operand_err_ty != return_err_ty {
                    return Err(self.internal(
                        expr.span,
                        "`?` operand and enclosing return error types differ",
                    ));
                }
                HirExprKind::Propagate {
                    operand: Box::new(self.lower_expr(operand)?),
                    operand_enum,
                    ok_variant,
                    err_variant,
                    return_enum,
                    return_err_variant,
                }
            }
        };
        Ok(HirExpr {
            kind,
            ty,
            span: expr.span,
        })
    }

    fn member_metadata(
        &self,
        object: &Expr,
        field: &Ident,
    ) -> Result<(SymbolId, usize), Box<Diagnostic>> {
        let object_ty = self.expr_type(object)?;
        let Type::Struct(struct_symbol) = object_ty else {
            return Err(self.internal(
                object.span,
                format!("member access on non-struct type `{object_ty}`"),
            ));
        };
        let field_index = self
            .type_info
            .struct_by_symbol(struct_symbol)
            .and_then(|info| info.fields.iter().position(|f| f.name == field.name))
            .ok_or_else(|| {
                self.internal(
                    field.span,
                    format!("missing field `{}` on struct", field.name),
                )
            })?;
        Ok((struct_symbol, field_index))
    }

    fn lower_lvalue(&mut self, target: &Expr) -> Result<HirLValue, Box<Diagnostic>> {
        match &target.kind {
            ExprKind::Name(ident) => {
                let symbol = self.symbol_at(ident, "assignment target")?;
                Ok(HirLValue::Local(symbol))
            }
            ExprKind::Member { object, field } => {
                let lowered_object = self.lower_expr(object)?;
                let (struct_symbol, field_index) = self.member_metadata(object, field)?;
                Ok(HirLValue::Field {
                    object: Box::new(lowered_object),
                    struct_symbol,
                    field_index,
                    span: target.span,
                })
            }
            ExprKind::Index { object, index } => Ok(HirLValue::Index {
                object: Box::new(self.lower_expr(object)?),
                index: Box::new(self.lower_expr(index)?),
                span: target.span,
            }),
            _ => Err(self.internal(target.span, "unsupported assignment target in HIR lowering")),
        }
    }

    fn lower_call_target(&self, callee: &Expr) -> Result<CallTarget, Box<Diagnostic>> {
        let ExprKind::Name(ident) = &callee.kind else {
            return Err(self.internal(
                callee.span,
                "call target is not a named function or builtin",
            ));
        };
        let symbol = self.symbol_at(ident, "call target")?;
        match self
            .resolution
            .symbols()
            .get(symbol)
            .map(|symbol| (symbol.kind, symbol.name.as_str()))
        {
            Some((SymbolKind::Builtin, name)) => {
                // Trusted operations (ADR-029/ADR-030, incl.
                // `__process_*`) dispatch by
                // the one descriptor table in `yom-types`, recovered
                // from the resolved builtin symbol's spelling, so no
                // second spelling or mode list lives here. A user
                // declaration of the same spelling resolves as a
                // function above and never reaches this arm.
                if let Some(op) = EnvOp::ALL
                    .into_iter()
                    .find(|op| op.trusted().name() == name)
                {
                    Ok(CallTarget::Env(op))
                } else {
                    match name {
                        "print" => Ok(CallTarget::Print),
                        "clone" => Ok(CallTarget::Clone),
                        "buffer_new" => Ok(CallTarget::BufferNew),
                        "buffer_push" => Ok(CallTarget::BufferPush),
                        "buffer_get" => Ok(CallTarget::BufferGet),
                        "buffer_len" => Ok(CallTarget::BufferLen),
                        "__write_stdout" => Ok(CallTarget::WriteStdout),
                        "__write_stderr" => Ok(CallTarget::WriteStderr),
                        "__decode_utf8" => Ok(CallTarget::DecodeUtf8),
                        "__encode_utf8" => Ok(CallTarget::EncodeUtf8),
                        "string_len" => Ok(CallTarget::StringLen),
                        "len" => Ok(CallTarget::ArrayLen),
                        "to_string" => Ok(CallTarget::IntToString),
                        "alloc_count" => Ok(CallTarget::AllocCount),
                        "free_count" => Ok(CallTarget::FreeCount),
                        "live_allocations" => Ok(CallTarget::LiveAllocations),
                        "discard_result" => Ok(CallTarget::DiscardResult),
                        "__monotonic_ns" => Ok(CallTarget::MonotonicNs),
                        "__unix_ns" => Ok(CallTarget::UnixNs),
                        "__read_line" => Ok(CallTarget::ReadLine),
                        "__byte_at" => Ok(CallTarget::StringByteAt),
                        "__slice" => Ok(CallTarget::StringSlice),
                        _ => Err(self.internal(
                            callee.span,
                            format!("unknown builtin `{name}` in HIR lowering"),
                        )),
                    }
                }
            }
            Some((SymbolKind::Function | SymbolKind::Method, _)) => {
                // Defensive parity with the qualified-call branch:
                // a placeholder symbol can only be recorded for a
                // qualified use, but dispatching by the same resolved
                // identity here keeps both spellings on one rule.
                Ok(self
                    .testing_assert_target(symbol)
                    .unwrap_or(CallTarget::Function(symbol)))
            }
            _ => Err(self.internal(
                callee.span,
                format!("call target `{}` is not callable", ident.name),
            )),
        }
    }

    fn integer_literal(
        &self,
        value: u128,
        ty: Type,
        span: SourceSpan,
    ) -> Result<ConstValue, Box<Diagnostic>> {
        match ty.as_primitive() {
            Some(primitive) if primitive.is_signed_integer() => {
                let value = i64::try_from(value).map_err(|_| {
                    self.internal(span, "signed integer literal does not fit in i64")
                })?;
                let constant = ConstValue::Int(value);
                if constant.matches_type(ty) {
                    Ok(constant)
                } else {
                    Err(self.internal(span, format!("integer literal {value} does not fit `{ty}`")))
                }
            }
            Some(primitive) if primitive.is_unsigned_integer() => {
                let value = u64::try_from(value).map_err(|_| {
                    self.internal(span, "unsigned integer literal does not fit in u64")
                })?;
                let constant = ConstValue::Uint(value);
                if constant.matches_type(ty) {
                    Ok(constant)
                } else {
                    Err(self.internal(span, format!("integer literal {value} does not fit `{ty}`")))
                }
            }
            _ => Err(self.internal(span, format!("integer literal has non-integer type `{ty}`"))),
        }
    }

    fn negative_integer_literal(
        &self,
        magnitude: u128,
        ty: Type,
        span: SourceSpan,
    ) -> Result<ConstValue, Box<Diagnostic>> {
        let Some(primitive) = ty.as_primitive() else {
            return Err(self.internal(span, "negative literal has invalid type"));
        };
        if !primitive.is_signed_integer() {
            return Err(self.internal(
                span,
                format!("negative integer literal has non-signed type `{ty}`"),
            ));
        }
        let magnitude = i128::try_from(magnitude)
            .map_err(|_| self.internal(span, "integer literal magnitude is too large"))?;
        let value = i64::try_from(-magnitude)
            .map_err(|_| self.internal(span, "negative integer literal does not fit in i64"))?;
        let constant = ConstValue::Int(value);
        if constant.matches_type(ty) {
            Ok(constant)
        } else {
            Err(self.internal(
                span,
                format!("integer literal -{magnitude} does not fit `{ty}`"),
            ))
        }
    }

    fn float_literal(
        &self,
        value: f64,
        ty: Type,
        span: SourceSpan,
    ) -> Result<ConstValue, Box<Diagnostic>> {
        match ty.as_primitive() {
            Some(Primitive::F32) => Ok(ConstValue::Float32(value as f32)),
            Some(Primitive::F64 | Primitive::Float) => Ok(ConstValue::Float64(value)),
            _ => Err(self.internal(span, format!("float literal has non-float type `{ty}`"))),
        }
    }
}
