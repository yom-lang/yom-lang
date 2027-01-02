//! Project-local module and manifest tests (Alpha 4 / ADR-010).
//!
//! These fixtures use real temporary directories and `yom.toml` manifests:
//! a library is resolved only through the manifest's `[dependencies]` path,
//! not through the current directory or a bundled fallback.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_diagnostics::DiagnosticCode;
use yom_driver::{build_file, check_file, test_file};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "yom-project-modules-{label}-{}-{counter}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("temp dir creates");
        Self { path }
    }

    fn join(&self, relative: &str) -> PathBuf {
        self.path.join(relative)
    }

    fn write(&self, relative: &str, text: &str) -> PathBuf {
        let path = self.join(relative);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).expect("parent creates");
        }
        fs::write(&path, text).expect("fixture writes");
        path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn executable_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    }
}

fn run_native(label: &str, source: &Path) -> String {
    let temp = TempDir::new(label);
    let executable = temp.join(&executable_name("program"));
    let outcome = build_file(source, &executable);
    assert!(
        !outcome.has_errors(),
        "{label}: build failed: {:?}",
        outcome.diagnostics
    );
    assert!(!outcome.internal, "{label}: build must not be internal");
    assert_eq!(outcome.artifact.as_deref(), Some(executable.as_path()));
    let output = Command::new(&executable)
        .output()
        .unwrap_or_else(|error| panic!("{label}: run failed: {error}"));
    assert_eq!(
        output.status.code(),
        Some(0),
        "{label}: {:?}",
        output.status
    );
    String::from_utf8(output.stdout).expect("utf8 stdout")
}

fn span_text<'a>(source: &'a str, diagnostic: &yom_diagnostics::Diagnostic) -> &'a str {
    let span = diagnostic.span.expect("diagnostic span");
    &source[span.start()..span.end()]
}

fn library_manifest(name: &str) -> String {
    format!(
        "schema_version = 1\n\n[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nentry = \"src/lib.yom\"\n"
    )
}

fn result_app(root: &TempDir, library: &str, main: &str) -> PathBuf {
    root.write("relay/yom.toml", &library_manifest("relay"));
    root.write("relay/src/lib.yom", library);
    root.write(
        "app/yom.toml",
        &(library_manifest("app") + "\n[dependencies]\nrelay = { path = \"../relay\" }\n"),
    );
    root.write("app/src/lib.yom", &format!("import relay\n\n{main}"))
}

#[test]
fn source_result_file_error() {
    let root = TempDir::new("source-result-file-error");
    let app = result_app(
        &root,
        "pub fn number() -> Result[int, FileError]:\n    return Result.Ok(3)\n",
        r#"fn main():
    match relay.number():
        case Result.Ok(value):
            print(value)
        case Result.Err(reason):
            print(-1)
"#,
    );
    assert_eq!(run_native("source-result-file-error", &app), "3\n");
}

const RELAY: &str = include_str!("support/relay.yom");

#[test]
fn concrete_results_preserve_values_and_ownership_across_packages() {
    let root = TempDir::new("relay");
    let app = result_app(
        &root,
        RELAY,
        concat!(
            include_str!("support/exercise.yom"),
            "\n",
            r#"fn main():
    let base = live_allocations()
    exercise()
    print(live_allocations() - base)
"#,
        ),
    );
    assert_eq!(run_native("relay", &app), "0\n");
}

#[test]
fn imported_result_take_rejects_reuse() {
    let root = TempDir::new("relay-move");
    let app = result_app(
        &root,
        RELAY,
        r#"fn main():
    let s: Result[string, int] = Result.Ok("once")
    let first = relay.text(move s)
    discard_result(first)
    let second = relay.text(move s)
    discard_result(second)
"#,
    );
    let checked = check_file(&app);
    assert!(!checked.internal);
    assert!(
        checked
            .diagnostics
            .iter()
            .any(|d| d.code == DiagnosticCode::USE_AFTER_MOVE),
        "{:?}",
        checked.diagnostics
    );
}

#[test]
fn imported_result_precondition_runs_before_body() {
    let root = TempDir::new("relay-contract");
    let app = result_app(
        &root,
        "pub fn checked(n: int) -> Result[int, int]:\n    requires n > 0\n    print(n)\n    return Result.Ok(n)\n",
        "fn main():\n    let item = relay.checked(0)\n    discard_result(item)\n",
    );
    let exe = root.join(&executable_name("checked"));
    let built = build_file(&app, &exe);
    assert!(!built.has_errors(), "{:?}", built.diagnostics);
    let output = Command::new(exe).output().unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("precondition failed in function"),
        "{stderr}"
    );
    assert!(stderr.contains("checked"), "{stderr}");
}

#[test]
fn source_result_native_applications() {
    for (label, library) in [
        ("separate", RELAY.to_owned()),
        (
            "merged",
            format!("{RELAY}\npub struct Size:\n    width: int\n"),
        ),
    ] {
        for (helper, expected) in [
            ("exercise_results", "no\ntrue\n3\n0\n255\n128\n1\n7\n0\n"),
            ("exercise_composition", "9\n5\nb\n1\n0\n"),
        ] {
            let root = TempDir::new(label);
            let exercise = include_str!("support/exercise.yom");
            let main = format!(
                "{exercise}\nfn main():\n    let base = live_allocations()\n    {helper}()\n    print(live_allocations() - base)\n"
            );
            let app = result_app(&root, &library, &main);
            assert_eq!(run_native(label, &app), expected, "{label}: {helper}");
        }
    }
}

