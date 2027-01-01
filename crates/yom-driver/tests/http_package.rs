//! ADR-035 end-to-end native `http_demo` package test.
//!
//! Builds the independent Rust adapter in `native-lab/http_demo/adapter` with
//! Cargo into a temporary target directory, derives `system_libraries` from
//! Cargo's `native-static-libs` note, packages the resulting static library in
//! a temporary native package, and runs an ordinary Yom application against a
//! loopback HTTP server. Nothing under `native-lab` is modified.

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use sha2::{Digest, Sha256};
use yom_driver::build_file;

static COUNTER: AtomicU64 = AtomicU64::new(0);

const APP_MANIFEST: &str = concat!(
    "schema_version = 1\n",
    "\n",
    "[package]\n",
    "name = \"http_demo_app\"\n",
    "version = \"0.1.0\"\n",
    "entry = \"main.yom\"\n",
    "\n",
    "[dependencies]\n",
    "http_demo = { path = \"../http_demo\" }\n",
);

const HTTP_RESPONSE: &[u8] =
    b"HTTP/1.1 204 No Content\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

const MALFORMED_URL_SOURCE: &str = concat!(
    "import http_demo\n",
    "\n",
    "fn main():\n",
    "    match http_demo.get_status(\"\"):\n",
    "        case Result.Ok(code):\n",
    "            print(code)\n",
    "        case Result.Err(error):\n",
    "            print(\"request failed\")\n",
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
        panic!("http_demo tests support only Windows MSVC and Linux GNU x86_64")
    }
}

/// Names a built executable for spawning in tests: Windows `CreateProcess`
/// requires an `.exe` extension.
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
            "yom-http-package-{label}-{}-{counter}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("temp dir creates");
        Self { path }
    }

    fn path(&self) -> &Path {
        &self.path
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

fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    let mut hex = String::with_capacity(digest.len() * 2);
    for &byte in &*digest {
        hex.push_str(&format!("{byte:02x}"));
    }
    hex
}

/// Mirrors the descriptor's `^[A-Za-z][A-Za-z0-9_]*$` system library rule
/// (ADR-035) so parsed Cargo tokens are filtered and validated before they
/// are written into `native.json`.
fn is_valid_system_library_name(name: &str) -> bool {
    let mut chars = name.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphabetic() => {}
        _ => return false,
    }
    chars.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

/// Parses Cargo's `note: native-static-libs: ...` stderr line into unique
/// library names, stripping a leading `-l` and a trailing `.lib`.
fn parse_native_static_libs(stderr: &str) -> Vec<String> {
    let note = stderr
        .lines()
        .rev()
        .find_map(|line| line.split_once("native-static-libs:").map(|(_, rest)| rest))
        .unwrap_or_else(|| {
            panic!("cargo rustc did not print a `native-static-libs:` note; stderr was:\n{stderr}")
        });
    let mut names: Vec<String> = Vec::new();
    for token in note.split_whitespace() {
        let without_prefix = token.strip_prefix("-l").unwrap_or(token);
        let name = without_prefix
            .strip_suffix(".lib")
            .unwrap_or(without_prefix);
        if !is_valid_system_library_name(name) {
            continue;
        }
        let name = name.to_owned();
        if !names.contains(&name) {
            names.push(name);
        }
    }
    assert!(
        !names.is_empty(),
        "native-static-libs note contained no valid library names; stderr was:\n{stderr}"
    );
    names
}

/// Builds the adapter with `cargo rustc` into `target_dir` and returns the
/// deduplicated system library names from `--print native-static-libs`.
fn build_adapter(repo: &Path, target_dir: &Path) -> Vec<String> {
    let manifest = repo
        .join("native-lab")
        .join("http_demo")
        .join("adapter")
        .join("Cargo.toml");
    assert!(
        manifest.is_file(),
        "http_demo adapter manifest is missing at {}",
        manifest.display()
    );
    let output = Command::new("cargo")
        .arg("rustc")
        .arg("--release")
        .arg("--locked")
        .arg("--manifest-path")
        .arg(&manifest)
        .arg("--target")
        .arg(host_target())
        .arg("--target-dir")
        .arg(target_dir)
        // Inherit the caller's environment, but never let an inherited
        // target directory (or a repository setting) capture this build.
        .env("CARGO_TARGET_DIR", target_dir)
        .arg("--")
        .arg("--print")
        .arg("native-static-libs")
        .output()
        .unwrap_or_else(|error| {
            panic!("cannot run cargo rustc for the http_demo adapter: {error}")
        });
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        output.status.success(),
        "cargo rustc for the http_demo adapter failed with {}\nstdout:\n{stdout}\nstderr:\n{stderr}",
        output.status
    );
    parse_native_static_libs(&stderr)
}

fn artifact_relative() -> &'static str {
    if cfg!(windows) {
        "lib/http_demo.lib"
    } else {
        "lib/libhttp_demo.a"
    }
}

fn built_artifact(target_dir: &Path) -> PathBuf {
    let release = target_dir.join(host_target()).join("release");
    if cfg!(windows) {
        release.join("http_demo.lib")
    } else {
        release.join("libhttp_demo.a")
    }
}

