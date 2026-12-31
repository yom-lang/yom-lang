//! Whole-program project canonicalization for cross-module user types.
//!
//! Project dependencies are merged after resolution and before type checking.
//! Each module's declarations receive a stable dotted canonical name, and
//! module-qualified references are rewritten to those names. The merged
//! program is then checked once, so generic bounds, trait implementations and
//! coherence use one symbol table.

use std::collections::{HashMap, HashSet};

use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_parser::yom_ast::*;
use yom_resolve::{Resolution, ResolutionPart, ResolvedName, SymbolId, SymbolKind};
use yom_source::SourceSpan;
use yom_types::is_reserved_type_name;

/// One project module participating in the merged whole-program check.
pub(crate) struct ProjectInput<'a> {
    /// Import path segments (`[]` for the entry module).
    pub path: Vec<String>,
    /// Whether this input is the entry module.
    pub is_entry: bool,
    /// Parsed module.
    pub module: &'a Module,
    /// Module-local name resolution.
    pub resolution: &'a Resolution,
}

/// One checked-candidate merged project module.
pub(crate) struct MergedProject {
    /// All declarations with canonical internal names and rewritten references.
    pub module: Module,
    /// Whole-program resolution with per-module local symbol ranges.
    pub resolution: Resolution,
    /// Entry test count retained for execution after dependency tests are checked.
    pub entry_test_count: usize,
    /// Declaration validation diagnostics found before checking.
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Clone)]
struct ExportInfo {
    symbol: SymbolId,
    canonical: String,
}

struct ModuleMeta {
    prefix: Option<String>,
    local_types: HashMap<String, String>,
}