fn reject_unused(declaration: &str, code: DiagnosticCode, message: &str, token: Option<&str>) {
    let root = TempDir::new("unused-export");
    let library = format!("{declaration}\n\npub fn one() -> int:\n    return 1\n");
    let app = result_app(&root, &library, "fn main():\n    print(relay.one())\n");
    let exe = root.join(&executable_name("invalid"));
    let built = build_file(&app, &exe);
    assert!(
        !built.internal && built.artifact.is_none() && !exe.exists(),
        "{library}: {:?}",
        built.diagnostics
    );
    let diagnostic = &built.diagnostics[0];
    assert_eq!(diagnostic.code, code, "{library}: {:?}", built.diagnostics);
    assert!(diagnostic.message.contains(message), "{diagnostic:?}");
    let span = diagnostic.span.unwrap();
    assert_eq!(built.sources.file(span.file()).unwrap().text(), library);
    if let Some(token) = token {
        assert_eq!(span_text(&library, diagnostic), token);
    }
}

#[test]
fn source_result_unused_boundary_rejections() {
    for ty in [
        "Result[Arguments, int]",
        "Result[Arguments, EnvError]",
        "Result[ProcessOutput, ProcessError]",
        "Result[Option[Child], ProcessError]",
        "Result[int, Option[JsonValue]]",
        "Result[Result[Child, ProcessError], int]",
        "[int; 2]",
    ] {
        reject_unused(
            &format!("pub fn unused(x: {ty}) -> int:\n    return 1"),
            DiagnosticCode::UNKNOWN_MODULE,
            "cannot cross a module boundary",
            Some("unused"),
        );
    }
    reject_unused(
        "pub fn unused() -> Result[JsonValue, int]:\n    return Result.Err(1)",
        DiagnosticCode::UNKNOWN_MODULE,
        "cannot cross a module boundary",
        Some("unused"),
    );
}

#[test]
fn source_result_invalid_payloads_remain_source_errors() {
    for (ty, message) in [
        ("Result[int, void]", "error payload cannot be `void`"),
        ("Result[[void; 2], int]", "void"),
        ("Result[[Option[int]; 2], int]", "array element type"),
    ] {
        reject_unused(
            &format!("pub fn unused(x: {ty}) -> int:\n    return 1"),
            DiagnosticCode::UNKNOWN_TYPE,
            message,
            None,
        );
    }
    reject_unused(
        "struct Size:\n    width: int\n\npub fn unused(x: Result[Option[Size], int]) -> int:\n    return 1",
        DiagnosticCode::UNKNOWN_MODULE,
        "public declaration exposes private type `Size`",
        Some("Size"),
    );
}

#[test]
fn private_size_export_reports_merged_exposure_at_return_annotation() {
    let library =
        "struct Size:\n    width: int\n\npub fn other() -> Size:\n    return Size { width: 1 }\n";
    let root = TempDir::new("unsupported-export-size");
    let app = result_app(&root, library, "fn main():\n    let x = relay.other()\n");
    let exe = root.join(&executable_name("invalid"));
    let built = build_file(&app, &exe);
    assert!(
        !built.internal && built.artifact.is_none() && !exe.exists(),
        "{:?}",
        built.diagnostics
    );
    assert_eq!(built.diagnostics.len(), 1, "{:?}", built.diagnostics);
    let diagnostic = &built.diagnostics[0];
    assert_eq!(diagnostic.code, DiagnosticCode::UNKNOWN_MODULE);
    assert_eq!(
        diagnostic.message,
        "public declaration exposes private type `Size`"
    );
    let span = diagnostic.span.expect("exposure diagnostic span");
    assert_eq!((span.start(), span.end()), (47, 51), "{diagnostic:?}");
    let dependency = built
        .sources
        .file(span.file())
        .expect("diagnostic span names a built source");
    assert_eq!(dependency.text(), library);
    assert_eq!(&dependency.text()[47..51], "Size");
}

#[test]
fn g1_identity_merged_json_owner_and_error_native() {
    // The sample alone is functions-only. Input forces the merged project
    // route while std.json still supplies separately checked wrappers.
    let root = TempDir::new("g1-merged-json");
    let library = concat!(
        include_str!("fixtures/os_json/sample/lib.yom"),
        "\npub struct Input:\n    text: string\n",
    );
    let app = result_app(
        &root,
        library,
        r#"import std.json
fn show(input: relay.Input):
    let parsed: Result[JsonValue, JsonError] = relay.parsed(input.text)
    match parsed:
        case Result.Ok(value):
            print(json.serialize(value))
        case Result.Err(error):
            print("invalid")
fn main():
    show(relay.Input { text: "[7]" })
    show(relay.Input { text: "[" })
"#,
    );
    let checked = check_file(&app);
    assert!(!checked.internal, "{:?}", checked.diagnostics);
    assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
    assert_eq!(run_native("g1-merged-json-bin", &app), "[7]\ninvalid\n");
}

#[test]
fn os_results_and_copyable_status_survive_native_module_calls() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/os_types/app/main.yom");
    assert_eq!(
        run_native("os-types", &path),
        "2147483648\n-9\n2147483648\nmissing\nenabled\nlaunch\nsaved\n"
    );
}

#[test]
fn inactive_sealed_payloads_are_safe_to_drop_across_native_calls() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/os_types/app/owners.yom");
    assert_eq!(
        run_native("os-owners", &path),
        "invalid arguments\nno output\nno child\n"
    );
}

#[test]
fn sealed_owners_are_invalid_after_transfer() {
    let root = TempDir::new("moved-owners");
    for name in ["Arguments", "ProcessOutput"] {
        let source = root.write(
            "main.yom",
            &format!(
                "fn consume(take value: {name}):\n    print(1)\n\n\
                 fn twice(take value: {name}):\n    consume(move value)\n    consume(move value)\n\n\
                 fn main():\n    print(0)\n"
            ),
        );
        let checked = check_file(&source);
        assert!(
            !checked.internal
                && checked
                    .diagnostics
                    .iter()
                    .any(|d| d.code == DiagnosticCode::USE_AFTER_MOVE),
            "{:?}",
            checked.diagnostics
        );
    }
}

