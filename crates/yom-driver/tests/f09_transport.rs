//! Handwritten peers. Only the child linker sees the instrumented runtime.
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yom_driver::{build_file, check_file};

const OBJ: &str = if cfg!(windows) { "peer.obj" } else { "peer.o" };
const BIN: &str = if cfg!(windows) { "app.exe" } else { "run" };
static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Project(PathBuf);

impl Drop for Project {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn compile(dir: &Path, file: &str, text: &str, output: &str, link: bool) {
    fs::write(dir.join(file), text).unwrap();
    let mut cc = Command::new(if cfg!(windows) { "cl.exe" } else { "cc" });
    cc.current_dir(dir);
    if cfg!(windows) {
        cc.args(["/nologo", "/std:c11", "/MT", "/O2", file]);
        if link {
            cc.arg(format!("/Fe{output}"));
        } else {
            cc.arg("/c").arg(format!("/Fo{output}"));
        }
    } else {
        cc.args(["-std=c11", "-O2", "-fPIC", file, "-o", output]);
        if !link {
            cc.arg("-c");
        }
    }
    let result = cc.output().unwrap();
    assert!(result.status.success(), "{result:?}");
}

impl Project {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!(
            "f09-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&dir).unwrap();
        Self(dir)
    }

    fn package(&self, name: &str, suffix: &str) -> PathBuf {
        let dir = self.0.join(name);
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("yom.toml"),
            format!(
                "schema_version = 1\n[package]\nname = \"{name}\"\nversion = \"0.1.0\"\n{suffix}"
            ),
        )
        .unwrap();
        dir
    }

    fn source(&self, name: &str, deps: &[&str], source: &str) -> PathBuf {
        let mut suffix = String::from("entry = \"main.yom\"\n[dependencies]\n");
        for dep in deps {
            suffix.push_str(&format!("{dep} = {{ path = \"../{dep}\" }}\n"));
        }
        let path = self.package(name, &suffix).join("main.yom");
        fs::write(&path, source).unwrap();
        path
    }

    fn peer(&self, name: &str, exports: Value, code: &str) {
        let dir = self.package(name, "[native]\ndescriptor = \"native.json\"\n");
        let sdk = json!({"schema":4,"abi_major":1,"package":name,"exports":exports,
            "ownership":"read_call_only","panic":"abort"});
        let digest = format!("{:x}", Sha256::digest(format!("{sdk}\n").as_bytes()));
        compile(
            &dir,
            "peer.c",
            &format!(
                "#include <stdint.h>\n#include <assert.h>\n#include <stdio.h>\n#include <stdlib.h>\n#include <string.h>\nconst char marker_{name}[]=\"YNI4-PLAN:{digest}\";\n{code}"
            ),
            OBJ,
            false,
        );
        let target = if cfg!(windows) {
            "x86_64-pc-windows-msvc"
        } else {
            "x86_64-unknown-linux-gnu"
        };
        let sha = format!("{:x}", Sha256::digest(fs::read(dir.join(OBJ)).unwrap()));
        let descriptor = json!({"schema":4,"abi_major":1,"package":name,"target":target,
            "artifact":{"path":OBJ,"sha256":sha},"exports":exports,"system_libraries":[]});
        fs::write(dir.join("native.json"), descriptor.to_string()).unwrap();
    }

    fn instrument(&self) {
        let shim = if cfg!(windows) { "shim.exe" } else { "shim" };
        let runtime = if cfg!(windows) {
            "runtime.obj"
        } else {
            "runtime.o"
        };
        compile(&self.0, "shim.c", SHIM, shim, true);
        compile(&self.0, "runtime.c", &runtime_source(), runtime, false);
        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "f09_link_child", "--nocapture"])
            .env("F09_ROOT", &self.0)
            .env("YOM_CC", self.0.join(shim))
            .env("F09_RUNTIME", self.0.join(runtime))
            .status()
            .unwrap();
        assert!(status.success());
    }

    fn run(&self, case: &str, id: i32, stdout: &str, trace: &str) {
        let output = Command::new(self.0.join(BIN))
            .env("F09_ID", id.to_string())
            .env("F09_WRAPPER", if case == "09a-width3" { "1" } else { "0" })
            .output()
            .unwrap();
        assert!(output.status.success(), "{case}: {output:?}");
        assert_eq!(
            String::from_utf8(output.stdout)
                .unwrap()
                .replace("\r\n", "\n"),
            stdout,
            "{case}"
        );
        assert_eq!(String::from_utf8(output.stderr).unwrap(), trace, "{case}");
    }
}

