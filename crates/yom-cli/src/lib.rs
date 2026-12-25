//! Command-line front end for the Yom compiler.
//!
//! Compiler logic lives in the library crates; this crate only parses
//! arguments, renders diagnostics and selects process exit codes. In Phase 0
//! the CLI exposes help and version plus the documented command structure.
//! Recognized compiler commands are not implemented yet and therefore return
//! an explicit `E0001` diagnostic with exit code 2 instead of reporting
//! success.

use std::fmt::Write as _;
use std::io::Write;

use yom_diagnostics::{Diagnostic, DiagnosticCode, render_human, render_json};
use yom_source::SourceMap;

/// Compiler version reported by `yom --version`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// Process exit codes defined by `docs/TOOLCHAIN.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum ExitCode {
    /// Command completed successfully.
    Success = 0,
    /// User compilation or test error.
    UserError = 1,
    /// Invalid CLI usage, or a recognized command that this build cannot run.
    Usage = 2,
    /// Internal failure (for example, failing to write to an output stream).
    Internal = 3,
}

impl ExitCode {
    /// Returns the numeric process exit code.
    pub const fn code(self) -> u8 {
        self as u8
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Command {
    Check,
    Build,
    Run,
    Test,
    New,
    Fmt,
    Inspect,
}

const COMMANDS: [Command; 7] = [
    Command::Check,
    Command::Build,
    Command::Run,
    Command::Test,
    Command::New,
    Command::Fmt,
    Command::Inspect,
];

impl Command {
    fn from_name(name: &str) -> Option<Self> {
        COMMANDS
            .iter()
            .copied()
            .find(|command| command.name() == name)
    }

    const fn name(self) -> &'static str {
        match self {
            Self::Check => "check",
            Self::Build => "build",
            Self::Run => "run",
            Self::Test => "test",
            Self::New => "new",
            Self::Fmt => "fmt",
            Self::Inspect => "inspect",
        }
    }

    const fn summary(self) -> &'static str {
        match self {
            Self::Check => "Type-check the current project",
            Self::Build => "Build the current project",
            Self::Run => "Build and run the current project",
            Self::Test => "Build and run the project's tests",
            Self::New => "Create a new project",
            Self::Fmt => "Format source files",
            Self::Inspect => "Inspect compiler data",
        }
    }
}

enum Outcome {
    Stdout(String),
    Diagnostics {
        diagnostics: Vec<Diagnostic>,
        json: bool,
        exit: ExitCode,
    },
}