#[test]
fn sealed_owners_cannot_be_forged_from_ordinary_values() {
    let root = TempDir::new("forged-owners");
    for (name, value) in [("Arguments", "42"), ("ProcessOutput", "buffer_new()")] {
        let source = root.write(
            "main.yom",
            &format!("fn main():\n    let forged: {name} = {value}\n"),
        );
        let output = root.join("program");
        let built = build_file(&source, &output);
        assert!(!built.internal && built.artifact.is_none() && !output.exists());
        assert!(
            built
                .diagnostics
                .iter()
                .any(|d| d.code.as_str() == "E2005" && d.message.contains(name)),
            "{:?}",
            built.diagnostics
        );
    }
}

#[test]
fn source_result_child_read_parameter_is_valid() {
    let root = TempDir::new("child-read");
    let app = result_app(
        &root,
        "pub fn unused(x: Result[Child, ProcessError]) -> int:\n    return 1\n\npub fn one() -> int:\n    return 1\n",
        "fn main():\n    print(relay.one())\n",
    );
    assert_eq!(run_native("child-read", &app), "1\n");
}

#[test]
fn local_dependency_builds_and_library_edits_are_visible() {
    let root = TempDir::new("local");
    root.write("arithmetic/yom.toml", &library_manifest("arithmetic"));
    root.write(
        "arithmetic/src/lib.yom",
        concat!(
            "pub fn add(a: int, b: int) -> int:\n",
            "    return a + b\n",
            "\n",
            "fn double(value: int) -> int:\n",
            "    return value + value\n",
            "\n",
            "pub fn add_twice(a: int, b: int) -> int:\n",
            "    return add(double(a), b)\n",
        ),
    );
    root.write(
        "calculator/yom.toml",
        concat!(
            "schema_version = 1\n",
            "\n",
            "[package]\n",
            "name = \"calculator\"\n",
            "version = \"0.1.0\"\n",
            "entry = \"src/main.yom\"\n",
            "\n",
            "[dependencies]\n",
            "arithmetic = { path = \"../arithmetic\" }\n",
        ),
    );
    let main = root.write(
        "calculator/src/main.yom",
        concat!(
            "import arithmetic\n",
            "\n",
            "fn main():\n",
            "    print(arithmetic.add(2, 3))\n",
            "    print(arithmetic.add_twice(1, 4))\n",
        ),
    );

    let checked = check_file(&main);
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
    assert!(!checked.internal);
    assert_eq!(checked.sources.len(), 2, "entry plus one local module");
    assert!(
        checked.sources.files()[1].name().ends_with("lib.yom"),
        "{}",
        checked.sources.files()[1].name()
    );
    assert_eq!(run_native("local", &main), "5\n6\n");

    // Editing the dependency is visible on the next ordinary build.
    root.write(
        "arithmetic/src/lib.yom",
        concat!(
            "pub fn add(a: int, b: int) -> int:\n",
            "    return a + b + 1\n",
            "\n",
            "pub fn add_twice(a: int, b: int) -> int:\n",
            "    return add(a, b)\n",
        ),
    );
    assert_eq!(run_native("local-edited", &main), "6\n6\n");

    fs::rename(root.join("arithmetic"), root.join("moved")).expect("library moves");
    let checked = check_file(&main);
    assert!(checked.has_errors());
    assert_eq!(checked.diagnostics[0].code, DiagnosticCode::UNKNOWN_MODULE);
    assert!(
        checked.diagnostics[0]
            .message
            .contains("cannot load local dependency `arithmetic`"),
        "{}",
        checked.diagnostics[0].message
    );
}

#[test]
fn local_dependency_graph_is_transitive() {
    let root = TempDir::new("transitive");
    root.write("base/yom.toml", &library_manifest("base"));
    root.write(
        "base/src/lib.yom",
        concat!(
            "import std.math\n",
            "\n",
            "pub fn add(a: int, b: int) -> int:\n",
            "    return math.min(a + b, 100)\n",
        ),
    );
    root.write(
        "middle/yom.toml",
        concat!(
            "schema_version = 1\n",
            "\n[package]\n",
            "name = \"middle\"\n",
            "version = \"0.1.0\"\n",
            "entry = \"src/lib.yom\"\n",
            "\n[dependencies]\n",
            "base = { path = \"../base\" }\n",
        ),
    );
    root.write(
        "middle/src/lib.yom",
        concat!(
            "import base\n",
            "\n",
            "pub fn plus_one(a: int, b: int) -> int:\n",
            "    return base.add(a, b) + 1\n",
        ),
    );
    root.write(
        "app/yom.toml",
        concat!(
            "schema_version = 1\n",
            "\n[package]\n",
            "name = \"app\"\n",
            "version = \"0.1.0\"\n",
            "entry = \"src/main.yom\"\n",
            "\n[dependencies]\n",
            "middle = { path = \"../middle\" }\n",
        ),
    );
    let main = root.write(
        "app/src/main.yom",
        concat!(
            "import middle\n",
            "\n",
            "fn main():\n",
            "    print(middle.plus_one(2, 3))\n",
        ),
    );
    let checked = check_file(&main);
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
    assert_eq!(
        checked.sources.len(),
        4,
        "entry plus middle plus base plus base's bundled std.math"
    );
    assert_eq!(run_native("transitive", &main), "6\n");
}

