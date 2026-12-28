//! `yom new` project scaffolding: argument handling, starter files,
//! bundled-docs references in the generated `AGENTS.md`/`README.md`, and
//! refusal to overwrite existing paths.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn yom(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_yom"))
        .args(args)
        .output()
        .expect("failed to execute yom binary")
}

fn yom_in(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_yom"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("failed to execute yom binary")
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).expect("output is valid UTF-8")
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).expect("output is valid UTF-8")
}

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let counter = COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "yom-cli-new-{label}-{}-{counter}",
            std::process::id()
        ));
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

fn docs_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates dir")
        .parent()
        .expect("repo root")
        .join("docs")
}

#[test]
fn new_requires_one_directory_and_documents_its_usage() {
    let missing = yom(&["new"]);
    assert_eq!(missing.status.code(), Some(2));
    assert_eq!(stdout(&missing), "");
    assert!(stderr(&missing).contains("error[E0002]"));
    assert!(stderr(&missing).contains("missing directory for command `new`"));

    let missing_json = yom(&["new", "--json"]);
    assert_eq!(missing_json.status.code(), Some(2));
    assert_eq!(stderr(&missing_json), "");
    let parsed: serde_json::Value =
        serde_json::from_str(&stdout(&missing_json)).expect("stdout is valid JSON");
    assert_eq!(parsed["diagnostics"][0]["code"], "E0002");
    assert_eq!(parsed["diagnostics"][0]["span"], serde_json::Value::Null);

    let extra = yom(&["new", "one", "two"]);
    assert_eq!(extra.status.code(), Some(2));
    assert_eq!(stdout(&extra), "");
    assert!(stderr(&extra).contains("error[E0002]"));
    assert!(stderr(&extra).contains("unexpected argument `two` for command `new`"));

    let help = yom(&["help", "new"]);
    assert_eq!(help.status.code(), Some(0));
    assert_eq!(stderr(&help), "");
    assert!(stdout(&help).contains("Usage: yom new [OPTIONS] <DIRECTORY>"));
    assert!(!stdout(&help).contains("not implemented"));
}

#[test]
fn new_creates_starter_project_and_agent_guide_with_docs_reference() {
    let temp = TempDir::new("starter");
    let created = yom_in(temp.path(), &["new", "my_project"]);
    assert_eq!(
        created.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&created)
    );
    assert_eq!(stdout(&created), "created my_project\n");
    assert_eq!(stderr(&created), "");

    let project = temp.join("my_project");
    let main = project.join("src").join("main.yom");
    let agents = project.join("AGENTS.md");
    let readme = project.join("README.md");
    assert!(main.is_file());
    assert!(agents.is_file());
    assert!(readme.is_file());
    assert_eq!(
        fs::read_dir(&project)
            .expect("project entries")
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect::<Vec<_>>()
            .len(),
        3,
        "starter project has src, AGENTS.md and README.md"
    );

    let docs = docs_dir();
    assert!(docs.join("AI_AGENTS.md").is_file());
    let agents_text = fs::read_to_string(&agents).expect("AGENTS.md");
    let readme_text = fs::read_to_string(&readme).expect("README.md");
    for text in [&agents_text, &readme_text] {
        assert!(text.contains(&docs.display().to_string()), "{text}");
        assert!(text.contains("AI_AGENTS.md"), "{text}");
        assert!(text.contains("STDLIB.md"), "{text}");
        assert!(!text.contains("__DOCS_SECTION__"), "{text}");
        assert!(!text.contains("__PROJECT_NAME__"), "{text}");
    }
    assert!(readme_text.starts_with("# my_project"));
    assert!(agents_text.contains("yom check src/main.yom"));
    assert!(agents_text.contains("ownership") || agents_text.contains("Ownership"));
    assert!(agents_text.contains("Result"));
    assert!(readme_text.contains("AGENTS.md"));

    let check = yom_in(&project, &["check", "src/main.yom"]);
    assert_eq!(check.status.code(), Some(0), "{}", stderr(&check));
    assert_eq!(stdout(&check), "");
    assert_eq!(stderr(&check), "");

    let test = yom_in(&project, &["test", "src/main.yom"]);
    assert_eq!(test.status.code(), Some(0), "{}", stderr(&test));
    assert!(stdout(&test).contains("addition"));
    assert!(stdout(&test).contains("1 passed"));
    assert_eq!(stderr(&test), "");

    let run = yom_in(&project, &["run", "src/main.yom"]);
    assert_eq!(run.status.code(), Some(0), "{}", stderr(&run));
    assert_eq!(stdout(&run), "Hello from Yom! 5\n");
    assert_eq!(stderr(&run), "");

    let binary = temp.join(&format!("starter{}", std::env::consts::EXE_SUFFIX));
    let build = yom_in(
        &project,
        &[
            "build",
            "src/main.yom",
            "-o",
            binary.to_str().expect("utf8"),
        ],
    );
    assert_eq!(build.status.code(), Some(0), "{}", stderr(&build));
    let ran = Command::new(&binary).output().expect("run built project");
    assert!(ran.status.success());
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "Hello from Yom! 5\n");

    let json = yom_in(temp.path(), &["new", "--json", "json_project"]);
    assert_eq!(json.status.code(), Some(0), "{}", stderr(&json));
    assert_eq!(stderr(&json), "");
    let parsed: serde_json::Value =
        serde_json::from_str(&stdout(&json)).expect("stdout is valid JSON");
    assert_eq!(parsed["schema_version"], 1);
    assert_eq!(parsed["diagnostics"], serde_json::Value::Array(Vec::new()));
    assert!(temp.join("json_project").join("AGENTS.md").is_file());
}

