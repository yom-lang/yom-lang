"""Deterministic tests for benchmarks/runner/run.py (P3.34).

Real-child tests use ``sys.executable`` only.  Timing values from real
children are never asserted; counts, order, exit codes, exact stdout and
failure classifications are.  Fake executors script durations so warmup
exclusion, interleaving and statistics are checked exactly.
"""

import copy
import io
import json
import os
import random
import sys
import tempfile
import unittest
from contextlib import redirect_stdout, redirect_stderr
from pathlib import Path
from types import SimpleNamespace

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))

import run as runner  # noqa: E402


def workload_dict(wid="alpha", role="workload", **overrides):
    data = {
        "id": wid,
        "tool": "python",
        "role": role,
        "argv": [sys.executable, "-c", "pass"],
        "expected_stdout": "",
        "timeout_seconds": 10,
        "warmups": 0,
        "repetitions": 1,
    }
    data.update(overrides)
    return data


def manifest_dict(workloads=None):
    if workloads is None:
        workloads = [
            workload_dict("control", role="control"),
            workload_dict("alpha"),
        ]
    return {
        "schema": 1,
        "interleaving_seed": 42,
        "cache_policy": "warm",
        "toolchain_versions": {"python": "3.11-test"},
        "workloads": workloads,
    }


def validated(workloads=None):
    return runner.validate_manifest(manifest_dict(workloads))


class FakeExecutor:
    """Scripted executor: argv is ["fake"|"fake-build", workload_id]."""

    def __init__(self, run_durations, expected, build_durations=None):
        self._run = {k: list(v) for k, v in run_durations.items()}
        self._build = {k: list(v) for k, v in (build_durations or {}).items()}
        self._expected = dict(expected)
        self.calls = []

    def __call__(self, argv, stdin_text, timeout_seconds):
        kind = "build" if argv[0] == "fake-build" else "run"
        wid = argv[1]
        self.calls.append((kind, wid))
        pool = self._build if kind == "build" else self._run
        stdout = b"" if kind == "build" else self._expected[wid].encode("utf-8")
        return runner.Execution(
            duration_ns=pool[wid].pop(0),
            exit_code=0,
            stdout=stdout,
            stderr=b"",
        )


def fake_workload(wid, role="workload", **overrides):
    data = {
        "id": wid,
        "tool": "python",
        "role": role,
        "argv": ["fake", wid],
        "expected_stdout": wid[0],
        "timeout_seconds": 5,
        "warmups": 0,
        "repetitions": 1,
    }
    data.update(overrides)
    return data


FAKE_ENV = {
    "system": "TestOS",
    "release": "1",
    "machine": "x86_64",
    "cpu": "fake-cpu",
    "host_id": "test-host",
    "python_version": "3.11",
}


def fake_manifest():
    return validated(
        [
            fake_workload("control", role="control", warmups=1, repetitions=3),
            fake_workload("alpha", warmups=2, repetitions=5),
            fake_workload(
                "beta",
                warmups=1,
                repetitions=4,
                build_argv=["fake-build", "beta"],
            ),
        ]
    )


def fake_executor():
    return FakeExecutor(
        run_durations={
            "control": [900, 11, 22, 33],
            "alpha": [800, 801, 30, 10, 20, 50, 40],
            "beta": [700, 10, 20, 30, 41],
        },
        expected={"control": "c", "alpha": "a", "beta": "b"},
        build_durations={"beta": [12345]},
    )


def make_fake_report(environment=None):
    report, code = runner.build_baseline_report(
        fake_manifest(),
        "manifest.json",
        ("rev-test", "explicit", None),
        dict(environment or FAKE_ENV),
        fake_executor(),
    )
    assert code == 0
    return report


def write_json(path, data):
    Path(path).write_text(json.dumps(data), encoding="utf-8")


def run_cli(argv):
    out, err = io.StringIO(), io.StringIO()
    with redirect_stdout(out), redirect_stderr(err):
        code = runner.main(argv)
    return code, out.getvalue(), err.getvalue()


