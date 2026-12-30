//! ADR-034 first real Yom consumer: an ordinary Yom application
//! imports a local native `bytecount` package and calls its checked
//! `count` export through the normal compiler pipeline.
//!
//! Every test stages a fresh application and package in a unique
//! temporary directory. The binding header is generated from the
//! read-only NI-02 description, the C provider is compiled with
//! `cc`/`cl`, and the Rust provider with `rustc`; nothing under
//! `native-lab` is modified. `check_file` fixtures prove validation
//! without linking or executing provider code, and the final test
//! proves `test_file` links the same validated native artifact.

use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};

use sha2::{Digest, Sha256};
use yom_driver::{build_file, check_file, test_file};

static COUNTER: AtomicU64 = AtomicU64::new(0);

const APP_MANIFEST: &str = concat!(
    "schema_version = 1\n",
    "\n",
    "[package]\n",
    "name = \"bytecount_app\"\n",
    "version = \"0.1.0\"\n",
    "entry = \"main.yom\"\n",
    "\n",
    "[dependencies]\n",
    "bytecount = { path = \"../bytecount\" }\n",
);

const NATIVE_MANIFEST: &str = concat!(
    "schema_version = 1\n",
    "\n",
    "[package]\n",
    "name = \"bytecount\"\n",
    "version = \"0.1.0\"\n",
    "\n",
    "[native]\n",
    "descriptor = \"native.json\"\n",
);

const ACCEPTANCE_SOURCE: &str = concat!(
    "import bytecount\n",
    "\n",
    "fn main():\n",
    "    match bytecount.count(\"café\"):\n",
    "        case Result.Ok(n):\n",
    "            print(n)\n",
    "        case Result.Err(error):\n",
    "            print(\"count failed\")\n",
);

const REUSED_SOURCE: &str = concat!(
    "import bytecount\n",
    "\n",
    "fn main():\n",
    "    let text = \"café\"\n",
    "    match bytecount.count(text):\n",
    "        case Result.Ok(n):\n",
    "            print(n)\n",
    "        case Result.Err(error):\n",
    "            print(\"count failed\")\n",
    "    match bytecount.count(text):\n",
    "        case Result.Ok(n):\n",
    "            print(n)\n",
    "        case Result.Err(error):\n",
    "            print(\"count failed\")\n",
);

const EMPTY_SOURCE: &str = concat!(
    "import bytecount\n",
    "\n",
    "fn main():\n",
    "    match bytecount.count(\"\"):\n",
    "        case Result.Ok(n):\n",
    "            print(n)\n",
    "        case Result.Err(error):\n",
    "            print(\"count failed\")\n",
);

const CONTRACT_SOURCE: &str = concat!(
    "import bytecount\n",
    "\n",
    "fn is_five() -> bool:\n",
    "    requires bytecount.count(\"café\") == 5\n",
    "    return true\n",
    "\n",
    "fn main():\n",
    "    print(1)\n",
);

const TEST_RUNNER_SOURCE: &str = concat!(
    "import bytecount\n",
    "\n",
    "fn main():\n",
    "    match bytecount.count(\"café\"):\n",
    "        case Result.Ok(n):\n",
    "            print(n)\n",
    "        case Result.Err(error):\n",
    "            print(\"count failed\")\n",
    "\n",
    "test \"native bytecount counts café bytes\":\n",
    "    match bytecount.count(\"café\"):\n",
    "        case Result.Ok(n):\n",
    "            assert n == 5\n",
    "        case Result.Err(error):\n",
    "            assert false\n",
);

const CONTROLLED_PROVIDER_C: &str = concat!(
    "#include <stdint.h>\n",
    "\n",
    "int32_t yom_bytecount_v1_count(const uint8_t *data, uint64_t len, uint64_t *out)\n",
    "{\n",
    "    (void)data;\n",
    "    (void)len;\n",
    "    (void)out;\n",
    "    return 1;\n",
    "}\n",
);

const MISSING_SYMBOL_PROVIDER_C: &str = concat!(
    "#include <stdint.h>\n",
    "\n",
    "int32_t other_symbol(void) { return 0; }\n",
);

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn host_target() -> &'static str {
    if cfg!(windows) {
        "x86_64-pc-windows-msvc"
    } else if cfg!(target_os = "linux") {
        "x86_64-unknown-linux-gnu"
    } else {
        panic!("native package tests support only Windows MSVC and Linux GNU x86_64")
    }
}