#[test]
fn new_fallback_docs_text_is_readable_when_docs_are_not_adjacent() {
    let temp = TempDir::new("fallback");
    let bin_dir = temp.join("isolated").join("bin");
    fs::create_dir_all(&bin_dir).expect("isolated bin dir");
    let binary_name = format!("yom{}", std::env::consts::EXE_SUFFIX);
    let copied = bin_dir.join(&binary_name);
    fs::copy(env!("CARGO_BIN_EXE_yom"), &copied).expect("copy yom binary");
    // Other tests in this binary may be forking concurrently; on Linux a
    // just-copied executable can briefly return ETXTBSY ("Text file busy")
    // when a fork inherits the write descriptor before it is closed.
    let mut attempts = 0;
    let created = loop {
        match Command::new(&copied)
            .current_dir(temp.path())
            .args(["new", "offline_project"])
            .output()
        {
            Ok(output) => break output,
            Err(error) if error.raw_os_error() == Some(26) && attempts < 100 => {
                // Linux ETXTBSY: retry while concurrent test forks close
                // inherited write descriptors to the copied binary.
                attempts += 1;
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("run isolated yom: {error}"),
        }
    };
    assert_eq!(
        created.status.code(),
        Some(0),
        "stderr: {}",
        stderr(&created)
    );
    assert_eq!(stdout(&created), "created offline_project\n");
    assert_eq!(stderr(&created), "");
    let project = temp.join("offline_project");
    let agents = fs::read_to_string(project.join("AGENTS.md")).expect("AGENTS.md");
    let readme = fs::read_to_string(project.join("README.md")).expect("README.md");
    let expected = concat!(
        "The Yom documentation is installed in the `docs/` directory next to ",
        "the `bin/` folder containing `yom`. Start with `docs/AI_AGENTS.md`, ",
        "`docs/GETTING_STARTED.md`, `docs/STDLIB.md`, `docs/LANGUAGE.md` and ",
        "`docs/CONTRACTS.md` before editing the project."
    );
    for text in [&agents, &readme] {
        assert!(text.contains(expected), "{text}");
        assert!(!text.contains("next tothe"), "{text}");
        assert!(!text.contains("AI_AGENTS.md,`docs"), "{text}");
        assert!(!text.contains("__DOCS_SECTION__"), "{text}");
    }
}

#[test]
fn new_refuses_existing_paths_without_overwriting() {
    let temp = TempDir::new("existing");
    let taken = temp.join("taken");
    fs::create_dir_all(&taken).expect("existing dir");
    fs::write(taken.join("keep.txt"), "keep").expect("keep file");

    let existing_dir = yom_in(temp.path(), &["new", "taken"]);
    assert_eq!(existing_dir.status.code(), Some(1));
    assert_eq!(stdout(&existing_dir), "");
    assert!(stderr(&existing_dir).contains("error[E0105]"));
    assert!(stderr(&existing_dir).contains("already exists"));
    assert_eq!(
        fs::read_to_string(taken.join("keep.txt")).expect("keep file remains"),
        "keep"
    );
    assert!(!taken.join("src").exists());
    assert!(!taken.join("AGENTS.md").exists());

    let existing_file = temp.join("existing.yom");
    fs::write(&existing_file, "fn main():\n    print(1)\n").expect("existing source");
    let file = yom_in(temp.path(), &["new", "existing.yom"]);
    assert_eq!(file.status.code(), Some(1));
    assert_eq!(stdout(&file), "");
    assert!(stderr(&file).contains("error[E0105]"));
    assert_eq!(
        fs::read_to_string(&existing_file).expect("source remains"),
        "fn main():\n    print(1)\n"
    );

    let json = yom_in(temp.path(), &["new", "--json", "taken"]);
    assert_eq!(json.status.code(), Some(1));
    assert_eq!(stderr(&json), "");
    let parsed: serde_json::Value =
        serde_json::from_str(&stdout(&json)).expect("stdout is valid JSON");
    assert_eq!(parsed["diagnostics"][0]["code"], "E0105");
    assert_eq!(parsed["diagnostics"][0]["severity"], "error");
    assert_eq!(parsed["diagnostics"][0]["span"], serde_json::Value::Null);
}

#[test]
fn new_failure_to_create_parent_leaves_no_project() {
    let temp = TempDir::new("blocked");
    let blocker = temp.join("blocker");
    fs::write(&blocker, "not a directory").expect("blocker file");
    let path = blocker.join("child");
    let result = yom_in(temp.path(), &["new", "blocker/child"]);
    assert_eq!(result.status.code(), Some(1));
    assert_eq!(stdout(&result), "");
    assert!(stderr(&result).contains("error[E0105]"));
    assert!(!path.exists());
}