#[test]
fn missing_private_cyclic_and_mismatched_dependencies_fail_without_fallback() {
    // Missing dependency folder: E2024 at the import, no artifact.
    {
        let root = TempDir::new("missing");
        root.write(
            "app/yom.toml",
            concat!(
                "schema_version = 1\n\n[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.yom\"\n\n[dependencies]\n",
                "arithmetic = { path = \"../arithmetic\" }\n",
            ),
        );
        let main = root.write(
            "app/src/main.yom",
            "import arithmetic\n\nfn main():\n    print(arithmetic.add(2, 3))\n",
        );
        let source = fs::read_to_string(&main).expect("source");
        let checked = check_file(&main);
        assert!(checked.has_errors());
        assert_eq!(checked.diagnostics.len(), 1, "{:?}", checked.diagnostics);
        assert_eq!(checked.diagnostics[0].code.as_str(), "E2024");
        assert_eq!(
            span_text(&source, &checked.diagnostics[0]),
            "import arithmetic"
        );
        let artifact = root.join("app/program");
        let built = build_file(&main, &artifact);
        assert!(built.has_errors());
        assert_eq!(built.artifact, None);
        assert!(!artifact.exists());
    }

    // Private export fails, and the current directory cannot substitute.
    {
        let root = TempDir::new("private");
        root.write("arithmetic/yom.toml", &library_manifest("arithmetic"));
        root.write(
            "arithmetic/src/lib.yom",
            "fn add(a: int, b: int) -> int:\n    return a + b\n",
        );
        root.write(
            "app/yom.toml",
            concat!(
                "schema_version = 1\n\n[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.yom\"\n\n[dependencies]\n",
                "arithmetic = { path = \"../arithmetic\" }\n",
            ),
        );
        let main = root.write(
            "app/src/main.yom",
            "import arithmetic\n\nfn main():\n    print(arithmetic.add(2, 3))\n",
        );
        let source = fs::read_to_string(&main).expect("source");
        let checked = check_file(&main);
        assert!(checked.has_errors());
        assert_eq!(checked.diagnostics[0].code.as_str(), "E2024");
        assert_eq!(span_text(&source, &checked.diagnostics[0]), "add");
    }

    // Cycle A -> B -> A is rejected before checking.
    {
        let root = TempDir::new("cycle");
        root.write(
            "a/yom.toml",
            concat!(
                "schema_version = 1\n\n[package]\nname = \"a\"\nversion = \"0.1.0\"\nentry = \"src/lib.yom\"\n\n[dependencies]\n",
                "b = { path = \"../b\" }\n",
            ),
        );
        let a_lib = root.write(
            "a/src/lib.yom",
            "import b\n\npub fn from_a() -> int:\n    return b.from_b()\n",
        );
        root.write(
            "b/yom.toml",
            concat!(
                "schema_version = 1\n\n[package]\nname = \"b\"\nversion = \"0.1.0\"\nentry = \"src/lib.yom\"\n\n[dependencies]\n",
                "a = { path = \"../a\" }\n",
            ),
        );
        let b_lib = root.write(
            "b/src/lib.yom",
            "import a\n\npub fn from_b() -> int:\n    return a.from_a()\n",
        );
        let source = fs::read_to_string(&a_lib).expect("a source");
        let checked = check_file(&b_lib);
        assert!(checked.has_errors());
        let diagnostic = checked
            .diagnostics
            .iter()
            .find(|diagnostic| diagnostic.code.as_str() == "E2024")
            .expect("cycle diagnostic");
        assert!(
            diagnostic.message.contains("import cycle"),
            "{}",
            diagnostic.message
        );
        assert_eq!(span_text(&source, diagnostic), "import b");
    }

    // Dependency key must match the library package name.
    {
        let root = TempDir::new("mismatch");
        root.write("other/yom.toml", &library_manifest("other"));
        root.write(
            "other/src/lib.yom",
            "pub fn add(a: int, b: int) -> int:\n    return a + b\n",
        );
        root.write(
            "app/yom.toml",
            concat!(
                "schema_version = 1\n\n[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.yom\"\n\n[dependencies]\n",
                "arithmetic = { path = \"../other\" }\n",
            ),
        );
        let main = root.write(
            "app/src/main.yom",
            "import arithmetic\n\nfn main():\n    print(arithmetic.add(2, 3))\n",
        );
        let checked = check_file(&main);
        assert!(checked.has_errors());
        assert_eq!(checked.diagnostics[0].code.as_str(), "E2024");
        assert!(
            checked.diagnostics[0]
                .message
                .contains("must match [package] name"),
            "{}",
            checked.diagnostics[0].message
        );
    }

    // A local import that is not declared in an existing manifest fails at
    // the import with the declared dependency list, never falling back.
    {
        let root = TempDir::new("undeclared");
        root.write("arithmetic/yom.toml", &library_manifest("arithmetic"));
        root.write(
            "arithmetic/src/lib.yom",
            "pub fn add(a: int, b: int) -> int:\n    return a + b\n",
        );
        root.write(
            "app/yom.toml",
            concat!(
                "schema_version = 1\n\n[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.yom\"\n\n[dependencies]\n",
                "other = { path = \"../arithmetic\" }\n",
            ),
        );
        let main = root.write(
            "app/src/main.yom",
            "import arithmetic\n\nfn main():\n    print(arithmetic.add(2, 3))\n",
        );
        let source = fs::read_to_string(&main).expect("source");
        let checked = check_file(&main);
        assert!(checked.has_errors());
        assert_eq!(checked.diagnostics[0].code, DiagnosticCode::UNKNOWN_MODULE);
        assert_eq!(
            span_text(&source, &checked.diagnostics[0]),
            "import arithmetic"
        );
        assert!(
            checked.diagnostics[0]
                .message
                .contains("declares dependencies: other"),
            "{}",
            checked.diagnostics[0].message
        );
    }
}

