//! End-to-end integer conversions through the public `std.convert` module.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use yom_driver::build_file;

struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn convert_public_example() {
    let source =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/integer_conversions.yom");
    let dir = std::env::temp_dir().join(format!("yom-convert-example-{}", std::process::id()));
    fs::create_dir(&dir).expect("create native output directory");
    let temp = TempDir(dir);
    let executable = temp
        .0
        .join("example")
        .with_extension(std::env::consts::EXE_EXTENSION);
    let outcome = build_file(&source, &executable);
    assert!(
        !outcome.has_errors() && outcome.artifact.is_some(),
        "example build failed: {:#?}",
        outcome.diagnostics
    );
    let output = Command::new(&executable)
        .output()
        .expect("run native conversion example");
    assert!(output.status.success(), "example failed: {output:?}");
    assert_eq!(output.stdout, b"255\n255\n");
}

fn reject(source: &str, code: &str, primary: &str, related: Option<&str>) -> usize {
    rejection(source, code, primary, related).0
}

fn rejection(
    source: &str,
    code: &str,
    primary: &str,
    related: Option<&str>,
) -> (usize, String, Vec<String>) {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let index = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yom-convert-{}-{index}", std::process::id()));
    fs::create_dir(&dir).unwrap();
    let temp = TempDir(dir);
    let path = temp.0.join("main.yom");
    fs::write(&path, source).unwrap();
    let output = temp.0.join("rejected.exe");
    let result = build_file(&path, &output);
    assert!(result.artifact.is_none() && !output.exists(), "{source}");
    assert!(!result.internal, "{:?}", result.diagnostics);
    let [diagnostic] = result.diagnostics.as_slice() else {
        panic!("{source}\n{:?}", result.diagnostics);
    };
    assert_eq!(diagnostic.code.as_str(), code, "{source}\n{diagnostic:?}");
    let span = diagnostic.span.unwrap();
    assert_eq!(&source[span.start()..span.end()], primary, "{source}");
    if let Some(expected) = related {
        let span = diagnostic.related[0].span.unwrap();
        assert_eq!(&source[span.start()..span.end()], expected, "{source}");
    }
    (
        span.start(),
        diagnostic.message.clone(),
        diagnostic
            .related
            .iter()
            .map(|r| r.message.clone())
            .collect(),
    )
}

fn check_family_messages(member: &str, label: &str, expected: &str) {
    let callee = format!("convert.{member}");
    let check = |body: &str, code: &str, primary: &str, message: &str, related: bool| {
        let source = format!("import std.convert\n\n{body}\n");
        let (_, actual, labels) = rejection(&source, code, primary, related.then_some(&callee));
        assert_eq!(actual, message, "{source}");
        if related {
            assert_eq!(labels, [label], "{source}");
        } else {
            assert!(labels.is_empty(), "{source}: {labels:?}");
        }
    };
    check(
        &format!("fn main():\n    {callee}()"),
        "E2010",
        &format!("{callee}()"),
        &format!("{label} takes one argument and no type arguments"),
        false,
    );
    for modifier in ["mut", "move"] {
        check(
            &format!("fn main():\n    var x = true\n    {callee}({modifier} x)"),
            "E2010",
            &format!("{modifier} x"),
            &format!(
                "`{label}` parameter `value` is an ordinary read parameter; remove the `{modifier}` modifier"
            ),
            false,
        );
    }
    check(
        &format!("fn main():\n    {callee}(true)"),
        "E2005",
        "true",
        &format!("expected {expected}, found `bool`"),
        true,
    );
    check(
        &format!("fn probe[T](x: T):\n    {callee}(x)\n\nfn main():\n    print(1)"),
        "E2032",
        "x",
        &format!("{label} needs a concrete source type at definition"),
        false,
    );
}

#[test]
fn convert_integer_family_messages() {
    for member in ["to_int", "try_u8"] {
        check_family_messages(member, "integer conversion", "an integer");
    }
}

#[test]
fn f04_float_family_messages() {
    for member in ["to_f64", "try_f32"] {
        check_family_messages(member, "numeric conversion", "a number");
    }
}

