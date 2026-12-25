//! Shared parser test helpers.

#![allow(dead_code)]

use yom_ast::{
    AssignOp, BinaryOp, Block, ContractKind, Expr, ExprKind, Function, Module, Stmt, StmtKind,
    Test, UnaryOp,
};
use yom_lexer::{LexResult, lex};
use yom_parser::{ParseResult, parse};
use yom_source::{SourceFile, SourceId};

pub fn lex_source(text: &str) -> LexResult {
    let file = SourceFile::new(SourceId::from_index(0), "test.yom", text);
    lex(&file)
}

pub fn parse_source(text: &str) -> (LexResult, ParseResult) {
    let lexed = lex_source(text);
    let parsed = parse(&lexed.tokens);
    (lexed, parsed)
}

pub fn parse_ok(text: &str) -> Module {
    let (lexed, parsed) = parse_source(text);
    assert!(
        lexed.diagnostics.is_empty(),
        "lexer diagnostics: {:?}",
        lexed.diagnostics
    );
    assert!(
        parsed.diagnostics.is_empty(),
        "parser diagnostics: {:?}",
        parsed.diagnostics
    );
    parsed.module
}

pub fn codes(text: &str) -> Vec<String> {
    let (lexed, parsed) = parse_source(text);
    lexed
        .diagnostics
        .iter()
        .chain(parsed.diagnostics.iter())
        .map(|diagnostic| diagnostic.code.as_str().to_owned())
        .collect()
}

pub fn render_expr(expr: &Expr) -> String {
    match &expr.kind {
        ExprKind::IntLit(value) => format!("Int({value})"),
        ExprKind::FloatLit(value) => format!("Float({value:?})"),
        ExprKind::BoolLit(value) => format!("Bool({value})"),
        ExprKind::StringLit(value) => format!("String({value:?})"),
        ExprKind::Name(ident) => format!("Name({})", ident.name),
        ExprKind::Unary { op, operand } => {
            let op = match op {
                UnaryOp::Not => "Not",
                UnaryOp::Neg => "Neg",
            };
            format!("Unary({op}, {})", render_expr(operand))
        }
        ExprKind::Binary { op, left, right } => {
            let op = match op {
                BinaryOp::Add => "Add",
                BinaryOp::Sub => "Sub",
                BinaryOp::Mul => "Mul",
                BinaryOp::Div => "Div",
                BinaryOp::Rem => "Rem",
                BinaryOp::Eq => "Eq",
                BinaryOp::Ne => "Ne",
                BinaryOp::Lt => "Lt",
                BinaryOp::Le => "Le",
                BinaryOp::Gt => "Gt",
                BinaryOp::Ge => "Ge",
                BinaryOp::And => "And",
                BinaryOp::Or => "Or",
            };
            format!("({op} {} {})", render_expr(left), render_expr(right))
        }
        ExprKind::Call { callee, args } => {
            let args: Vec<String> = args.iter().map(render_expr).collect();
            format!("Call({}, [{}])", render_expr(callee), args.join(", "))
        }
        ExprKind::Member { object, field } => {
            format!("Member({}, {})", render_expr(object), field.name)
        }
        ExprKind::Index { object, index } => {
            format!("Index({}, {})", render_expr(object), render_expr(index))
        }
    }
}

fn render_block(block: &Block, indent: usize, output: &mut String) {
    let pad = " ".repeat(indent);
    output.push_str(&format!("{pad}block\n"));
    for statement in &block.statements {
        render_statement(statement, indent + 2, output);
    }
}

fn render_statement(statement: &Stmt, indent: usize, output: &mut String) {
    let pad = " ".repeat(indent);
    match &statement.kind {
        StmtKind::Let {
            mutable,
            name,
            ty,
            value,
        } => {
            let keyword = if *mutable { "var" } else { "let" };
            let ty = ty
                .as_ref()
                .map(|ty| format!(": {}", ty.name.name))
                .unwrap_or_default();
            output.push_str(&format!(
                "{pad}{keyword} {}{ty} = {}\n",
                name.name,
                render_expr(value)
            ));
        }
        StmtKind::Assign { target, op, value } => {
            let op = match op {
                AssignOp::Assign => "=",
                AssignOp::AddAssign => "+=",
                AssignOp::SubAssign => "-=",
            };
            output.push_str(&format!(
                "{pad}assign {} {op} {}\n",
                target.name,
                render_expr(value)
            ));
        }
        StmtKind::Expr(expr) => {
            output.push_str(&format!("{pad}expr {}\n", render_expr(expr)));
        }
        StmtKind::Return { value } => match value {
            Some(value) => output.push_str(&format!("{pad}return {}\n", render_expr(value))),
            None => output.push_str(&format!("{pad}return\n")),
        },
        StmtKind::Assert { condition } => {
            output.push_str(&format!("{pad}assert {}\n", render_expr(condition)));
        }
        StmtKind::If {
            condition,
            then_block,
            else_block,
        } => {
            output.push_str(&format!("{pad}if {}\n", render_expr(condition)));
            render_block(then_block, indent + 2, output);
            if let Some(else_block) = else_block {
                output.push_str(&format!("{pad}else\n"));
                render_block(else_block, indent + 2, output);
            }
        }
        StmtKind::While { condition, body } => {
            output.push_str(&format!("{pad}while {}\n", render_expr(condition)));
            render_block(body, indent + 2, output);
        }
        StmtKind::Break => output.push_str(&format!("{pad}break\n")),
        StmtKind::Continue => output.push_str(&format!("{pad}continue\n")),
    }
}

fn render_function(function: &Function, output: &mut String) {
    let visibility = if function.is_pub { "pub " } else { "" };
    let params: Vec<String> = function
        .params
        .iter()
        .map(|param| format!("{}: {}", param.name.name, param.ty.name.name))
        .collect();
    let returns = function
        .return_type
        .as_ref()
        .map(|ty| format!(" -> {}", ty.name.name))
        .unwrap_or_default();
    output.push_str(&format!(
        "{visibility}fn {}({}){returns}\n",
        function.name.name,
        params.join(", ")
    ));
    for clause in &function.contracts {
        let keyword = match clause.kind {
            ContractKind::Requires => "requires",
            ContractKind::Ensures => "ensures",
        };
        output.push_str(&format!("  {keyword} {}\n", render_expr(&clause.expr)));
    }
    render_block(&function.body, 2, output);
}

fn render_test(test: &Test, output: &mut String) {
    output.push_str(&format!("test {:?}\n", test.name));
    render_block(&test.body, 2, output);
}

pub fn render_module(module: &Module) -> String {
    let mut output = String::new();
    for import in &module.imports {
        let path: Vec<&str> = import.path.iter().map(|part| part.name.as_str()).collect();
        output.push_str(&format!("import {}\n", path.join(".")));
    }
    for function in &module.functions {
        render_function(function, &mut output);
    }
    for test in &module.tests {
        render_test(test, &mut output);
    }
    output
}
