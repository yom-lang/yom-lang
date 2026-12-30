"""Explicit package preparation followed by archive-only Yom qualification."""
from contextlib import contextmanager
import hashlib
from http.server import BaseHTTPRequestHandler, HTTPServer
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import threading
import time

HERE = Path(__file__).resolve().parent
WIN = os.name == "nt"
TARGET = "x86_64-pc-windows-msvc" if WIN else "x86_64-unknown-linux-gnu"
EXE = ".exe" if WIN else ""
EXPECTED = ["/text?q=1", "/text?q=1", "/empty", "/empty", "/binary", "/binary",
            "/exact", "/chunk-exact", "/overflow", "/chunk-overflow", "/redirect",
            "/missing", "/truncated", "/closed", "/discard", "/stall"]


def run(cwd, *cmd, timeout=120, env=None):
    process = subprocess.run(cmd, cwd=cwd, timeout=timeout, env=env,
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    output = process.stdout.decode("utf-8", "replace")
    if process.returncode:
        raise RuntimeError(f"{cmd} exited {process.returncode}\n{output}")
    return output


def system_libraries(output):
    notes = [line.split("native-static-libs:", 1)[1] for line in output.splitlines()
             if "native-static-libs:" in line]
    if not notes:
        raise ValueError(f"missing native-static-libs note: {output}")
    names = []
    for token in notes[-1].split():
        # Rust's MSVC target reports the CRT as a default-library directive.
        # Only its bare library name belongs in an ADR-035 descriptor.
        if WIN and token.lower() == "/defaultlib:msvcrt":
            name = "msvcrt"
        else:
            name = token.removeprefix("-l").removesuffix(".lib")
        if not re.fullmatch("[A-Za-z][A-Za-z0-9_]*", name):
            raise ValueError(f"unsupported linker input {token!r}")
        if name not in names:
            names.append(name)
    if not 1 <= len(names) <= 64:
        raise ValueError("invalid system library count")
    return names


def prepare(package):
    package.mkdir()
    with tempfile.TemporaryDirectory() as tmp:
        work = Path(tmp)
        for file in ("Cargo.toml", "Cargo.lock"):
            shutil.copyfile(HERE / file, work / file)
        shutil.copytree(HERE / "src", work / "src")
        run(work, sys.executable, HERE.parent / "sdk/yni/generate.py",
            HERE / "http.json", "generated")
        output = run(work, "cargo", "rustc", "--release", "--locked", "--target", TARGET,
                     "--target-dir", "target", "--", "--print", "native-static-libs", timeout=600)
        archive = package / ("http_body.lib" if WIN else "libhttp_body.a")
        shutil.copyfile(work / "target" / TARGET / "release" / archive.name, archive)
        descriptor = json.loads((work / "generated/exports.json").read_bytes())
        descriptor.update(target=TARGET, system_libraries=system_libraries(output),
                          artifact={"path": archive.name,
                                    "sha256": hashlib.sha256(archive.read_bytes()).hexdigest()})
    (package / "native.json").write_text(json.dumps(descriptor, sort_keys=True), encoding="utf-8")
    (package / "yom.toml").write_text("""schema_version = 1
[package]
name = "http"
version = "0.1.0"
[native]
descriptor = "native.json"
""", encoding="utf-8")


class Handler(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def log_message(self, *args):
        pass

    def do_GET(self):
        self.server.paths.append(self.path)
        self.close_connection = True
        if self.path == "/closed":
            return
        if self.path == "/stall":
            self.server.stall_start = time.monotonic()
            self.server.stop.wait(20)
            return
        status = {"/redirect": 302, "/missing": 404, "/empty": 204}.get(self.path, 200)
        self.send_response(status)
        self.send_header("Connection", "close")
        if status == 302:
            self.send_header("Location", "/unexpected")
        body = {"/text?q=1": "a\0é".encode(), "/binary": b"\xff\0\x80\x01",
                "/discard": b"ignored", "/truncated": b"abc"}.get(self.path, b"")
        if self.path.endswith(("exact", "overflow")):
            body = b"x" * (65537 if self.path.endswith("overflow") else 65536)
        if self.path.startswith("/chunk-"):
            self.send_header("Transfer-Encoding", "chunked")
            self.end_headers()
            for chunk in (body[:123], body[123:]):
                self.wfile.write(b"%x\r\n" % len(chunk) + chunk + b"\r\n")
            self.wfile.write(b"0\r\n\r\n")
        else:
            if status != 204:
                self.send_header("Content-Length", "9" if self.path == "/truncated" else str(len(body)))
            self.end_headers()
            self.wfile.write(body)


class Server(HTTPServer):
    def get_request(self):
        sock, addr = super().get_request()
        self.connections += 1
        sock.settimeout(3)
        return sock, addr


@contextmanager
def serving():
    with Server(("127.0.0.1", 0), Handler) as server:
        server.paths = []
        server.connections = 0
        server.stop = threading.Event()
        thread = threading.Thread(target=server.serve_forever, args=(0.05,), daemon=True)
        thread.start()
        try:
            yield server
        finally:
            server.stop.set()
            server.shutdown()
            thread.join(timeout=5)
            assert not thread.is_alive()


def consume(root, cli):
    app = root / "app"
    app.mkdir()
    (app / "yom.toml").write_text("""schema_version = 1
[package]
name = "body_app"
version = "0.1.0"
entry = "main.yom"
[dependencies]
http = { path = "../http" }
""", encoding="utf-8")
    with serving() as origin, serving() as proxy:
        env = os.environ.copy()
        for key in ("http_proxy", "https_proxy", "all_proxy", "no_proxy"):
            value = "" if key == "no_proxy" else f"http://127.0.0.1:{proxy.server_port}"
            env[key] = env[key.upper()] = value
        source = app / "main.yom"
        template = (HERE / "main.yom").read_text(encoding="utf-8")
        source.write_text(template.replace("HOST_PORT", f"127.0.0.1:{origin.server_port}"),
                          encoding="utf-8")
        binary = app / ("consumer" + EXE)
        run(app, cli, "check", source, env=env)
        run(app, cli, "build", source, "-o", binary, env=env)
        assert origin.connections == proxy.connections == 0
        output = run(app, binary, timeout=15, env=env)
        elapsed = time.monotonic() - origin.stall_start
        assert output.splitlines() == ["HTTP bodies passed"], output
        assert 4 <= elapsed <= 10, elapsed
        assert origin.paths == EXPECTED, origin.paths
        assert origin.connections == len(EXPECTED), origin.connections
        assert proxy.connections == 0, proxy.paths
        print(f"HTTP bodies passed: {len(EXPECTED)} direct GETs, zero proxy connections, "
              f"stall {elapsed:.2f}s, zero live allocation delta")


if __name__ == "__main__":
    if not __debug__:
        raise RuntimeError("qualification requires Python assertions")
    metadata = json.loads(run(HERE.parents[1], "cargo", "metadata", "--locked", "--no-deps",
                              "--format-version", "1"))
    cli = Path(metadata["target_directory"]) / "debug" / ("yom" + EXE)
    with tempfile.TemporaryDirectory() as tmp:
        root = Path(tmp)
        prepare(root / "http")
        consume(root, cli)
