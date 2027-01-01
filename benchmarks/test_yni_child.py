"""Direct-child collector controls for F01-04B on Linux x64 and Windows x64."""

import contextlib
import math
import os
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path
from unittest import mock

import yni_child
from yni_child import collect


_EXPECTED_KEYS = {
    "stdout",
    "stderr",
    "exit_status",
    "elapsed_process_ns",
    "process_peak_bytes",
    "process_peak_source",
    "process_peak_scope",
    "missing_reason",
}
_SENTINEL_SCRIPT = (
    "import sys; "
    "data = open('sentinel.bin', 'rb').read(); "
    "assert data == b'sentinel\\x00\\xff\\n'; "
    "sys.stdout.buffer.write(b'\\x00\\xff\\n'); "
    "sys.stderr.buffer.write(b'\\x65\\x0a'); "
    "sys.exit(int(sys.argv[1]))"
)
_WRITE_SCRIPT = (
    "import sys; sys.stdout.buffer.write(b'out\\n'); "
    "sys.stderr.buffer.write(b'err\\n')"
)
_LARGE_SCRIPT = (
    "import sys; sys.stdout.buffer.write(b'x' * 262144); "
    "sys.stderr.buffer.write(b'x' * 262144)"
)
# Touch the first byte of every 4096-byte page of the 64 MiB allocation.
_ALLOC_SCRIPT = (
    "data = bytearray(64 * 1024 * 1024); "
    "data[::4096] = b'\\x01' * 16384"
)
_SLEEP_SCRIPT = "import time; time.sleep(60)"
_TIMING_SCRIPT = "import sys; sys.stdout.buffer.write(b'timed')"
_SIGTERM_SCRIPT = "import os, signal; os.kill(os.getpid(), signal.SIGTERM)"
_PASS_SCRIPT = "pass"


class _VirtualClock:
    def __init__(self):
        self.now_ns = time.monotonic_ns()
        self.calls = 0
        self.events = []

    def __call__(self):
        self.calls += 1
        self.events.append("clock")
        return self.now_ns

    def advance(self, amount_ns):
        self.now_ns += amount_ns


class _TimingFile:
    """Delegate to a real TemporaryFile while recording collector reads."""

    def __init__(self, real, clock, events):
        self._real = real
        self._clock = clock
        self._events = events
        self._first_read_seen = False

    def fileno(self):
        return self._real.fileno()

    def seek(self, offset, whence=os.SEEK_SET):
        return self._real.seek(offset, whence)

    def read(self, size=-1):
        self._events.append("read")
        if not self._first_read_seen:
            self._first_read_seen = True
            self._clock.advance(10_000_000)
        return self._real.read(size)

    def flush(self):
        return self._real.flush()

    def close(self):
        return self._real.close()

    @property
    def closed(self):
        return self._real.closed

    def __getattr__(self, name):
        return getattr(self.__dict__["_real"], name)


