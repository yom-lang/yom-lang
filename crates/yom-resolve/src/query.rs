//! Scope queries over a resolved module for editor analysis (DX.09).
//!
//! [`visible_symbol_ids`] answers which declarations a cursor byte offset
//! can refer to, using the same scope structure the resolver walks:
//! module declarations are visible everywhere, a function's parameters
//! and `result` (in `ensures` clauses) are visible only inside that
//! function, and `let`/`var`, `with` and match-arm bindings are visible
//! only after their declaration and inside their enclosing block. An
//! inner binding shadows an outer declaration of the same name. This
//! crate walks the AST here because the driver intentionally does not
//! depend on the AST crate directly.

use yom_ast::{Block, ContractKind, Function, Module, Test};
use yom_source::SourceSpan;

use crate::symbol::{Resolution, SymbolId, SymbolKind};

/// Returns the symbols whose declarations are in scope at `cursor` (a
/// UTF-8 byte offset in the module text), innermost binding winning per
/// name, in declaration order with shadowed module names keeping their
/// original position.
///
/// Only declarations the resolver recorded are returned, so unknown or
/// still-typed names never leak into completions. Method names are not
/// bare-name declarations and are excluded; the `self` receiver is a
/// keyword rather than a completable identifier and is also excluded.
pub fn visible_symbol_ids(
    module: &Module,
    resolution: &Resolution,
    cursor: usize,
) -> Vec<SymbolId> {
    let mut visible: Vec<SymbolId> = Vec::new();
    for symbol in resolution.symbols().symbols() {
        let module_scope = match symbol.kind {
            SymbolKind::Builtin => true,
            SymbolKind::Function
            | SymbolKind::Struct
            | SymbolKind::Enum
            | SymbolKind::Module => symbol.span.is_some(),
            SymbolKind::Method
            | SymbolKind::Parameter
            | SymbolKind::Local
            | SymbolKind::Result => false,
        };
        if module_scope {
            add_visible(&mut visible, resolution, symbol.id);
        }
    }

    if let Some(function) = enclosing_function(module, cursor) {
        add_function_scope(function, resolution, cursor, &mut visible);
    } else if let Some(test) = enclosing_test(module, cursor) {
        walk_block(&test.body, resolution, cursor, &mut visible);
    }
    visible
}

/// Adds `id` to `visible`, replacing an existing entry of the same name
/// so the innermost binding wins while declaration order stays stable.
fn add_visible(visible: &mut Vec<SymbolId>, resolution: &Resolution, id: SymbolId) {
    let Some(symbol) = resolution.symbols().get(id) else {
        return;
    };
    if symbol.name.is_empty() || symbol.name == "<error>" {
        return;
    }
    if let Some(existing) = visible.iter_mut().find(|candidate| {
        resolution
            .symbols()
            .get(**candidate)
            .is_some_and(|candidate| candidate.name == symbol.name)
    }) {
        *existing = id;
        return;
    }
    visible.push(id);
}

/// Returns whether `cursor` lies in the half-open byte `span`, treating
/// the end offset as still on the span so a cursor just past the last
/// character of an identifier counts as on that identifier.
fn contains(span: SourceSpan, cursor: usize) -> bool {
    span.start() <= cursor && cursor <= span.end()
}

/// Returns the function or method whose whole span contains `cursor`,
/// preferring the smallest such span.
fn enclosing_function<'a>(module: &'a Module, cursor: usize) -> Option<&'a Function> {
    module
        .functions
        .iter()
        .chain(
            module
                .structs
                .iter()
                .flat_map(|structure| structure.methods.iter()),
        )
        .filter(|function| contains(function.span, cursor))
        .min_by_key(|function| function.span.end() - function.span.start())
}

/// Returns the test whose whole span contains `cursor`, if any.
fn enclosing_test<'a>(module: &'a Module, cursor: usize) -> Option<&'a Test> {
    module
        .tests
        .iter()
        .filter(|test| contains(test.span, cursor))
        .min_by_key(|test| test.span.end() - test.span.start())
}

