//! Command-line front end for the Yom compiler.
//!
//! Compiler logic lives in the library crates; this crate only parses
//! arguments, selects output streams and process exit codes, renders
//! diagnostics/results and delegates compilation/build/run/test orchestration
//! to `yom-driver`. `new` scaffolds a starter project with `AGENTS.md`;
//! `fmt` formats a single source file in place (see the `fmt` module);
//! `lsp` uses the executable's stdio transport. `inspect` remains
//! unimplemented (`E0001`, exit code 2). Default output naming comes
//! from the driver's target selection (`yom_driver::default_output_path`);
//! there is no target
//! flag — an explicit `-o` path is used unchanged.
//!
//! `yom run <FILE> -- <ARGS>...` forwards the native argument tail after
//! the post-source `--` delimiter verbatim to the built program
//! (ADR-029); a `--` before the source only ends `yom` option parsing.
//! The `*_os` entry points below preserve native argument units exactly
//! (invalid Linux bytes, unpaired Windows surrogates) instead of the
//! lossy conversion a `String` argument list would impose.

use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command as ProcessCommand, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use yom_diagnostics::{Diagnostic, DiagnosticCode, Severity, render_human, render_json};
use yom_driver::{
    BuildOutcome, CheckOutcome, DEFAULT_TARGET, TestReport, TestRunOutcome, build_file, check_file,
    default_output_path, test_file,
};
use yom_source::SourceMap;

mod fmt;

/// Compiler version reported by `yom --version`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

const NEW_MAIN_TEMPLATE: &str = include_str!("../templates/new/src/main.yom");
const NEW_AGENTS_TEMPLATE: &str = include_str!("../templates/new/AGENTS.md");
const NEW_README_TEMPLATE: &str = include_str!("../templates/new/README.md");

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Compiler process exit codes defined by `docs/TOOLCHAIN.md`.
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
    Lsp,
    Inspect,
}

const COMMANDS: [Command; 8] = [
    Command::Check,
    Command::Build,
    Command::Run,
    Command::Test,
    Command::New,
    Command::Fmt,
    Command::Lsp,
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
            Self::Lsp => "lsp",
            Self::Inspect => "inspect",
        }
    }

    const fn summary(self) -> &'static str {
        match self {
            Self::Check => "Type-check a Yom source file",
            Self::Build => "Build a Yom source file into a native executable",
            Self::Run => "Build and run a Yom source file",
            Self::Test => "Build and run the tests declared in a source file",
            Self::New => "Create a new project",
            Self::Fmt => "Format a Yom source file",
            Self::Lsp => "Run the language server over stdio",
            Self::Inspect => "Inspect compiler data",
        }
    }

    const fn implemented(self) -> bool {
        matches!(
            self,
            Self::Check | Self::Build | Self::Run | Self::Test | Self::New | Self::Fmt | Self::Lsp
        )
    }
}

enum Outcome {
    /// Text written to stdout with a fixed exit code.
    Stdout { text: String, exit: u8 },
    /// Text written to stderr with a fixed exit code (used by
    /// `yom fmt --check` to report that a file needs formatting).
    Stderr { text: String, exit: u8 },
    /// Diagnostics rendered as human text on stderr or JSON on stdout.
    Diagnostics {
        diagnostics: Vec<Diagnostic>,
        sources: SourceMap,
        json: bool,
        exit: u8,
    },
    /// Raw bytes written to stdout/stderr (for `yom run`).
    Raw {
        stdout: Vec<u8>,
        stderr: Vec<u8>,
        exit: u8,
    },
    /// Warning diagnostics rendered as human text on stderr alongside
    /// raw stdout/stderr output.
    ///
    /// Used when a command succeeds with warnings only (`W2001`): the
    /// warnings must be visible without suppressing the command's
    /// normal output (program output for `yom run`, the test report
    /// for `yom test`, the `built ...` line for `yom build`) or its
    /// exit status.
    Mixed {
        diagnostics: Vec<Diagnostic>,
        sources: SourceMap,
        stdout: Vec<u8>,
        stderr: Vec<u8>,
        exit: u8,
    },
}

/// Runs the CLI with `args` (excluding the program name), writing output to
/// `stdout` and `stderr`, and returns the process exit code.
///
/// `yom run` may return a launched program's exit status (0-255), 1 when a
/// program terminates by signal, 2 for CLI usage errors, and 3 for internal
/// compiler/tool failures.
///
/// This UTF-8 entry point keeps the historical `&[String]` spelling. A
/// `yom run <file> -- <args>...` tail given here reaches the built
/// program exactly (spaced, Unicode, flag-like and empty units included,
/// because the delimiter split happens before any conversion). Native
/// units that are not valid UTF-8 text cannot be represented in a
/// `String` at all; use [`run_os`] for those.
pub fn run(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    let args = os_args_from_strings(args);
    run_inner(&args, stdout, stderr, false)
}

/// Runs the CLI with native argument units (excluding the program name),
/// preserving every unit losslessly through parsing and, for
/// `yom run <file> -- <args>...`, into the built program's argv
/// (ADR-029). Capture behaviour and exit mapping are exactly as in
/// [`run`].
pub fn run_os(args: &[OsString], stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    run_inner(args, stdout, stderr, false)
}

/// Runs the CLI as the real `yom` binary does (ADR-020, P3.23):
/// `yom run` passes the inherited stdin/stdout/stderr through to the
/// built program and waits for its status, so prompts appear before
/// input is read. Diagnostics, warning routing and exit mapping are
/// exactly as in [`run`]; only the child program's streams differ
/// (capture is kept for library callers of [`run`]).
pub fn run_inherited_stdio(args: &[String], stdout: &mut dyn Write, stderr: &mut dyn Write) -> u8 {
    let args = os_args_from_strings(args);
    run_inner(&args, stdout, stderr, true)
}

/// Native-unit form of [`run_inherited_stdio`]; this is the entry point
/// the real `yom` binary uses, so an invalid native unit in a
/// `yom run <file> -- <args>...` tail is forwarded to the built program
/// byte-for-byte (Linux) or wide-unit-for-wide-unit (Windows) rather
/// than being replaced by lossy text conversion (ADR-029).
pub fn run_inherited_stdio_os(
    args: &[OsString],
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
) -> u8 {
    run_inner(args, stdout, stderr, true)
}

