//! Independent rational oracle, with raw IEEE inputs injected before verification.

use super::conversion_matrix::{packages, run};
use super::*;
use std::fmt::Write as _;
use yom_mir::{AggregateFacts, AggregateRow, ConstValue, InstructionKind, Operand};
use yom_resolve::{ImportedModule, ModuleExport, ModuleExportKind};
use yom_types::IntegerConversion;

type Pair = (String, String, bool, Vec<(String, String)>);

fn number(ty: &str, raw: &str, constants: &mut Vec<ConstValue>) -> String {
    let value = match ty {
        "f32" => ConstValue::Float32(f32::from_bits(u32::from_str_radix(raw, 16).unwrap())),
        "float" | "f64" => {
            ConstValue::Float64(f64::from_bits(u64::from_str_radix(raw, 16).unwrap()))
        }
        _ => return raw.into(),
    };
    constants.push(value);
    "0.0".into()
}

fn typed_program(source: &str, constants: Vec<ConstValue>) -> (SourceMap, VerifiedMir) {
    let mut sources = SourceMap::new();
    let id = sources.add_file("float-matrix.yom", source);
    let parsed = parse(&lex(sources.file(id).unwrap()).tokens);
    assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
    let exports = IntegerConversion::families()
        .enumerate()
        .map(|(index, (dest, mode))| ModuleExport {
            name: IntegerConversion::member(dest, mode),
            symbol: SymbolId::from_index(index),
            span: parsed.module.span,
            kind: ModuleExportKind::IntegerConversion {
                family: index as u8,
            },
        })
        .collect();
    let imports = [ImportedModule {
        path: vec!["std".into(), "convert".into()],
        exports,
    }];
    let resolved = yom_resolve::resolve_module_with_imports(&parsed.module, &imports);
    assert!(
        resolved.diagnostics.is_empty(),
        "{:?}",
        resolved.diagnostics
    );
    let checked = check_module(&parsed.module, &resolved.resolution);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    let mut hir = lower_hir(&parsed.module, &resolved.resolution, &checked.info).unwrap();
    yom_hir::monomorphize(&mut hir).unwrap();
    let mut module = lower_mir(&hir).unwrap();
    let main = module
        .functions
        .iter_mut()
        .find(|f| f.name == "main")
        .unwrap();
    let mut constants = constants.into_iter();
    for instruction in main.blocks.iter_mut().flat_map(|b| &mut b.instructions) {
        if let InstructionKind::Copy {
            source: Operand::Const(value),
            ..
        } = &mut instruction.kind
            && matches!(value, ConstValue::Float32(_) | ConstValue::Float64(_))
        {
            *value = constants.next().unwrap();
        }
    }
    assert_eq!(constants.len(), 0);
    let mut rows = AggregateRow::from_results(&checked.info);
    rows.extend(AggregateRow::from_conversions(&checked.info));
    let verified = yom_mir::verify_module_with_aggregate_facts(
        &module,
        None,
        &Default::default(),
        &Default::default(),
        &AggregateFacts::from_rows(rows),
    )
    .unwrap();
    (sources, verified)
}