#[test]
fn build_output_cannot_overwrite_dependency_sources_or_manifests() {
    let root = TempDir::new("protected");
    let manifest_path = root.write("arithmetic/yom.toml", &library_manifest("arithmetic"));
    let lib_path = root.write(
        "arithmetic/src/lib.yom",
        "pub fn add(a: int, b: int) -> int:\n    return a + b\n",
    );
    let root_manifest_path = root.write(
        "calculator/yom.toml",
        concat!(
            "schema_version = 1\n\n[package]\nname = \"calculator\"\nversion = \"0.1.0\"\nentry = \"src/main.yom\"\n\n[dependencies]\n",
            "arithmetic = { path = \"../arithmetic\" }\n",
        ),
    );
    let main = root.write(
        "calculator/src/main.yom",
        "import arithmetic\n\nfn main():\n    print(arithmetic.add(2, 3))\n",
    );
    let manifest_bytes = fs::read(&manifest_path).expect("manifest bytes");
    let lib_bytes = fs::read(&lib_path).expect("lib bytes");
    let root_manifest_bytes = fs::read(&root_manifest_path).expect("root manifest bytes");
    let aliases = root.join("aliases");
    fs::create_dir_all(&aliases).expect("aliases create");

    for (label, target, expected) in [
        ("library source", &lib_path, &lib_bytes),
        ("library manifest", &manifest_path, &manifest_bytes),
        ("root manifest", &root_manifest_path, &root_manifest_bytes),
    ] {
        let built = build_file(&main, target);
        assert!(built.has_errors(), "{label}: direct alias must fail");
        assert!(!built.internal, "{label}: {:?}", built.diagnostics);
        assert_eq!(built.artifact, None, "{label}: no artifact");
        assert!(
            built
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == DiagnosticCode::OUTPUT_ALIASES_SOURCE),
            "{label}: {:?}",
            built.diagnostics
        );
        assert_eq!(fs::read(target).expect("target remains"), *expected);

        let hard = aliases.join(format!("{label}.hard"));
        fs::hard_link(target, &hard).expect("hard link creates");
        let built = build_file(&main, &hard);
        assert!(built.has_errors(), "{label}: hard-link alias must fail");
        assert!(!built.internal, "{label}: {:?}", built.diagnostics);
        assert_eq!(built.artifact, None, "{label}: hard-link artifact");
        assert!(
            built
                .diagnostics
                .iter()
                .any(|diagnostic| diagnostic.code == DiagnosticCode::OUTPUT_ALIASES_SOURCE),
            "{label}: {:?}",
            built.diagnostics
        );
        assert_eq!(fs::read(target).expect("target remains"), *expected);

        #[cfg(unix)]
        {
            let symlink = aliases.join(format!("{label}.symlink"));
            std::os::unix::fs::symlink(target, &symlink).expect("symlink creates");
            let built = build_file(&main, &symlink);
            assert!(built.has_errors(), "{label}: symlink alias must fail");
            assert!(!built.internal, "{label}: {:?}", built.diagnostics);
            assert_eq!(built.artifact, None, "{label}: symlink artifact");
            assert!(
                built
                    .diagnostics
                    .iter()
                    .any(|diagnostic| diagnostic.code == DiagnosticCode::OUTPUT_ALIASES_SOURCE),
                "{label}: {:?}",
                built.diagnostics
            );
            assert_eq!(fs::read(target).expect("target remains"), *expected);
        }
    }
}

#[test]
fn ambiguous_same_named_transitive_packages_are_rejected() {
    let root = TempDir::new("ambiguous");
    root.write("shared1/yom.toml", &library_manifest("shared"));
    root.write(
        "shared1/src/lib.yom",
        "pub fn value() -> int:\n    return 1\n",
    );
    root.write("shared2/yom.toml", &library_manifest("shared"));
    root.write(
        "shared2/src/lib.yom",
        "pub fn value(extra: int) -> int:\n    return extra + 2\n",
    );
    root.write(
        "left/yom.toml",
        concat!(
            "schema_version = 1\n\n[package]\nname = \"left\"\nversion = \"0.1.0\"\nentry = \"src/lib.yom\"\n\n[dependencies]\n",
            "shared = { path = \"../shared1\" }\n",
        ),
    );
    root.write(
        "left/src/lib.yom",
        "import shared\n\npub fn from_left() -> int:\n    return shared.value()\n",
    );
    root.write(
        "right/yom.toml",
        concat!(
            "schema_version = 1\n\n[package]\nname = \"right\"\nversion = \"0.1.0\"\nentry = \"src/lib.yom\"\n\n[dependencies]\n",
            "shared = { path = \"../shared2\" }\n",
        ),
    );
    root.write(
        "right/src/lib.yom",
        "import shared\n\npub fn from_right() -> int:\n    return shared.value(1)\n",
    );
    root.write(
        "app/yom.toml",
        concat!(
            "schema_version = 1\n\n[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.yom\"\n\n[dependencies]\n",
            "left = { path = \"../left\" }\n",
            "right = { path = \"../right\" }\n",
        ),
    );
    let main = root.write(
        "app/src/main.yom",
        concat!(
            "import left\n",
            "import right\n",
            "\n",
            "fn main():\n",
            "    print(left.from_left() + right.from_right())\n",
        ),
    );
    let checked = check_file(&main);
    assert!(checked.has_errors());
    assert!(!checked.internal);
    let diagnostic = checked
        .diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code == DiagnosticCode::UNKNOWN_MODULE)
        .expect("ambiguity diagnostic");
    assert!(
        diagnostic
            .message
            .contains("ambiguous local module `shared`"),
        "{}",
        diagnostic.message
    );
    assert!(
        diagnostic.message.contains("shared1"),
        "{}",
        diagnostic.message
    );
    assert!(
        diagnostic.message.contains("shared2"),
        "{}",
        diagnostic.message
    );
    let artifact = root.join("app/program");
    let built = build_file(&main, &artifact);
    assert!(built.has_errors());
    assert_eq!(built.artifact, None);
    assert!(!artifact.exists());
}

