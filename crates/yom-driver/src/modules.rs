//! Bundled standard-module loading and multi-module merging (ADR-015,
//! P3.26).
//!
//! The catalog below is the *only* source of importable modules for the
//! direct `import std.NAME` slice: resolution never consults the current
//! directory, the environment, the network or a package fallback, and a
//! conflicting `std/math.yom` in the working directory is ignored.
//! Requested modules are loaded once, in first-appearance order, each
//! into its own [`SourceMap`] entry so spans keep separate file
//! identities. Bundled sources are ordinary Yom parsed and checked
//! through the usual pipeline; the merge step only renames symbols to a
//! shared identity space and prefixes imported function names, never
//! special-cases a module's operations.

use std::collections::HashMap;

use yom_diagnostics::{Diagnostic, DiagnosticCode};
use yom_hir::{
    CallTarget, HirBlock, HirExpr, HirExprKind, HirLValue, HirModule, HirStmt, HirStmtKind,
};
use yom_lexer::lex;
use yom_parser::{ParseResult, parse};
use yom_resolve::SymbolId;
use yom_source::{SourceId, SourceMap};
use yom_types::{ArrayElement, Primitive, Type};

/// One bundled module available to `import` declarations.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BundledModuleSource {
    /// Dotted path segments, for example `["std", "math"]`.
    pub path: &'static [&'static str],
    /// Display name recorded in the source map for diagnostics.
    pub display_name: &'static str,
    /// UTF-8 Yom source bundled with the compiler.
    pub source: &'static str,
}

/// The explicit, versioned catalog of bundled modules.
///
/// This is the complete list for the current slice; later work orders add
/// entries (and may widen the shape validation below) only through
/// their own review.
pub(crate) const BUNDLED_MODULES: &[BundledModuleSource] = &[
    BundledModuleSource {
        path: &["std", "math"],
        display_name: "std/math.yom",
        source: include_str!("../../../stdlib/std/math.yom"),
    },
    BundledModuleSource {
        path: &["std", "testing"],
        display_name: "std/testing.yom",
        source: include_str!("../../../stdlib/std/testing.yom"),
    },
    BundledModuleSource {
        path: &["std", "string"],
        display_name: "std/string.yom",
        source: include_str!("../../../stdlib/std/string.yom"),
    },
];

/// A bundled module loaded from the catalog into the shared source map.
#[derive(Debug)]
pub(crate) struct LoadedModule {
    /// Dotted path segments.
    pub path: Vec<String>,
    /// Its parse result (the driver depends on the parser, not directly
    /// on the AST crate, so the parsed module travels inside it).
    pub parsed: ParseResult,
    /// Its distinct source-map identity.
    pub source_id: SourceId,
}

impl LoadedModule {
    /// Returns the dotted path spelling.
    pub fn dotted_path(&self) -> String {
        self.path.join(".")
    }
}

