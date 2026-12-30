#!/usr/bin/env python3
"""NI-01 runner: shared harness object vs C/Rust v1, then both v2-only negatives.

Direct argv only (CI provides an activated MSVC x64 environment on
Windows), no Cargo, artifacts in a temporary directory, JSON to stdout.
"""

import json, platform, re, shutil, subprocess, sys, tempfile, traceback
from pathlib import Path

DIR = Path(__file__).resolve().parent
V1 = "yom_bytecount_v1_count"
V2 = "yom_bytecount_v2_count"
CASE = re.compile(r"^case=(\S+) status=(-?\d+) count=(\S+) sentinel_preserved=([01])$")

def oracle():
    data = {"empty": b"", "abc": b"abc", "cafe_utf8": "café".encode("utf-8"),
            "embedded_zero": bytes((0x61, 0x00, 0x62))}
    out = {name: {"status": 0, "count": len(value), "sentinel_preserved": False}
           for name, value in data.items()}
    out["null_empty"] = {"status": 0, "count": 0, "sentinel_preserved": False}
    out["null_nonempty"] = {"status": 1, "count": None, "sentinel_preserved": True}
    out["null_output"] = dict(out["null_nonempty"])
    return out

def parse(text):
    cases = {}
    for line in text.splitlines():
        match = CASE.match(line.strip())
        if not match:
            continue
        name, status, count, preserved = match.groups()
        if name in cases:
            raise ValueError("duplicate case " + name)
        cases[name] = {"status": int(status), "count": None if count == "absent" else int(count),
                       "sentinel_preserved": preserved == "1"}
    return cases

def unresolved(output, win):
    needle = "LNK2019" if win else "undefined reference"
    return next((line.strip() for line in output.splitlines()
                 if needle in line and V1 in line), None)