/// Adds a function's parameters (and, inside an `ensures` clause, its
/// `result` binding) plus the body locals in scope at `cursor`.
fn add_function_scope(
    function: &Function,
    resolution: &Resolution,
    cursor: usize,
    visible: &mut Vec<SymbolId>,
) {
    // Contract clauses precede the body: body locals are never in scope
    // inside them, exactly as the resolver resolves them.
    for clause in &function.contracts {
        if contains(clause.span, cursor) {
            for param in &function.params {
                if let Some(id) = resolution.symbol_at(param.name.span) {
                    add_visible(visible, resolution, id);
                }
            }
            if clause.kind == ContractKind::Ensures {
                for recorded in resolution.names() {
                    let inside = recorded.span.start() >= clause.span.start()
                        && recorded.span.end() <= clause.span.end();
                    if inside
                        && resolution
                            .symbols()
                            .get(recorded.symbol)
                            .is_some_and(|symbol| symbol.kind == SymbolKind::Result)
                    {
                        add_visible(visible, resolution, recorded.symbol);
                    }
                }
            }
            return;
        }
    }
    for param in &function.params {
        if let Some(id) = resolution.symbol_at(param.name.span) {
            add_visible(visible, resolution, id);
        }
    }
    walk_block(&function.body, resolution, cursor, visible);
}

/// Walks `block` in statement order mirroring resolver scopes: a
/// `let`/`var` binding joins the scope only after its whole statement,
/// and nested-block bindings never escape their block.
///
/// On entry `visible` holds the bindings inherited from enclosing
/// scopes. When `cursor` is located inside this block (including the
/// gaps between its statements), `visible` is replaced with the
/// bindings in scope at the cursor and `true` is returned. When the
/// cursor is past the block, `visible` is left unchanged and `false`
/// is returned so the caller keeps its own scope.
fn walk_block(
    block: &Block,
    resolution: &Resolution,
    cursor: usize,
    visible: &mut Vec<SymbolId>,
) -> bool {
    let mut current = visible.clone();
    for statement in &block.statements {
        if cursor < statement.span.start() {
            *visible = current;
            return true;
        }
        if contains(statement.span, cursor) {
            match &statement.kind {
                yom_ast::StmtKind::If {
                    condition,
                    then_block,
                    else_block,
                } => {
                    if contains(condition.span, cursor) {
                        *visible = current;
                        return true;
                    }
                    let mut scoped = current.clone();
                    if walk_block(then_block, resolution, cursor, &mut scoped) {
                        *visible = scoped;
                        return true;
                    }
                    if let Some(else_block) = else_block {
                        let mut scoped = current.clone();
                        if walk_block(else_block, resolution, cursor, &mut scoped) {
                            *visible = scoped;
                            return true;
                        }
                    }
                    *visible = current;
                    return true;
                }
                yom_ast::StmtKind::While {
                    condition,
                    invariants,
                    body,
                } => {
                    let in_header = contains(condition.span, cursor)
                        || invariants
                            .iter()
                            .any(|invariant| contains(invariant.span, cursor));
                    if in_header {
                        *visible = current;
                        return true;
                    }
                    let mut scoped = current.clone();
                    if walk_block(body, resolution, cursor, &mut scoped) {
                        *visible = scoped;
                        return true;
                    }
                    *visible = current;
                    return true;
                }
                yom_ast::StmtKind::With {
                    name, value, body,
                } => {
                    if contains(value.span, cursor) {
                        *visible = current;
                        return true;
                    }
                    let mut scoped = current.clone();
                    if let Some(id) = resolution.symbol_at(name.span) {
                        add_visible(&mut scoped, resolution, id);
                    }
                    walk_block(body, resolution, cursor, &mut scoped);
                    *visible = scoped;
                    return true;
                }
                yom_ast::StmtKind::Match { scrutinee, arms } => {
                    if contains(scrutinee.span, cursor) {
                        *visible = current;
                        return true;
                    }
                    for arm in arms {
                        if contains(arm.span, cursor) {
                            let mut scoped = current.clone();
                            for binding in &arm.bindings {
                                if let Some(id) = resolution.symbol_at(binding.span) {
                                    add_visible(&mut scoped, resolution, id);
                                }
                            }
                            walk_block(&arm.body, resolution, cursor, &mut scoped);
                            *visible = scoped;
                            return true;
                        }
                    }
                    *visible = current;
                    return true;
                }
                _ => {
                    *visible = current;
                    return true;
                }
            }
        }
        // The cursor is past this statement: a `let`/`var` binding it
        // declared is in scope for the following statements.
        if let yom_ast::StmtKind::Let { name, .. } = &statement.kind
            && let Some(id) = resolution.symbol_at(name.span)
        {
            add_visible(&mut current, resolution, id);
        }
    }
    if cursor <= block.span.end() {
        *visible = current;
        return true;
    }
    false
}
