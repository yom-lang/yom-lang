//! Handwritten C peers, ordinary imports, no SDK invocation or shared state.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use yom_driver::{build_file, check_file, test_file};

static NEXT: AtomicU64 = AtomicU64::new(0);
const TARGET: &str = if cfg!(windows) {
    "x86_64-pc-windows-msvc"
} else {
    "x86_64-unknown-linux-gnu"
};
const OBJ: &str = if cfg!(windows) {
    "provider.obj"
} else {
    "provider.o"
};
const BIN: &str = if cfg!(windows) {
    "consumer.exe"
} else {
    "consumer"
};
const SCALAR: &str = include_str!("../../../native-lab/foundation/cases/F08/scalar.json");
const GOLDEN: &str = "142a185051f49abf7cb4f1a7c7b6d610e4f7f0ed38a451c64dc7e989104e57ac";

struct Project(PathBuf);
impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn compile(root: &Path, name: &str, text: &str, output: &str, link: bool) {
    fs::write(root.join(name), text).unwrap();
    let mut command = Command::new(if cfg!(windows) { "cl.exe" } else { "cc" });
    command.current_dir(root);
    if cfg!(windows) {
        command.args(["/nologo", "/std:c11", "/MT", "/O2", name]);
        if link {
            command.arg(format!("/Fe{output}"));
        } else {
            command.arg("/c").arg(format!("/Fo{output}"));
        }
    } else {
        command.args(["-std=c11", "-O2", "-fPIC", name, "-o", output]);
        if !link {
            command.arg("-c");
        }
    }
    let result = command.output().unwrap();
    assert!(result.status.success(), "{result:?}");
}

