"""Render the validated, single-host benchmark summary in GitHub Actions."""

import json
import os
from pathlib import Path

data = json.loads(Path("results/summary.json").read_text(encoding="utf-8"))
tools = ["c", "rust", "go", "python"]
if os.environ["BENCH_SCOPE"] == "five-languages":
    tools.insert(0, "yom")
rows = ["startup", "fib", "sieve", "matrix", "sort", "string", "transfer", "cleanup", "result"]
entries = data["controls"] + data["workloads"]
by_id = {item["id"]: item for item in entries}
expected = {f"{tool}-{row}" for tool in tools for row in rows}
if (set(by_id) != expected or len(entries) != len(expected)
        or data["revision"] != os.environ["BENCH_SHA"]
        or any(item["sample_count"] != 11 for item in entries)):
    raise SystemExit("Unexpected revision, workloads or repetition counts")

env = data["environment"]
lines = [
    f"### {env['system']} {env['machine']} · exploratory benchmarks",
    f"Revision `{data['revision']}` · {os.environ['ImageOS']} {os.environ['ImageVersion']}",
    f"CPU: {env['cpu']} · {os.cpu_count()} logical processors visible",
    "",
    "Median milliseconds (max − min in parentheses). 11 processes per case after two warmups.",
    "Includes startup and I/O. Compare only within this host. Hosted runner load varies.",
]
if "yom" in tools:
    lines.append("Yom uses Cranelift opt_level=speed, fresh enum transfers and enabled contracts; C and Rust use optimization.")
else:
    lines.append("**Peer languages only:** native Yom on Windows is pending P3.21.")
lines += ["", "| Case | " + " | ".join(tools) + " |", "|---|" + "---:|" * len(tools)]
for row in rows:
    values = []
    for tool in tools:
        stats = by_id[f"{tool}-{row}"]["statistics"]
        values.append(f"{stats['median_ns']/1e6:.2f} ({stats['spread_ns']/1e6:.2f})")
    lines.append(f"| {row} | " + " | ".join(values) + " |")
with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as summary:
    print("\n".join(lines), file=summary)
