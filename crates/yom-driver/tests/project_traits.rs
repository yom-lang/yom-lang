//! Cross-package user types, traits, implementations and generic bounds.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use yom_driver::{build_file, check_file};

static COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "yom-project-traits-{label}-{}-{counter}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("temp dir creates");
        Self { path }
    }

    fn write(&self, relative: &str, text: &str) -> PathBuf {
        let path = self.path.join(relative);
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

fn library_manifest(name: &str) -> String {
    format!(
        "schema_version = 1\n\n[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nentry = \"src/lib.yom\"\n"
    )
}

fn app_manifest() -> &'static str {
    // Reused by project-facing trait transport tests.

    concat!(
        "schema_version = 1\n\n[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.yom\"\n\n[dependencies]\n",
        "arithmetic = { path = \"../arithmetic\" }\n",
    )
}

fn executable_name() -> &'static str {
    if cfg!(windows) {
        "program.exe"
    } else {
        "program"
    }
}

fn run_native(source: &Path) -> String {
    let output = source.with_file_name(executable_name());
    let built = build_file(source, &output);
    assert!(
        !built.has_errors() && !built.internal,
        "build failed: {:?}",
        built.diagnostics
    );
    let run = Command::new(&output).output().expect("program runs");
    assert_eq!(run.status.code(), Some(0), "{:?}", run.status);
    String::from_utf8(run.stdout).expect("utf8 stdout")
}

#[test]
fn imported_types_traits_and_generic_bounds_run_natively() {
    let root = TempDir::new("positive");
    root.write("arithmetic/yom.toml", &library_manifest("arithmetic"));
    root.write(
        "arithmetic/src/lib.yom",
        concat!(
            "pub struct Point:\n",
            "    x: int\n",
            "    y: int\n\n",
            "pub enum Color:\n",
            "    Red\n",
            "    Green\n\n",
            "pub trait Shape:\n",
            "    fn area(self) -> int\n",
            "        ensures result >= 0\n\n",
            "impl Shape for Point:\n",
            "    fn area(self) -> int:\n",
            "        return self.x * self.y\n\n",
            "pub fn scale(p: Point, factor: int) -> Point:\n",
            "    return Point { x: p.x * factor, y: p.y * factor }\n\n",
            "pub fn measure[T: Shape](item: T) -> int:\n",
            "    return item.area()\n\n",
            "pub struct Box[T]:\n",
            "    value: T\n\n",
            "pub enum Maybe[T]:\n",
            "    None\n",
            "    Value(T)\n\n",
            "impl[T: Shape] Shape for Box[T]:\n",
            "    fn area(self) -> int:\n",
            "        return self.value.area()\n\n",
            "test \"dependency test is checked but not run\":\n",
            "    assert false\n",
        ),
    );
    root.write("app/yom.toml", app_manifest());
    let main = root.write(
        "app/src/main.yom",
        concat!(
            "import arithmetic\n\n",
            "struct Square:\n",
            "    side: int\n\n",
            "impl arithmetic.Shape for Square:\n",
            "    fn area(self) -> int:\n",
            "        return self.side * self.side\n\n",
            "trait Label:\n",
            "    fn label(self) -> int\n\n",
            "impl Label for arithmetic.Point:\n",
            "    fn label(self) -> int:\n",
            "        return self.x + 100\n\n",
            "fn main():\n",
            "    let p: arithmetic.Point = arithmetic.Point { x: 2, y: 3 }\n",
            "    print(p.area())\n",
            "    print(arithmetic.measure(p))\n",
            "    let q = arithmetic.scale(p, 2)\n",
            "    print(q.x + q.y)\n",
            "    let s = Square { side: 4 }\n",
            "    print(s.area())\n",
            "    print(arithmetic.measure(s))\n",
            "    print(p.label())\n",
            "    let boxed = arithmetic.Box { value: s }\n",
            "    print(boxed.area())\n",
            "    print(arithmetic.measure(boxed))\n",
            "    let boxed_point: arithmetic.Box[arithmetic.Point] = arithmetic.Box { value: p }\n",
            "    print(arithmetic.measure(boxed_point))\n",
            "    let maybe: arithmetic.Maybe[arithmetic.Point] = arithmetic.Maybe.Value(p)\n",
            "    match maybe:\n",
            "        case arithmetic.Maybe.None:\n",
            "            print(0)\n",
            "        case arithmetic.Maybe.Value(v):\n",
            "            print(v.x)\n",
            "    let c = arithmetic.Color.Green\n",
            "    match c:\n",
            "        case arithmetic.Color.Red:\n",
            "            print(0)\n",
            "        case arithmetic.Color.Green:\n",
            "            print(1)\n",
        ),
    );
    let checked = check_file(&main);
    assert!(!checked.internal, "{:?}", checked.diagnostics);
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
    assert_eq!(
        run_native(&main),
        "6\n6\n10\n16\n16\n102\n16\n16\n6\n2\n1\n"
    );
}