class ManifestValidationTests(unittest.TestCase):
    def test_valid_defaults(self):
        manifest = validated()
        alpha = manifest.workloads[1]
        self.assertEqual(alpha.role, "workload")
        self.assertEqual(alpha.flags, [])
        self.assertIsNone(alpha.build_argv)
        self.assertIsNone(alpha.stdin)
        self.assertEqual(manifest.interleaving_seed, 42)
        self.assertEqual(runner.DEFAULT_MANIFEST_PATH,
                         "benchmarks/workloads/manifest.json")

    def test_rejections(self):
        def mutate(fn):
            data = manifest_dict()
            fn(data)
            return data

        cases = {
            "schema-2": mutate(lambda d: d.update(schema=2)),
            "schema-string": mutate(lambda d: d.update(schema="1")),
            "bool-seed": mutate(lambda d: d.update(interleaving_seed=True)),
            "negative-seed": mutate(lambda d: d.update(interleaving_seed=-1)),
            "empty-cache": mutate(lambda d: d.update(cache_policy=" ")),
            "unknown-top": mutate(lambda d: d.update(extra=1)),
            "missing-field": mutate(lambda d: d.pop("cache_policy")),
            "empty-tool-version": mutate(
                lambda d: d.update(toolchain_versions={"python": ""})
            ),
            "undeclared-tool": mutate(
                lambda d: d["workloads"][1].update(tool="rustc")
            ),
            "unknown-workload-field": mutate(
                lambda d: d["workloads"][1].update(shell=True)
            ),
            "duplicate-id": mutate(
                lambda d: d["workloads"][1].update(id="control")
            ),
            "bad-id": mutate(
                lambda d: d["workloads"][1].update(id="../evil")
            ),
            "id-with-space": mutate(
                lambda d: d["workloads"][1].update(id="a b")
            ),
            "id-trailing-newline": mutate(
                lambda d: d["workloads"][1].update(id="alpha\n")
            ),
            "argv-shell-string": mutate(
                lambda d: d["workloads"][1].update(argv="python -c pass")
            ),
            "argv-empty": mutate(
                lambda d: d["workloads"][1].update(argv=[])
            ),
            "argv-empty-exe": mutate(
                lambda d: d["workloads"][1].update(argv=["", "-c"])
            ),
            "argv-non-string": mutate(
                lambda d: d["workloads"][1].update(argv=[sys.executable, 3])
            ),
            "build-not-array": mutate(
                lambda d: d["workloads"][1].update(build_argv="make")
            ),
            "bad-role": mutate(
                lambda d: d["workloads"][1].update(role="startup")
            ),
            "expected-not-string": mutate(
                lambda d: d["workloads"][1].update(expected_stdout=3)
            ),
            "stdin-not-string": mutate(
                lambda d: d["workloads"][1].update(stdin=3)
            ),
            "timeout-zero": mutate(
                lambda d: d["workloads"][1].update(timeout_seconds=0)
            ),
            "timeout-nan": mutate(
                lambda d: d["workloads"][1].update(timeout_seconds=float("nan"))
            ),
            "timeout-inf": mutate(
                lambda d: d["workloads"][1].update(timeout_seconds=float("inf"))
            ),
            "timeout-bool": mutate(
                lambda d: d["workloads"][1].update(timeout_seconds=True)
            ),
            "timeout-huge-int": mutate(
                lambda d: d["workloads"][1].update(timeout_seconds=10**400)
            ),
            "timeout-over-max": mutate(
                lambda d: d["workloads"][1].update(timeout_seconds=86401)
            ),
            "stdin-lone-surrogate": mutate(
                lambda d: d["workloads"][1].update(stdin="\ud800")
            ),
            "expected-lone-surrogate": mutate(
                lambda d: d["workloads"][1].update(expected_stdout="\ud800")
            ),
            "warmups-negative": mutate(
                lambda d: d["workloads"][1].update(warmups=-1)
            ),
            "warmups-bool": mutate(
                lambda d: d["workloads"][1].update(warmups=False)
            ),
            "repetitions-zero": mutate(
                lambda d: d["workloads"][1].update(repetitions=0)
            ),
            "no-control": mutate(
                lambda d: d["workloads"][0].update(role="workload")
            ),
            "no-workload": mutate(
                lambda d: d["workloads"][1].update(role="control")
            ),
            "empty-workloads": mutate(lambda d: d.update(workloads=[])),
        }
        for name, data in cases.items():
            with self.subTest(case=name):
                with self.assertRaises(runner.ManifestError):
                    runner.validate_manifest(data)