pub(crate) fn merge_project(inputs: &[ProjectInput<'_>]) -> MergedProject {
    let mut diagnostics = Vec::new();
    for input in inputs.iter().filter(|input| !input.is_entry) {
        for structure in &input.module.structs {
            if is_reserved_type_name(&structure.name.name) {
                diagnostics.push(
                    Diagnostic::error(
                        DiagnosticCode::BUILTIN_TYPE_REDEFINED,
                        format!(
                            "`{}` is a compiler-provided or built-in type name and cannot be redefined; choose a distinct type name for this declaration",
                            structure.name.name
                        ),
                    )
                    .with_span(structure.name.span),
                );
            }
        }
        for enumeration in &input.module.enums {
            if is_reserved_type_name(&enumeration.name.name) {
                diagnostics.push(
                    Diagnostic::error(
                        DiagnosticCode::BUILTIN_TYPE_REDEFINED,
                        format!(
                            "`{}` is a compiler-provided or built-in type name and cannot be redefined; choose a distinct type name for this declaration",
                            enumeration.name.name
                        ),
                    )
                    .with_span(enumeration.name.span),
                );
            }
        }
        for declaration in &input.module.traits {
            if is_reserved_type_name(&declaration.name.name) {
                diagnostics.push(
                    Diagnostic::error(
                        DiagnosticCode::INVALID_TRAIT,
                        format!(
                            "`{}` is a reserved type or protocol trait name and cannot be declared as a trait",
                            declaration.name.name
                        ),
                    )
                    .with_span(declaration.name.span),
                );
            }
        }
        check_public_exposure(input.module, &mut diagnostics);
    }
    let mut bases = Vec::with_capacity(inputs.len());
    let mut next = 0usize;
    for input in inputs {
        bases.push(next);
        next += input.resolution.symbols().len();
    }

    let mut metas: Vec<ModuleMeta> = Vec::with_capacity(inputs.len());
    let mut project_exports: HashMap<Vec<String>, HashMap<String, ExportInfo>> = HashMap::new();
    for (input, &base) in inputs.iter().zip(&bases) {
        let prefix = (!input.is_entry).then(|| input.path.join("."));
        let canonical = |name: &str| match &prefix {
            Some(prefix) => format!("{prefix}.{name}"),
            None => name.to_owned(),
        };
        let mut local_types = HashMap::new();
        for structure in &input.module.structs {
            local_types.insert(structure.name.name.clone(), canonical(&structure.name.name));
        }
        for enumeration in &input.module.enums {
            local_types.insert(
                enumeration.name.name.clone(),
                canonical(&enumeration.name.name),
            );
        }
        for declaration in &input.module.traits {
            local_types.insert(
                declaration.name.name.clone(),
                canonical(&declaration.name.name),
            );
        }
        let mut exports = HashMap::new();
        for function in input.module.functions.iter().filter(|item| item.is_pub) {
            if let Some(symbol) = input.resolution.symbol_at(function.name.span) {
                let name = function.name.name.clone();
                exports.insert(
                    name.clone(),
                    ExportInfo {
                        symbol: SymbolId::from_index(base + symbol.index()),
                        canonical: canonical(&name),
                    },
                );
            }
        }
        for structure in input.module.structs.iter().filter(|item| item.is_pub) {
            if let Some(symbol) = input.resolution.symbol_at(structure.name.span) {
                let name = structure.name.name.clone();
                exports.insert(
                    name.clone(),
                    ExportInfo {
                        symbol: SymbolId::from_index(base + symbol.index()),
                        canonical: canonical(&name),
                    },
                );
            }
        }
        for enumeration in input.module.enums.iter().filter(|item| item.is_pub) {
            if let Some(symbol) = input.resolution.symbol_at(enumeration.name.span) {
                let name = enumeration.name.name.clone();
                exports.insert(
                    name.clone(),
                    ExportInfo {
                        symbol: SymbolId::from_index(base + symbol.index()),
                        canonical: canonical(&name),
                    },
                );
            }
        }
        for declaration in input.module.traits.iter().filter(|item| item.is_pub) {
            if let Some(symbol) = input.resolution.symbol_at(declaration.name.span) {
                let name = declaration.name.name.clone();
                exports.insert(
                    name.clone(),
                    ExportInfo {
                        symbol: SymbolId::from_index(base + symbol.index()),
                        canonical: canonical(&name),
                    },
                );
            }
        }
        if !input.is_entry {
            project_exports.insert(input.path.clone(), exports.clone());
        }
        metas.push(ModuleMeta {
            prefix,
            local_types,
        });
    }

    let mut merged_module = Module {
        imports: Vec::new(),
        structs: Vec::new(),
        enums: Vec::new(),
        traits: Vec::new(),
        impls: Vec::new(),
        functions: Vec::new(),
        tests: Vec::new(),
        span: inputs[0].module.span,
    };
    let mut remaps: Vec<HashMap<SymbolId, SymbolId>> = Vec::with_capacity(inputs.len());
    let mut extra_names: Vec<ResolvedName> = Vec::new();
    let mut entry_test_count = 0;
    let project_paths: HashSet<Vec<String>> = project_exports.keys().cloned().collect();

    for (input, meta) in inputs.iter().zip(&metas) {
        let imports: HashMap<String, Vec<String>> = input
            .module
            .imports
            .iter()
            .filter_map(|import| {
                let path: Vec<String> = import.path.iter().map(|part| part.name.clone()).collect();
                path.last().cloned().map(|name| (name, path))
            })
            .collect();
        let mut canonicalizer = Canonicalizer {
            resolution: input.resolution,
            prefix: meta.prefix.as_deref(),
            local_types: &meta.local_types,
            imports: &imports,
            project_exports: &project_exports,
            remap: HashMap::new(),
            extra_names: Vec::new(),
        };
        let mut module = input.module.clone();
        canonicalizer.module(&mut module, input.is_entry);
        let remap = std::mem::take(&mut canonicalizer.remap);
        extra_names.extend(std::mem::take(&mut canonicalizer.extra_names));
        remaps.push(remap);

        merged_module.imports.extend(module.imports);
        merged_module.structs.extend(module.structs);
        merged_module.enums.extend(module.enums);
        merged_module.traits.extend(module.traits);
        merged_module.impls.extend(module.impls);
        merged_module.functions.extend(module.functions);
        if input.is_entry {
            entry_test_count = module.tests.len();
        }
        merged_module.tests.extend(module.tests);
    }

    let parts: Vec<ResolutionPart<'_>> = inputs
        .iter()
        .enumerate()
        .map(|(index, input)| {
            let base = bases[index];
            let external_functions = input
                .resolution
                .external_functions()
                .iter()
                .filter(|external| !project_paths.contains(&external.module_path))
                .map(|external| {
                    let mut external = external.clone();
                    external.symbol = remaps[index]
                        .get(&external.symbol)
                        .copied()
                        .unwrap_or_else(|| SymbolId::from_index(base + external.symbol.index()));
                    external
                })
                .collect();
            ResolutionPart {
                resolution: input.resolution,
                remap: &remaps[index],
                external_functions,
            }
        })
        .collect();
    let resolution = Resolution::merge_parts(&parts, &extra_names);
    MergedProject {
        module: merged_module,
        resolution,
        entry_test_count,
        diagnostics,
    }
}

fn check_public_exposure(module: &Module, diagnostics: &mut Vec<Diagnostic>) {
    let mut declared = HashSet::new();
    let mut public = HashSet::new();
    for structure in &module.structs {
        declared.insert(structure.name.name.clone());
        if structure.is_pub {
            public.insert(structure.name.name.clone());
        }
    }
    for enumeration in &module.enums {
        declared.insert(enumeration.name.name.clone());
        if enumeration.is_pub {
            public.insert(enumeration.name.name.clone());
        }
    }
    for declaration in &module.traits {
        declared.insert(declaration.name.name.clone());
        if declaration.is_pub {
            public.insert(declaration.name.name.clone());
        }
    }
    let private = declared
        .difference(&public)
        .cloned()
        .collect::<HashSet<_>>();

    fn check_type(
        ty: &TypeExpr,
        params: &HashSet<String>,
        private: &HashSet<String>,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        if let Some(array) = &ty.array {
            check_type(&array.element, params, private, diagnostics);
            return;
        }
        if ty.qualifier.is_none()
            && !params.contains(&ty.name.name)
            && private.contains(&ty.name.name)
        {
            diagnostics.push(
                Diagnostic::error(
                    DiagnosticCode::UNKNOWN_MODULE,
                    format!("public declaration exposes private type `{}`", ty.name.name),
                )
                .with_span(ty.span),
            );
        }
        for arg in ty.type_args.as_deref().unwrap_or_default() {
            check_type(arg, params, private, diagnostics);
        }
    }

    fn check_function(
        function: &Function,
        outer: &HashSet<String>,
        private: &HashSet<String>,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let mut params = outer.clone();
        params.extend(function.type_params.iter().map(|param| param.name.clone()));
        for bounds in &function.type_param_bounds {
            for bound in bounds {
                check_type(bound, &params, private, diagnostics);
            }
        }
        for param in &function.params {
            check_type(&param.ty, &params, private, diagnostics);
        }
        if let Some(return_type) = &function.return_type {
            check_type(return_type, &params, private, diagnostics);
        }
    }

    for function in module.functions.iter().filter(|function| function.is_pub) {
        check_function(function, &HashSet::new(), &private, diagnostics);
    }
    for structure in module.structs.iter().filter(|structure| structure.is_pub) {
        let params = structure
            .type_params
            .iter()
            .map(|param| param.name.clone())
            .collect::<HashSet<_>>();
        for bounds in &structure.type_param_bounds {
            for bound in bounds {
                check_type(bound, &params, &private, diagnostics);
            }
        }
        for field in &structure.fields {
            check_type(&field.ty, &params, &private, diagnostics);
        }
        for method in structure.methods.iter().filter(|method| method.is_pub) {
            check_function(method, &params, &private, diagnostics);
        }
    }
    for enumeration in module.enums.iter().filter(|enumeration| enumeration.is_pub) {
        let params = enumeration
            .type_params
            .iter()
            .map(|param| param.name.clone())
            .collect::<HashSet<_>>();
        for bounds in &enumeration.type_param_bounds {
            for bound in bounds {
                check_type(bound, &params, &private, diagnostics);
            }
        }
        for variant in &enumeration.variants {
            for payload in &variant.payload {
                check_type(payload, &params, &private, diagnostics);
            }
        }
    }
    for declaration in module
        .traits
        .iter()
        .filter(|declaration| declaration.is_pub)
    {
        let params = declaration
            .type_params
            .iter()
            .map(|param| param.name.clone())
            .collect::<HashSet<_>>();
        for bounds in &declaration.type_param_bounds {
            for bound in bounds {
                check_type(bound, &params, &private, diagnostics);
            }
        }
        for supertrait in &declaration.supertraits {
            check_type(supertrait, &params, &private, diagnostics);
        }
        for method in &declaration.methods {
            for param in &method.params {
                check_type(&param.ty, &params, &private, diagnostics);
            }
            if let Some(return_type) = &method.return_type {
                check_type(return_type, &params, &private, diagnostics);
            }
        }
    }
}

struct Canonicalizer<'a> {
    resolution: &'a Resolution,
    prefix: Option<&'a str>,
    local_types: &'a HashMap<String, String>,
    imports: &'a HashMap<String, Vec<String>>,
    project_exports: &'a HashMap<Vec<String>, HashMap<String, ExportInfo>>,
    remap: HashMap<SymbolId, SymbolId>,
    extra_names: Vec<ResolvedName>,
}