fn os_args_from_strings(args: &[String]) -> Vec<OsString> {
    args.iter().map(OsString::from).collect()
}

fn run_inner(
    args: &[OsString],
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
    inherit_child_stdio: bool,
) -> u8 {
    match dispatch(args, inherit_child_stdio) {
        Outcome::Stdout { text, exit } => {
            if write_stream(stdout, text.as_bytes()) {
                exit
            } else {
                ExitCode::Internal.code()
            }
        }
        Outcome::Stderr { text, exit } => {
            if write_stream(stderr, text.as_bytes()) {
                exit
            } else {
                ExitCode::Internal.code()
            }
        }
        Outcome::Diagnostics {
            diagnostics,
            sources,
            json,
            exit,
        } => {
            let rendered = if json {
                render_json(&diagnostics, &sources)
            } else {
                render_human(&diagnostics, &sources)
            };
            let stream: &mut dyn Write = if json { stdout } else { stderr };
            if write_stream(stream, rendered.as_bytes()) {
                exit
            } else {
                ExitCode::Internal.code()
            }
        }
        Outcome::Raw {
            stdout: out_bytes,
            stderr: err_bytes,
            exit,
        } => {
            if !write_stream(stdout, &out_bytes) || !write_stream(stderr, &err_bytes) {
                ExitCode::Internal.code()
            } else {
                exit
            }
        }
        Outcome::Mixed {
            diagnostics,
            sources,
            stdout: out_bytes,
            stderr: err_bytes,
            exit,
        } => {
            let rendered = render_human(&diagnostics, &sources);
            let mut all_stderr = rendered.into_bytes();
            all_stderr.extend_from_slice(&err_bytes);
            if !write_stream(stdout, &out_bytes) || !write_stream(stderr, &all_stderr) {
                ExitCode::Internal.code()
            } else {
                exit
            }
        }
    }
}

fn write_stream(stream: &mut dyn Write, bytes: &[u8]) -> bool {
    stream
        .write_all(bytes)
        .and_then(|()| stream.flush())
        .is_ok()
}

fn dispatch(args: &[OsString], inherit_child_stdio: bool) -> Outcome {
    let Some(first) = args.first() else {
        return usage_error(
            "missing command; run `yom --help` for usage".to_owned(),
            false,
        );
    };
    let rest = &args[1..];
    // Lossy text is used only to recognise the ASCII command/option
    // spellings and to render a usage diagnostic; native units are
    // never reconstructed from it.
    let display = first.to_string_lossy().into_owned();

    match first.to_str() {
        Some("-h" | "--help") => match rest.first() {
            None => stdout_text(top_help(), ExitCode::Success),
            Some(extra) => usage_error(
                format!(
                    "unexpected argument `{}` after `{display}`; run `yom --help` for usage",
                    extra.to_string_lossy()
                ),
                has_json_flag(rest),
            ),
        },
        Some("-V" | "--version") => match rest.first() {
            None => stdout_text(format!("yom {VERSION}\n"), ExitCode::Success),
            Some(extra) => usage_error(
                format!(
                    "unexpected argument `{}` after `{display}`; run `yom --help` for usage",
                    extra.to_string_lossy()
                ),
                has_json_flag(rest),
            ),
        },
        Some("help") => dispatch_help(rest),
        Some(value) => {
            if let Some(command) = Command::from_name(value) {
                dispatch_command(command, rest, inherit_child_stdio)
            } else if value.starts_with('-') {
                usage_error(
                    format!("unknown option `{display}`; run `yom --help` for usage"),
                    has_json_flag(rest),
                )
            } else {
                usage_error(
                    format!("unknown command `{display}`; run `yom --help` for usage"),
                    has_json_flag(rest),
                )
            }
        }
        None => {
            if starts_with_dash(first) {
                usage_error(
                    format!("unknown option `{display}`; run `yom --help` for usage"),
                    has_json_flag(rest),
                )
            } else {
                usage_error(
                    format!("unknown command `{display}`; run `yom --help` for usage"),
                    has_json_flag(rest),
                )
            }
        }
    }
}

/// Whether a native argument unit is exactly the ASCII `literal`.
/// Comparing encoded bytes keeps the check exact for the ASCII
/// command/option spellings on both hosts (UTF-8 on Linux, WTF-8
/// superset on Windows) without lossy conversion.
fn is_os_arg(argument: &OsStr, literal: &str) -> bool {
    argument.as_encoded_bytes() == literal.as_bytes()
}

/// Whether a native argument unit begins with the ASCII `-` unit.
fn starts_with_dash(argument: &OsStr) -> bool {
    argument.as_encoded_bytes().first() == Some(&b'-')
}

fn stdout_text(text: impl Into<String>, exit: ExitCode) -> Outcome {
    Outcome::Stdout {
        text: text.into(),
        exit: exit.code(),
    }
}

fn dispatch_help(rest: &[OsString]) -> Outcome {
    let mut options_ended = false;
    let mut json_requested = false;
    let mut target: Option<&OsStr> = None;
    let mut extra: Option<&OsStr> = None;

    for argument in rest {
        let value: &OsStr = argument;
        if options_ended {
            if target.is_none() {
                target = Some(value);
            } else if extra.is_none() {
                extra = Some(value);
            }
            continue;
        }
        if is_os_arg(value, "--") {
            options_ended = true;
        } else if is_os_arg(value, "--json") {
            json_requested = true;
        } else if is_os_arg(value, "-h") || is_os_arg(value, "--help") {
            return stdout_text(top_help(), ExitCode::Success);
        } else if starts_with_dash(value) {
            return usage_error(
                format!(
                    "unknown option `{}` for `yom help`; run `yom --help` for usage",
                    value.to_string_lossy()
                ),
                json_requested || has_json_flag(rest),
            );
        } else if target.is_none() {
            target = Some(value);
        } else if extra.is_none() {
            extra = Some(value);
        }
    }

    if let Some(extra) = extra {
        return usage_error(
            format!(
                "unexpected argument `{}` after `yom help`; run `yom --help` for usage",
                extra.to_string_lossy()
            ),
            json_requested,
        );
    }

    match target {
        None => stdout_text(top_help(), ExitCode::Success),
        Some(target) => match target.to_str().and_then(Command::from_name) {
            Some(command) => stdout_text(command_help(command), ExitCode::Success),
            None => usage_error(
                format!(
                    "unknown command `{}`; run `yom --help` for usage",
                    target.to_string_lossy()
                ),
                json_requested,
            ),
        },
    }
}

