"""Isolated 2x2 codegen experiment using the standard interleaved runner."""

import json
import os
from pathlib import Path
import subprocess
import sys

import prepare

ARMS = {"base": (0, 0), "speed": (1, 0), "params": (0, 1), "both": (1, 1)}


def generate(small):
    version = prepare.version(prepare.YOM, "--version")
    prepare.prepare(small, {"yom": version})
    path = prepare.ROOT / ("small.json" if small else "manifest.json")
    data = json.loads(path.read_text(encoding="utf-8"))
    originals = data["workloads"]
    data["workloads"] = []
    data["toolchain_versions"] = dict.fromkeys(ARMS, version)
    for arm, (speed, params) in ARMS.items():
        for case in originals:
            name = case["id"].removeprefix("yom-")
            program = "startup" if name == "startup" else "suite"
            binary = str(prepare.OUT / f"{arm}-{program}{prepare.SUFFIX}")
            build = None
            if case["build_argv"]:
                build = [sys.executable, "-B", __file__, "build", arm,
                         *case["build_argv"][:-1], binary]
            data["workloads"].append(dict(
                case, id=f"{arm}-{name}", tool=arm, argv=[binary], build_argv=build,
                flags=["release compiler", "contracts enabled",
                       f"YOM_EXPERIMENT_SPEED={speed}", f"YOM_EXPERIMENT_PARAMS={params}"]))
    path.write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")


def summarize():
    data = json.loads(Path("results/summary.json").read_text(encoding="utf-8"))
    cases = data["controls"] + data["workloads"]
    rows = {case["id"]: case for case in cases}
    names = ["startup", *(name for name, _, _ in prepare.CASES)]
    expected = {f"{arm}-{name}" for name in names for arm in ARMS}
    if (set(rows) != expected or len(cases) != len(expected)
            or data["revision"] != os.environ["BENCH_SHA"]
            or any(case["sample_count"] != 11 for case in cases)):
        raise SystemExit("Unexpected cases, revision or samples")
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as out:
        print("Median ms (range width), 11 samples including startup and I/O.\n", file=out)
        print("|Case|base|speed|params|both|\n|---|---:|---:|---:|---:|", file=out)
        for name in names:
            values = [rows[f"{arm}-{name}"]["statistics"] for arm in ARMS]
            print(f"|{name}|" + "".join(
                f"{v['median_ns']/1e6:.3f} ({v['spread_ns']/1e6:.3f})|" for v in values),
                file=out)


if __name__ == "__main__":
    if len(sys.argv) == 1:
        prepare.OUT.mkdir(parents=True, exist_ok=True)
        generate(True)
        generate(False)
    elif sys.argv[1] == "build":
        speed, params = ARMS[sys.argv[2]]
        subprocess.run(sys.argv[3:], check=True, env=dict(
            os.environ, YOM_EXPERIMENT_SPEED=str(speed), YOM_EXPERIMENT_PARAMS=str(params)))
    elif sys.argv[1] == "summary":
        summarize()
    else:
        raise SystemExit("Unexpected experiment command")
