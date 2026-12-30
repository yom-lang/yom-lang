#!/usr/bin/env python3
"""NI-04 distribution runner.

Prepares temporary C/Rust packages outside the checkout from the
read-only NI-01 provider sources and NI-02 generator, then runs the
complete consumer.py command for both positive cases and the full
negative matrix. Every consumer invocation carries a sitecustomize
audit hook (subprocess/shell and network recording) via PYTHONPATH;
negative runs also use an empty PATH. Schema-1 JSON goes to stdout,
diagnostics to stderr, and the exit code is nonzero on any failure.
"""

import copy
import hashlib
import importlib.util
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import traceback
from pathlib import Path

sys.dont_write_bytecode = True

DIR = Path(__file__).resolve().parent
LAB = DIR.parent
BYTECOUNT_DIR = LAB / "bytecount"
SDK_DIR = LAB / "sdk"
CONSUMER_PY = DIR / "consumer.py"
CONSUMER_C = DIR / "consumer.c"
WIN = sys.platform.startswith("win")
TARGET = "x86_64-pc-windows-msvc" if WIN else "x86_64-unknown-linux-gnu"
LINUX_TARGET = "x86_64-unknown-linux-gnu"
WINDOWS_TARGET = "x86_64-pc-windows-msvc"
SYMBOL = "yom_bytecount_v1_count"
POSITIVE_NAMES = ["empty", "abc", "cafe_utf8", "embedded_zero"]
COUNT_RE = re.compile(r"^case=(\S+) status=(-?\d+) count=(-?\d+)$")
DIAGNOSTIC_RE = re.compile(r"^error: ([^:\n]+):", re.MULTILINE)

EXPECTED_FIELD = {
    "clean_c": None,
    "clean_rust": None,
    "manifest_malformed_json": "manifest",
    "manifest_duplicate_key": "manifest.schema",
    "manifest_unknown_field": "manifest.fetch",
    "manifest_entry_escape": "manifest.entry",
    "manifest_entry_absolute": "manifest.entry",
    "manifest_entry_symlink": "manifest.entry",
    "manifest_dependency_absolute": "manifest.dependencies.bytecount.path",
    "lock_malformed_json": "lock",
    "lock_duplicate_key": "lock.schema",
    "lock_unknown_field": "lock.fetch",
    "lock_dependency_keys": "lock.dependencies",
    "package_malformed_json": "package",
    "package_duplicate_key": "package.schema",
    "package_unknown_field": "package.fetch",
    "metadata_name": "bytecount.name",
    "wrong_abi_major": "bytecount.abi_major",
    "metadata_version": "bytecount.version",
    "metadata_provider": "bytecount.provider",
    "wrong_target": "bytecount.target",
    "metadata_symbol": "bytecount.symbol",
    "artifact_path_escape": "bytecount.artifact.path",
    "artifact_path_absolute": "bytecount.artifact.path",
    "artifact_symlink_escape": "bytecount.artifact.path",
    "metadata_artifact_path": "bytecount.artifact.path",
    "metadata_artifact_kind": "bytecount.artifact.kind",
    "missing_artifact": "bytecount.artifact.path",
    "header_path_escape": "bytecount.header.path",
    "header_path_absolute": "bytecount.header.path",
    "header_symlink_escape": "bytecount.header.path",
    "metadata_header_path": "bytecount.header.path",
    "missing_header": "bytecount.header.path",
    "artifact_bytes_tampered": "bytecount.artifact.sha256",
    "artifact_lock_digest_tampered": "bytecount.artifact.sha256",
    "header_bytes_tampered": "bytecount.header.sha256",
    "header_lock_digest_tampered": "bytecount.header.sha256",
    "malformed_artifact_digest": "bytecount.artifact.sha256",
    "malformed_header_digest": "bytecount.header.sha256",
}
CASE_ORDER = list(EXPECTED_FIELD)

CANARY_CODE = (
    "from pathlib import Path\n"
    "Path(__file__).with_name('canary-ran').write_text('ran\\n', encoding='utf-8')\n"
)

