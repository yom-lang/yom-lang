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
        (&[], "Usage: restock TARGET ITEM CURRENT"),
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