/// Runs the CLI with `args` (excluding the program name), writing output to
/// `stdout` and `stderr`.
///
/// This entry point performs no process-level I/O beyond the supplied
/// streams, which keeps CLI behavior directly testable.
pub fn run(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> ExitCode {
    match dispatch(args) {
        Outcome::Stdout(text) => {
            if write_stream(stdout, &text) {
                ExitCode::Success
            } else {
                ExitCode::Internal
            }
        }
        Outcome::Diagnostics {
            diagnostics,
            json,
            exit,
        } => {
            let sources = SourceMap::new();
            let rendered = if json {
                render_json(&diagnostics, &sources)
            } else {
                render_human(&diagnostics, &sources)
            };
            let stream: &mut dyn Write = if json { &mut *stdout } else { &mut *stderr };
            if write_stream(stream, &rendered) {
                exit
            } else {
                ExitCode::Internal
            }
        }
    }
}

fn write_stream(stream: &mut dyn Write, text: &str) -> bool {
    stream
        .write_all(text.as_bytes())
        .and_then(|()| stream.flush())
        .is_ok()
}

fn dispatch(args: &[String]) -> Outcome {
    let Some(first) = args.first() else {
        return usage_error(
            "missing command; run `yom --help` for usage".to_owned(),
            false,
        );
    };
    let rest = &args[1..];

    match first.as_str() {
        "-h" | "--help" => match rest.first() {
            None => Outcome::Stdout(top_help()),
            Some(extra) => usage_error(
                format!(
                    "unexpected argument `{extra}` after `{first}`; run `yom --help` for usage"
                ),
                has_json_flag(rest),
            ),
        },
        "-V" | "--version" => match rest.first() {
            None => Outcome::Stdout(format!("yom {VERSION}\n")),
            Some(extra) => usage_error(
                format!(
                    "unexpected argument `{extra}` after `{first}`; run `yom --help` for usage"
                ),
                has_json_flag(rest),
            ),
        },
        "help" => dispatch_help(rest),
        value => {
            if let Some(command) = Command::from_name(value) {
                dispatch_command(command, rest)
            } else if value.starts_with('-') {
                usage_error(
                    format!("unknown option `{value}`; run `yom --help` for usage"),
                    has_json_flag(rest),
                )
            } else {
                usage_error(
                    format!("unknown command `{value}`; run `yom --help` for usage"),
                    has_json_flag(rest),
                )
            }
        }
    }
}

fn dispatch_help(rest: &[String]) -> Outcome {
    let mut options_ended = false;
    let mut json_requested = false;
    let mut target: Option<&str> = None;
    let mut extra: Option<&str> = None;

    for argument in rest {
        let value = argument.as_str();
        if options_ended {
            if target.is_none() {
                target = Some(value);
            } else if extra.is_none() {
                extra = Some(value);
            }
            continue;
        }
        match value {
            "--" => options_ended = true,
            "--json" => json_requested = true,
            "-h" | "--help" => return Outcome::Stdout(top_help()),
            option if option.starts_with('-') => {
                return usage_error(
                    format!("unknown option `{option}` for `yom help`; run `yom --help` for usage"),
                    json_requested || has_json_flag(rest),
                );
            }
            positional => {
                if target.is_none() {
                    target = Some(positional);
                } else if extra.is_none() {
                    extra = Some(positional);
                }
            }
        }
    }

    if let Some(extra) = extra {
        return usage_error(
            format!("unexpected argument `{extra}` after `yom help`; run `yom --help` for usage"),
            json_requested,
        );
    }

    match target {
        None => Outcome::Stdout(top_help()),
        Some(target) => match Command::from_name(target) {
            Some(command) => Outcome::Stdout(command_help(command)),
            None => usage_error(
                format!("unknown command `{target}`; run `yom --help` for usage"),
                json_requested,
            ),
        },
    }
}

fn dispatch_command(command: Command, rest: &[String]) -> Outcome {
    let json_requested = has_json_flag(rest);
    let mut options_ended = false;

    for argument in rest {
        if options_ended {
            continue;
        }
        match argument.as_str() {
            "--" => options_ended = true,
            "-h" | "--help" => return Outcome::Stdout(command_help(command)),
            "--json" => {}
            value if value.starts_with('-') => {
                return usage_error(
                    format!(
                        "unknown option `{value}` for command `{}`; run `yom {} --help` for usage",
                        command.name(),
                        command.name()
                    ),
                    json_requested,
                );
            }
            _ => {}
        }
    }

    Outcome::Diagnostics {
        diagnostics: vec![Diagnostic::error(
            DiagnosticCode::UNIMPLEMENTED_COMMAND,
            format!(
                "command `{}` is not implemented yet in Yom {VERSION}",
                command.name()
            ),
        )],
        json: json_requested,
        exit: ExitCode::Usage,
    }
}

fn has_json_flag(args: &[String]) -> bool {
    args.iter()
        .take_while(|argument| argument.as_str() != "--")
        .any(|argument| argument.as_str() == "--json")
}

fn usage_error(message: String, json: bool) -> Outcome {
    Outcome::Diagnostics {
        diagnostics: vec![Diagnostic::error(
            DiagnosticCode::INVALID_CLI_USAGE,
            message,
        )],
        json,
        exit: ExitCode::Usage,
    }
}

fn top_help() -> String {
    let mut output = String::new();
    let _ = writeln!(output, "yom {VERSION}");
    output.push_str("Statically typed, native-compiled programming language\n");
    output.push_str("\nUsage: yom <COMMAND> [OPTIONS]\n\nCommands:\n");
    for command in COMMANDS {
        let _ = writeln!(
            output,
            "  {:<8} {} (not implemented yet)",
            command.name(),
            command.summary()
        );
    }
    output.push_str("  help     Print this help or help for a command\n");
    output.push_str("\nOptions:\n");
    output.push_str("  -h, --help     Print help\n");
    output.push_str("  -V, --version  Print version\n");
    output
}

fn command_help(command: Command) -> String {
    format!(
        "{name}: {summary}\n\
         \n\
         Usage: yom {name} [OPTIONS]\n\
         \n\
         Options:\n\
         \x20     --json  Emit machine-readable diagnostics as JSON on stdout\n\
         \x20 -h, --help  Print help\n\
         \n\
         Status: not implemented yet. Invoking this command returns error E0001.\n",
        name = command.name(),
        summary = command.summary(),
    )
}

#[cfg(test)]
mod tests {
    use std::io::{self, Write};

    use super::{COMMANDS, Command, ExitCode, VERSION, command_help, run, top_help};

    struct FailingWriter;

    impl Write for FailingWriter {
        fn write(&mut self, _buffer: &[u8]) -> io::Result<usize> {
            Err(io::Error::new(io::ErrorKind::BrokenPipe, "stream closed"))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn args(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn documented_commands_are_recognized() {
        for name in ["check", "build", "run", "test", "new", "fmt", "inspect"] {
            let command = Command::from_name(name).expect("documented command is recognized");
            assert_eq!(command.name(), name);
            assert!(!command.summary().is_empty());
        }
        assert_eq!(Command::from_name("bogus"), None);
        assert_eq!(Command::from_name("--help"), None);
    }

    #[test]
    fn command_names_are_unique() {
        let mut names: Vec<&str> = COMMANDS.iter().map(|command| command.name()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), COMMANDS.len());
    }

    #[test]
    fn exit_codes_match_the_toolchain_contract() {
        assert_eq!(ExitCode::Success.code(), 0);
        assert_eq!(ExitCode::UserError.code(), 1);
        assert_eq!(ExitCode::Usage.code(), 2);
        assert_eq!(ExitCode::Internal.code(), 3);
    }

    #[test]
    fn help_text_covers_every_command() {
        let help = top_help();
        assert!(help.starts_with(&format!("yom {VERSION}\n")));
        assert!(help.contains("Usage: yom <COMMAND> [OPTIONS]"));
        for command in COMMANDS {
            assert!(help.contains(command.name()));
            assert!(
                command_help(command).contains(&format!("Usage: yom {} [OPTIONS]", command.name()))
            );
        }
        assert!(help.contains("help     Print this help"));
    }

    #[test]
    fn write_failure_on_help_returns_internal_exit_code() {
        let mut failing = FailingWriter;
        let mut stderr = Vec::new();
        let code = run(&args(&["--help"]), &mut failing, &mut stderr);
        assert_eq!(code, ExitCode::Internal);
        assert!(stderr.is_empty());
    }

    #[test]
    fn write_failure_on_human_diagnostic_returns_internal_exit_code() {
        let mut stdout = Vec::new();
        let mut failing = FailingWriter;
        let code = run(&args(&["build"]), &mut stdout, &mut failing);
        assert_eq!(code, ExitCode::Internal);
        assert!(stdout.is_empty());
    }

    #[test]
    fn write_failure_on_json_diagnostic_returns_internal_exit_code() {
        let mut failing = FailingWriter;
        let mut stderr = Vec::new();
        let code = run(&args(&["build", "--json"]), &mut failing, &mut stderr);
        assert_eq!(code, ExitCode::Internal);
        assert!(stderr.is_empty());
    }
}