const SHIM: &str = r#"
#include <stdlib.h>
#include <string.h>
#ifdef _WIN32
#include <process.h>
int main(int argc, char **argv) {
    if(argc < 7 || !strstr(argv[5],"yom-runtime-")) return 1;
    argv[0]="cl.exe"; argv[5]=getenv("F09_RUNTIME");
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
    argv[0]="cc"; argv[4]=getenv("F09_RUNTIME"); execvp(argv[0],argv); return 1;
}
#endif
"#;

#[test]
fn f09_link_child() {
    if let Some(root) = std::env::var_os("F09_ROOT") {
        let root = PathBuf::from(root);
        let build = build_file(&root.join("app/main.yom"), &root.join(BIN));
        assert!(!build.has_errors(), "{:?}", build.diagnostics);
    }
}

// S/s scratch, C provider, R status, T tag, D code, P presence, L length,
// B boolean, U UTF-8, numeric slot indices in declaration order. Owners are
// tracked by actual allocation base (strings have an eight-byte header).
fn runtime_source() -> String {
    let mut source = include_str!("../../yom-runtime/src/runtime.c").replace("\r\n", "\n");
    for (needle, replacement) in [
        (
            "void yom_free(void *pointer) {",
            r#"
static void *tracked[64];
void yom_free(void *pointer) {
    for (int j=0; pointer && j<64; ++j) if (pointer==tracked[j]) {
        fputc('a'+j,stderr); tracked[j]=NULL;
    }"#,
        ),
        (
            "void yom_check_leaks(void) {",
            "void yom_check_leaks(void) { for(int j=0;j<64;j++) if(tracked[j]) abort();",
        ),
        (
            "uint64_t yom_buffer_len(const YomBuffer *buffer) {",
            r#"uint64_t yom_buffer_len(const YomBuffer *buffer) {
            if (buffer && buffer==tracked[0] && atoi(getenv("F09_WRAPPER"))) fputc('W',stderr);"#,
        ),
        (
            "    memcpy(slot, &frame, sizeof(frame));",
            "    fputc('S',stderr); memcpy(slot, &frame, sizeof(frame));",
        ),
        (
            "        yom_free(frame);",
            "        fputc('s',stderr); yom_free(frame);",
        ),
        (
            "    if (status != 0) {\n        if (status < 1",
            "    fputc('R',stderr); if (status != 0) {\n        if (status < 1",
        ),
        (
            "    uint8_t tag = frame[0];",
            "    fputc('T',stderr); uint8_t tag = frame[0];",
        ),
        (
            "    memcpy(out, frame + 4, 4);",
            "    fputc('D',stderr); memcpy(out, frame + 4, 4);",
        ),
        (
            "    uint8_t present = frame[1];",
            "    fputc('P',stderr); uint8_t present = frame[1];",
        ),
        (
            "        memcpy(&length, frame + 8, 8);",
            "        fputc('L',stderr); memcpy(&length, frame + 8, 8);",
        ),
        (
            "        detail = yom_copy_bytes(frame + 16, length, line, column);",
            "        detail = yom_copy_bytes(frame + 16, length, line, column); tracked[0]=detail; fputc('A',stderr);",
        ),
        (
            "uint8_t presence = *active[i];",
            "fprintf(stderr,\"P%d\",(int)i); uint8_t presence = *active[i];",
        ),
        (
            "memcpy(&lengths[i], active[i], 8);",
            "fprintf(stderr,\"L%d\",(int)i); memcpy(&lengths[i], active[i], 8);",
        ),
        (
            "uint8_t boolean = *active[i];",
            "fprintf(stderr,\"B%d\",(int)i); uint8_t boolean = *active[i];",
        ),
        (
            "if (!yom_valid_utf8_payload(active[i]",
            "fprintf(stderr,\"U%d\",(int)i); if (!yom_valid_utf8_payload(active[i]",
        ),
        (
            "if (kind < TREE_BOOL) memcpy",
            "if (atoi(getenv(\"F09_ID\"))==100) goto reject; if (kind < TREE_BOOL) memcpy",
        ),
        (
            "acquired[owners++] = (uint8_t)i;",
            r#"
        if (tracked[owners]) abort();
        tracked[owners] = kind==TREE_STRING ? (void *)((char *)owner-8) : owner;
        fputc('A'+(int)owners,stderr);
        acquired[owners++] = (uint8_t)i;
        if (atoi(getenv("F09_ID"))==100+(int)owners) goto reject;"#,
        ),
    ] {
        assert!(source.contains(needle), "{needle}");
        source = source.replace(needle, replacement);
    }
    source
}

fn record(name: &str, fields: &[(&str, Value)]) -> Value {
    let fields = fields
        .iter()
        .map(|(key, ty)| json!({"name":key,"type":ty}))
        .collect::<Vec<_>>();
    json!({"record":name,"fields":fields})
}

fn one(result: Value, peer: &str, body: &str) -> Project {
    let p = Project::new();
    p.peer(
        "a",
        json!({"readout":{"symbol":"yni4_a_v1_readout","inputs":[],
        "result":result,"detail_capacity":0}}),
        &format!(
            r#"
static void length(uint8_t *p, uint64_t n) {{ memcpy(p,&n,8); }}
int32_t yni4_a_v1_readout(uint8_t *p) {{
    int id=atoi(getenv("F09_ID")); fputc('C',stderr);
    assert(!((uintptr_t)p%8) && p[0]==255 && p[1]==255);
    {peer}
}}"#
        ),
    );
    p.source(
        "app",
        &["a"],
        &format!(
            r#"import a
fn main():
    match a.readout():
        case Result.Ok(value):
{body}
        case Result.Err(e):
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
                case Option.Some(detail):
                    print(buffer_len(detail))
"#
        ),
    );
    p.instrument();
    p
}

const PROTOCOL: &str = "P\n0\nN\n";

#[test]
fn f09_active_reads() {
    let text = json!({"slice":"string","capacity":1});
    let p = one(
        record(
            "Probe",
            &[
                ("flag", json!("bool")),
                ("first", text.clone()),
                ("second", text),
                ("maybe", json!({"optional":{"slice":"string","capacity":3}})),
            ],
        ),
        r#"
    assert(p[16]==255 && p[56]==255);
    if(id!=6) p[0]=id==7?2:0;
    if(id!=9) p[16]=id==8?2:1;
    if(id!=4) length(p+24,1);
    p[32]='A'; length(p+40,id==5?2:1); p[48]=id==3?255:'B';
    if(id!=10) p[56]=id==11?2:id==0?0:1;
    if(!id) memset(p+64,0xfe,11);
    else {
        length(p+64,id==1?0:id==2?3:1);
        memcpy(p+72,id==2?"a\0b":"C\0\0",3);
    }
    return 0;"#,
        r#"            assert value.flag
            assert value.first == "A"
            assert value.second == "B"
            match clone(value.maybe):
                case Option.None:
                    print("absent")
                case Option.Some(s):
                    assert s == "" or s == "a\0b"
                    print(string_len(s))"#,
    );
    for (name, id, out, trace) in [
        ("09b-absent", 0, "absent\n", "SCRTP3L1L2B0U1U2ABbas"),
        ("09b-empty", 1, "0\n", "SCRTP3L1L2L4B0U1U2U4ABCcbas"),
        ("09b-nul", 2, "3\n", "SCRTP3L1L2L4B0U1U2U4ABCcbas"),
        ("09b-invalid-second", 3, PROTOCOL, "SCRTP3L1L2L4B0U1U2s"),
        ("09b-unset-length", 4, PROTOCOL, "SCRTP3L1s"),
        ("09b-over-capacity", 5, PROTOCOL, "SCRTP3L1L2s"),
        ("09b-missing-tag", 6, PROTOCOL, "SCRTs"),
        ("09b-unknown-tag", 7, PROTOCOL, "SCRTs"),
        ("09b-invalid-bool", 8, PROTOCOL, "SCRTP3L1L2L4B0s"),
        ("unset-bool", 9, PROTOCOL, "SCRTP3L1L2L4B0s"),
        ("unset-option", 10, PROTOCOL, "SCRTP3s"),
        ("invalid-option", 11, PROTOCOL, "SCRTP3s"),
    ] {
        p.run(name, id, out, trace);
    }
}

#[test]
fn f09_response() {
    let p = one(
        record(
            "Response",
            &[
                ("http_status", json!("u16")),
                ("body", json!({"slice":"buffer","capacity":0})),
            ],
        ),
        r#"
    memset(p+16,0xfa,16);
    if(id==3 || id==4) return id==3?3:-1;
    if(!id) {
        uint16_t status=404; p[0]=0; memcpy(p+16,&status,2); length(p+24,0); return 0;
    }
    int32_t code=id==1?1:987;
    p[0]=1; memcpy(p+4,&code,4);
    if(id!=5) p[1]=id==6?2:id==7?1:0;
    if(id==7) length(p+8,0);
    return 0;"#,
        "            assert buffer_len(value.body) == 0\n            print(value.http_status)",
    );
    for (name, id, out, trace) in [
        ("09c-404", 0, "404\n", "SCRTL1Aas"),
        ("09c-timeout", 1, "D\n1\nN\n", "SCRTDPs"),
        ("09c-unknown-987", 2, "D\n987\nN\n", "SCRTDPs"),
        ("09c-transport", 3, "T\n3\nN\n", "SCRs"),
        ("09c-unknown-status", 4, PROTOCOL, "SCRs"),
        ("unset-detail", 5, PROTOCOL, "SCRTDPs"),
        ("invalid-detail", 6, PROTOCOL, "SCRTDPs"),
        ("empty-detail", 7, "D\n987\n0\n", "SCRTDPLAas"),
    ] {
        p.run(name, id, out, trace);
    }
}

#[test]
fn f09_measurement() {
    let p = one(
        record(
            "Measurement",
            &[
                ("valid", json!("bool")),
                ("value", json!("f64")),
                ("label", json!({"slice":"string","capacity":2})),
            ],
        ),
        r#"
    double v=1.5; p[0]=0; p[16]=1; memcpy(p+24,&v,8);
    length(p+32,2); memcpy(p+40,"ok",2); return 0;"#,
        "            assert value.valid\n            assert value.value == 1.5\n            print(value.label)",
    );
    p.run("09a-measurement", 0, "ok\n", "SCRTL2B0U2Aas");
}

#[test]
fn f09_image_and_wrapper() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../native-lab/foundation/cases/F08/image.json"
    ))
    .unwrap();
    let expected: Value = serde_json::from_str(include_str!(
        "../../../native-lab/foundation/cases/F08/expected.json"
    ))
    .unwrap();
    let image = &expected["image"];
    assert_eq!(image["size"], 56);
    assert_eq!(image["alignment"], 8);
    let hex = image["frame_hex"].as_str().unwrap();
    let bytes = (0..hex.len())
        .step_by(2)
        .map(|i| format!("0x{}", &hex[i..i + 2]))
        .collect::<Vec<_>>()
        .join(",");
    let p = Project::new();
    p.peer(
        "picture",
        fixture["exports"].clone(),
        &format!(
            r#"
int32_t yni4_picture_v1_decode(const uint8_t *b, uint64_t n, uint8_t *p) {{
    static const uint8_t golden[] = {{{bytes}}};
    int id=atoi(getenv("F09_ID"));
    fputc('C',stderr);
    assert(sizeof(golden)==56 && (uintptr_t)p%8==0 && n==3 && !b[0] && b[1]==255 && !b[2]);
    for(int i=0;i<56;i++) assert(p[i]==((i<2 || (i>=8 && i<16) || (i>=40 && i<48))?255:0));
    memcpy(p,golden,56);
    if(id==1) p[24]=3;
    if(id==2) p[24]=0;
    if(id==3) p[32]=0;
    if(id==4) {{ memset(p+24,255,4); memset(p+32,255,4); }}
    if(id==5) p[40]=7;
    return 0;
}}"#
        ),
    );
    p.source(
        "app",
        &["picture"],
        include_str!("../../../planning/native/foundation/g5-image.yom"),
    );
    p.instrument();
    p.run("09a-pass", 0, "2\n1\n8\n", "SCRTL2Aas");
    p.source("app", &["picture"], r#"import picture
import std.convert

struct Image:
    width: int
    height: int
    pixels: buffer
    invariant self.width > 0 and self.height > 0 and buffer_len(self.pixels) % 4 == 0 and (buffer_len(self.pixels) / 4) % self.width == 0 and (buffer_len(self.pixels) / 4) / self.width == self.height

enum ImageErrorKind:
    InvalidResponse
    Unknown
    InvalidImage
    TooLarge
    Transport
    Protocol

struct ImageError:
    kind: ImageErrorKind
    code: i32
    detail: Option[buffer]

fn decode(data: buffer) -> Result[Image, ImageError]:
    match picture.decode(data):
        case Result.Ok(raw):
            let w = convert.to_int(raw.width)
            let h = convert.to_int(raw.height)
            let n = buffer_len(raw.pixels)
            if w <= 0 or h <= 0 or n % 4 != 0 or (n / 4) % w != 0 or (n / 4) / w != h:
                return Result.Err(ImageError { kind: ImageErrorKind.InvalidResponse, code: 0, detail: Option.None })
            return Result.Ok(Image { width: w, height: h, pixels: clone(raw.pixels) })
        case Result.Err(e):
            var kind = ImageErrorKind.Unknown
            match e.kind:
                case picture.NativeFailureKind.Transport:
                    kind = ImageErrorKind.Transport
                case picture.NativeFailureKind.Protocol:
                    kind = ImageErrorKind.Protocol
                case picture.NativeFailureKind.Domain:
                    if e.code == 1:
                        kind = ImageErrorKind.InvalidImage
                    if e.code == 2:
                        kind = ImageErrorKind.TooLarge
            return Result.Err(ImageError { kind: kind, code: e.code, detail: clone(e.detail) })

fn main():
    var data = buffer_new()
    buffer_push(data, 0)
    buffer_push(data, 255)
    buffer_push(data, 0)
    match decode(data):
        case Result.Err(error):
            assert error.code == 0
            match clone(error.detail):
                case Option.None:
                    assert true
                case Option.Some(bytes):
                    assert false
            match error.kind:
                case ImageErrorKind.InvalidResponse:
                    print("InvalidResponse")
                case ImageErrorKind.Unknown:
                    assert false
                case ImageErrorKind.InvalidImage:
                    assert false
                case ImageErrorKind.TooLarge:
                    assert false
                case ImageErrorKind.Transport:
                    assert false
                case ImageErrorKind.Protocol:
                    assert false
        case Result.Ok(image):
            print(image.width)
"#);
    p.instrument();
    p.run("wrapper-pass", 0, "2\n", "SCRTL2Aas");
    for (id, name) in [
        (1, "09a-width3"),
        (2, "zero-width"),
        (3, "zero-height"),
        (4, "max"),
        (5, "seven"),
    ] {
        p.run(
            name,
            id,
            "InvalidResponse\n",
            if id == 1 { "SCRTL2AWas" } else { "SCRTL2Aas" },
        );
    }
}

