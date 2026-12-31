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

const NAME_REASON_FRAGMENTS: &[&str] = &[
    "invalid name shape",
    "Yom keyword",
    "reserved prefix",
    "reserved typedef",
    "C provider keyword",
    "Rust provider keyword",
];

struct NamesCorpus {
    yom_keywords: Vec<String>,
    accepted: Vec<String>,
    rejected: Vec<(String, String)>,
}

fn load_names_corpus() -> NamesCorpus {
    let path = repo_root()
        .join("native-lab")
        .join("sdk")
        .join("yni")
        .join("names.json");
    let text = fs::read_to_string(&path)
        .unwrap_or_else(|error| panic!("names corpus reads ({}): {error}", path.display()));
    let value: serde_json::Value = serde_json::from_str(&text).expect("shared names corpus parses");
    let string_list = |field: &str| -> Vec<String> {
        value[field]
            .as_array()
            .unwrap_or_else(|| panic!("names corpus field `{field}` is an array"))
            .iter()
            .map(|item| {
                item.as_str()
                    .unwrap_or_else(|| panic!("names corpus field `{field}` holds strings"))
                    .to_owned()
            })
            .collect()
    };
    let rejected = value["rejected"]
        .as_array()
        .expect("names corpus rejected list")
        .iter()
        .map(|entry| {
            (
                entry["name"]
                    .as_str()
                    .expect("corpus rejected name is a string")
                    .to_owned(),
                entry["reason"]
                    .as_str()
                    .expect("corpus rejected reason is a string")
                    .to_owned(),
            )
        })
        .collect();
    NamesCorpus {
        yom_keywords: string_list("yom_keywords"),
        accepted: string_list("accepted"),
        rejected,
    }
}

fn assert_name_rejection(message: &str, name: &str, reason: &str, context: &str) {
    assert!(message.contains(reason), "{context} {name:?}: {message}");
    for fragment in NAME_REASON_FRAGMENTS {
        if *fragment != reason {
            assert!(!message.contains(fragment), "{context} {name:?}: {message}");
        }
    }
    if reason == "Yom keyword" {
        assert!(
            message.contains(&format!("Yom keyword `{name}`")),
            "{context} {name:?}: {message}"
        );
        for fragment in [
            "is not a callable Yom name",
            "renamed",
            "regenerated",
            "no alias",
        ] {
            assert!(message.contains(fragment), "{context} {name:?}: {message}");
        }
    }
}

