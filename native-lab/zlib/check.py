"""Explicit pinned C preparation, ABI interop and source-free Yom consumption."""
import hashlib
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
import urllib.request
import zlib

HERE = Path(__file__).resolve().parent
WIN = os.name == "nt"
TARGET = "x86_64-pc-windows-msvc" if WIN else "x86_64-unknown-linux-gnu"
EXE = ".exe" if WIN else ""
URL = "https://github.com/madler/zlib/releases/download/v1.4/zlib-1.4.tar.gz"
SHA256 = "02dd159783677a749c04adbdd02b55b8a2bcc7e054f51b76b549199a916ad584"
SOURCES = "adler32 compress crc32 deflate inflate inftrees inffast trees zutil".split()
EXACT = b"a" * 65536
STREAM = bytes.fromhex("789ccb48cdc9c90700062c0215")  # hello
INVALID = {
    "malformed": b"bad",
    "truncated": STREAM[:-1],
    "bad_checksum": STREAM[:-1] + b"\0",
    "trailing": STREAM + b"\0",
    "concatenated": STREAM * 2,
}


def run(cwd, *args, expected=0):
    p = subprocess.run(args, cwd=cwd, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
                       timeout=120)
    if p.returncode != expected:
        raise RuntimeError(f"{args}: expected {expected}, got {p.returncode}\n"
                           + p.stdout.decode("utf-8", "replace"))
    return p.stdout


def verify(blob):
    if hashlib.sha256(blob).hexdigest() != SHA256:
        raise ValueError("zlib 1.4 archive digest mismatch")


def upstream(work):
    with urllib.request.urlopen(URL, timeout=45) as response:
        blob = response.read(4 * 1024 * 1024)
    verify(blob)
    try:
        verify(blob[:-1])
    except ValueError:
        pass
    else:
        raise AssertionError("accepted damaged source")
    with tarfile.open(fileobj=io.BytesIO(blob), mode="r:gz") as archive:
        for member in archive:
            path = Path(member.name)
            if (member.isfile() and member.name == "zlib-1.4/" + path.name
                    and (path.suffix == ".h" or path.name == "LICENSE"
                         or path.name in [s + ".c" for s in SOURCES])):
                (work / path.name).write_bytes(archive.extractfile(member).read())


def default_libraries(raw):
    names = set()
    for match in re.finditer(rb'(?<!\S)[/-]defaultlib:("[^"]*"|\S+)', raw, re.I):
        name = match[1].strip(b'"').decode("ascii").upper()
        names.add(name.removesuffix(".LIB"))
    return names


def require_static_crt(obj, names):
    incompatible = {"MSVCRT", "MSVCRTD", "LIBCMTD", "UCRT", "UCRTD",
                    "VCRUNTIME", "VCRUNTIMED"}
    if "LIBCMT" not in names or names & incompatible:
        raise ValueError(f"{obj}: incompatible CRT")


def expect_crt_rejection(obj, names):
    try:
        require_static_crt(obj, names)
    except ValueError as error:
        if str(error) != f"{obj}: incompatible CRT":
            raise
    else:
        raise AssertionError(f"{obj}: accepted incompatible CRT")


def check_crt_parser():
    names = default_libraries(b'/DEFAULTLIB:"libcmt.lib" -defaultlib:OLDNAMES')
    if names != {"LIBCMT", "OLDNAMES"}:
        raise AssertionError(f"unexpected default libraries: {names}")
    require_static_crt("control.obj", names)
    for raw in (b"", b"/DEFAULTLIB:LIBCMTD", b"/DEFAULTLIB:LIBCMT /DEFAULTLIB:MSVCRT"):
        expect_crt_rejection("control.obj", default_libraries(raw))


def check_crt_objects(work, objects):
    def inspect(obj):
        names = default_libraries(run(work, "dumpbin", "/nologo", "/directives", obj))
        print(f"CRT {obj}: {','.join(sorted(names))}")
        return names

    (work / "crt_md.c").write_bytes(b"int crt_control(void) { return 1; }\n")
    run(work, "cl", "/nologo", "/MD", "/c", "crt_md.c")
    control = inspect("crt_md.obj")
    if "MSVCRT" not in control or "LIBCMT" in control:
        raise AssertionError("missing /MD control evidence")
    expect_crt_rejection("crt_md.obj", control)
    for obj in objects:
        require_static_crt(obj, inspect(obj))