class StatisticsTests(unittest.TestCase):
    def test_odd_even_single(self):
        self.assertEqual(
            runner.sample_statistics([30, 10, 20, 50, 40]),
            {
                "unit": "ns",
                "count": 5,
                "median_ns": 30,
                "min_ns": 10,
                "max_ns": 50,
                "spread_ns": 40,
            },
        )
        # Even median floors the mean of the two middle values: (20+30)//2.
        self.assertEqual(
            runner.sample_statistics([10, 20, 30, 41])["median_ns"], 25
        )
        self.assertEqual(runner.sample_statistics([7])["median_ns"], 7)
        self.assertEqual(runner.sample_statistics([7])["spread_ns"], 0)

    def test_empty_rejected(self):
        with self.assertRaises(runner.RunnerError):
            runner.sample_statistics([])


class ExecuteOnceTests(unittest.TestCase):
    def test_fake_clock_duration_and_exact_stdout(self):
        ticks = iter([1000, 1250])
        execution = runner.execute_once(
            [sys.executable, "-c", "import sys; sys.stdout.buffer.write(sys.stdin.buffer.read())"],
            "hello stdin",
            10,
            clock=lambda: next(ticks),
        )
        self.assertEqual(execution.duration_ns, 250)
        self.assertEqual(execution.exit_code, 0)
        self.assertEqual(execution.stdout, b"hello stdin")
        self.assertIsNone(execution.error)

    def test_backwards_clock_rejected(self):
        ticks = iter([100, 50])
        with self.assertRaises(runner.RunnerError):
            runner.execute_once(
                [sys.executable, "-c", "pass"], None, 10,
                clock=lambda: next(ticks),
            )

    def test_timeout_kills_child(self):
        execution = runner.execute_once(
            [sys.executable, "-c", "import time; time.sleep(30)"],
            None,
            0.25,
        )
        self.assertEqual(execution.error, "timeout")

    def test_missing_tool(self):
        execution = runner.execute_once(
            ["yom-p334-no-such-tool"], None, 5
        )
        self.assertEqual(execution.error, "missing_tool")
        self.assertIsNone(execution.exit_code)
        self.assertGreaterEqual(execution.duration_ns, 0)


class BaselineFakeTests(unittest.TestCase):
    def test_build_warmup_interleaving_and_statistics(self):
        executor = fake_executor()
        report, code = runner.build_baseline_report(
            fake_manifest(), "m.json", ("r", "explicit", None),
            dict(FAKE_ENV), executor,
        )
        self.assertEqual(code, 0)
        self.assertEqual(report["status"], "ok")
        self.assertEqual(report["failures"], [])

        expected_calls = [("build", "beta"), ("run", "control")]
        expected_calls += [("run", "alpha")] * 2
        expected_calls += [("run", "beta")]
        rng = random.Random(42)
        remaining = {"control": 3, "alpha": 5, "beta": 4}
        while any(remaining.values()):
            order = [i for i in ("control", "alpha", "beta") if remaining[i] > 0]
            rng.shuffle(order)
            for wid in order:
                expected_calls.append(("run", wid))
                remaining[wid] -= 1
        self.assertEqual(executor.calls, expected_calls)

        by_id = {e["id"]: e for e in report["controls"] + report["workloads"]}
        self.assertEqual(by_id["alpha"]["samples_ns"], [30, 10, 20, 50, 40])
        self.assertEqual(by_id["alpha"]["warmup_observed"], 2)
        self.assertEqual(by_id["alpha"]["statistics"]["median_ns"], 30)
        self.assertEqual(by_id["alpha"]["statistics"]["spread_ns"], 40)
        self.assertEqual(by_id["beta"]["statistics"]["median_ns"], 25)
        self.assertEqual(
            by_id["beta"]["build"],
            {"duration_ns": 12345, "exit_code": 0, "status": "ok"},
        )
        self.assertIsNone(by_id["alpha"]["build"])
        self.assertEqual(report["controls"][0]["id"], "control")
        self.assertEqual(
            [e["id"] for e in report["workloads"]], ["alpha", "beta"]
        )
        self.assertEqual(
            {m["metric"] for m in report["unavailable_metrics"]},
            {"peak_memory", "allocations", "artifact_size", "cpu_time"},
        )
        # A report built here must pass the strict summarizer validation.
        runner.validate_report(copy.deepcopy(report), source="fake")


