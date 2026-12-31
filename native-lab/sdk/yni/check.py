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


def generation(root, owned=False):
    source = root / "input.json"
    original = (FIX / ("owned.json" if owned else "measurements.json")).read_text(encoding="utf-8")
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
           original.replace("_v1_", "_v2_", 1)]
    if owned:
        for value in ["0", "16777217", "true", "4.0", "4e0", "null", '"4"']:
            bad.append(original.replace('"capacity": 4', '"capacity": ' + value, 1))
        bad.extend([original.replace('"result": "string"', '"result": "int"', 1),
                    original.replace('"capacity":', '"capacity": 4, "capacity":', 1),
                    original.replace('"text"', '"yni3_text"').replace("_v1_text", "_v1_yni3_text"),
                    original.replace('"schema": 3', '"schema": 2')])
        for bound in [1, 16777216]:
            generate(original.replace('"capacity": 4', f'"capacity": {bound}'), root / str(bound))
        only = {"symbol": "yni3_owned_v1_text", "profile": ["int"], "result": "string", "capacity": 4}
        output = root / "only"
        generate(json.dumps({**doc, "exports": {"text": only}}), output)
        (output / "provider.h").write_text(
            "int32_t text(int64_t, uint8_t *, uint64_t, uint64_t *);\n")
        run(output, *CC, "adapter.c")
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


def providers(work, package, owned=False):
    for name in ["provider.h", "provider.c", "provider.rs", "harness.c"]:
        fixture = name.replace("provider.", "owned.").replace("harness.c", "owned_harness.c") if owned else name
        shutil.copyfile(FIX / fixture, work / name)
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
    if owned:
        for wrong in ["int32_t text();", prototype.replace("uint64_t *", "int64_t *")]:
            (work / "provider.h").write_text(header.replace(prototype, wrong))
            run(work, *CC, "adapter.c", reject=True)
        src = (work / "provider.rs").read_text()
        (work / "provider.rs").write_text(src.replace("pub fn echo(", "pub fn echo_bytes(")
            .replace("echo(", "echo_bytes(") +
            "\npub fn echo(_: &[u8], _: &mut [u8]) -> Result<i64, i32> { Ok(0) }\n")
        run(work, *RLIB)
        run(work, *STATIC, "--emit=metadata", reject=True)
        # Expose the deliberately faulty provider directly, without generated checks.
        (work / "provider.h").write_text(
            "".join(f"#define {name} yni3_owned_v1_{name}\n" for name in ["text", "probe", "echo"]) + header)
        run(work, *CC, "provider.c")
        direct = package / ("direct.lib" if WIN else "direct.a")
        if WIN:
            run(work, "lib", "/nologo", f"/OUT:{direct}", "provider.obj")
        else:
            run(work, "ar", "rcs", direct, "provider.o")
        return c_lib, rust_lib, direct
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
    name = fragment["package"]
    owned = name == "owned"
    app = root / "app"
    app.mkdir()
    source = app / "main.yom"
    shutil.copyfile(FIX / ("owned.yom" if owned else source.name), source)
    (app / "yom.toml").write_text("""schema_version = 1
[package]
name = "measure_app"
version = "0.1.0"
entry = "main.yom"
[dependencies]
measurements = { path = "../measurements" }
""".replace("measurements", name))
    package = root / name
    (package / "yom.toml").write_text("""schema_version = 1
[package]
name = "measurements"
version = "0.1.0"
[native]
descriptor = "native.json"
""".replace("measurements", name))
    for index, archive in enumerate(archives):
        descriptor = dict(fragment, target=TARGET, system_libraries=LIBS if index == 1 else [],
                          artifact={"path": archive.name,
                                    "sha256": hashlib.sha256(archive.read_bytes()).hexdigest()})
        path = package / "native.json"
        raw = json.dumps(descriptor)
        if owned and index == 0:
            for bound in ["0", "16777217", "true", "4.0", "4e0", "null", "4, \"capacity\": 4", "1", "16777216"]:
                path.write_text(raw.replace('"capacity": 4', '"capacity": ' + bound, 1))
                run(app, yom, "check", source, reject=bound not in ("1", "16777216"))
            for invalid in [raw.replace('"result": "string"', '"result": "int"', 1),
                            raw.replace('"schema": 3', '"schema": 2').replace("yni3_", "yni_"),
                            raw.replace("yni3_", "yni_", 1)]:
                path.write_text(invalid)
                run(app, yom, "check", source, reject=True)
        path.write_text(raw)
        binary = root / f"demo{index}{EXE}"
        run(app, yom, "check", source)
        run(app, yom, "build", source, "-o", binary)
        lines = run(app, binary).splitlines()
        assert lines == (["0"] if owned else ["42", "-7", "2", "34", "1", "3"]), lines
        print(f"{name}/{archive.name}: {lines}", flush=True)


