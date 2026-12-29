//! Project-local module and manifest tests (Alpha 4 / ADR-010).
//!
//! These fixtures use real temporary directories and `yom.toml` manifests:
//! a library is resolved only through the manifest's `[dependencies]` path,
//! not through the current directory or a bundled fallback.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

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
}

#[test]
fn local_dependency_graph_is_transitive() {
    let root = TempDir::new("transitive");
    root.write("base/yom.toml", &library_manifest("base"));
    root.write(
        "base/src/lib.yom",
        "pub fn add(a: int, b: int) -> int:\n    return a + b\n",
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
    assert_eq!(checked.sources.len(), 3, "entry plus middle plus base");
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