#[test]
fn diamond_dependencies_load_one_canonical_manifest_and_entry_once() {
    let root = TempDir::new("diamond");
    root.write("shared/yom.toml", &library_manifest("shared"));
    root.write(
        "shared/src/lib.yom",
        "pub fn value() -> int:\n    return 40\n",
    );
    root.write(
        "left/yom.toml",
        concat!(
            "schema_version = 1\n\n[package]\nname = \"left\"\nversion = \"0.1.0\"\nentry = \"src/lib.yom\"\n\n[dependencies]\n",
            "shared = { path = \"../shared\" }\n",
        ),
    );
    root.write(
        "left/src/lib.yom",
        "import shared\n\npub fn from_left() -> int:\n    return shared.value() + 1\n",
    );
    // The right branch spells the same package as an absolute path;
    // canonicalization must identify it with the left branch's
    // relative spelling, not load it a second time.
    let shared_absolute = root.join("shared").to_string_lossy().replace('\\', "/");
    root.write(
        "right/yom.toml",
        &format!(
            "schema_version = 1\n\n[package]\nname = \"right\"\nversion = \"0.1.0\"\nentry = \"src/lib.yom\"\n\n[dependencies]\nshared = {{ path = \"{shared_absolute}\" }}\n"
        ),
    );
    root.write(
        "right/src/lib.yom",
        "import shared\n\npub fn from_right() -> int:\n    return shared.value() + 2\n",
    );
    root.write(
        "app/yom.toml",
        concat!(
            "schema_version = 1\n\n[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.yom\"\n\n[dependencies]\n",
            "left = { path = \"../left\" }\n",
            "right = { path = \"../right\" }\n",
        ),
    );
    let main = root.write(
        "app/src/main.yom",
        concat!(
            "import left\n",
            "import right\n",
            "\n",
            "fn main():\n",
            "    print(left.from_left() + right.from_right())\n",
        ),
    );
    let checked = check_file(&main);
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
    assert!(!checked.internal);
    assert_eq!(
        checked.sources.len(),
        4,
        "entry plus left plus right plus the shared entry loaded once"
    );
    assert_eq!(
        checked
            .sources
            .files()
            .iter()
            .filter(|file| file.name().ends_with("lib.yom"))
            .count(),
        3,
        "left, right and one shared library source"
    );
    assert_eq!(run_native("diamond", &main), "83\n");
}

#[test]
fn distinct_manifests_sharing_one_entry_are_ambiguous_under_one_qualifier() {
    let root = TempDir::new("shared-entry");
    // Two distinct manifests, both naming package `shared`, whose
    // entries resolve to the very same source file: the outer
    // manifest at `shared/` and a nested one at `shared/src/`.
    root.write("shared/yom.toml", &library_manifest("shared"));
    root.write(
        "shared/src/lib.yom",
        "pub fn value() -> int:\n    return 1\n",
    );
    root.write(
        "shared/src/yom.toml",
        "schema_version = 1\n\n[package]\nname = \"shared\"\nversion = \"0.1.0\"\nentry = \"lib.yom\"\n",
    );
    root.write(
        "left/yom.toml",
        concat!(
            "schema_version = 1\n\n[package]\nname = \"left\"\nversion = \"0.1.0\"\nentry = \"src/lib.yom\"\n\n[dependencies]\n",
            "shared = { path = \"../shared\" }\n",
        ),
    );
    root.write(
        "left/src/lib.yom",
        "import shared\n\npub fn from_left() -> int:\n    return shared.value()\n",
    );
    root.write(
        "right/yom.toml",
        concat!(
            "schema_version = 1\n\n[package]\nname = \"right\"\nversion = \"0.1.0\"\nentry = \"src/lib.yom\"\n\n[dependencies]\n",
            "shared = { path = \"../shared/src\" }\n",
        ),
    );
    let right_source = root.write(
        "right/src/lib.yom",
        "import shared\n\npub fn from_right() -> int:\n    return shared.value()\n",
    );
    root.write(
        "app/yom.toml",
        concat!(
            "schema_version = 1\n\n[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.yom\"\n\n[dependencies]\n",
            "left = { path = \"../left\" }\n",
            "right = { path = \"../right\" }\n",
        ),
    );
    let main = root.write(
        "app/src/main.yom",
        concat!(
            "import left\n",
            "import right\n",
            "\n",
            "fn main():\n",
            "    print(left.from_left() + right.from_right())\n",
        ),
    );
    let right_text = fs::read_to_string(&right_source).expect("right source");
    let checked = check_file(&main);
    assert!(checked.has_errors());
    assert!(!checked.internal);
    assert_eq!(checked.diagnostics.len(), 1, "{:?}", checked.diagnostics);
    let diagnostic = &checked.diagnostics[0];
    assert_eq!(diagnostic.code, DiagnosticCode::UNKNOWN_MODULE);
    assert_eq!(diagnostic.code.as_str(), "E2024");
    assert!(
        diagnostic
            .message
            .contains("ambiguous local module `shared`"),
        "{}",
        diagnostic.message
    );
    assert_eq!(span_text(&right_text, diagnostic), "import shared");
    let artifact = root.join("app/program");
    let built = build_file(&main, &artifact);
    assert!(built.has_errors());
    assert_eq!(built.artifact, None);
    assert!(!artifact.exists());
}

