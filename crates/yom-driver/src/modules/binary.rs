use std::{fs, process::Command};
use yom_mir::{ExecutionOutcome, Interpreter};

fn both(label: &str, source: &str, expected: &str) {
    let dir = std::env::temp_dir().join(format!("yom-f06-{label}-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let input = dir.join("case.yom");
    let root = dir.to_str().unwrap().replace('\\', "/");
    fs::write(
        &input,
        source
            .replace("dimensions.bin", &format!("{root}/dimensions.bin"))
            .replace("@root", &root),
    )
    .unwrap();
    let analysis = crate::pipeline::analyze_path(&input);
    let verified = analysis
        .verified
        .unwrap_or_else(|| panic!("{:?}", analysis.diagnostics));
    let result = Interpreter::new().run_main(&verified);
    assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
    assert_eq!(result.stdout, expected);
    fs::write(&input, source.replace("@root", &root)).unwrap();
    let exe = dir
        .join("check")
        .with_extension(std::env::consts::EXE_EXTENSION);
    let build = crate::build_file(&input, &exe);
    assert!(build.artifact.is_some(), "{:?}", build.diagnostics);
    let output = Command::new(exe).current_dir(&dir).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, expected.as_bytes());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn f06_dimensions() {
    both(
        "dimensions",
        include_str!("../../../../examples/binary_dimensions.yom"),
        "640\n480\n",
    );
}

#[test]
fn f06_frozen_codec_vectors() {
    use std::fmt::Write;
    let input: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../native-lab/foundation/cases/F06/inputs.json"
    ))
    .unwrap();
    let expected: serde_json::Value = serde_json::from_str(include_str!(
        "../../../../native-lab/foundation/cases/F06/expected.json"
    ))
    .unwrap();
    let mut source = String::from("import std.bytes\n\n");
    let mut main = String::from("fn main():\n    let baseline = live_allocations()\n");
    let mut covered = std::collections::HashSet::new();
    for (i, (key, row)) in input["cases"]
        .as_object()
        .unwrap()
        .iter()
        .filter(|(k, _)| k.starts_with("06a-"))
        .enumerate()
    {
        let answer = &expected["cases"][key];
        let op = row["op"].as_str().unwrap();
        let bytes = row["bytes"].as_str().unwrap();
        let offset = &row["offset"];
        let kind = row["kind"].as_str().unwrap();
        let order = row["endian"].as_str().unwrap();
        let width = &row["width"];
        let signs = match kind {
            "signed-min" => "i",
            "bounds" => "iu",
            _ => "u",
        };
        for sign in signs.chars() {
            let ty = format!("{sign}{width}");
            let member = format!("{op}_{ty}_{order}");
            covered.insert(member.clone());
            writeln!(
                main,
                "    check_{i}_{sign}()\n    assert live_allocations() == baseline"
            )
            .unwrap();
            writeln!(
                source,
                "fn check_{i}_{sign}():\n    var data = buffer_new()"
            )
            .unwrap();
            for j in (0..bytes.len()).step_by(2) {
                writeln!(
                    source,
                    "    buffer_push(data, {})",
                    u8::from_str_radix(&bytes[j..j + 2], 16).unwrap()
                )
                .unwrap();
            }
            if op == "write" {
                writeln!(source,"    let value: {ty} = {}\n    match bytes.{member}(mut data, {offset}, value):\n        case Result.Ok():",row["value"]).unwrap();
            } else {
                writeln!(
                    source,
                    "    match bytes.{member}(data, {offset}):\n        case Result.Ok(value):"
                )
                .unwrap();
            }
            if answer["status"] == "bounds" {
                source.push_str("            assert false\n        case Result.Err(error):\n            match error:\n                case bytes.ByteError.Bounds:\n                    assert true\n                case bytes.ByteError.Overflow:\n                    assert false\n");
            } else {
                if op == "read" {
                    writeln!(
                        source,
                        "            let expected: {ty} = {}\n            assert value == expected",
                        answer["value"]
                    )
                    .unwrap();
                } else {
                    source.push_str("            assert true\n");
                }
                source.push_str("        case Result.Err(error):\n            assert false\n");
            }
            let after = answer["bytes"].as_str().unwrap_or(bytes);
            writeln!(source, "    assert buffer_len(data) == {}", after.len() / 2).unwrap();
            for j in (0..after.len()).step_by(2) {
                writeln!(
                    source,
                    "    assert buffer_get(data, {}) == {}",
                    j / 2,
                    u8::from_str_radix(&after[j..j + 2], 16).unwrap()
                )
                .unwrap();
            }
            source.push('\n');
        }
    }
    assert_eq!(covered.len(), 24);
    for width in [16, 32, 64] {
        for order in ["le", "be"] {
            let max = (1u64 << (width - 1)) - 1;
            writeln!(main, "    maximum_{width}_{order}()").unwrap();
            writeln!(source,"fn maximum_{width}_{order}():\n    var data = bytes.encode_utf8(\"000000000\")\n    let number: i{width} = {max}\n    match bytes.write_i{width}_{order}(mut data, 1, number):\n        case Result.Ok():\n            assert true\n        case Result.Err(error):\n            assert false\n    match bytes.read_i{width}_{order}(data, 1):\n        case Result.Ok(actual):\n            assert actual == number\n        case Result.Err(error):\n            assert false\n").unwrap();
        }
    }
    both("vectors", &(source + &main), "");
}