#[test]
fn convert_generic_concrete_composite_operands() {
    let cases = [
        (
            "import std.convert\n\nfn probe[T](tag: T, n: int) -> int:\n    let outcome = convert.try_u8(n)\n    return convert.to_int(outcome)\n\nfn main():\n    print(probe(true, 1))\n",
            "outcome",
            "convert.to_int",
        ),
        (
            "import std.convert\n\nfn probe[T](tag: T, outcome: Result[u8, ConversionError]) -> int:\n    return convert.to_int(outcome)\n\nfn main():\n    print(1)\n",
            "outcome",
            "convert.to_int",
        ),
        (
            "import std.convert\n\nfn probe[T](tag: T, outcome: Result[u8, int]) -> int:\n    print(convert.to_int(outcome))\n    return 1\n\nfn main():\n    print(1)\n",
            "outcome",
            "convert.to_int",
        ),
        (
            "import std.convert\n\nfn probe[T](tag: T, outcome: Option[u8]) -> int:\n    return convert.try_int(outcome)\n\nfn main():\n    print(1)\n",
            "outcome",
            "convert.try_int",
        ),
        (
            "import std.convert\n\nfn probe[T](tag: T, outcome: [u8; 2]) -> int:\n    convert.to_int(outcome)\n    return 1\n\nfn main():\n    print(1)\n",
            "outcome",
            "convert.to_int",
        ),
        (
            "import std.convert\n\nstruct Box[T]:\n    value: T\n\nfn probe[T](tag: T, outcome: Box[u8]) -> int:\n    print(convert.try_int(outcome))\n    return 1\n\nfn main():\n    print(1)\n",
            "outcome",
            "convert.try_int",
        ),
        (
            "import std.convert\n\nfn probe[T](tag: T, outcome: List[u8]) -> int:\n    return convert.to_int(outcome)\n\nfn main():\n    print(1)\n",
            "outcome",
            "convert.to_int",
        ),
    ];
    for (source, primary, callee) in cases {
        let start = reject(source, "E2005", primary, Some(callee));
        let call = source.find(callee).expect("callee present");
        let expected = call + source[call..].find('(').expect("argument start") + 1;
        assert_eq!(start, expected, "{source}");
    }
}

#[test]
fn convert_generic_expression_diagnostics() {
    for (body, code, primary) in [
        (
            "if convert.to_int(true) > 0:\n        print(1)",
            "E2005",
            "true",
        ),
        ("convert.to_u8(n)", "E2007", "convert.to_u8"),
        ("convert.to_int()", "E2010", "convert.to_int()"),
        (
            "print(convert.to_int(n, n))",
            "E2010",
            "convert.to_int(n, n)",
        ),
        ("convert.to_int(mut n)", "E2010", "mut n"),
        ("print(convert.to_int(move n))", "E2010", "move n"),
        ("if convert.to_int(x) > 0:\n        print(1)", "E2032", "x"),
        ("print(convert.to_int(x) > 0)", "E2032", "x"),
        ("convert.try_u8(n)", "E2025", "convert.try_u8(n)"),
    ] {
        let prefix = "import std.convert\n\nfn probe[T](x: T, n: int):\n    ";
        let source = format!("{prefix}{body}\n\nfn main():\n    probe(1, 255)\n");
        let start = reject(&source, code, primary, None);
        assert_eq!(start, prefix.len() + body.find(primary).unwrap());
    }
}

#[test]
fn convert_diagnostic_precedence() {
    for (body, code, primary) in [
        ("convert.to_bool(true)", "E2024", "to_bool"),
        ("convert.try_bool(true)", "E2024", "try_bool"),
        ("convert.try_string(1)", "E2024", "try_string"),
        ("convert.to_f32(1)", "E2007", "convert.to_f32"),
        ("convert.to_i128(1)", "E2024", "to_i128"),
        ("convert.try_f32(1)", "E2025", "convert.try_f32(1)"),
        ("let x = convert", "E2010", "convert"),
        ("convert.to_int()", "E2010", "convert.to_int()"),
        ("convert.to_u8(true, 1)", "E2010", "convert.to_u8(true, 1)"),
        ("var x = true\n    convert.to_int(mut x)", "E2010", "mut x"),
        (
            "let x = true\n    convert.to_int(move x)",
            "E2010",
            "move x",
        ),
        ("convert.try_u8(255)", "E2025", "convert.try_u8(255)"),
        ("let x = convert.to_int(1)?", "E2005", "convert.to_int(1)?"),
        (
            "let byte: u8 = 255\n    print(convert.to_int(byte))\n    byte = 0",
            "E2004",
            "byte",
        ),
    ] {
        reject(
            &format!("import std.convert\n\nfn main():\n    {body}\n"),
            code,
            primary,
            None,
        );
    }
    for arg in [
        "true",
        "\"text\"",
        "buffer_new()",
        "[1, 2]",
        "ConversionError.OutOfRange",
        "convert.parse_int(\"0\")",
        "Box { n: 1 }",
    ] {
        for callee in ["convert.to_u8", "convert.to_int", "convert.try_u8"] {
            let source = format!(
                "import std.convert\n\nstruct Box:\n    n: int\n\nfn main():\n    {callee}({arg})\n"
            );
            reject(&source, "E2005", arg, Some(callee));
        }
    }
    reject(
        "import std.convert\n\nfn main():\n    convert.to_u8(255)\n",
        "E2007",
        "convert.to_u8",
        Some("255"),
    );
    reject(
        "import std.convert\n\nfn main():\n    convert.try_int(1)\n",
        "E2007",
        "convert.try_int",
        Some("1"),
    );
}

