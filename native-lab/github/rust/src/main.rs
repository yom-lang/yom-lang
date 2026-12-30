use std::{
    env,
    io::{self, Write},
    path::Path,
    process::ExitCode,
};
use yom_driver::target;

mod github;
#[allow(dead_code)]
#[path = "../../../../crates/yom-driver/src/native.rs"]
mod native;
mod packages;
#[allow(dead_code)]
#[path = "../../../../crates/yom-driver/src/project.rs"]
mod project;
#[cfg(test)]
mod tests;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;
const META: usize = 1 << 20;

#[derive(Clone, Copy, PartialEq)]
enum Command<'a> {
    Add(&'a str),
    Restore,
    Verify,
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let command = match args.first().and_then(|a| a.to_str()) {
        Some("add") if args.len() == 2 => args[1].to_str().map(Command::Add),
        Some("restore") if args.len() == 1 => Some(Command::Restore),
        Some("verify") if args.len() == 1 => Some(Command::Verify),
        Some("add" | "restore" | "verify") => None,
        _ => {
            let mut out = io::stdout().lock();
            let mut err = io::stderr().lock();
            let code = yom_cli::run_inherited_stdio_os(&args, &mut out, &mut err);
            let _ = out.flush();
            let _ = err.flush();
            return ExitCode::from(code);
        }
    };
    let Some(command) = command else {
        eprintln!("usage: yom add github.com/owner/repo@vX.Y.Z | restore | verify");
        return 2.into();
    };
    match packages::manage(Path::new("."), command, github::fetch, |from, to| {
        std::fs::rename(from, to)
    }) {
        Ok(count) => {
            println!("verified {count} package(s)");
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("yom package: {e}");
            ExitCode::FAILURE
        }
    }
}
