"""Generate host-native manifests with independent expected answers."""

import argparse
import json
import math
import os
from pathlib import Path
import platform
import subprocess
import sys


ROOT = Path("benchmarks/workloads")
OUT = Path("target/benchmarks")
WINDOWS = os.name == "nt"
SUFFIX = ".exe" if WINDOWS else ""
YOM = str(Path("target/release") / ("yom" + SUFFIX))
CASES = [
    ("fib", 10, 32),
    ("sieve", 2, 20000),
    ("matrix", 2, 10000),
    ("sort", 2, 30000),
    ("string", 2, 30000),
    ("transfer", 2, 100000),
    ("cleanup", 2, 100000),
    ("result", 2, 100000),
]


def answers(small):
    """Use different algorithms from the timed implementations."""
    sizes = {name: a if small else b for name, a, b in CASES}
    prev, cur = 0, 1
    for _ in range(sizes["fib"]):
        prev, cur = cur, prev + cur
    yield prev

    primes = [p for p in range(2, 64)
              if all(p % d for d in range(2, math.isqrt(p) + 1))]
    yield sum(sum(p <= 48 + i % 16 for p in primes) for i in range(sizes["sieve"]))

    # Only the requested element of the product is needed for the oracle.
    yield sum(((i + 4 * ((i // 4) % 4) + k) % 17)
              * ((i + 2 * (4 * k + i % 4)) % 13)
              for i in range(sizes["matrix"]) for k in range(4))
    yield sum(sorted((i + 17 * j) % 31 for j in range(16))[i % 16]
              for i in range(sizes["sort"]))
    yield sum(len(str(i)) + 32 for i in range(sizes["string"]))

    # Each debit/credit contributes to every subsequent sampled balance.
    n = sizes["transfer"]
    yield 1000 * n + sum((n - i) * (i % 7 + 1) * (1 if i % 2 else -1)
                         for i in range(n))
    blocks, tail = divmod(sizes["cleanup"], 97)
    yield blocks * 96 * 97 // 2 + tail * (tail + 1) // 2
    yield sum(3 if i % 5 == 0 else i % 101 + 1 for i in range(sizes["result"]))


def version(*argv):
    return subprocess.check_output(argv, text=True).splitlines()[0]


def command(tool, program):
    source = str(ROOT / tool / program)
    exe = str(OUT / f"{tool}-{program}{SUFFIX}")
    if tool == "python":
        return [sys.executable, "-B", source + ".py"], None
    if tool == "c" and WINDOWS:
        return [exe], ["cl.exe", "/nologo", "/std:c11", "/O2", "/W4",
                       source + ".c", f"/Fo{OUT / (program + '.obj')}",
                       f"/Fe{exe}", "/link", "/INCREMENTAL:NO"]
    build = {
        "yom": [YOM, "build", source + ".yom", "-o", exe],
        "c": ["cc", "-std=c11", "-Wall", "-Wextra", "-Werror", "-O2",
              source + ".c", "-o", exe],
        "rust": ["rustc", "--edition=2024", "-O", "-D", "warnings",
                 source + ".rs", "-o", exe],
        "go": ["go", "build", "-o", exe, source + ".go"],
    }
    return [exe], build[tool]


def prepare(small, tools):
    workloads = []
    expected = list(answers(small))
    for tool in tools:
        for index, (name, a, b) in enumerate([("startup", 0, 0), *CASES]):
            argv, build = command(tool, "startup" if index == 0 else "suite")
            workloads.append({
                "id": f"{tool}-{name}", "tool": tool,
                "role": "control" if index == 0 else "workload",
                "argv": argv,
                # Each compiled suite is built once, on its first entry.
                "build_argv": build if index <= 1 else None,
                "flags": {
                    "yom": ["release compiler", "Cranelift opt_level=speed",
                            "fresh enum transfers", "contracts enabled"],
                    "rust": ["-O", "explicit checks"],
                    "c": ["/O2" if WINDOWS else "-O2", "explicit checks"],
                    "go": ["default build"], "python": ["-B"],
                }[tool],
                "stdin": f"{index}\n{a if small else b}\n" if index else None,
                "expected_stdout": f"{expected[index-1]}\n" if index else "",
                "timeout_seconds": 120, "warmups": 2, "repetitions": 11,
            })
    manifest = {
        "schema": 1, "interleaving_seed": 20261228,
        "cache_policy": "warm after verification; no compiler cache flush",
        "toolchain_versions": tools, "workloads": workloads,
    }
    path = ROOT / ("small.json" if small else "manifest.json")
    path.write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
    print(path, expected)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--without-yom", action="store_true",
                        help="explicit peer-only Windows run while P3.21 is pending")
    args = parser.parse_args()
    if args.without_yom and not WINDOWS:
        parser.error("--without-yom is only for Windows pre-port comparisons")
    OUT.mkdir(parents=True, exist_ok=True)
    tools = {} if args.without_yom else {"yom": version(YOM, "--version")}
    tools.update({
        "c": "MSVC " + os.environ["VCToolsVersion"] if WINDOWS else version("cc", "--version"),
        "rust": version("rustc", "--version"), "go": version("go", "version"),
        "python": platform.python_version(),
    })
    print(tools)
    prepare(True, tools)
    prepare(False, tools)