fn write_shapes_dependency(root: &TempDir) {
    root.write("arithmetic/yom.toml", &library_manifest("arithmetic"));
    root.write(
        "arithmetic/src/lib.yom",
        concat!(
            "pub struct Point:\n",
            "    x: int\n",
            "    y: int\n\n",
            "pub trait Shape:\n",
            "    fn area(self) -> int\n\n",
            "impl Shape for Point:\n",
            "    fn area(self) -> int:\n",
            "        return self.x * self.y\n",
        ),
    );
    root.write("app/yom.toml", app_manifest());
}

#[test]
fn orphan_trait_implementation_is_rejected_across_packages() {
    let root = TempDir::new("orphan");
    write_shapes_dependency(&root);
    root.write(
        "arithmetic/src/lib.yom",
        concat!(
            "pub struct Point:\n",
            "    x: int\n",
            "    y: int\n\n",
            "pub trait Shape:\n",
            "    fn area(self) -> int\n",
        ),
    );
    let main = root.write(
        "app/src/main.yom",
        concat!(
            "import arithmetic\n\n",
            "impl arithmetic.Shape for arithmetic.Point:\n",
            "    fn area(self) -> int:\n",
            "        return 1\n\n",
            "fn main():\n",
            "    print(0)\n",
        ),
    );
    let checked = check_file(&main);
    assert_eq!(
        checked
            .diagnostics
            .iter()
            .map(|d| d.code.as_str())
            .collect::<Vec<_>>(),
        ["E2029"]
    );
    assert!(
        checked.diagnostics[0]
            .message
            .contains("same package as the trait or implementing type"),
        "{:?}",
        checked.diagnostics
    );
}

#[test]
fn duplicate_implementations_across_packages_report_both_sites() {
    let root = TempDir::new("duplicate");
    write_shapes_dependency(&root);
    let main = root.write(
        "app/src/main.yom",
        concat!(
            "import arithmetic\n\n",
            "impl arithmetic.Shape for arithmetic.Point:\n",
            "    fn area(self) -> int:\n",
            "        return 1\n\n",
            "fn main():\n",
            "    print(0)\n",
        ),
    );
    let checked = check_file(&main);
    assert!(!checked.internal, "{:?}", checked.diagnostics);
    assert_eq!(
        checked
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str())
            .collect::<Vec<_>>(),
        ["E2029", "E2029"],
        "{:?}",
        checked.diagnostics
    );
    assert!(
        checked.diagnostics.iter().any(|diagnostic| diagnostic
            .message
            .contains("same package as the trait or implementing type")),
        "{:?}",
        checked.diagnostics
    );
    let duplicate = checked
        .diagnostics
        .iter()
        .find(|d| d.message.contains("duplicate implementation"))
        .unwrap_or_else(|| panic!("{:?}", checked.diagnostics));
    assert_eq!(duplicate.related.len(), 1);
    assert!(duplicate.related[0].span.is_some());
}

fn write_transitive_shapes(root: &TempDir) {
    root.write("shapes/yom.toml", &library_manifest("shapes"));
    root.write(
        "shapes/src/lib.yom",
        concat!(
            "pub struct Point:\n",
            "    x: int\n",
            "    y: int\n\n",
            "pub trait Shape:\n",
            "    fn area(self) -> int\n\n",
            "impl Shape for Point:\n",
            "    fn area(self) -> int:\n",
            "        return self.x * self.y\n",
        ),
    );
    root.write(
        "tools/yom.toml",
        concat!(
            "schema_version = 1\n\n[package]\nname = \"tools\"\nversion = \"0.1.0\"\nentry = \"src/lib.yom\"\n\n[dependencies]\n",
            "shapes = { path = \"../shapes\" }\n",
        ),
    );
    root.write(
        "tools/src/lib.yom",
        concat!(
            "import shapes\n\n",
            "pub fn make(x: int, y: int) -> shapes.Point:\n",
            "    return shapes.Point { x: x, y: y }\n\n",
            "pub fn measure[T: shapes.Shape](item: T) -> int:\n",
            "    return item.area()\n",
        ),
    );
    root.write(
        "app/yom.toml",
        concat!(
            "schema_version = 1\n\n[package]\nname = \"app\"\nversion = \"0.1.0\"\nentry = \"src/main.yom\"\n\n[dependencies]\n",
            "tools = { path = \"../tools\" }\n",
        ),
    );
}

