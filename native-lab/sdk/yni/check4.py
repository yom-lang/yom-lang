"""Explicit two-host SDK qualification. Never invoked by the generator."""
from copy import deepcopy
import hashlib
import json
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

from check import CC, EXE, HERE, LIBS, RUST, WIN, run

CASES = HERE.parents[1] / "foundation/cases/F08"
FIX = HERE / "fixtures/v4"
DIGEST = {
    "scalar": "142a185051f49abf7cb4f1a7c7b6d610e4f7f0ed38a451c64dc7e989104e57ac",
    "image": "1a41846bc523b4929d637ca425a89774280cfff80b5446dc27bf8b8c2b7ef492",
}


def canonical(doc):
    return (json.dumps(doc, sort_keys=True, separators=(",", ":")) + "\n").encode("ascii")


def generate(root, raw, dest, error=None):
    src = root / "input.json"
    src.write_bytes(raw)
    result = subprocess.run([sys.executable, "-B", HERE / "generate.py", src, dest],
                            cwd=root, capture_output=True, text=True)
    output = result.stderr
    assert result.returncode == (1 if error is not None else 0), output
    if error is not None:
        assert error in output and "Traceback" not in output and not dest.exists(), output
    else:
        assert {p.name for p in dest.iterdir()} == {
            "adapter.c", "adapter.rs", "bindings.h", "exports.json"}


def record(*types, name="R"):
    return dict(record=name, fields=[dict(name=f"f{i}", type=t) for i, t in enumerate(types)])


def inputs(*types):
    return [dict(name=f"a{i}", mode="read", type=t) for i, t in enumerate(types)]


def validation(root):
    image = (CASES / "image.json").read_bytes()
    base = json.loads(image)
    dest = root / "validation"

    def attempt(doc, error=None):
        generate(root, doc if isinstance(doc, bytes) else canonical(doc), dest, error)
        if error is None:
            shutil.rmtree(dest)

    def operation(error=None, **changes):
        doc = deepcopy(base)
        doc["exports"]["decode"].update(changes)
        attempt(doc, error)

    def exports(names):
        return {k: dict(symbol="yni4_picture_v1_"+k, inputs=[], result="void", detail_capacity=0)
                for k in names}

    mode = "exports.decode.inputs[0].mode"
    attempt((CASES / "invalid.json").read_bytes(), mode)
    attempt(image.replace(b'"mode":', b'"mode":"read","mode":'), mode)
    attempt(image.replace(b'"mode":"read"', b'"mode":"mut"'), mode)
    attempt(dict(base, schema=5), "schema")
    attempt(dict(base, abi_major=True), "abi_major")
    attempt(dict(base, exports={}), "exports")
    operation("exports.decode.extra", extra=False)
    operation("result.extra", result=dict(optional="bool", extra=0))
    missing = deepcopy(base)
    del missing["exports"]["decode"]["result"]
    attempt(missing, "exports.decode.result")
    operation("exports.decode.symbol", symbol="yni4_picture_v1_other")
    for bad in ["requires", "test", "import", "Bad", "a-b"]:
        attempt(dict(base, exports=exports([bad])), "exports."+bad)
        attempt(dict(base, package=bad), "package")
        operation("inputs[0].name", inputs=[dict(name=bad if bad != "Bad" else "1bad",
                                               mode="read", type="i32")])
    attempt(dict(base, exports=exports(["ok", "switch", "unsafe"])))
    for t in ["int", "usize", "float", "void", record("bool"), {"optional": "bool"},
              dict(slice="buffer", capacity=8)]:
        operation("exports.decode.inputs[0].type", inputs=inputs(t))
    for t in ["int", "usize", "float", "buffer", "string", {"optional": "void"},
              record("void"), record(), record(record("bool")), record("bool", name="decode"),
              record("bool", name="List"), record("bool", name="NativeFailure"),
              record("bool", name="NativeFailureKind"), record("bool", name="requires"),
              record(record("i8"), record("u8"), name="Pair")]:
        operation("exports.decode.result", result=t)
    operation(result=record(record("i8"), record("i8"), name="Pair"))
    operation("fields[0].name", result=dict(record="Pair", fields=[dict(name="test", type="i8")]))
    operation(result=dict(record="Pair", fields=[dict(name="switch", type="bool")]),
              inputs=[dict(name="unsafe", mode="read", type="string")])
    operation("inputs[1].name", inputs=inputs("i8") * 2)
    dup = record("i8")
    dup["fields"] *= 2
    operation("fields[1].name", result=dup)
    conflict = exports(["a", "b"])
    conflict["a"]["result"] = record("u8")
    conflict["b"]["result"] = record("i8")
    attempt(dict(base, exports=conflict), "exports.b.result.record")
    for cap in [True, -1, 0.5, 65537]:
        operation("detail_capacity", detail_capacity=cap)
    for cap in [False, -1, 1.0, 16777217]:
        operation(".capacity", result=dict(slice="buffer", capacity=cap))
    operation(detail_capacity=65536, result=dict(slice="string", capacity=0))
    for n in (256, 257):
        attempt(dict(base, exports=exports([f"f{i}" for i in range(n)])),
                None if n == 256 else "exports")
    for prefix in [[], ["string"], ["buffer"]]:
        args = prefix + ["i8"] * (31 - 2*len(prefix))
        operation(inputs=inputs(*args))
        operation("inputs[", inputs=inputs(*args, "bool"))
    for count in (62, 63):  # one input + one presence
        operation(None if count == 62 else "result",
                  result={"optional": record(*(["u8"] * count))})
    t = "bool"
    for _ in range(7):
        t = {"optional": t}
    operation(result=t)
    operation("result", result={"optional": t})
    for excess in [0, 1]:
        operation("result" if excess else None, detail_capacity=0,
                  result=record(dict(slice="buffer", capacity=16777216),
                                dict(slice="buffer", capacity=16777216-32+excess)))
        attempt(image.ljust(1048576+excess), "document" if excess else None)
    # No well-typed document can reach JSON depth 32 under the type budget.
    # At exactly 32 shape checking runs; 33 must fail during unpack instead.
    for levels in [31, 32]:
        value = 0
        for _ in range(levels):
            value = [value]
        attempt(dict(base, extra=value), "unexpected or missing" if levels == 31 else "invalid field extra[")


