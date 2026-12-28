#!/usr/bin/env python3
"""External cross-language benchmark runner (P3.34).

Python 3.11+ standard library only.  This runner is an external harness:
it never uses a Yom clock, never disables a Yom check, and never runs a
command through a shell.

Timing rule (planning/benchmarks.md): one monotonic reading from
``time.perf_counter_ns()`` is taken just before launching a child and one
just after completion and output collection.  Output is validated only
after the second reading, outside the measured interval.  The interval
therefore includes process startup, work and shutdown; a minimal control
workload is measured separately and its time is never subtracted.

Modes (exactly one is required):

* ``--verify``    build (if any) then run each workload once, validate.
* ``--baseline``  build, warm up, then run measured repetitions in a
                  fixed-seed interleaved order; write a raw JSON report.
* ``--summarize`` aggregate raw report file(s); executes nothing.
* ``--self-test`` deterministic fixtures only; no performance conclusions.

Only trusted commands from a repository manifest may be run.  Argv arrays
are executed directly (``shell=False``); there is no shell expansion.
"""

from __future__ import annotations

import argparse
import json
import math
import platform
import random
import re
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass
from pathlib import Path

MANIFEST_SCHEMA = 1
REPORT_SCHEMA = 1
SUMMARY_SCHEMA = 1
DEFAULT_MANIFEST_PATH = "benchmarks/workloads/manifest.json"

# Used with fullmatch() only: a trailing newline must never validate
# (``$`` alone would match just before a final "\n").
_WORKLOAD_ID_RE = re.compile(r"[A-Za-z0-9][A-Za-z0-9._-]*")
# Shared sane bound for every per-execution timeout (manifest + report):
# finite, > 0, <= 24h.  Integers are range-checked without converting to
# float, so huge JSON integers (e.g. 10**400) reject instead of raising
# OverflowError from math.isfinite.
MAX_TIMEOUT_SECONDS = 86400
_MANIFEST_KEYS = {
    "schema",
    "interleaving_seed",
    "cache_policy",
    "toolchain_versions",
    "workloads",
}
_WORKLOAD_KEYS = {
    "id",
    "tool",
    "role",
    "flags",
    "argv",
    "build_argv",
    "stdin",
    "expected_stdout",
    "timeout_seconds",
    "warmups",
    "repetitions",
}
_WORKLOAD_REQUIRED = {
    "id",
    "tool",
    "argv",
    "expected_stdout",
    "timeout_seconds",
    "warmups",
    "repetitions",
}
_REPORT_KEYS = {
    "report_schema",
    "status",
    "manifest_schema",
    "manifest_path",
    "interleaving_seed",
    "cache_policy",
    "revision",
    "revision_source",
    "revision_failure_reason",
    "environment",
    "toolchain_versions",
    "unavailable_metrics",
    "controls",
    "workloads",
    "failures",
}
_WORKLOAD_REPORT_KEYS = {
    "id",
    "tool",
    "role",
    "flags",
    "argv",
    "build_argv",
    "stdin",
    "expected_stdout",
    "timeout_seconds",
    "warmups",
    "repetitions",
    "warmup_observed",
    "build",
    "samples_ns",
    "statistics",
    "status",
}
_ENVIRONMENT_KEYS = {
    "system",
    "release",
    "machine",
    "cpu",
    "host_id",
    "python_version",
}

# Metrics this portable stdlib runner cannot measure comparably.  They are
# reported in every raw report with a reason instead of being invented.
UNAVAILABLE_METRICS = [
    {
        "metric": "peak_memory",
        "reason": "portable stdlib runner does not measure child peak memory",
    },
    {
        "metric": "allocations",
        "reason": "portable stdlib runner does not count child allocations",
    },
    {
        "metric": "artifact_size",
        "reason": "manifest does not name a build artifact path to size",
    },
    {
        "metric": "cpu_time",
        "reason": "runner reports whole-process monotonic elapsed time only",
    },
]


class ManifestError(ValueError):
    """The manifest does not match schema version 1."""


class ReportError(ValueError):
    """A raw report is unsupported, failed, tampered with, or incomparable."""


class RunnerError(RuntimeError):
    """The monotonic clock or runner itself behaved impossibly."""


@dataclass(frozen=True)
class Workload:
    id: str
    tool: str
    role: str
    flags: list
    argv: list
    build_argv: object  # list[str] | None
    stdin: object  # str | None
    expected_stdout: str
    timeout_seconds: object  # int | float
    warmups: int
    repetitions: int


@dataclass(frozen=True)
class Manifest:
    interleaving_seed: int
    cache_policy: str
    toolchain_versions: dict
    workloads: list


@dataclass(frozen=True)
class Execution:
    """One child execution.  ``stdout`` stays bytes until validation."""

    duration_ns: int
    exit_code: object  # int | None
    stdout: bytes
    stderr: bytes
    error: object = None  # None | "timeout" | "missing_tool" | "spawn_error"
    error_detail: object = None  # str | None


# ---------------------------------------------------------------------------
# Manifest validation (schema version 1)
# ---------------------------------------------------------------------------


def _is_int(value):
    return isinstance(value, int) and not isinstance(value, bool)


def _is_valid_timeout(value):
    """Shared timeout check for manifest and report validation."""
    if isinstance(value, bool) or not isinstance(value, (int, float)):
        return False
    if isinstance(value, int):
        return 0 < value <= MAX_TIMEOUT_SECONDS
    return math.isfinite(value) and 0 < value <= MAX_TIMEOUT_SECONDS


def _contains_lone_surrogate(value):
    """True if any string (key or value, any depth) holds a lone surrogate.

    ``json.loads`` produces lone-surrogate code points for escapes like
    ``\\ud800``; such text cannot be encoded as UTF-8 for a child or a
    report, so both schemas reject it instead of crashing later.
    """
    stack = [value]
    while stack:
        item = stack.pop()
        if isinstance(item, str):
            if any(0xD800 <= ord(ch) <= 0xDFFF for ch in item):
                return True
        elif isinstance(item, list):
            stack.extend(item)
        elif isinstance(item, dict):
            stack.extend(item.keys())
            stack.extend(item.values())
    return False


def _validate_argv(value, field):
    if not isinstance(value, list) or not value:
        raise ManifestError(f"{field} must be a non-empty argv array")
    for item in value:
        if not isinstance(item, str) or "\x00" in item:
            raise ManifestError(f"{field} entries must be strings without NUL")
    if not value[0]:
        raise ManifestError(f"{field}[0] (the executable) must be non-empty")
    return list(value)