/// Runs `source` through the normal Yom pipeline and executes the built
/// program, asserting exit code 0 and returning stdout.
fn build_and_run(source: &Path, executable: &Path, label: &str) -> String {
    let outcome = build_file(source, executable);
    assert!(
        !outcome.has_errors(),
        "{label}: build failed: {:?}",
        outcome.diagnostics
    );
    assert!(!outcome.internal, "{label}: build must not be internal");
    assert_eq!(outcome.artifact.as_deref(), Some(executable));
    let output = Command::new(executable)
        .output()
        .unwrap_or_else(|error| panic!("{label}: cannot run built program: {error}"));
    assert_eq!(
        output.status.code(),
        Some(0),
        "{label}: program exited with {:?}",
        output.status
    );
    String::from_utf8(output.stdout).expect("program stdout is UTF-8")
}

#[test]
fn http_demo_ureq_package_round_trips_loopback_status() {
    let repo = repo_root();
    // Both directories are removed by Drop, including the Cargo target dir,
    // the temporary native package and the temporary Yom application.
    let target_dir = TempDir::new("target");
    let work_dir = TempDir::new("work");
    let package_dir = work_dir.join("http_demo");
    let app_dir = work_dir.join("http_demo_app");

    fs::create_dir_all(&package_dir).expect("package dir creates");
    fs::create_dir_all(&app_dir).expect("app dir creates");

    let package_manifest = repo
        .join("native-lab")
        .join("http_demo")
        .join("package")
        .join("yom.toml");
    fs::copy(&package_manifest, package_dir.join("yom.toml"))
        .unwrap_or_else(|error| panic!("cannot copy {}: {error}", package_manifest.display()));

    let system_libraries = build_adapter(&repo, target_dir.path());
    let artifact = built_artifact(target_dir.path());
    assert!(
        artifact.is_file(),
        "cargo did not produce the expected static library at {}",
        artifact.display()
    );
    let relative = artifact_relative();
    let destination = package_dir.join(relative.replace('/', std::path::MAIN_SEPARATOR_STR));
    if let Some(parent) = destination.parent() {
        fs::create_dir_all(parent).expect("artifact dir creates");
    }
    fs::copy(&artifact, &destination)
        .unwrap_or_else(|error| panic!("cannot copy {}: {error}", artifact.display()));
    let artifact_bytes = fs::read(&destination).expect("packaged artifact reads");
    let artifact_sha256 = sha256_hex(&artifact_bytes);

    let descriptor = serde_json::json!({
        "schema": 1,
        "package": "http_demo",
        "abi_major": 1,
        "target": host_target(),
        "artifact": {
            "path": relative,
            "sha256": artifact_sha256,
        },
        "exports": {
            "get_status": {
                "symbol": "yom_http_status_v1_count",
                "profile": "borrowed_bytes_to_int_v1",
            },
        },
        "system_libraries": system_libraries,
    });
    write_text(
        &package_dir.join("native.json"),
        &format!(
            "{}\n",
            serde_json::to_string_pretty(&descriptor).expect("descriptor serializes")
        ),
    );

    write_text(&app_dir.join("yom.toml"), APP_MANIFEST);

    let listener = TcpListener::bind("127.0.0.1:0").expect("loopback listener binds");
    let port = listener
        .local_addr()
        .expect("listener has a local address")
        .port();
    assert!(port != 0, "bound port must be nonzero");
    let main_source = format!(
        "import http_demo\n\nfn main():\n    match http_demo.get_status(\"http://127.0.0.1:{port}/\"):\n        case Result.Ok(code):\n            print(code)\n        case Result.Err(error):\n            print(\"request failed\")\n"
    );
    let source = app_dir.join("main.yom");
    write_text(&source, &main_source);
    let executable = work_dir.join(&executable_name("http_demo_app_bin"));

    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("one HTTP connection accepted");
        stream
            .set_read_timeout(Some(Duration::from_secs(30)))
            .expect("read timeout sets");
        let mut request = Vec::new();
        let mut buffer = [0u8; 1024];
        loop {
            let read = stream.read(&mut buffer).expect("request reads");
            if read == 0 {
                break;
            }
            request.extend_from_slice(&buffer[..read]);
            if request.windows(4).any(|window| window == &b"\r\n\r\n"[..]) {
                break;
            }
            if request.len() > 64 * 1024 {
                break;
            }
        }
        assert!(
            request.starts_with(b"GET / HTTP/1."),
            "unexpected request headers: {}",
            String::from_utf8_lossy(&request)
        );
        stream
            .write_all(HTTP_RESPONSE)
            .expect("HTTP response writes");
        stream.flush().expect("HTTP response flushes");
    });

    let stdout = build_and_run(&source, &executable, "loopback 204 request");
    assert_eq!(stdout, "204\n");

    server
        .join()
        .expect("loopback server thread completes after one request");

    // A malformed (empty) URL must be reported as a recoverable provider error
    // without touching the network.
    write_text(&source, MALFORMED_URL_SOURCE);
    let bad_executable = work_dir.join(&executable_name("http_demo_app_bad"));
    let stdout = build_and_run(&source, &bad_executable, "malformed URL request");
    assert_eq!(stdout, "request failed\n");
}
