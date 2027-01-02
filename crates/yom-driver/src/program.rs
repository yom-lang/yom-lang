//! Whole-program project canonicalization for cross-module user types.
//!
//! Project dependencies are merged after resolution and before type checking.
//! Graph-local declaration keys select merged symbols and their dotted
//! compatibility names before module-qualified references are rewritten. The merged
//! program is then checked once, so generic bounds, trait implementations and
//! coherence use one symbol table.

use std::collections::{HashMap, HashSet};

use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_parser::yom_ast::*;
use yom_resolve::{Resolution, ResolutionPart, ResolvedName, SymbolId, SymbolKind};
use yom_source::SourceSpan;
use yom_types::is_reserved_type_name;

use crate::modules::ModuleIdentity;

/// One project module participating in the merged whole-program check.
pub(crate) struct ProjectInput<'a> {
    /// Import path segments (`[]` for the entry module).
    pub path: Vec<String>,
    /// Resolved package, or `None` for the graph entry.
    pub owner: Option<&'a ModuleIdentity>,
    /// Parsed module.
    pub module: &'a Module,
    /// Module-local name resolution.
    pub resolution: &'a Resolution,
}

/// One checked-candidate merged project module.
pub(crate) struct MergedProject {
    /// Definition symbol -> interned package/module and declaration ordinal.
    pub origins: HashMap<SymbolId, (usize, usize)>,
    /// All declarations with canonical internal names and rewritten references.
    pub module: Module,
    /// Whole-program resolution with per-module local symbol ranges.
    pub resolution: Resolution,
    /// Entry test count retained for execution after dependency tests are checked.
    pub entry_test_count: usize,
    /// Declaration validation diagnostics found before checking.
    pub diagnostics: Vec<Diagnostic>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DeclarationKey {
    module: usize,
    ordinal: usize,
}

struct Declaration {
    symbol: Option<SymbolId>,
    canonical: String,
    is_type: bool,
    exported_symbol: Option<SymbolId>,
}

#[derive(Default)]
struct ModuleDeclarations {
    names: HashMap<String, DeclarationKey>,
    declarations: Vec<Declaration>,
    symbols: HashMap<SourceSpan, SymbolId>,
}

#[derive(Default)]
struct Registry<'a> {
    origins: HashMap<SymbolId, (usize, usize)>,
    owners: HashMap<Option<&'a ModuleIdentity>, usize>,
    paths: HashMap<Vec<String>, usize>,
    modules: Vec<ModuleDeclarations>,
}

impl<'a> Registry<'a> {
    fn reserve(&mut self, input: &ProjectInput<'a>, base: usize) -> usize {
        let module = *self.owners.entry(input.owner).or_insert(self.modules.len());
        let prefix = input.owner.map(|_| {
            self.paths.insert(input.path.clone(), module);
            input.path.join(".")
        });
        if module < self.modules.len() {
            return module;
        }

        // Match Resolution::symbol_at's last-name-wins rule without scanning per use.
        let mut items = ModuleDeclarations::default();
        for name in input.resolution.names() {
            items.symbols.insert(name.span, name.symbol);
        }
        let ast = input.module;
        let mut ordered = Vec::new();
        for item in &ast.structs {
            ordered.push((&item.name, item.is_pub, true));
        }
        for item in &ast.enums {
            ordered.push((&item.name, item.is_pub, true));
        }
        for item in &ast.traits {
            ordered.push((&item.name, item.is_pub, true));
        }
        for item in &ast.functions {
            ordered.push((&item.name, item.is_pub, false));
        }
        ordered.sort_by_key(|(name, ..)| name.span.start());
        for (ordinal, (ident, public, is_type)) in ordered.into_iter().enumerate() {
            let name = &ident.name;
            let key = DeclarationKey { module, ordinal };
            items.names.insert(name.clone(), key);
            let canonical = match &prefix {
                Some(prefix) => format!("{prefix}.{name}"),
                None => name.clone(),
            };
            let defining_symbol = items
                .symbols
                .get(&ident.span)
                .map(|symbol| SymbolId::from_index(base + symbol.index()));
            if let Some(symbol) = defining_symbol {
                self.origins.insert(symbol, (module, ordinal));
            }
            let exported_symbol = defining_symbol.filter(|_| public);
            items.declarations.push(Declaration {
                symbol: defining_symbol,
                canonical,
                is_type,
                exported_symbol,
            });
        }
        self.modules.push(items);
        module
    }

    fn lookup(&self, module: usize, name: &str) -> Option<&Declaration> {
        let key = self.modules[module].names.get(name)?;
        Some(&self.modules[key.module].declarations[key.ordinal])
    }

    fn export(&self, path: &[String], name: &str) -> Option<(&str, SymbolId)> {
        let declaration = self.lookup(*self.paths.get(path)?, name)?;
        Some((&declaration.canonical, declaration.exported_symbol?))
    }
}