impl Project {
    fn new() -> Self {
        let root = std::env::temp_dir().join(format!(
            "yom-f08-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        Self(root)
    }

    fn source(&self, name: &str, deps: &[&str], text: &str) -> PathBuf {
        let dir = self.0.join(name);
        fs::create_dir_all(&dir).unwrap();
        let mut manifest = format!(
            "schema_version = 1\n[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nentry = \"main.yom\"\n[dependencies]\n"
        );
        for dep in deps {
            manifest.push_str(&format!("{dep} = {{ path = \"../{dep}\" }}\n"));
        }
        fs::write(dir.join("yom.toml"), manifest).unwrap();
        let path = dir.join("main.yom");
        fs::write(&path, text).unwrap();
        path
    }

    fn provider(&self, name: &str, exports: Value, code: &str) {
        let dir = self.0.join(name);
        fs::create_dir(&dir).unwrap();
        let sdk = json!({"schema":4,"abi_major":1,"package":name,"exports":exports,
            "ownership":"read_call_only","panic":"abort"});
        let digest = format!("{:x}", Sha256::digest(format!("{sdk}\n").as_bytes()));
        if name == "picture" {
            assert_eq!(digest, GOLDEN);
        }
        let c = format!(
            "#include <stdint.h>\n#include <string.h>\n#include <assert.h>\n#include <stdio.h>\nconst char marker_{name}[] = \"YNI4-PLAN:{digest}\";\n{code}\n"
        );
        compile(&dir, "provider.c", &c, OBJ, false);
        let sha = format!("{:x}", Sha256::digest(fs::read(dir.join(OBJ)).unwrap()));
        let descriptor = json!({"schema":4,"abi_major":1,"package":name,"target":TARGET,
            "artifact":{"path":OBJ,"sha256":sha},"exports":exports,"system_libraries":[]});
        fs::write(dir.join("native.json"), descriptor.to_string()).unwrap();
        fs::write(dir.join("yom.toml"), format!("schema_version = 1\n[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n[native]\ndescriptor = \"native.json\"\n")).unwrap();
    }

    fn run(&self, source: &Path) -> String {
        let bin = self.0.join(BIN);
        let build = build_file(source, &bin);
        assert!(!build.has_errors(), "{:?}", build.diagnostics);
        let output = Command::new(bin).output().unwrap();
        assert!(output.status.success(), "{output:?}");
        String::from_utf8(output.stdout)
            .unwrap()
            .replace("\r\n", "\n")
    }
}

const SCALAR_C: &str = r#"
static void enter(uint8_t *p) {
    uint64_t n; memcpy(&n,p+8,8);
    assert(!((uintptr_t)p%8) && p[0]==255 && p[1]==255 && n==UINT64_MAX);
    p[0]=0; p[1]=2;
}
int32_t yni4_picture_v1_version(uint8_t *p) { enter(p); p[16]=1; return 0; }
int32_t yni4_picture_v1_flush(uint8_t *p) { enter(p); return 0; }
int32_t yni4_picture_v1_length(const uint8_t *b, uint64_t n, uint8_t *p) {
    enter(p); assert(b && ((!n && !*b) || (n==3 && !b[0] && b[1]==255 && !b[2])));
    memcpy(p+16,&n,8); return 0;
}
int32_t yni4_picture_v1_enabled(uint8_t b, uint8_t *p) {
    enter(p); assert(p[16]==255 && b<2); p[16]=b; return 0;
}
int32_t yni4_picture_v1_mix(double a,int32_t b,double c,int32_t d,double e,int32_t f,
    double g,int32_t h,double i,int32_t j,double k,int32_t l,double m,int32_t n,
    double o,int32_t q,double r,int32_t s,double t,int32_t u,uint8_t *p) {
    enter(p); double ds[]={a,c,e,g,i,k,m,o,r,t}; int32_t ns[]={b,d,f,h,j,l,n,q,s,u};
    double sum=0; for(int z=0;z<10;z++){ assert(ds[z]==z+0.5 && ns[z]==-1-z); sum+=ds[z]+ns[z]; }
    memcpy(p+16,&sum,8); return 0;
}
int32_t yni4_picture_v1_limits(int8_t a,int16_t b,int32_t c,int64_t d,uint8_t e,
    uint16_t f,uint32_t g,uint64_t h,float i,double j,float k,double l,
    int32_t x1,int32_t x2,int32_t x3,int32_t x4,int32_t x5,int32_t x6,int32_t x7,
    int32_t x8,int32_t x9,int32_t x10,int32_t x11,int32_t x12,int32_t x13,int32_t x14,
    int32_t x15,int32_t x16,int32_t x17,int32_t x18,int32_t x19,uint8_t *p) {
    enter(p); assert(a==INT8_MIN && b==INT16_MIN && c==INT32_MIN && d==INT64_MIN);
    assert(e==UINT8_MAX && f==UINT16_MAX && g==UINT32_MAX && h==UINT64_MAX);
    uint32_t si; uint64_t sj; memcpy(&si,&i,4); memcpy(&sj,&j,8);
    assert(si==0x80000000u && sj==(UINT64_C(1)<<63) && k==1.25f && l==2.5);
    int32_t xs[]={x1,x2,x3,x4,x5,x6,x7,x8,x9,x10,x11,x12,x13,x14,x15,x16,x17,x18,x19};
    for(int z=0;z<19;z++) assert(xs[z]==z+1); return 0;
}
"#;

#[test]
fn f08_scalar_import_and_test() {
    let project = Project::new();
    let sdk: Value = serde_json::from_str(SCALAR).unwrap();
    project.provider("picture", sdk["exports"].clone(), SCALAR_C);
    let source = project.source("app", &["picture"], r#"import picture
fn main():
    var data = buffer_new()
    match picture.version():
        case Result.Ok(n):
            print(n)
        case Result.Err(e):
            assert false
    match picture.length(data):
        case Result.Ok(n):
            print(n)
        case Result.Err(e):
            assert false
    buffer_push(data, 0)
    buffer_push(data, 255)
    buffer_push(data, 0)
    match picture.length(data):
        case Result.Ok(n):
            print(n)
        case Result.Err(e):
            assert false
    match picture.enabled(true):
        case Result.Ok(b):
            assert b
        case Result.Err(e):
            assert false
    match picture.enabled(false):
        case Result.Ok(b):
            assert not b
        case Result.Err(e):
            assert false
    match picture.flush():
        case Result.Ok:
            assert true
        case Result.Err(e):
            assert false
    match picture.mix(0.5, -1, 1.5, -2, 2.5, -3, 3.5, -4, 4.5, -5, 5.5, -6, 6.5, -7, 7.5, -8, 8.5, -9, 9.5, -10):
        case Result.Ok(n):
            assert n == -5.0
        case Result.Err(e):
            assert false
    match picture.limits(-128, -32768, -2147483648, -9223372036854775808, 255, 65535, 4294967295, 18446744073709551615, -0.0, -0.0, 1.25, 2.5, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19):
        case Result.Ok:
            assert true
        case Result.Err(e):
            assert false

test "scalar":
    match picture.version():
        case Result.Ok(n):
            assert n == 1
        case Result.Err(e):
            assert false
"#);
    let check = check_file(&source);
    assert!(!check.has_errors(), "{:?}", check.diagnostics);
    assert_eq!(project.run(&source), "1\n0\n3\n");
    let tests = test_file(&source, None);
    assert_eq!(tests.report.expect("report").passed, 1);
}

fn failures(project: &Project, package: &str) {
    project.provider(package, json!({
        "version":{"symbol":format!("yni4_{package}_v1_version"),"inputs":[],"result":"i32","detail_capacity":0},
        "flush":{"symbol":format!("yni4_{package}_v1_flush"),"inputs":[],"result":"void","detail_capacity":0},
        "probe":{"symbol":format!("yni4_{package}_v1_probe"),"inputs":[{"name":"id","mode":"read","type":"i32"}],"result":"bool","detail_capacity":2}
    }), &r#"
int32_t yni4_a_v1_version(uint8_t *p) { fputc('C',stderr); p[0]=0; p[16]=1; return 0; }
int32_t yni4_a_v1_flush(uint8_t *p) { fputc('C',stderr); p[0]=0; return 0; }
int32_t yni4_a_v1_probe(int32_t id, uint8_t *p) {
    fputc('C',stderr);
    assert(p[0]==255 && p[1]==255 && p[24]==255);
    if(id<=3) { p[0]=2; return id; }
    if(id==4) return 0;
    if(id==5) { p[0]=2; return 0; }
    if(id<=7) { p[0]=0; if(id==7) p[24]=2; return 0; }
    p[0]=1; p[24]=2;
    int32_t code=987; memcpy(p+4,&code,4);
    if(id==8) return 0;
    if(id==9) { p[1]=2; return 0; }
    if(id==10) { p[1]=0; return 0; }
    p[1]=1; if(id==11) return 0;
    uint64_t n=id==12?3:id==13?0:2;
    memcpy(p+8,&n,8); p[16]=0; p[17]=255; return 0;
}
"#.replace("yni4_a_", &format!("yni4_{package}_")));
}

const OBSERVE: &str = r#"fn observe(e: a.NativeFailure):
    match e.kind:
        case a.NativeFailureKind.Transport:
            print("T")
        case a.NativeFailureKind.Protocol:
            print("P")
        case a.NativeFailureKind.Domain:
            print("D")
    print(e.code)
    match clone(e.detail):
        case Option.None:
            print("N")
        case Option.Some(bytes):
            print(buffer_len(bytes))
            if buffer_len(bytes) == 2:
                assert buffer_get(bytes, 0) == 0
                assert buffer_get(bytes, 1) == 255
"#;

fn observe_call(call: &str, void: bool) -> String {
    let payload = if void { "" } else { "(value)" };
    format!(
        "    match {call}:\n        case Result.Ok{payload}:\n            print(7)\n        case Result.Err(e):\n            observe(e)\n"
    )
}

#[test]
fn f08_atomic_outcomes() {
    let project = Project::new();
    failures(&project, "a");
    let mut text = format!("import a\n{OBSERVE}\nfn main():\n");
    let mut expected = String::new();
    for id in [-1, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14] {
        text.push_str(&observe_call(&format!("a.probe({id})"), false));
        match id {
            1..=3 => expected.push_str(&format!("T\n{id}\nN\n")),
            10 => expected.push_str("D\n987\nN\n"),
            13 => expected.push_str("D\n987\n0\n"),
            14 => expected.push_str("D\n987\n2\n"),
            _ => expected.push_str("P\n0\nN\n"),
        }
    }
    let source = project.source("app", &["a"], &text);
    assert_eq!(project.run(&source), expected);
}

#[test]
fn f08_relay_preserves_native_declaration_identity() {
    let project = Project::new();
    failures(&project, "a");
    failures(&project, "b");
    project.source(
        "relay",
        &["a"],
        "import a\npub fn version() -> Result[i32, a.NativeFailure]:\n    return a.version()\n",
    );
    let text = concat!(
        "import a\nimport b\nimport relay\n",
        "fn forward() -> Result[i32, a.NativeFailure]:\n    return relay.version()\n",
        "fn main():\n    match forward():\n        case Result.Ok(n):\n            print(n)\n        case Result.Err(e):\n            print(e.code)\n",
        "    match b.version():\n        case Result.Ok(n):\n            print(n)\n        case Result.Err(e):\n            print(e.code)\n"
    );
    let source = project.source("app", &["a", "b", "relay"], text);
    assert_eq!(project.run(&source), "1\n1\n");
    fs::write(&source, text.replace("a.NativeFailure", "b.NativeFailure")).unwrap();
    let bad = check_file(&source);
    assert!(bad.has_errors() && !bad.internal, "{:?}", bad.diagnostics);
}

// A child test process is the only process given a custom linker. The shim
// substitutes an instrumented build of the actual C runtime for its archive;
// it leaves the generated object, native artifact and linker flags untouched.
const LINKER: &str = r#"
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#include <process.h>
int main(int argc, char **argv) {
    if(argc < 7 || !strstr(argv[5],"yom-runtime-")) return 1;
    argv[0]="cl.exe"; argv[5]=getenv("F08_TEST_RUNTIME");
    for(int i=1;i<argc;i++) if(strchr(argv[i],' ')) {
        size_t n=strlen(argv[i]); char *quoted=malloc(n+3);
        quoted[0]='"'; memcpy(quoted+1,argv[i],n); quoted[n+1]='"'; quoted[n+2]=0; argv[i]=quoted;
    }
    return (int)_spawnvp(_P_WAIT, argv[0], (const char *const *)argv);
}
#else
#include <unistd.h>
int main(int argc, char **argv) {
    if(argc < 6 || !strstr(argv[4],"yom-runtime-")) return 1;
    argv[0]="cc"; argv[4]=getenv("F08_TEST_RUNTIME"); execvp(argv[0],argv); return 1;
}
#endif
"#;

#[test]
fn f08_instrumented_link_child() {
    let Some(root) = std::env::var_os("F08_TEST_ROOT") else {
        return;
    };
    let root = PathBuf::from(root);
    let build = build_file(&root.join("app/main.yom"), &root.join(BIN));
    assert!(!build.has_errors(), "{:?}", build.diagnostics);
}

fn instrumented_runtime() -> String {
    // No production failpoints. Track only the actual acquired owner, not
    // independent clones made while the Yom observer examines its detail.
    let source = include_str!("../../yom-runtime/src/runtime.c");
    source.replace("void yom_free(void *pointer) {", "static void *tracked_detail;\nvoid yom_free(void *pointer) {\n    if (pointer && pointer == tracked_detail) { tracked_detail = NULL; fputc('a',stderr); }")
        .replace("    memcpy(slot, &frame, sizeof(frame));", "    fputc('S',stderr); memcpy(slot, &frame, sizeof(frame));")
        .replace("        yom_free(frame);", "        fputc('s',stderr); yom_free(frame);")
        .replace("    memset(out, 0, 16);", "    memset(out, 0, 16); if (getenv(\"F08_REJECT_S\")) goto protocol;")
        .replace("        detail = yom_copy_bytes(frame + 16, length, line, column);", "        detail = yom_copy_bytes(frame + 16, length, line, column); assert(!tracked_detail); tracked_detail = detail; fputc('A',stderr); if (getenv(\"F08_REJECT_A\")) goto protocol;")
        .replace("    memcpy(out + 8, &detail, sizeof(detail));", "    if (detail) fputc('T',stderr); memcpy(out + 8, &detail, sizeof(detail));")
        .replace("void yom_check_leaks(void) {", "void yom_check_leaks(void) { if (tracked_detail) abort();")
        .replace("static void *tracked_detail;", "#include <assert.h>\nstatic void *tracked_detail;")
}

#[test]
fn f08_recoverable_cleanup() {
    let project = Project::new();
    failures(&project, "a");
    let shim = if cfg!(windows) {
        "driver.exe"
    } else {
        "driver"
    };
    let runtime = if cfg!(windows) {
        "runtime.obj"
    } else {
        "runtime.o"
    };
    compile(&project.0, "driver.c", LINKER, shim, true);
    compile(
        &project.0,
        "runtime.c",
        &instrumented_runtime(),
        runtime,
        false,
    );
    let mut text = format!(
        "import a\n{OBSERVE}\nfn relay() -> Result[bool, a.NativeFailure]:\n    return a.probe(14)\nfn propagate() -> Result[bool, a.NativeFailure]:\n    let ok = a.probe(14)?\n    return Result.Ok(ok)\nfn main():\n"
    );
    for call in [
        "a.probe(14)",
        "a.probe(13)",
        "a.probe(10)",
        "a.version()",
        "a.flush()",
        "relay()",
        "propagate()",
    ] {
        text.push_str(&observe_call(call, call == "a.flush()"));
    }
    text.push_str("    var i = 0\n    while i < 2:\n");
    for line in observe_call("a.probe(14)", false).lines() {
        text.push_str(&format!("    {line}\n"));
    }
    text.push_str("        i = i + 1\n");
    project.source("app", &["a"], &text);
    let status = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "f08_instrumented_link_child", "--nocapture"])
        .env("F08_TEST_ROOT", &project.0)
        .env("YOM_CC", project.0.join(shim))
        .env("F08_TEST_RUNTIME", project.0.join(runtime))
        .status()
        .unwrap();
    assert!(status.success());
    let protocol = "P\n0\nN\n";
    let domain = "D\n987\n2\n";
    for (reject, expected, trace) in [
        ("S", protocol.repeat(9), "SCs".repeat(9)),
        (
            "A",
            format!(
                "{}D\n987\nN\n7\n7\n{}",
                protocol.repeat(2),
                protocol.repeat(4)
            ),
            format!("{}SCSCSC{}sss", "SCAas".repeat(2), "SCAas".repeat(4)),
        ),
        (
            "",
            format!("{domain}D\n987\n0\nD\n987\nN\n7\n7\n{}", domain.repeat(4)),
            "SCATaSCATaSCSCSCSCATsaSCATsaSCATasSCATassssss".to_owned(),
        ),
    ] {
        let mut command = Command::new(project.0.join(BIN));
        command
            .env_remove("F08_REJECT_S")
            .env_remove("F08_REJECT_A");
        if !reject.is_empty() {
            command.env(format!("F08_REJECT_{reject}"), "1");
        }
        let result = command.output().unwrap();
        assert!(result.status.success(), "{result:?}");
        assert_eq!(
            String::from_utf8(result.stdout)
                .unwrap()
                .replace("\r\n", "\n"),
            expected
        );
        assert_eq!(
            String::from_utf8(result.stderr).unwrap(),
            trace,
            "reject {reject}"
        );
    }
}

#[test]
fn f08_all_scalar_return_widths_and_signed_zero() {
    let project = Project::new();
    let mut exports = json!({});
    let mut c = String::new();
    let mut source = String::from("import widths\nfn main():\n");
    for (ty, cty, value) in [
        ("i8", "int8_t", "-128"),
        ("i16", "int16_t", "-32768"),
        ("i32", "int32_t", "-2147483648"),
        ("i64", "int64_t", "-9000000000"),
        ("u8", "uint8_t", "255"),
        ("u16", "uint16_t", "65535"),
        ("u32", "uint32_t", "4294967295"),
        ("u64", "uint64_t", "18446744073709551615"),
        ("f32", "float", "-0.0"),
        ("f64", "double", "-0.0"),
    ] {
        let name = format!("read_{ty}");
        let symbol = format!("yni4_widths_v1_{name}");
        exports[&name] = json!({"inputs":[], "symbol":symbol, "detail_capacity":0, "result":ty});
        let literal = if ty == "u64" { "UINT64_MAX" } else { value };
        c.push_str(&format!("int32_t {symbol}(uint8_t *p) {{ {cty} n={literal}; p[0]=0; memset(p+16,0xa5,8); memcpy(p+16,&n,sizeof(n)); return 0; }}\n"));
        source.push_str(&format!("    match widths.{name}():\n        case Result.Ok(n):\n            assert n == {value}\n"));
        if ty.starts_with('f') {
            let check = format!("check_{ty}");
            let checker = format!("yni4_widths_v1_{check}");
            exports[&check] = json!({"inputs":[{"name":"x","type":ty,"mode":"read"}], "symbol":checker,"detail_capacity":0,"result":"void"});
            c.push_str(&format!("int32_t {checker}({cty} x,uint8_t *p) {{ {cty} z=-0.0; assert(!memcmp(&x,&z,sizeof(z))); p[0]=0; return 0; }}\n"));
            source.push_str(&format!("            match widths.{check}(n):\n                case Result.Ok:\n                    assert true\n                case Result.Err(e):\n                    assert false\n"));
        }
        source.push_str("        case Result.Err(e):\n            assert false\n");
    }
    project.provider("widths", exports, &c);
    let path = project.source("app", &["widths"], &source);
    assert_eq!(project.run(&path), "");
}

#[test]
fn f08_wrong_plan_rejected_even_with_matching_artifact_hash() {
    let project = Project::new();
    failures(&project, "a");
    let source = project.source("app", &["a"], "import a\nfn main():\n    match a.version():\n        case Result.Ok(n):\n            print(n)\n        case Result.Err(e):\n            print(e.code)\n");
    let path = project.0.join("a/native.json");
    let mut descriptor: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    // Change the plan, leaving both the artifact and its correct hash intact.
    descriptor["exports"]["probe"]["detail_capacity"] = json!(3);
    fs::write(path, descriptor.to_string()).unwrap();
    let check = check_file(&source);
    assert!(check.has_errors() && !check.internal);
    assert!(
        check
            .diagnostics
            .iter()
            .any(|d| d.message.contains("YNI4-PLAN")),
        "{:?}",
        check.diagnostics
    );
}
