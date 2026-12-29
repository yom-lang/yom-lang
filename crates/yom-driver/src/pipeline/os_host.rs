use super::*;
use yom_mir::{ExecutionOutcome, Interpreter};

#[test]
fn os_host_native_and_injected_interpreter_agree() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/os_host/main.yom");
    let dir = std::env::temp_dir().join(format!("yom host 雪 {}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let exe = dir.join(format!("host{}", std::env::consts::EXE_SUFFIX));
    let analysis = analyze_path(&source);
    let verified = analysis
        .verified
        .unwrap_or_else(|| panic!("{:?}", analysis.diagnostics));
    let built = crate::build_file(&source, &exe);
    assert!(!built.has_errors(), "{:?}", built.diagnostics);
    let path = dir.join("tea 雪.txt");
    let limit = 8 * 1024 * 1024;
    for (input, first) in [
        (None, "missing"),
        (Some(vec![0xff]), "invalid text"),
        (Some(vec![0]), "invalid text"),
        (Some(vec![b'a'; limit]), "read"),
        (Some(vec![0xff; limit + 1]), "too large"),
        (None, "invalid path"),
    ] {
        let target = if first == "invalid path" { &dir } else { &path };
        let vars: [(OsString, OsString); 3] = [
            ("YOM_HOST_EMPTY".into(), "".into()),
            ("YOM_HOST_VALUE".into(), "green 雪".into()),
            ("YOM_HOST_PATH".into(), target.as_os_str().to_owned()),
        ];
        let last = if target == &dir {
            "invalid path"
        } else {
            "雪"
        };
        let expected =
            format!("present:\nabsent\npresent:green 雪\ninvalid name\n{first}\n{last}\n");
        for native in [false, true] {
            if let Some(bytes) = &input {
                fs::write(&path, bytes).unwrap();
            }
            let actual = if native {
                let output = std::process::Command::new(&exe)
                    .env_remove("YOM_HOST_MISSING")
                    .envs(vars.iter().cloned())
                    .output()
                    .unwrap();
                assert!(output.status.success(), "{output:?}");
                String::from_utf8(output.stdout).unwrap()
            } else {
                let result = Interpreter::new().run_main_with_environment(&verified, &[], &vars);
                assert_eq!(result.outcome, ExecutionOutcome::Exited { code: 0 });
                result.stdout
            };
            assert_eq!(actual, expected, "native={native}");
            if target == &path {
                assert_eq!(fs::read_to_string(&path).unwrap(), "雪");
                fs::remove_file(&path).unwrap();
            }
        }
    }
    fs::remove_dir_all(dir).unwrap();
}