class ChildCollectorTests(unittest.TestCase):
    def assert_record(
        self,
        record,
        *,
        stdout,
        stderr,
        missing_reason,
        exit_status=None,
        peak_present=True,
        nonzero_exit=False,
    ):
        self.assertEqual(set(record), _EXPECTED_KEYS)
        self.assertIs(type(record["stdout"]), bytes)
        self.assertIs(type(record["stderr"]), bytes)
        self.assertIs(type(record["exit_status"]), int)
        self.assertIs(type(record["elapsed_process_ns"]), int)
        self.assertGreater(record["elapsed_process_ns"], 0)
        if peak_present:
            self.assertIs(type(record["process_peak_bytes"]), int)
            self.assertGreater(record["process_peak_bytes"], 0)
        else:
            self.assertIsNone(record["process_peak_bytes"])
        expected_source = (
            "windows_peak_working_set"
            if sys.platform == "win32"
            else "wait4(pid).ru_maxrss_kib*1024"
        )
        self.assertEqual(record["process_peak_source"], expected_source)
        self.assertEqual(record["process_peak_scope"], "enclosing_process")
        if missing_reason is None:
            self.assertIsNone(record["missing_reason"])
        else:
            self.assertIs(type(record["missing_reason"]), str)
            self.assertEqual(record["missing_reason"], missing_reason)
        self.assertEqual(record["stdout"], stdout)
        self.assertEqual(record["stderr"], stderr)
        if exit_status is not None:
            self.assertEqual(record["exit_status"], exit_status)
        if nonzero_exit:
            self.assertNotEqual(record["exit_status"], 0)

    def test_sentinel_in_cwd_with_spaces_status_0_and_7(self):
        sentinel = b"sentinel\x00\xff\n"
        with tempfile.TemporaryDirectory() as tmp:
            cwd = Path(tmp) / "cwd with spaces"
            cwd.mkdir()
            (cwd / "sentinel.bin").write_bytes(sentinel)
            self.assertEqual((cwd / "sentinel.bin").read_bytes(), sentinel)
            for code in (0, 7):
                with self.subTest(exit_status=code):
                    record = collect(
                        [sys.executable, "-B", "-c", _SENTINEL_SCRIPT, str(code)],
                        cwd=cwd,
                        timeout_s=10,
                    )
                    self.assert_record(
                        record,
                        stdout=b"\x00\xff\n",
                        stderr=b"\x65\x0a",
                        missing_reason=None,
                        exit_status=code,
                    )

    def test_peak_instrumentation_failures_preserve_output_and_status(self):
        cases = [
            ("oserror", "raise", OSError("injected peak failure")),
            ("none", "return", None),
            ("zero", "return", 0),
            ("negative", "return", -1),
        ]
        with tempfile.TemporaryDirectory() as tmp:
            for label, mode, value in cases:
                with self.subTest(injection=label):
                    if mode == "raise":
                        patcher = mock.patch.object(
                            yni_child, "_peak_bytes", side_effect=value
                        )
                    else:
                        patcher = mock.patch.object(
                            yni_child, "_peak_bytes", return_value=value
                        )
                    with patcher:
                        record = collect(
                            [sys.executable, "-B", "-c", _WRITE_SCRIPT],
                            cwd=tmp,
                            timeout_s=10,
                        )
                    self.assert_record(
                        record,
                        stdout=b"out\n",
                        stderr=b"err\n",
                        missing_reason="unavailable_instrumentation",
                        exit_status=0,
                        peak_present=False,
                    )

    def test_large_streams_are_captured_exactly(self):
        with tempfile.TemporaryDirectory() as tmp:
            record = collect(
                [sys.executable, "-B", "-c", _LARGE_SCRIPT],
                cwd=tmp,
                timeout_s=10,
            )
            self.assert_record(
                record,
                stdout=b"x" * 262144,
                stderr=b"x" * 262144,
                missing_reason=None,
                exit_status=0,
            )

    def test_virtual_clock_brackets_spawn_and_wait_before_peak_and_reads(self):
        clock = _VirtualClock()
        events = clock.events
        spawned = []
        timing_files = []
        real_popen = subprocess.Popen

        def tracking_popen(*args, **kwargs):
            child = real_popen(*args, **kwargs)
            spawned.append(child)
            events.append("spawn")
            return child

        real_peak = yni_child._peak_bytes

        def tracking_peak(child, usage):
            result = real_peak(child, usage)
            events.append("peak")
            clock.advance(10_000_000)
            return result

        real_temporary_file = tempfile.TemporaryFile

        def tracking_temporary_file(*args, **kwargs):
            wrapper = _TimingFile(
                real_temporary_file(*args, **kwargs), clock, events
            )
            timing_files.append(wrapper)
            return wrapper

        with tempfile.TemporaryDirectory() as tmp:
            with contextlib.ExitStack() as stack:
                stack.enter_context(
                    mock.patch.object(yni_child, "_monotonic_ns", clock)
                )
                if sys.platform == "win32":
                    real_wait = subprocess.Popen.wait

                    def tracking_wait(self, timeout=None):
                        result = real_wait(self, timeout=timeout)
                        events.append("wait")
                        clock.advance(1_234_567)
                        return result

                    stack.enter_context(
                        mock.patch.object(subprocess.Popen, "wait", tracking_wait)
                    )
                stack.enter_context(
                    mock.patch.object(subprocess, "Popen", tracking_popen)
                )
                stack.enter_context(
                    mock.patch.object(
                        tempfile, "TemporaryFile", tracking_temporary_file
                    )
                )
                stack.enter_context(
                    mock.patch.object(yni_child, "_peak_bytes", tracking_peak)
                )
                if sys.platform.startswith("linux"):
                    real_wait4 = os.wait4

                    def tracking_wait4(pid, options):
                        result = real_wait4(pid, options)
                        events.append("wait")
                        clock.advance(1_234_567)
                        return result

                    stack.enter_context(mock.patch.object(os, "wait4", tracking_wait4))
                record = collect(
                    [sys.executable, "-B", "-c", _TIMING_SCRIPT],
                    cwd=tmp,
                    timeout_s=10,
                )
        self.assert_record(
            record,
            stdout=b"timed",
            stderr=b"",
            missing_reason=None,
            exit_status=0,
        )
        self.assertEqual(record["elapsed_process_ns"], 1_234_567)
        self.assertEqual(clock.calls, 2)
        self.assertEqual(
            events,
            ["clock", "spawn", "wait", "clock", "peak", "read", "read"],
        )
        self.assertEqual(len(spawned), 1)
        self.assertEqual(len(timing_files), 2)
        self.assertTrue(all(wrapper.closed for wrapper in timing_files))

    def test_allocating_child_peak_exceeds_empty_child_peak(self):
        with tempfile.TemporaryDirectory() as tmp:
            big = collect(
                [sys.executable, "-B", "-c", _ALLOC_SCRIPT],
                cwd=tmp,
                timeout_s=30,
            )
            self.assert_record(
                big,
                stdout=b"",
                stderr=b"",
                missing_reason=None,
                exit_status=0,
            )
            empty = collect(
                [sys.executable, "-B", "-c", _PASS_SCRIPT],
                cwd=tmp,
                timeout_s=10,
            )
            self.assert_record(
                empty,
                stdout=b"",
                stderr=b"",
                missing_reason=None,
                exit_status=0,
            )
            self.assertGreaterEqual(
                big["process_peak_bytes"] - empty["process_peak_bytes"],
                32 * 1024 * 1024,
            )

    def test_timeout_then_mocked_none_peak_then_fresh_success(self):
        with tempfile.TemporaryDirectory() as tmp:
            record = collect(
                [sys.executable, "-B", "-c", _SLEEP_SCRIPT],
                cwd=tmp,
                timeout_s=1,
            )
            self.assert_record(
                record,
                stdout=b"",
                stderr=b"",
                missing_reason="timeout",
                nonzero_exit=True,
            )
            with mock.patch.object(yni_child, "_peak_bytes", return_value=None):
                record = collect(
                    [sys.executable, "-B", "-c", _SLEEP_SCRIPT],
                    cwd=tmp,
                    timeout_s=1,
                )
            self.assert_record(
                record,
                stdout=b"",
                stderr=b"",
                missing_reason="timeout",
                peak_present=False,
                nonzero_exit=True,
            )
            record = collect(
                [sys.executable, "-B", "-c", _WRITE_SCRIPT],
                cwd=tmp,
                timeout_s=10,
            )
            self.assert_record(
                record,
                stdout=b"out\n",
                stderr=b"err\n",
                missing_reason=None,
                exit_status=0,
            )

    def test_linux_self_sigterm_is_killed(self):
        if not sys.platform.startswith("linux"):
            self.skipTest("self-SIGTERM control is Linux-only")
        with tempfile.TemporaryDirectory() as tmp:
            record = collect(
                [sys.executable, "-B", "-c", _SIGTERM_SCRIPT],
                cwd=tmp,
                timeout_s=10,
            )
            self.assert_record(
                record,
                stdout=b"",
                stderr=b"",
                missing_reason="killed",
                exit_status=-15,
            )

    def test_missing_absolute_executable_raises_oserror(self):
        with tempfile.TemporaryDirectory() as tmp:
            missing = str(Path(tmp) / "missing-executable-yni-child")
            with self.assertRaises(OSError):
                collect([missing], cwd=tmp, timeout_s=5)

    def test_invalid_argv_and_timeout_before_files_or_spawn(self):
        spawned = []
        files = []
        real_popen = subprocess.Popen

        def tracking_popen(*args, **kwargs):
            child = real_popen(*args, **kwargs)
            spawned.append(child)
            return child

        real_temporary_file = tempfile.TemporaryFile

        def tracking_temporary_file(*args, **kwargs):
            stream = real_temporary_file(*args, **kwargs)
            files.append(stream)
            return stream

        with tempfile.TemporaryDirectory() as tmp:
            with mock.patch.object(
                subprocess, "Popen", tracking_popen
            ), mock.patch.object(
                tempfile, "TemporaryFile", tracking_temporary_file
            ):
                for argv in ([], (), [""], [1], ["a" + chr(0) + "b"]):
                    with self.subTest(argv=repr(argv)):
                        with self.assertRaises(ValueError):
                            collect(argv, cwd=tmp, timeout_s=5)
                for timeout_s in (0, -1, math.nan, math.inf, True, "1", 86401):
                    with self.subTest(timeout_s=repr(timeout_s)):
                        with self.assertRaises(ValueError):
                            collect(
                                [sys.executable, "-B", "-c", _PASS_SCRIPT],
                                cwd=tmp,
                                timeout_s=timeout_s,
                            )
        self.assertEqual(spawned, [])
        self.assertEqual(files, [])

    def test_lifecycle_closes_files_reaps_children_and_empties_tempdir(self):
        spawned = []
        files = []
        real_popen = subprocess.Popen

        def tracking_popen(*args, **kwargs):
            child = real_popen(*args, **kwargs)
            spawned.append(child)
            return child

        real_temporary_file = tempfile.TemporaryFile

        def tracking_temporary_file(*args, **kwargs):
            stream = real_temporary_file(*args, **kwargs)
            files.append(stream)
            return stream

        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            controlled = root / "controlled-temp"
            controlled.mkdir()
            work = root / "work dir"
            work.mkdir()

            def check_lifecycle(first_file, first_child):
                for stream in files[first_file:]:
                    self.assertTrue(stream.closed)
                self.assertEqual(list(controlled.iterdir()), [])
                for child in spawned[first_child:]:
                    self.assertIs(type(child.returncode), int)
                    if sys.platform.startswith("linux"):
                        with self.assertRaises(ChildProcessError):
                            os.waitpid(child.pid, os.WNOHANG)
                    elif sys.platform == "win32":
                        self.assertIs(child._handle.closed, True)

            with mock.patch.object(
                subprocess, "Popen", tracking_popen
            ), mock.patch.object(
                tempfile, "TemporaryFile", tracking_temporary_file
            ), mock.patch.object(
                tempfile, "tempdir", str(controlled)
            ):
                record = collect(
                    [sys.executable, "-B", "-c", _WRITE_SCRIPT],
                    cwd=work,
                    timeout_s=10,
                )
                self.assert_record(
                    record,
                    stdout=b"out\n",
                    stderr=b"err\n",
                    missing_reason=None,
                    exit_status=0,
                )
                check_lifecycle(0, 0)
                file_mark = len(files)
                child_mark = len(spawned)
                record = collect(
                    [sys.executable, "-B", "-c", _SLEEP_SCRIPT],
                    cwd=str(work),
                    timeout_s=1,
                )
                self.assert_record(
                    record,
                    stdout=b"",
                    stderr=b"",
                    missing_reason="timeout",
                    nonzero_exit=True,
                )
                check_lifecycle(file_mark, child_mark)
                file_mark = len(files)
                child_mark = len(spawned)
                with self.assertRaises(OSError):
                    collect(
                        [str(work / "missing-executable")],
                        cwd=work,
                        timeout_s=5,
                    )
                self.assertEqual(len(spawned), child_mark)
                check_lifecycle(file_mark, child_mark)


if __name__ == "__main__":
    unittest.main()