class EnvironmentTests(unittest.TestCase):
    def test_cpu_model_from_linux_cpuinfo(self):
        with tempfile.TemporaryDirectory() as tmp:
            cpuinfo = Path(tmp) / "cpuinfo"
            cpuinfo.write_text(
                "processor\t: 0\nmodel\t: 1\nmodel name\t: Fake CPU X\nflags\t\t: fpu\n",
                encoding="utf-8",
            )
            self.assertEqual(
                runner._cpu_model(cpuinfo_path=str(cpuinfo)),
                "Fake CPU X",
            )

    def test_cpu_model_processor_fallback_and_unavailable(self):
        with tempfile.TemporaryDirectory() as tmp:
            missing = str(Path(tmp) / "no-cpuinfo-here")
            self.assertEqual(
                runner._cpu_model(
                    cpuinfo_path=missing, _processor=lambda: "ProcessorY"
                ),
                "ProcessorY",
            )
            self.assertEqual(
                runner._cpu_model(cpuinfo_path=missing, _processor=lambda: ""),
                "unavailable",
            )


class RevisionTests(unittest.TestCase):
    def test_explicit_wins_without_git(self):
        def boom(*args, **kwargs):
            raise AssertionError("git must not run")

        self.assertEqual(
            runner.resolve_revision("abc123", Path("."), _git_run=boom),
            ("abc123", "explicit", None),
        )

    def test_git_success(self):
        fake = lambda *a, **k: SimpleNamespace(  # noqa: E731
            returncode=0, stdout="deadbeef\n", stderr=""
        )
        self.assertEqual(
            runner.resolve_revision(None, Path("."), _git_run=fake),
            ("deadbeef", "git", None),
        )

    def test_git_failure_is_unavailable(self):
        fake_fail = lambda *a, **k: SimpleNamespace(  # noqa: E731
            returncode=128, stdout="", stderr="fatal"
        )
        revision, source, reason = runner.resolve_revision(
            None, Path("."), _git_run=fake_fail
        )
        self.assertEqual((revision, source), (None, "unavailable"))
        self.assertTrue(reason)

        def missing(*args, **kwargs):
            raise FileNotFoundError("git")

        revision, source, reason = runner.resolve_revision(
            None, Path("."), _git_run=missing
        )
        self.assertEqual((revision, source), (None, "unavailable"))
        self.assertIn("git unavailable", reason)


class CliRealChildTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)

    def manifest_path(self, workloads, name="manifest.json"):
        path = self.root / name
        write_json(path, manifest_dict(workloads))
        return path

    def test_verify_exact_stdin_stdout_and_continues_past_failures(self):
        path = self.manifest_path(
            [
                workload_dict("control", role="control"),
                workload_dict(
                    "echo",
                    argv=[
                        sys.executable, "-c",
                        "import sys; sys.stdout.buffer.write(sys.stdin.buffer.read()[::-1])",
                    ],
                    stdin="abc",
                    expected_stdout="cba",
                ),
                workload_dict(
                    "wrong",
                    argv=[
                        sys.executable, "-c",
                        "import sys; sys.stdout.buffer.write(b'no\\n')",
                    ],
                    expected_stdout="yes\n",
                ),
                workload_dict(
                    "boom",
                    argv=[sys.executable, "-c", "import sys; sys.exit(3)"],
                ),
            ]
        )
        code, out, _ = run_cli(["--verify", "--manifest", str(path)])
        self.assertEqual(code, 1)
        self.assertIn("ok control", out)
        self.assertIn("ok echo", out)
        self.assertIn("FAIL wrong: output_mismatch (run)", out)
        self.assertIn("FAIL boom: nonzero_exit (run)", out)

    def test_verify_timeout_and_missing_tool(self):
        path = self.manifest_path(
            [
                workload_dict("control", role="control"),
                workload_dict(
                    "sleeper",
                    argv=[sys.executable, "-c", "import time; time.sleep(30)"],
                    timeout_seconds=0.25,
                ),
                workload_dict(
                    "ghost", argv=["yom-p334-no-such-tool"]
                ),
            ]
        )
        code, out, _ = run_cli(["--verify", "--manifest", str(path)])
        self.assertEqual(code, 1)
        self.assertIn("FAIL sleeper: timeout (run)", out)
        self.assertIn("FAIL ghost: missing_tool (run)", out)

    def test_baseline_success_report_and_summarize(self):
        path = self.manifest_path(
            [
                workload_dict(
                    "control", role="control", warmups=1, repetitions=2
                ),
                workload_dict(
                    "echo",
                    argv=[
                        sys.executable, "-c",
                        "import sys; sys.stdout.buffer.write(sys.stdin.buffer.read()[::-1])",
                    ],
                    stdin="abc",
                    expected_stdout="cba",
                    warmups=1,
                    repetitions=3,
                ),
            ]
        )
        output = self.root / "nested" / "report.json"
        code, out, err = run_cli(
            [
                "--baseline", "--manifest", str(path),
                "--output", str(output), "--revision", "test-rev-1",
            ]
        )
        self.assertEqual(code, 0, err)
        self.assertIn("wrote", out)
        report = json.loads(output.read_text(encoding="utf-8"))
        self.assertEqual(report["report_schema"], 1)
        self.assertEqual(report["status"], "ok")
        self.assertEqual(report["revision"], "test-rev-1")
        self.assertEqual(report["revision_source"], "explicit")
        self.assertEqual(set(report["environment"]), set(FAKE_ENV))
        echo = report["workloads"][0]
        self.assertEqual(len(echo["samples_ns"]), 3)
        self.assertEqual(echo["warmup_observed"], 1)
        self.assertEqual(
            echo["statistics"], runner.sample_statistics(echo["samples_ns"])
        )
        self.assertTrue(
            all(isinstance(s, int) and s >= 0 for s in echo["samples_ns"])
        )

        code, out, err = run_cli(["--summarize", str(output)])
        self.assertEqual(code, 0, err)
        summary = json.loads(out)
        self.assertEqual(summary["summary_schema"], 1)
        self.assertEqual(summary["workloads"][0]["sample_count"], 3)
        self.assertEqual(summary["controls"][0]["sample_count"], 2)

    def test_baseline_wrong_answer_writes_failed_report_rejected_by_summarize(self):
        path = self.manifest_path(
            [
                workload_dict("control", role="control", repetitions=1),
                workload_dict(
                    "wrong",
                    argv=[
                        sys.executable, "-c",
                        "import sys; sys.stdout.buffer.write(b'no\\n')",
                    ],
                    expected_stdout="yes\n",
                    repetitions=2,
                ),
            ]
        )
        output = self.root / "report.json"
        code, _, err = run_cli(
            [
                "--baseline", "--manifest", str(path),
                "--output", str(output), "--revision", "test-rev-2",
            ]
        )
        self.assertEqual(code, 1)
        self.assertIn("output_mismatch", err)
        report = json.loads(output.read_text(encoding="utf-8"))
        self.assertEqual(report["status"], "failed")
        self.assertEqual(report["failures"][0]["reason"], "output_mismatch")
        self.assertEqual(report["workloads"][0]["samples_ns"], [])

        code, _, err = run_cli(["--summarize", str(output)])
        self.assertEqual(code, 2)
        self.assertIn("status", err)

    def test_baseline_build_failure_is_separate_from_runs(self):
        path = self.manifest_path(
            [
                workload_dict("control", role="control"),
                workload_dict(
                    "built",
                    argv=[
                        sys.executable, "-c",
                        "import sys; sys.stdout.buffer.write(b'ran\\n')",
                    ],
                    expected_stdout="ran\n",
                    build_argv=[
                        sys.executable, "-c", "import sys; sys.exit(3)"
                    ],
                    repetitions=2,
                ),
            ]
        )
        output = self.root / "report.json"
        code, _, err = run_cli(
            [
                "--baseline", "--manifest", str(path),
                "--output", str(output), "--revision", "test-rev-3",
            ]
        )
        self.assertEqual(code, 1)
        self.assertIn("build_failure", err)
        report = json.loads(output.read_text(encoding="utf-8"))
        entry = report["workloads"][0]
        self.assertEqual(report["failures"][0]["phase"], "build")
        self.assertEqual(entry["build"]["status"], "failed")
        self.assertEqual(entry["build"]["exit_code"], 3)
        self.assertIsInstance(entry["build"]["duration_ns"], int)
        self.assertEqual(entry["samples_ns"], [])

    def test_path_with_spaces(self):
        spaced_dir = self.root / "dir with spaces"
        spaced_dir.mkdir()
        script = spaced_dir / "hello script.py"
        script.write_text(
            "import sys; sys.stdout.buffer.write(b'spaces\\n')\n",
            encoding="utf-8",
            newline="\n",
        )
        path = self.manifest_path(
            [
                workload_dict("control", role="control"),
                workload_dict(
                    "spaced",
                    argv=[sys.executable, str(script)],
                    expected_stdout="spaces\n",
                ),
            ]
        )
        code, out, err = run_cli(["--verify", "--manifest", str(path)])
        self.assertEqual(code, 0, err)
        self.assertIn("ok spaced", out)

    def test_invalid_manifest_exit_2(self):
        path = self.root / "bad.json"
        write_json(path, {"schema": 99})
        code, _, err = run_cli(["--verify", "--manifest", str(path)])
        self.assertEqual(code, 2)
        self.assertIn("error:", err)