#[test]
fn absolute_paths_with_spaces_and_two_apps_share_one_library() {
    let root = TempDir::new("spaces");
    root.write("shared library/yom.toml", &library_manifest("arithmetic"));
    root.write(
        "shared library/src/lib.yom",
        "pub fn add(a: int, b: int) -> int:\n    return a + b\n",
    );
    let library = root
        .join("shared library")
        .to_string_lossy()
        .replace('\\', "/");
    for (app, name) in [("app one", "one"), ("app two", "two")] {
        root.write(
            &format!("{app}/yom.toml"),
            &format!(
                "schema_version = 1\n\n[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nentry = \"src/main.yom\"\n\n[dependencies]\narithmetic = {{ path = \"{library}\" }}\n"
            ),
        );
        root.write(
            &format!("{app}/src/main.yom"),
            "import arithmetic\n\nfn main():\n    print(arithmetic.add(2, 3))\n",
        );
    }
    let one = root.join("app one/src/main.yom");
    let two = root.join("app two/src/main.yom");
    assert_eq!(run_native("space-one", &one), "5\n");
    assert_eq!(run_native("space-two", &two), "5\n");
    root.write(
        "shared library/src/lib.yom",
        "pub fn add(a: int, b: int) -> int:\n    return a + b + 1\n",
    );
    assert_eq!(run_native("space-one-edited", &one), "6\n");
    assert_eq!(run_native("space-two-edited", &two), "6\n");
}

#[test]
fn editor_queries_remain_single_file_for_local_imports() {
    let source = "import arithmetic\n\nfn main():\n    print(arithmetic.add(2, 3))\n";
    let facts = yom_driver::editor::analyze(source, source.len());
    assert!(
        facts.diagnostics.iter().any(|diagnostic| {
            diagnostic.code == DiagnosticCode::UNKNOWN_MODULE
                && diagnostic.message.contains("no `yom.toml` manifest")
        }),
        "{:?}",
        facts.diagnostics
    );
}

#[test]
fn g1_identity_model_facade_entry_ownership_and_tests() {
    let root = TempDir::new("g1-model-facade");
    root.write("model/yom.toml", &library_manifest("model"));
    root.write(
        "model/src/lib.yom",
        r#"pub struct Image:
    width: int
    pixels: buffer
pub enum ImageError:
    Invalid
pub struct Size:
    width: int
test "model must not run":
    assert false
"#,
    );
    let model = "\n[dependencies]\nmodel = { path = \"../model\" }\n";
    root.write("facade/yom.toml", &(library_manifest("facade") + model));
    root.write(
        "facade/src/lib.yom",
        r#"import model
pub fn decode(ok: bool) -> Result[model.Image, model.ImageError]:
    if not ok:
        return Result.Err(model.ImageError.Invalid)
    let data = buffer_new()
    buffer_push(data, 0)
    buffer_push(data, 255)
    return Result.Ok(model.Image { width: 2, pixels: data })
pub fn size() -> Result[Option[model.Size], model.ImageError]:
    return Result.Ok(Option.Some(model.Size { width: 2 }))
test "facade must not run":
    assert false
"#,
    );
    root.write(
        "app/yom.toml",
        &(library_manifest("app") + model + "facade = { path = \"../facade\" }\n"),
    );
    let app = root.write(
        "app/src/lib.yom",
        r#"import facade
import model
struct Size:
    width: int
fn exercise(ok: bool):
    match facade.decode(ok):
        case Result.Ok(image):
            assert ok
            assert image.width == 2
            assert buffer_len(image.pixels) == 2
            assert buffer_get(image.pixels, 0) == 0
            assert buffer_get(image.pixels, 1) == 255
        case Result.Err(reason):
            match reason:
                case model.ImageError.Invalid:
                    assert not ok
fn nested():
    match facade.size():
        case Result.Ok(item):
            match item:
                case Option.Some(value):
                    let size: model.Size = value
                    assert size.width == 2
                case Option.None:
                    assert false
        case Result.Err(reason):
            assert false
fn main():
    let base = live_allocations()
    exercise(true)
    exercise(false)
    nested()
    print(live_allocations() - base)
test "only entry":
    exercise(true)
    exercise(false)
    nested()
"#,
    );
    let outcome = test_file(&app, None);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    let report = outcome.report.unwrap();
    assert_eq!((report.passed, report.failed), (1, 0));
    assert_eq!(run_native("g1-image", &app), "0\n");
}

#[test]
fn g1_identity_imported_invariant_and_protected_field() {
    let library =
        "# defining module\n\npub struct Size:\n    width: int\n    invariant self.width > 0\n";
    let root = TempDir::new("g1-invariant");
    let app = result_app(
        &root,
        library,
        "fn main():\n    let bad = relay.Size { width: 0 }\n    print(bad.width)\n",
    );
    let exe = root.join(&executable_name("invariant"));
    let built = build_file(&app, &exe);
    assert!(!built.has_errors(), "{:?}", built.diagnostics);
    let output = Command::new(exe).output().unwrap();
    assert!(!output.status.success());
    assert!(output.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("invariant failed") && stderr.contains("line 5, column 5"),
        "{stderr}"
    );
    let app = result_app(
        &root,
        library,
        "fn main():\n    var s = relay.Size { width: 1 }\n    s.width = 0\n",
    );
    let rejected = check_file(&app);
    assert!(!rejected.internal);
    assert!(
        rejected
            .diagnostics
            .iter()
            .any(|d| d.code.as_str() == "E2018"),
        "{:?}",
        rejected.diagnostics
    );
}