def _validate_string_list(value, field):
    if not isinstance(value, list) or any(
        not isinstance(item, str) or "\x00" in item for item in value
    ):
        raise ManifestError(f"{field} must be an array of strings without NUL")
    return list(value)


def validate_manifest(data):
    """Validate decoded JSON and return a :class:`Manifest`."""
    if not isinstance(data, dict):
        raise ManifestError("manifest must be a JSON object")
    if _contains_lone_surrogate(data):
        raise ManifestError(
            "manifest contains lone-surrogate escapes; strings must be "
            "encodable as UTF-8"
        )
    unknown = sorted(set(data) - _MANIFEST_KEYS)
    if unknown:
        raise ManifestError(f"manifest has unknown fields: {', '.join(unknown)}")
    for key in sorted(_MANIFEST_KEYS):
        if key not in data:
            raise ManifestError(f"manifest is missing required field: {key}")
    if not _is_int(data["schema"]) or data["schema"] != MANIFEST_SCHEMA:
        raise ManifestError(
            f"unsupported manifest schema: {data['schema']!r} "
            f"(this runner accepts schema {MANIFEST_SCHEMA})"
        )
    seed = data["interleaving_seed"]
    if not _is_int(seed) or seed < 0:
        raise ManifestError("interleaving_seed must be a non-negative integer")
    cache_policy = data["cache_policy"]
    if not isinstance(cache_policy, str) or not cache_policy.strip():
        raise ManifestError("cache_policy must be a non-empty string")
    toolchain_versions = data["toolchain_versions"]
    if not isinstance(toolchain_versions, dict):
        raise ManifestError("toolchain_versions must be an object")
    for name, version in toolchain_versions.items():
        if not isinstance(name, str) or not name:
            raise ManifestError("toolchain_versions keys must be non-empty strings")
        if not isinstance(version, str) or not version:
            raise ManifestError(
                f"toolchain_versions[{name!r}] must be a non-empty string"
            )

    raw_workloads = data["workloads"]
    if not isinstance(raw_workloads, list) or not raw_workloads:
        raise ManifestError("workloads must be a non-empty array")

    workloads = []
    seen_ids = set()
    for index, raw in enumerate(raw_workloads):
        where = f"workloads[{index}]"
        if not isinstance(raw, dict):
            raise ManifestError(f"{where} must be an object")
        unknown = sorted(set(raw) - _WORKLOAD_KEYS)
        if unknown:
            raise ManifestError(f"{where} has unknown fields: {', '.join(unknown)}")
        for key in sorted(_WORKLOAD_REQUIRED):
            if key not in raw:
                raise ManifestError(f"{where} is missing required field: {key}")

        wid = raw["id"]
        if not isinstance(wid, str) or not _WORKLOAD_ID_RE.fullmatch(wid):
            raise ManifestError(
                f"{where}.id must match {_WORKLOAD_ID_RE.pattern!r}"
            )
        if wid in seen_ids:
            raise ManifestError(f"duplicate workload id: {wid}")
        seen_ids.add(wid)

        tool = raw["tool"]
        if not isinstance(tool, str) or not tool:
            raise ManifestError(f"{where}.tool must be a non-empty string")
        if tool not in toolchain_versions:
            raise ManifestError(
                f"{where}.tool {tool!r} has no toolchain_versions entry; "
                "declare the exact version in the manifest"
            )

        role = raw.get("role", "workload")
        if role not in ("workload", "control"):
            raise ManifestError(f"{where}.role must be 'workload' or 'control'")

        flags = _validate_string_list(raw.get("flags", []), f"{where}.flags")
        argv = _validate_argv(raw["argv"], f"{where}.argv")
        build_argv = raw.get("build_argv")
        if build_argv is not None:
            build_argv = _validate_argv(build_argv, f"{where}.build_argv")

        stdin = raw.get("stdin")
        if stdin is not None and not isinstance(stdin, str):
            raise ManifestError(f"{where}.stdin must be a string or null")

        expected_stdout = raw["expected_stdout"]
        if not isinstance(expected_stdout, str):
            raise ManifestError(f"{where}.expected_stdout must be a string")

        timeout = raw["timeout_seconds"]
        if not _is_valid_timeout(timeout):
            raise ManifestError(
                f"{where}.timeout_seconds must be a finite number in "
                f"(0, {MAX_TIMEOUT_SECONDS}]"
            )

        warmups = raw["warmups"]
        if not _is_int(warmups) or warmups < 0:
            raise ManifestError(f"{where}.warmups must be an integer >= 0")
        repetitions = raw["repetitions"]
        if not _is_int(repetitions) or repetitions < 1:
            raise ManifestError(f"{where}.repetitions must be an integer >= 1")

        workloads.append(
            Workload(
                id=wid,
                tool=tool,
                role=role,
                flags=flags,
                argv=argv,
                build_argv=build_argv,
                stdin=stdin,
                expected_stdout=expected_stdout,
                timeout_seconds=timeout,
                warmups=warmups,
                repetitions=repetitions,
            )
        )

    if not any(w.role == "control" for w in workloads):
        raise ManifestError(
            "manifest needs at least one control workload "
            "(role='control') so process startup is measured separately"
        )
    if not any(w.role == "workload" for w in workloads):
        raise ManifestError("manifest needs at least one workload (role='workload')")
    return Manifest(
        interleaving_seed=seed,
        cache_policy=cache_policy,
        toolchain_versions=dict(toolchain_versions),
        workloads=workloads,
    )


def load_manifest(path):
    """Read and validate a manifest file.  Malformed input (including
    invalid UTF-8 bytes) raises ManifestError, never a traceback."""
    try:
        text = Path(path).read_text(encoding="utf-8")
    except OSError as exc:
        raise ManifestError(f"cannot read manifest {path}: {exc}") from exc
    except UnicodeDecodeError as exc:
        raise ManifestError(
            f"manifest {path} is not valid UTF-8: {exc}"
        ) from exc
    try:
        data = json.loads(text)
    except (json.JSONDecodeError, RecursionError) as exc:
        raise ManifestError(f"manifest {path} is not valid JSON: {exc}") from exc
    return validate_manifest(data)


# ---------------------------------------------------------------------------
# Statistics and execution
# ---------------------------------------------------------------------------