class SummarizeTests(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)

    def test_directory_pools_and_ignores_non_json(self):
        write_json(self.root / "b.json", make_fake_report())
        write_json(self.root / "a.json", make_fake_report())
        (self.root / "notes.txt").write_text("not json", encoding="utf-8")
        summary = runner.summarize_path(self.root)
        self.assertEqual(summary["sources"], ["a.json", "b.json"])
        self.assertEqual(summary["report_count"], 2)
        self.assertEqual(summary["revision"], "rev-test")
        self.assertEqual(summary["revision_source"], "explicit")
        self.assertIsNone(summary["revision_failure_reason"])
        alpha = summary["workloads"][0]
        self.assertEqual(alpha["id"], "alpha")
        self.assertEqual(alpha["samples_ns"],
                         [30, 10, 20, 50, 40, 30, 10, 20, 50, 40])
        self.assertEqual(alpha["per_report_median_ns"], [30, 30])
        self.assertEqual(alpha["statistics"]["median_ns"], 30)
        self.assertEqual(alpha["statistics"]["count"], 10)
        beta = summary["workloads"][1]
        self.assertEqual(beta["per_report_median_ns"], [25, 25])

    def test_empty_directory_rejected(self):
        with self.assertRaises(runner.ReportError):
            runner.summarize_path(self.root)

    def test_incomparable_reports_rejected(self):
        variants = {}

        env = dict(FAKE_ENV, host_id="other-host")
        variants["host"] = make_fake_report(environment=env)

        report = make_fake_report()
        report["toolchain_versions"] = {"python": "9.9-other"}
        variants["toolchain"] = report

        report = make_fake_report()
        report["cache_policy"] = "cold"
        variants["cache-policy"] = report

        report = make_fake_report()
        report["workloads"][0]["argv"] = ["fake", "alpha", "--other"]
        variants["workload-definition"] = report

        base = make_fake_report()
        for name, other in variants.items():
            with self.subTest(case=name):
                with self.assertRaises(runner.ReportError):
                    runner.summarize_reports([("a", base), ("b", other)])

    def _report_with_revision(self, revision, source, reason):
        report = make_fake_report()
        report["revision"] = revision
        report["revision_source"] = source
        report["revision_failure_reason"] = reason
        return report

    def test_single_unknown_revision_is_preserved(self):
        report = self._report_with_revision(
            None, "unavailable", "git unavailable: FileNotFoundError"
        )
        summary = runner.summarize_reports([("only", report)])
        self.assertIsNone(summary["revision"])
        self.assertEqual(summary["revision_source"], "unavailable")
        self.assertEqual(
            summary["revision_failure_reason"],
            "git unavailable: FileNotFoundError",
        )
        # The same report must also load and summarize through the CLI path.
        path = self.root / "unknown-rev.json"
        write_json(path, report)
        summary = runner.summarize_path(path)
        self.assertEqual(summary["revision_source"], "unavailable")

    def test_pooling_rejects_unknown_and_mismatched_revisions(self):
        explicit = self._report_with_revision("rev-test", "explicit", None)
        unknown = self._report_with_revision(
            None, "unavailable", "git unavailable: FileNotFoundError"
        )
        cases = {
            # Same unknown triple twice: still cannot pool unknowns.
            "multi-unknown": (unknown, unknown),
            "explicit-vs-unavailable": (explicit, unknown),
            "unavailable-vs-explicit": (unknown, explicit),
            # Same revision string, different discovery source.
            "explicit-vs-git": (
                explicit,
                self._report_with_revision("rev-test", "git", None),
            ),
            "differing-revision": (
                explicit,
                self._report_with_revision("other-rev", "explicit", None),
            ),
        }
        for name, (first, second) in cases.items():
            with self.subTest(case=name):
                with self.assertRaises(runner.ReportError):
                    runner.summarize_reports([("a", first), ("b", second)])

        # Identical known triple pools fine (positive control).
        same = self._report_with_revision("rev-test", "explicit", None)
        summary = runner.summarize_reports([("a", explicit), ("b", same)])
        self.assertEqual(summary["revision"], "rev-test")
        self.assertEqual(summary["revision_source"], "explicit")
        self.assertEqual(summary["report_count"], 2)

    def test_tampered_and_unsupported_reports_rejected(self):
        report = make_fake_report()
        report["workloads"][0]["statistics"]["median_ns"] += 1
        path = self.root / "tampered.json"
        write_json(path, report)
        with self.assertRaises(runner.ReportError):
            runner.load_report_file(path)

        report = make_fake_report()
        report["report_schema"] = 2
        path = self.root / "v2.json"
        write_json(path, report)
        with self.assertRaises(runner.ReportError):
            runner.load_report_file(path)

        report = make_fake_report()
        report["workloads"][0]["samples_ns"] = report["workloads"][0][
            "samples_ns"
        ][:-1]
        path = self.root / "short.json"
        write_json(path, report)
        with self.assertRaises(runner.ReportError):
            runner.load_report_file(path)

        # Build record present without a build command (alpha has none).
        report = make_fake_report()
        report["workloads"][0]["build"] = {
            "duration_ns": 5,
            "exit_code": 0,
            "status": "ok",
        }
        path = self.root / "build-without-command.json"
        write_json(path, report)
        with self.assertRaises(runner.ReportError):
            runner.load_report_file(path)

        # Build command present without a build record (beta has one).
        report = make_fake_report()
        report["workloads"][1]["build"] = None
        path = self.root / "command-without-build.json"
        write_json(path, report)
        with self.assertRaises(runner.ReportError):
            runner.load_report_file(path)

        report = make_fake_report()
        report["workloads"][0]["id"] = "alpha\n"
        path = self.root / "newline-id.json"
        write_json(path, report)
        with self.assertRaises(runner.ReportError):
            runner.load_report_file(path)

        report = make_fake_report()
        report["unavailable_metrics"][0]["reason"] = "invented reason"
        path = self.root / "bad-unavailable.json"
        write_json(path, report)
        with self.assertRaises(runner.ReportError):
            runner.load_report_file(path)

        report = make_fake_report()
        report["workloads"][0]["timeout_seconds"] = 10**400
        path = self.root / "huge-timeout.json"
        write_json(path, report)
        with self.assertRaises(runner.ReportError):
            runner.load_report_file(path)

        report = make_fake_report()
        report["workloads"][0]["stdin"] = "\ud800"
        path = self.root / "surrogate-stdin.json"
        write_json(path, report)
        with self.assertRaises(runner.ReportError):
            runner.load_report_file(path)

    def test_summarize_executes_nothing(self):
        sentinel = self.root / "was-run.txt"
        report = make_fake_report()
        code = (
            "open(%r, 'w').write('ran')" % str(sentinel)
        )
        report["workloads"][0]["argv"] = [sys.executable, "-c", code]
        path = self.root / "report.json"
        write_json(path, report)
        summary = runner.summarize_path(path)
        self.assertEqual(summary["report_count"], 1)
        self.assertFalse(sentinel.exists())