AUDIT_CODE = '''import json as _json
import os as _os
import subprocess as _subprocess
import sys as _sys

_LOG = _os.environ.get("NI04_AUDIT_LOG")


def _record(record):
    if not _LOG:
        return
    try:
        with open(_LOG, "a", encoding="utf-8") as handle:
            handle.write(_json.dumps(record) + "\\n")
    except Exception:
        pass


def _hook(event, args):
    if event.startswith("socket."):
        _record({"kind": "network", "event": event})
        raise PermissionError("network access rejected")


_sys.addaudithook(_hook)

_OriginalPopen = _subprocess.Popen


class _AuditedPopen(_OriginalPopen):
    def __init__(self, args, *pargs, **kwargs):
        shell = bool(kwargs.get("shell", False))
        argv = args if isinstance(args, list) else str(args)
        _record({"kind": "subprocess", "shell": shell, "argv": argv})
        if shell or not isinstance(args, list):
            raise PermissionError("shell or non-list subprocess invocation rejected")
        super().__init__(args, *pargs, **kwargs)


_subprocess.Popen = _AuditedPopen
'''


def run_logged(args, cwd, label):
    print("+ " + " ".join(args), file=sys.stderr, flush=True)
    proc = subprocess.run(args, cwd=str(cwd), capture_output=True, text=True,
                          encoding="utf-8", errors="replace", timeout=300)
    if proc.returncode:
        raise RuntimeError("%s failed rc=%d\n%s\n%s"
                           % (label, proc.returncode, proc.stdout, proc.stderr))
    return proc