def sample_statistics(samples):
    """Integer-nanosecond median/spread for a non-empty sample list.

    The even-count median is the floor of the mean of the two middle
    values, keeping every reported timing an integer number of ns.
    """
    if not samples:
        raise RunnerError("cannot summarise an empty sample list")
    ordered = sorted(samples)
    count = len(ordered)
    middle = count // 2
    if count % 2:
        median = ordered[middle]
    else:
        median = (ordered[middle - 1] + ordered[middle]) // 2
    return {
        "unit": "ns",
        "count": count,
        "median_ns": median,
        "min_ns": ordered[0],
        "max_ns": ordered[-1],
        "spread_ns": ordered[-1] - ordered[0],
    }


def execute_once(argv, stdin_text, timeout_seconds, *, clock=time.perf_counter_ns):
    """Run one child with no shell and time the whole process.

    The clock is read once just before launch and once after completion
    and output collection.  Decoding/validating stdout happens in the
    caller, after this function returns, outside the interval.
    """
    payload = b"" if stdin_text is None else stdin_text.encode("utf-8")
    start = clock()
    try:
        proc = subprocess.Popen(
            list(argv),
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            shell=False,
        )
    except FileNotFoundError:
        return Execution(
            duration_ns=_elapsed(clock, start),
            exit_code=None,
            stdout=b"",
            stderr=b"",
            error="missing_tool",
            error_detail=f"executable not found: {argv[0]}",
        )
    except OSError as exc:
        return Execution(
            duration_ns=_elapsed(clock, start),
            exit_code=None,
            stdout=b"",
            stderr=b"",
            error="spawn_error",
            error_detail=f"{type(exc).__name__}: {exc}",
        )
    try:
        stdout, stderr = proc.communicate(input=payload, timeout=timeout_seconds)
    except subprocess.TimeoutExpired:
        proc.kill()
        stdout, stderr = proc.communicate()
        return Execution(
            duration_ns=_elapsed(clock, start),
            exit_code=proc.returncode,
            stdout=stdout or b"",
            stderr=stderr or b"",
            error="timeout",
            error_detail=f"timeout after {timeout_seconds} seconds",
        )
    return Execution(
        duration_ns=_elapsed(clock, start),
        exit_code=proc.returncode,
        stdout=stdout or b"",
        stderr=stderr or b"",
    )


def _elapsed(clock, start):
    duration = clock() - start
    if duration < 0:
        raise RunnerError("monotonic clock moved backwards")
    return int(duration)


def _execute_real(argv, stdin_text, timeout_seconds):
    return execute_once(argv, stdin_text, timeout_seconds)


def classify_execution(workload, execution, phase):
    """Return a failure dict, or None.  Runs outside the timed interval."""
    base = {"workload_id": workload.id, "phase": phase}
    if execution.error == "timeout":
        return {**base, "reason": "timeout", "detail": execution.error_detail}
    if execution.error == "missing_tool":
        return {**base, "reason": "missing_tool", "detail": execution.error_detail}
    if execution.error == "spawn_error":
        return {**base, "reason": "spawn_error", "detail": execution.error_detail}
    if execution.exit_code != 0:
        reason = "build_failure" if phase == "build" else "nonzero_exit"
        return {
            **base,
            "reason": reason,
            "detail": f"exit_code={execution.exit_code}",
        }
    if phase != "build":
        try:
            actual = execution.stdout.decode("utf-8")
        except UnicodeDecodeError:
            return {
                **base,
                "reason": "output_mismatch",
                "detail": "stdout is not valid UTF-8",
            }
        if actual != workload.expected_stdout:
            return {
                **base,
                "reason": "output_mismatch",
                "detail": "stdout does not match expected_stdout exactly",
            }
    return None


def _workload_entry(workload):
    return {
        "id": workload.id,
        "tool": workload.tool,
        "role": workload.role,
        "flags": list(workload.flags),
        "argv": list(workload.argv),
        "build_argv": (
            None if workload.build_argv is None else list(workload.build_argv)
        ),
        "stdin": workload.stdin,
        "expected_stdout": workload.expected_stdout,
        "timeout_seconds": workload.timeout_seconds,
        "warmups": workload.warmups,
        "repetitions": workload.repetitions,
        "warmup_observed": 0,
        "build": None,
        "samples_ns": [],
        "statistics": None,
        "status": "pending",
    }


def build_baseline_report(
    manifest,
    manifest_path,
    revision_info,
    environment,
    execute_fn,
):
    """Run builds, warmups and interleaved measured runs.

    Returns ``(report, exit_code)``.  Fail-fast: the first failed build,
    warmup or measured run stops execution, is recorded in the report,
    and yields exit code 1.  Warmup executions are validated but never
    enter ``samples_ns``.  Build durations are recorded separately and
    never enter ``samples_ns`` either.
    """
    entries = [_workload_entry(w) for w in manifest.workloads]
    failures = []

    def finish(status):
        report = {
            "report_schema": REPORT_SCHEMA,
            "status": status,
            "manifest_schema": MANIFEST_SCHEMA,
            "manifest_path": str(manifest_path),
            "interleaving_seed": manifest.interleaving_seed,
            "cache_policy": manifest.cache_policy,
            "revision": revision_info[0],
            "revision_source": revision_info[1],
            "revision_failure_reason": revision_info[2],
            "environment": dict(environment),
            "toolchain_versions": dict(manifest.toolchain_versions),
            "unavailable_metrics": [dict(m) for m in UNAVAILABLE_METRICS],
            "controls": [
                e for e in entries if e["role"] == "control"
            ],
            "workloads": [
                e for e in entries if e["role"] == "workload"
            ],
            "failures": failures,
        }
        return report, (0 if status == "ok" else 1)

    # Phase 1: builds, in manifest order, timed separately.
    for workload, entry in zip(manifest.workloads, entries):
        if workload.build_argv is None:
            continue
        execution = execute_fn(
            workload.build_argv, None, workload.timeout_seconds
        )
        failure = classify_execution(workload, execution, "build")
        entry["build"] = {
            "duration_ns": execution.duration_ns,
            "exit_code": execution.exit_code,
            "status": "failed" if failure else "ok",
        }
        if failure:
            entry["status"] = "failed"
            failures.append(failure)
            return finish("failed")

    # Phase 2: warmups, in manifest order, validated but excluded.
    for workload, entry in zip(manifest.workloads, entries):
        for _ in range(workload.warmups):
            entry["warmup_observed"] += 1
            execution = execute_fn(
                workload.argv, workload.stdin, workload.timeout_seconds
            )
            failure = classify_execution(workload, execution, "warmup")
            if failure:
                entry["status"] = "failed"
                failures.append(failure)
                return finish("failed")

    # Phase 3: measured runs.  One shuffle of the still-active workloads
    # per round from Random(interleaving_seed); a workload drops out when
    # its predeclared repetition count is exhausted.
    rng = random.Random(manifest.interleaving_seed)
    remaining = [w.repetitions for w in manifest.workloads]
    while any(r > 0 for r in remaining):
        order = [i for i, r in enumerate(remaining) if r > 0]
        rng.shuffle(order)
        for index in order:
            workload = manifest.workloads[index]
            entry = entries[index]
            execution = execute_fn(
                workload.argv, workload.stdin, workload.timeout_seconds
            )
            failure = classify_execution(workload, execution, "run")
            if failure:
                entry["status"] = "failed"
                failures.append(failure)
                return finish("failed")
            entry["samples_ns"].append(execution.duration_ns)
            remaining[index] -= 1

    for entry in entries:
        entry["statistics"] = sample_statistics(entry["samples_ns"])
        entry["status"] = "ok"
    return finish("ok")