#[test]
fn f06_bulk_and_cleanup() {
    both(
        "bulk",
        r#"import std.bytes

fn exercise() -> Result[void, bytes.ByteError]:
    var data = buffer_new()
    buffer_push(data, 0)
    bytes.reserve(mut data, 0)?
    match bytes.reserve(mut data, 9223372036854775807):
        case Result.Ok():
            assert false
        case Result.Err(error):
            match error:
                case bytes.ByteError.Overflow:
                    assert true
                case bytes.ByteError.Bounds:
                    assert false
    match bytes.reserve(mut data, -1):
        case Result.Ok():
            assert false
        case Result.Err(error):
            assert buffer_len(data) == 1
    let empty = buffer_new()
    bytes.append(mut data, empty)?
    bytes.reserve(mut data, 40)?
    assert buffer_len(data) == 1
    buffer_push(data, 1)
    buffer_push(data, 2)
    buffer_push(data, 3)
    bytes.copy_within(mut data, 0, 1, 3)?
    assert buffer_get(data, 0) == 0
    assert buffer_get(data, 1) == 0
    assert buffer_get(data, 2) == 1
    assert buffer_get(data, 3) == 2
    bytes.copy_within(mut data, 1, 0, 3)?
    bytes.copy_within(mut data, 1, 1, 3)?
    bytes.copy_within(mut data, 4, 4, 0)?
    match bytes.copy_within(mut data, 0, 1, 9223372036854775807):
        case Result.Ok():
            assert false
        case Result.Err(error):
            assert buffer_get(data, 1) == 1
    match bytes.copy_within(mut data, 0, 9223372036854775807, 0):
        case Result.Ok():
            assert false
        case Result.Err(error):
            assert buffer_get(data, 2) == 2
    match bytes.copy_within(mut data, 0, -1, 0):
        case Result.Ok():
            assert false
        case Result.Err(error):
            assert buffer_get(data, 3) == 2
    let source = buffer_new()
    buffer_push(source, 0)
    buffer_push(source, 255)
    buffer_push(source, 128)
    var growing = buffer_new()
    bytes.append(mut growing, source)?
    bytes.append(mut growing, source)?
    bytes.append(mut growing, source)?
    assert buffer_len(growing) == 9
    assert buffer_get(growing, 8) == 128
    bytes.append(mut data, source)?
    let copy = bytes.slice(data, 4, 7)
    let joined = bytes.concat(copy, source)
    bytes.append(mut data, joined)?
    assert buffer_len(data) == 13
    assert buffer_get(joined, 5) == 128
    assert buffer_get(source, 1) == 255
    assert buffer_get(copy, 0) == 0
    bytes.copy_within(mut data, -1, 0, 1)?
    return Result.Ok()

fn main():
    let baseline = live_allocations()
    match exercise():
        case Result.Ok():
            assert false
        case Result.Err(error):
            assert true
    assert live_allocations() == baseline
"#,
        "",
    );
}