#[test]
fn implementations_are_available_program_wide_but_concrete_methods_need_the_trait_import() {
    let root = TempDir::new("transitive");
    write_transitive_shapes(&root);
    let main = root.write(
        "app/src/main.yom",
        concat!(
            "import tools\n\n",
            "fn main():\n",
            "    let p = tools.make(2, 3)\n",
            "    print(tools.measure(p))\n",
        ),
    );
    let checked = check_file(&main);
    assert!(!checked.internal, "{:?}", checked.diagnostics);
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
    assert_eq!(run_native(&main), "6\n");
    root.write(
        "app/src/main.yom",
        concat!(
            "import tools\n\n",
            "fn main():\n",
            "    let p = tools.make(2, 3)\n",
            "    print(p.area())\n",
        ),
    );
    let hidden = check_file(&main);
    assert!(
        hidden
            .diagnostics
            .iter()
            .any(|d| d.code == yom_diagnostics::DiagnosticCode::INVALID_CALL
                && d.message.contains("has no method `area`")),
        "{:?}",
        hidden.diagnostics
    );
}

#[test]
fn unbound_public_generic_functions_cross_packages() {
    let root = TempDir::new("generic-fn");
    root.write("arithmetic/yom.toml", &library_manifest("arithmetic"));
    root.write(
        "arithmetic/src/lib.yom",
        "pub fn identity[T](value: T) -> T:\n    return value\n",
    );
    root.write("app/yom.toml", app_manifest());
    let main = root.write(
        "app/src/main.yom",
        concat!(
            "import arithmetic\n\n",
            "fn main():\n",
            "    print(arithmetic.identity(7))\n",
        ),
    );
    let checked = check_file(&main);
    assert!(!checked.internal, "{:?}", checked.diagnostics);
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
    assert_eq!(run_native(&main), "7\n");
}

#[test]
fn generic_implementation_overlap_is_whole_program() {
    let root = TempDir::new("overlap");
    root.write("arithmetic/yom.toml", &library_manifest("arithmetic"));
    root.write(
        "arithmetic/src/lib.yom",
        concat!(
            "pub struct Box[T]:\n",
            "    value: T\n\n",
            "pub trait Marker:\n",
            "    fn mark(self) -> int\n\n",
            "impl[T] Marker for Box[T]:\n",
            "    fn mark(self) -> int:\n",
            "        return 1\n",
        ),
    );
    root.write("app/yom.toml", app_manifest());
    let main = root.write(
        "app/src/main.yom",
        concat!(
            "import arithmetic\n\n",
            "impl arithmetic.Marker for arithmetic.Box[int]:\n",
            "    fn mark(self) -> int:\n",
            "        return 2\n\n",
            "fn main():\n",
            "    print(0)\n",
        ),
    );
    let checked = check_file(&main);
    assert!(!checked.internal, "{:?}", checked.diagnostics);
    assert_eq!(
        checked
            .diagnostics
            .iter()
            .map(|d| d.code.as_str())
            .collect::<Vec<_>>(),
        ["E2029", "E2029"],
        "{:?}",
        checked.diagnostics
    );
    let overlap = checked
        .diagnostics
        .iter()
        .find(|d| d.message.contains("overlapping implementations"))
        .unwrap_or_else(|| panic!("{:?}", checked.diagnostics));
    assert_eq!(overlap.related.len(), 1);
    root.write(
        "app/src/main.yom",
        concat!(
            "import arithmetic\n\n",
            "impl[U] arithmetic.Marker for arithmetic.Box[U]:\n",
            "    fn mark(self) -> int:\n",
            "        return 2\n\n",
            "fn main():\n",
            "    print(0)\n",
        ),
    );
    let generic_checked = check_file(&main);
    assert_eq!(
        generic_checked
            .diagnostics
            .iter()
            .map(|d| d.code.as_str())
            .collect::<Vec<_>>(),
        ["E2029", "E2029"],
        "{:?}",
        generic_checked.diagnostics
    );
    assert!(
        generic_checked
            .diagnostics
            .iter()
            .any(|d| d.message.contains("overlapping implementations")),
        "{:?}",
        generic_checked.diagnostics
    );
}