def compile_archive(work, archive):
    check_crt_parser()
    sources = [s + ".c" for s in SOURCES]
    local = ["provider.c", "generated/adapter.c", "probe.c"]
    objects = [s + (".obj" if WIN else ".o") for s in SOURCES + ["provider", "adapter"]]
    if WIN:
        cc = ["cl", "/nologo", "/std:c11", "/MT", "/DZLIB_CONST", "/I.", "/c"]
        run(work, *cc, "/O2", *sources)
        run(work, *cc, "/W4", "/WX", "/w14255", "/D_CRT_SECURE_NO_WARNINGS", *local)
        check_crt_objects(work, [*objects, "probe.obj"])
        run(work, "lib", "/nologo", f"/OUT:{archive}", *objects)
        run(work, "cl", "/nologo", "/MT", "probe.obj", archive, "/Fe:probe.exe")
    else:
        cc = ["cc", "-std=c11", "-DZLIB_CONST", "-I.", "-c"]
        run(work, *cc, "-O2", *sources)
        run(work, *cc, "-Wall", "-Wextra", "-Wstrict-prototypes", "-Werror", *local)
        run(work, "ar", "rcs", archive, *objects)
        run(work, "cc", "probe.o", archive, "-o", "probe")


def interop(work):
    def call(op, data, status=0):
        (work / "input.bin").write_bytes(data)
        output = work / "output.bin"
        output.unlink(missing_ok=True)
        run(work, work / ("probe" + EXE), op, expected=status)
        if status:
            assert not output.exists()
        else:
            return output.read_bytes()

    for data in (b"", bytes(range(256)), EXACT):
        decoder = zlib.decompressobj()
        assert decoder.decompress(call("compress", data)) == data
        assert decoder.eof and not decoder.unused_data
        assert call("decompress", zlib.compress(data)) == data
    assert call("decompress", STREAM) == b"hello"
    encoder = zlib.compressobj(zdict=b"hello")
    dictionary = encoder.compress(b"hello") + encoder.flush()
    for data in (b"", *INVALID.values(), dictionary, STREAM[2:-4],
                 b"\x1f\x8b\x08\0\0\0\0\0\0\xff" + STREAM[2:-4] + bytes.fromhex("86a6103605000000"),
                 zlib.compress(EXACT)[:-1]):
        call("decompress", data, 1)
    overflow = zlib.compress(EXACT + b"a")
    call("decompress", overflow, 2)
    call("decompress", overflow[:-1] + b"\0", 2)
    call("compress", hashlib.shake_256(b"yni-05").digest(65536), 2)
    print("zlib 1.4: ABI interoperability, width, sentinel and stream boundaries passed")


def prepare(package):
    package.mkdir()
    archive = package / ("yni_zlib.lib" if WIN else "libyni_zlib.a")
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        upstream(work)
        for name in ("provider.c", "provider.h", "probe.c"):
            shutil.copyfile(HERE / name, work / name)
        run(work, sys.executable, HERE.parent / "sdk/yni/generate.py", HERE / "zlib.json", "generated")
        compile_archive(work, archive)
        interop(work)
        descriptor = json.loads((work / "generated/exports.json").read_bytes())
        descriptor.update(target=TARGET, system_libraries=[],
                          artifact={"path": archive.name,
                                    "sha256": hashlib.sha256(archive.read_bytes()).hexdigest()})
    (package / "native.json").write_text(json.dumps(descriptor, sort_keys=True), encoding="utf-8")
    (package / "yom.toml").write_text("""schema_version = 1
[package]
name = "zlib"
version = "0.1.0"
[native]
descriptor = "native.json"
""", encoding="utf-8")


def consume(root, cli):
    app = root / "app"
    app.mkdir()
    (app / "yom.toml").write_text("""schema_version = 1
[package]
name = "compression_app"
version = "0.1.0"
entry = "main.yom"
[dependencies]
zlib = { path = "../zlib" }
""", encoding="utf-8")
    vectors = dict(INVALID, all_bytes=bytes(range(256)), exact_stream=zlib.compress(EXACT),
                   overflow_stream=zlib.compress(EXACT + b"a"))
    functions = []
    for name, data in vectors.items():
        lines = [f"fn {name}() -> buffer:", "    let data = buffer_new()"]
        lines.extend(f"    buffer_push(data, {byte})" for byte in data)
        functions.append("\n".join(lines + ["    return data"]))
    template = (HERE / "main.yom").read_text(encoding="utf-8")
    source = app / "main.yom"
    source.write_text(template.replace("VECTORS", "\n\n".join(functions)), encoding="utf-8")
    binary = app / ("consumer" + EXE)
    run(app, cli, "check", source)
    run(app, cli, "build", source, "-o", binary)
    assert run(app, binary).splitlines() == [b"zlib passed"]
    print("zlib passed: archive-only Yom round trips, exact errors, zero live allocation delta")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("qualification requires Python assertions")
    metadata = json.loads(run(HERE.parents[1], "cargo", "metadata", "--locked", "--no-deps",
                              "--format-version", "1"))
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        prepare(root / "zlib")
        consume(root, Path(metadata["target_directory"]) / "debug" / ("yom" + EXE))