#[test]
fn convert_identity_and_generic_rejections() {
    for call in ["convert.to_u8(1)", "convert.try_u8(1)"] {
        reject(
            &format!("fn main():\n    {call}\n"),
            "E2002",
            "convert",
            None,
        );
    }
    reject("fn main():\n    to_u8(1)\n", "E2002", "to_u8", None);
    reject(
        "fn main():\n    let convert = 3\n    convert.to_int()\n",
        "E2010",
        "convert.to_int()",
        None,
    );
    for declaration in [
        "struct ConversionError:\n    id: int",
        "enum ConversionError:\n    OutOfRange",
    ] {
        reject(
            &format!("{declaration}\n\nfn main():\n    print(1)\n"),
            "E2023",
            "ConversionError",
            None,
        );
    }
    reject(
        "import std.convert\n\nfn f[T](x: T) -> int:\n    return convert.to_int(x)\n\nfn main():\n    print(1)\n",
        "E2032",
        "x",
        None,
    );
    reject(
        "import std.convert\n\nfn f(n: int) -> Result[u8, InputError]:\n    let byte = convert.try_u8(n)?\n    return Result.Ok(byte)\n",
        "E2005",
        "convert.try_u8(n)?",
        None,
    );
    reject(
        "import std.convert\n\nfn f(n: int) -> Result[u8, int]:\n    let byte = convert.try_u8(n)?\n    return Result.Ok(byte)\n",
        "E2005",
        "convert.try_u8(n)?",
        None,
    );
    reject(
        "enum RangeProblem:\n    OutOfRange\n\nfn f(x: Result[u8, RangeProblem]) -> Result[u8, ConversionError]:\n    return x\n",
        "E2005",
        "x",
        None,
    );
}

#[test]
fn f04_float_diagnostic_precedence() {
    for (body, code, primary, related) in [
        (
            "convert.to_int(1.5)",
            "E2007",
            "convert.to_int",
            Some("1.5"),
        ),
        (
            "convert.try_f64(1.5)",
            "E2007",
            "convert.try_f64",
            Some("1.5"),
        ),
        (
            "convert.try_f32(true)",
            "E2005",
            "true",
            Some("convert.try_f32"),
        ),
        ("convert.try_u8(1.5)", "E2025", "convert.try_u8(1.5)", None),
        ("let n: int = 1.5", "E2005", "1.5", None),
    ] {
        reject(
            &format!("import std.convert\n\nfn main():\n    {body}\n"),
            code,
            primary,
            related,
        );
    }
    for declaration in [
        "struct FloatConversionError:\n    id: int",
        "enum FloatConversionError:\n    NonFinite",
    ] {
        reject(
            &format!("{declaration}\n\nfn main():\n    print(1)\n"),
            "E2023",
            "FloatConversionError",
            None,
        );
    }
    reject(
        "import std.convert\n\nfn f(x: float) -> Result[u8, ConversionError]:\n    let byte = convert.try_u8(x)?\n    return Result.Ok(byte)\n",
        "E2005",
        "convert.try_u8(x)?",
        None,
    );
}

#[test]
fn convert_no_implicit_coercion() {
    for (source, destination) in [
        ("float", "f64"),
        ("i64", "int"),
        ("int", "u8"),
        ("u8", "int"),
    ] {
        reject(
            &format!("fn conv(x: {source}) -> {destination}:\n    return x\n"),
            "E2005",
            "x",
            None,
        );
    }
}

#[test]
fn convert_contract_priority() {
    for (clause, code) in [
        ("requires convert.to_int(x) > 0", "E2013"),
        ("ensures convert.to_int(x) > 0", "E2013"),
        ("ensures old(convert.to_int(x)) > 0", "E2019"),
    ] {
        reject(
            &format!("import std.convert\n\nfn f(x: u8) -> int:\n    {clause}\n    return 1\n"),
            code,
            "convert.to_int(x)",
            None,
        );
    }
    reject(
        "import std.convert\n\nstruct Box:\n    x: u8\n    invariant convert.to_int(self.x) > 0\n",
        "E2020",
        "convert.to_int(self.x)",
        None,
    );
    reject(
        "import std.convert\n\nfn f(x: int):\n    requires convert.to_u8(x) > 0\n    print(x)\n",
        "E2007",
        "convert.to_u8",
        Some("x"),
    );
}
