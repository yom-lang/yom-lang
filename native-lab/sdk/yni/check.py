"""Remote qualification: generate, check provider types, call the ABI, consume archives."""
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
FIX = HERE / "fixtures"
WIN = os.name == "nt"
EXE = ".exe" if WIN else ""
TARGET = "x86_64-pc-windows-msvc" if WIN else "x86_64-unknown-linux-gnu"
LIBS = ["synchronization", "ws2_32", "ntdll", "userenv"] if WIN else []
CC = (["cl", "/nologo", "/std:c11", "/W4", "/w14255", "/WX", "/MD", "/c"] if WIN else
      ["cc", "-std=c11", "-Wall", "-Wextra", "-Wstrict-prototypes", "-Werror", "-c"])
RUST = ["rustc", "--edition=2021", "-D", "warnings", "-C", "panic=abort"]
RLIB = RUST + ["--crate-name", "provider", "--crate-type", "rlib", "provider.rs"]
STATIC = RUST + ["--crate-type", "staticlib", "adapter.rs", "--extern", "provider=libprovider.rlib"]


def run(cwd, *cmd, reject=False):
    result = subprocess.run(cmd, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    output = result.stdout.decode("utf-8", "replace")
    if (result.returncode != 0) != reject or (reject and not output.strip()):
        raise RuntimeError(f"{cmd} returned {result.returncode}\n{output}")
    return output


def generation(root):
    source = root / "input.json"
    original = (FIX / "measurements.json").read_text(encoding="utf-8")
    doc = json.loads(original)

    def generate(text, dest, reject=False):
        source.write_text(text, encoding="utf-8")
        run(root, sys.executable, HERE / "generate.py", source, dest, reject=reject)

    path = root / "generated"
    generate(original, path)
    reordered = json.loads(original, object_pairs_hook=lambda items: dict(reversed(items)))
    other = root / "reordered"
    generate(json.dumps(reordered), other)
    assert {p.name for p in path.iterdir()} == {"adapter.rs", "adapter.c", "exports.json"}
    for file in path.iterdir():
        assert file.read_bytes() == (other / file.name).read_bytes()
        assert b"\r" not in file.read_bytes()
    fragment = json.loads((path / "exports.json").read_bytes())
    assert fragment == {k: doc[k] for k in ("schema", "abi_major", "package", "exports")}

    bad = [original.replace('"schema":', '"schema":2,"schema":'),
           original.replace('"symbol":', '"profile":[],"symbol":', 1),
           original.replace("yni_measurements_v1_offset", "yni_other_v1_offset")]
    for key, value in [("schema", 2.0), ("abi_major", True), ("extra", 1),
                       ("ownership", "retain"), ("panic", "unwind"), ("exports", {})]:
        bad.append(json.dumps({**doc, key: value}))
    for name in ["int", "main", "match", "uint32_t", "yni_measurements_v1_offset", "a-b"]:
        spec = {"symbol": f"yni_measurements_v1_{name}", "profile": ["int"]}
        bad.append(json.dumps({**doc, "exports": {name: spec}}))
    for profile in [[], ["int"] * 5, ["float"], "string"]:
        bad.append(original.replace('["string"]', json.dumps(profile)))
    dest = root / "refused"
    for text in bad:
        generate(text, dest, reject=True)
        assert not dest.exists()
    dest.mkdir()
    generate(original, dest, reject=True)
    assert not list(dest.iterdir())
    sentinel = dest / "keep"
    sentinel.write_bytes(b"original")
    generate(original, dest, reject=True)
    assert list(dest.iterdir()) == [sentinel] and sentinel.read_bytes() == b"original"
    if not WIN:
        link = root / "dangling"
        link.symlink_to(root / "absent")
        generate(original, link, reject=True)
        assert link.is_symlink()
    return fragment


def providers(work, package):
    for name in ["provider.h", "provider.c", "provider.rs", "harness.c"]:
        shutil.copyfile(FIX / name, work / name)
    c_lib = package / ("measure.lib" if WIN else "measure.a")
    rust_lib = package / ("rustmeasure.lib" if WIN else "rustmeasure.a")
    run(work, *CC, "adapter.c", "provider.c", "harness.c")
    if WIN:
        run(work, "lib", "/nologo", f"/OUT:{c_lib}", "adapter.obj", "provider.obj")
    else:
        run(work, "ar", "rcs", c_lib, "adapter.o", "provider.o")
    run(work, *RLIB)
    run(work, *STATIC, "-o", rust_lib)
    for index, lib in enumerate((c_lib, rust_lib)):
        binary = work / f"boundary{index}{EXE}"
        if WIN:
            libs = LIBS + ["advapi32", "bcrypt", "kernel32", "user32", "dbghelp", "ole32"]
            run(work, "cl", "/nologo", "harness.obj", lib, f"/Fe:{binary}",
                *[f"{name}.lib" for name in libs])
        else:
            run(work, "cc", "harness.o", lib, "-ldl", "-lpthread", "-lm", "-o", binary)
        run(work, binary)

    header = (work / "provider.h").read_text()
    prototype = header.splitlines()[1]
    for wrong in ["", "int32_t offset();", "int32_t offset(const uint8_t *, int64_t *);",
                  "int32_t offset(uint64_t, const uint8_t *, int64_t *);",
                  prototype.replace("uint64_t", "uint32_t"),
                  prototype.replace("int64_t *", "int32_t *"),
                  prototype.replace("int32_t offset", "int64_t offset")]:
        (work / "provider.h").write_text(header.replace(prototype, wrong))
        run(work, *CC, "adapter.c", reject=True)
    src = (work / "provider.rs").read_text()
    run(work, *STATIC, "--emit=metadata")
    for signature in ["(_: i64) -> Result<i64, i32> { Ok(0) }", "(_: &str) -> i64 { 0 }"]:
        replacement = src[:src.index("pub fn offset")] + "pub fn offset" + signature
        (work / "provider.rs").write_text(replacement + "\n" + src[src.index("pub fn mix"):])
        run(work, *RLIB)
        run(work, *STATIC, "--emit=metadata", reject=True)
    return c_lib, rust_lib


def consume(root, yom, fragment, archives):
    app = root / "app"
    app.mkdir()
    source = app / "main.yom"
    shutil.copyfile(FIX / source.name, source)
    (app / "yom.toml").write_text("""schema_version = 1
[package]
name = "measure_app"
version = "0.1.0"
entry = "main.yom"
[dependencies]
measurements = { path = "../measurements" }
""")
    package = root / "measurements"
    (package / "yom.toml").write_text("""schema_version = 1
[package]
name = "measurements"
version = "0.1.0"
[native]
descriptor = "native.json"
""")
    for index, archive in enumerate(archives):
        descriptor = dict(fragment, target=TARGET, system_libraries=LIBS if index else [],
                          artifact={"path": archive.name,
                                    "sha256": hashlib.sha256(archive.read_bytes()).hexdigest()})
        (package / "native.json").write_text(json.dumps(descriptor))
        binary = root / f"demo{index}{EXE}"
        run(app, yom, "check", source)
        run(app, yom, "build", source, "-o", binary)
        lines = run(app, binary).splitlines()
        assert lines == ["42", "-7", "2", "34", "1", "3"], lines
        print(f"{archive.name}: {lines}", flush=True)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("qualification requires Python assertions")
    metadata = json.loads(run(HERE.parents[2], "cargo", "metadata", "--locked",
                              "--no-deps", "--format-version", "1"))
    cli = Path(metadata["target_directory"]) / "debug" / ("yom" + EXE)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        package = root / "measurements"
        package.mkdir()
        with tempfile.TemporaryDirectory(dir=root) as build:
            fragment = generation(Path(build))
            archives = providers(Path(build) / "generated", package)
        consume(root, cli, fragment, archives)