/// Returns the catalog's module paths as a deterministic list.
pub(crate) fn catalog_dotted_paths(catalog: &[BundledModuleSource]) -> String {
    catalog
        .iter()
        .map(|entry| entry.path.join("."))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Loads every distinct bundled module `entry` imports, in
/// first-appearance order, or reports why an import cannot be resolved.
///
/// Unknown or unsupported paths are `E2024` at the import span, one per
/// occurrence in source order, with no fallback of any kind. Lexer,
/// parser and shape-validation failures in a bundled source are
/// reported with that source's own spans.
pub(crate) fn load_bundled_modules(
    sources: &mut SourceMap,
    entry: &ParseResult,
    catalog: &[BundledModuleSource],
) -> Result<Vec<LoadedModule>, Vec<Diagnostic>> {
    let mut unknown = Vec::new();
    let mut requested: Vec<&BundledModuleSource> = Vec::new();
    for import in &entry.module.imports {
        let path: Vec<String> = import.path.iter().map(|part| part.name.clone()).collect();
        match catalog
            .iter()
            .find(|candidate| candidate.path == path.as_slice())
        {
            Some(source_module) => {
                if !requested.iter().any(|seen| seen.path == source_module.path) {
                    requested.push(source_module);
                }
            }
            None => {
                unknown.push(
                    Diagnostic::error(
                        DiagnosticCode::UNKNOWN_MODULE,
                        format!(
                            "unknown module `{}`; bundled modules are: {}; \
                             there is no current-directory, environment or network fallback",
                            path.join("."),
                            catalog_dotted_paths(catalog)
                        ),
                    )
                    .with_span(import.span),
                );
            }
        }
    }
    if !unknown.is_empty() {
        return Err(unknown);
    }

    let mut loaded = Vec::with_capacity(requested.len());
    for source_module in requested {
        let source_id = sources.add_file(source_module.display_name, source_module.source);
        let file = sources
            .file(source_id)
            .expect("freshly added bundled source")
            .clone();
        let lexed = lex(&file);
        if lexed.has_errors() {
            return Err(lexed.diagnostics);
        }
        let parsed = parse(&lexed.tokens);
        if parsed.has_errors() {
            return Err(parsed.diagnostics);
        }
        let dotted = source_module.path.join(".");
        let shape_errors = validate_bundled_module(&dotted, &parsed);
        if !shape_errors.is_empty() {
            return Err(shape_errors);
        }
        loaded.push(LoadedModule {
            path: source_module
                .path
                .iter()
                .map(|part| (*part).to_owned())
                .collect(),
            parsed,
            source_id,
        });
    }
    Ok(loaded)
}

/// Validates the P3.26 bundled-source shape (ADR-015): only top-level
/// functions over primitive types. Transitive imports, nominal types,
/// tests, methods and non-primitive signatures are rejected (`E2024`)
/// rather than silently dropped, so a future catalog entry cannot ship
/// constructs the loader does not yet honor.
pub(crate) fn validate_bundled_module(dotted: &str, parsed: &ParseResult) -> Vec<Diagnostic> {
    let module = &parsed.module;
    let mut diagnostics = Vec::new();
    let reject = |diagnostics: &mut Vec<Diagnostic>, span: yom_source::SourceSpan, what: &str| {
        diagnostics.push(
            Diagnostic::error(
                DiagnosticCode::UNKNOWN_MODULE,
                format!("bundled module `{dotted}` has an unsupported shape: {what}"),
            )
            .with_span(span),
        );
    };
    for import in &module.imports {
        reject(
            &mut diagnostics,
            import.span,
            "bundled modules must not import other modules",
        );
    }
    for structure in &module.structs {
        reject(
            &mut diagnostics,
            structure.name.span,
            "bundled modules contain only top-level functions over primitive types",
        );
    }
    for enumeration in &module.enums {
        reject(
            &mut diagnostics,
            enumeration.name.span,
            "bundled modules contain only top-level functions over primitive types",
        );
    }
    for test in &module.tests {
        reject(
            &mut diagnostics,
            test.name_span,
            "bundled modules must not declare tests",
        );
    }
    for function in &module.functions {
        if function.receiver.is_some() {
            reject(
                &mut diagnostics,
                function.name.span,
                "bundled modules contain only top-level functions, not methods",
            );
        }
        for param in &function.params {
            // Inline primitive-spelling check (the driver does not name
            // the AST crate): plain primitive name, no array wrapper.
            if param.ty.array.is_some()
                || param.ty.type_args.is_some()
                || Primitive::from_name(&param.ty.name.name).is_none()
            {
                reject(
                    &mut diagnostics,
                    param.ty.span,
                    "bundled module functions take only primitive parameter types",
                );
            }
        }
        if let Some(return_type) = &function.return_type
            && (return_type.array.is_some()
                || return_type.type_args.is_some()
                || Primitive::from_name(&return_type.name.name).is_none())
        {
            reject(
                &mut diagnostics,
                return_type.span,
                "bundled module functions return only primitive types",
            );
        }
    }
    diagnostics
}

/// One bundled module's lowered HIR plus the size of its local symbol
/// table, ready to merge into the entry module's identity space.
pub(crate) struct BundledHir {
    /// Dotted path segments (the function-name prefix).
    pub path: Vec<String>,
    /// Lowered HIR still using exporter-local symbol IDs.
    pub hir: HirModule,
    /// Number of symbols in the exporter's resolution table.
    pub symbol_count: usize,
}

/// Merges imported HIR modules into the entry module (ADR-015).
///
/// Entry symbols keep their IDs. Each imported module's symbols are
/// offset past every preceding table, so identities stay unique across
/// modules; the entry's placeholder symbols for qualified calls are
/// rewritten to the corresponding offset exporter symbols; and imported
/// function names gain their module-path prefix (`std.math.min`), which
/// keeps MIR function names and native symbols unique without touching
/// the entry's own `main`.
///
/// `external_targets` maps an entry placeholder symbol to the global
/// symbol of the exported function; `entry_symbol_count` is the size of
/// the entry resolution table (the first offset base).
pub(crate) fn merge_hir_modules(
    mut entry: HirModule,
    entry_symbol_count: usize,
    external_targets: &HashMap<SymbolId, SymbolId>,
    bundled: Vec<BundledHir>,
) -> HirModule {
    if !external_targets.is_empty() {
        remap_hir_module(&mut entry, &|symbol| {
            external_targets.get(&symbol).copied().unwrap_or(symbol)
        });
    }
    let span = entry.span;
    let mut structs = entry.structs;
    let mut enums = entry.enums;
    let mut functions = entry.functions;
    let tests = entry.tests;
    let mut base = entry_symbol_count;
    for mut imported in bundled {
        let offset = base;
        remap_hir_module(&mut imported.hir, &|symbol| {
            SymbolId::from_index(offset + symbol.index())
        });
        let prefix = imported.path.join(".");
        for function in &mut imported.hir.functions {
            function.name = format!("{prefix}.{}", function.name);
        }
        structs.append(&mut imported.hir.structs);
        enums.append(&mut imported.hir.enums);
        functions.append(&mut imported.hir.functions);
        // Bundled sources declare no tests (shape validation), so there
        // is nothing to append; keep the entry's test list untouched.
        debug_assert!(imported.hir.tests.is_empty());
        base += imported.symbol_count;
    }
    HirModule {
        imports: entry.imports,
        structs,
        enums,
        functions,
        tests,
        span,
    }
}

fn remap_hir_module(module: &mut HirModule, map: &dyn Fn(SymbolId) -> SymbolId) {
    for structure in &mut module.structs {
        structure.symbol = map(structure.symbol);
        structure.methods = structure
            .methods
            .iter()
            .map(|symbol| map(*symbol))
            .collect();
        for field in &mut structure.fields {
            remap_type(&mut field.ty, map);
            if let Some(default) = &mut field.default {
                remap_expr(default, map);
            }
        }
        for invariant in &mut structure.invariants {
            if let Some(symbol) = &mut invariant.self_symbol {
                *symbol = map(*symbol);
            }
            remap_expr(&mut invariant.expr, map);
        }
    }
    for enumeration in &mut module.enums {
        enumeration.symbol = map(enumeration.symbol);
        for variant in &mut enumeration.variants {
            for field in &mut variant.payload {
                remap_type(&mut field.ty, map);
            }
        }
    }
    for function in &mut module.functions {
        function.symbol = map(function.symbol);
        if let Some(owner) = &mut function.owner_struct {
            *owner = map(*owner);
        }
        for param in &mut function.params {
            param.symbol = map(param.symbol);
            remap_type(&mut param.ty, map);
        }
        remap_type(&mut function.return_type, map);
        for clause in &mut function.contracts {
            clause.owner = map(clause.owner);
            remap_expr(&mut clause.expr, map);
        }
        if let Some(symbol) = &mut function.result_symbol {
            *symbol = map(*symbol);
        }
        remap_block(&mut function.body, map);
    }
    for test in &mut module.tests {
        remap_block(&mut test.body, map);
    }
}

fn remap_type(ty: &mut Type, map: &dyn Fn(SymbolId) -> SymbolId) {
    match ty {
        Type::Struct(symbol) | Type::Enum(symbol) => *symbol = map(*symbol),
        Type::Array { element, .. } => {
            if let ArrayElement::Struct(symbol) = element {
                *symbol = map(*symbol);
            }
        }
        Type::Primitive(_) | Type::Error => {}
    }
}

fn remap_block(block: &mut HirBlock, map: &dyn Fn(SymbolId) -> SymbolId) {
    for statement in &mut block.statements {
        remap_stmt(statement, map);
    }
}

fn remap_stmt(stmt: &mut HirStmt, map: &dyn Fn(SymbolId) -> SymbolId) {
    match &mut stmt.kind {
        HirStmtKind::Let {
            symbol, ty, value, ..
        } => {
            *symbol = map(*symbol);
            remap_type(ty, map);
            if let Some(value) = value {
                remap_expr(value, map);
            }
        }
        HirStmtKind::Assign {
            target,
            target_ty,
            value,
            ..
        } => {
            remap_lvalue(target, map);
            remap_type(target_ty, map);
            remap_expr(value, map);
        }
        HirStmtKind::Expr(expr) | HirStmtKind::Assert { condition: expr } => {
            remap_expr(expr, map);
        }
        HirStmtKind::Return { value } => {
            if let Some(value) = value {
                remap_expr(value, map);
            }
        }
        HirStmtKind::If {
            condition,
            then_block,
            else_block,
        } => {
            remap_expr(condition, map);
            remap_block(then_block, map);
            if let Some(else_block) = else_block {
                remap_block(else_block, map);
            }
        }
        HirStmtKind::While {
            condition,
            invariants,
            body,
        } => {
            remap_expr(condition, map);
            for invariant in invariants {
                if let Some(symbol) = &mut invariant.self_symbol {
                    *symbol = map(*symbol);
                }
                remap_expr(&mut invariant.expr, map);
            }
            remap_block(body, map);
        }
        HirStmtKind::Match { scrutinee, arms } => {
            remap_expr(scrutinee, map);
            for arm in arms {
                arm.enum_symbol = map(arm.enum_symbol);
                for binding in &mut arm.bindings {
                    binding.symbol = map(binding.symbol);
                    remap_type(&mut binding.ty, map);
                }
                remap_block(&mut arm.body, map);
            }
        }
        HirStmtKind::Break | HirStmtKind::Continue => {}
    }
}

fn remap_lvalue(target: &mut HirLValue, map: &dyn Fn(SymbolId) -> SymbolId) {
    match target {
        HirLValue::Local(symbol) => *symbol = map(*symbol),
        HirLValue::Field {
            object,
            struct_symbol,
            ..
        } => {
            remap_expr(object, map);
            *struct_symbol = map(*struct_symbol);
        }
        HirLValue::Index { object, index, .. } => {
            remap_expr(object, map);
            remap_expr(index, map);
        }
    }
}

fn remap_expr(expr: &mut HirExpr, map: &dyn Fn(SymbolId) -> SymbolId) {
    remap_type(&mut expr.ty, map);
    match &mut expr.kind {
        HirExprKind::Literal(_) => {}
        HirExprKind::Local(symbol) | HirExprKind::FunctionRef(symbol) => *symbol = map(*symbol),
        HirExprKind::Unary { operand, .. } => remap_expr(operand, map),
        HirExprKind::Binary { left, right, .. } => {
            remap_expr(left, map);
            remap_expr(right, map);
        }
        HirExprKind::Call { target, args } => {
            if let CallTarget::Function(symbol) = target {
                *symbol = map(*symbol);
            }
            for arg in args {
                remap_expr(arg, map);
            }
        }
        HirExprKind::Member {
            object,
            struct_symbol,
            ..
        } => {
            remap_expr(object, map);
            *struct_symbol = map(*struct_symbol);
        }
        HirExprKind::Index { object, index } => {
            remap_expr(object, map);
            remap_expr(index, map);
        }
        HirExprKind::StructLit {
            struct_symbol,
            fields,
            ..
        } => {
            *struct_symbol = map(*struct_symbol);
            for (_, value) in fields {
                remap_expr(value, map);
            }
        }
        HirExprKind::ArrayLit(elements) => {
            for element in elements {
                remap_expr(element, map);
            }
        }
        HirExprKind::ArrayRepeat { value, .. } => remap_expr(value, map),
        HirExprKind::EnumLit {
            enum_symbol, args, ..
        } => {
            *enum_symbol = map(*enum_symbol);
            for arg in args {
                remap_expr(arg, map);
            }
        }
        HirExprKind::Old(inner) | HirExprKind::MutArg(inner) | HirExprKind::MoveArg(inner) => {
            remap_expr(inner, map);
        }
        HirExprKind::Propagate {
            operand,
            operand_enum,
            return_enum,
            ..
        } => {
            // Both specializations are synthetic enum symbols of the
            // bundled module and shift by the same merge offset as an
            // `EnumLit` symbol (ADR-015/016, P3.10).
            *operand_enum = map(*operand_enum);
            *return_enum = map(*return_enum);
            remap_expr(operand, map);
        }
    }
}

#[cfg(test)]
mod std_math;

#[cfg(test)]
mod tests {
    use super::{
        BUNDLED_MODULES, BundledModuleSource, LoadedModule, catalog_dotted_paths,
        load_bundled_modules, validate_bundled_module,
    };
    use yom_parser::{ParseResult, parse};
    use yom_source::SourceMap;

    fn parse_source(source: &str) -> ParseResult {
        let mut sources = SourceMap::new();
        let id = sources.add_file("test.yom", source);
        let file = sources.file(id).expect("file").clone();
        let lexed = yom_lexer::lex(&file);
        assert!(lexed.diagnostics.is_empty(), "{:?}", lexed.diagnostics);
        let parsed = parse(&lexed.tokens);
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        parsed
    }

    #[test]
    fn bundled_catalog_and_function_visibility() {
        assert_eq!(
            catalog_dotted_paths(BUNDLED_MODULES),
            "std.math, std.testing, std.string"
        );
        let parsed = parse_source(BUNDLED_MODULES[0].source);
        assert!(validate_bundled_module("std.math", &parsed).is_empty());
        let public: Vec<&str> = parsed
            .module
            .functions
            .iter()
            .filter(|function| function.is_pub)
            .map(|function| function.name.name.as_str())
            .collect();
        assert_eq!(public, ["min", "max", "clamp"]);
        // Exactly one private helper, exercised internally by min/max.
        let private: Vec<&str> = parsed
            .module
            .functions
            .iter()
            .filter(|function| !function.is_pub)
            .map(|function| function.name.name.as_str())
            .collect();
        assert_eq!(private, ["less"]);

        for (module, expected) in [
            (&BUNDLED_MODULES[1], &["assert_eq_int", "assert_ne_int"][..]),
            (&BUNDLED_MODULES[2], &["byte_len", "is_empty", "concat"][..]),
        ] {
            let parsed = parse_source(module.source);
            let path = module.path.join(".");
            assert!(validate_bundled_module(&path, &parsed).is_empty());
            let functions = &parsed.module.functions;
            assert!(functions.iter().all(|f| f.is_pub));
            let names: Vec<_> = functions.iter().map(|f| f.name.name.as_str()).collect();
            assert_eq!(names, expected, "{path}");
        }
    }

    #[test]
    fn unsupported_bundled_shapes_are_rejected() {
        let cases = [
            (
                "import std.math\n\nfn f(a: int) -> int:\n    return a\n",
                "must not import",
            ),
            (
                "struct S:\n    v: int\n\nfn f(a: int) -> int:\n    return a\n",
                "only top-level functions",
            ),
            (
                "enum E:\n    A\n\nfn f(a: int) -> int:\n    return a\n",
                "only top-level functions",
            ),
            (
                "test \"x\":\n    assert true\n\nfn f(a: int) -> int:\n    return a\n",
                "must not declare tests",
            ),
            (
                "fn f(a: [int; 2]) -> int:\n    return a[0]\n",
                "only primitive parameter types",
            ),
            (
                "struct S:\n    v: int\n\nfn f(a: int) -> S:\n    return S { v: a }\n",
                "only top-level functions",
            ),
        ];
        for (source, fragment) in cases {
            let parsed = parse_source(source);
            let diagnostics = validate_bundled_module("std.fake", &parsed);
            assert!(
                diagnostics
                    .iter()
                    .any(|d| d.code.as_str() == "E2024" && d.message.contains(fragment)),
                "{source:?} -> {diagnostics:?}"
            );
        }
    }

    #[test]
    fn loading_deduplicates_and_reports_unknown_paths() {
        let entry = parse_source(
            "import std.math\n\nimport std.math\n\nfn main():\n    print(math.min(1, 2))\n",
        );
        let mut sources = SourceMap::new();
        let loaded =
            load_bundled_modules(&mut sources, &entry, BUNDLED_MODULES).expect("loads once");
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].dotted_path(), "std.math");
        assert_eq!(sources.len(), 1);
        assert_eq!(sources.files()[0].name(), "std/math.yom");

        let entry = parse_source("import std.nope\n\nfn main():\n    print(1)\n");
        let mut sources = SourceMap::new();
        let errors = load_bundled_modules(&mut sources, &entry, BUNDLED_MODULES)
            .expect_err("unknown module");
        assert_eq!(errors.len(), 1);
        assert_eq!(errors[0].code.as_str(), "E2024");
        assert!(errors[0].message.contains("std.nope"));
        assert!(sources.is_empty(), "nothing is loaded for unknown modules");
    }

    #[test]
    fn bundled_module_runs_in_the_interpreter_with_unique_identities() {
        use std::collections::HashSet;

        use crate::pipeline::analyze_path;
        use yom_mir::{CallTarget, ExecutionOutcome, InstructionKind, Interpreter};

        let dir =
            std::env::temp_dir().join(format!("yom-driver-modules-interp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir creates");
        let source_path = dir.join("main.yom");
        std::fs::write(
            &source_path,
            "import std.math\n\nfn main():\n    print(math.min(7, 3))\n    print(math.max(-4, -2))\n",
        )
        .expect("source writes");

        let analysis = analyze_path(&source_path);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        assert_eq!(analysis.sources.len(), 2);
        let verified = analysis.verified.expect("verified MIR");
        let result = Interpreter::new().run_main(&verified);
        assert_eq!(result.stdout, "3\n-2\n");
        assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });

        // Node identity: function symbols and names are unique across
        // the merged module, and spans keep their own file identity.
        let module = verified.module();
        let symbols: HashSet<_> = module
            .functions
            .iter()
            .filter_map(|function| function.symbol)
            .collect();
        assert_eq!(symbols.len(), module.functions.len());
        let names: HashSet<_> = module
            .functions
            .iter()
            .map(|function| function.name.as_str())
            .collect();
        assert_eq!(names.len(), module.functions.len());
        let entry_file = analysis.sources.files()[0].id();
        let bundled_file = analysis.sources.files()[1].id();
        assert_ne!(entry_file, bundled_file);
        let main = module
            .functions
            .iter()
            .find(|function| function.name == "main")
            .expect("main");
        assert_eq!(main.span.file(), entry_file);
        let min = module
            .functions
            .iter()
            .find(|function| function.name == "std.math.min")
            .expect("prefixed bundled min");
        assert_eq!(min.span.file(), bundled_file);
        assert_ne!(min.symbol, main.symbol);
        // The qualified calls in `main` target the bundled symbols
        // directly with exactly the two written arguments.
        let mut direct_calls = 0;
        for block in &main.blocks {
            for instruction in &block.instructions {
                if let InstructionKind::Call { target, args, .. } = &instruction.kind
                    && matches!(target, CallTarget::Function(symbol) if *symbol == min.symbol.unwrap())
                {
                    assert_eq!(args.len(), 2);
                    direct_calls += 1;
                }
            }
        }
        assert_eq!(direct_calls, 1);
    }

    #[test]
    fn bundled_module_combines_with_option_specializations() {
        // P3.08 (ADR-016): entry-module `Option[T]` symbols are interned
        // past the entry resolution table, so merging must offset the
        // bundled module past them rather than colliding. The merged
        // module runs in the interpreter with both shapes agreeing.
        use crate::pipeline::analyze_path;
        use yom_mir::{ExecutionOutcome, Interpreter};

        let dir =
            std::env::temp_dir().join(format!("yom-driver-modules-option-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir creates");
        let source_path = dir.join("main.yom");
        std::fs::write(
            &source_path,
            concat!(
                "import std.math\n\n",
                "fn show(value: Option[int]) -> int:\n",
                "    match value:\n",
                "        case Option.Some(n):\n",
                "            return n\n",
                "        case Option.None:\n",
                "            return 0\n\n",
                "fn main():\n",
                "    let base = live_allocations()\n",
                "    let found = Option.Some(math.min(7, 3))\n",
                "    print(show(found))\n",
                "    print(math.max(2, 9))\n",
                "    print(show(Option.None))\n",
            ),
        )
        .expect("source writes");

        let analysis = analyze_path(&source_path);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let verified = analysis.verified.expect("verified MIR");
        // Every merged enum/function symbol is distinct across modules.
        let module = verified.module();
        let mut symbols: Vec<_> = module
            .functions
            .iter()
            .filter_map(|function| function.symbol)
            .collect();
        symbols.extend(module.enums.iter().map(|enumeration| enumeration.symbol));
        let unique: std::collections::HashSet<_> = symbols.iter().copied().collect();
        assert_eq!(unique.len(), symbols.len(), "merged symbols collide");
        let result = Interpreter::new().run_main(&verified);
        assert_eq!(result.stdout, "3\n9\n0\n");
        assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
    }

    #[test]
    fn bundled_module_combines_with_result_specializations() {
        // P3.09 (ADR-016): entry-module `Result[T, E]` symbols are
        // interned past the entry resolution table exactly like
        // `Option[T]` ones, so merging offsets the bundled module
        // past them rather than colliding. The merged module runs in
        // the interpreter with both shapes agreeing.
        use crate::pipeline::analyze_path;
        use yom_mir::{ExecutionOutcome, Interpreter};

        let dir =
            std::env::temp_dir().join(format!("yom-driver-modules-result-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir creates");
        let source_path = dir.join("main.yom");
        std::fs::write(
            &source_path,
            concat!(
                "import std.math\n\n",
                "fn show(value: Result[int, int]) -> int:\n",
                "    match value:\n",
                "        case Result.Ok(n):\n",
                "            return n\n",
                "        case Result.Err(n):\n",
                "            return -n\n\n",
                "fn exercise():\n",
                "    let found: Result[int, int] = Result.Ok(math.min(7, 3))\n",
                "    print(show(found))\n",
                "    print(math.max(2, 9))\n",
                "    print(show(Result.Err(4)))\n\n",
                "fn main():\n",
                "    let base = live_allocations()\n",
                "    exercise()\n",
                "    print(live_allocations() - base)\n",
            ),
        )
        .expect("source writes");

        let analysis = analyze_path(&source_path);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let verified = analysis.verified.expect("verified MIR");
        let module = verified.module();
        let mut symbols: Vec<_> = module
            .functions
            .iter()
            .filter_map(|function| function.symbol)
            .collect();
        symbols.extend(module.enums.iter().map(|enumeration| enumeration.symbol));
        let unique: std::collections::HashSet<_> = symbols.iter().copied().collect();
        assert_eq!(unique.len(), symbols.len(), "merged symbols collide");
        let result = Interpreter::new().run_main(&verified);
        assert_eq!(result.stdout, "3\n9\n-4\n0\n");
        assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
    }

    #[test]
    fn testing_helpers_run_in_the_interpreter_with_unique_identities() {
        use std::collections::HashSet;

        use crate::pipeline::analyze_path;
        use yom_mir::{ExecutionOutcome, Interpreter, TrapKind};

        let dir =
            std::env::temp_dir().join(format!("yom-driver-testing-interp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir creates");
        let source_path = dir.join("multi.yom");
        std::fs::write(
            &source_path,
            "import std.math\n\nimport std.testing\n\nfn main():\n    \
             testing.assert_eq_int(math.min(3, 4), 3)\n    print(math.max(3, 4))\n\n\
             test \"math and testing compose\":\n    \
             testing.assert_eq_int(math.min(3, 4), 3)\n    \
             testing.assert_ne_int(math.min(3, 4), 4)\n",
        )
        .expect("source writes");
        let analysis = analyze_path(&source_path);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        assert_eq!(analysis.sources.len(), 3, "entry plus math plus testing");
        assert_eq!(analysis.sources.files()[1].name(), "std/math.yom");
        assert_eq!(analysis.sources.files()[2].name(), "std/testing.yom");
        let math_file = analysis.sources.files()[1].id();
        let testing_file = analysis.sources.files()[2].id();
        assert_ne!(math_file, testing_file);
        let verified = analysis.verified.as_ref().expect("verified MIR");
        let interpreter = Interpreter::new();
        let main = interpreter.run_main(verified);
        assert_eq!(main.stdout, "4\n");
        assert_eq!(main.outcome, ExecutionOutcome::Exited { code: 0 });
        let test = interpreter.run_test(verified, 0);
        assert_eq!(test.outcome, ExecutionOutcome::Exited { code: 0 });

        // Prefixed names and symbols stay unique across both modules.
        let module = verified.module();
        let symbols: HashSet<_> = module
            .functions
            .iter()
            .filter_map(|function| function.symbol)
            .collect();
        assert_eq!(symbols.len(), module.functions.len());
        for expected in [
            "std.math.min",
            "std.testing.assert_eq_int",
            "std.testing.assert_ne_int",
        ] {
            let function = module
                .functions
                .iter()
                .find(|function| function.name == expected)
                .unwrap_or_else(|| panic!("{expected} is bundled"));
            let expected_file = if expected.starts_with("std.math") {
                math_file
            } else {
                testing_file
            };
            assert_eq!(function.span.file(), expected_file, "{expected}");
        }
        // A failing helper traps at the bundled `assert` with that
        // file's identity, not at the caller's spelling.
        let failing_path = dir.join("failing.yom");
        std::fs::write(
            &failing_path,
            "import std.testing\n\ntest \"equal assertion fails\":\n    \
             testing.assert_eq_int(3, 4)\n",
        )
        .expect("failing source writes");
        let analysis = analyze_path(&failing_path);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            analysis.diagnostics.is_empty(),
            "{:?}",
            analysis.diagnostics
        );
        let testing_file = analysis.sources.files()[1].clone();
        let verified = analysis.verified.expect("verified MIR");
        let failed = Interpreter::new().run_test(&verified, 0);
        match failed.outcome {
            ExecutionOutcome::Trapped {
                kind: TrapKind::AssertionFailed,
                span: Some(span),
            } => {
                assert_eq!(span.file(), testing_file.id());
                let text = &testing_file.text()[span.start()..span.end()];
                assert_eq!(text, "assert actual == expected");
            }
            other => panic!("expected assertion trap, got {other:?}"),
        }
    }

    #[test]
    fn custom_catalog_loads_in_first_appearance_order() {
        let catalog: &[BundledModuleSource] = &[
            BundledModuleSource {
                path: &["std", "b"],
                display_name: "std/b.yom",
                source: "pub fn fb(a: int) -> int:\n    return a\n",
            },
            BundledModuleSource {
                path: &["std", "a"],
                display_name: "std/a.yom",
                source: "pub fn fa(a: int) -> int:\n    return a\n",
            },
        ];
        let entry = parse_source("import std.a\n\nimport std.b\n\nfn main():\n    print(1)\n");
        let mut sources = SourceMap::new();
        let loaded = load_bundled_modules(&mut sources, &entry, catalog).expect("loads");
        let dotted: Vec<String> = loaded.iter().map(LoadedModule::dotted_path).collect();
        assert_eq!(dotted, ["std.a", "std.b"]);
        assert_ne!(loaded[0].source_id, loaded[1].source_id);
    }
}

#[cfg(test)]
mod std_string;
