#!/usr/bin/env python3
"""NI-03 SQLite adapter runner.

Compiles the adapter and harness, runs all eight cases, and compares
the observed statuses, values, sentinel preservation, and cumulative
counter deltas against an independent Python oracle. Schema-1 JSON is
printed to stdout; command and diagnostic logs go to stderr. The
``open_failure`` path lives under the runner's temporary directory in
a ``missing`` subdirectory that is deliberately never created.
"""

import json
import platform
import re
import shutil
import subprocess
import sys
import tempfile
import traceback
from pathlib import Path

DIR = Path(__file__).resolve().parent
STAT_NAMES = [
    "connections_opened",
    "connections_closed",
    "statements_prepared",
    "statements_finalized",
    "conversion_errors",
    "busy_close_refusals",
    "finalize_errors",
    "close_errors",
]
OK, INVALID, SQLITE_ERROR, CONVERSION, BUSY, NO_ROW = 0, 1, 2, 3, 4, 5
CASE_RE = re.compile(
    r"^case=(?P<name>\S+) statuses=(?P<statuses>-?\d+(?:,-?\d+)*) "
    r"value=(?P<value>-?\d+|absent) sentinel_preserved=(?P<sentinel>[01]) "
    + " ".join("%s=(?P<%s>\\d+)" % (name, name) for name in STAT_NAMES)
    + r"$"
)
VERSION_RE = re.compile(r"^version=(\S+)$")
VERSION_VALUE_RE = re.compile(r"^\d+(?:\.\d+)+$")


def expected_case(statuses, value, sentinel_preserved, delta):
    return {
        "statuses": statuses,
        "value": value,
        "sentinel_preserved": sentinel_preserved,
        "counter_delta": dict(zip(STAT_NAMES, delta)),
    }


def expected_cases():
    return {
        "success": expected_case([OK] * 5, 42, False, [1, 1, 1, 1, 0, 0, 0, 0]),
        "create_insert_select": expected_case(
            [OK] * 11, 42, False, [1, 1, 3, 3, 0, 0, 0, 0]),
        "malformed_then_success": expected_case(
            [OK, SQLITE_ERROR, OK, OK, OK, OK], 42, False,
            [1, 1, 1, 1, 0, 0, 0, 0]),
        "conversion_error_cleanup": expected_case(
            [OK, OK, CONVERSION, OK, OK], None, True,
            [1, 1, 1, 1, 1, 0, 0, 0]),
        "busy_close_then_finalize": expected_case(
            [OK, OK, OK, BUSY, OK, OK], 42, False,
            [1, 1, 1, 1, 0, 1, 0, 0]),
        "no_row_cleanup": expected_case(
            [OK, OK, NO_ROW, OK, OK], None, True, [1, 1, 1, 1, 0, 0, 0, 0]),
        "invalid_and_double_release": expected_case(
            [INVALID] * 16, None, True, [0] * 8),
        "open_failure": expected_case(
            [SQLITE_ERROR], None, True, [0] * 8),
    }


def parse_output(text, failures):
    version = None
    cases = {}
    previous = {name: 0 for name in STAT_NAMES}
    for raw_line in text.splitlines():
        line = raw_line.strip()
        if line.startswith("version="):
            match = VERSION_RE.match(line)
            if not match or version is not None:
                failures.append("duplicate or malformed version line: " + line)
                continue
            version = match.group(1)
            if not VERSION_VALUE_RE.match(version):
                failures.append("malformed sqlite version: " + version)
            continue
        if not line.startswith("case="):
            continue
        match = CASE_RE.match(line)
        if not match:
            failures.append("malformed case line: " + line)
            continue
        name = match.group("name")
        totals = {stat: int(match.group(stat)) for stat in STAT_NAMES}
        delta = {stat: totals[stat] - previous[stat] for stat in STAT_NAMES}
        previous = totals
        if name in cases:
            failures.append("duplicate case " + name)
            continue
        cases[name] = {
            "statuses": [int(s) for s in match.group("statuses").split(",")],
            "value": None if match.group("value") == "absent"
                     else int(match.group("value")),
            "sentinel_preserved": match.group("sentinel") == "1",
            "counters": totals,
            "counter_delta": delta,
        }
    if version is None:
        failures.append("missing sqlite version line")
    return version, cases


def main():
    expected = expected_cases()
    win = sys.platform.startswith("win")
    machine = platform.machine().lower()
    target = "x86_64-pc-windows-msvc" if win else "x86_64-unknown-linux-gnu"
    results = {
        "schema": 1,
        "host": {
            "os": "windows" if win else "linux",
            "target": target,
            "machine": platform.machine(),
            "python": platform.python_version(),
            "sqlite_version": None,
        },
        "cases": {},
        "comparison": {},
        "failures": [],
    }
    failures = results["failures"]
    try:
        if machine not in {"amd64", "x86_64", "x64"}:
            raise RuntimeError("NI-03 requires x86_64, got " + platform.machine())
        if not win and not sys.platform.startswith("linux"):
            raise RuntimeError("unsupported host " + sys.platform)
        with tempfile.TemporaryDirectory(prefix="ni03-sqlite-") as td:
            tmp = Path(td)
            exe = tmp / ("harness.exe" if win else "harness")
            cc = "cl" if win else shutil.which("cc")
            if not cc:
                raise RuntimeError("C compiler not found (cl/cc)")

            def run(args):
                print("+ " + " ".join(args), file=sys.stderr, flush=True)
                return subprocess.run(args, cwd=tmp, capture_output=True, text=True,
                                      encoding="utf-8", errors="replace", timeout=180)

            adapter = str(DIR / "ni03_sqlite_adapter.c")
            harness = str(DIR / "harness.c")
            if win:
                build = [cc, "/nologo", "/std:c11", "/W4", "/I" + str(DIR),
                         adapter, harness, "winsqlite3.lib", "/Fe" + str(exe)]
            else:
                build = [cc, "-std=c11", "-Wall", "-Wextra", "-I" + str(DIR),
                         adapter, harness, "-lsqlite3", "-o", str(exe)]
            proc = run(build)
            if proc.returncode:
                raise RuntimeError("build failed rc=%d\n%s\n%s"
                                   % (proc.returncode, proc.stdout, proc.stderr))

            # The parent directory "missing" is deliberately not created.
            proc = run([str(exe), str(tmp / "missing" / "ni03.db")])
            if proc.stderr:
                print(proc.stderr, file=sys.stderr, end="")
            if proc.returncode:
                failures.append("harness rc=%d" % proc.returncode)
            version, cases = parse_output(proc.stdout, failures)
            results["host"]["sqlite_version"] = version
            results["cases"] = cases

            for name, want in expected.items():
                observed = cases.get(name)
                if observed is None:
                    failures.append("missing case " + name)
                    results["comparison"][name] = False
                    continue
                match = (
                    observed["statuses"] == want["statuses"]
                    and observed["value"] == want["value"]
                    and observed["sentinel_preserved"] == want["sentinel_preserved"]
                    and observed["counter_delta"] == want["counter_delta"]
                )
                results["comparison"][name] = match
                if not match:
                    failures.append("case %s mismatch observed=%s expected=%s"
                                      % (name, observed, want))
            for name in cases:
                if name not in expected:
                    failures.append("unexpected case " + name)
                    results["comparison"][name] = False
    except Exception as exc:
        failures.append("%s: %s" % (type(exc).__name__, exc))
        results["error"] = failures[-1]
        traceback.print_exc(file=sys.stderr)
    results["ok"] = not failures
    print(json.dumps(results, indent=2))
    return 0 if results["ok"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
