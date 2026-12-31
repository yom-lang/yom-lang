"""Collect one direct child's elapsed time and peak memory (F01-04B)."""

from contextlib import ExitStack
import os
import selectors
import signal
import subprocess
import sys
import tempfile
import time


def _monotonic_ns():
    return time.monotonic_ns()


def _reap_if_needed(child):
    """Ensure failed setup cannot leave a running child or zombie."""
    if child.returncode is not None:
        return
    if sys.platform == "win32":
        child.kill()
        child.wait()
    else:
        try:
            os.kill(child.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        _, status, _ = os.wait4(child.pid, 0)
        child.returncode = os.waitstatus_to_exitcode(status)


def _peak_bytes(child, usage):
    """Return the enclosing child's peak bytes from a per-child source."""
    if sys.platform == "win32":
        import ctypes
        from ctypes import wintypes

        class PROCESS_MEMORY_COUNTERS(ctypes.Structure):
            _fields_ = [
                ("cb", wintypes.DWORD),
                ("PageFaultCount", wintypes.DWORD),
                ("PeakWorkingSetSize", ctypes.c_size_t),
                ("WorkingSetSize", ctypes.c_size_t),
                ("QuotaPeakPagedPoolUsage", ctypes.c_size_t),
                ("QuotaPagedPoolUsage", ctypes.c_size_t),
                ("QuotaPeakNonPagedPoolUsage", ctypes.c_size_t),
                ("QuotaNonPagedPoolUsage", ctypes.c_size_t),
                ("PagefileUsage", ctypes.c_size_t),
                ("PeakPagefileUsage", ctypes.c_size_t),
            ]

        counters = PROCESS_MEMORY_COUNTERS()
        counters.cb = ctypes.sizeof(counters)
        get_process_memory_info = ctypes.WinDLL(
            "psapi", use_last_error=True
        ).GetProcessMemoryInfo
        get_process_memory_info.argtypes = [
            wintypes.HANDLE,
            ctypes.POINTER(PROCESS_MEMORY_COUNTERS),
            wintypes.DWORD,
        ]
        get_process_memory_info.restype = wintypes.BOOL
        if not get_process_memory_info(
            int(child._handle),
            ctypes.byref(counters),
            counters.cb,
        ):
            raise OSError(ctypes.get_last_error(), "GetProcessMemoryInfo failed")
        return int(counters.PeakWorkingSetSize)
    if usage is None:
        raise OSError("missing wait4 rusage")
    return int(usage.ru_maxrss * 1024)


def collect(argv, *, cwd, timeout_s):
    """Run one trusted direct child and collect its process measurement."""
    if not isinstance(argv, list) or not argv:
        raise ValueError("argv must be a nonempty list")
    if any(not isinstance(arg, str) or "\x00" in arg for arg in argv):
        raise ValueError("argv entries must be NUL-free strings")
    if argv[0] == "":
        raise ValueError("argv executable must be nonempty")
    if not isinstance(cwd, (str, os.PathLike)):
        raise ValueError("cwd must be str or Path")
    if type(timeout_s) not in (int, float) or not 0 < timeout_s <= 86400:
        raise ValueError("timeout_s must be a number in (0, 86400]")
    timeout_ns = int(timeout_s * 1_000_000_000)

    is_windows = sys.platform == "win32"
    is_linux = sys.platform.startswith("linux")
    if not (is_windows or is_linux):
        raise OSError("unsupported platform for process collection")
    timed_out = False
    usage = None
    with ExitStack() as cleanup:
        stdout_file = tempfile.TemporaryFile()
        cleanup.callback(stdout_file.close)
        stderr_file = tempfile.TemporaryFile()
        cleanup.callback(stderr_file.close)
        t0 = _monotonic_ns()
        child = subprocess.Popen(
            argv,
            cwd=cwd,
            stdin=subprocess.DEVNULL,
            stdout=stdout_file,
            stderr=stderr_file,
            shell=False,
        )
        if is_windows:
            # CPython 3.11's subprocess.Handle owns the native handle.
            cleanup.callback(child._handle.Close)
        cleanup.callback(_reap_if_needed, child)
        deadline_ns = t0 + timeout_ns
        if is_linux:
            pidfd = os.pidfd_open(child.pid)
            cleanup.callback(os.close, pidfd)
            selector = selectors.DefaultSelector()
            cleanup.callback(selector.close)
            selector.register(pidfd, selectors.EVENT_READ)
            while True:
                remaining_ns = deadline_ns - time.monotonic_ns()
                if remaining_ns <= 0:
                    timed_out = True
                    try:
                        os.kill(child.pid, signal.SIGKILL)
                    except ProcessLookupError:
                        pass
                    break
                if selector.select(timeout=remaining_ns / 1_000_000_000):
                    break
            _pid, status, usage = os.wait4(child.pid, 0)
            t1 = _monotonic_ns()
            child.returncode = os.waitstatus_to_exitcode(status)
        else:
            remaining_ns = deadline_ns - time.monotonic_ns()
            if remaining_ns <= 0:
                timed_out = True
                child.kill()
                child.wait()
            else:
                try:
                    child.wait(timeout=remaining_ns / 1_000_000_000)
                except subprocess.TimeoutExpired:
                    timed_out = True
                    child.kill()
                    child.wait()
            t1 = _monotonic_ns()
        elapsed_process_ns = t1 - t0
        exit_status = child.returncode
        try:
            peak_raw = _peak_bytes(child, usage)
        except OSError:
            peak_raw = None
        process_peak_bytes = (
            peak_raw if type(peak_raw) is int and peak_raw > 0 else None
        )
        stdout_file.seek(0)
        stdout_bytes = stdout_file.read()
        stderr_file.seek(0)
        stderr_bytes = stderr_file.read()
        if timed_out:
            missing_reason = "timeout"
        elif is_linux and exit_status < 0:
            missing_reason = "killed"
        elif process_peak_bytes is None:
            missing_reason = "unavailable_instrumentation"
        else:
            missing_reason = None
        return {
            "stdout": stdout_bytes,
            "stderr": stderr_bytes,
            "exit_status": exit_status,
            "elapsed_process_ns": elapsed_process_ns,
            "process_peak_bytes": process_peak_bytes,
            "process_peak_source": (
                "windows_peak_working_set"
                if is_windows
                else "wait4(pid).ru_maxrss_kib*1024"
            ),
            "process_peak_scope": "enclosing_process",
            "missing_reason": missing_reason,
        }