class MalformedInputTests(unittest.TestCase):
    """Loaders must convert bad bytes/JSON into exit 2, never tracebacks."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = Path(self.tmp.name)

    def test_manifest_invalid_utf8(self):
        path = self.root / "manifest.json"
        path.write_bytes(b"\xff\xfe{")
        with self.assertRaises(runner.ManifestError):
            runner.load_manifest(path)
        code, _, err = run_cli(["--verify", "--manifest", str(path)])
        self.assertEqual(code, 2)
        self.assertIn("error:", err)
        self.assertNotIn("Traceback", err)

    def test_report_invalid_utf8(self):
        path = self.root / "report.json"
        path.write_bytes(b"\xff\xfe{")
        with self.assertRaises(runner.ReportError):
            runner.load_report_file(path)
        code, _, err = run_cli(["--summarize", str(path)])
        self.assertEqual(code, 2)
        self.assertIn("error:", err)
        self.assertNotIn("Traceback", err)

    def test_manifest_huge_timeout_cli(self):
        data = manifest_dict()
        data["workloads"][1]["timeout_seconds"] = 10**400
        path = self.root / "manifest.json"
        write_json(path, data)
        with self.assertRaises(runner.ManifestError):
            runner.load_manifest(path)
        code, _, err = run_cli(["--verify", "--manifest", str(path)])
        self.assertEqual(code, 2)
        self.assertNotIn("Traceback", err)

    def test_manifest_lone_surrogate_cli(self):
        data = manifest_dict()
        data["workloads"][1]["stdin"] = "\ud800"
        path = self.root / "manifest.json"
        write_json(path, data)
        with self.assertRaises(runner.ManifestError):
            runner.load_manifest(path)
        code, _, err = run_cli(["--verify", "--manifest", str(path)])
        self.assertEqual(code, 2)
        self.assertNotIn("Traceback", err)


class CliArgumentTests(unittest.TestCase):
    def assert_usage_error(self, argv):
        with redirect_stdout(io.StringIO()), redirect_stderr(io.StringIO()):
            with self.assertRaises(SystemExit) as caught:
                runner.main(argv)
        self.assertEqual(caught.exception.code, 2)

    def test_baseline_requires_output(self):
        self.assert_usage_error(["--baseline"])

    def test_output_only_for_baseline(self):
        self.assert_usage_error(["--verify", "--output", "x.json"])

    def test_manifest_not_for_summarize(self):
        self.assert_usage_error(
            ["--summarize", "x.json", "--manifest", "other.json"]
        )

    def test_revision_only_for_baseline(self):
        self.assert_usage_error(["--verify", "--revision", "abc"])

    def test_exactly_one_mode(self):
        self.assert_usage_error(["--verify", "--self-test"])
        self.assert_usage_error([])


class SelfTestTests(unittest.TestCase):
    def test_self_test_mode(self):
        code, out, err = run_cli(["--self-test"])
        self.assertEqual(code, 0, err)
        self.assertIn("self-test: all checks passed", out)
        self.assertIn("no timing conclusions", out)


if __name__ == "__main__":
    unittest.main()