fn other_target() -> &'static str {
    if cfg!(windows) {
        "x86_64-unknown-linux-gnu"
    } else {
        "x86_64-pc-windows-msvc"
    }
}

fn python_program() -> &'static str {
    if cfg!(windows) { "python" } else { "python3" }
}

/// Names a built executable for spawning in tests: Windows
/// `CreateProcess` requires an `.exe` extension.
fn executable_name(name: &str) -> String {
    if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_owned()
    }
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "yom-driver-native-packages-{label}-{}-{counter}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("temp dir creates");
        Self { path }
    }

    fn join(&self, name: &str) -> PathBuf {
        self.path.join(name)
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn write_text(path: &Path, text: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("fixture parent dir creates");
    }
    fs::write(path, text).expect("fixture file writes");
}

/// Creates a directory link inside `link` pointing at `target`:
/// `os.symlink` first, with the Windows `mklink /J` fallback when
/// symlink creation is not permitted (YC-01 finding 1).
fn make_dir_link(target: &Path, link: &Path) {
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link).expect("directory symlink creates");
    }
    #[cfg(windows)]
    {
        match std::os::windows::fs::symlink_dir(target, link) {
            Ok(()) => {}
            Err(_) => {
                let output = Command::new("cmd.exe")
                    .args([
                        "/d",
                        "/s",
                        "/c",
                        &format!("mklink /J \"{}\" \"{}\"", link.display(), target.display()),
                    ])
                    .output()
                    .expect("mklink runs");
                assert!(
                    output.status.success(),
                    "mklink /J failed: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
            }
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, link);
        panic!("directory links are unsupported on this platform");
    }
}