fn batch(src: &str, pairs: &[Pair]) {
    let mut program = String::from("import std.convert\n");
    let mut main = String::from("\nfn main():\n");
    let mut constants = Vec::new();
    let mut expected = String::new();
    for (_, dst, total, cases) in pairs {
        let floating = matches!(dst.as_str(), "float" | "f32" | "f64");
        writeln!(program, "\nfn show_{dst}(x: {src}, want: {dst}):").unwrap();
        // IEEE equality determines all nonzero, non-NaN result bits. Observe
        // zero sign via printing; payload and sign of NaNs are not specified.
        let display = if floating {
            "if want != want:\n    print(value != value)\nelse if want == 0.0:\n    print(value)\nelse:\n    print(value == want)"
        } else {
            "print(value == want)"
        };
        let indent = if *total {
            writeln!(program, "    let value = convert.to_{dst}(x)").unwrap();
            "    "
        } else {
            writeln!(program, "    match convert.try_{dst}(x):").unwrap();
            program.push_str("        case Result.Ok(value):\n");
            "            "
        };
        for line in display.lines() {
            writeln!(program, "{indent}{line}").unwrap();
        }
        if !*total {
            program.push_str("        case Result.Err(error):\n            match error:\n");
            for name in ["NonFinite", "OutOfRange", "Inexact"] {
                writeln!(program, "                case FloatConversionError.{name}:").unwrap();
                writeln!(program, "                    print(\"{name}\")").unwrap();
            }
        }
        for (i, (input, output)) in cases.iter().enumerate() {
            let x = number(src, input, &mut constants);
            let zero = if floating { "0000000000000000" } else { "0" };
            let (raw, line) = match output.as_str() {
                "NonFinite" | "OutOfRange" | "Inexact" => (zero, output.as_str()),
                "nan" if dst == "f32" => ("7fc00000", "true"),
                "nan" => ("7ff8000000000000", "true"),
                "00000000" | "0000000000000000" => (output.as_str(), "0"),
                "80000000" | "8000000000000000" if floating => (output.as_str(), "-0"),
                _ => (output.as_str(), "true"),
            };
            let want = number(dst, raw, &mut constants);
            writeln!(main, "    let x_{dst}_{i}: {src} = {x}").unwrap();
            writeln!(main, "    let y_{dst}_{i}: {dst} = {want}").unwrap();
            writeln!(main, "    show_{dst}(x_{dst}_{i}, y_{dst}_{i})").unwrap();
            writeln!(expected, "{line}").unwrap();
        }
    }
    let mut smoke = program.clone();
    smoke.push_str("\nfn main():\n");
    let literal = |name: &str| match name {
        "float" | "f64" | "f32" => "1.0",
        _ => "1",
    };
    for (_, dst, _, _) in pairs {
        writeln!(smoke, "    show_{dst}({}, {})", literal(src), literal(dst)).unwrap();
    }
    let root = TempDir::new(src);
    run(
        src,
        &root.write("main.yom", &smoke),
        &"true\n".repeat(pairs.len()),
    );

    let (sources, verified) = typed_program(&(program + &main), constants);
    let temp = TempDir::new(src);
    let exe = temp.join(&executable_name("matrix"));
    crate::linker::link_entry_for_target(
        &sources,
        &verified,
        yom_codegen::EntryPoint::Main,
        &exe,
        crate::target::DEFAULT_TARGET,
    )
    .unwrap();
    let native = NativeProgram { _temp: temp, exe };
    assert_both_backends(src, &verified, &native, b"", &expected);
}

#[test]
fn f04_float_oracle_both_backends() {
    let pairs: Vec<Pair> = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../native-lab/foundation/cases/F04/float_vectors.json"
    )))
    .unwrap();
    assert_eq!(pairs.len(), 69);
    for group in pairs.chunk_by(|a, b| a.0 == b.0) {
        batch(&group[0].0, group);
    }
}

#[test]
fn f04_float_example_and_package_cleanup() {
    let example = examples_dir()
        .parent()
        .unwrap()
        .join("float_conversions.yom");
    run("float-example", &example, "Precision loss\n");
    for extra in ["", "pub struct Marker:\n    id: int\n\n"] {
        let root = TempDir::new("float-relay");
        let library = format!(
            "import std.convert\n\n{extra}pub fn byte(x: float) -> Result[u8, FloatConversionError]:\n    return convert.try_u8(x)\n"
        );
        let app = r#"import relay
import std.convert

fn next_number(mut count: int, n: float) -> float:
    count += 1
    return n

fn checked(mut count: int, n: float) -> Result[u8, FloatConversionError]:
    var owner = buffer_new()
    buffer_push(owner, 1)
    let b = convert.try_u8(next_number(mut count, n))?
    print(buffer_len(owner))
    return Result.Ok(b)

fn forward(n: float) -> Result[u8, FloatConversionError]:
    let b = relay.byte(n)?
    return Result.Ok(b)

fn show(n: float):
    match forward(n):
        case Result.Ok(value):
            print(value)
        case Result.Err(error):
            match error:
                case FloatConversionError.NonFinite:
                    print("NonFinite")
                case FloatConversionError.OutOfRange:
                    print("OutOfRange")
                case FloatConversionError.Inexact:
                    print("Inexact")

fn main():
    var count = 0
    discard_result(checked(mut count, 255.0))
    print(count)
    discard_result(checked(mut count, 0.5))
    print(count)
    show(-0.5)
    show(0.5)
    show(255.0)
    show(255.5)
"#;
        let path = packages(&root, "relay", &library, app);
        run(
            "float-relay",
            &path,
            "1\n1\n2\nOutOfRange\nInexact\n255\nOutOfRange\n",
        );
    }
}
