//! Exercise both catalog configurations through the actual CLI executable.

#[path = "../../yom-driver/tests/fixtures/os_env/cases.rs"]
mod inputs;

use std::process::Command;

fn yom(action: &str, source: &str) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_yom"));
    command.arg(action).arg(inputs::fixture(source));
    command
}

#[cfg(not(feature = "env-fixture"))]
#[test]
fn default_cli_cannot_import_env() {
    for action in ["check", "run"] {
        let output = yom(action, "show.yom").output().unwrap();
        assert!(!output.status.success(), "{output:?}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("E2024"),
            "{output:?}"
        );
    }
}

#[cfg(feature = "env-fixture")]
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