def execute_verify(manifest, execute_fn):
    """Build then run each workload once; continue past failures.

    Returns a list of ``(workload, failure_or_None)`` in manifest order.
    A failed build skips that workload's run but not the others.
    """
    results = []
    for workload in manifest.workloads:
        failure = None
        if workload.build_argv is not None:
            execution = execute_fn(
                workload.build_argv, None, workload.timeout_seconds
            )
            failure = classify_execution(workload, execution, "build")
        if failure is None:
            execution = execute_fn(
                workload.argv, workload.stdin, workload.timeout_seconds
            )
            failure = classify_execution(workload, execution, "run")
        results.append((workload, failure))
    return results


# ---------------------------------------------------------------------------
# Environment and revision
# ---------------------------------------------------------------------------


def _cpu_model(*, cpuinfo_path="/proc/cpuinfo", _processor=platform.processor):
    """Best-effort actual CPU model, or the literal ``"unavailable"``.

    Linux: prefer ``model name`` over a nonnumeric ``Model`` fallback.
    Elsewhere: ``platform.processor()``.  The runner cannot identify the
    CPU reliably on every platform/VM, so it says so explicitly instead
    of masquerading the architecture (``platform.machine()``) as a model;
    operators must record the exact CPU manually in run evidence when it
    matters for a comparison.
    """
    try:
        cpuinfo = Path(cpuinfo_path).read_text(
            encoding="utf-8", errors="ignore"
        )
    except OSError:
        cpuinfo = ""
    fallback = ""
    for line in cpuinfo.splitlines():
        key, separator, value = line.partition(":")
        model = value.strip()
        if not separator or not model:
            continue
        if key.strip().lower() == "model name":
            return model
        if key.strip().lower() == "model" and not model.isdecimal():
            fallback = model
    if fallback:
        return fallback
    processor = (_processor() or "").strip()
    return processor or "unavailable"


def capture_environment():
    return {
        "system": platform.system(),
        "release": platform.release(),
        "machine": platform.machine(),
        "cpu": _cpu_model(),
        "host_id": platform.node(),
        "python_version": platform.python_version(),
    }


def resolve_revision(explicit, start_dir, *, _git_run=subprocess.run):
    """Return ``(revision, source, failure_reason)``.

    An explicit ``--revision`` wins.  Otherwise ``git rev-parse HEAD``
    is tried in ``start_dir``; any failure degrades to
    ``(None, "unavailable", reason)`` instead of aborting the baseline.
    """
    if explicit is not None:
        return (explicit, "explicit", None)
    try:
        proc = _git_run(
            ["git", "rev-parse", "HEAD"],
            cwd=str(start_dir),
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            timeout=10,
            shell=False,
        )
    except (OSError, subprocess.SubprocessError) as exc:
        return (None, "unavailable", f"git unavailable: {type(exc).__name__}")
    revision = (proc.stdout or "").strip()
    if proc.returncode == 0 and revision and "\n" not in revision:
        return (revision, "git", None)
    return (None, "unavailable", "git rev-parse HEAD failed")


# ---------------------------------------------------------------------------
# Report validation and summary (executes nothing)
# ---------------------------------------------------------------------------


def validate_report(data, source="report"):
    """Validate one raw report dict; raise ReportError if unacceptable."""
    def fail(message):
        raise ReportError(f"{source}: {message}")

    if not isinstance(data, dict):
        fail("report must be a JSON object")
    if _contains_lone_surrogate(data):
        fail("report contains lone-surrogate escapes")
    unknown = sorted(set(data) - _REPORT_KEYS)
    if unknown:
        fail(f"unknown fields: {', '.join(unknown)}")
    missing = sorted(_REPORT_KEYS - set(data))
    if missing:
        fail(f"missing fields: {', '.join(missing)}")
    if not _is_int(data["report_schema"]) or data["report_schema"] != REPORT_SCHEMA:
        fail(f"unsupported report_schema: {data['report_schema']!r}")
    if data["status"] != "ok":
        fail(f"report status is {data['status']!r}, not 'ok'; failed samples are rejected")
    if data["failures"] != []:
        fail("report records failures; failed samples are rejected")
    if not _is_int(data["manifest_schema"]) or data["manifest_schema"] != 1:
        fail("report manifest_schema must be 1")
    if not isinstance(data["manifest_path"], str) or not data["manifest_path"]:
        fail("manifest_path must be a non-empty string")
    if not _is_int(data["interleaving_seed"]) or data["interleaving_seed"] < 0:
        fail("interleaving_seed must be a non-negative integer")
    if not isinstance(data["cache_policy"], str) or not data["cache_policy"].strip():
        fail("cache_policy must be a non-empty string")

    environment = data["environment"]
    if not isinstance(environment, dict) or set(environment) != _ENVIRONMENT_KEYS:
        fail(f"environment must have exactly the fields {sorted(_ENVIRONMENT_KEYS)}")
    if any(not isinstance(v, str) for v in environment.values()):
        fail("environment values must be strings")

    toolchain_versions = data["toolchain_versions"]
    if not isinstance(toolchain_versions, dict) or any(
        not isinstance(k, str) or not k or not isinstance(v, str) or not v
        for k, v in toolchain_versions.items()
    ):
        fail("toolchain_versions must map non-empty strings to non-empty strings")

    source_kind = data["revision_source"]
    if source_kind in ("explicit", "git"):
        if not isinstance(data["revision"], str) or not data["revision"]:
            fail("revision must be a non-empty string for explicit/git sources")
        if data["revision_failure_reason"] is not None:
            fail("revision_failure_reason must be null for explicit/git sources")
    elif source_kind == "unavailable":
        if data["revision"] is not None:
            fail("revision must be null when its source is unavailable")
        if not isinstance(data["revision_failure_reason"], str) or not data[
            "revision_failure_reason"
        ]:
            fail("revision_failure_reason must be a non-empty string when unavailable")
    else:
        fail(f"unknown revision_source: {source_kind!r}")

    if data["unavailable_metrics"] != UNAVAILABLE_METRICS:
        fail(
            "unavailable_metrics must equal the schema-1 metric/reason "
            "list exactly"
        )

    seen_ids = set()
    for section, expected_role in (("controls", "control"), ("workloads", "workload")):
        entries = data[section]
        if not isinstance(entries, list) or not entries:
            fail(f"{section} must be a non-empty array")
        for entry in entries:
            _validate_report_entry(entry, section, expected_role, seen_ids, fail)
    for section in ("controls", "workloads"):
        for entry in data[section]:
            if entry["tool"] not in toolchain_versions:
                fail(
                    f"{section} entry {entry['id']} tool {entry['tool']!r} "
                    "has no toolchain_versions entry"
                )
    return data