fn run_checked(program: &str, args: &[OsString], label: &str) {
    let output = Command::new(program)
        .args(args)
        .output()
        .unwrap_or_else(|error| panic!("{label}: cannot run `{program}`: {error}"));
    assert!(
        output.status.success(),
        "{label}: `{program}` failed with {}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for &byte in &*digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

fn different_sha256(sha256: &str) -> String {
    let mut different = String::with_capacity(sha256.len());
    let mut chars = sha256.chars();
    let first = chars.next().expect("sha256 has a first hex digit");
    different.push(if first == '0' { '1' } else { '0' });
    different.push_str(chars.as_str());
    different
}

fn has_code(diagnostics: &[yom_diagnostics::Diagnostic], code: &str) -> bool {
    diagnostics
        .iter()
        .any(|diagnostic| diagnostic.code.as_str() == code)
}

fn snapshot_files(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
    fn collect(dir: &Path, root: &Path, snapshot: &mut Vec<(PathBuf, Vec<u8>)>) {
        let mut entries: Vec<PathBuf> = fs::read_dir(dir)
            .expect("package dir reads")
            .map(|entry| entry.expect("package entry reads").path())
            .collect();
        entries.sort();
        for entry in entries {
            if entry.is_dir() {
                collect(&entry, root, snapshot);
            } else {
                let relative = entry
                    .strip_prefix(root)
                    .expect("package entry is under root")
                    .to_path_buf();
                let bytes = fs::read(&entry).expect("package file reads");
                snapshot.push((relative, bytes));
            }
        }
    }

    let mut snapshot = Vec::new();
    collect(root, root, &mut snapshot);
    snapshot
}

fn generate_binding_header(root: &Path, package_dir: &Path, repo: &Path) {
    let sdk_dir = repo.join("native-lab").join("sdk");
    let generated_dir = root.join("generated-bindings");
    run_checked(
        python_program(),
        &[
            sdk_dir.join("generate.py").as_os_str().to_owned(),
            sdk_dir.join("bytecount.json").as_os_str().to_owned(),
            generated_dir.as_os_str().to_owned(),
        ],
        "generate NI-02 binding header",
    );
    let generated_header = generated_dir.join("binding.h");
    assert!(
        generated_header.is_file(),
        "generator did not produce {}",
        generated_header.display()
    );
    let include_dir = package_dir.join("include");
    fs::create_dir_all(&include_dir).expect("package include dir creates");
    fs::copy(&generated_header, include_dir.join("binding.h"))
        .expect("binding header copies into package");
}

fn compile_c_provider(source: &Path, include_dir: &Path, output: &Path, label: &str) {
    let args: Vec<OsString> = if cfg!(windows) {
        vec![
            OsString::from("/nologo"),
            OsString::from("/std:c11"),
            OsString::from("/W4"),
            OsString::from("/c"),
            OsString::from(format!("/I{}", include_dir.display())),
            OsString::from(format!("/Fo{}", output.display())),
            source.as_os_str().to_owned(),
        ]
    } else {
        vec![
            OsString::from("-c"),
            OsString::from("-std=c11"),
            OsString::from("-I"),
            include_dir.as_os_str().to_owned(),
            source.as_os_str().to_owned(),
            OsString::from("-o"),
            output.as_os_str().to_owned(),
        ]
    };
    let program = if cfg!(windows) { "cl" } else { "cc" };
    run_checked(program, &args, label);
}

fn compile_rust_provider(source: &Path, output: &Path, label: &str) {
    let args = vec![
        OsString::from("--edition"),
        OsString::from("2021"),
        OsString::from("--target"),
        OsString::from(host_target()),
        OsString::from("--crate-type"),
        OsString::from("staticlib"),
        OsString::from("--crate-name"),
        OsString::from("bytecount_rust"),
        OsString::from("--check-cfg"),
        OsString::from("cfg(ni01_v2_only)"),
        OsString::from("-C"),
        OsString::from("panic=abort"),
        source.as_os_str().to_owned(),
        OsString::from("-o"),
        output.as_os_str().to_owned(),
    ];
    run_checked("rustc", &args, label);
}

fn c_artifact_relative() -> &'static str {
    if cfg!(windows) {
        "lib/bytecount_c.obj"
    } else {
        "lib/bytecount_c.o"
    }
}

fn rust_artifact_relative() -> &'static str {
    if cfg!(windows) {
        "lib/bytecount_rust.lib"
    } else {
        "lib/libbytecount_rust.a"
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProviderKind {
    C,
    Rust,
    ControlledStatus1,
    MissingSymbol,
}

impl ProviderKind {
    fn artifact_relative(self) -> &'static str {
        match self {
            ProviderKind::C => c_artifact_relative(),
            ProviderKind::Rust => rust_artifact_relative(),
            ProviderKind::ControlledStatus1 => c_artifact_relative(),
            ProviderKind::MissingSymbol => c_artifact_relative(),
        }
    }
}

struct Fixture {
    root: TempDir,
    source: PathBuf,
    package_dir: PathBuf,
    descriptor_path: PathBuf,
    artifact_relative: &'static str,
    artifact_sha256: String,
}

impl Fixture {
    fn write_descriptor(&self, target: &str, abi_major: u32, artifact_path: &str, sha256: &str) {
        let mut descriptor = String::new();
        descriptor.push_str("{\n");
        descriptor.push_str("  \"schema\": 1,\n");
        descriptor.push_str("  \"package\": \"bytecount\",\n");
        descriptor.push_str(&format!("  \"abi_major\": {abi_major},\n"));
        descriptor.push_str(&format!("  \"target\": \"{target}\",\n"));
        descriptor.push_str("  \"artifact\": {\n");
        descriptor.push_str(&format!("    \"path\": \"{artifact_path}\",\n"));
        descriptor.push_str(&format!("    \"sha256\": \"{sha256}\"\n"));
        descriptor.push_str("  },\n");
        descriptor.push_str("  \"exports\": {\n");
        descriptor.push_str("    \"count\": {\n");
        descriptor.push_str("      \"symbol\": \"yom_bytecount_v1_count\",\n");
        descriptor.push_str("      \"profile\": \"borrowed_bytes_to_int_v1\"\n");
        descriptor.push_str("    }\n");
        descriptor.push_str("  }\n");
        descriptor.push_str("}\n");
        fs::write(&self.descriptor_path, descriptor).expect("native descriptor writes");
    }
}

fn prepare_fixture(label: &str, provider: ProviderKind, app_source: &str) -> Fixture {
    let root = TempDir::new(label);
    let repo = repo_root();
    let app_dir = root.join("bytecount-app");
    let package_dir = root.join("bytecount");
    write_text(&app_dir.join("yom.toml"), APP_MANIFEST);
    write_text(&package_dir.join("yom.toml"), NATIVE_MANIFEST);
    let source = app_dir.join("main.yom");
    write_text(&source, app_source);
    generate_binding_header(&root.path, &package_dir, &repo);

    let artifact_relative = provider.artifact_relative();
    let artifact_path = package_dir.join(artifact_relative);
    if let Some(parent) = artifact_path.parent() {
        fs::create_dir_all(parent).expect("artifact dir creates");
    }
    let bytecount_dir = repo.join("native-lab").join("bytecount");
    match provider {
        ProviderKind::C => compile_c_provider(
            &bytecount_dir.join("provider.c"),
            &bytecount_dir,
            &artifact_path,
            "compile C provider",
        ),
        ProviderKind::Rust => compile_rust_provider(
            &bytecount_dir.join("provider.rs"),
            &artifact_path,
            "compile Rust provider",
        ),
        ProviderKind::ControlledStatus1 => {
            let controlled_source = root.join("controlled_provider.c");
            write_text(&controlled_source, CONTROLLED_PROVIDER_C);
            compile_c_provider(
                &controlled_source,
                &root.path,
                &artifact_path,
                "compile controlled C provider",
            );
        }
        ProviderKind::MissingSymbol => {
            let missing_source = root.join("missing_symbol_provider.c");
            write_text(&missing_source, MISSING_SYMBOL_PROVIDER_C);
            compile_c_provider(
                &missing_source,
                &root.path,
                &artifact_path,
                "compile missing-symbol C provider",
            );
        }
    }

    let artifact_bytes = fs::read(&artifact_path).expect("provider artifact reads");
    let artifact_sha256 = sha256_hex(&artifact_bytes);
    let descriptor_path = package_dir.join("native.json");
    let fixture = Fixture {
        root,
        source,
        package_dir,
        descriptor_path,
        artifact_relative,
        artifact_sha256,
    };
    fixture.write_descriptor(
        host_target(),
        1,
        fixture.artifact_relative,
        &fixture.artifact_sha256,
    );
    fixture
}

fn build_and_run(fixture: &Fixture, label: &str) -> String {
    let executable = fixture.root.join(&executable_name("program"));
    let outcome = build_file(&fixture.source, &executable);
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

#[test]
fn c_provider_compiles_and_prints_cafe_byte_count() {
    let fixture = prepare_fixture("c-provider", ProviderKind::C, ACCEPTANCE_SOURCE);
    assert_eq!(build_and_run(&fixture, "c-provider"), "5\n");
}

#[test]
fn rust_provider_compiles_and_prints_cafe_byte_count() {
    let fixture = prepare_fixture("rust-provider", ProviderKind::Rust, ACCEPTANCE_SOURCE);
    assert_eq!(build_and_run(&fixture, "rust-provider"), "5\n");
}

#[test]
fn borrowed_string_argument_can_be_reused_for_two_calls() {
    let fixture = prepare_fixture("reused-borrow", ProviderKind::C, REUSED_SOURCE);
    assert_eq!(build_and_run(&fixture, "reused-borrow"), "5\n5\n");
}

#[test]
fn empty_input_prints_zero() {
    let fixture = prepare_fixture("empty-input", ProviderKind::C, EMPTY_SOURCE);
    assert_eq!(build_and_run(&fixture, "empty-input"), "0\n");
}

#[test]
fn controlled_status_one_provider_prints_count_failed() {
    let fixture = prepare_fixture(
        "controlled-status-1",
        ProviderKind::ControlledStatus1,
        ACCEPTANCE_SOURCE,
    );
    assert_eq!(
        build_and_run(&fixture, "controlled-status-1"),
        "count failed\n"
    );
}

#[test]
fn missing_provider_symbol_fails_build_without_artifact() {
    let fixture = prepare_fixture(
        "missing-symbol",
        ProviderKind::MissingSymbol,
        ACCEPTANCE_SOURCE,
    );
    let executable = fixture.root.join(&executable_name("program"));
    let outcome = build_file(&fixture.source, &executable);
    assert!(
        outcome.has_errors(),
        "missing symbol must fail: {:?}",
        outcome.diagnostics
    );
    assert_eq!(outcome.artifact, None);
    assert!(!executable.exists(), "no executable may be produced");
    let mentions_unresolved = outcome.diagnostics.iter().any(|diagnostic| {
        diagnostic.message.contains("yom_bytecount_v1_count")
            || diagnostic.message.to_lowercase().contains("unresolved")
    });
    assert!(
        mentions_unresolved,
        "diagnostics must name the unresolved symbol: {:?}",
        outcome.diagnostics
    );
}

#[test]
fn rejected_native_metadata_is_e2024_and_check_is_side_effect_free() {
    let fixture = prepare_fixture("rejected-metadata", ProviderKind::C, ACCEPTANCE_SOURCE);

    // Valid metadata checks cleanly, creates no executable, and does
    // not modify any package file.
    let package_before = snapshot_files(&fixture.package_dir);
    let checked = check_file(&fixture.source);
    assert!(
        !checked.has_errors(),
        "valid metadata must check: {:?}",
        checked.diagnostics
    );
    assert!(!checked.internal);
    assert_eq!(snapshot_files(&fixture.package_dir), package_before);
    let executable = fixture.root.join(&executable_name("program"));
    assert!(
        !executable.exists(),
        "check_file must not create an executable"
    );

    let valid_descriptor = fs::read_to_string(&fixture.descriptor_path).expect("descriptor reads");
    let changed_sha256 = different_sha256(&fixture.artifact_sha256);
    let cases: [(&str, &str, u32, &str, &str); 5] = [
        (
            "wrong target",
            other_target(),
            1,
            fixture.artifact_relative,
            fixture.artifact_sha256.as_str(),
        ),
        (
            "wrong abi_major",
            host_target(),
            2,
            fixture.artifact_relative,
            fixture.artifact_sha256.as_str(),
        ),
        (
            "changed artifact sha256",
            host_target(),
            1,
            fixture.artifact_relative,
            changed_sha256.as_str(),
        ),
        (
            "escaped artifact path",
            host_target(),
            1,
            "../outside.bin",
            fixture.artifact_sha256.as_str(),
        ),
        (
            "drive-prefixed artifact path",
            host_target(),
            1,
            "C:/bytecount/lib/bytecount_c.o",
            fixture.artifact_sha256.as_str(),
        ),
    ];
    for (label, target, abi_major, artifact_path, sha256) in cases {
        fixture.write_descriptor(target, abi_major, artifact_path, sha256);
        let checked = check_file(&fixture.source);
        assert!(
            checked.has_errors(),
            "{label}: check must fail: {:?}",
            checked.diagnostics
        );
        assert!(!checked.internal, "{label}");
        assert!(
            has_code(&checked.diagnostics, "E2024"),
            "{label}: expected E2024: {:?}",
            checked.diagnostics
        );

        let built = build_file(&fixture.source, &executable);
        assert!(
            built.has_errors(),
            "{label}: build must fail: {:?}",
            built.diagnostics
        );
        assert_eq!(built.artifact, None, "{label}");
        assert!(!executable.exists(), "{label}: no artifact may be produced");
    }
    fs::write(&fixture.descriptor_path, valid_descriptor).expect("descriptor restores");
}

#[test]
fn descriptor_symlink_escape_is_rejected_e2024() {
    // YC-01 finding 1: a directory link inside the package pointing
    // outside to a *valid* native.json must still be rejected: the
    // canonical descriptor escapes the canonical package root.
    let fixture = prepare_fixture(
        "descriptor-symlink-escape",
        ProviderKind::C,
        ACCEPTANCE_SOURCE,
    );
    let valid_descriptor = fs::read_to_string(&fixture.descriptor_path).expect("descriptor reads");
    let outside_dir = fixture.root.join("outside-package");
    fs::create_dir_all(&outside_dir).expect("outside dir creates");
    write_text(&outside_dir.join("native.json"), &valid_descriptor);
    let link = fixture.package_dir.join("linked");
    make_dir_link(&outside_dir, &link);
    write_text(
        &fixture.package_dir.join("yom.toml"),
        concat!(
            "schema_version = 1\n",
            "\n",
            "[package]\n",
            "name = \"bytecount\"\n",
            "version = \"0.1.0\"\n",
            "\n",
            "[native]\n",
            "descriptor = \"linked/native.json\"\n",
        ),
    );

    let checked = check_file(&fixture.source);
    assert!(
        checked.has_errors(),
        "symlink-escaped descriptor must fail: {:?}",
        checked.diagnostics
    );
    assert!(
        has_code(&checked.diagnostics, "E2024"),
        "expected E2024: {:?}",
        checked.diagnostics
    );
    assert!(
        checked
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("escapes the package")),
        "expected containment diagnostic: {:?}",
        checked.diagnostics
    );
    let executable = fixture.root.join(&executable_name("program"));
    let built = build_file(&fixture.source, &executable);
    assert!(
        built.has_errors(),
        "build must fail: {:?}",
        built.diagnostics
    );
    assert_eq!(built.artifact, None);
    assert!(!executable.exists(), "no executable may be produced");
}

#[test]
fn non_regular_descriptor_is_rejected_e2024() {
    // YC-01 finding 1: a directory named native.json is rejected via
    // metadata before any read (never blocks, never parses).
    let fixture = prepare_fixture("descriptor-directory", ProviderKind::C, ACCEPTANCE_SOURCE);
    fs::remove_file(&fixture.descriptor_path).expect("descriptor removes");
    fs::create_dir(&fixture.descriptor_path).expect("descriptor dir creates");

    let checked = check_file(&fixture.source);
    assert!(
        checked.has_errors(),
        "non-regular descriptor must fail: {:?}",
        checked.diagnostics
    );
    assert!(
        has_code(&checked.diagnostics, "E2024"),
        "expected E2024: {:?}",
        checked.diagnostics
    );
    assert!(
        checked
            .diagnostics
            .iter()
            .any(|diagnostic| diagnostic.message.contains("not a regular file")),
        "expected regular-file diagnostic: {:?}",
        checked.diagnostics
    );
    let executable = fixture.root.join(&executable_name("program"));
    let built = build_file(&fixture.source, &executable);
    assert!(
        built.has_errors(),
        "build must fail: {:?}",
        built.diagnostics
    );
    assert_eq!(built.artifact, None);
    assert!(!executable.exists(), "no executable may be produced");
}

#[test]
fn contract_purity_rejects_native_call_without_execution() {
    let fixture = prepare_fixture("contract-purity", ProviderKind::C, CONTRACT_SOURCE);
    let checked = check_file(&fixture.source);
    assert!(
        checked.has_errors(),
        "contract call must be rejected: {:?}",
        checked.diagnostics
    );
    assert!(
        has_code(&checked.diagnostics, "E2013") || has_code(&checked.diagnostics, "E2020"),
        "expected contract-purity E2013/E2020: {:?}",
        checked.diagnostics
    );

    // A rejected check never links, so the provider is never executed.
    let executable = fixture.root.join(&executable_name("program"));
    let built = build_file(&fixture.source, &executable);
    assert!(
        built.has_errors(),
        "contract call build must fail: {:?}",
        built.diagnostics
    );
    assert_eq!(built.artifact, None);
    assert!(!executable.exists(), "no executable may be produced");
}

#[test]
fn build_output_aliasing_the_native_artifact_is_refused_e0104() {
    // YC-01 finding 5 (integration half): building onto the native
    // artifact path itself is refused with E0104 and leaves the
    // artifact bytes unchanged.
    let fixture = prepare_fixture("protected-output", ProviderKind::C, ACCEPTANCE_SOURCE);
    let artifact_path = fixture.package_dir.join(
        fixture
            .artifact_relative
            .replace('/', std::path::MAIN_SEPARATOR_STR),
    );
    let artifact_before = fs::read(&artifact_path).expect("artifact reads");
    let outcome = build_file(&fixture.source, &artifact_path);
    assert!(
        outcome.has_errors(),
        "aliased build output must fail: {:?}",
        outcome.diagnostics
    );
    assert_eq!(outcome.artifact, None);
    assert!(
        has_code(&outcome.diagnostics, "E0104"),
        "expected E0104: {:?}",
        outcome.diagnostics
    );
    assert_eq!(
        fs::read(&artifact_path).expect("artifact remains"),
        artifact_before,
        "artifact bytes must be unchanged"
    );
}

#[test]
fn test_file_links_native_package_and_passes() {
    let fixture = prepare_fixture("test-runner", ProviderKind::C, TEST_RUNNER_SOURCE);
    let outcome = test_file(&fixture.source, None);
    assert!(
        !outcome.has_errors(),
        "native test run failed: {:?}",
        outcome.diagnostics
    );
    let report = outcome.report.expect("test report");
    assert_eq!(report.passed, 1);
    assert_eq!(report.failed, 0);
    assert!(report.all_passed());
    assert_eq!(report.tests.len(), 1);
    assert_eq!(report.tests[0].name, "native bytecount counts café bytes");
    assert!(report.tests[0].passed, "{:?}", report.tests[0].message);
    assert_eq!(report.tests[0].message, None);
}
