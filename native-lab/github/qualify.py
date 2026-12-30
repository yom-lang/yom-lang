"""Live GH2A qualification. Run only on the isolated Actions runners."""
import contextlib
import io
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

import yompm as pm

EXAMPLES = Path(__file__).resolve().parent / "example"
PINS = {
    "arithmetic": ("ac7b7ce93c953472c27b8a19cab2113d586cc82c", "library", "src/library.yom"),
    "stock": ("40004c79e44268a572657ea503543842e3fa0deb", "stock", "lib.yom"),
}


def no_fetch(*args):
    raise AssertionError(f"unexpected fetch: {args}")


def pinned_only(domain, path, limit):
    pm.require(domain == "raw.githubusercontent.com", "restore attempted tag lookup")
    pm.require(any(path in (f"/yom-lang/fixture-{name}/{sha}/{file}"
                            for file in ("yom.toml", entry))
                   for name, (sha, _, entry) in PINS.items()), "unexpected restore path")
    return pm.https(domain, path, limit)


def check_inputs():
    records = pm.locked(False)
    pm.require(records.keys() == PINS.keys(), "unexpected packages")
    for name, (sha, folder, entry) in PINS.items():
        pm.require(records[name]["commit"] == sha, f"tag drift: {name}")
        for file in ("yom.toml", entry):
            expected = (EXAMPLES / folder / file).read_bytes().replace(b"\r\n", b"\n")
            actual = (pm.VENDOR / name / file).read_bytes().replace(b"\r\n", b"\n")
            pm.require(actual == expected, f"unexpected content: {name}/{file}")
        print(name, sha)


def qualify(yom):
    dependencies = io.StringIO()
    with contextlib.redirect_stdout(dependencies):
        for name in PINS:
            source = f"github.com/yom-lang/fixture-{name}@v1.0.0"
            pm.require(pm.main(["add", source]) == 0, f"failed to add {source}")
    check_inputs()
    lock = pm.LOCK.read_bytes()
    shutil.rmtree(pm.VENDOR)
    pm.require(pm.main(["restore"], pinned_only) == 0, "restore failed")
    pm.require(pm.LOCK.read_bytes() == lock, "restore rewrote lock")
    check_inputs()
    pm.require(pm.main(["verify"], no_fetch) == 0, "offline verification failed")
    Path("yom.toml").write_text(
        'schema_version = 1\n\n[package]\nname = "consumer"\nversion = "1.0.0"\n'
        'entry = "main.yom"\n\n[dependencies]\n' + dependencies.getvalue(), encoding="utf-8")
    Path("main.yom").write_text(
        "import arithmetic\nimport stock\n\nfn main():\n"
        "    print(arithmetic.add(2, 3))\n    print(stock.needed(8, 3))\n"
        "    print(stock.needed(3, 8))\n", encoding="utf-8")
    exe = Path("consumer.exe" if os.name == "nt" else "consumer").absolute()
    subprocess.run([yom, "check", "main.yom"], check=True)
    subprocess.run([yom, "build", "main.yom", "-o", exe], check=True)
    result = subprocess.run([exe], check=True, stdout=subprocess.PIPE, text=True, timeout=15)
    pm.require(result.stdout == "5\n5\n0\n", f"unexpected output {result.stdout!r}")
    print("Restored consumer output:", result.stdout)
    with (pm.VENDOR / "stock/lib.yom").open("ab") as file:
        file.write(b"\n")
    error = io.StringIO()
    with contextlib.redirect_stderr(error):
        status = pm.main(["verify"], no_fetch)
    pm.require(status == 1 and "lock mismatch: stock" in error.getvalue(), "tampering missed")
    print("Modified stock source rejected offline")


if __name__ == "__main__":
    compiler = Path(sys.argv[1]).resolve(strict=True)
    with tempfile.TemporaryDirectory() as tmp, contextlib.chdir(tmp):
        qualify(compiler)