fn e2024_diagnostic(
    diagnostics: &[yom_diagnostics::Diagnostic],
    context: &str,
) -> yom_diagnostics::Diagnostic {
    diagnostics
        .iter()
        .find(|diagnostic| diagnostic.code.as_str() == "E2024")
        .unwrap_or_else(|| panic!("{context}: expected E2024: {diagnostics:?}"))
        .clone()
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
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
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
fn typed_native_calls_share_the_same_program_and_abi() {
    let c = r#"#include <stdint.h>
int32_t yni_bytecount_v1_offset(const uint8_t *p, uint64_t n, int64_t x, int64_t *out) {
    if (!p || n != 5 || x != -7) return 1;
    *out = (int64_t)n + x; return 0;
}
int32_t yni_bytecount_v1_mix(int64_t a, const uint8_t *p, uint64_t n, int64_t b,
                              const uint8_t *q, uint64_t m, int64_t *out) {
    if (!p || !q || a != 3 || b != 4 || n != 5 || m != 2) return 1;
    *out = 34; return 0;
}
int32_t yni_bytecount_v1_status(int64_t x, int64_t *out) { return (int32_t)x; }
int32_t yom_bytecount_v1_count(const uint8_t *p, uint64_t n, uint64_t *out) {
    if (n) return 2;
    *out = UINT64_MAX; return 0;
}"#;
    let rust = r#"
#[no_mangle]
pub extern "C" fn yni_bytecount_v1_offset(_: *const u8, n:u64, x:i64, out:&mut i64)->i32 {
    if n!=5 || x != -7 {return 1}
    *out=n as i64+x; 0
}
#[no_mangle]
pub extern "C" fn yni_bytecount_v1_mix(a:i64,_:*const u8,n:u64,b:i64,_:*const u8,m:u64,out:&mut i64)->i32 {
    if (a,n,b,m)!=(3,5,4,2) {return 1}
    *out=a*10+b; 0
}
#[no_mangle]
pub extern "C" fn yni_bytecount_v1_status(x:i64,_:&mut i64)->i32 {x as i32}
"#;
    let program = |calls: &[&str]| {
        let mut text = String::from("import bytecount\n\nfn main():\n    let text = \"café\"\n");
        for call in calls {
            text.push_str(&format!("    match bytecount.{call}:\n        case Result.Ok(n):\n            print(n)\n        case Result.Err(error):\n            print(error)\n"));
        }
        text
    };
    for is_rust in [false, true] {
        let root = TempDir::new("typed");
        let package_dir = root.join("bytecount");
        let source = root.join("app/main.yom");
        write_text(&root.join("app/yom.toml"), APP_MANIFEST);
        write_text(&package_dir.join("yom.toml"), NATIVE_MANIFEST);
        write_text(
            &source,
            &program(&[
                "offset(text, -7)",
                "mix(3, text, 4, \"hi\")",
                "status(1)",
                "status(2)",
                "status(9)",
            ]),
        );
        let artifact_relative = rust_artifact_relative();
        let archive = package_dir.join(artifact_relative);
        fs::create_dir_all(package_dir.join("lib")).unwrap();
        if is_rust {
            let src = root.join("typed.rs");
            write_text(&src, rust);
            compile_rust_provider(&src, &archive, "Rust typed provider");
        } else {
            let src = root.join("typed.c");
            let obj = root.join(if cfg!(windows) {
                "typed.obj"
            } else {
                "typed.o"
            });
            write_text(&src, c);
            compile_c_provider(&src, &root.path, &obj, "C typed provider");
            if cfg!(windows) {
                run_checked(
                    "lib",
                    &[
                        "/nologo".into(),
                        format!("/OUT:{}", archive.display()).into(),
                        obj.into_os_string(),
                    ],
                    "C archive",
                );
            } else {
                run_checked(
                    "ar",
                    &[
                        "rcs".into(),
                        archive.clone().into_os_string(),
                        obj.into_os_string(),
                    ],
                    "C archive",
                );
            }
        }
        let fixture = Fixture {
            root,
            source,
            descriptor_path: package_dir.join("native.json"),
            package_dir,
            artifact_relative,
            artifact_sha256: sha256_hex(&fs::read(archive).unwrap()),
        };
        let mut descriptor = serde_json::json!({
            "package":"bytecount","schema":2,"abi_major":1,"target":host_target(),
            "artifact":{"path":artifact_relative,"sha256":fixture.artifact_sha256},
            "exports":{
                "offset":{"symbol":"yni_bytecount_v1_offset","profile":["string","int"]},
                "mix":{"symbol":"yni_bytecount_v1_mix","profile":["int","string","int","string"]},
                "status":{"symbol":"yni_bytecount_v1_status","profile":["int"]}
            }
        });
        if is_rust && cfg!(windows) {
            // The Rust staticlib pulls in std's Windows imports (ADR-035).
            descriptor["system_libraries"] =
                serde_json::json!(["synchronization", "ws2_32", "ntdll", "userenv"]);
        }
        write_text(&fixture.descriptor_path, &descriptor.to_string());
        assert_eq!(
            build_and_run(&fixture, "typed").lines().collect::<Vec<_>>(),
            ["-2", "34", "1", "2", "3"]
        );
        if is_rust {
            continue;
        }
        for call in ["offset(text)", "offset(text, text)"] {
            write_text(&fixture.source, &program(&[call]));
            let outcome = check_file(&fixture.source);
            assert!(outcome.has_errors() && !outcome.internal);
        }
        write_text(&fixture.source, &program(&["offset(text, -7)"]));
        for value in [
            "[]",
            "[\"bool\"]",
            "[\"int\",\"int\",\"int\",\"int\",\"int\"]",
            "\"borrowed_bytes_to_int_v1\"",
        ] {
            let mut bad = descriptor.clone();
            bad["exports"]["offset"]["profile"] = serde_json::from_str(value).unwrap();
            write_text(&fixture.descriptor_path, &bad.to_string());
            assert!(has_code(&check_file(&fixture.source).diagnostics, "E2024"));
        }
        write_text(
            &fixture.descriptor_path,
            &descriptor
                .to_string()
                .replace("yni_bytecount_v1_offset", "yni_other_v1_offset"),
        );
        assert!(has_code(&check_file(&fixture.source).diagnostics, "E2024"));
        fixture.write_descriptor(
            host_target(),
            1,
            artifact_relative,
            &fixture.artifact_sha256,
        );
        write_text(&fixture.source, &program(&["count(\"\")", "count(text)"]));
        assert_eq!(
            build_and_run(&fixture, "legacy")
                .lines()
                .collect::<Vec<_>>(),
            ["2", "3"]
        );
    }
}

#[test]
fn duplicate_symbols_rejected_before_check_or_link() {
    let fixture = prepare_fixture("collision", ProviderKind::C, ACCEPTANCE_SOURCE);
    let original = fs::read_to_string(&fixture.descriptor_path).unwrap();
    let mut duplicate: serde_json::Value = serde_json::from_str(&original).unwrap();
    duplicate["exports"]["alias"] = duplicate["exports"]["count"].clone();
    write_text(&fixture.descriptor_path, &duplicate.to_string());
    let reject = || {
        let output = fixture.root.join("collision.exe");
        for diagnostics in [
            check_file(&fixture.source).diagnostics,
            build_file(&fixture.source, &output).diagnostics,
        ] {
            assert!(
                has_code(&diagnostics, "E2024")
                    && diagnostics
                        .iter()
                        .any(|d| d.message.contains("duplicate native symbol")),
                "{diagnostics:?}"
            );
        }
        assert!(!output.exists());
    };
    reject();
    write_text(&fixture.descriptor_path, &original);
    let other = fixture.root.join("other");
    write_text(
        &other.join("yom.toml"),
        &NATIVE_MANIFEST.replace("bytecount", "other"),
    );
    write_text(
        &other.join("native.json"),
        &original.replace("\"bytecount\"", "\"other\""),
    );
    fs::create_dir_all(other.join("lib")).unwrap();
    fs::copy(
        fixture.package_dir.join(fixture.artifact_relative),
        other.join(fixture.artifact_relative),
    )
    .unwrap();
    write_text(
        &fixture.source.with_file_name("yom.toml"),
        &format!("{APP_MANIFEST}other = {{ path = \"../other\" }}\n"),
    );
    write_text(
        &fixture.source,
        &format!("import other\n{ACCEPTANCE_SOURCE}"),
    );
    reject();
}

#[test]
fn functions_only_relay_and_native_leaf_run_together() {
    let source = concat!(
        "import relay\nimport bytecount\n\n",
        include_str!("support/exercise.yom"),
        "\n",
        r#"fn main():
    let n: Result[int, int] = Result.Ok(-7)
    match relay.number(n):
        case Result.Ok(value):
            print(value)
        case Result.Err(code):
            assert false
    match bytecount.count("café"):
        case Result.Ok(value):
            print(value)
        case Result.Err(code):
            assert false
    let base = live_allocations()
    exercise()
    print(live_allocations() - base)
"#,
    );
    let fixture = prepare_fixture("mixed-relay", ProviderKind::C, source);
    write_text(
        &fixture.source.with_file_name("yom.toml"),
        &format!("{APP_MANIFEST}relay = {{ path = \"../relay\" }}\n"),
    );
    write_text(
        &fixture.root.join("relay/yom.toml"),
        "schema_version = 1\n\n[package]\nname = \"relay\"\nversion = \"0.1.0\"\nentry = \"src/lib.yom\"\n",
    );
    write_text(
        &fixture.root.join("relay/src/lib.yom"),
        include_str!("support/relay.yom"),
    );
    let check = check_file(&fixture.source);
    assert!(!check.internal);
    assert!(check.diagnostics.is_empty(), "{:?}", check.diagnostics);
    assert_eq!(build_and_run(&fixture, "mixed-relay"), "-7\n5\n0\n");
}

const MIXED_POINT_ARITHMETIC_SOURCE: &str = concat!(
    "pub struct Point:\n",
    "    x: int\n",
    "    y: int\n\n",
    "pub trait Shape:\n",
    "    fn area(self) -> int\n",
    "        ensures result >= 0\n\n",
    "impl Shape for Point:\n",
    "    fn area(self) -> int:\n",
    "        return self.x * self.y\n\n",
    "pub fn measure[T: Shape](item: T) -> int:\n",
    "    return item.area()\n",
);

#[derive(Clone, Copy, PartialEq, Eq)]
enum MixedPointVariant {
    Direct,
    Generic,
    NonEntryNative,
}

fn prepare_mixed_point_fixture(label: &str, variant: MixedPointVariant) -> Fixture {
    let (imports, area_print, count_call) = match variant {
        MixedPointVariant::Direct => (
            "import arithmetic\nimport relay\nimport bytecount\n\n",
            "print(p.area())",
            "bytecount.count(\"café\")",
        ),
        MixedPointVariant::Generic => (
            "import arithmetic\nimport relay\nimport bytecount\n\n",
            "print(arithmetic.measure(p))",
            "bytecount.count(\"café\")",
        ),
        MixedPointVariant::NonEntryNative => (
            "import arithmetic\nimport relay\n\n",
            "print(p.area())",
            "arithmetic.count(\"café\")",
        ),
    };
    let mut source = String::new();
    source.push_str(imports);
    source.push_str(include_str!("support/exercise.yom"));
    source.push_str("\nfn main():\n");
    source.push_str("    let p: arithmetic.Point = arithmetic.Point { x: 2, y: 3 }\n");
    source.push_str("    ");
    source.push_str(area_print);
    source.push('\n');
    source.push_str("    let n: Result[int, int] = Result.Ok(-7)\n");
    source.push_str(
        "    match relay.number(n):\n        case Result.Ok(value):\n            print(value)\n",
    );
    source.push_str("        case Result.Err(code):\n            assert false\n");
    source.push_str("    match ");
    source.push_str(count_call);
    source.push_str(":\n        case Result.Ok(value):\n            print(value)\n");
    source.push_str("        case Result.Err(code):\n            assert false\n");
    source.push_str("    let base = live_allocations()\n");
    source.push_str("    exercise()\n    print(live_allocations() - base)\n");
    let fixture = prepare_fixture(label, ProviderKind::C, &source);
    let app_manifest = if variant == MixedPointVariant::NonEntryNative {
        String::from(concat!(
            "schema_version = 1\n",
            "\n",
            "[package]\n",
            "name = \"bytecount_app\"\n",
            "version = \"0.1.0\"\n",
            "entry = \"main.yom\"\n",
            "\n",
            "[dependencies]\n",
            "arithmetic = { path = \"../arithmetic\" }\n",
            "relay = { path = \"../relay\" }\n",
        ))
    } else {
        format!(
            "{APP_MANIFEST}arithmetic = {{ path = \"../arithmetic\" }}\nrelay = {{ path = \"../relay\" }}\n"
        )
    };
    write_text(&fixture.source.with_file_name("yom.toml"), &app_manifest);
    write_text(
        &fixture.root.join("relay/yom.toml"),
        "schema_version = 1\n\n[package]\nname = \"relay\"\nversion = \"0.1.0\"\nentry = \"src/lib.yom\"\n",
    );
    write_text(
        &fixture.root.join("relay/src/lib.yom"),
        include_str!("support/relay.yom"),
    );
    let arithmetic_manifest = if variant == MixedPointVariant::NonEntryNative {
        concat!(
            "schema_version = 1\n\n[package]\nname = \"arithmetic\"\nversion = \"0.1.0\"\nentry = \"src/lib.yom\"\n\n[dependencies]\n",
            "bytecount = { path = \"../bytecount\" }\n",
        )
    } else {
        "schema_version = 1\n\n[package]\nname = \"arithmetic\"\nversion = \"0.1.0\"\nentry = \"src/lib.yom\"\n"
    };
    write_text(
        &fixture.root.join("arithmetic/yom.toml"),
        arithmetic_manifest,
    );
    let arithmetic_source = if variant == MixedPointVariant::NonEntryNative {
        format!(
            "import bytecount\n\n{MIXED_POINT_ARITHMETIC_SOURCE}\npub fn count(input: string) -> Result[int, int]:\n    return bytecount.count(input)\n"
        )
    } else {
        MIXED_POINT_ARITHMETIC_SOURCE.to_owned()
    };
    write_text(
        &fixture.root.join("arithmetic/src/lib.yom"),
        &arithmetic_source,
    );
    fixture
}

#[test]
fn mixed_point_direct_relay_and_native_leaf_run_together() {
    let fixture = prepare_mixed_point_fixture("mixed-point-direct", MixedPointVariant::Direct);
    let check = check_file(&fixture.source);
    assert!(!check.internal);
    assert!(check.diagnostics.is_empty(), "{:?}", check.diagnostics);
    assert_eq!(
        build_and_run(&fixture, "mixed-point-direct"),
        "6\n-7\n5\n0\n"
    );
}

#[test]
fn mixed_point_generic_relay_and_native_leaf_run_together() {
    let fixture = prepare_mixed_point_fixture("mixed-point-generic", MixedPointVariant::Generic);
    let check = check_file(&fixture.source);
    assert!(!check.internal);
    assert!(check.diagnostics.is_empty(), "{:?}", check.diagnostics);
    assert_eq!(
        build_and_run(&fixture, "mixed-point-generic"),
        "6\n-7\n5\n0\n"
    );
}

#[test]
fn mixed_point_direct_relay_and_non_entry_native_leaf_run_together() {
    let fixture = prepare_mixed_point_fixture(
        "mixed-point-non-entry-native",
        MixedPointVariant::NonEntryNative,
    );
    let check = check_file(&fixture.source);
    assert!(!check.internal);
    assert!(check.diagnostics.is_empty(), "{:?}", check.diagnostics);
    assert_eq!(
        build_and_run(&fixture, "mixed-point-non-entry-native"),
        "6\n-7\n5\n0\n"
    );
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
fn names_corpus_lexes_with_the_integrated_keyword_table() {
    let corpus = load_names_corpus();
    assert_eq!(corpus.yom_keywords.len(), 31);
    let mut seen = std::collections::HashSet::new();
    for keyword in &corpus.yom_keywords {
        assert!(
            seen.insert(keyword.as_str()),
            "duplicate corpus keyword {keyword:?}"
        );
        let found = yom_lexer::Keyword::lookup(keyword)
            .unwrap_or_else(|| panic!("lexer parity: {keyword:?} must be a Yom keyword"));
        assert_eq!(found.as_str(), keyword.as_str());
    }
    for name in &corpus.accepted {
        assert!(
            yom_lexer::Keyword::lookup(name).is_none(),
            "accepted name {name:?} must not lex as a Yom keyword"
        );
    }
    let rejected_yom: Vec<&str> = corpus
        .rejected
        .iter()
        .filter(|(_, reason)| reason.as_str() == "Yom keyword")
        .map(|(name, _)| name.as_str())
        .collect();
    let expected_yom: Vec<&str> = corpus.yom_keywords.iter().map(String::as_str).collect();
    assert_eq!(rejected_yom, expected_yom);
}

#[test]
fn callable_ok_export_calls_real_string_byte_length_provider() {
    let root = TempDir::new("callable-ok");
    let package_dir = root.join("bytecount");
    let source = root.join("bytecount-app/main.yom");
    let source_text = concat!(
        "import bytecount\n",
        "\n",
        "fn main():\n",
        "    match bytecount.ok(\"café\"):\n",
        "        case Result.Ok(n):\n",
        "            print(n)\n",
        "        case Result.Err(error):\n",
        "            print(error)\n",
    );
    assert_eq!(source_text.matches("bytecount.ok").count(), 1);
    write_text(&root.join("bytecount-app/yom.toml"), APP_MANIFEST);
    write_text(&package_dir.join("yom.toml"), NATIVE_MANIFEST);
    write_text(&source, source_text);
    let provider_source = root.join("ok_provider.c");
    write_text(
        &provider_source,
        concat!(
            "#include <stdint.h>\n",
            "\n",
            "int32_t yni_bytecount_v1_ok(const uint8_t *data, uint64_t len,\n",
            "                              int64_t *out)\n",
            "{\n",
            "    if (!data && len) return 1;\n",
            "    *out = (int64_t)len;\n",
            "    return 0;\n",
            "}\n",
        ),
    );
    let artifact_relative = c_artifact_relative();
    let artifact_path = package_dir.join(artifact_relative);
    if let Some(parent) = artifact_path.parent() {
        fs::create_dir_all(parent).expect("artifact dir creates");
    }
    compile_c_provider(
        &provider_source,
        &root.path,
        &artifact_path,
        "compile callable ok provider",
    );
    let descriptor = serde_json::json!({
        "package": "bytecount",
        "schema": 2,
        "abi_major": 1,
        "target": host_target(),
        "artifact": {
            "path": artifact_relative,
            "sha256": sha256_hex(&fs::read(&artifact_path).expect("artifact reads")),
        },
        "exports": {
            "ok": {"symbol": "yni_bytecount_v1_ok", "profile": ["string"]},
        },
    });
    write_text(&package_dir.join("native.json"), &descriptor.to_string());
    let executable = root.join(&executable_name("program"));
    let outcome = build_file(&source, &executable);
    assert!(
        !outcome.has_errors(),
        "callable ok build failed: {:?}",
        outcome.diagnostics
    );
    assert!(!outcome.internal);
    assert!(outcome.diagnostics.is_empty(), "{:?}", outcome.diagnostics);
    assert_eq!(outcome.artifact.as_deref(), Some(executable.as_path()));
    let output = Command::new(&executable)
        .output()
        .expect("callable ok program runs");
    assert_eq!(output.status.code(), Some(0), "{:?}", output.status);
    assert_eq!(output.stdout, b"5\n".to_vec());
    assert!(output.stderr.is_empty(), "{:?}", output.stderr);
}

#[test]
fn descriptor_rejects_noncallable_corpus_names_for_both_roles() {
    let corpus = load_names_corpus();
    let fixture = prepare_fixture("callable-names", ProviderKind::C, ACCEPTANCE_SOURCE);
    let descriptor_for = |package: &str, export_name: &str| {
        let mut descriptor = serde_json::json!({
            "package": package,
            "schema": 2,
            "abi_major": 1,
            "target": host_target(),
            "artifact": {
                "path": fixture.artifact_relative,
                "sha256": fixture.artifact_sha256,
            },
            "exports": {},
        });
        let symbol = format!("yni_{package}_v1_{export_name}");
        descriptor["exports"]
            .as_object_mut()
            .expect("exports object")
            .insert(
                export_name.to_owned(),
                serde_json::json!({"symbol": symbol, "profile": ["string"]}),
            );
        descriptor.to_string()
    };

    for name in &corpus.accepted {
        write_text(&fixture.descriptor_path, &descriptor_for("bytecount", name));
        write_text(
            &fixture.source,
            &format!(
                "import bytecount\n\nfn main():\n    match bytecount.{name}(\"x\"):\n        case Result.Ok(n):\n            print(n)\n        case Result.Err(error):\n            print(error)\n"
            ),
        );
        let checked = check_file(&fixture.source);
        assert!(
            !checked.has_errors() && !checked.internal,
            "accepted export {name:?}: {:?}",
            checked.diagnostics
        );
        assert!(
            checked.diagnostics.is_empty(),
            "accepted export {name:?}: {:?}",
            checked.diagnostics
        );
    }
    write_text(&fixture.source, ACCEPTANCE_SOURCE);

    for (name, reason) in &corpus.rejected {
        write_text(&fixture.descriptor_path, &descriptor_for("bytecount", name));
        let checked = check_file(&fixture.source);
        assert!(
            !checked.internal,
            "export {name:?}: {:?}",
            checked.diagnostics
        );
        let diagnostic = e2024_diagnostic(&checked.diagnostics, "descriptor export");
        assert!(
            diagnostic.message.contains(&format!("exports.{name}")),
            "export {name:?}: {}",
            diagnostic.message
        );
        assert_name_rejection(&diagnostic.message, name, reason, "export");
    }

    // Package names share the export policy. The manifest keeps the
    // importable name `bytecount`; policy is checked before manifest
    // equality, and unimportable package names are additionally
    // covered directly at the validator in native.rs unit tests.
    for (name, reason) in &corpus.rejected {
        write_text(&fixture.descriptor_path, &descriptor_for(name, "ok"));
        let checked = check_file(&fixture.source);
        assert!(
            !checked.internal,
            "package {name:?}: {:?}",
            checked.diagnostics
        );
        let diagnostic = e2024_diagnostic(&checked.diagnostics, "descriptor package");
        assert!(
            diagnostic.message.contains("package"),
            "package {name:?}: {}",
            diagnostic.message
        );
        if !name.is_empty() {
            assert!(
                diagnostic.message.contains(name.as_str()),
                "package {name:?}: {}",
                diagnostic.message
            );
        }
        assert_name_rejection(&diagnostic.message, name, reason, "package");
    }

    let descriptor_with_exports = |exports_object: &str| {
        format!(
            "{{\"package\":{},\"schema\":2,\"abi_major\":1,\"target\":{},\
             \"artifact\":{{\"path\":{},\"sha256\":{}}},\
             \"exports\":{}}}",
            serde_json::to_string("bytecount").expect("package quotes"),
            serde_json::to_string(host_target()).expect("target quotes"),
            serde_json::to_string(fixture.artifact_relative).expect("path quotes"),
            serde_json::to_string(&fixture.artifact_sha256).expect("sha quotes"),
            exports_object,
        )
    };
    let bad_exports = [
        "{\"test\":{\"symbol\":\"yni_bytecount_v1_test\",\"profile\":[\"int\"]},\
         \"requires\":{\"symbol\":\"yni_bytecount_v1_requires\",\"profile\":[\"int\"]},\
         \"ok\":{\"symbol\":\"yni_bytecount_v1_ok\",\"profile\":[\"int\"]}}",
        "{\"ok\":{\"profile\":[\"int\"],\"symbol\":\"yni_bytecount_v1_ok\"},\
         \"requires\":{\"profile\":[\"int\"],\"symbol\":\"yni_bytecount_v1_requires\"},\
         \"test\":{\"profile\":[\"int\"],\"symbol\":\"yni_bytecount_v1_test\"}}",
    ];
    let mut first_errors = Vec::new();
    for exports_object in bad_exports {
        write_text(
            &fixture.descriptor_path,
            &descriptor_with_exports(exports_object),
        );
        let checked = check_file(&fixture.source);
        let diagnostic = e2024_diagnostic(&checked.diagnostics, "reversed exports");
        first_errors.push(diagnostic.message.clone());
    }
    assert_eq!(first_errors.len(), 2);
    assert_eq!(first_errors[0], first_errors[1]);
    assert!(
        first_errors[0].contains("exports.requires"),
        "{}",
        first_errors[0]
    );
    assert!(
        !first_errors[0].contains("exports.test"),
        "{}",
        first_errors[0]
    );
    assert_name_rejection(
        &first_errors[0],
        "requires",
        "Yom keyword",
        "reversed export",
    );

    write_text(
        &fixture.descriptor_path,
        &descriptor_with_exports(bad_exports[0]),
    );
    let checked = check_file(&fixture.source);
    let diagnostic = e2024_diagnostic(&checked.diagnostics, "descriptor export");
    let span = diagnostic.span.expect("E2024 carries the import span");
    assert_eq!(span.start(), 0, "{diagnostic:?}");
    assert!(span.end() <= "import bytecount\n".len(), "{diagnostic:?}");
    let executable = fixture.root.join(&executable_name("program"));
    let built = build_file(&fixture.source, &executable);
    assert!(built.has_errors(), "{:?}", built.diagnostics);
    assert!(!built.internal, "{:?}", built.diagnostics);
    assert!(
        has_code(&built.diagnostics, "E2024"),
        "{:?}",
        built.diagnostics
    );
    assert_eq!(built.artifact, None);
    assert!(!executable.exists(), "no artifact may be produced");

    let duplicate_exports = "{\"requires\":{\"symbol\":\"yni_bytecount_v1_requires\",\
        \"profile\":[\"int\"]},\
        \"requires\":{\"symbol\":\"yni_bytecount_v1_requires\",\"profile\":[\"int\"]}}";
    write_text(
        &fixture.descriptor_path,
        &descriptor_with_exports(duplicate_exports),
    );
    let checked = check_file(&fixture.source);
    let diagnostic = e2024_diagnostic(&checked.diagnostics, "duplicate export");
    assert!(
        diagnostic.message.contains("duplicate key `requires`"),
        "{}",
        diagnostic.message
    );

    let wrong_symbol =
        descriptor_for("bytecount", "ok").replace("yni_bytecount_v1_ok", "yni_bytecount_v2_ok");
    write_text(&fixture.descriptor_path, &wrong_symbol);
    let checked = check_file(&fixture.source);
    let diagnostic = e2024_diagnostic(&checked.diagnostics, "wrong symbol");
    assert!(
        diagnostic.message.contains("exports.ok.symbol"),
        "{}",
        diagnostic.message
    );
    assert!(
        diagnostic.message.contains("yni_bytecount_v1_ok"),
        "{}",
        diagnostic.message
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
