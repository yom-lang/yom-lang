"""F01 audit runner. Expectations are reviewed inputs, never recorded here."""
import argparse
import hashlib
import json
from pathlib import Path
import platform
import re
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
CASES = HERE / "cases/F01"
BASE = "62c56ffe386eadf24e3d10a8021572a24d4055dc"
CLI = ROOT / ("target/debug/yom.exe" if sys.platform == "win32" else "target/debug/yom")
SDK = ROOT / "native-lab/sdk/yni/generate.py"
LIMIT = 15
IDS = """u8-int i64-int float-f64 int-u8
local-buffer import-buffer local-bool import-bool local-option import-option
local-void import-void local-string import-string local-size import-size
local-result import-result keyword binary resource contract image error list
qualified generic sdk-requires sdk-test sdk-import sdk-ok""".split()


def require(condition, message):
    if not condition:
        raise ValueError(message)


def canonical(value):
    return (json.dumps(value, sort_keys=True, ensure_ascii=False,
                       separators=(",", ":"), allow_nan=False) + "\n").encode()


def unique(pairs):
    result = dict(pairs)
    require(len(result) == len(pairs), "duplicate key")
    return result


def load(path):
    raw = path.read_bytes()
    doc = json.loads(raw, object_pairs_hook=unique)
    require(raw == canonical(doc), f"noncanonical {path}")
    require(set(doc) == {"version", "cases"} and type(doc["version"]) is int
            and doc["version"] == 1, f"stale schema: {path}")
    require(set(doc["cases"]) == set(IDS), f"wrong inventory: {path}")
    return doc["cases"]


def inventory(folder):
    sources = load(folder / "sources.json")
    metadata = load(folder / "metadata.json")
    expected = load(folder / "expected.json")
    baseline = load(folder / "baseline" / f"{BASE}.json")
    for cases, digest in (
        (sources, "dfbb2b3738c266cc7a6f63e8d9974965e9323d71418d45d6a28f757f96c6d023"),
        (baseline, "9b85c8f3735c34d13dea568a030c558b2d6242a865669d33272eea1c08ce149b"),
    ):
        require(hashlib.sha256(canonical(dict(version=1, cases=cases))).hexdigest() == digest,
                "historical vector changed")
    require(canonical(expected) == canonical(baseline), "unapproved baseline change")
    for index, name in enumerate(IDS):
        sdk = name.startswith("sdk-")
        info = dict(index=index, backend="sdk" if sdk else "check")
        require(canonical(metadata[name]) == canonical(info), f"{name}: metadata")
        source = sources[name]
        require(set(source) == ({"description"} if sdk else {"app", "lib"})
                and all(isinstance(s, str) and s for s in source.values()), f"{name}: inputs")
        if sdk:
            json.loads(source["description"], object_pairs_hook=unique)
    return sources, metadata, expected


def invoke(args, cwd):
    return subprocess.run(args, cwd=cwd, capture_output=True, timeout=LIMIT,
                          stdin=subprocess.DEVNULL)


def diagnostics(raw, root):
    doc = json.loads(raw, object_pairs_hook=unique)
    require(type(doc["schema_version"]) is int and doc["schema_version"] == 1
            and isinstance(doc["diagnostics"], list), "unexpected CLI schema")
    files = {(root / pkg / "main.yom").resolve(): f"{pkg}/main.yom"
             for pkg in ("app", "lib")}
    result = []
    for item in doc["diagnostics"]:
        span = item["span"]
        file = files[(root / "app" / span["file"]).resolve()]
        result.append(dict(code=item["code"], severity=item["severity"], file=file,
                           start=span["start"], end=span["end"], related=item["related"]))
    return result


def exercise(root, source):
    if "description" in source:
        script = "import runpy,sys; runpy.run_path(sys.argv[1])['validate'](sys.argv[2])"
        plain = invoke([sys.executable, "-I", "-c", script, SDK, source["description"]], root)
        require(not plain.stderr, repr(plain.stderr))
        errors = []
    else:
        for pkg in ("app", "lib"):
            directory = root / pkg
            directory.mkdir()
            manifest = (f'schema_version = 1\n[package]\nname = "{pkg}"\n'
                        'version = "0.1.0"\nentry = "main.yom"\n')
            if pkg == "app":
                manifest += '[dependencies]\nlib = { path = "../lib" }\n'
            (directory / "yom.toml").write_bytes(manifest.encode())
            (directory / "main.yom").write_bytes(source[pkg].encode())
        command = [CLI, "check", "main.yom"]
        plain = invoke(command, root / "app")
        side = invoke([*command, "--json"], root / "app")
        require(side.returncode == plain.returncode and not side.stderr,
                f"diagnostic channel: {side.returncode} {side.stderr!r}")
        errors = diagnostics(side.stdout, root)
        text = plain.stderr.decode()
        headers = re.findall(r"^error\[(\w+)\]:", text, re.M)
        require(headers == [d["code"] for d in errors] and (errors or not text)
                and not re.search("panic|internal error", text, re.I), repr(text))
    return dict(expected_exit=plain.returncode, stdout_hex=plain.stdout.hex(),
                diagnostics=errors)


def report(folder=CASES, parent=None):
    require(IDS, "zero cases selected")
    sources, metadata, expected = inventory(folder)
    host = {"linux": "x86_64-unknown-linux-gnu",
            "win32": "x86_64-pc-windows-msvc"}[sys.platform]
    require(platform.machine().lower() in ("x86_64", "amd64"), "unsupported host")
    rows = []
    na = {"na": "validation only"}
    for name in IDS:
        with tempfile.TemporaryDirectory(dir=parent) as tmp:
            try:
                observed = exercise(Path(tmp), sources[name])
                require(canonical(observed) == canonical(expected[name]),
                        f"expected {expected[name]}, observed {observed}")
            except Exception as exc:
                raise ValueError(f"{name}: {exc}") from exc
        rows.append(dict(observed, id=name, host=host, backend=metadata[name]["backend"],
                         input=sources[name], limits={"seconds": LIMIT},
                         events=na, live_delta=na, artifacts=na))
    return canonical(dict(version=1, cases=rows))


def main():
    parser = argparse.ArgumentParser(allow_abbrev=False)
    selection = parser.add_mutually_exclusive_group(required=True)
    selection.add_argument("--all", action="store_true")
    selection.add_argument("--order", choices=["F01"])
    parser.parse_args()
    sys.stdout.buffer.write(report())


if __name__ == "__main__":
    try:
        main()
    except (OSError, KeyError, ValueError) as error:
        sys.exit(str(error))