#[test]
fn f09_root_and_nested_presence() {
    let p = one(
        json!({"slice":"string","capacity":1}),
        "p[0]=0; length(p+16,1); p[24]='Z'; return 0;",
        "            print(value)",
    );
    p.run("root-text", 0, "Z\n", "SCRTL0U0Aas");
    let child = record("ChildRow", &[("item", json!({"optional":"bool"}))]);
    let p = one(
        json!({"optional":child}),
        r#"
    assert(p[16]==255 && p[24]==255 && p[32]==255);
    p[0]=0;
    if(id!=3) p[16]=id==4?2:id!=0;
    if(id!=5) p[24]=id==6?2:id==1?0:1;
    if(id==2) p[32]=1;
    return 0;"#,
        r#"            match value:
                case Option.None:
                    print(0)
                case Option.Some(row):
                    match row.item:
                        case Option.None:
                            print(1)
                        case Option.Some(flag):
                            assert flag
                            print(2)"#,
    );
    for (id, out, trace) in [
        (0, "0\n", "SCRTP0s"),
        (1, "1\n", "SCRTP0P1s"),
        (2, "2\n", "SCRTP0P1B2s"),
        (3, PROTOCOL, "SCRTP0s"),
        (4, PROTOCOL, "SCRTP0s"),
        (5, PROTOCOL, "SCRTP0P1s"),
        (6, PROTOCOL, "SCRTP0P1s"),
    ] {
        p.run("nested", id, out, trace);
    }
}