#[derive(Default)]
struct ParsedOptions {
    json: bool,
    check: bool,
    output: Option<PathBuf>,
    filter: Option<String>,
    positionals: Vec<OsString>,
    /// Native argument units for `yom run` after the post-source `--`
    /// delimiter (ADR-029). Empty for every other command, and for
    /// `yom run` when no delimiter follows the source.
    program_args: Vec<OsString>,
}

/// Parses one command's arguments (excluding the command name) into
/// native units. `Err` carries the early `Outcome` for help text and
/// usage errors discovered while scanning, exactly as the previous
/// inline parser returned them.
///
/// Tail split for `yom run` (ADR-029): the first `--` seen *after* the
/// source positional starts the program tail and is consumed; every
/// later unit — including further `--`, `--json`, `-h`, empty and
/// invalid native units — is kept verbatim in `program_args`. A `--`
/// seen before the source keeps its end-of-options meaning, so the
/// next unit is the source even when it starts with `-`. Compiler
/// options remain accepted after the source until that delimiter, and
/// a second positional before the delimiter stays a positional (the
/// caller reports it as an unexpected argument), never tail text.
fn parse_command_args(command: Command, rest: &[OsString]) -> Result<ParsedOptions, Outcome> {
    let json_requested = has_json_flag(rest);
    let mut options_ended = false;
    let mut tail_started = false;
    let mut parsed = ParsedOptions::default();
    let mut index = 0usize;

    while index < rest.len() {
        let argument = &rest[index];
        index += 1;
        if tail_started {
            parsed.program_args.push(argument.clone());
            continue;
        }
        if command == Command::Run && !parsed.positionals.is_empty() && is_os_arg(argument, "--") {
            tail_started = true;
            continue;
        }
        if options_ended {
            parsed.positionals.push(argument.clone());
            continue;
        }
        if is_os_arg(argument, "--") {
            options_ended = true;
            continue;
        }
        if is_os_arg(argument, "-h") || is_os_arg(argument, "--help") {
            return Err(stdout_text(command_help(command), ExitCode::Success));
        }
        if is_os_arg(argument, "--json") {
            parsed.json = true;
            continue;
        }
        if command == Command::Fmt && is_os_arg(argument, "--check") {
            parsed.check = true;
            continue;
        }
        if command == Command::Build && is_os_arg(argument, "-o") {
            let Some(value) = rest.get(index) else {
                return Err(usage_error(
                    "option `-o` for command `build` requires a path; run `yom build --help` for usage"
                        .to_owned(),
                    json_requested,
                ));
            };
            index += 1;
            parsed.output = Some(PathBuf::from(value.as_os_str()));
            continue;
        }
        if command == Command::Test && is_os_arg(argument, "--filter") {
            let Some(value) = rest.get(index) else {
                return Err(usage_error(
                    "option `--filter` for command `test` requires a substring; run `yom test --help` for usage"
                        .to_owned(),
                    json_requested,
                ));
            };
            index += 1;
            // The filter is a text substring matched against test
            // names, so it keeps the previous lossy-text behaviour;
            // native paths and program arguments are not lossy.
            parsed.filter = Some(value.to_string_lossy().into_owned());
            continue;
        }
        if starts_with_dash(argument) {
            return Err(usage_error(
                format!(
                    "unknown option `{}` for command `{}`; run `yom {} --help` for usage",
                    argument.to_string_lossy(),
                    command.name(),
                    command.name()
                ),
                json_requested,
            ));
        }
        parsed.positionals.push(argument.clone());
    }

    Ok(parsed)
}

fn dispatch_command(command: Command, rest: &[OsString], inherit_child_stdio: bool) -> Outcome {
    let parsed = match parse_command_args(command, rest) {
        Ok(parsed) => parsed,
        Err(outcome) => return outcome,
    };

    if command == Command::Lsp {
        return usage_error(
            "use `yom lsp` over stdio without arguments".to_owned(),
            parsed.json,
        );
    }
    if !command.implemented() {
        return unimplemented_command(command, parsed.json);
    }

    if command == Command::New {
        let directory = match parsed.positionals.as_slice() {
            [directory] => PathBuf::from(directory.as_os_str()),
            [] => {
                return usage_error(
                    "missing directory for command `new`; run `yom new --help` for usage"
                        .to_owned(),
                    parsed.json,
                );
            }
            [_, extra, ..] => {
                return usage_error(
                    format!(
                        "unexpected argument `{}` for command `new`; run `yom new --help` for usage",
                        extra.to_string_lossy()
                    ),
                    parsed.json,
                );
            }
        };
        return run_new(&directory, parsed.json);
    }

    let source = match parsed.positionals.as_slice() {
        [file] => PathBuf::from(file.as_os_str()),
        [] => {
            return usage_error(
                format!(
                    "missing source file for command `{}`; run `yom {} --help` for usage",
                    command.name(),
                    command.name()
                ),
                parsed.json,
            );
        }
        [_, extra, ..] => {
            return usage_error(
                format!(
                    "unexpected argument `{}` for command `{}`; run `yom {} --help` for usage",
                    extra.to_string_lossy(),
                    command.name(),
                    command.name()
                ),
                parsed.json,
            );
        }
    };

    match command {
        Command::Check => run_check(&source, parsed.json),
        Command::Build => {
            let output = parsed
                .output
                .unwrap_or_else(|| default_output_path(&source));
            run_build(&source, &output, parsed.json)
        }
        Command::Run => run_run(
            &source,
            parsed.json,
            inherit_child_stdio,
            &parsed.program_args,
        ),
        Command::Test => run_test(&source, parsed.filter.as_deref(), parsed.json),
        Command::Fmt => crate::fmt::run_fmt(&source, parsed.check, parsed.json),
        Command::New => unreachable!("new projects return before source validation"),
        Command::Lsp | Command::Inspect => {
            unreachable!("unimplemented commands return before source validation")
        }
    }
}

