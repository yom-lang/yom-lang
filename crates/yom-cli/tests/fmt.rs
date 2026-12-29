//! DX.08 `yom fmt` integration tests: in-place formatting, `--check`
//! reporting without writes, and refusal leaving bytes untouched.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::Value;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn yom(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_yom"))
        .args(args)
        .output()
        .expect("failed to execute yom binary")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8(bytes.to_vec()).expect("output is valid UTF-8")
}

fn stdout(output: &Output) -> String {
    text(&output.stdout)
}

fn stderr(output: &Output) -> String {
    text(&output.stderr)
}

fn parse_json(output: &Output) -> Value {
    serde_json::from_str(&stdout(output)).expect("stdout is valid JSON")
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path =
            std::env::temp_dir().join(format!("yom-fmt-{label}-{}-{counter}", std::process::id()));
        fs::create_dir_all(&path).expect("temp dir creates");
        Self { path }
    }

    fn write(&self, name: &str, source: &str) -> PathBuf {
        let path = self.path.join(name);
        fs::write(&path, source).expect("source writes");
        path
    }

    fn path_str(&self, path: &Path) -> String {
        path.to_str().expect("utf8 path").to_owned()
    }

    fn read(&self, path: &Path) -> String {
        fs::read_to_string(path).expect("source reads")
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

const UNFORMATTED: &str = concat!(
    "fn add(a:int,b:int)->int:\n",
    "    return a+b\n",
    "\n",
    "fn main():\n",
    "    print(add(2,3))\n",
);
const FORMATTED: &str = concat!(
    "fn add(a: int, b: int) -> int:\n",
    "    return a + b\n",
    "\n",
    "fn main():\n",
    "    print(add(2, 3))\n",
);

#[test]
fn fmt_formats_in_place_silently_and_idempotently() {
    let temp = TempDir::new("format");
    let source = temp.write("main.yom", UNFORMATTED);
    let path = temp.path_str(&source);

    let output = yom(&["fmt", &path]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "");
    assert_eq!(stderr(&output), "");
    assert_eq!(temp.read(&source), FORMATTED);

    let second = yom(&["fmt", &path]);
    assert_eq!(second.status.code(), Some(0), "{}", stderr(&second));
    assert_eq!(temp.read(&source), FORMATTED);

    let check = yom(&["fmt", "--check", &path]);
    assert_eq!(check.status.code(), Some(0), "{}", stderr(&check));
    assert_eq!(stdout(&check), "");
    assert_eq!(stderr(&check), "");
    assert_eq!(temp.read(&source), FORMATTED);
}

#[test]
fn fmt_check_reports_difference_without_writing() {
    let temp = TempDir::new("check-dirty");
    let source = temp.write("main.yom", UNFORMATTED);
    let path = temp.path_str(&source);

    let output = yom(&["fmt", "--check", &path]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(stdout(&output), "");
    let rendered = stderr(&output);
    assert!(rendered.contains("needs formatting"), "{rendered}");
    assert!(rendered.contains(&path), "{rendered}");
    assert_eq!(temp.read(&source), UNFORMATTED);
}

#[test]
fn fmt_check_json_uses_exit_code_with_empty_diagnostics() {
    let temp = TempDir::new("check-json");
    let source = temp.write("main.yom", UNFORMATTED);
    let path = temp.path_str(&source);

    let dirty = yom(&["fmt", "--check", "--json", &path]);
    assert_eq!(dirty.status.code(), Some(1));
    assert_eq!(stderr(&dirty), "");
    assert_eq!(parse_json(&dirty)["diagnostics"], Value::Array(Vec::new()));
    assert_eq!(temp.read(&source), UNFORMATTED);

    let formatted = yom(&["fmt", "--json", &path]);
    assert_eq!(formatted.status.code(), Some(0), "{}", stdout(&formatted));
    assert_eq!(stderr(&formatted), "");
    assert_eq!(
        parse_json(&formatted)["diagnostics"],
        Value::Array(Vec::new())
    );
    assert_eq!(temp.read(&source), FORMATTED);

    let clean = yom(&["fmt", "--check", "--json", &path]);
    assert_eq!(clean.status.code(), Some(0));
    assert_eq!(stderr(&clean), "");
    assert_eq!(parse_json(&clean)["diagnostics"], Value::Array(Vec::new()));
}

#[test]
fn fmt_invalid_source_leaves_file_unchanged() {
    let temp = TempDir::new("invalid");
    let original = "fn main():\n    print(1) @\n";
    let source = temp.write("main.yom", original);
    let path = temp.path_str(&source);

    let human = yom(&["fmt", &path]);
    assert_eq!(human.status.code(), Some(1));
    assert_eq!(stdout(&human), "");
    assert!(
        stderr(&human).contains("error[E1001]"),
        "{}",
        stderr(&human)
    );
    assert_eq!(temp.read(&source), original);

    let json = yom(&["fmt", "--json", &path]);
    assert_eq!(json.status.code(), Some(1));
    assert_eq!(stderr(&json), "");
    assert_eq!(parse_json(&json)["diagnostics"][0]["code"], "E1001");
    assert_eq!(temp.read(&source), original);
}

#[test]
fn fmt_preserves_crlf_comments_blank_lines_and_contracts() {
    let temp = TempDir::new("crlf");
    let input = concat!(
        "# Withdraw demo\r\n",
        "\r\n",
        "fn withdraw(balance:int,amount:int)->int:\r\n",
        "    requires amount>0 # checked\r\n",
        "    ensures result==balance-amount\r\n",
        "    return balance-amount\r\n",
    );
    let expected = concat!(
        "# Withdraw demo\r\n",
        "\r\n",
        "fn withdraw(balance: int, amount: int) -> int:\r\n",
        "    requires amount > 0 # checked\r\n",
        "    ensures result == balance - amount\r\n",
        "    return balance - amount\r\n",
    );
    let source = temp.write("main.yom", input);
    let path = temp.path_str(&source);

    let output = yom(&["fmt", &path]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(temp.read(&source), expected);
}

#[test]
fn fmt_missing_file_is_e0100() {
    let missing = "definitely-missing-yom-fmt-source.yom";
    let human = yom(&["fmt", missing]);
    assert_eq!(human.status.code(), Some(1));
    assert_eq!(stdout(&human), "");
    assert!(
        stderr(&human).contains("error[E0100]"),
        "{}",
        stderr(&human)
    );

    let json = yom(&["fmt", "--json", missing]);
    assert_eq!(json.status.code(), Some(1));
    assert_eq!(stderr(&json), "");
    assert_eq!(parse_json(&json)["diagnostics"][0]["code"], "E0100");
}

#[test]
fn fmt_formats_syntactically_valid_source_with_undefined_name() {
    let temp = TempDir::new("syntax-only");
    let source = temp.write("main.yom", "fn main():\n    print(missing+1)\n");
    let path = temp.path_str(&source);

    let output = yom(&["fmt", &path]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(temp.read(&source), "fn main():\n    print(missing + 1)\n");
}

#[test]
fn fmt_extra_argument_is_a_usage_error() {
    let output = yom(&["fmt", "one.yom", "two.yom"]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(stdout(&output), "");
    assert!(
        stderr(&output).contains("error[E0002]"),
        "{}",
        stderr(&output)
    );
    assert!(
        stderr(&output).contains("unexpected argument `two.yom`"),
        "{}",
        stderr(&output)
    );
}