def _validate_report_entry(entry, section, expected_role, seen_ids, fail):
    where = f"{section} entry"
    if not isinstance(entry, dict):
        fail(f"{where} must be an object")
    if set(entry) != _WORKLOAD_REPORT_KEYS:
        fail(
            f"{where} fields must be exactly {sorted(_WORKLOAD_REPORT_KEYS)}"
        )
    wid = entry["id"]
    if not isinstance(wid, str) or not _WORKLOAD_ID_RE.fullmatch(wid):
        fail(f"{where}.id is invalid")
    if wid in seen_ids:
        fail(f"duplicate workload id in reports: {wid}")
    seen_ids.add(wid)
    if entry["role"] != expected_role:
        fail(f"{where} {wid}.role must be {expected_role!r} in {section}")
    if not isinstance(entry["tool"], str) or not entry["tool"]:
        fail(f"{where} {wid}.tool must be a non-empty string")
    try:
        _validate_string_list(entry["flags"], "flags")
        _validate_argv(entry["argv"], "argv")
        if entry["build_argv"] is not None:
            _validate_argv(entry["build_argv"], "build_argv")
    except ManifestError as exc:
        fail(f"{where} {wid}: {exc}")
    if entry["stdin"] is not None and not isinstance(entry["stdin"], str):
        fail(f"{where} {wid}.stdin must be a string or null")
    if not isinstance(entry["expected_stdout"], str):
        fail(f"{where} {wid}.expected_stdout must be a string")
    timeout = entry["timeout_seconds"]
    if not _is_valid_timeout(timeout):
        fail(
            f"{where} {wid}.timeout_seconds must be a finite number in "
            f"(0, {MAX_TIMEOUT_SECONDS}]"
        )
    if not _is_int(entry["warmups"]) or entry["warmups"] < 0:
        fail(f"{where} {wid}.warmups must be an integer >= 0")
    if not _is_int(entry["warmup_observed"]) or entry["warmup_observed"] != entry["warmups"]:
        fail(f"{where} {wid}.warmup_observed must equal warmups in an ok report")
    if not _is_int(entry["repetitions"]) or entry["repetitions"] < 1:
        fail(f"{where} {wid}.repetitions must be an integer >= 1")

    build = entry["build"]
    if build is not None:
        if not isinstance(build, dict) or set(build) != {
            "duration_ns",
            "exit_code",
            "status",
        }:
            fail(f"{where} {wid}.build must have duration_ns/exit_code/status")
        if not _is_int(build["duration_ns"]) or build["duration_ns"] < 0:
            fail(f"{where} {wid}.build.duration_ns must be an integer >= 0")
        if not _is_int(build["exit_code"]) or build["exit_code"] != 0 or build["status"] != "ok":
            fail(f"{where} {wid}.build must be ok in an ok report")
    # A build record exists iff the workload declared a build command.
    if (entry["build_argv"] is None) != (build is None):
        fail(
            f"{where} {wid}.build must be present exactly when "
            "build_argv is present"
        )

    samples = entry["samples_ns"]
    if (
        not isinstance(samples, list)
        or any(not _is_int(s) or s < 0 for s in samples)
    ):
        fail(f"{where} {wid}.samples_ns must be integers >= 0 (nanoseconds)")
    if len(samples) != entry["repetitions"]:
        fail(
            f"{where} {wid} has {len(samples)} samples, "
            f"expected repetitions={entry['repetitions']}"
        )
    if entry["status"] != "ok":
        fail(f"{where} {wid}.status must be 'ok' in an ok report")
    if entry["statistics"] != sample_statistics(samples):
        fail(f"{where} {wid}.statistics do not match its raw samples_ns")


def load_report_file(path):
    """Read and validate a report file.  Malformed input (including
    invalid UTF-8 bytes) raises ReportError, never a traceback."""
    try:
        text = Path(path).read_text(encoding="utf-8")
    except OSError as exc:
        raise ReportError(f"cannot read report {path}: {exc}") from exc
    except UnicodeDecodeError as exc:
        raise ReportError(f"report {path} is not valid UTF-8: {exc}") from exc
    try:
        data = json.loads(text)
    except (json.JSONDecodeError, RecursionError) as exc:
        raise ReportError(f"report {path} is not valid JSON: {exc}") from exc
    return validate_report(data, source=str(path))


def _canonical(value):
    return json.dumps(value, sort_keys=True, separators=(",", ":"))


_WORKLOAD_DEFINITION_KEYS = [
    "tool",
    "role",
    "flags",
    "argv",
    "build_argv",
    "stdin",
    "expected_stdout",
    "timeout_seconds",
    "warmups",
    "repetitions",
]


def _revision_triple(report):
    return (
        report["revision"],
        report["revision_source"],
        report["revision_failure_reason"],
    )


