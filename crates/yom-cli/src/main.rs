//! `yom` executable entry point.

mod lsp;

use std::ffi::OsString;
use std::io::{self, Write};
use std::process::ExitCode;

fn main() -> ExitCode {
    // Keep native argument units intact (ADR-029): a lossy `String`
    // conversion here would corrupt invalid Linux bytes or unpaired
    // Windows surrogates in the `yom run <file> -- <args>` tail before
    // the library ever sees them.
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();

    let stdout = io::stdout();
    let stderr = io::stderr();
    let mut stdout = stdout.lock();
    let mut stderr = stderr.lock();

    if matches!(args.as_slice(), [command] if command.as_os_str() == "lsp") {
        return match lsp::serve(io::stdin().lock(), &mut stdout) {
            Ok(true) => ExitCode::SUCCESS,
            Ok(false) => ExitCode::FAILURE,
            Err(error) => {
                let _ = writeln!(stderr, "yom lsp: {error}");
                ExitCode::FAILURE
            }
        };
    }
    let code = yom_cli::run_inherited_stdio_os(&args, &mut stdout, &mut stderr);
    let _ = stdout.flush();
    let _ = stderr.flush();
    ExitCode::from(code)
}