def signatures(work):
    for file, name, old, new, cmd in [
        ("provider.h", "yni_p0", "uint8_t", "uint16_t", [*CC, "adapter.c"]),
        ("provider.rs", "p0", "x: bool", "x: u16",
         [*RUST, "--crate-type=staticlib", "--emit=metadata", "adapter.rs"]),
    ]:
        path = work / file
        original = path.read_text()
        for changed in [original.replace(name, "missing"), original.replace(old, new, 1)]:
            if file == "provider.rs" and new in changed:
                # Keep the wrong provider well-typed in isolation.
                changed = changed.replace("o.ok(x)", "o.ok(x != 0)")
            assert original != changed
            path.write_text(changed)
            run(work, *cmd, reject=True)
        path.write_text(original)


def oracle_readers(work):
    """Reuse the two independent trace readers verbatim, not their providers."""
    c = (CASES / "oracle.c").read_text()
    constants = c[c.index("enum { WIDTH"):c.index("_Static_assert")]
    reader = c[c.index("static uint64_t get("):c.index("void run(int control)")]
    (work / "reader.inc").write_text(constants + reader)
    rs = (CASES / "oracle.rs").read_text()
    reader = rs[rs.index("    struct Frame("):rs.index("    pub fn run(control:")]
    (work / "reader.rs").write_text(reader)


def compile_pair(work, name, marker, expected):
    lib = "fixture.lib" if WIN else "fixture.a"
    binary = "probe" + EXE
    for lang in ("C", "Rust"):
        if lang == "C":
            run(work, *CC, "adapter.c", "provider.c")
            if WIN:
                run(work, "lib", "/nologo", "/OUT:"+lib, "adapter.obj", "provider.obj")
            else:
                run(work, "ar", "rcs", lib, "adapter.o", "provider.o")
            run(work, *RUST, "probe.rs", "-Clink-arg="+lib, "-o", binary)
        else:
            run(work, *RUST, "--crate-type=staticlib", "adapter.rs", "-o", lib)
            run(work, *CC, ("/I" if WIN else "-I")+str(CASES), "probe.c")
            if WIN:
                libs = LIBS + ["advapi32", "bcrypt", "kernel32", "user32", "dbghelp", "ole32"]
                run(work, "cl", "/nologo", "/MD", "probe.obj", lib, "/Fe:"+binary,
                    *[s+".lib" for s in libs])
            else:
                run(work, "cc", "probe.o", lib, "-ldl", "-lpthread", "-lm", "-o", binary)
        archive = (work / lib).read_bytes()
        assert archive.count(b"YNI4-PLAN:") == 1 and marker in archive
        assert run(work, work / binary).splitlines() == expected
        (work / lib).unlink()
        (work / binary).unlink()
        print(f"{name}: {lang} archive, opposite-language probe passed")


def fixture(root, name):
    source = FIX / name
    path = source / "description.json" if name == "nested" else CASES / (name+".json")
    raw = path.read_bytes()
    doc = json.loads(raw)
    digest = hashlib.sha256(canonical(doc)).hexdigest()
    if name in DIGEST:
        assert digest == DIGEST[name]
    work = root / name
    other = root / (name+"-reordered")
    generate(root, raw, work)
    reversed_doc = json.loads(raw, object_pairs_hook=lambda pairs: dict(reversed(pairs)))
    generate(root, json.dumps(reversed_doc, indent=2).encode(), other)
    for file in work.iterdir():
        assert file.read_bytes() == (other / file.name).read_bytes()
    del doc["ownership"], doc["panic"]
    assert (work / "exports.json").read_bytes() == canonical(doc)
    for file in ("provider.h", "provider.c", "provider.rs", "probe.c", "probe.rs"):
        shutil.copyfile(source / file, work / file)
    if name == "scalar":
        signatures(work)
    expected = []
    if name == "image":
        expected = [json.loads((CASES / "expected.json").read_bytes())["image"]["frame_hex"]]
    if name == "nested":
        oracle_readers(work)
        expected = json.loads((CASES / "structured.json").read_bytes())
    compile_pair(work, name, b"YNI4-PLAN:"+digest.encode()+b"\0", expected)


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("qualification requires assertions")
    with tempfile.TemporaryDirectory(prefix="yni4-") as directory:
        root = Path(directory).resolve()
        validation(root)
        for case in ("scalar", "image", "nested"):
            fixture(root, case)
