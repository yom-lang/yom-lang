"""Actions-only paired comparison. Build and fixture creation are outside timing."""
import json
import os
from pathlib import Path
import re
from statistics import median
import subprocess

HOSTS = ("baseline", "candidate")
COUNTS = (100, 1000, 10000)
TEST = Path("crates/yom-mir/tests/foreign_calls.rs")


def build(root, fixture):
    # Both checkouts compile the same legacy workload, even if the candidate
    # has additional tests requiring newer APIs. Never edit compiler sources.
    (root / TEST.with_name("paired_verifier.rs")).write_text(fixture, encoding="utf-8")
    output = subprocess.check_output([
        "cargo", "test", "--locked", "--release", "-p", "yom-mir",
        "--test", "paired_verifier", "--no-run", "--message-format=json",
    ], cwd=root, text=True)
    binaries = [msg["executable"] for msg in map(json.loads, output.splitlines())
                if msg.get("executable") and msg["target"]["name"] == "paired_verifier"]
    binary, = binaries
    return binary


def measure(binary):
    output = subprocess.check_output(
        [binary, "--exact", "verifier_scaling", "--ignored", "--nocapture"], text=True)
    rows = re.findall(r"(\d+) calls: median (\d+) ns", output)
    if [int(n) for n, _ in rows] != list(COUNTS):
        raise RuntimeError(output)
    return [int(ns) for _, ns in rows]


def main():
    base = Path("baseline") / TEST
    current = (Path("candidate") / TEST).read_text(encoding="utf-8")
    start = current.index("fn verifier_scaling()")
    end = current.index("\n}", start) + 2
    fixture = base.read_text(encoding="utf-8") + "\n#[test]\n#[ignore]\n" + current[start:end]
    binaries = {host: build(Path(host), fixture) for host in HOSTS}
    runs = []
    for index in range(10):
        order = HOSTS if index % 2 == 0 else HOSTS[::-1]
        pair = {host: measure(binaries[host]) for host in order}
        runs.append(pair)
        print(index + 1, pair)

    lines = ["### MIR verification: one block, fixed locals",
             "Median of ten runs per revision. Each run reports the median of nine samples.",
             "Ratios below 1 mean less time. No timing pass/fail threshold.", "",
             "| Calls | Baseline ms | Candidate ms | Median paired ratio |",
             "|---:|---:|---:|---:|"]
    for i, count in enumerate(COUNTS):
        before, after = ([r[host][i] for r in runs] for host in HOSTS)
        ratio = median(b / a for a, b in zip(before, after))
        lines.append(f"| {count} | {median(before)/1e6:.4f} | {median(after)/1e6:.4f} | {ratio:.3f} |")
    summary = "\n".join(lines) + "\n"
    print(summary)
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a", encoding="utf-8") as file:
        file.write(summary)
    report = {
        "baseline": os.environ["BASELINE_SHA"], "candidate": os.environ["GITHUB_SHA"],
        "os": os.environ["RUNNER_OS"], "arch": os.environ["RUNNER_ARCH"],
        "rustc": subprocess.check_output(["rustc", "-vV"], text=True),
        "calls": COUNTS, "paired_medians_ns": runs, "summary": summary,
    }
    Path("verifier.json").write_text(json.dumps(report, indent=2), encoding="utf-8")


if __name__ == "__main__":
    main()