fn unimplemented_command(command: Command, json: bool) -> Outcome {
    Outcome::Diagnostics {
        diagnostics: vec![Diagnostic::error(
            DiagnosticCode::UNIMPLEMENTED_COMMAND,
            format!(
                "command `{}` is not implemented yet in Yom {VERSION}",
                command.name()
            ),
        )],
        sources: SourceMap::new(),
        json,
        exit: ExitCode::Usage.code(),
    }
}

fn bundled_docs_directory() -> Option<PathBuf> {
    let executable = std::env::current_exe().ok()?;
    let executable_dir = executable.parent()?;
    let install_root = executable_dir.parent()?;
    let installed_docs = install_root.join("docs");
    if installed_docs.join("AI_AGENTS.md").is_file() {
        return Some(installed_docs);
    }
    // A development build at <repo>/target/<profile>/yom can still point a
    // newly scaffolded project at the checkout's docs.
    let repo_docs = install_root.parent()?.join("docs");
    if repo_docs.join("AI_AGENTS.md").is_file() {
        return Some(repo_docs);
    }
    None
}

fn project_docs_section() -> String {
    match bundled_docs_directory() {
        Some(docs) => {
            let directory = docs.display();
            format!(
                "The Yom documentation bundled with your installation is in:\n\n\
                 `{directory}`\n\n\
                 Start with:\n\
                 - `{directory}/AI_AGENTS.md` — concise guide for coding agents\n\
                 - `{directory}/GETTING_STARTED.md` — installation, linker prerequisites and commands\n\
                 - `{directory}/STDLIB.md` and `{directory}/stdlib/` — bundled module references\n\
                 - `{directory}/LANGUAGE.md`, `GRAMMAR.md`, `TYPE_SYSTEM.md`, \
                 `MEMORY_MODEL.md`, `CONTRACTS.md`, `DIAGNOSTICS.md`, `TOOLCHAIN.md` and `RUNTIME.md`\n"
            )
        }
        None => concat!(
            "The Yom documentation is installed in the `docs/` directory next to ",
            "the `bin/` folder containing `yom`. Start with `docs/AI_AGENTS.md`, ",
            "`docs/GETTING_STARTED.md`, `docs/STDLIB.md`, `docs/LANGUAGE.md` and ",
            "`docs/CONTRACTS.md` before editing the project."
        )
        .to_owned(),
    }
}

fn run_new(directory: &Path, json: bool) -> Outcome {
    let rejected = |message: String| Outcome::Diagnostics {
        diagnostics: vec![Diagnostic::error(
            DiagnosticCode::PROJECT_CREATION_FAILED,
            message,
        )],
        sources: SourceMap::new(),
        json,
        exit: ExitCode::UserError.code(),
    };
    if directory.as_os_str().is_empty() {
        return rejected("cannot create project at an empty path".to_owned());
    }
    match fs::symlink_metadata(directory) {
        Ok(_) => {
            return rejected(format!(
                "cannot create project at `{}`: path already exists; choose a new directory",
                directory.display()
            ));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return rejected(format!(
                "cannot inspect project path `{}`: {error}",
                directory.display()
            ));
        }
    }
    let project_name = directory
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|name| !name.is_empty())
        .unwrap_or("Yom project")
        .to_owned();
    let docs_section = project_docs_section();
    let agents = NEW_AGENTS_TEMPLATE
        .replace("__PROJECT_NAME__", &project_name)
        .replace("__DOCS_SECTION__", &docs_section);
    let readme = NEW_README_TEMPLATE
        .replace("__PROJECT_NAME__", &project_name)
        .replace("__DOCS_SECTION__", &docs_section);
    let created = (|| -> std::io::Result<()> {
        fs::create_dir(directory)?;
        fs::create_dir(directory.join("src"))?;
        fs::write(directory.join("src").join("main.yom"), NEW_MAIN_TEMPLATE)?;
        fs::write(directory.join("AGENTS.md"), agents)?;
        fs::write(directory.join("README.md"), readme)?;
        Ok(())
    })();
    if let Err(error) = created {
        let _ = fs::remove_dir_all(directory);
        return rejected(format!(
            "cannot create project at `{}`: {error}",
            directory.display()
        ));
    }
    if json {
        Outcome::Diagnostics {
            diagnostics: Vec::new(),
            sources: SourceMap::new(),
            json: true,
            exit: ExitCode::Success.code(),
        }
    } else {
        Outcome::Stdout {
            text: format!("created {}\n", directory.display()),
            exit: ExitCode::Success.code(),
        }
    }
}

fn run_check(source: &Path, json: bool) -> Outcome {
    let CheckOutcome {
        diagnostics,
        sources,
        internal,
    } = check_file(source);
    let exit = if has_error_severity(&diagnostics) {
        diagnostic_exit(internal)
    } else {
        ExitCode::Success.code()
    };
    Outcome::Diagnostics {
        diagnostics,
        sources,
        json,
        exit,
    }
}

fn run_build(source: &Path, output: &Path, json: bool) -> Outcome {
    let BuildOutcome {
        diagnostics,
        sources,
        internal,
        artifact,
    } = build_file(source, output);
    if has_error_severity(&diagnostics) {
        return Outcome::Diagnostics {
            diagnostics,
            sources,
            json,
            exit: diagnostic_exit(internal),
        };
    }
    if json {
        return Outcome::Diagnostics {
            diagnostics,
            sources,
            json,
            exit: ExitCode::Success.code(),
        };
    }
    let path = artifact.unwrap_or_else(|| output.to_path_buf());
    let text = format!("built {}\n", path.display());
    if diagnostics.is_empty() {
        return stdout_text(text, ExitCode::Success);
    }
    Outcome::Mixed {
        diagnostics,
        sources,
        stdout: text.into_bytes(),
        stderr: Vec::new(),
        exit: ExitCode::Success.code(),
    }
}