#[test]
fn f09_inactive_subtree_does_not_hide_sibling() {
    let value = json!({"slice":"string","capacity":0});
    let p = one(
        record(
            "Nested",
            &[
                ("deep", json!({"optional":{"optional":value}})),
                ("tail", value),
            ],
        ),
        r#"
    assert(p[16]==255 && p[24]==255);
    p[0]=0; p[16]=id!=0; p[24]=id==0?2:id==1?0:1;
    if(id==2) length(p+32,0);
    length(p+40,0);
    return 0;"#,
        r#"            assert value.tail == ""
            match clone(value.deep):
                case Option.None:
                    print(0)
                case Option.Some(inner):
                    match inner:
                        case Option.None:
                            print(1)
                        case Option.Some(s):
                            assert s == ""
                            print(2)"#,
    );
    p.run("outer-absent", 0, "0\n", "SCRTP0L3U3Aas");
    p.run("inner-absent", 1, "1\n", "SCRTP0P1L3U3Aas");
    p.run("both-present", 2, "2\n", "SCRTP0P1L2L3U2U3ABbas");
}

#[test]
fn f09_repeated_records_and_relay() {
    let p = Project::new();
    let item = record("Item", &[("number", json!("u32"))]);
    let pair = record("Pair", &[("left", item.clone()), ("right", item)]);
    for package in ["a", "b"] {
        p.peer(package, json!({"pair":{"symbol":format!("yni4_{package}_v1_pair"),
            "inputs":[],"result":pair,"detail_capacity":0}}),
            &format!("int32_t yni4_{package}_v1_pair(uint8_t *p) {{ p[0]=0; p[16]=7; p[24]=8; return 0; }}"));
    }
    p.source(
        "relay",
        &["a"],
        "import a\npub fn load() -> Result[a.Pair, a.NativeFailure]:\n    return a.pair()\n",
    );
    let text = r#"import a
import b
import relay
fn number(item: a.Item) -> u32:
    return item.number
fn forward() -> Result[a.Pair, a.NativeFailure]:
    return relay.load()
fn main():
    match forward():
        case Result.Ok(pair):
            print(number(pair.left))
            print(number(pair.right))
        case Result.Err(e):
            assert false
    match b.pair():
        case Result.Ok(other):
            print(other.right.number)
        case Result.Err(e):
            assert false
"#;
    let path = p.source("app", &["a", "b", "relay"], text);
    let build = build_file(&path, &p.0.join(BIN));
    assert!(!build.has_errors(), "{:?}", build.diagnostics);
    p.run("relay", 0, "7\n8\n8\n", "");
    for forged in [
        text.replace("a.Pair", "b.Pair"),
        text.replace("a.Item", "b.Item"),
    ] {
        fs::write(&path, forged).unwrap();
        let bad = check_file(&path);
        assert!(bad.has_errors() && !bad.internal, "{:?}", bad.diagnostics);
    }
}