def summarize_reports(sources_and_reports):
    """Aggregate validated reports.  Comparability is exact equality of
    environment, toolchain_versions, cache_policy and the revision triple
    (revision, revision_source, revision_failure_reason), plus identical
    workload definitions; anything else is rejected as incomparable.
    Multiple reports may never be pooled when the revision is unknown
    (source ``"unavailable"``), although a single such report summarizes
    fine and its preserved triple is reported verbatim."""
    if not sources_and_reports:
        raise ReportError("no reports to summarize")
    first = sources_and_reports[0][1]
    if len(sources_and_reports) > 1 and first["revision_source"] == "unavailable":
        raise ReportError(
            "cannot pool multiple reports with an unknown "
            "(unavailable) revision"
        )
    first_revision = _revision_triple(first)
    comparability_key = _canonical(
        {
            "environment": first["environment"],
            "toolchain_versions": first["toolchain_versions"],
            "cache_policy": first["cache_policy"],
        }
    )
    definitions = {}
    pooled = {}  # (role, id) -> aggregate accumulator, first-report order
    first_ids = None
    for source, report in sources_and_reports:
        key = _canonical(
            {
                "environment": report["environment"],
                "toolchain_versions": report["toolchain_versions"],
                "cache_policy": report["cache_policy"],
            }
        )
        if key != comparability_key:
            raise ReportError(
                f"{source}: incomparable report (environment, "
                "toolchain_versions or cache_policy differs)"
            )
        if _revision_triple(report) != first_revision:
            raise ReportError(
                f"{source}: incomparable report (revision, "
                "revision_source or revision_failure_reason differs)"
            )
        current_ids = set()
        for section in ("controls", "workloads"):
            for entry in report[section]:
                ident = (entry["role"], entry["id"])
                current_ids.add(ident)
                definition = _canonical(
                    {k: entry[k] for k in _WORKLOAD_DEFINITION_KEYS}
                )
                if ident in definitions and definitions[ident] != definition:
                    raise ReportError(
                        f"{source}: workload {entry['id']} definition differs "
                        "from the other reports; incomparable"
                    )
                definitions[ident] = definition
                acc = pooled.setdefault(
                    ident,
                    {
                        "id": entry["id"],
                        "tool": entry["tool"],
                        "role": entry["role"],
                        "flags": entry["flags"],
                        "argv": entry["argv"],
                        "build_argv": entry["build_argv"],
                        "samples_ns": [],
                        "per_report_median_ns": [],
                        "report_count": 0,
                    },
                )
                acc["samples_ns"].extend(entry["samples_ns"])
                acc["per_report_median_ns"].append(
                    entry["statistics"]["median_ns"]
                )
                acc["report_count"] += 1
        if first_ids is None:
            first_ids = current_ids
        elif current_ids != first_ids:
            raise ReportError(
                f"{source}: workload set differs from the other reports; "
                "incomparable"
            )
    if len(definitions) != len(pooled):
        raise ReportError("reports do not describe the same workloads")

    def aggregate(role):
        out = []
        for (entry_role, _), acc in pooled.items():
            if entry_role != role:
                continue
            item = {k: acc[k] for k in ("id", "tool", "role", "flags", "argv", "build_argv")}
            item["report_count"] = acc["report_count"]
            item["sample_count"] = len(acc["samples_ns"])
            item["samples_ns"] = list(acc["samples_ns"])
            item["per_report_median_ns"] = list(acc["per_report_median_ns"])
            item["statistics"] = sample_statistics(acc["samples_ns"])
            out.append(item)
        return out

    return {
        "summary_schema": SUMMARY_SCHEMA,
        "report_count": len(sources_and_reports),
        "sources": [source for source, _ in sources_and_reports],
        "environment": first["environment"],
        "toolchain_versions": first["toolchain_versions"],
        "cache_policy": first["cache_policy"],
        "revision": first["revision"],
        "revision_source": first["revision_source"],
        "revision_failure_reason": first["revision_failure_reason"],
        "interleaving_seeds": [r["interleaving_seed"] for _, r in sources_and_reports],
        "controls": aggregate("control"),
        "workloads": aggregate("workload"),
    }


def summarize_path(path):
    """Summarize one report file, or every ``*.json`` file (sorted by
    name, non-recursive) in a directory.  Executes nothing."""
    path = Path(path)
    if path.is_dir():
        files = sorted(
            (p for p in path.iterdir() if p.is_file() and p.suffix.lower() == ".json"),
            key=lambda p: p.name,
        )
        if not files:
            raise ReportError(f"{path}: no .json reports in directory")
        return summarize_reports([(p.name, load_report_file(p)) for p in files])
    if path.is_file():
        return summarize_reports([(str(path), load_report_file(path))])
    raise ReportError(f"{path}: not a file or directory")


# ---------------------------------------------------------------------------
# Self-test fixtures (deterministic; no timing conclusions)
# ---------------------------------------------------------------------------


class _ScriptedExecutor:
    """Fake executor for self-tests: scripted durations per workload id."""

    def __init__(self, run_durations, expected_by_id, build_durations=None):
        self._run = {k: list(v) for k, v in run_durations.items()}
        self._build = {k: list(v) for k, v in (build_durations or {}).items()}
        self._expected = dict(expected_by_id)
        self.calls = []  # (kind, workload_id) in execution order

    def __call__(self, argv, stdin_text, timeout_seconds):
        kind = "build" if argv[0] == "fake-build" else "run"
        wid = argv[1]
        self.calls.append((kind, wid))
        durations = self._build if kind == "build" else self._run
        stdout = b"" if kind == "build" else self._expected[wid].encode("utf-8")
        return Execution(
            duration_ns=durations[wid].pop(0),
            exit_code=0,
            stdout=stdout,
            stderr=b"",
        )


def _self_test_manifest(workloads, seed=7):
    return validate_manifest(
        {
            "schema": 1,
            "interleaving_seed": seed,
            "cache_policy": "self-test",
            "toolchain_versions": {"python": "self-test"},
            "workloads": workloads,
        }
    )


def _python_workload(wid, code, expected, role="workload", **extra):
    workload = {
        "id": wid,
        "tool": "python",
        "role": role,
        "argv": [sys.executable, "-c", code],
        "expected_stdout": expected,
        "timeout_seconds": 10,
        "warmups": 0,
        "repetitions": 1,
    }
    workload.update(extra)
    return workload


