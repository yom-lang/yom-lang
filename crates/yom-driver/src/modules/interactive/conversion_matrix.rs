//! F04-02A decimal oracle applied to ordinary source applications.

use super::*;
use std::collections::HashSet;
use std::fmt::Write as _;

type Interval = (&'static str, i128, i128);

const RANGES: [Interval; 10] = [
    ("i8", -128, 127),
    ("i16", -32768, 32767),
    ("i32", -2147483648, 2147483647),
    ("i64", -9223372036854775808, 9223372036854775807),
    ("int", -9223372036854775808, 9223372036854775807),
    ("u8", 0, 255),
    ("u16", 0, 65535),
    ("u32", 0, 4294967295),
    ("u64", 0, 18446744073709551615),
    ("usize", 0, 18446744073709551615),
];

fn fixture_values(source: Interval, destination: Interval) -> Vec<i128> {
    let (ty, low, high) = source;
    if ty == "u8" {
        return (0..=255).collect();
    }
    let mut values = vec![low, high, -1, 0, 1];
    for endpoint in [destination.1, destination.2] {
        values.extend([endpoint - 1, endpoint, endpoint + 1]);
    }
    values.retain(|value| (low..=high).contains(value));
    values.sort_unstable();
    values.dedup();
    values
}

fn expect_line(out: &mut String, (_, min, max): Interval, n: i128) {
    if (min..=max).contains(&n) {
        writeln!(out, "{n}").unwrap();
    } else {
        out.push_str("OutOfRange\n");
    }
}

pub(super) fn run(label: &str, path: &Path, expected: &str) {
    let (_, verified) = analyze_ok(path);
    let native = build_native_program(label, path);
    assert_both_backends(label, &verified, &native, b"", expected);
}

#[test]
fn convert_integer_matrix() {
    let mut pairs = HashSet::new();
    let (mut total, mut checked, mut lines) = (0, 0, 0);
    for source @ (src, low, high) in RANGES {
        let mut program = String::from("import std.convert\n");
        for (dst, min, max) in RANGES {
            assert!(pairs.insert((src, dst)));
            writeln!(program, "\nfn show_{dst}(x: {src}):").unwrap();
            if min <= low && high <= max {
                total += 1;
                writeln!(program, "    print(convert.to_{dst}(x))").unwrap();
            } else {
                checked += 1;
                writeln!(program, "    match convert.try_{dst}(x):").unwrap();
                program.push_str("        case Result.Ok(value):\n            print(value)\n");
                program.push_str(
                    "        case Result.Err(error):\n            print(\"OutOfRange\")\n",
                );
            }
        }
        program.push_str("\nfn main():\n");
        let mut expected = String::new();
        if src == "u8" {
            program.push_str(
                "    var count: int = 0\n    var byte: u8 = 0\n    while count <= 255:\n",
            );
            for (dst, _, _) in RANGES {
                writeln!(program, "        show_{dst}(byte)").unwrap();
            }
            program.push_str("        if count == 255:\n            break\n        count += 1\n        byte += 1\n");
            for n in fixture_values(source, source) {
                for destination in RANGES {
                    expect_line(&mut expected, destination, n);
                }
            }
            assert_eq!(expected.lines().count(), 2560);
        } else {
            for destination @ (dst, _, _) in RANGES {
                for (i, n) in fixture_values(source, destination).into_iter().enumerate() {
                    writeln!(program, "    let x_{dst}_{i}: {src} = {n}").unwrap();
                    writeln!(program, "    show_{dst}(x_{dst}_{i})").unwrap();
                    expect_line(&mut expected, destination, n);
                }
            }
        }
        let temp = TempDir::new(src);
        run(src, &temp.write("main.yom", &program), &expected);
        lines += expected.lines().count();
    }
    assert_eq!((pairs.len(), total, checked, lines), (100, 41, 59, 3103));
}

#[test]
fn convert_example_parity() {
    let path = examples_dir()
        .parent()
        .unwrap()
        .join("integer_conversions.yom");
    let (_, verified) = analyze_ok(&path);
    let main = verified
        .module()
        .functions
        .iter()
        .find(|f| f.name == "main")
        .unwrap();
    let instructions = main.blocks.iter().flat_map(|block| &block.instructions);
    let mut count = 0;
    for instruction in instructions {
        match instruction.kind {
            yom_mir::InstructionKind::Convert { .. } => count += 1,
            yom_mir::InstructionKind::Call {
                target: yom_mir::CallTarget::Function(_) | yom_mir::CallTarget::Foreign(_),
                ..
            } => panic!("conversion lowered as a regular call"),
            _ => {}
        }
    }
    assert_eq!(count, 2);
    let native = build_native_program("example", &path);
    assert_both_backends("example", &verified, &native, b"", "255\n255\n");
}

fn manifest(name: &str) -> String {
    format!(
        "schema_version = 1\n\n[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nentry = \"src/lib.yom\"\n"
    )
}

pub(super) fn packages(root: &TempDir, name: &str, lib: &str, app: &str) -> PathBuf {
    for package in ["app", name] {
        fs::create_dir_all(root.join(&format!("{package}/src"))).unwrap();
    }
    root.write(&format!("{name}/yom.toml"), &manifest(name));
    root.write(&format!("{name}/src/lib.yom"), lib);
    let dependency = format!("\n[dependencies]\n{name} = {{ path = \"../{name}\" }}\n");
    root.write("app/yom.toml", &(manifest("app") + &dependency));
    root.write("app/src/lib.yom", app)
}

#[test]
fn convert_manifest_routes() {
    for extra in ["", "pub struct Marker:\n    id: int\n\n"] {
        let root = TempDir::new("relay");
        let library = format!(
            "import std.convert\n\n{extra}pub fn as_byte(n: int) -> Result[u8, ConversionError]:\n    return convert.try_u8(n)\n"
        );
        let app = r#"import relay
import std.convert

fn relay_byte(n: int) -> Result[u8, ConversionError]:
    let b = relay.as_byte(n)?
    return convert.try_u8(convert.to_int(b))

fn unused(n: int) -> Result[u8, ConversionError]:
    return relay.as_byte(n)

fn show(n: int):
    match relay_byte(n):
        case Result.Ok(value):
            print(value)
        case Result.Err(error):
            match error:
                case ConversionError.OutOfRange:
                    print("OutOfRange")

fn main():
    show(-1)
    show(255)
    show(256)
"#;
        let path = packages(&root, "relay", &library, app);
        run("relay", &path, "OutOfRange\n255\nOutOfRange\n");
        let query = crate::editor::analyze_workspace(
            std::slice::from_ref(&root.path),
            &[(path, app.into(), 1)],
            0,
            app.find("to_int").unwrap(),
        )
        .expect("project query");
        assert!(query.definition.is_none());
    }
}

#[test]
fn convert_generic_expression_paths() {
    let root = TempDir::new("generic-expressions");
    let path = root.write(
        "main.yom",
        r#"import std.convert

fn witness(b: u8) -> u8:
    print("once")
    return b

fn increment[T](tag: T, b: u8) -> int:
    return convert.to_int(b) + 1

fn positive[T](tag: T, b: u8) -> bool:
    return convert.to_int(b) > 0

fn exercise[T](tag: T, b: u8, n: int):
    convert.to_int(b)
    convert.to_int(witness(b))
    print(convert.to_int(b))
    let next = convert.to_int(b) + 1
    if convert.to_int(b) > 0:
        print(next)
    else:
        print(0)
    let outcome = convert.try_u8(n)
    match outcome:
        case Result.Ok(value):
            print(convert.to_int(value))
        case Result.Err(error):
            print("OutOfRange")

fn main():
    let byte: u8 = 255
    let zero: u8 = 0
    print(increment(true, byte))
    print(increment(1, zero))
    print(positive(true, byte))
    print(positive(1, zero))
    exercise(true, byte, 255)
    exercise(true, zero, -1)
    exercise(1, byte, 256)
    exercise(1, zero, 0)
"#,
    );
    run(
        "generic-expressions",
        &path,
        concat!(
            "256\n1\ntrue\nfalse\n",
            "once\n255\n256\n255\nonce\n0\n0\nOutOfRange\n",
            "once\n255\n256\nOutOfRange\nonce\n0\n0\n0\n",
        ),
    );
}

#[test]
fn convert_generic_concrete_error_patterns() {
    let root = TempDir::new("generic-concrete-errors");
    let path = root.write(
        "main.yom",
        r#"import std.convert

fn checked[T](tag: T, n: int) -> Result[u8, ConversionError]:
    if n < 0:
        return Result.Err(ConversionError.OutOfRange)
    return convert.try_u8(n)

fn describe[T](tag: T, n: int) -> int:
    match convert.try_u8(n):
        case Result.Ok(value):
            return convert.to_int(value)
        case Result.Err(error):
            match error:
                case ConversionError.OutOfRange:
                    return 0
    return 1

fn nested[T](tag: T, take outcome: Result[u8, ConversionError]) -> Result[u8, ConversionError]:
    match outcome:
        case Result.Ok(value):
            return Result.Ok(value)
        case Result.Err(error):
            match error:
                case ConversionError.OutOfRange:
                    return Result.Err(ConversionError.OutOfRange)

fn show(take outcome: Result[u8, ConversionError]):
    match outcome:
        case Result.Ok(value):
            print(value)
        case Result.Err(error):
            match error:
                case ConversionError.OutOfRange:
                    print("OutOfRange")

fn main():
    let first = checked(true, 255)
    show(move first)
    let second = checked(1, 256)
    show(move second)
    let third = checked(true, -1)
    show(move third)
    print(describe(true, 255))
    print(describe(1, 256))
    let ok = checked(true, 7)
    let nested_ok = nested(true, move ok)
    show(move nested_ok)
    let bad = checked(1, 256)
    let nested_bad = nested(true, move bad)
    show(move nested_bad)
"#,
    );
    run(
        "generic-concrete-errors",
        &path,
        "255\nOutOfRange\nOutOfRange\n255\n0\n7\nOutOfRange\n",
    );
}

#[test]
fn convert_generics_and_cleanup() {
    let root = TempDir::new("generic");
    let path = root.write(
        "main.yom",
        r#"import std.convert

fn f[T](tag: T, b: u8) -> int:
    return convert.to_int(b)

fn g[T](tag: T, n: int) -> Result[u8, ConversionError]:
    return convert.try_u8(n)

fn mark(n: int) -> int:
    print(n)
    return n

fn checked(n: int) -> Result[u8, ConversionError]:
    let text = "owned" + " value"
    let byte = convert.try_u8(mark(n))?
    print(text)
    return Result.Ok(byte)

fn show(take outcome: Result[u8, ConversionError]):
    match outcome:
        case Result.Ok(value):
            print(value)
        case Result.Err(error):
            print("OutOfRange")

fn main():
    let byte: u8 = 255
    print(f(true, byte))
    print(f(1, byte))
    print(byte)
    let one = g(true, 255)
    show(move one)
    let two = g(1, 256)
    show(move two)
    let success = checked(255)
    show(move success)
    let failure = checked(-1)
    show(move failure)
    match convert.parse_int("255"):
        case Result.Ok(n):
            print(n)
        case Result.Err(error):
            print("parse error")
"#,
    );
    run(
        "generic",
        &path,
        "255\n255\n255\n255\nOutOfRange\n255\nowned value\n255\n-1\nOutOfRange\n255\n",
    );
}

#[test]
fn convert_png_byte_copy() {
    let root = TempDir::new("png");
    let path = root.write(
        "main.yom",
        r#"import std.convert

fn byte_value(b: u8) -> int:
    return convert.to_int(b)

fn main():
    var bytes = buffer_new()
    buffer_push(bytes, 0)
    buffer_push(bytes, 1)
    buffer_push(bytes, 127)
    buffer_push(bytes, 128)
    buffer_push(bytes, 255)
    print(byte_value(buffer_get(bytes, 0)))
    print(byte_value(buffer_get(bytes, 1)))
    print(byte_value(buffer_get(bytes, 2)))
    print(byte_value(buffer_get(bytes, 3)))
    print(byte_value(buffer_get(bytes, 4)))
"#,
    );
    run("png", &path, "0\n1\n127\n128\n255\n");
}

#[test]
fn convert_single_evaluation() {
    let root = TempDir::new("effects");
    let path = root.write(
        "main.yom",
        r#"import std.convert

fn next_byte(mut count: int) -> u8:
    count += 1
    return 255

fn next_number(mut count: int, n: int) -> int:
    count += 1
    print(n)
    return n

fn checked(mut count: int, n: int) -> Result[u8, ConversionError]:
    var owner = buffer_new()
    buffer_push(owner, 1)
    let byte = convert.try_u8(next_number(mut count, n))?
    print(buffer_len(owner))
    return Result.Ok(byte)

fn translated(n: int) -> Result[u8, int]:
    var owner = buffer_new()
    buffer_push(owner, 1)
    match convert.try_u8(n):
        case Result.Ok(value):
            return Result.Ok(value)
        case Result.Err(error):
            return Result.Err(buffer_len(owner))

fn main():
    var count = 0
    print(convert.to_int(convert.to_int(next_byte(mut count))))
    print(count)
    discard_result(checked(mut count, 255))
    print(count)
    discard_result(checked(mut count, 256))
    print(count)
    discard_result(checked(mut count, -1))
    print(count)
    discard_result(translated(255))
    discard_result(translated(256))
    discard_result(convert.try_u8(-1))
    discard_result(convert.try_u8(255))
    discard_result(convert.try_u8(256))
    print(convert.to_int(255))
"#,
    );
    run("effects", &path, "255\n1\n255\n1\n2\n256\n3\n-1\n4\n255\n");
}

#[test]
fn convert_nonmodule_bindings() {
    let root = TempDir::new("shadow");
    let path = root.write(
        "main.yom",
        r#"struct Value:
    number: int
    fn to_int(self) -> int:
        return self.number

fn to_u8(x: int) -> int:
    return x

fn main():
    let convert = Value { number: 17 }
    print(convert.to_int())
    print(to_u8(256))
    let ConversionError = 9
    print(ConversionError)
"#,
    );
    run("shadow", &path, "17\n256\n9\n");
}

#[test]
fn convert_placeholder_collision() {
    use yom_resolve::{
        ImportedModule, ModuleExport, ModuleExportKind, resolve_module_with_imports,
    };

    let parsed = parse_source(
        "import std.convert\n\nfn main():\n    print(convert.to_int(1))\n    print(convert.to_int(2))\n    discard_result(convert.parse_int(\"3\"))\n",
    );
    let export = |name: &str, kind| ModuleExport {
        name: name.into(),
        symbol: SymbolId::from_index(8),
        span: parsed.module.span,
        kind,
    };
    let imports = [ImportedModule {
        path: vec!["std".into(), "convert".into()],
        exports: vec![
            export("to_int", ModuleExportKind::IntegerConversion { family: 8 }),
            export("parse_int", ModuleExportKind::Function),
        ],
    }];
    let resolved = resolve_module_with_imports(&parsed.module, &imports);
    assert!(
        resolved.diagnostics.is_empty(),
        "{:?}",
        resolved.diagnostics
    );
    let resolution = resolved.resolution;
    let uses: Vec<_> = resolution
        .names()
        .iter()
        .filter(|name| resolution.conversion_family(name.symbol) == Some(8))
        .collect();
    assert_eq!(uses.len(), 2);
    assert_eq!(uses[0].symbol, uses[1].symbol);
    assert_eq!(resolution.external_functions().len(), 1);
    assert_ne!(uses[0].symbol, resolution.external_functions()[0].symbol);
}

#[test]
fn convert_wrong_mode_matrix() {
    let root = TempDir::new("wrong-mode");
    let output = root.join(&executable_name("rejected"));
    for (src, low, high) in RANGES {
        for (dst, min, max) in RANGES {
            let (wrong, correct) = if min <= low && high <= max {
                ("try", "to")
            } else {
                ("to", "try")
            };
            let callee = format!("convert.{wrong}_{dst}");
            let source = format!(
                "import std.convert\n\nfn main():\n    let x: {src} = {low}\n    {callee}(x)\n"
            );
            let result = build_file(&root.write("main.yom", &source), &output);
            assert!(!result.internal && result.artifact.is_none() && !output.exists());
            let [d] = result.diagnostics.as_slice() else {
                panic!("{source}: {:?}", result.diagnostics);
            };
            assert_eq!(d.code.as_str(), "E2007", "{source}");
            let span = d.span.unwrap();
            assert_eq!(&source[span.start()..span.end()], callee);
            for detail in [
                format!("[{low}, {high}]"),
                format!("[{min}, {max}]"),
                format!("convert.{correct}_{dst}"),
            ] {
                assert!(d.message.contains(&detail), "{}", d.message);
            }
        }
    }
}

#[test]
fn convert_project_identity_controls() {
    let root = TempDir::new("project");
    let app = packages(
        &root,
        "convert",
        "pub fn to_int(x: string) -> int:\n    return 17\n",
        "import convert\n\nfn main():\n    print(convert.to_int(\"hi\"))\n",
    );
    run("project", &app, "17\n");
    fs::write(
        &app,
        "import convert\nimport std.convert\n\nfn main():\n    print(1)\n",
    )
    .unwrap();
    assert_eq!(diagnostic_codes(&app), ["E2003"]);
    let root = TempDir::new("nominal");
    let app = packages(
        &root,
        "other",
        "pub enum RangeProblem:\n    OutOfRange\n\npub fn try_u8(n: int) -> Result[u8, RangeProblem]:\n    return Result.Err(RangeProblem.OutOfRange)\n",
        "import other\n\nfn f() -> Result[u8, ConversionError]:\n    return other.try_u8(1)\n\nfn main():\n    print(1)\n",
    );
    assert_eq!(diagnostic_codes(&app), ["E2005"]);
    root.write(
        "other/src/lib.yom",
        "pub enum ConversionError:\n    OutOfRange\n",
    );
    fs::write(&app, "import other\n\nfn main():\n    print(1)\n").unwrap();
    assert_eq!(diagnostic_codes(&app), ["E2023"]);
}