#[test]
fn private_traits_do_not_leak_into_imported_concrete_method_lookup() {
    let root = TempDir::new("private-trait");
    root.write("arithmetic/yom.toml", &library_manifest("arithmetic"));
    root.write(
        "arithmetic/src/lib.yom",
        concat!(
            "pub struct Point:\n",
            "    x: int\n\n",
            "trait Secret:\n",
            "    fn value(self) -> int\n\n",
            "impl Secret for Point:\n",
            "    fn value(self) -> int:\n",
            "        return self.x\n\n",
            "pub fn make() -> Point:\n",
            "    return Point { x: 4 }\n",
        ),
    );
    root.write("app/yom.toml", app_manifest());
    let main = root.write(
        "app/src/main.yom",
        concat!(
            "import arithmetic\n\n",
            "fn main():\n",
            "    let p = arithmetic.make()\n",
            "    print(p.value())\n",
        ),
    );
    let checked = check_file(&main);
    assert_eq!(
        checked
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str())
            .collect::<Vec<_>>(),
        ["E2010"],
        "{:?}",
        checked.diagnostics
    );
    assert!(
        checked.diagnostics[0]
            .message
            .contains("has no method `value`")
    );

    root.write(
        "arithmetic/src/lib.yom",
        concat!(
            "pub struct Box[T]:\n",
            "    value: T\n\n",
            "trait First:\n",
            "    fn tag(self) -> int\n",
            "trait Second:\n",
            "    fn tag(self) -> int\n\n",
            "impl[T] First for Box[T]:\n",
            "    fn tag(self) -> int:\n",
            "        return 1\n",
            "impl[T] Second for Box[T]:\n",
            "    fn tag(self) -> int:\n",
            "        return 2\n\n",
            "pub fn make() -> Box[int]:\n",
            "    return Box { value: 1 }\n",
        ),
    );
    root.write(
        "app/src/main.yom",
        concat!(
            "import arithmetic\n\n",
            "fn main():\n",
            "    let b = arithmetic.make()\n",
            "    print(b.tag())\n",
        ),
    );
    let hidden_ambiguous = check_file(&main);
    assert_eq!(
        hidden_ambiguous
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str())
            .collect::<Vec<_>>(),
        ["E2010"],
        "{:?}",
        hidden_ambiguous.diagnostics
    );

    root.write(
        "arithmetic/src/lib.yom",
        concat!(
            "pub struct Box[T]:\n",
            "    value: T\n\n",
            "trait Required:\n",
            "    fn required(self) -> int\n",
            "trait Hidden:\n",
            "    fn mark(self) -> int\n\n",
            "impl[T: Required] Hidden for Box[T]:\n",
            "    fn mark(self) -> int:\n",
            "        return 1\n\n",
            "pub fn make() -> Box[int]:\n",
            "    return Box { value: 1 }\n",
        ),
    );
    let hidden_bound = check_file(&main);
    assert_eq!(
        hidden_bound
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str())
            .collect::<Vec<_>>(),
        ["E2010"],
        "{:?}",
        hidden_bound.diagnostics
    );
}

#[test]
fn dependency_reserved_names_and_test_bodies_are_checked() {
    for (label, declaration, expected) in [
        (
            "input-error",
            "pub struct InputError:\n    value: int\n",
            "E2023",
        ),
        ("primitive", "pub struct float:\n    value: int\n", "E2023"),
        ("sealed", "pub enum Arguments:\n    Value\n", "E2023"),
        (
            "protocol",
            "pub trait Iterator:\n    fn next(self) -> int\n",
            "E2028",
        ),
    ] {
        let root = TempDir::new(label);
        root.write("arithmetic/yom.toml", &library_manifest("arithmetic"));
        root.write("arithmetic/src/lib.yom", declaration);
        root.write("app/yom.toml", app_manifest());
        let main = root.write(
            "app/src/main.yom",
            "import arithmetic\n\nfn main():\n    print(0)\n",
        );
        let checked = check_file(&main);
        let codes = checked
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str())
            .collect::<Vec<_>>();
        assert_eq!(codes, [expected], "{label}: {:?}", checked.diagnostics);
    }

    let root = TempDir::new("bad-dep-test");
    root.write("arithmetic/yom.toml", &library_manifest("arithmetic"));
    root.write(
        "arithmetic/src/lib.yom",
        concat!(
            "pub struct Marker:\n",
            "    value: int\n\n",
            "pub fn add(a: int, b: int) -> int:\n",
            "    return a + b\n\n",
            "test \"bad\":\n",
            "    let x: int = \"not an int\"\n",
        ),
    );
    root.write("app/yom.toml", app_manifest());
    let main = root.write(
        "app/src/main.yom",
        "import arithmetic\n\nfn main():\n    print(arithmetic.add(1, 2))\n",
    );
    let checked = check_file(&main);
    assert!(
        checked
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.code == yom_diagnostics::DiagnosticCode::TYPE_MISMATCH),
        "{:?}",
        checked.diagnostics
    );
}

