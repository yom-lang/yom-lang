"""Explicit qualification only. Execute the examples using the real package preparers."""
import json
import os
from pathlib import Path
import runpy
import subprocess
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[2]
EXE = ".exe" if os.name == "nt" else ""


def run(cwd, *args):
    result = subprocess.run(args, cwd=cwd, capture_output=True, timeout=120)
    if result.returncode:
        raise RuntimeError(f"{args}: {result.returncode}\n{result.stdout!r}\n{result.stderr!r}")
    return result.stdout


def consume(root, cli, name, server=None):
    package = root / name
    artifact = json.loads((package / "native.json").read_bytes())["artifact"]["path"]
    assert {p.name for p in package.iterdir()} == {"native.json", "yom.toml", artifact}
    app = root / "app"
    app.mkdir()
    (app / "yom.toml").write_text(f"""schema_version = 1
[package]
name = "example_app"
version = "0.1.0"
entry = "main.yom"
[dependencies]
{name} = {{ path = "../{name}" }}
""", encoding="utf-8")
    text = (HERE / "examples" / f"{name}.yom").read_text(encoding="utf-8")
    if server:
        text = text.replace("HOST_PORT", f"127.0.0.1:{server.server_port}")
    source = app / "main.yom"
    source.write_text(text, encoding="utf-8")
    binary = app / ("consumer" + EXE)
    run(app, cli, "check", source)
    run(app, cli, "build", source, "-o", binary)
    if server:
        assert server.connections == 0
    assert run(app, binary).splitlines() == [f"{name} passed".encode()]
    if server:
        assert server.connections == 1 and server.paths == ["/text?q=1"], server.paths
        print("HTTP example: one GET, exact NUL text, HTTPS rejected, zero live delta")
    else:
        call = "remaining(buffer_len(decoded))"
        assert text.count(call) == 1
        source.write_text(text.replace(call, "remaining(65537)"), encoding="utf-8")
        invalid = app / ("invalid" + EXE)
        run(app, cli, "build", source, "-o", invalid)
        failure = subprocess.run([invalid], cwd=app, capture_output=True, timeout=30)
        assert failure.returncode != 0 and not failure.stdout
        assert b"precondition failed in function `remaining`" in failure.stderr, failure.stderr
        print("zlib example: binary round trip, malformed rejected, zero live delta, contract failure verified")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("qualification requires Python assertions")
    metadata = json.loads(run(ROOT, "cargo", "metadata", "--locked", "--no-deps",
                              "--format-version", "1"))
    cli = Path(metadata["target_directory"]) / "debug" / ("yom" + EXE)
    http = runpy.run_path(str(ROOT / "native-lab/http_body/check.py"))
    zlib = runpy.run_path(str(ROOT / "native-lab/zlib/check.py"))
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        http["prepare"](root / "http")
        with http["serving"]() as server:
            consume(root, cli, "http", server)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        zlib["prepare"](root / "zlib")
        consume(root, cli, "zlib")