fn run_run(
    source: &Path,
    json: bool,
    inherit_child_stdio: bool,
    program_args: &[OsString],
) -> Outcome {
    let suffix = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let executable = std::env::temp_dir().join(format!(
        "yom-run-{}-{suffix}{}",
        std::process::id(),
        DEFAULT_TARGET.executable_suffix()
    ));
    let build = build_file(source, &executable);
    if has_error_severity(&build.diagnostics) {
        return Outcome::Diagnostics {
            diagnostics: build.diagnostics,
            sources: build.sources,
            json,
            exit: diagnostic_exit(build.internal),
        };
    }
    let BuildOutcome {
        diagnostics: warnings,
        sources,
        ..
    } = build;
    // The real binary inherits stdin/stdout/stderr so interactive
    // programs read the caller's terminal/pipes and prompts flush
    // before waiting (ADR-020); library callers keep capture. Either
    // way the native tail after the post-source `--` delimiter is
    // forwarded as argument units via `Command::args`, never rebuilt
    // as shell text, so empty, spaced, Unicode and invalid native
    // units reach the child exactly as given (ADR-029).
    let result = if inherit_child_stdio {
        ProcessCommand::new(&executable)
            .args(program_args)
            .stdin(Stdio::inherit())
            .stdout(Stdio::inherit())
            .stderr(Stdio::inherit())
            .status()
            .map(|status| std::process::Output {
                status,
                stdout: Vec::new(),
                stderr: Vec::new(),
            })
    } else {
        ProcessCommand::new(&executable)
            .args(program_args)
            .output()
    };
    let _ = fs::remove_file(&executable);
    match result {
        Ok(output) => {
            let exit = match output.status.code() {
                Some(0) => 0,
                Some(code) => code as u8,
                None => ExitCode::UserError.code(),
            };
            if warnings.is_empty() {
                Outcome::Raw {
                    stdout: output.stdout,
                    stderr: output.stderr,
                    exit,
                }
            } else {
                Outcome::Mixed {
                    diagnostics: warnings,
                    sources,
                    stdout: output.stdout,
                    stderr: output.stderr,
                    exit,
                }
            }
        }
        Err(error) => {
            let mut diagnostics = warnings;
            diagnostics.push(Diagnostic::error(
                DiagnosticCode::CODEGEN_ERROR,
                format!(
                    "internal compiler error: failed to run built program `{}`: {error}",
                    executable.display()
                ),
            ));
            Outcome::Diagnostics {
                diagnostics,
                sources,
                json,
                exit: ExitCode::Internal.code(),
            }
        }
    }
}

fn run_test(source: &Path, filter: Option<&str>, json: bool) -> Outcome {
    let TestRunOutcome {
        diagnostics,
        sources,
        internal,
        report,
    } = test_file(source, filter);
    if has_error_severity(&diagnostics) {
        return Outcome::Diagnostics {
            diagnostics,
            sources,
            json,
            exit: diagnostic_exit(internal),
        };
    }
    let Some(report) = report else {
        let mut diagnostics = diagnostics;
        diagnostics.push(Diagnostic::error(
            DiagnosticCode::CODEGEN_ERROR,
            "internal compiler error: test runner returned no report".to_owned(),
        ));
        return Outcome::Diagnostics {
            diagnostics,
            sources,
            json,
            exit: ExitCode::Internal.code(),
        };
    };
    let exit = if report.failed == 0 {
        ExitCode::Success.code()
    } else {
        ExitCode::UserError.code()
    };
    // Warnings travel on stderr (human text) so the test report —
    // human or JSON on stdout — is never suppressed by them.
    if json {
        let text = render_test_report_json(&report);
        if diagnostics.is_empty() {
            Outcome::Stdout { text, exit }
        } else {
            Outcome::Mixed {
                diagnostics,
                sources,
                stdout: text.into_bytes(),
                stderr: Vec::new(),
                exit,
            }
        }
    } else {
        let (test_stdout, test_stderr) = render_test_report_human(&report);
        if diagnostics.is_empty() {
            Outcome::Raw {
                stdout: test_stdout.into_bytes(),
                stderr: test_stderr.into_bytes(),
                exit,
            }
        } else {
            Outcome::Mixed {
                diagnostics,
                sources,
                stdout: test_stdout.into_bytes(),
                stderr: test_stderr.into_bytes(),
                exit,
            }
        }
    }
}

/// Returns whether any diagnostic has error severity.
///
/// Warning-only outcomes succeed with exit code 0 (P3.25): the
/// warnings are still rendered, but they never fail the command,
/// suppress its artifact, or hide behind a real error's exit code.
fn has_error_severity(diagnostics: &[Diagnostic]) -> bool {
    diagnostics
        .iter()
        .any(|diagnostic| diagnostic.severity == Severity::Error)
}

fn diagnostic_exit(internal: bool) -> u8 {
    if internal {
        ExitCode::Internal.code()
    } else {
        ExitCode::UserError.code()
    }
}

fn render_test_report_json(report: &TestReport) -> String {
    let mut output = String::new();
    output.push_str("{\"schema_version\":1,\"tests\":[");
    for (index, test) in report.tests.iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        let name = serde_json::to_string(&test.name).unwrap_or_else(|_| "\"\"".to_owned());
        let status = if test.passed { "passed" } else { "failed" };
        let message = match &test.message {
            Some(message) => serde_json::to_string(message).unwrap_or_else(|_| "null".to_owned()),
            None => "null".to_owned(),
        };
        let _ = write!(
            output,
            "{{\"name\":{name},\"status\":\"{status}\",\"message\":{message}}}"
        );
    }
    let _ = writeln!(
        output,
        "],\"passed\":{},\"failed\":{}}}",
        report.passed, report.failed
    );
    output
}