#[test]
fn f09_scope_exits() {
    let p = Project::new();
    p.peer(
        "a",
        json!({"load":{"symbol":"yni4_a_v1_load","inputs":[],
        "result":{"slice":"buffer","capacity":0},"detail_capacity":0}}),
        r#"
int32_t yni4_a_v1_load(uint8_t *p) {
    fputc('C',stderr);
    if(atoi(getenv("F09_ID"))) return 3;
    p[0]=0; memset(p+16,0,8); return 0;
}"#,
    );
    p.source(
        "app",
        &["a"],
        r#"import a
fn propagate() -> Result[int, a.NativeFailure]:
    let bytes = a.load()?
    return Result.Ok(buffer_len(bytes))
fn main():
    var i = 0
    while i < 3:
        i = i + 1
        match a.load():
            case Result.Ok(data):
                assert buffer_len(data) == 0
            case Result.Err(e):
                assert e.code == 3
        if i == 1:
            continue
        break
    match propagate():
        case Result.Ok(n):
            print(n)
        case Result.Err(e):
            print(e.code)
"#,
    );
    p.instrument();
    p.run("continue-break-return", 0, "0\n", &"SCRTL0Aas".repeat(3));
    p.run("continue-break-propagate", 1, "3\n", &"SCRs".repeat(3));
}