def _run_self_test():
    failures = []

    def check(name, condition, detail=""):
        if condition:
            print(f"ok {name}")
        else:
            failures.append(name)
            print(f"FAIL {name} {detail}".rstrip(), file=sys.stderr)

    # Byte-stable fixtures: write bytes via stdout.buffer so a Windows
    # text-mode stdout cannot translate "\n" to "\r\n" (print/write would).
    echo_code = "import sys; sys.stdout.buffer.write(sys.stdin.buffer.read()[::-1])"
    exact = _self_test_manifest(
        [
            _python_workload("control", "pass", "", role="control"),
            _python_workload(
                "echo", echo_code, "cba", stdin="abc"
            ),
        ]
    )
    with tempfile.TemporaryDirectory(prefix="yom-benchmark-selftest-") as tmp:
        results = execute_verify(exact, _execute_real)
        check(
            "exact-stdout-and-stdin",
            all(f is None for _, f in results),
            str([(w.id, f) for w, f in results]),
        )

        wrong = _self_test_manifest(
            [
                _python_workload("control", "pass", "", role="control"),
                _python_workload(
                    "wrong",
                    "import sys; sys.stdout.buffer.write(b'no\\n')",
                    "yes\n",
                ),
            ]
        )
        failure = execute_verify(wrong, _execute_real)[1][1]
        check(
            "wrong-answer",
            failure is not None and failure["reason"] == "output_mismatch",
            str(failure),
        )

        nonzero = _self_test_manifest(
            [
                _python_workload("control", "pass", "", role="control"),
                _python_workload(
                    "boomer", "import sys; sys.exit(3)", ""
                ),
            ]
        )
        failure = execute_verify(nonzero, _execute_real)[1][1]
        check(
            "nonzero-exit",
            failure is not None and failure["reason"] == "nonzero_exit",
            str(failure),
        )

        timeout = _self_test_manifest(
            [
                _python_workload("control", "pass", "", role="control"),
                _python_workload(
                    "sleeper",
                    "import time; time.sleep(30)",
                    "",
                    timeout_seconds=0.25,
                ),
            ]
        )
        failure = execute_verify(timeout, _execute_real)[1][1]
        check(
            "timeout",
            failure is not None and failure["reason"] == "timeout",
            str(failure),
        )

        missing = _self_test_manifest(
            [
                _python_workload("control", "pass", "", role="control"),
                {
                    "id": "ghost",
                    "tool": "python",
                    "argv": ["yom-p334-no-such-tool"],
                    "expected_stdout": "",
                    "timeout_seconds": 5,
                    "warmups": 0,
                    "repetitions": 1,
                },
            ]
        )
        failure = execute_verify(missing, _execute_real)[1][1]
        check(
            "missing-tool",
            failure is not None and failure["reason"] == "missing_tool",
            str(failure),
        )

        build_fail = _self_test_manifest(
            [
                _python_workload("control", "pass", "", role="control"),
                _python_workload(
                    "needs-build",
                    "import sys; sys.stdout.buffer.write(b'built\\n')",
                    "built\n",
                    build_argv=[
                        sys.executable,
                        "-c",
                        "import sys; sys.exit(3)",
                    ],
                ),
            ]
        )
        report, code = build_baseline_report(
            build_fail,
            "self-test",
            ("self-test", "explicit", None),
            capture_environment(),
            _execute_real,
        )
        entry = report["workloads"][0]
        check(
            "build-failure",
            code == 1
            and report["status"] == "failed"
            and report["failures"][0]["phase"] == "build"
            and report["failures"][0]["reason"] == "build_failure"
            and entry["build"]["status"] == "failed"
            and isinstance(entry["build"]["duration_ns"], int)
            and entry["samples_ns"] == [],
            str(report["failures"]),
        )

        spaces_dir = Path(tmp) / "dir with spaces"
        spaces_dir.mkdir()
        script = spaces_dir / "hello script.py"
        script.write_text(
            "import sys; sys.stdout.buffer.write(b'spaces\\n')\n",
            encoding="utf-8",
            newline="\n",
        )
        spaced = _self_test_manifest(
            [
                _python_workload("control", "pass", "", role="control"),
                {
                    "id": "spaced",
                    "tool": "python",
                    "argv": [sys.executable, str(script)],
                    "expected_stdout": "spaces\n",
                    "timeout_seconds": 10,
                    "warmups": 0,
                    "repetitions": 1,
                },
            ]
        )
        results = execute_verify(spaced, _execute_real)
        check(
            "path-with-spaces",
            all(f is None for _, f in results),
            str([(w.id, f) for w, f in results]),
        )

    # Fake-timer scenario: warmup exclusion, interleaving, statistics.
    fake_manifest = _self_test_manifest(
        [
            {
                "id": "control",
                "tool": "python",
                "role": "control",
                "argv": ["fake", "control"],
                "expected_stdout": "c",
                "timeout_seconds": 5,
                "warmups": 1,
                "repetitions": 3,
            },
            {
                "id": "alpha",
                "tool": "python",
                "argv": ["fake", "alpha"],
                "expected_stdout": "a",
                "timeout_seconds": 5,
                "warmups": 2,
                "repetitions": 5,
            },
            {
                "id": "beta",
                "tool": "python",
                "argv": ["fake", "beta"],
                "build_argv": ["fake-build", "beta"],
                "expected_stdout": "b",
                "timeout_seconds": 5,
                "warmups": 1,
                "repetitions": 4,
            },
        ],
        seed=42,
    )
    executor = _ScriptedExecutor(
        run_durations={
            # Warmup durations come first per workload and must be excluded.
            "control": [900, 11, 22, 33],
            "alpha": [800, 801, 30, 10, 20, 50, 40],
            "beta": [700, 10, 20, 30, 41],
        },
        expected_by_id={"control": "c", "alpha": "a", "beta": "b"},
        build_durations={"beta": [12345]},
    )
    environment = {
        "system": "SelfTestOS",
        "release": "1",
        "machine": "x86_64",
        "cpu": "fake-cpu",
        "host_id": "selftest-host",
        "python_version": "3.11",
    }
    report, code = build_baseline_report(
        fake_manifest, "self-test", ("self-test", "explicit", None),
        environment, executor,
    )
    expected_calls = [("build", "beta")]
    expected_calls += [("run", "control")] * 1
    expected_calls += [("run", "alpha")] * 2
    expected_calls += [("run", "beta")] * 1
    rng = random.Random(42)
    remaining = {"control": 3, "alpha": 5, "beta": 4}
    ids = ["control", "alpha", "beta"]
    while any(remaining.values()):
        order = [i for i in ids if remaining[i] > 0]
        rng.shuffle(order)
        for wid in order:
            expected_calls.append(("run", wid))
            remaining[wid] -= 1
    check(
        "fake-interleaving-and-warmups",
        code == 0 and executor.calls == expected_calls,
        f"calls={executor.calls} expected={expected_calls}",
    )
    by_id = {e["id"]: e for e in report["controls"] + report["workloads"]}
    check(
        "fake-statistics",
        by_id["alpha"]["samples_ns"] == [30, 10, 20, 50, 40]
        and by_id["alpha"]["statistics"]["median_ns"] == 30
        and by_id["alpha"]["statistics"]["spread_ns"] == 40
        and by_id["beta"]["statistics"]["median_ns"] == 25
        and by_id["beta"]["statistics"]["spread_ns"] == 31
        and by_id["beta"]["build"] == {
            "duration_ns": 12345,
            "exit_code": 0,
            "status": "ok",
        }
        and by_id["alpha"]["warmup_observed"] == 2,
        str({k: v["statistics"] for k, v in by_id.items()}),
    )

    # Schema rejection and incomparable-host rejection.
    try:
        validate_manifest(
            {
                "schema": 2,
                "interleaving_seed": 1,
                "cache_policy": "x",
                "toolchain_versions": {},
                "workloads": [],
            }
        )
        check("reject-unsupported-schema", False, "no error raised")
    except ManifestError:
        check("reject-unsupported-schema", True)

    other_env = dict(environment, host_id="a-different-host")
    other_report, _ = build_baseline_report(
        fake_manifest,
        "self-test",
        ("self-test", "explicit", None),
        other_env,
        _ScriptedExecutor(
            run_durations={
                "control": [900, 11, 22, 33],
                "alpha": [800, 801, 30, 10, 20, 50, 40],
                "beta": [700, 10, 20, 30, 41],
            },
            expected_by_id={"control": "c", "alpha": "a", "beta": "b"},
            build_durations={"beta": [12345]},
        ),
    )
    try:
        summarize_reports([("one", report), ("two", other_report)])
        check("reject-incomparable-hosts", False, "no error raised")
    except ReportError:
        check("reject-incomparable-hosts", True)

    summary = summarize_reports([("one", report), ("two", report)])
    alpha = summary["workloads"][0]
    check(
        "summarize-pools-samples",
        alpha["report_count"] == 2
        and alpha["samples_ns"] == [30, 10, 20, 50, 40, 30, 10, 20, 50, 40]
        and alpha["per_report_median_ns"] == [30, 30],
        str(alpha),
    )

    if failures:
        print(f"self-test: {len(failures)} check(s) failed", file=sys.stderr)
        return 1
    print("self-test: all checks passed (no timing conclusions)")
    return 0


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------