/// Single-checker graphs use the same ordinal allocation as a merged project.
/// The caller reserves a distinct owner slot for each resolved module.
pub(crate) fn source_origins(
    module: &Module,
    resolution: &Resolution,
    owner: usize,
) -> HashMap<SymbolId, (usize, usize)> {
    let mut registry = Registry::default();
    registry.reserve(
        &ProjectInput {
            path: Vec::new(),
            owner: None,
            module,
            resolution,
        },
        0,
    );
    for key in registry.origins.values_mut() {
        key.0 = owner;
    }
    registry.origins
}

pub(crate) fn merge_project(inputs: &[ProjectInput<'_>]) -> MergedProject {
    let mut diagnostics = Vec::new();
    for input in inputs.iter().filter(|input| input.owner.is_some()) {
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

    let mut registry = Registry::default();
    let handles: Vec<_> = inputs
        .iter()
        .zip(&bases)
        .map(|(input, &base)| registry.reserve(input, base))
        .collect();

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
    for (input, handle) in inputs.iter().zip(handles) {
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
            handle,
            registry: &registry,
            imports: &imports,
            remap: HashMap::new(),
            extra_names: Vec::new(),
        };
        let mut module = input.module.clone();
        canonicalizer.module(&mut module);
        let remap = std::mem::take(&mut canonicalizer.remap);
        extra_names.extend(std::mem::take(&mut canonicalizer.extra_names));
        remaps.push(remap);

        merged_module.imports.extend(module.imports);
        merged_module.structs.extend(module.structs);
        merged_module.enums.extend(module.enums);
        merged_module.traits.extend(module.traits);
        merged_module.impls.extend(module.impls);
        merged_module.functions.extend(module.functions);
        if input.owner.is_none() {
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
                .filter(|external| {
                    !registry.paths.contains_key(&external.module_path)
                        || inputs.iter().any(|input| {
                            matches!(input.owner, Some(ModuleIdentity::Native(_)))
                                && input.path == external.module_path
                        })
                })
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
        origins: registry.origins,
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
    handle: usize,
    registry: &'a Registry<'a>,
    imports: &'a HashMap<String, Vec<String>>,
    remap: HashMap<SymbolId, SymbolId>,
    extra_names: Vec<ResolvedName>,
}

impl Canonicalizer<'_> {
    fn symbol_at(&self, span: SourceSpan) -> Option<SymbolId> {
        let module = &self.registry.modules[self.handle];
        module.symbols.get(&span).copied()
    }

    fn local_type(&mut self, ident: &mut Ident) {
        if let Some(item) = self.registry.lookup(self.handle, &ident.name)
            && item.is_type
        {
            ident.name.clone_from(&item.canonical);
            if let Some(symbol) = item.symbol {
                self.extra_names.push(ResolvedName {
                    span: ident.span,
                    symbol,
                });
            }
        }
    }

    fn qualified_type(&mut self, qualifier: &str, ident: &mut Ident) {
        let path = self.imports.get(qualifier).map_or(&[][..], Vec::as_slice);
        ident.name = match self.registry.export(path, &ident.name) {
            Some((canonical, symbol)) => {
                self.extra_names.push(ResolvedName {
                    span: ident.span,
                    symbol,
                });
                canonical.to_owned()
            }
            None => format!("{}.{}", path.join("."), ident.name),
        };
    }

    fn module(&mut self, module: &mut Module) {
        // Declaration names were collected before mutation.
        for structure in &mut module.structs {
            self.local_type(&mut structure.name);
            let params: HashSet<String> = structure
                .type_params
                .iter()
                .map(|param| param.name.clone())
                .collect();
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
            self.local_type(&mut enumeration.name);
            let params: HashSet<String> = enumeration
                .type_params
                .iter()
                .map(|param| param.name.clone())
                .collect();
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
            self.local_type(&mut declaration.name);
            let params: HashSet<String> = declaration
                .type_params
                .iter()
                .map(|param| param.name.clone())
                .collect();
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
            if let Some(item) = self.registry.lookup(self.handle, &function.name.name) {
                function.name.name.clone_from(&item.canonical);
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
            self.qualified_type(&qualifier.name, &mut ty.name);
        } else if !params.contains(&ty.name.name) {
            self.local_type(&mut ty.name);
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
                            if let Some(path) = self.imports.get(&module.name)
                                && let Some((canonical, symbol)) =
                                    self.registry.export(path, &arm.enum_name.name)
                            {
                                if let Some(placeholder) = self.symbol_at(arm.enum_name.span) {
                                    self.remap.insert(placeholder, symbol);
                                }
                                arm.enum_name.name = canonical.to_owned();
                            }
                        } else {
                            self.local_type(&mut arm.enum_name);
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
                    self.qualified_type(&qualifier.name, type_name);
                } else {
                    self.local_type(type_name);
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
        let Some(path) = self.imports.get(&qualifier.name) else {
            return false;
        };
        let is_module = self
            .symbol_at(qualifier.span)
            .and_then(|symbol| self.resolution.symbols().get(symbol))
            .is_some_and(|symbol| symbol.kind == SymbolKind::Module);
        if !is_module {
            return false;
        }
        let Some((canonical, symbol)) = self.registry.export(path, &field.name) else {
            return false;
        };
        if let Some(placeholder) = self.symbol_at(field.span) {
            self.remap.insert(placeholder, symbol);
        }
        let span: SourceSpan = expr.span;
        self.extra_names.push(ResolvedName { span, symbol });
        *expr = Expr::new(ExprKind::Name(Ident::new(canonical, span)), span);
        true
    }
}

#[cfg(test)]
mod public_nominal {
    use super::*;
    use yom_resolve::{
        ImportedModule, ModuleExport, ModuleExportKind, resolve_module, resolve_module_with_imports,
    };
    use yom_source::SourceMap;

    fn parse(sources: &mut SourceMap, name: &str, text: &str) -> Module {
        let id = sources.add_file(name, text);
        let lexed = yom_lexer::lex(sources.file(id).unwrap());
        assert!(lexed.diagnostics.is_empty());
        let parsed = yom_parser::parse(&lexed.tokens);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        parsed.module
    }

    fn owner(manifest: &str, entry: &str) -> ModuleIdentity {
        ModuleIdentity::Project(crate::modules::ProjectIdentity {
            manifest: manifest.into(),
            entry: entry.into(),
        })
    }

    #[test]
    fn resolved_owner_and_source_order_survive_reordering() {
        let module = parse(
            &mut SourceMap::new(),
            "shared.yom",
            concat!(
                "pub fn number() -> int:\n    return 1\n\n",
                "pub trait Shape:\n    fn area(self) -> int\n\n",
                "struct Hidden:\n    x: int\n\n",
                "pub enum Color:\n    Red\n    Green\n",
            ),
        );
        let resolved = resolve_module(&module);
        assert!(!resolved.has_errors(), "{:?}", resolved.diagnostics);
        let a = owner("a/yom.toml", "shared.yom");
        let alias = a.clone();
        let b = owner("b/yom.toml", "shared.yom");
        let c = owner("a/yom.toml", "other.yom");
        // Deliberately reuse the AST, spans and local symbols for all owners.
        for order in [[&a, &b, &c], [&c, &b, &a]] {
            let mut registry = Registry::default();
            for package in order {
                let input = ProjectInput {
                    path: vec!["same".into()],
                    owner: Some(package),
                    module: &module,
                    resolution: &resolved.resolution,
                };
                registry.reserve(&input, 0);
            }
            let repeated = ProjectInput {
                path: vec!["alias".into()],
                owner: Some(&alias),
                module: &module,
                resolution: &resolved.resolution,
            };
            let handle = registry.reserve(&repeated, 0);
            assert_eq!(registry.modules.len(), 3);
            assert_eq!(handle, registry.owners[&Some(&a)]);
            for package in order {
                let module = registry.owners[&Some(package)];
                let names = &registry.modules[module].names;
                for (ordinal, name) in ["number", "Shape", "Hidden", "Color"].iter().enumerate() {
                    assert_eq!(names[*name], DeclarationKey { module, ordinal });
                }
                if package != &a {
                    assert_ne!(names["Color"], registry.modules[handle].names["Color"]);
                }
            }
            assert!(registry.export(&repeated.path, "Hidden").is_none());
            let (canonical, _) = registry.export(&repeated.path, "Color").unwrap();
            assert_eq!(canonical, "same.Color");
        }
    }

    #[test]
    fn qualified_member_remaps_to_reserved_symbol() {
        let mut sources = SourceMap::new();
        let library = parse(
            &mut sources,
            "lib.yom",
            "pub fn number() -> int:\n    return 1\n",
        );
        let entry = parse(
            &mut sources,
            "main.yom",
            "import lib\n\nfn main() -> int:\n    return lib.number()\n",
        );
        let dependency = resolve_module(&library).resolution;
        let span = library.functions[0].name.span;
        let symbol = dependency.symbol_at(span).unwrap();
        let path = vec!["lib".to_owned()];
        let import = ImportedModule {
            path: path.clone(),
            exports: vec![ModuleExport {
                name: "number".into(),
                symbol,
                span,
                kind: ModuleExportKind::Function,
            }],
        };
        let caller = resolve_module_with_imports(&entry, &[import]).resolution;
        let placeholder = caller.external_functions()[0].symbol;
        let field = caller.symbols().get(placeholder).unwrap().span.unwrap();
        let package = owner("lib/yom.toml", "lib.yom");
        let merged = merge_project(&[
            ProjectInput {
                path: Vec::new(),
                owner: None,
                module: &entry,
                resolution: &caller,
            },
            ProjectInput {
                path,
                owner: Some(&package),
                module: &library,
                resolution: &dependency,
            },
        ]);
        let expected = SymbolId::from_index(caller.symbols().len() + symbol.index());
        assert_eq!(merged.resolution.symbol_at(field), Some(expected));
        assert_eq!(merged.module.functions[1].name.name, "lib.number");
        assert!(merged.resolution.external_functions().is_empty());
    }
}