#[test]
fn f06_real_files_and_limits() {
    let mut source = String::from(
        r#"import std.fs

fn check_error(path: string, limit: int, expected: int):
    match fs.read_bytes_with_limit(path, limit):
        case Result.Ok(data):
            assert false
        case Result.Err(error):
            match error:
                case FileError.InvalidPath:
                    assert expected == 0
                case FileError.NotFound:
                    assert expected == 1
                case FileError.PermissionDenied:
                    assert false
                case FileError.InvalidText:
                    assert false
                case FileError.TooLarge:
                    assert expected == 4
                case FileError.Io:
                    assert false

fn roundtrip(path: string, data: buffer, limit: int) -> Result[void, FileError]:
    fs.write_bytes(path, data)?
    var copy = fs.read_bytes_with_limit(path, limit)?
    assert buffer_len(copy) == buffer_len(data)
    var i = 0
    while i < buffer_len(data):
        assert buffer_get(copy, i) == buffer_get(data, i)
        i += 1
    buffer_push(copy, 5)
    assert buffer_len(copy) == buffer_len(data) + 1
    return Result.Ok()

fn exercise(path: string) -> Result[void, FileError]:
    let data = buffer_new()
    roundtrip(path, data, 3)?
    roundtrip(path, data, 0)?
    roundtrip(path, data, 9223372036854775807)?
    match fs.write_bytes("bad\0path", data):
        case Result.Ok():
            assert false
        case Result.Err(error):
            assert buffer_len(data) == 0
    buffer_push(data, 0)
    buffer_push(data, 255)
    buffer_push(data, 128)
    roundtrip(path, data, 3)?
    check_error(path, 0, 4)
    buffer_push(data, 1)
    fs.write_bytes(path, data)?
    check_error(path, 3, 4)
    let all = buffer_new()
"#,
    );
    for i in 0..256 {
        source.push_str(&format!("    buffer_push(all, {i})\n"));
    }
    source.push_str(
        r#"    roundtrip(path, all, 256)?
    roundtrip(path, data, 4)?
    let exact = fs.read_bytes("@root/exact.bin")?
    assert buffer_len(exact) == 8388608
    match fs.read_bytes("@root/over.bin"):
        case Result.Ok(extra):
            assert false
        case Result.Err(error):
            match error:
                case FileError.TooLarge:
                    assert true
                case FileError.InvalidPath:
                    assert false
                case FileError.NotFound:
                    assert false
                case FileError.PermissionDenied:
                    assert false
                case FileError.InvalidText:
                    assert false
                case FileError.Io:
                    assert false
    let larger = fs.read_bytes_with_limit("@root/over.bin", 8388609)?
    assert buffer_len(larger) == 8388609
    return Result.Ok()

fn main():
    let baseline = live_allocations()
    check_error("bad\0path", -9223372036854775808, 4)
    check_error("bad\0path", -1, 4)
    check_error("bad\0path", 0, 0)
    check_error("@root/missing", -1, 4)
    check_error("@root/missing", 4, 1)
    match exercise("@root/雪.bin"):
        case Result.Ok():
            assert true
        case Result.Err(error):
            assert false
    assert live_allocations() == baseline
"#,
    );
    let dir = std::env::temp_dir().join(format!("yom-f06-files-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    for (name, size) in [("exact.bin", 8388608), ("over.bin", 8388609)] {
        fs::File::create(dir.join(name))
            .unwrap()
            .set_len(size)
            .unwrap();
    }
    both("files", &source, "");
}

#[test]
fn f06_project_and_editor() {
    let dir = std::env::temp_dir().join(format!("yom-f06-project-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("yom.toml"),"schema_version = 1\n[package]\nname = \"formats\"\nversion = \"0.1.0\"\nentry = \"case.yom\"\n").unwrap();
    let input = dir.join("case.yom");
    let source = "import std.bytes\nimport std.convert\n\nfn main():\n    let data = bytes.encode_utf8(\"AB\")\n    match bytes.read_u16_be(data, 0):\n        case Result.Ok(value):\n            print(convert.to_int(value))\n        case Result.Err(error):\n            assert false\n";
    fs::write(&input, source).unwrap();
    let cursor = source.find("read_u16_be").unwrap() + 2;
    let query = crate::editor::analyze_workspace(
        std::slice::from_ref(&dir),
        &[(input, source.into(), 1)],
        0,
        cursor,
    )
    .unwrap();
    assert!(
        query.analysis.diagnostics.is_empty(),
        "{:?}",
        query.analysis.diagnostics
    );
    assert!(query.analysis.hover.is_some());
    both("project", source, "16706\n");
}

#[test]
fn f06_width_alias_mode_and_privacy() {
    for (body, code) in [
        (
            "let n: u16 = 1\n    let outcome = bytes.write_u32_be(mut data, 0, n)",
            "E2005",
        ),
        ("let outcome = bytes.append(mut data, data)", "E2021"),
        ("let outcome = bytes.reserve(data, 1)", "E2010"),
        ("bytes.buffer_store(mut data, 0, 1)", "E2024"),
        ("__buffer_store(mut data, 0, 1)", "E2002"),
        ("__byte_at(\"x\", 0)", "E2002"),
        ("print(convert.to_int(buffer_get(data, 0)))", "E2002"),
        ("bytes.read_u16_be(data, 0)", "E2025"),
    ] {
        let source =
            format!("import std.bytes\n\nfn main():\n    var data = buffer_new()\n    {body}\n");
        let diagnostics = crate::editor::diagnostics(&source);
        assert!(
            diagnostics.iter().any(|d| d.code.as_str() == code),
            "{body}: {diagnostics:?}"
        );
    }
}

#[test]
fn f06_catalog_record_isolation_and_privacy() {
    use super::{BUNDLED_MODULES, BundledModuleSource, load_bundled_modules};
    let facade = BundledModuleSource {
        path: &["std", "facade"],
        display_name: "std/facade.yom",
        source: "import std.model\n\npub fn fetch() -> Result[model.Record, model.Failure]:\n    return model.fetch()\n\ntest \"private test\":\n    assert false\n",
        trusted_ops: &[],
    };
    let model = BundledModuleSource {
        path: &["std", "model"],
        display_name: "std/model.yom",
        source: "pub struct Record:\n    value: int\n\npub enum Failure:\n    Invalid\n\npub fn fetch() -> Result[Record, Failure]:\n    return Result.Ok(Record { value: 42 })\n",
        trusted_ops: &[],
    };
    let analyze = |entry: &str, catalog: &[BundledModuleSource]| {
        let mut sources = yom_source::SourceMap::new();
        let id = sources.add_file("entry.yom", entry.to_owned());
        let parsed = yom_parser::parse(&yom_lexer::lex(sources.file(id).unwrap()).tokens);
        assert!(!parsed.has_errors(), "{:?}", parsed.diagnostics);
        let modules = load_bundled_modules(&mut sources, &parsed, catalog).unwrap();
        crate::pipeline::analyze_graph(sources, &parsed, modules, vec![])
    };
    let entry = "import std.facade\n\nfn main():\n    match facade.fetch():\n        case Result.Ok(record):\n            print(record.value)\n        case Result.Err(error):\n            assert false\n";
    let good = analyze(entry, &[model, facade]);
    let verified = good
        .verified
        .unwrap_or_else(|| panic!("{:?}", good.diagnostics));
    assert!(verified.module().tests.is_empty());
    assert_eq!(Interpreter::new().run_main(&verified).stdout, "42\n");
    let hidden = BundledModuleSource {
        source: "struct Secret:\n    n: int\n\npub fn leak() -> Secret:\n    return Secret { n: 1 }\n",
        ..model
    };
    let bad = analyze("import std.model\n\nfn main():\n    print(0)\n", &[hidden]);
    assert!(
        bad.verified.is_none() && !bad.internal,
        "{:?}",
        bad.diagnostics
    );
    let forged = BundledModuleSource {
        source: "import std.convert\n\npub fn steal() -> int:\n    return __byte_at(\"x\", 0)\n",
        ..facade
    };
    let bad = analyze(
        "import std.facade\n\nfn main():\n    print(0)\n",
        &[forged, BUNDLED_MODULES[4]],
    );
    assert!(
        bad.diagnostics.iter().any(|d| d.code.as_str() == "E2002"),
        "{:?}",
        bad.diagnostics
    );
    let fake = BundledModuleSource {
        trusted_ops: &[yom_resolve::TrustedPrivateOp::BufferStore],
        ..facade
    };
    let mut map = yom_source::SourceMap::new();
    let id = map.add_file("entry.yom", "import std.facade\n");
    let parsed = yom_parser::parse(&yom_lexer::lex(map.file(id).unwrap()).tokens);
    let errors =
        load_bundled_modules(&mut yom_source::SourceMap::new(), &parsed, &[fake]).unwrap_err();
    assert_eq!(errors[0].code.as_str(), "E2024");
}