def main(argv=None):
    parser = argparse.ArgumentParser(
        prog="run.py",
        description=(
            "External benchmark runner: trusted manifest commands only, "
            "no shell, monotonic whole-process timing in integer ns."
        ),
    )
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--verify", action="store_true", help="build and run each workload once")
    mode.add_argument("--baseline", action="store_true", help="measure and write a raw JSON report")
    mode.add_argument("--summarize", metavar="PATH", help="summarize a report file or directory; executes nothing")
    mode.add_argument("--self-test", action="store_true", help="run deterministic runner fixtures only")
    parser.add_argument(
        "--manifest",
        default=DEFAULT_MANIFEST_PATH,
        help=f"manifest path (default: {DEFAULT_MANIFEST_PATH})",
    )
    parser.add_argument("--output", metavar="PATH", help="raw report path for --baseline (required)")
    parser.add_argument(
        "--revision",
        metavar="REV",
        help="revision to record verbatim (overrides git discovery)",
    )
    args = parser.parse_args(argv)

    if args.summarize is not None or args.self_test:
        if args.manifest != DEFAULT_MANIFEST_PATH:
            parser.error("--manifest is only valid with --verify/--baseline")
        if args.output is not None:
            parser.error("--output is only valid with --baseline")
        if args.revision is not None:
            parser.error("--revision is only valid with --baseline")
    if args.verify and args.output is not None:
        parser.error("--output is only valid with --baseline")
    if args.verify and args.revision is not None:
        parser.error("--revision is only valid with --baseline")
    if args.baseline and args.output is None:
        parser.error("--baseline requires --output PATH")
    if args.revision is not None and not args.revision.strip():
        parser.error("--revision must be a non-empty string")

    if args.self_test:
        return _run_self_test()

    if args.summarize is not None:
        try:
            summary = summarize_path(args.summarize)
        except ReportError as exc:
            print(f"error: {exc}", file=sys.stderr)
            return 2
        print(json.dumps(summary, indent=2, sort_keys=True))
        return 0

    try:
        manifest = load_manifest(args.manifest)
    except ManifestError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2

    try:
        if args.verify:
            results = execute_verify(manifest, _execute_real)
            failed = False
            for workload, failure in results:
                if failure is None:
                    print(f"ok {workload.id}")
                else:
                    failed = True
                    print(
                        f"FAIL {workload.id}: {failure['reason']} "
                        f"({failure['phase']})"
                    )
            return 1 if failed else 0

        manifest_dir = Path(args.manifest).parent
        revision_info = resolve_revision(
            args.revision, manifest_dir if str(manifest_dir) else Path(".")
        )
        report, code = build_baseline_report(
            manifest,
            args.manifest,
            revision_info,
            capture_environment(),
            _execute_real,
        )
        output_path = Path(args.output)
        try:
            if str(output_path.parent):
                output_path.parent.mkdir(parents=True, exist_ok=True)
            output_path.write_text(
                json.dumps(report, indent=2, sort_keys=True) + "\n",
                encoding="utf-8",
            )
        except OSError as exc:
            print(f"error: cannot write report {args.output}: {exc}", file=sys.stderr)
            return 2
        if code == 0:
            print(f"wrote {args.output}")
        else:
            for failure in report["failures"]:
                print(
                    f"FAIL {failure['workload_id']}: {failure['reason']} "
                    f"({failure['phase']})",
                    file=sys.stderr,
                )
            print(f"wrote failed report {args.output}", file=sys.stderr)
        return code
    except RunnerError as exc:
        print(f"error: {exc}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