#[test]
fn imported_project_function_is_not_a_checked_predicate_helper() {
    let root = TempDir::new("imported-predicate");
    root.write("arithmetic/yom.toml", &library_manifest("arithmetic"));
    root.write(
        "arithmetic/src/lib.yom",
        concat!(
            "pub struct Marker:\n",
            "    value: int\n\n",
            "pub fn is_zero(n: int) -> bool:\n",
            "    return n == 0\n",
        ),
    );
    root.write("app/yom.toml", app_manifest());
    let main = root.write(
        "app/src/main.yom",
        concat!(
            "import arithmetic\n\n",
            "fn check(n: int) -> int:\n",
            "    requires arithmetic.is_zero(n)\n",
            "    return n\n\n",
            "fn main():\n",
            "    print(check(0))\n",
        ),
    );
    let checked = check_file(&main);
    assert_eq!(
        checked
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str())
            .collect::<Vec<_>>(),
        ["E2013"],
        "{:?}",
        checked.diagnostics
    );
}

#[test]
fn merged_project_graphs_keep_bundled_std_modules_working() {
    let root = TempDir::new("merged-std");
    root.write("arithmetic/yom.toml", &library_manifest("arithmetic"));
    root.write(
        "arithmetic/src/lib.yom",
        concat!(
            "import std.math\n\n",
            "pub struct Point:\n",
            "    x: int\n",
            "    y: int\n\n",
            "pub fn add(a: int, b: int) -> int:\n",
            "    return math.min(a + b, 100)\n",
        ),
    );
    root.write("app/yom.toml", app_manifest());
    let main = root.write(
        "app/src/main.yom",
        concat!(
            "import std.math\n",
            "import arithmetic\n\n",
            "fn main():\n",
            "    let p = arithmetic.Point { x: 1, y: 2 }\n",
            "    print(arithmetic.add(p.x + p.y, 100))\n",
            "    print(math.min(7, 3))\n",
        ),
    );
    let checked = check_file(&main);
    assert!(!checked.internal, "{:?}", checked.diagnostics);
    assert!(!checked.has_errors(), "{:?}", checked.diagnostics);
    assert_eq!(run_native(&main), "100\n3\n");
}

#[test]
fn public_signatures_cannot_expose_private_types() {
    let root = TempDir::new("private-exposure");
    root.write("arithmetic/yom.toml", &library_manifest("arithmetic"));
    root.write(
        "arithmetic/src/lib.yom",
        concat!(
            "struct Hidden:\n",
            "    value: int\n\n",
            "pub fn leak() -> Hidden:\n",
            "    return Hidden { value: 1 }\n",
        ),
    );
    root.write("app/yom.toml", app_manifest());
    let main = root.write(
        "app/src/main.yom",
        "import arithmetic\n\nfn main():\n    print(0)\n",
    );
    let checked = check_file(&main);
    assert_eq!(
        checked
            .diagnostics
            .iter()
            .map(|diagnostic| diagnostic.code.as_str())
            .collect::<Vec<_>>(),
        ["E2024"],
        "{:?}",
        checked.diagnostics
    );
    assert!(
        checked.diagnostics[0]
            .message
            .contains("public declaration exposes private type `Hidden`")
    );
}

#[test]
fn private_imported_types_are_rejected_in_qualified_positions() {
    let root = TempDir::new("private");
    root.write("arithmetic/yom.toml", &library_manifest("arithmetic"));
    root.write(
        "arithmetic/src/lib.yom",
        "struct Hidden:\n    value: int\n\npub fn zero() -> int:\n    return 0\n",
    );
    root.write("app/yom.toml", app_manifest());
    let main = root.write(
        "app/src/main.yom",
        concat!(
            "import arithmetic\n\n",
            "fn main():\n",
            "    let value: arithmetic.Hidden = arithmetic.Hidden { value: 1 }\n",
            "    print(arithmetic.zero())\n",
        ),
    );
    let checked = check_file(&main);
    assert!(!checked.internal, "{:?}", checked.diagnostics);
    assert!(
        checked.diagnostics.iter().any(|d| {
            d.code == yom_diagnostics::DiagnosticCode::UNKNOWN_MODULE
                && d.message.contains("no public export `Hidden`")
        }),
        "{:?}",
        checked.diagnostics
    );
}
