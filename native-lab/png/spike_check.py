"""SPIKE ONLY (PNG-01 B5 gate): stub png_native archive + real png
wrapper + archive-only consumer, on Linux via rbuild. Deleted once
the real provider lands; evidence is recorded in PNG-01.json."""
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
TARGET = "x86_64-unknown-linux-gnu"
ARCHIVE = "libyni_png_native.a"


def run(cwd, *args):
    p = subprocess.run(args, cwd=cwd, stdout=subprocess.PIPE,
                       stderr=subprocess.STDOUT, timeout=300)
    if p.returncode:
        raise RuntimeError(f"{args}: {p.returncode}\n"
                           + p.stdout.decode("utf-8", "replace"))
    return p.stdout


def main():
    if os.name == "nt":
        raise RuntimeError("spike is Linux-only (rbuild)")
    metadata = json.loads(run(ROOT, "cargo", "metadata", "--locked",
                              "--no-deps", "--format-version", "1"))
    cli = Path(metadata["target_directory"]) / "debug" / "yom"
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        native = root / "png_native"
        native.mkdir()
        work = root / "work"
        work.mkdir()
        shutil.copyfile(HERE / "provider.h", work / "provider.h")
        shutil.copyfile(HERE / "spike/provider_stub.c",
                        work / "provider_stub.c")
        run(work, sys.executable,
            str(ROOT / "native-lab/sdk/yni/generate.py"),
            str(HERE / "png_native.json"), "generated")
        run(work, "cc", "-std=c11", "-O2", "-I.", "-c",
            "provider_stub.c", "-o", "provider_stub.o")
        run(work, "cc", "-std=c11", "-Wall", "-Wextra",
            "-Wstrict-prototypes", "-Werror", "-I.", "-c",
            "generated/adapter.c", "-o", "adapter.o")
        archive = native / ARCHIVE
        run(work, "ar", "rcs", str(archive),
            "provider_stub.o", "adapter.o")
        descriptor = json.loads(
            (work / "generated/exports.json").read_bytes())
        descriptor.update(
            target=TARGET, system_libraries=[],
            artifact={"path": ARCHIVE,
                      "sha256": hashlib.sha256(
                          archive.read_bytes()).hexdigest()})
        (native / "native.json").write_text(
            json.dumps(descriptor, sort_keys=True), encoding="utf-8")
        (native / "yom.toml").write_text(
            (HERE / "png_native/yom.toml").read_text(encoding="utf-8"),
            encoding="utf-8")
        assert {p.name for p in native.iterdir()} == {
            "native.json", "yom.toml", ARCHIVE}
        wrapper = root / "png"
        wrapper.mkdir()
        for name in ("yom.toml", "png.yom"):
            shutil.copyfile(HERE / "png" / name, wrapper / name)
        assert {p.name for p in wrapper.iterdir()} == {
            "yom.toml", "png.yom"}
        app = root / "app"
        app.mkdir()
        (app / "yom.toml").write_text("""schema_version = 1
[package]
name = "spike_app"
version = "0.1.0"
entry = "main.yom"
[dependencies]
png = { path = "../png" }
""", encoding="utf-8")
        shutil.copyfile(HERE / "spike/main.yom", app / "main.yom")
        run(app, str(cli), "check", "main.yom")
        run(app, str(cli), "build", "main.yom", "-o", "consumer")
        out = run(app, str(app / "consumer"))
        assert out.splitlines() == [b"png spike passed"], out
    print("png spike passed: wrapper Image/Size across packages, "
          "invariants, widening >255, archive-only consumer, "
          "zero live delta")


if __name__ == "__main__":
    main()
