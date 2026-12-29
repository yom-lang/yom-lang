use super::*;
use std::io::{Read, Write};
use std::process::Command;
use yom_mir::{ExecutionOutcome, Interpreter};

#[test]
fn interactive_workers() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let dir = std::env::temp_dir().join(format!("yom duplex {}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let database = dir.join("inventory.db");
    let python = std::env::var_os("YOM_PYTHON3")
        .unwrap_or_else(|| if cfg!(windows) { "python" } else { "python3" }.into());
    let setup = Command::new(python)
        .args([
            "-c",
            concat!(
                "import sqlite3, sys\n",
                "with sqlite3.connect(sys.argv[1]) as db:\n",
                " db.execute('CREATE TABLE items(name, quantity, price_cents)')\n",
                " db.execute(\"INSERT INTO items VALUES ('Tea', 3, 125)\")\n",
                "sys.stdout.buffer.write(sys.executable.encode('utf-8'))",
            ),
        ])
        .arg(&database)
        .output()
        .unwrap();
    assert!(setup.status.success(), "{setup:?}");
    let python = OsString::from(String::from_utf8(setup.stdout).unwrap());
    let app = root.join("../../examples/sqlite_inventory");
    let interpret = |source: &Path, args: &[OsString], expected: &str| {
        let analysis = analyze_path(source);
        let verified = analysis
            .verified
            .unwrap_or_else(|| panic!("{:?}", analysis.diagnostics));
        let result = Interpreter::new().run_main_with_arguments(&verified, args);
        assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
        assert_eq!(result.stdout, expected);
    };
    interpret(
        &app.join("main.yom"),
        &[
            python.clone(),
            app.join("worker.py").into(),
            database.into(),
        ],
        concat!(
            "worker: total query ok\nItems: 1, units: 3\n",
            "worker: low query ok\nLow stock: LOW 5 Tea=3\n",
            "worker: value query ok\nStock value: 3 dollars 75 cents\n",
            "worker: stdin closed\nWorker answered 3 requests\nWorker exited: 0\n",
        ),
    );
    let source = root.join("tests/fixtures/os_process/duplex.yom");
    let args = [
        python,
        "-c".into(),
        concat!(
            "import sys\n",
            "sys.stdout.buffer.write(b'\\0' * 262144)\n",
            "sys.stderr.buffer.write(b'\\xff' * 262144)\n",
            "sys.exit(7 if sys.stdin.buffer.read() == b'ab' * 131072 else 8)",
        )
        .into(),
    ];
    let expected = "262144\n262144\n7\ncancelled\n";
    interpret(&source, &args, expected);
    let exe = dir.join(format!("duplex{}", std::env::consts::EXE_SUFFIX));
    let built = crate::build_file(&source, &exe);
    assert!(!built.has_errors(), "{:?}", built.diagnostics);
    let output = Command::new(exe).args(args).output().unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(output.stdout, expected.as_bytes());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn capture_child() {
    let args: Vec<_> = std::env::args().skip_while(|a| a != "--").skip(1).collect();
    if args.first().map(String::as_str) != Some("yom-child") {
        return;
    }
    assert_eq!(args[1], "雪 \"quoted\" \\");
    assert_eq!(args[2], "");
    assert_eq!(std::env::current_dir().unwrap(), Path::new(&args[3]));
    assert_eq!(std::env::var("PATH").unwrap(), args[4]);
    assert_eq!(std::io::stdin().read(&mut [0]).unwrap(), 0);
    let size = |n: usize| args[n].parse::<usize>().unwrap();
    let mut stdout = vec![0; size(5)];
    let mut stderr = vec![255; size(6)];
    if let Some(dir) = args.get(8) {
        for (index, (out, err)) in stdout
            .chunks_mut(8192)
            .zip(stderr.chunks_mut(8192))
            .enumerate()
        {
            out[..8].copy_from_slice(&index.to_le_bytes());
            err[..8].copy_from_slice(&index.to_be_bytes());
            std::io::stdout().write_all(out).unwrap();
            std::io::stderr().write_all(err).unwrap();
        }
        std::io::stdout().flush().unwrap();
        std::io::stderr().flush().unwrap();
        // Both streams must already have reached the parent's files before exit.
        for name in ["live.out", "live.err"] {
            assert!(fs::metadata(Path::new(dir).join(name)).unwrap().len() >= size(5) as u64);
        }
        std::process::exit(7);
    }
    std::io::stdout().write_all(&stdout).unwrap();
    std::io::stdout().flush().unwrap();
    std::io::stderr().write_all(&stderr).unwrap();
    #[cfg(unix)]
    if args[7] == "signal" {
        std::process::abort();
    }
    std::process::exit(args[7].parse().unwrap());
}

#[test]
fn stream_interpreter_child() {
    if std::env::var_os("YOM_STREAM_INTERPRETER_CHILD").is_none() {
        return;
    }
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/os_process/main.yom");
    let verified = analyze_path(&source).verified.unwrap();
    let args: Vec<_> = std::env::args_os()
        .skip_while(|v| v != "--")
        .skip(1)
        .collect();
    let result = Interpreter::new().run_main_with_arguments(&verified, &args);
    assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
    assert_eq!(result.stdout, "0\n0\n7\n");
}

#[test]
fn os_process_native_and_interpreter_agree() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/os_process/main.yom");
    let dir = std::env::temp_dir().join(format!("yom process 雪 {}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let exe = dir.join(format!("process{}", std::env::consts::EXE_SUFFIX));
    let analysis = analyze_path(&source);
    let verified = analysis
        .verified
        .unwrap_or_else(|| panic!("{:?}", analysis.diagnostics));
    let built = crate::build_file(&source, &exe);
    assert!(!built.has_errors(), "{:?}", built.diagnostics);
    let check_mode = |mode: &str, args: &[OsString], expected: &str| {
        let args = [vec![OsString::from(mode)], args.to_vec()].concat();
        let result = Interpreter::new().run_main_with_arguments(&verified, &args);
        assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
        assert_eq!(result.stdout, expected, "interpreter");
        let native = Command::new(&exe).args(args).output().unwrap();
        assert!(native.status.success(), "{native:?}");
        assert_eq!(
            String::from_utf8(native.stdout).unwrap(),
            expected,
            "native"
        );
    };
    let check = |args: &[OsString], expected: &str| check_mode("capture", args, expected);
    check(&["".into()], "path\n");
    check_mode("negative", &[dir.join("missing.exe").into()], "argument\n");
    check(&["relative.cmd".into()], "path\n");
    check(&[dir.join("missing.exe").into()], "launch\n");
    #[cfg(windows)]
    for name in ["run.BaT", "run.CmD", ".cmd", "run.cmd. ", "run.bat "] {
        check(&[dir.join(name).into()], "argument\n");
    }
    let child = std::env::current_exe().unwrap();
    #[cfg(windows)]
    for path in [r"\\", "//", r"\\server", r"\\server\"] {
        check(&[path.into()], "path\n");
    }
    let arguments = |out: usize, err: usize, code: &str| -> Vec<OsString> {
        vec![
            child.clone().into(),
            "--exact".into(),
            "pipeline::os_process::capture_child".into(),
            "--nocapture".into(),
            "--".into(),
            "yom-child".into(),
            "雪 \"quoted\" \\".into(),
            "".into(),
            std::env::current_dir().unwrap().into(),
            std::env::var_os("PATH").unwrap(),
            out.to_string().into(),
            err.to_string().into(),
            code.into(),
        ]
    };
    // Account for libtest's platform-dependent preamble before the child exits.
    let probe = Command::new(&child)
        .args(&arguments(0, 0, "7")[1..])
        .output()
        .unwrap();
    assert_eq!(probe.status.code(), Some(7), "{probe:?}");
    let prefix = probe.stdout.len();
    let cap = 8 * 1024 * 1024;
    check(
        &arguments(cap - prefix, cap, "7"),
        &format!("{cap}\n{cap}\n7\n"),
    );
    check_mode(
        "limit",
        &arguments(cap - prefix, cap, "7"),
        &format!("{cap}\n{cap}\n7\n"),
    );
    check_mode("limit", &arguments(cap - prefix + 1, 0, "7"), "capture\n");
    check_mode("limit", &arguments(0, cap + 1, "7"), "capture\n");
    let large = 9 * 1024 * 1024;
    check(
        &arguments(large, large, "7"),
        &format!("{}\n{large}\n7\n", prefix + large),
    );
    for native in [true, false] {
        let mut command = Command::new(if native { &exe } else { &child });
        if !native {
            command.env("YOM_STREAM_INTERPRETER_CHILD", "1").args([
                "--exact",
                "pipeline::os_process::stream_interpreter_child",
                "--nocapture",
                "--",
            ]);
        }
        let out = dir.join("live.out");
        let err = dir.join("live.err");
        let status = command
            .arg("stream")
            .args(arguments(large, large, "7"))
            .arg(&dir)
            .stdout(fs::File::create(&out).unwrap())
            .stderr(fs::File::create(&err).unwrap())
            .status()
            .unwrap();
        assert!(status.success());
        let stdout = fs::read(out).unwrap();
        let stderr = fs::read(err).unwrap();
        assert_eq!(stderr.len(), large);
        let start = stdout.iter().position(|b| *b == 0).unwrap();
        if native {
            assert_eq!(&stdout[start + large..], b"0\n0\n7\n");
        }
        for index in 0..large / 8192 {
            let at = index * 8192;
            assert_eq!(&stdout[start + at..start + at + 8], &index.to_le_bytes());
            assert_eq!(&stderr[at..at + 8], &index.to_be_bytes());
        }
    }
    #[cfg(unix)]
    check(&arguments(0, 0, "signal"), &format!("{prefix}\n0\n-6\n"));
    #[cfg(windows)]
    check(
        &arguments(0, 0, "-1"),
        &format!("{prefix}\n0\n4294967295\n"),
    );
    fs::remove_dir_all(dir).unwrap();
}