impl Canonicalizer<'_> {
    fn canonical_name(&self, name: &str) -> String {
        match self.prefix {
            Some(prefix) => format!("{prefix}.{name}"),
            None => name.to_owned(),
        }
    }

    fn module(&mut self, module: &mut Module, is_entry: bool) {
        // Declaration names were collected before mutation.
        for structure in &mut module.structs {
            let original = structure.name.name.clone();
            let params: HashSet<String> = structure
                .type_params
                .iter()
                .map(|param| param.name.clone())
                .collect();
            structure.name.name = self.canonical_name(&original);
            for bounds in &mut structure.type_param_bounds {
                for bound in bounds {
                    self.type_expr(bound, &params);
                }
            }
            for field in &mut structure.fields {
                self.type_expr(&mut field.ty, &params);
                if let Some(default) = &mut field.default {
                    self.expr(default, &params);
                }
            }
            for invariant in &mut structure.invariants {
                self.expr(&mut invariant.expr, &params);
            }
            for method in &mut structure.methods {
                self.function(method, &params);
            }
        }
        for enumeration in &mut module.enums {
            let original = enumeration.name.name.clone();
            let params: HashSet<String> = enumeration
                .type_params
                .iter()
                .map(|param| param.name.clone())
                .collect();
            enumeration.name.name = self.canonical_name(&original);
            for bounds in &mut enumeration.type_param_bounds {
                for bound in bounds {
                    self.type_expr(bound, &params);
                }
            }
            for variant in &mut enumeration.variants {
                for payload in &mut variant.payload {
                    self.type_expr(payload, &params);
                }
            }
        }
        for declaration in &mut module.traits {
            let original = declaration.name.name.clone();
            let params: HashSet<String> = declaration
                .type_params
                .iter()
                .map(|param| param.name.clone())
                .collect();
            declaration.name.name = self.canonical_name(&original);
            for bounds in &mut declaration.type_param_bounds {
                for bound in bounds {
                    self.type_expr(bound, &params);
                }
            }
            for supertrait in &mut declaration.supertraits {
                self.type_expr(supertrait, &params);
            }
            for method in &mut declaration.methods {
                for param in &mut method.params {
                    self.type_expr(&mut param.ty, &params);
                }
                if let Some(return_type) = &mut method.return_type {
                    self.type_expr(return_type, &params);
                }
                for clause in &mut method.contracts {
                    self.expr(&mut clause.expr, &params);
                }
            }
        }
        for implementation in &mut module.impls {
            let params: HashSet<String> = implementation
                .type_params
                .iter()
                .map(|param| param.name.clone())
                .collect();
            for bounds in &mut implementation.type_param_bounds {
                for bound in bounds {
                    self.type_expr(bound, &params);
                }
            }
            self.type_expr(&mut implementation.trait_ref, &params);
            self.type_expr(&mut implementation.target, &params);
            for method in &mut implementation.methods {
                self.function(method, &params);
            }
        }
        for function in &mut module.functions {
            let original = function.name.name.clone();
            if !is_entry {
                function.name.name = self.canonical_name(&original);
            }
            self.function(function, &HashSet::new());
        }
        for test in &mut module.tests {
            self.block(&mut test.body, &HashSet::new());
        }
    }

    fn type_expr(&mut self, ty: &mut TypeExpr, params: &HashSet<String>) {
        if let Some(array) = &mut ty.array {
            self.type_expr(&mut array.element, params);
            return;
        }
        if let Some(args) = &mut ty.type_args {
            for arg in args {
                self.type_expr(arg, params);
            }
        }
        if let Some(qualifier) = ty.qualifier.take() {
            let path = self
                .imports
                .get(&qualifier.name)
                .cloned()
                .unwrap_or_default();
            if let Some(export) = self
                .project_exports
                .get(&path)
                .and_then(|exports| exports.get(&ty.name.name))
            {
                ty.name.name = export.canonical.clone();
            } else {
                ty.name.name = format!("{}.{}", path.join("."), ty.name.name);
            }
        } else if !params.contains(&ty.name.name)
            && let Some(canonical) = self.local_types.get(&ty.name.name)
        {
            ty.name.name = canonical.clone();
        }
    }

    fn function(&mut self, function: &mut Function, outer: &HashSet<String>) {
        let mut params = outer.clone();
        for param in &function.type_params {
            params.insert(param.name.clone());
        }
        for bounds in &mut function.type_param_bounds {
            for bound in bounds {
                self.type_expr(bound, &params);
            }
        }
        for param in &mut function.params {
            self.type_expr(&mut param.ty, &params);
        }
        if let Some(return_type) = &mut function.return_type {
            self.type_expr(return_type, &params);
        }
        for clause in &mut function.contracts {
            self.expr(&mut clause.expr, &params);
        }
        self.block(&mut function.body, &params);
    }

    fn block(&mut self, block: &mut Block, params: &HashSet<String>) {
        for statement in &mut block.statements {
            match &mut statement.kind {
                StmtKind::Let { ty, value, .. } => {
                    if let Some(ty) = ty {
                        self.type_expr(ty, params);
                    }
                    if let Some(value) = value {
                        self.expr(value, params);
                    }
                }
                StmtKind::Assign { target, value, .. } => {
                    self.expr(target, params);
                    self.expr(value, params);
                }
                StmtKind::Expr(expr) => self.expr(expr, params),
                StmtKind::Return { value } => {
                    if let Some(value) = value {
                        self.expr(value, params);
                    }
                }
                StmtKind::Assert { condition } => self.expr(condition, params),
                StmtKind::If {
                    condition,
                    then_block,
                    else_block,
                } => {
                    self.expr(condition, params);
                    self.block(then_block, params);
                    if let Some(block) = else_block {
                        self.block(block, params);
                    }
                }
                StmtKind::While {
                    condition,
                    invariants,
                    body,
                } => {
                    self.expr(condition, params);
                    for invariant in invariants {
                        self.expr(&mut invariant.expr, params);
                    }
                    self.block(body, params);
                }
                StmtKind::For {
                    source,
                    invariants,
                    body,
                    ..
                } => {
                    match source {
                        ForSource::Range { start, end } => {
                            self.expr(start, params);
                            self.expr(end, params);
                        }
                        ForSource::Value(value) => self.expr(value, params),
                    }
                    for invariant in invariants {
                        self.expr(&mut invariant.expr, params);
                    }
                    self.block(body, params);
                }
                StmtKind::With { value, body, .. } => {
                    self.expr(value, params);
                    self.block(body, params);
                }
                StmtKind::Match { scrutinee, arms } => {
                    self.expr(scrutinee, params);
                    for arm in arms {
                        if let Some(module) = arm.module.take() {
                            let path = self.imports.get(&module.name).cloned().unwrap_or_default();
                            if let Some(export) = self
                                .project_exports
                                .get(&path)
                                .and_then(|exports| exports.get(&arm.enum_name.name))
                            {
                                if let Some(placeholder) =
                                    self.resolution.symbol_at(arm.enum_name.span)
                                {
                                    self.remap.insert(placeholder, export.symbol);
                                }
                                arm.enum_name.name = export.canonical.clone();
                            }
                        } else if let Some(canonical) = self.local_types.get(&arm.enum_name.name) {
                            arm.enum_name.name = canonical.clone();
                        }
                        self.block(&mut arm.body, params);
                    }
                }
                StmtKind::Break | StmtKind::Continue => {}
            }
        }
    }

    fn expr(&mut self, expr: &mut Expr, params: &HashSet<String>) {
        if self.rewrite_module_member(expr) {
            return;
        }
        match &mut expr.kind {
            ExprKind::IntLit(_)
            | ExprKind::FloatLit(_)
            | ExprKind::BoolLit(_)
            | ExprKind::StringLit(_)
            | ExprKind::Name(_) => {}
            ExprKind::Unary { operand, .. } => self.expr(operand, params),
            ExprKind::Binary { left, right, .. } => {
                self.expr(left, params);
                self.expr(right, params);
            }
            ExprKind::Call {
                type_args,
                callee,
                args,
            } => {
                if let Some(type_args) = type_args {
                    for arg in type_args.iter_mut() {
                        self.type_expr(arg, params);
                    }
                }
                self.expr(callee, params);
                for arg in args {
                    self.expr(arg, params);
                }
            }
            ExprKind::Member { object, .. } => self.expr(object, params),
            ExprKind::Index { object, index } => {
                self.expr(object, params);
                self.expr(index, params);
            }
            ExprKind::StructLit {
                qualifier,
                type_name,
                fields,
            } => {
                if let Some(qualifier) = qualifier.take() {
                    let path = self
                        .imports
                        .get(&qualifier.name)
                        .cloned()
                        .unwrap_or_default();
                    if let Some(export) = self
                        .project_exports
                        .get(&path)
                        .and_then(|exports| exports.get(&type_name.name))
                    {
                        type_name.name = export.canonical.clone();
                    } else {
                        type_name.name = format!("{}.{}", path.join("."), type_name.name);
                    }
                } else if let Some(canonical) = self.local_types.get(&type_name.name) {
                    type_name.name = canonical.clone();
                }
                for field in fields {
                    self.expr(&mut field.value, params);
                }
            }
            ExprKind::ArrayLit(elements) => {
                for element in elements {
                    self.expr(element, params);
                }
            }
            ExprKind::ArrayRepeat { value, .. } => self.expr(value, params),
            ExprKind::Old(inner)
            | ExprKind::MutArg(inner)
            | ExprKind::MoveArg(inner)
            | ExprKind::Propagate(inner) => self.expr(inner, params),
        }
    }

    fn rewrite_module_member(&mut self, expr: &mut Expr) -> bool {
        let ExprKind::Member { object, field } = &expr.kind else {
            return false;
        };
        let ExprKind::Name(qualifier) = &object.kind else {
            return false;
        };
        let Some(path) = self.imports.get(&qualifier.name).cloned() else {
            return false;
        };
        let is_module = self
            .resolution
            .symbol_at(qualifier.span)
            .and_then(|symbol| self.resolution.symbols().get(symbol))
            .is_some_and(|symbol| symbol.kind == SymbolKind::Module);
        if !is_module {
            return false;
        }
        let Some(export) = self
            .project_exports
            .get(&path)
            .and_then(|exports| exports.get(&field.name))
            .cloned()
        else {
            return false;
        };
        if let Some(placeholder) = self.resolution.symbol_at(field.span) {
            self.remap.insert(placeholder, export.symbol);
        }
        let span: SourceSpan = expr.span;
        self.extra_names.push(ResolvedName {
            span,
            symbol: export.symbol,
        });
        *expr = Expr::new(ExprKind::Name(Ident::new(export.canonical, span)), span);
        true
    }
}