#[test]
fn entry_tests_can_use_a_local_dependency() {
    let root = TempDir::new("tests");
    root.write("arithmetic/yom.toml", &library_manifest("arithmetic"));
    root.write(
        "arithmetic/src/lib.yom",
        "pub fn add(a: int, b: int) -> int:\n    return a + b\n\n\
         test \"library test is not run when imported\":\n    assert false\n",
    );
    root.write(
        "app/yom.toml",
        concat!(
            "schema_version = 1\n\n[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.yom\"\n\n[dependencies]\n",
            "arithmetic = { path = \"../arithmetic\" }\n",
        ),
    );
    let main = root.write(
        "app/src/main.yom",
        concat!(
            "import arithmetic\n",
            "\n",
            "fn main():\n",
            "    print(arithmetic.add(2, 3))\n",
            "\n",
            "test \"entry uses dependency\":\n",
            "    assert arithmetic.add(2, 3) == 5\n",
        ),
    );
    let outcome = test_file(&main, None);
    assert!(!outcome.has_errors(), "{:?}", outcome.diagnostics);
    let report = outcome.report.expect("test report");
    assert_eq!(report.passed, 1);
    assert_eq!(report.failed, 0);
}

// F02-03A 02b/02e (shadow + reorder portion): two facade paths to the
// one `model.Size` declaration interchange, while an equal-shaped
// `other.Size` and the app's own local `Size` stay distinct nominal
// types. `left` reaches `model` by a relative dependency path and
// `right` by the canonical absolute path; reversing import and
// dependency order under a different root must not change identity.
fn write_public_nominal_project(
    root: &TempDir,
    reversed: bool,
    include_other: bool,
    argument: &str,
) -> PathBuf {
    root.write("model/yom.toml", &library_manifest("model"));
    root.write("model/src/lib.yom", "pub struct Size:\n    width: int\n");
    root.write("other/yom.toml", &library_manifest("other"));
    root.write("other/src/lib.yom", "pub struct Size:\n    width: int\n");
    root.write(
        "left/yom.toml",
        &(library_manifest("left") + "\n[dependencies]\nmodel = { path = \"../model\" }\n"),
    );
    root.write(
        "left/src/lib.yom",
        "import model\n\npub fn make() -> model.Size:\n    return model.Size { width: 7 }\n",
    );
    let model_absolute = root.join("model").to_string_lossy().replace('\\', "/");
    root.write(
        "right/yom.toml",
        &format!(
            "{}\n[dependencies]\nmodel = {{ path = \"{model_absolute}\" }}\n",
            library_manifest("right")
        ),
    );
    root.write(
        "right/src/lib.yom",
        "import model\n\npub fn width(s: model.Size) -> int:\n    return s.width\n",
    );
    let mut dependencies = vec![("left", "../left"), ("right", "../right")];
    if include_other {
        dependencies.push(("other", "../other"));
    }
    if reversed {
        dependencies.reverse();
    }
    let dependency_lines: String = dependencies
        .iter()
        .map(|(name, path)| format!("{name} = {{ path = \"{path}\" }}\n"))
        .collect();
    let imports: String = dependencies
        .iter()
        .map(|(name, _)| format!("import {name}\n"))
        .collect();
    root.write(
        "app/yom.toml",
        &format!(
            "{}\n[dependencies]\n{dependency_lines}",
            library_manifest("app")
        ),
    );
    root.write(
        "app/src/lib.yom",
        &format!(
            "{imports}\nstruct Size:\n    width: int\n\nfn main():\n    print(right.width({argument}))\n"
        ),
    )
}

#[test]
fn public_nominal_02b_diamond_identity_both_orders() {
    for reversed in [false, true] {
        let root = TempDir::new("public-nominal-02b");
        let app = write_public_nominal_project(&root, reversed, false, "left.make()");
        let checked = check_file(&app);
        assert!(!checked.internal, "{:?}", checked.diagnostics);
        assert!(checked.diagnostics.is_empty(), "{:?}", checked.diagnostics);
        assert_eq!(
            checked.sources.len(),
            4,
            "app plus left plus right plus the one shared model"
        );
        let executable = root.join(&executable_name("program"));
        let built = build_file(&app, &executable);
        assert!(!built.internal, "{:?}", built.diagnostics);
        assert_eq!(built.artifact.as_deref(), Some(executable.as_path()));
        let output = Command::new(&executable).output().expect("native runs");
        assert_eq!(output.status.code(), Some(0), "{:?}", output.status);
        assert_eq!(String::from_utf8(output.stdout).expect("utf8"), "7\n");
        assert!(output.stderr.is_empty());
    }
}

#[test]
fn public_nominal_02b_shadow_and_reorder_mismatches() {
    for reversed in [false, true] {
        for (argument, include_other, found) in [
            ("other.Size { width: 7 }", true, "other.Size"),
            ("Size { width: 7 }", false, "Size"),
        ] {
            let root = TempDir::new("public-nominal-02b-shadow");
            let app = write_public_nominal_project(&root, reversed, include_other, argument);
            let app_text = fs::read_to_string(&app).expect("app source");
            let executable = root.join(&executable_name("program"));
            let built = build_file(&app, &executable);
            assert!(!built.internal, "{argument}: {:?}", built.diagnostics);
            assert_eq!(built.artifact, None, "{argument}: no artifact");
            assert!(!executable.exists(), "{argument}: no executable file");
            assert_eq!(
                built.diagnostics.len(),
                1,
                "{argument}: {:?}",
                built.diagnostics
            );
            let diagnostic = &built.diagnostics[0];
            assert_eq!(diagnostic.code, DiagnosticCode::TYPE_MISMATCH, "{argument}");
            assert_eq!(
                diagnostic.message,
                format!("expected `model.Size`, found `{found}`"),
                "{argument}"
            );
            assert_eq!(span_text(&app_text, diagnostic), argument, "{argument}");
        }
    }
}