fn render_test_report_human(report: &TestReport) -> (String, String) {
    let mut output = String::new();
    let mut errors = String::new();
    for test in &report.tests {
        let _ = writeln!(
            output,
            "test {:?} ... {}",
            test.name,
            if test.passed { "ok" } else { "FAILED" }
        );
        if !test.passed {
            let message = test.message.as_deref().unwrap_or("test failed");
            let _ = writeln!(errors, "test {:?} failed: {message}", test.name);
        }
    }
    let header = if report.failed == 0 { "ok" } else { "FAILED" };
    if !output.is_empty() {
        output.push('\n');
    }
    let _ = writeln!(
        output,
        "test result: {header}. {} passed; {} failed",
        report.passed, report.failed
    );
    (output, errors)
}

fn has_json_flag(args: &[OsString]) -> bool {
    args.iter()
        .take_while(|argument| !is_os_arg(argument, "--"))
        .any(|argument| is_os_arg(argument, "--json"))
}

fn usage_error(message: String, json: bool) -> Outcome {
    Outcome::Diagnostics {
        diagnostics: vec![Diagnostic::error(
            DiagnosticCode::INVALID_CLI_USAGE,
            message,
        )],
        sources: SourceMap::new(),
        json,
        exit: ExitCode::Usage.code(),
    }
}

fn top_help() -> String {
    let mut output = String::new();
    let _ = writeln!(output, "yom {VERSION}");
    output.push_str("Statically typed, native-compiled programming language\n");
    output.push_str("\nUsage: yom <COMMAND> [OPTIONS]\n\nCommands:\n");
    for command in COMMANDS {
        let suffix = if command.implemented() {
            ""
        } else {
            " (not implemented yet)"
        };
        let _ = writeln!(
            output,
            "  {:<8} {}{}",
            command.name(),
            command.summary(),
            suffix
        );
    }
    output.push_str("  help     Print this help or help for a command\n");
    output.push_str("\nOptions:\n");
    output.push_str("  -h, --help     Print help\n");
    output.push_str("  -V, --version  Print version\n");
    output
}