def main():
    expected = oracle()
    win = sys.platform.startswith("win")
    machine = platform.machine().lower()
    target = "x86_64-pc-windows-msvc" if win else "x86_64-unknown-linux-gnu"
    results = {
        "schema": 1,
        "host": {"os": "windows" if win else "linux", "target": target,
                 "machine": platform.machine(), "python": platform.python_version()},
        "oracle": expected,
        "providers": {},
        "link_results": [],
        "rustc_invocations": [],
        "comparison": {},
        "failures": [],
    }
    failures = results["failures"]
    try:
        if machine not in {"amd64", "x86_64", "x64"}:
            raise RuntimeError("NI-01 requires x86_64, got " + platform.machine())
        if not win and not sys.platform.startswith("linux"):
            raise RuntimeError("unsupported host " + sys.platform)
        with tempfile.TemporaryDirectory(prefix="ni01-bytecount-") as td:
            tmp = Path(td)
            exe_s = ".exe" if win else ""
            obj_s = ".obj" if win else ".o"
            lib_s = ".lib" if win else ".a"
            cc = "cl" if win else shutil.which("cc")
            if not cc:
                raise RuntimeError("C compiler not found (cl/cc)")

            def run(args):
                print("+ " + " ".join(args), file=sys.stderr, flush=True)
                return subprocess.run(args, cwd=tmp, capture_output=True, text=True,
                                      encoding="utf-8", errors="replace", timeout=180)

            def must(args, label):
                proc = run(args)
                if proc.returncode:
                    raise RuntimeError(f"{label} failed rc={proc.returncode}\n"
                                       f"{proc.stdout}\n{proc.stderr}")
                return proc

            def compile_c(src, obj, v2=False):
                if win:
                    args = [cc, "/nologo", "/std:c11", "/c", "/W4",
                            "/I" + str(DIR), "/Fo" + str(obj), str(src)]
                else:
                    args = [cc, "-std=c11", "-Wall", "-Wextra",
                            "-I" + str(DIR), "-c", str(src), "-o", str(obj)]
                if v2:
                    args.insert(1, "/DNI01_V2_ONLY=1" if win else "-DNI01_V2_ONLY=1")
                must(args, "compile " + src.name)

            def compile_rust(src, out, crate, v2=False):
                args = ["rustc", "--edition", "2021", "--target", target,
                        "--crate-type", "staticlib", "--crate-name", crate,
                        "--check-cfg", "cfg(ni01_v2_only)", "-C", "panic=abort",
                        str(src), "-o", str(out)]
                if v2:
                    args += ["--cfg", "ni01_v2_only"]
                results["rustc_invocations"].append(args)
                must(args, "compile " + src.name)

            def build(kind, v2):
                if kind == "c":
                    obj = tmp / (f"provider_c{'_v2' if v2 else ''}{obj_s}")
                    compile_c(DIR / "provider.c", obj, v2)
                    return obj
                lib = tmp / (f"libyom_bytecount_provider{'_v2' if v2 else ''}{lib_s}")
                compile_rust(DIR / "provider.rs", lib,
                             "yom_bytecount_provider" + ("_v2" if v2 else ""), v2)
                return lib

            def link(artifact, exe):
                if win:
                    return run([cc, "/nologo", str(harness), str(artifact), "/Fe" + str(exe)])
                return run([cc, str(harness), str(artifact), "-o", str(exe)])

            harness = tmp / ("harness" + obj_s)
            compile_c(DIR / "harness.c", harness)

            for kind in ("c", "rust"):
                entry = results["providers"][kind] = {"cases": None, "harness_exit_code": None}
                try:
                    artifact = build(kind, False)
                    exe = tmp / (f"harness_{kind}{exe_s}")
                    proc = link(artifact, exe)
                    results["link_results"].append(
                        {"provider": kind, "requested_symbol": V1, "provider_symbol": V1,
                         "exit_code": proc.returncode, "executable_created": exe.is_file()})
                    if proc.returncode or not exe.is_file():
                        raise RuntimeError(f"v1 link rc={proc.returncode}\n"
                                           f"{proc.stdout}\n{proc.stderr}")
                    proc = run([str(exe)])
                    entry["harness_exit_code"] = proc.returncode
                    entry["cases"] = parse(proc.stdout)
                    if proc.returncode:
                        failures.append(f"{kind} harness rc={proc.returncode}")
                except Exception as exc:
                    failures.append(f"{kind} v1: {exc}")
                    traceback.print_exc(file=sys.stderr)

            for kind in ("c", "rust"):
                try:
                    artifact = build(kind, True)
                    exe = tmp / (f"negative_{kind}{exe_s}")
                    proc = link(artifact, exe)
                    line = unresolved(proc.stdout + "\n" + proc.stderr, win)
                    ok = proc.returncode != 0 and not exe.exists() and line is not None
                    results["link_results"].append(
                        {"provider": kind, "requested_symbol": V1, "provider_symbol": V2,
                         "exit_code": proc.returncode, "executable_created": exe.exists(),
                         "unresolved_line": line})
                    if not ok:
                        failures.append(f"{kind} v2 negative link unexpected")
                except Exception as exc:
                    failures.append(f"{kind} v2: {exc}")
                    traceback.print_exc(file=sys.stderr)

            for kind in ("c", "rust"):
                match = results["providers"][kind]["cases"] == expected
                results["comparison"][kind + "_vs_oracle"] = match
                if not match:
                    failures.append(f"{kind} cases differ from oracle")
            same = (results["providers"]["c"]["cases"] is not None and
                    results["providers"]["c"]["cases"] == results["providers"]["rust"]["cases"])
            results["comparison"]["c_vs_rust"] = same
            if not same:
                failures.append("provider cases differ")
            invocations = results["rustc_invocations"]
            abort_logged = bool(invocations) and all(any(
                args[i] == "-C" and args[i + 1] == "panic=abort" for i in range(len(args) - 1))
                for args in invocations)
            results["rustc_panic_abort_logged"] = abort_logged
            if not abort_logged:
                failures.append("panic=abort missing from a rustc invocation")
    except Exception as exc:
        failures.append(f"{type(exc).__name__}: {exc}")
        results["error"] = failures[-1]
        traceback.print_exc(file=sys.stderr)
    results["ok"] = not failures
    print(json.dumps(results, indent=2))
    return 0 if results["ok"] else 1

if __name__ == "__main__":
    raise SystemExit(main())