def callable_names(root):
    corpus = json.loads((HERE / "names.json").read_text(encoding="utf-8"))
    keywords = corpus["yom_keywords"]
    accepted = corpus["accepted"]
    rejected = corpus["rejected"]
    assert len(keywords) == 31 and len(set(keywords)) == 31
    assert [entry["name"] for entry in rejected
            if entry["reason"] == "Yom keyword"] == keywords
    assert len({entry["name"] for entry in rejected}) == len(rejected)
    assert not {entry["name"] for entry in rejected} & set(accepted)
    reasons = ["invalid name shape", "Yom keyword", "reserved prefix",
               "reserved typedef", "C provider keyword", "Rust provider keyword"]
    baseline = json.loads((FIX / "measurements.json").read_text(encoding="utf-8"))
    source = root / "names-input.json"

    def attempt(doc, dest, reject=False):
        text = doc if isinstance(doc, str) else json.dumps(doc)
        source.write_text(text, encoding="utf-8")
        return run(root, sys.executable, HERE / "generate.py", source, dest,
                   reject=reject)

    def described(package, exports):
        return {**baseline, "package": package, "exports": exports}

    def spec(package, name, profile=None):
        return {"symbol": f"yni_{package}_v1_{name}",
                "profile": ["int"] if profile is None else profile}

    def assert_rejection(output, name, reason):
        assert reason in reasons, (name, reason)
        assert reason in output, f"{name!r}: {output}"
        for fragment in reasons:
            if fragment != reason:
                assert fragment not in output, f"{name!r}: {output}"
        if reason == "Yom keyword":
            for fragment in ("is not a callable Yom name",
                             f"Yom keyword `{name}`", "renamed", "regenerated",
                             "no alias"):
                assert fragment in output, f"{name!r}: {output}"

    for index, name in enumerate(accepted):
        dest = root / f"accepted-export-{index}"
        attempt(described(baseline["package"],
                          {name: spec(baseline["package"], name)}), dest)
        assert f"extern int32_t {name}(" in (dest / "adapter.c").read_text(
            encoding="utf-8")
        assert f"provider::{name}" in (dest / "adapter.rs").read_text(
            encoding="utf-8")
        fragment = json.loads((dest / "exports.json").read_text(encoding="utf-8"))
        assert fragment["exports"][name]["symbol"] == (
            f"yni_{baseline['package']}_v1_{name}")
        package_dest = root / f"accepted-package-{index}"
        attempt(described(name, {"ok": spec(name, "ok")}), package_dest)
        fragment = json.loads((package_dest / "exports.json").read_text(
            encoding="utf-8"))
        assert fragment["package"] == name

    multi = {name: spec(baseline["package"], name, ["string", "int"])
             for name in accepted}
    original = json.dumps(described(baseline["package"], multi))
    reversed_doc = json.loads(
        original, object_pairs_hook=lambda items: dict(reversed(items)))
    first = root / "names-reversed-first"
    second = root / "names-reversed-second"
    attempt(original, first)
    attempt(json.dumps(reversed_doc), second)
    for filename in ("adapter.c", "adapter.rs", "exports.json"):
        assert (first / filename).read_bytes() == (second / filename).read_bytes()
        assert b"\r" not in (first / filename).read_bytes()
    fragment = json.loads((first / "exports.json").read_text(encoding="utf-8"))
    assert list(fragment["exports"]) == sorted(accepted)
    for name in accepted:
        assert fragment["exports"][name]["profile"] == ["string", "int"]

    rejected_export = root / "rejected-export"
    rejected_package = root / "rejected-package"
    for entry in rejected:
        name, reason = entry["name"], entry["reason"]
        assert not rejected_export.exists() and not rejected_package.exists()
        output = attempt(described(baseline["package"],
                                   {name: spec(baseline["package"], name)}),
                         rejected_export, reject=True)
        assert not rejected_export.exists()
        if name.isascii():
            assert f"exports.{name}" in output, f"{name!r}: {output}"
        else:
            assert "exports." in output, f"{name!r}: {output}"
        assert_rejection(output, name, reason)
        output = attempt(described(name, {"ok": spec(name, "ok")}),
                         rejected_package, reject=True)
        assert not rejected_package.exists()
        assert "package" in output, f"{name!r}: {output}"
        if name and name.isascii():
            assert name in output, f"{name!r}: {output}"
        assert_rejection(output, name, reason)

    bad_exports = {"test": spec(baseline["package"], "test"),
                   "requires": spec(baseline["package"], "requires"),
                   "ok": spec(baseline["package"], "ok")}
    bad_original = json.dumps(described(baseline["package"], bad_exports))
    bad_reversed = json.loads(
        bad_original, object_pairs_hook=lambda items: dict(reversed(items)))
    bad_first = root / "names-first-error-first"
    bad_second = root / "names-first-error-second"
    first_output = attempt(bad_original, bad_first, reject=True)
    second_output = attempt(json.dumps(bad_reversed), bad_second, reject=True)
    assert not bad_first.exists() and not bad_second.exists()
    assert first_output == second_output
    assert "exports.requires" in first_output
    assert "exports.test" not in first_output
    assert_rejection(first_output, "requires", "Yom keyword")

    single = spec(baseline["package"], "requires")
    duplicate_exports = ('{"requires": ' + json.dumps(single) +
                         ', "requires": ' + json.dumps(single) + '}')
    base = json.dumps({key: value for key, value in baseline.items()
                       if key != "exports"})
    duplicate_text = base[:-1] + ', "exports": ' + duplicate_exports + '}'
    duplicate_dest = root / "names-duplicate"
    output = attempt(duplicate_text, duplicate_dest, reject=True)
    assert not duplicate_dest.exists()
    assert "duplicate key" in output, output

    wrong_dest = root / "names-wrong-symbol"
    wrong = described(baseline["package"],
                      {"ok": {"symbol": "yni_measurements_v2_ok",
                              "profile": ["int"]}})
    output = attempt(wrong, wrong_dest, reject=True)
    assert not wrong_dest.exists()
    assert "wrong symbol for ok" in output, output

    seen = set()
    for index, entry in enumerate(rejected):
        if entry["reason"] in seen:
            continue
        seen.add(entry["reason"])
        name = entry["name"]
        empty_dest = root / f"names-empty-{index}"
        empty_dest.mkdir()
        output = attempt(described(baseline["package"],
                                   {name: spec(baseline["package"], name)}),
                         empty_dest, reject=True)
        assert empty_dest.is_dir() and not list(empty_dest.iterdir())
        assert_rejection(output, name, entry["reason"])
        sentinel_dest = root / f"names-sentinel-{index}"
        sentinel_dest.mkdir()
        sentinel = sentinel_dest / "keep"
        sentinel.write_bytes(b"original")
        attempt(described(baseline["package"],
                          {name: spec(baseline["package"], name)}),
                sentinel_dest, reject=True)
        assert list(sentinel_dest.iterdir()) == [sentinel]
        assert sentinel.read_bytes() == b"original"
    assert seen == set(reasons)
    package_sentinel_dest = root / "names-package-sentinel"
    package_sentinel_dest.mkdir()
    package_sentinel = package_sentinel_dest / "keep"
    package_sentinel.write_bytes(b"original")
    output = attempt(described("requires", {"ok": spec("requires", "ok")}),
                     package_sentinel_dest, reject=True)
    assert list(package_sentinel_dest.iterdir()) == [package_sentinel]
    assert package_sentinel.read_bytes() == b"original"
    assert_rejection(output, "requires", "Yom keyword")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("qualification requires Python assertions")
    metadata = json.loads(run(HERE.parents[2], "cargo", "metadata", "--locked",
                              "--no-deps", "--format-version", "1"))
    cli = Path(metadata["target_directory"]) / "debug" / ("yom" + EXE)
    with tempfile.TemporaryDirectory() as tmp:
        callable_names(Path(tmp))
    for owned in (False, True):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            package = root / ("owned" if owned else "measurements")
            package.mkdir()
            with tempfile.TemporaryDirectory(dir=root) as build:
                fragment = generation(Path(build), owned)
                archives = providers(Path(build) / "generated", package, owned)
            consume(root, cli, fragment, archives)