def write_json(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes((json.dumps(data, indent=2) + "\n").encode("utf-8"))


def read_json(path):
    return json.loads(path.read_bytes().decode("utf-8"))


def load_oracle_expectation():
    path = BYTECOUNT_DIR / "check.py"
    spec = importlib.util.spec_from_file_location("ni01_check_readonly", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    oracle = module.oracle()
    names = list(POSITIVE_NAMES)
    counts = [oracle[name]["count"] for name in names]
    statuses = [oracle[name]["status"] for name in names]
    return names, counts, statuses


def expected_artifact(provider):
    if provider == "c":
        if WIN:
            return "lib/bytecount_c.obj", "object"
        return "lib/bytecount_c.o", "object"
    if WIN:
        return "lib/bytecount_rust.lib", "staticlib"
    return "lib/libbytecount_rust.a", "staticlib"


def build_base_packages(root):
    generated = root / "generated"
    run_logged([sys.executable, str(SDK_DIR / "generate.py"),
                str(SDK_DIR / "bytecount.json"), str(generated)],
               root, "generate binding")
    header_bytes = (generated / "binding.h").read_bytes()
    cc = "cl" if WIN else shutil.which("cc")
    if not cc:
        raise RuntimeError("C compiler not found (cl/cc)")

    bases = {}
    for provider in ("c", "rust"):
        package_dir = root / ("base-package-" + provider)
        (package_dir / "include").mkdir(parents=True)
        (package_dir / "lib").mkdir(parents=True)
        (package_dir / "include" / "binding.h").write_bytes(header_bytes)
        (package_dir / "build.py").write_text(CANARY_CODE, encoding="utf-8")
        artifact_rel, kind = expected_artifact(provider)
        artifact_path = package_dir.joinpath(*artifact_rel.split("/"))
        if provider == "c":
            source = str(BYTECOUNT_DIR / "provider.c")
            if WIN:
                args = [cc, "/nologo", "/std:c11", "/c", "/W4",
                        "/I" + str(BYTECOUNT_DIR), "/Fo" + str(artifact_path),
                        source]
            else:
                args = [cc, "-std=c11", "-Wall", "-Wextra",
                        "-I" + str(BYTECOUNT_DIR), "-c", source,
                        "-o", str(artifact_path)]
            run_logged(args, root, "build C provider")
        else:
            args = ["rustc", "--edition", "2021", "--target", TARGET,
                    "--crate-type", "staticlib", "--crate-name",
                    "yom_bytecount_provider", "--check-cfg",
                    "cfg(ni01_v2_only)", "-C", "panic=abort",
                    str(BYTECOUNT_DIR / "provider.rs"),
                    "-o", str(artifact_path)]
            run_logged(args, root, "build Rust provider")
            if not artifact_path.is_file():
                found = [p for p in (package_dir / "lib").glob("*yom_bytecount_provider*")
                         if p.is_file() and p.suffix in (".lib", ".a")]
                if len(found) != 1:
                    raise RuntimeError("rustc produced no expected staticlib")
                found[0].replace(artifact_path)
        package = {
            "schema": 1,
            "name": "bytecount",
            "version": "0.1.0",
            "provider": provider,
            "abi_major": 1,
            "target": TARGET,
            "symbol": SYMBOL,
            "artifact": {"path": artifact_rel, "kind": kind},
            "header": {"path": "include/binding.h"},
        }
        write_json(package_dir / "package.json", package)
        lock_dependency = {
            "version": "0.1.0",
            "provider": provider,
            "abi_major": 1,
            "target": TARGET,
            "symbol": SYMBOL,
            "artifact": {
                "path": artifact_rel,
                "kind": kind,
                "sha256": hashlib.sha256(artifact_path.read_bytes()).hexdigest(),
            },
            "header": {
                "path": "include/binding.h",
                "sha256": hashlib.sha256(header_bytes).hexdigest(),
            },
        }
        bases[provider] = {"dir": package_dir, "package": package,
                           "lock_dep": lock_dependency}
    return bases


def make_dir_link(target, link):
    try:
        os.symlink(target, link, target_is_directory=True)
        return
    except OSError:
        if not WIN:
            raise
    proc = subprocess.run(
        ["cmd.exe", "/d", "/s", "/c", 'mklink /J "%s" "%s"' % (link, target)],
        capture_output=True, text=True, encoding="utf-8", errors="replace",
        timeout=60)
    if proc.returncode:
        raise RuntimeError("mklink failed: %s\n%s" % (proc.stdout, proc.stderr))


def duplicate_schema(path):
    text = path.read_text(encoding="utf-8")
    if '"schema": 1' not in text:
        raise RuntimeError("cannot build duplicate-key fixture for %s" % path)
    path.write_text(text.replace('"schema": 1', '"schema": 1, "schema": 1', 1),
                    encoding="utf-8")


def flip_first_byte(path):
    data = bytearray(path.read_bytes())
    if not data:
        raise RuntimeError("cannot tamper empty file %s" % path)
    data[0] ^= 0xFF
    path.write_bytes(bytes(data))


def prepare_case(root, bases, name):
    provider = "rust" if name == "clean_rust" else "c"
    case_dir = root / "cases" / name
    package_dir = case_dir / ("package-" + provider)
    case_dir.mkdir(parents=True)
    shutil.copytree(bases[provider]["dir"], package_dir)
    consumer_dir = case_dir / "consumer"
    consumer_dir.mkdir()
    shutil.copyfile(CONSUMER_C, consumer_dir / "consumer.c")
    outside = case_dir / "outside"
    outside.mkdir()
    manifest = {
        "schema": 1,
        "package": "bytecount-consumer",
        "entry": "consumer.c",
        "dependencies": {
            "bytecount": {"path": "../package-" + provider, "abi_major": 1}
        },
    }
    lock = {"schema": 1,
            "dependencies": {"bytecount": copy.deepcopy(bases[provider]["lock_dep"])}}
    write_json(consumer_dir / "manifest.json", manifest)
    write_json(consumer_dir / "lock.json", lock)
    return {
        "name": name,
        "provider": provider,
        "case_dir": case_dir,
        "package_dir": package_dir,
        "consumer_dir": consumer_dir,
        "outside": outside,
        "manifest_path": consumer_dir / "manifest.json",
        "lock_path": consumer_dir / "lock.json",
        "package_path": package_dir / "package.json",
        "output": case_dir / ("consumer-out.exe" if WIN else "consumer-out"),
        "base": bases[provider],
    }


def apply_mutation(ctx):
    name = ctx["name"]
    if name in ("clean_c", "clean_rust"):
        return
    manifest_path = ctx["manifest_path"]
    lock_path = ctx["lock_path"]
    package_path = ctx["package_path"]
    package_dir = ctx["package_dir"]
    consumer_dir = ctx["consumer_dir"]
    outside = ctx["outside"]
    artifact_rel, _kind = expected_artifact(ctx["provider"])
    artifact_name = artifact_rel.split("/")[-1]
    artifact_file = package_dir.joinpath(*artifact_rel.split("/"))
    header_file = package_dir / "include" / "binding.h"

    if name == "manifest_malformed_json":
        manifest_path.write_text("{ invalid", encoding="utf-8")
        return
    if name == "manifest_duplicate_key":
        duplicate_schema(manifest_path)
        return
    if name == "manifest_unknown_field":
        data = read_json(manifest_path); data["fetch"] = True
        write_json(manifest_path, data); return
    if name == "manifest_entry_escape":
        shutil.copyfile(CONSUMER_C, outside / "consumer.c")
        data = read_json(manifest_path); data["entry"] = "../outside/consumer.c"
        write_json(manifest_path, data); return
    if name == "manifest_entry_absolute":
        data = read_json(manifest_path)
        data["entry"] = (consumer_dir / "consumer.c").as_posix()
        write_json(manifest_path, data); return
    if name == "manifest_entry_symlink":
        outside_entry = ctx["case_dir"] / "outside-entry"
        outside_entry.mkdir()
        shutil.copyfile(CONSUMER_C, outside_entry / "consumer.c")
        make_dir_link(str(outside_entry), str(consumer_dir / "entry_src"))
        data = read_json(manifest_path); data["entry"] = "entry_src/consumer.c"
        write_json(manifest_path, data); return
    if name == "manifest_dependency_absolute":
        data = read_json(manifest_path)
        data["dependencies"]["bytecount"]["path"] = package_dir.as_posix()
        write_json(manifest_path, data); return
    if name == "lock_malformed_json":
        lock_path.write_text("{ invalid", encoding="utf-8"); return
    if name == "lock_duplicate_key":
        duplicate_schema(lock_path); return
    if name == "lock_unknown_field":
        data = read_json(lock_path); data["fetch"] = True
        write_json(lock_path, data); return
    if name == "lock_dependency_keys":
        data = read_json(lock_path)
        data["dependencies"]["extra"] = copy.deepcopy(
            data["dependencies"]["bytecount"])
        write_json(lock_path, data); return
    if name == "package_malformed_json":
        package_path.write_text("{ invalid", encoding="utf-8"); return
    if name == "package_duplicate_key":
        duplicate_schema(package_path); return
    if name == "package_unknown_field":
        data = read_json(package_path); data["fetch"] = True
        write_json(package_path, data); return

    # Everything below loads the three JSON documents and mutates one
    # cross-checked field (or the staged file bytes) at a time.
    manifest = read_json(manifest_path)
    lock = read_json(lock_path)
    package = read_json(package_path)
    lock_dep = lock["dependencies"]["bytecount"]
    other_target = LINUX_TARGET if WIN else WINDOWS_TARGET

    if name == "metadata_name":
        package["name"] = "other"
    elif name == "wrong_abi_major":
        package["abi_major"] = 2; lock_dep["abi_major"] = 2
    elif name == "metadata_version":
        lock_dep["version"] = "0.2.0"
    elif name == "metadata_provider":
        lock_dep["provider"] = "rust"
    elif name == "wrong_target":
        package["target"] = other_target; lock_dep["target"] = other_target
    elif name == "metadata_symbol":
        package["symbol"] = "yom_wordcount_v1_count"
        lock_dep["symbol"] = "yom_wordcount_v1_count"
    elif name == "artifact_path_escape":
        package["artifact"]["path"] = "../outside/artifact.o"
        lock_dep["artifact"]["path"] = "../outside/artifact.o"
    elif name == "artifact_path_absolute":
        absolute = (outside / artifact_name).as_posix()
        package["artifact"]["path"] = absolute
        lock_dep["artifact"]["path"] = absolute
    elif name == "artifact_symlink_escape":
        outside_lib = ctx["case_dir"] / "outside-lib"
        outside_lib.mkdir()
        shutil.copyfile(artifact_file, outside_lib / artifact_name)
        write_json(manifest_path, manifest); write_json(lock_path, lock)
        write_json(package_path, package)
        shutil.rmtree(package_dir / "lib")
        make_dir_link(str(outside_lib), str(package_dir / "lib"))
        return
    elif name == "metadata_artifact_path":
        lock_dep["artifact"]["path"] = ("lib/other.obj" if WIN
                                        else "lib/other.o")
    elif name == "metadata_artifact_kind":
        package["artifact"]["kind"] = "staticlib"
        lock_dep["artifact"]["kind"] = "staticlib"
    elif name == "missing_artifact":
        artifact_file.unlink()
    elif name == "header_path_escape":
        package["header"]["path"] = "../outside/binding.h"
        lock_dep["header"]["path"] = "../outside/binding.h"
    elif name == "header_path_absolute":
        absolute = (outside / "binding.h").as_posix()
        package["header"]["path"] = absolute
        lock_dep["header"]["path"] = absolute
    elif name == "header_symlink_escape":
        outside_include = ctx["case_dir"] / "outside-include"
        outside_include.mkdir()
        shutil.copyfile(header_file, outside_include / "binding.h")
        write_json(manifest_path, manifest); write_json(lock_path, lock)
        write_json(package_path, package)
        shutil.rmtree(package_dir / "include")
        make_dir_link(str(outside_include), str(package_dir / "include"))
        return
    elif name == "metadata_header_path":
        lock_dep["header"]["path"] = "include/other.h"
    elif name == "missing_header":
        header_file.unlink()
    elif name == "artifact_bytes_tampered":
        flip_first_byte(artifact_file)
    elif name == "artifact_lock_digest_tampered":
        lock_dep["artifact"]["sha256"] = "0" * 64
    elif name == "header_bytes_tampered":
        flip_first_byte(header_file)
    elif name == "header_lock_digest_tampered":
        lock_dep["header"]["sha256"] = "0" * 64
    elif name == "malformed_artifact_digest":
        lock_dep["artifact"]["sha256"] = "ABC"
    elif name == "malformed_header_digest":
        lock_dep["header"]["sha256"] = "A" * 64
    else:
        raise RuntimeError("unknown case " + name)
    write_json(manifest_path, manifest)
    write_json(lock_path, lock)
    write_json(package_path, package)


def read_audit_records(path):
    if not path.is_file():
        return []
    records = []
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        if line.strip():
            records.append(json.loads(line))
    return records


def parse_consumer_counts(stdout):
    observed = {}
    for line in stdout.splitlines():
        match = COUNT_RE.match(line.strip())
        if match:
            name = match.group(1)
            if name in observed:
                raise ValueError("duplicate consumer case " + name)
            observed[name] = {"status": int(match.group(2)),
                              "count": int(match.group(3))}
    return observed


def main():
    machine = platform.machine().lower()
    results = {
        "schema": 1,
        "host": {
            "os": "windows" if WIN else "linux",
            "target": TARGET,
            "machine": platform.machine(),
            "python": platform.python_version(),
        },
        "cases": {},
        "failures": [],
    }
    failures = results["failures"]
    try:
        if machine not in {"amd64", "x86_64", "x64"}:
            raise RuntimeError("NI-04 requires x86_64, got " + platform.machine())
        if not WIN and not sys.platform.startswith("linux"):
            raise RuntimeError("unsupported host " + sys.platform)
        pos_names, pos_counts, pos_statuses = load_oracle_expectation()
        with tempfile.TemporaryDirectory(prefix="ni04-distribution-") as td:
            root = Path(td)
            audit_dir = root / "audit-support"
            audit_dir.mkdir()
            (audit_dir / "sitecustomize.py").write_text(AUDIT_CODE,
                                                        encoding="utf-8")
            empty_path = root / "empty-path"
            empty_path.mkdir()
            bases = build_base_packages(root)

            for name in CASE_ORDER:
                ctx = None
                try:
                    ctx = prepare_case(root, bases, name)
                    apply_mutation(ctx)
                    is_positive = EXPECTED_FIELD[name] is None
                    audit_log = ctx["case_dir"] / "audit.jsonl"
                    env = dict(os.environ)
                    env["PYTHONPATH"] = str(audit_dir)
                    env["NI04_AUDIT_LOG"] = str(audit_log)
                    if not is_positive:
                        env["PATH"] = str(empty_path)
                    argv = [sys.executable, str(CONSUMER_PY),
                            "--consumer-dir", str(ctx["consumer_dir"]),
                            "--output", str(ctx["output"])]
                    print("+ " + " ".join(argv), file=sys.stderr, flush=True)
                    proc = subprocess.run(argv, cwd=str(ctx["case_dir"]),
                                          env=env, capture_output=True, text=True,
                                          encoding="utf-8", errors="replace",
                                          timeout=180)
                    records = read_audit_records(audit_log)
                    compiler_invocations = sum(
                        1 for r in records if r.get("kind") == "subprocess")
                    network_events = sum(
                        1 for r in records if r.get("kind") == "network")
                    shell_invocations = sum(
                        1 for r in records
                        if r.get("kind") == "subprocess" and r.get("shell"))
                    diag_match = DIAGNOSTIC_RE.search(proc.stderr or "")
                    diagnostic = diag_match.group(1) if diag_match else None
                    output = ctx["output"]
                    record = {
                        "exit_code": proc.returncode,
                        "diagnostic_field": diagnostic,
                        "output_created": output.exists(),
                        "canary_ran": (ctx["package_dir"] / "canary-ran").exists(),
                        "compiler_invocations": compiler_invocations,
                        "network_events": network_events,
                        "observed_counts": None,
                        "resolution": None,
                    }
                    results["cases"][name] = record

                    if record["canary_ran"]:
                        failures.append(name + ": package canary ran")
                    if network_events or shell_invocations:
                        failures.append(name + ": audit network/shell violation")

                    if is_positive:
                        if proc.returncode != 0 or diagnostic is not None:
                            failures.append(
                                "%s: expected success rc=0, got rc=%s diag=%s stderr=%s"
                                % (name, proc.returncode, diagnostic,
                                   (proc.stderr or "")[:500]))
                        if compiler_invocations != 1:
                            failures.append("%s: expected exactly 1 compiler "
                                            "invocation, got %d"
                                            % (name, compiler_invocations))
                        if not output.exists():
                            failures.append(name + ": no output executable")
                        else:
                            try:
                                resolution = json.loads(proc.stdout)
                            except Exception:
                                resolution = None
                                failures.append(name + ": bad resolution JSON")
                            record["resolution"] = resolution
                            base = ctx["base"]
                            expected_resolution = {
                                "schema": 1,
                                "dependency": "bytecount",
                                "name": base["package"]["name"],
                                "version": base["package"]["version"],
                                "provider": base["package"]["provider"],
                                "abi_major": 1,
                                "target": base["package"]["target"],
                                "symbol": SYMBOL,
                                "artifact": dict(base["lock_dep"]["artifact"]),
                                "header": dict(base["lock_dep"]["header"]),
                                "output": str(output),
                            }
                            if resolution != expected_resolution:
                                failures.append(
                                    "%s: resolution mismatch observed=%s expected=%s"
                                    % (name, resolution, expected_resolution))
                            out_proc = subprocess.run(
                                [str(output)], cwd=str(ctx["case_dir"]),
                                capture_output=True, text=True, encoding="utf-8",
                                errors="replace", timeout=60)
                            if out_proc.returncode:
                                failures.append("%s: consumer rc=%d stderr=%s"
                                                % (name, out_proc.returncode,
                                                   out_proc.stderr[:500]))
                            try:
                                observed = parse_consumer_counts(out_proc.stdout)
                            except Exception as exc:
                                observed = {}
                                failures.append("%s: %s" % (name, exc))
                            record["observed_counts"] = [
                                observed.get(n, {}).get("count")
                                for n in pos_names]
                            if (list(observed) != pos_names
                                    or [observed[n]["status"] for n in pos_names]
                                    != pos_statuses
                                    or record["observed_counts"] != pos_counts):
                                failures.append(
                                    "%s: counts mismatch observed=%s expected=%s"
                                    % (name, observed, pos_counts))
                    else:
                        expected_field = EXPECTED_FIELD[name]
                        if proc.returncode == 0:
                            failures.append(name + ": expected nonzero exit")
                        if diagnostic != expected_field:
                            failures.append(
                                "%s: diagnostic %r != expected %r (stderr=%s)"
                                % (name, diagnostic, expected_field,
                                   (proc.stderr or "")[:500]))
                        if output.exists():
                            failures.append(name + ": output created on rejection")
                        if compiler_invocations != 0:
                            failures.append(
                                "%s: compiler invoked on rejection (%d)"
                                % (name, compiler_invocations))
                except Exception as exc:
                    failures.append("%s: %s: %s" % (name, type(exc).__name__, exc))
                    traceback.print_exc(file=sys.stderr)
                    if name not in results["cases"]:
                        output = (root / "cases" / name
                                  / ("consumer-out.exe" if WIN else "consumer-out"))
                        package_dir = root / "cases" / name / "package-c"
                        results["cases"][name] = {
                            "exit_code": None,
                            "diagnostic_field": None,
                            "output_created": output.exists(),
                            "canary_ran": (package_dir / "canary-ran").exists(),
                            "compiler_invocations": 0,
                            "network_events": 0,
                            "observed_counts": None,
                            "resolution": None,
                        }

            if set(results["cases"]) != set(CASE_ORDER) or \
                    len(results["cases"]) != len(CASE_ORDER):
                failures.append("missing or duplicate cases: observed=%s"
                                % sorted(results["cases"]))
    except Exception as exc:
        failures.append("%s: %s" % (type(exc).__name__, exc))
        results["error"] = failures[-1]
        traceback.print_exc(file=sys.stderr)
    results["ok"] = not failures
    print(json.dumps(results, indent=2))
    return 0 if results["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