#[test]
fn f09_descriptor_errors_precede_artifact_activation() {
    let p = Project::new();
    let row = record("Row", &[("item", json!("u32"))]);
    p.peer(
        "a",
        json!({
            "first":{"symbol":"yni4_a_v1_first","inputs":[],"result":row,"detail_capacity":0},
            "second":{"symbol":"yni4_a_v1_second","inputs":[],"result":row,"detail_capacity":0}
        }),
        "",
    );
    let source = p.source(
        "app",
        &["a"],
        "import a\nfn main():\n    discard_result(a.first())\n",
    );
    let path = p.0.join("a/native.json");
    let mut doc: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let check = check_file(&source);
    assert!(!check.has_errors(), "{:?}", check.diagnostics);
    let mut nested = json!("bool");
    for _ in 0..8 {
        nested = json!({"optional":nested});
    }
    for (result, key) in [
        (
            nested,
            "optional.optional.optional.optional.optional.optional.optional.optional",
        ),
        (json!({"slice":"buffer","capacity":16777217}), "capacity"),
        (json!({"slice":"string","capacity":1,"offset":16}), "offset"),
        (json!({"slice":"string"}), "capacity"),
        (record("Row", &[("item", json!("i32"))]), "record"),
        (record("first", &[("item", json!("i32"))]), "record"),
        (record("NativeFailure", &[("item", json!("i32"))]), "record"),
        (record("Option", &[("item", json!("i32"))]), "record"),
        (
            record("Loop", &[("item", record("Loop", &[("i", json!("u8"))]))]),
            "fields[0].type.record",
        ),
        (record("Bad", &[("test", json!("bool"))]), "fields[0].name"),
        (
            record("Bad", &[("x", json!("bool")), ("x", json!("bool"))]),
            "fields[1].name",
        ),
    ] {
        doc["exports"]["second"]["result"] = result;
        fs::write(&path, doc.to_string()).unwrap();
        let check = check_file(&source);
        assert!(check.has_errors() && !check.internal);
        assert!(
            check.diagnostics.iter().any(|d| d.code
                == yom_diagnostics::DiagnosticCode::UNKNOWN_MODULE
                && d.message.contains(&format!("exports.second.result.{key}"))),
            "{:?}",
            check.diagnostics
        );
    }
}

#[test]
fn f09_rollback() {
    let text = json!({"slice":"string","capacity":1});
    let p = one(
        record(
            "Triple",
            &[
                ("a", text.clone()),
                ("b", json!({"slice":"buffer","capacity":1})),
                ("c", text),
            ],
        ),
        r#"
    p[0]=0;
    for(int j=0;j<3;j++) { length(p+16+16*j,1); p[24+16*j]=(uint8_t)('a'+j); }
    return 0;"#,
        "            assert false",
    );
    for (name, id, trace) in [
        ("09c-rollback-after-s0", 100, "SCRTL0L1L2U0U2s"),
        ("09c-rollback-after-a1", 101, "SCRTL0L1L2U0U2Aas"),
        ("09c-rollback-after-a2", 102, "SCRTL0L1L2U0U2ABbas"),
        ("09c-rollback-after-a3", 103, "SCRTL0L1L2U0U2ABCcbas"),
    ] {
        p.run(name, id, PROTOCOL, trace);
    }
}
