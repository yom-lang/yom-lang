//! Exercise bundled argument access through the actual CLI executable.

#[path = "../../yom-driver/tests/fixtures/os_env/cases.rs"]
mod inputs;

use std::process::Command;

fn yom(action: &str, source: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_yom"));
    command.arg(action).arg(inputs::fixture(source));
    command
}

#[test]
fn restock_uses_local_stock_rules_and_native_arguments() {
    let source = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../examples/restock/main.yom"
    );
    for (args, expected) in [
        (&["12", "Green tea", "5"][..], "Green tea: order 7"),
        (&["5", "雪", "12"], "雪: order 0"),
        (&["0", "cups", "0"], "cups: order 0"),
        (&["9", "", "1"], "An item name is required."),
        (
            &["-1", "cups", "0"],
            "Quantities must be nonnegative integers.",
        ),
        (
            &["9", "cups", "2x"],
            "Quantities must be nonnegative integers.",
        ),
        (
            &[],
            "Usage: restock [TARGET] ITEM CURRENT | --set-target TARGET",
        ),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_yom"))
            .args(["run", source, "--"])
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{args:?}: {output:?}");
        assert_eq!(output.stdout, format!("{expected}\n").as_bytes());
    }
}

#[test]
fn restock_persists_only_on_explicit_request() {
    let dir = std::env::temp_dir().join(format!("restock-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let settings = dir.join("雪 target.txt");
    let source =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/restock/main.yom");
    let run = |args: &[&str], expected: &str| {
        let output = Command::new(env!("CARGO_BIN_EXE_yom"))
            .current_dir(&dir)
            .env("RESTOCK_SETTINGS", "雪 target.txt")
            .arg("run")
            .arg(&source)
            .arg("--")
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        assert_eq!(output.stdout, format!("{expected}\n").as_bytes());
    };
    run(&["Tea", "5"], "Set a target with --set-target TARGET.");
    assert!(!settings.exists());
    run(&["--set-target", "12"], "Saved target: 12");
    assert_eq!(
        std::fs::read_to_string(&settings).unwrap(),
        "{\"target\":12}"
    );
    run(&["Green tea", "5"], "Green tea: order 7");
    run(
        &["Green tea", "bad"],
        "Quantities must be nonnegative integers.",
    );
    run(
        &["--set-target", "bad"],
        "Target must be a nonnegative integer.",
    );
    run(
        &["--set-target", "-1"],
        "Target must be a nonnegative integer.",
    );
    assert_eq!(
        std::fs::read_to_string(&settings).unwrap(),
        "{\"target\":12}"
    );
    std::fs::write(&settings, "oops").unwrap();
    run(&["Tea", "5"], "Invalid saved target.");
    run(&["Tea", "bad"], "Invalid saved target.");
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), "oops");
    std::fs::write(&settings, "{\"target\":-1}").unwrap();
    run(&["Tea", "5"], "Invalid saved target.");
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn program_tail_survives_cli_and_test_entry_is_empty() {
    inputs::cases(|source, args, expected| {
        let output = yom("run", source).arg("--").args(args).output().unwrap();
        assert!(output.status.success(), "{source}: {output:?}");
        assert_eq!(output.stdout, expected.as_bytes(), "{source}: {args:?}");
    });
    for action in ["check", "test"] {
        let output = yom(action, "show.yom").output().unwrap();
        assert!(output.status.success(), "{output:?}");
    }
}
