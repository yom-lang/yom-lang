#!/usr/bin/env python3
"""Reproduce P3.37 statistics from the accepted P3.36 per-host raw reports.

Reads only the committed raw JSON files; does not execute benchmarks or modify
samples. Verifies sample counts, warmup counts, recomputed statistics and the
shared explicit revision, then prints the derived tables used by
benchmarks/reports/performance-analysis.md.
"""

from __future__ import annotations

import json
import math
import statistics
from pathlib import Path

ROOT = Path(__file__).resolve().parent
REPORTS = [
    ("linux-x86_64", ROOT / "linux-x86_64" / "raw.json"),
    ("windows-x86_64", ROOT / "windows-x86_64" / "raw.json"),
]
TOOLS = ("yom", "c", "rust", "go", "python")
NATIVE = ("c", "rust", "go")
CASES = ("startup", "fib", "sieve", "matrix", "sort", "string", "transfer", "cleanup", "result")
WORKLOADS = CASES[1:]


def fail(message: str) -> None:
    raise SystemExit(f"analyze_baseline: {message}")


def median_int(samples: list[int]) -> int:
    ordered = sorted(samples)
    middle = len(ordered) // 2
    if len(ordered) % 2:
        return ordered[middle]
    return (ordered[middle - 1] + ordered[middle]) // 2


def load_report(path: Path) -> tuple[dict, dict[str, dict]]:
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as exc:
        fail(f"cannot read {path}: {exc}")
    if data.get("report_schema") != 1 or data.get("status") != "ok":
        fail(f"{path}: expected schema 1 and status ok")
    if data.get("failures"):
        fail(f"{path}: report has failures")
    if data.get("revision_source") != "explicit" or not data.get("revision"):
        fail(f"{path}: expected explicit revision")
    entries = data.get("controls", []) + data.get("workloads", [])
    by_id = {}
    for entry in entries:
        wid = entry["id"]
        if wid in by_id:
            fail(f"{path}: duplicate id {wid}")
        samples = entry["samples_ns"]
        repetitions = entry["repetitions"]
        if len(samples) != repetitions or entry["warmup_observed"] != entry["warmups"]:
            fail(f"{path}: sample/warmup mismatch for {wid}")
        stats = entry["statistics"]
        expected = {
            "unit": "ns",
            "count": len(samples),
            "median_ns": median_int(samples),
            "min_ns": min(samples),
            "max_ns": max(samples),
            "spread_ns": max(samples) - min(samples),
        }
        if stats != expected:
            fail(f"{path}: statistics mismatch for {wid}")
        by_id[wid] = entry
    expected_ids = {f"{tool}-{case}" for tool in TOOLS for case in CASES}
    if set(by_id) != expected_ids:
        fail(f"{path}: workload id set differs from the accepted P3.35 manifest")
    return data, by_id


def spread_pct(entry: dict) -> float:
    stats = entry["statistics"]
    return 100.0 * stats["spread_ns"] / stats["median_ns"]


def geomean(values: list[float]) -> float:
    return math.exp(sum(math.log(value) for value in values) / len(values))


def main() -> int:
    loaded = []
    revisions = set()
    for host, path in REPORTS:
        data, by_id = load_report(path)
        revisions.add(data["revision"])
        loaded.append((host, data, by_id))
    if len(revisions) != 1:
        fail(f"hosts have different revisions: {sorted(revisions)}")
    revision = next(iter(revisions))

    print(f"revision={revision}")
    print("All sample counts, warmup counts, statistics and id sets verified.")
    for host, data, by_id in loaded:
        entries = list(by_id.values())
        spreads = [spread_pct(entry) for entry in entries]
        samples = sum(len(entry["samples_ns"]) for entry in entries)
        print(f"\n## {host}")
        print(
            f"entries={len(entries)} samples={samples} "
            f"spread_gt_50pct={sum(value > 50.0 for value in spreads)}/{len(entries)} "
            f"spread_gt_100pct={sum(value > 100.0 for value in spreads)}/{len(entries)} "
            f"median_spread_pct={statistics.median(spreads):.1f}%"
        )
        print("startup_ms_median_(spread):")
        for tool in TOOLS:
            entry = by_id[f"{tool}-startup"]
            stats = entry["statistics"]
            print(
                f"  {tool}: {stats['median_ns'] / 1e6:.2f} "
                f"({stats['spread_ns'] / 1e6:.2f})"
            )
        print("workload ratios (sorted by Yom median / best native median):")
        rows = []
        for case in WORKLOADS:
            yom = by_id[f"yom-{case}"]
            yom_median = yom["statistics"]["median_ns"]
            peers = {
                tool: by_id[f"{tool}-{case}"]["statistics"]["median_ns"]
                for tool in NATIVE
            }
            best_tool = min(peers, key=peers.get)
            rows.append(
                (
                    yom_median / peers[best_tool],
                    case,
                    yom,
                    peers,
                    best_tool,
                )
            )
        rows.sort(reverse=True)
        for ratio, case, yom, peers, best_tool in rows:
            stats = yom["statistics"]
            ratios = [yom["statistics"]["median_ns"] / peers[tool] for tool in NATIVE]
            print(
                f"  {case}: yom={stats['median_ns'] / 1e6:.2f}ms "
                f"spread={spread_pct(yom):.1f}% "
                f"yom/best={ratio:.2f}x ({best_tool}) "
                f"yom/C={ratios[0]:.2f}x yom/Rust={ratios[1]:.2f}x yom/Go={ratios[2]:.2f}x"
            )
        for tool in ("c", "rust", "go"):
            ratios = [
                by_id[f"yom-{case}"]["statistics"]["median_ns"]
                / by_id[f"{tool}-{case}"]["statistics"]["median_ns"]
                for case in WORKLOADS
            ]
            print(f"geomean_yom/{tool}={geomean(ratios):.2f}x")
        ratios = [
            by_id[f"yom-{case}"]["statistics"]["median_ns"]
            / min(
                by_id[f"{tool}-{case}"]["statistics"]["median_ns"]
                for tool in NATIVE
            )
            for case in WORKLOADS
        ]
        print(f"geomean_yom/best_native={geomean(ratios):.2f}x")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
