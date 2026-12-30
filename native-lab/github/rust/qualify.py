"""Dual-host CI harness. Only the maintainer prepares provider code."""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
GH1 = HERE.parent / "yompm.py"
WINDOWS = os.name == "nt"
YOM = Path(sys.argv[1]).resolve(strict=True)
PINS = {"arithmetic": "ac7b7ce93c953472c27b8a19cab2113d586cc82c",
        "stock": "40004c79e44268a572657ea503543842e3fa0deb"}


def run(root, *args):
    return subprocess.run(args, cwd=root, check=True, timeout=120)


def project(root, name, code):
    root.mkdir()
    (root / "yom.toml").write_text(
        f'schema_version = 1\n[package]\nname = "{name}"\nversion = "1.0.0"\nentry = "main.yom"\n',
        encoding="utf-8")
    (root / "main.yom").write_text(code, encoding="utf-8")


def consumer(root, expected, payload):
    run(root, YOM, "verify")
    run(root, sys.executable, GH1, "verify")
    run(root, YOM, "check", "main.yom")
    exe = root / ("app.exe" if WINDOWS else "app")
    run(root, YOM, "build", "main.yom", "-o", exe)
    output = subprocess.check_output([exe], cwd=root, text=True, timeout=15)
    if output != expected:
        raise RuntimeError(repr(output))
    print(root.name, "consumer output:", output)
    with payload.open("ab") as file:
        file.write(b"\n")
    if subprocess.run([YOM, "verify"], cwd=root, timeout=15).returncode != 1:
        raise RuntimeError("altered package accepted")


def live(root):
    project(root, "live", "import arithmetic\nimport stock\n\nfn main():\n"
            "    print(arithmetic.add(2, 3))\n    print(stock.needed(8, 3))\n"
            "    print(stock.needed(3, 8))\n")
    for name in PINS:
        run(root, YOM, "add", f"github.com/yom-lang/fixture-{name}@v1.0.0")
    lock = (root / "yom.lock").read_bytes()
    records = json.loads(lock)["packages"]
    if {k: v["commit"] for k, v in records.items()} != PINS:
        raise RuntimeError("tag drift")
    shutil.rmtree(root / "vendor")
    run(root, YOM, "restore")
    if (root / "yom.lock").read_bytes() != lock:
        raise RuntimeError("restore rewrote lock")
    consumer(root, "5\n5\n0\n", root / "vendor/stock/lib.yom")


def prepare(base):
    with tempfile.TemporaryDirectory(dir=base) as tmp:
        work = Path(tmp)
        (work / "count.c").write_text(
            "#include <stdint.h>\n"
            "int32_t yom_bytecount_v1_count(const uint8_t *p, uint64_t n, uint64_t *out)"
            "{ (void)p; *out = n; return 0; }\n", encoding="ascii")
        if WINDOWS:
            run(work, "cl.exe", "/nologo", "/MT", "/c", "count.c")
            run(work, "lib.exe", "/nologo", "/OUT:count.lib", "count.obj")
        else:
            run(work, "cc", "-c", "count.c", "-o", "count.o")
            run(work, "ar", "rcs", "count.a", "count.o")
        (work / "report").write_text(
            "native-static-libs: " + ("kernel32.lib" if WINDOWS else "-lm"), encoding="ascii")
        run(work, sys.executable, GH1, "pack", "bytecount", "1.0.0", "count",
            "yom_bytecount_v1_count", "count.lib" if WINDOWS else "count.a",
            "report", base / "packed")


def reuse(base):
    prepare(base)
    for name in ("first", "second"):
        project(base / name, name, "import bytecount\n\nfn main():\n"
                '    match bytecount.count("café"):\n'
                "        case Result.Ok(n):\n            print(n)\n"
                '        case Result.Err(error):\n            print("failed")\n')
    os.environ["GH3_FIXTURE"] = str(base)
    run(HERE, "cargo", "test", "--locked", "tests::install_prepared", "--", "--ignored", "--exact")
    for name in ("first", "second"):
        root = base / name
        artifact, = (root / "vendor/bytecount/lib").iterdir()
        if artifact.read_bytes() != (base / "packed/lib" / artifact.name).read_bytes():
            raise RuntimeError("archive differs")
        consumer(root, "5\n", artifact)


with tempfile.TemporaryDirectory() as directory:
    reuse(Path(directory))
    if "--offline" not in sys.argv:
        live(Path(directory) / "live")