fn command_help(command: Command) -> String {
    let name = command.name();
    let summary = command.summary();
    if command == Command::Lsp {
        return format!(
            "{name}: {summary}\n\nUsage: yom lsp\n\nOptions:\n  -h, --help  Print help\n"
        );
    }
    let usage = if command == Command::New {
        format!("Usage: yom {name} [OPTIONS] <DIRECTORY>")
    } else if command == Command::Run {
        format!("Usage: yom {name} [OPTIONS] <FILE> [-- <PROGRAM-ARGS>...]")
    } else if command.implemented() {
        format!("Usage: yom {name} [OPTIONS] <FILE>")
    } else {
        format!("Usage: yom {name} [OPTIONS]")
    };
    let mut options = String::new();
    match command {
        Command::Check => {}
        Command::Build => {
            options.push_str(&format!(
                "  -o <OUTPUT>  Write the executable to OUTPUT\n\
                 \x20              (default: target/{}/debug/<stem>{})\n",
                DEFAULT_TARGET.triple(),
                DEFAULT_TARGET.executable_suffix()
            ));
        }
        Command::Run => {
            options.push_str(
                "      -- <ARGS>...  Forward arguments after the post-source `--` verbatim to the program\n",
            );
        }
        Command::Test => {
            options.push_str(
                "      --filter <SUBSTRING>  Run only tests whose name contains SUBSTRING\n",
            );
        }
        Command::Fmt => {
            options.push_str(
                "      --check  Report whether the file needs formatting without modifying it\n",
            );
        }
        Command::New | Command::Lsp | Command::Inspect => {}
    }
    options.push_str("      --json  Emit machine-readable diagnostics as JSON on stdout\n");
    options.push_str("  -h, --help  Print help\n");
    let status = if command.implemented() {
        String::new()
    } else {
        "\nStatus: not implemented yet. Invoking this command returns error E0001.\n".to_owned()
    };
    format!("{name}: {summary}\n\n{usage}\n\nOptions:\n{options}{status}")
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::fs;
    use std::io::{self, Write};
    use std::sync::atomic::Ordering;

    use super::{
        COMMANDS, Command, ExitCode, Outcome, ParsedOptions, VERSION, command_help,
        parse_command_args, render_test_report_json, run, run_inherited_stdio,
        run_inherited_stdio_os, run_os, top_help,
    };
    use yom_driver::{TestCaseResult, TestReport};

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

    fn os_args(values: &[&str]) -> Vec<OsString> {
        values.iter().map(OsString::from).collect()
    }

    /// A native argument unit that is not valid UTF-8 text: invalid
    /// Linux bytes on Unix, an unpaired surrogate on Windows.
    #[cfg(unix)]
    fn invalid_native_unit() -> OsString {
        use std::os::unix::ffi::OsStringExt;

        OsString::from_vec(vec![0xFF, b'a', 0x80])
    }

    #[cfg(windows)]
    fn invalid_native_unit() -> OsString {
        use std::os::windows::ffi::OsStringExt;

        OsString::from_wide(&[0xD800, 0x0041])
    }

    #[cfg(not(any(unix, windows)))]
    fn invalid_native_unit() -> OsString {
        OsString::from("invalid-native-unit")
    }

    fn parse_run(values: &[&str]) -> ParsedOptions {
        parse_command_args(Command::Run, &os_args(values))
            .unwrap_or_else(|_| panic!("expected successful parse for {values:?}"))
    }

    #[test]
    fn documented_commands_are_recognized() {
        for name in [
            "check", "build", "run", "test", "new", "fmt", "lsp", "inspect",
        ] {
            let command = Command::from_name(name).expect("documented command is recognized");
            assert_eq!(command.name(), name);
            assert!(!command.summary().is_empty());
        }
        assert_eq!(Command::from_name("bogus"), None);
        assert_eq!(Command::from_name("--help"), None);
        for name in ["check", "build", "run", "test", "new", "fmt"] {
            assert!(Command::from_name(name).expect("implemented").implemented());
        }
        assert!(Command::Lsp.implemented());
        assert!(!Command::Inspect.implemented());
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
            let command_text = command_help(command);
            if command == Command::New {
                assert!(command_text.contains(&format!(
                    "Usage: yom {} [OPTIONS] <DIRECTORY>",
                    command.name()
                )));
                assert!(!command_text.contains("not implemented"));
            } else if command == Command::Lsp {
                assert!(command_text.contains("Usage: yom lsp\n"));
            } else if command.implemented() {
                assert!(
                    command_text
                        .contains(&format!("Usage: yom {} [OPTIONS] <FILE>", command.name()))
                );
                assert!(!command_text.contains("not implemented"));
            } else {
                assert!(command_text.contains(&format!("Usage: yom {} [OPTIONS]", command.name())));
                assert!(command_text.contains("error E0001"));
            }
        }
        assert!(help.contains("help     Print this help"));
    }

    #[test]
    fn test_report_json_escapes_names_and_messages() {
        let report = TestReport {
            tests: vec![
                TestCaseResult {
                    name: "quote\"name".to_owned(),
                    index: 0,
                    passed: true,
                    message: None,
                },
                TestCaseResult {
                    name: "fails".to_owned(),
                    index: 1,
                    passed: false,
                    message: Some("line 1\nline 2".to_owned()),
                },
            ],
            passed: 1,
            failed: 1,
        };
        let json = render_test_report_json(&report);
        assert!(json.ends_with('\n'));
        let parsed: serde_json::Value = serde_json::from_str(&json).expect("valid JSON");
        assert_eq!(parsed["schema_version"], 1);
        assert_eq!(parsed["tests"][0]["name"], "quote\"name");
        assert_eq!(parsed["tests"][0]["status"], "passed");
        assert_eq!(parsed["tests"][0]["message"], serde_json::Value::Null);
        assert_eq!(parsed["tests"][1]["status"], "failed");
        assert_eq!(parsed["tests"][1]["message"], "line 1\nline 2");
        assert_eq!(parsed["passed"], 1);
        assert_eq!(parsed["failed"], 1);
    }

    #[test]
    fn write_failure_on_help_returns_internal_exit_code() {
        let mut failing = FailingWriter;
        let mut stderr = Vec::new();
        let code = run(&args(&["--help"]), &mut failing, &mut stderr);
        assert_eq!(code, ExitCode::Internal.code());
        assert!(stderr.is_empty());
    }

    #[test]
    fn write_failure_on_human_diagnostic_returns_internal_exit_code() {
        let mut stdout = Vec::new();
        let mut failing = FailingWriter;
        let code = run(&args(&["build"]), &mut stdout, &mut failing);
        assert_eq!(code, ExitCode::Internal.code());
        assert!(stdout.is_empty());
    }

    #[test]
    fn write_failure_on_json_diagnostic_returns_internal_exit_code() {
        let mut stderr = Vec::new();
        let mut failing = FailingWriter;
        let code = run(&args(&["build", "--json"]), &mut failing, &mut stderr);
        assert_eq!(code, ExitCode::Internal.code());
        assert!(stderr.is_empty());
    }

    #[test]
    fn run_help_documents_the_program_argument_tail() {
        let help = command_help(Command::Run);
        assert!(
            help.contains("Usage: yom run [OPTIONS] <FILE> [-- <PROGRAM-ARGS>...]"),
            "{help}"
        );
        assert!(
            help.contains("Forward arguments after the post-source `--` verbatim"),
            "{help}"
        );
    }

    #[test]
    fn run_tail_starts_only_at_the_post_source_delimiter() {
        // Empty tail: a trailing delimiter alone forwards nothing.
        let parsed = parse_run(&["app.yom", "--"]);
        assert_eq!(parsed.positionals, os_args(&["app.yom"]));
        assert!(parsed.program_args.is_empty());
        assert!(!parsed.json);

        // Empty, spaced, Unicode, flag-like and literal units are
        // kept verbatim; `--json`/`-h` in the tail are program
        // arguments, not compiler options or help.
        let tail = ["", "a b", "雪", "--flag", "--json", "--", "-h", "--help"];
        let mut values = vec!["app.yom", "--"];
        values.extend(tail.iter().copied());
        let parsed = parse_run(&values);
        assert_eq!(parsed.positionals, os_args(&["app.yom"]));
        assert_eq!(parsed.program_args, os_args(&tail));
        assert!(!parsed.json);

        // Compiler options still work after the source, before `--`.
        let parsed = parse_run(&["app.yom", "--json", "--", "x"]);
        assert!(parsed.json);
        assert_eq!(parsed.program_args, os_args(&["x"]));
        let parsed = parse_run(&["--json", "app.yom", "--", "x"]);
        assert!(parsed.json);
        assert_eq!(parsed.program_args, os_args(&["x"]));

        // No delimiter: no tail at all.
        let parsed = parse_run(&["app.yom"]);
        assert!(parsed.program_args.is_empty());
    }

    #[test]
    fn run_pre_source_delimiter_keeps_end_of_options_meaning() {
        // `yom run -- -dash.yom -- x`: the first `--` ends compiler
        // options (the dash-led source is a file), the second starts
        // the tail.
        let parsed = parse_run(&["--", "-dash.yom", "--", "--"]);
        assert_eq!(parsed.positionals, os_args(&["-dash.yom"]));
        assert_eq!(parsed.program_args, os_args(&["--"]));

        // `yom run -- --json`: `--json` is the source file name.
        let parsed = parse_run(&["--", "--json"]);
        assert_eq!(parsed.positionals, os_args(&["--json"]));
        assert!(!parsed.json);
        assert!(parsed.program_args.is_empty());

        // `yom run -- -- x`: the source is literally `--`, so `x`
        // remains an extra positional (checked by the caller).
        let parsed = parse_run(&["--", "--", "x"]);
        assert_eq!(parsed.positionals, os_args(&["--", "x"]));
        assert!(parsed.program_args.is_empty());
    }

    #[test]
    fn run_missing_source_and_extra_positional_stay_positionals() {
        let missing_cases: [&[&str]; 3] = [&[], &["--"], &["--json"]];
        for values in missing_cases {
            let parsed = parse_run(values);
            assert!(
                parsed.positionals.is_empty(),
                "values: {values:?}, positionals: {positionals:?}",
                positionals = parsed.positionals
            );
            assert!(parsed.program_args.is_empty());
        }

        // An extra positional without `--` is not tail text, and a
        // delimiter after it does not rescue it.
        let parsed = parse_run(&["app.yom", "extra"]);
        assert_eq!(parsed.positionals, os_args(&["app.yom", "extra"]));
        assert!(parsed.program_args.is_empty());
        let parsed = parse_run(&["app.yom", "extra", "--", "x"]);
        assert_eq!(parsed.positionals, os_args(&["app.yom", "extra"]));
        assert_eq!(parsed.program_args, os_args(&["x"]));
    }

    #[test]
    fn run_help_and_unknown_options_apply_only_before_the_tail() {
        let Err(Outcome::Stdout { text, exit }) =
            parse_command_args(Command::Run, &os_args(&["app.yom", "--help"]))
        else {
            panic!("`--help` before the tail must print help");
        };
        assert_eq!(exit, ExitCode::Success.code());
        assert!(text.contains("Usage: yom run"));

        let Err(Outcome::Diagnostics { diagnostics, exit, .. }) =
            parse_command_args(Command::Run, &os_args(&["app.yom", "--bogus"]))
        else {
            panic!("unknown option before the tail must be a usage error");
        };
        assert_eq!(exit, ExitCode::Usage.code());
        assert_eq!(diagnostics.len(), 1);

        // The same spellings are inert program arguments after `--`.
        let parsed = parse_run(&["app.yom", "--", "--help", "--bogus"]);
        assert_eq!(parsed.program_args, os_args(&["--help", "--bogus"]));
    }

    #[test]
    fn run_tail_preserves_invalid_native_units_exactly() {
        let invalid = invalid_native_unit();
        let source = invalid.clone();
        let values = vec![
            OsString::from("--"),
            source.clone(),
            OsString::from("--"),
            invalid.clone(),
            OsString::from("tail"),
        ];
        let parsed = parse_command_args(Command::Run, &values)
            .unwrap_or_else(|_| panic!("invalid native units must parse without lossy text"));
        assert_eq!(parsed.positionals, vec![source]);
        assert_eq!(parsed.program_args[0], invalid);
        assert_eq!(parsed.program_args[1], OsString::from("tail"));

        // An invalid unit as the would-be command is a usage error,
        // not a panic from lossy conversion.
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = run_os(&[invalid_native_unit()], &mut stdout, &mut stderr);
        assert_eq!(code, ExitCode::Usage.code());
        assert!(
            String::from_utf8_lossy(&stderr).contains("error[E0002]"),
            "{}",
            String::from_utf8_lossy(&stderr)
        );
    }

    fn usage_string(values: &[&str], inherited: bool) -> (u8, String) {
        let argv = args(values);
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = if inherited {
            run_inherited_stdio(&argv, &mut stdout, &mut stderr)
        } else {
            run(&argv, &mut stdout, &mut stderr)
        };
        assert!(stdout.is_empty());
        (code, String::from_utf8(stderr).expect("diagnostic is UTF-8"))
    }

    fn usage_os(values: &[&str], inherited: bool) -> (u8, String) {
        let argv = os_args(values);
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = if inherited {
            run_inherited_stdio_os(&argv, &mut stdout, &mut stderr)
        } else {
            run_os(&argv, &mut stdout, &mut stderr)
        };
        assert!(stdout.is_empty());
        (code, String::from_utf8_lossy(&stderr).into_owned())
    }

    #[test]
    fn string_and_os_apis_share_run_tail_usage_errors() {
        for inherited in [false, true] {
            for (values, needle) in [
                (&["run"][..], "missing source file"),
                (&["run", "--"][..], "missing source file"),
                (&["run", "app.yom", "extra"][..], "unexpected argument `extra`"),
                (
                    &["run", "--", "app.yom", "extra"][..],
                    "unexpected argument `extra`",
                ),
            ] {
                let (code, stderr) = usage_string(values, inherited);
                assert_eq!(code, ExitCode::Usage.code(), "values: {values:?}");
                assert!(stderr.contains(needle), "values: {values:?}: {stderr}");
                let (code, stderr) = usage_os(values, inherited);
                assert_eq!(code, ExitCode::Usage.code(), "values: {values:?}");
                assert!(stderr.contains(needle), "values: {values:?}: {stderr}");
            }
        }
    }

    fn temp_run_source(label: &str) -> std::path::PathBuf {
        let suffix = super::TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "yom-cli-{label}-{}-{suffix}.yom",
            std::process::id()
        ));
        fs::write(&path, "fn main():\n    print(\"ran\")\n").expect("source writes");
        path
    }

    #[test]
    fn run_string_api_forwards_tail_to_built_program() {
        let source = temp_run_source("run-string-tail");
        let source_text = source.to_str().expect("temp path is UTF-8");
        let argv = args(&[
            "run", source_text, "--", "", "a b", "雪", "--flag", "--",
        ]);
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = run(&argv, &mut stdout, &mut stderr);
        let _ = fs::remove_file(&source);
        assert_eq!(code, ExitCode::Success.code());
        assert_eq!(stdout, b"ran\n".to_vec());
        assert!(stderr.is_empty(), "{}", String::from_utf8_lossy(&stderr));
    }

    #[test]
    fn run_os_api_forwards_invalid_native_tail_to_built_program() {
        let source = temp_run_source("run-os-tail");
        let argv = vec![
            OsString::from("run"),
            source.as_os_str().to_owned(),
            OsString::from("--"),
            OsString::from(""),
            OsString::from("a b"),
            invalid_native_unit(),
            OsString::from("--json"),
        ];
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        let code = run_os(&argv, &mut stdout, &mut stderr);
        let _ = fs::remove_file(&source);
        assert_eq!(code, ExitCode::Success.code());
        assert_eq!(stdout, b"ran\n".to_vec());
        assert!(stderr.is_empty(), "{}", String::from_utf8_lossy(&stderr));
    }
}
