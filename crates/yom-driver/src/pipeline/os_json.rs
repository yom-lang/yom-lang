use super::*;
use yom_mir::{ExecutionOutcome, Interpreter};

#[test]
fn json_fixture_matches_native_and_interpreter() {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/os_json/app/main.yom");
    let dir = std::env::temp_dir().join(format!("yom-json-fixture-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    let exe = dir.join(format!("json_fixture{}", std::env::consts::EXE_SUFFIX));
    let analysis = analyze_path(&source);
    let verified = analysis
        .verified
        .unwrap_or_else(|| panic!("{:?}", analysis.diagnostics));
    let built = crate::build_file(&source, &exe);
    assert!(!built.has_errors(), "{:?}", built.diagnostics);
    let expected = "ok:{\"name\":\"雪\",\"items\":[null,true,{\"n\":1.20e+3}]}\n\
err:duplicate:7\n\
err:syntax:3\n\
err:syntax:7\n\
str:a\"b\\c\n\n\
err:kind\n\
str:😀\n\
err:unicode:1\n\
str:\0\n\
err:syntax:2\n\
ok:{\"a\\u0000b\":\"x\\u0000y\"}\n\
false\n\
true\n\
field:a\0b=some:2\n\
err:kind\n\
int:42\n\
int:-9223372036854775808\n\
err:range\n\
err:notint\n\
err:notint\n\
err:kind\n\
bool:true\n\
bool:false\n\
err:kind\n\
null:yes\n\
null:no\n\
err:trailing:4\n\
err:syntax:0\n\
field:name=some:\"雪\"\n\
field:missing=none\n\
field:empty=some:\"\"\n\
field:nullish=none\n\
at:0=err:kind\n\
at:0=some:null\n\
at:1=some:true\n\
at:2=some:{\"n\":1.20e+3}\n\
at:3=none\n\
at:-1=none\n\
field:name=err:kind\n\
field:n=some:1.20e+3\n\
empty:\n\
sample:{\"limit\":12}\n\
sample-limit:12\n\
sample-original:{\"limit\":12}\n";
    let native = std::process::Command::new(&exe).output().unwrap();
    assert!(native.status.success(), "{native:?}");
    assert_eq!(
        String::from_utf8(native.stdout).unwrap(),
        expected,
        "native output"
    );
    let interpreted = Interpreter::new().run_main(&verified);
    assert_eq!(interpreted.outcome, ExecutionOutcome::Exited { code: 0 });
    assert_eq!(interpreted.stdout, expected, "interpreter output");
    fs::remove_dir_all(dir).unwrap();
}
