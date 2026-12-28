#!/usr/bin/env python3
"""Verify the uniform suite input grammar against every built suite.

The five suites (Yom, C, Rust, Go and Python) must all accept exactly
the same byte stream (within the line-length domain noted below) and
reject everything else:

    line  := ["+"] digit+           -- value in 1..9223372036854775807
    input := line terminator line [terminator]
    terminator := LF | CRLF

The first terminator is required. The second line may instead end at
EOF. No sign other than a single leading '+', no spaces or other
non-digits, no overflow and no trailing bytes of any kind (including
an extra blank line) are allowed. Rejected input must exit nonzero
with empty stdout; accepted input must exit zero and print exactly
the expected answer line.

This script does not build anything. It expects the compiled suites
at ``target/benchmarks/{tool}-suite[.exe]`` below the repository
root and runs the Python suite as ``sys.executable -B
benchmarks/workloads/python/suite.py``, always with the repository
root as the working directory. Run it from the repository root with
Python 3.11, for example::

    python -B benchmarks/workloads/verify_inputs.py

``--without-yom`` is an explicit, temporary opt-out for peer-only
coverage where no native Yom suite exists yet (native Windows before
P3.21 provides a Yom compiler). It still checks the C, Rust, Go and
Python suites. The default remains all five tools.

Every input below keeps each line at or below Yom's 65,536-byte
``std.io.read_line`` payload limit. Longer lines are outside the
uniform domain: Yom rejects them as ``LineTooLong`` even when leading
zeros would otherwise make the token a valid positive ``int64``,
while the other suites impose no line-length limit.
"""

import argparse
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
EXE_SUFFIX = ".exe" if sys.platform.startswith("win") else ""
TIMEOUT_SECONDS = 10
TOOLS = ("yom", "c", "rust", "go", "python")

# (name, input, expected stdout). Small answers are derived directly
# from the workload definitions in README.md: with N=1 only iteration
# i=0 runs (sieve counts the 15 primes up to 48; matrix C[0] is
# 0*0 + 1*8 + 2*3 + 3*11 = 47; string length is len("0") + 8*4 = 33).
POSITIVE_CASES = [
    ("fib canonical LF", b"1\n1\n", b"1\n"),
    ("sieve canonical LF", b"2\n1\n", b"15\n"),
    ("matrix canonical LF", b"3\n1\n", b"47\n"),
    ("sort canonical LF", b"4\n1\n", b"0\n"),
    ("string canonical LF", b"5\n1\n", b"33\n"),
    ("bank canonical LF", b"6\n1\n", b"999\n"),
    ("cleanup canonical LF", b"7\n1\n", b"1\n"),
    ("result canonical LF", b"8\n1\n", b"3\n"),
    ("string LF with final LF", b"5\n2\n", b"66\n"),
    ("string no final terminator", b"5\n2", b"66\n"),
    ("string CRLF both lines", b"5\r\n2\r\n", b"66\n"),
    ("string CRLF first LF final", b"5\r\n2\n", b"66\n"),
    ("string LF first CRLF final", b"5\n2\r\n", b"66\n"),
    ("string CRLF first no final", b"5\r\n2", b"66\n"),
    ("string plus signs LF", b"+5\n+2\n", b"66\n"),
    ("string plus signs CRLF no final", b"+5\r\n+2", b"66\n"),
    ("string leading zeros", b"005\n0002\n", b"66\n"),
    ("string plus and leading zeros", b"+005\n+0002\n", b"66\n"),
    ("string long leading zeros", b"5\n" + b"0" * 100 + b"2\n", b"66\n"),
    # Exactly Yom's 65,536-byte line payload limit (65,535 zeros + "2").
    ("string max-length leading zeros", b"5\n" + b"0" * 65535 + b"2\n", b"66\n"),
]

# (name, input). Every entry must exit nonzero with empty stdout.
NEGATIVE_CASES = [
    # Empty input and missing lines or separators.
    ("empty input", b""),
    ("lone LF", b"\n"),
    ("lone CRLF", b"\r\n"),
    ("lone CR at EOF", b"\r"),
    ("workload only LF", b"1\n"),
    ("workload only EOF", b"1"),
    ("one line only", b"12\n"),
    ("empty first line LF", b"\n2\n"),
    ("empty first line CRLF", b"\r\n2\n"),
    ("empty second line LF", b"1\n\n"),
    ("empty second line CRLF", b"1\n\r\n"),
    ("space separator", b"1 2\n"),
    ("comma separator", b"1,2\n"),
    ("tab separator", b"1\t2\n"),
    # Extra lines and trailing bytes after the second line.
    ("extra blank LF line", b"1\n2\n\n"),
    ("extra blank CRLF line", b"1\n2\n\r\n"),
    ("extra third line LF", b"1\n2\n3\n"),
    ("extra third line no LF", b"1\n2\n3"),
    ("extra third line CRLF", b"1\n2\n3\r\n"),
    ("trailing space after final LF", b"1\n2\n "),
    ("trailing byte after final LF", b"1\n2\nx"),
    ("trailing CR after final LF", b"1\n2\n\r"),
    # CR is only valid immediately before an LF terminator.
    ("lone CR separator", b"1\r2\n"),
    ("bare CR at EOF final line", b"1\n2\r"),
    ("bare CR at EOF after CRLF first", b"1\r\n2\r"),
    ("CR before non-LF final line", b"1\n2\rX\n"),
    ("double CR before LF first", b"1\r\r\n2\n"),
    ("double CR before LF final", b"1\n2\r\r\n"),
    # Signs other than one leading '+', and zero values.
    ("negative workload", b"-1\n2\n"),
    ("negative N", b"1\n-2\n"),
    ("minus zero N", b"1\n-0\n"),
    ("int64 min workload", b"-9223372036854775808\n1\n"),
    ("double plus workload", b"++1\n2\n"),
    ("double plus N", b"1\n++2\n"),
    ("plus minus workload", b"+-1\n2\n"),
    ("plus alone workload", b"+\n2\n"),
    ("plus alone N", b"1\n+\n"),
    ("minus alone workload", b"-\n2\n"),
    ("zero workload", b"0\n2\n"),
    ("zero workload leading zeros", b"00\n2\n"),
    ("plus zero workload", b"+0\n2\n"),
    ("zero N", b"1\n0\n"),
    ("plus zero N", b"1\n+0\n"),
    ("zero N leading zeros", b"1\n000\n"),
    # Parseable positive tokens that are not workload IDs 1..8.
    ("unsupported workload 9", b"9\n1\n"),
    ("unsupported workload plus 9", b"+9\n1\n"),
    ("unsupported workload 10", b"10\n1\n"),
    ("unsupported workload 999", b"999\n1\n"),
    ("unsupported workload int64 max", b"9223372036854775807\n1\n"),
    # Non-digits, spaces and embedded separators.
    ("nondigit workload", b"x\n2\n"),
    ("nondigit N", b"1\nx\n"),
    ("trailing letter workload", b"1a\n2\n"),
    ("trailing letter N", b"1\n2a\n"),
    ("leading space workload", b" 1\n2\n"),
    ("trailing space first line", b"1 \n2\n"),
    ("leading space N", b"1\n 2\n"),
    ("trailing space second line", b"1\n2 \n"),
    ("trailing tab second line", b"1\n2\t\n"),
    ("decimal point workload", b"1.0\n2\n"),
    ("hex prefix workload", b"0x1\n2\n"),
    ("underscore workload", b"1_0\n2\n"),
    ("embedded NUL workload", b"1\x00\n2\n"),
    ("non-ASCII byte workload", b"\xff\n2\n"),
    ("non-ASCII byte N", b"1\n\xff\n"),
    # Decimal tokens outside the signed 64-bit range.
    ("overflow workload", b"9223372036854775808\n1\n"),
    ("overflow N", b"1\n9223372036854775808\n"),
    ("plus overflow workload", b"+9223372036854775808\n1\n"),
    ("large overflow workload", b"99999999999999999999999999\n1\n"),
    ("large overflow N", b"1\n99999999999999999999999999\n"),
    ("overflow then nondigit workload", b"99999999999999999999999999x\n1\n"),
]


def suite_path(tool: str) -> Path:
    if tool == "python":
        return ROOT / "benchmarks" / "workloads" / "python" / "suite.py"
    return ROOT / "target" / "benchmarks" / f"{tool}-suite{EXE_SUFFIX}"


def suite_argv(tool: str) -> list[str]:
    if tool == "python":
        # sys.executable keeps this portable: `python3` is not
        # reliably on PATH on native Windows. -B mirrors the runner.
        return [sys.executable, "-B", "benchmarks/workloads/python/suite.py"]
    return [str(Path("target") / "benchmarks" / f"{tool}-suite{EXE_SUFFIX}")]


def _brief(data: bytes | None) -> str:
    if data is None:
        return "<none>"
    text = data[:200].decode("utf-8", "replace")
    return repr(text) + (f" (+{len(data) - 200} more bytes)" if len(data) > 200 else "")


def _failure(tool: str, kind: str, name: str, data: bytes, detail: str) -> str:
    return f"{tool} {kind} {name!r} input={data!r}: {detail}"


def run_case(
    tool: str,
    argv: list[str],
    kind: str,
    name: str,
    data: bytes,
    expected: bytes | None,
) -> str | None:
    try:
        result = subprocess.run(
            argv,
            input=data,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            cwd=ROOT,
            timeout=TIMEOUT_SECONDS,
            check=False,
        )
    except subprocess.TimeoutExpired as exc:
        return _failure(
            tool, kind, name, data,
            f"timed out after {TIMEOUT_SECONDS}s stdout={_brief(exc.stdout)}",
        )
    except OSError as exc:
        return _failure(tool, kind, name, data, f"could not run suite: {exc}")
    if expected is None:
        if result.returncode == 0 or result.stdout != b"":
            return _failure(
                tool, kind, name, data,
                f"expected nonzero exit and empty stdout, got exit="
                f"{result.returncode} stdout={_brief(result.stdout)} "
                f"stderr={_brief(result.stderr)}",
            )
    elif result.returncode != 0 or result.stdout != expected:
        return _failure(
            tool, kind, name, data,
            f"expected exit 0 stdout={expected!r}, got exit="
            f"{result.returncode} stdout={_brief(result.stdout)} "
            f"stderr={_brief(result.stderr)}",
        )
    return None


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument(
        "--without-yom",
        action="store_true",
        help="skip the Yom suite; explicit temporary peer-only coverage "
        "for hosts with no native Yom suite yet (native Windows "
        "before P3.21). The C, Rust, Go and Python suites still run.",
    )
    args = parser.parse_args()

    tools = [tool for tool in TOOLS if not (args.without_yom and tool == "yom")]
    failures: list[str] = []
    runnable: list[str] = []
    for tool in tools:
        path = suite_path(tool)
        if path.is_file():
            runnable.append(tool)
        else:
            shown = path.relative_to(ROOT)
            failures.append(
                f"{tool}: built suite missing at {shown}; "
                "build the suites into target/benchmarks first"
            )

    for tool in runnable:
        argv = suite_argv(tool)
        for name, data in NEGATIVE_CASES:
            failure = run_case(tool, argv, "negative", name, data, None)
            if failure is not None:
                failures.append(failure)
        for name, data, expected in POSITIVE_CASES:
            failure = run_case(tool, argv, "positive", name, data, expected)
            if failure is not None:
                failures.append(failure)

    if failures:
        for failure in failures:
            print(f"FAIL {failure}", file=sys.stderr)
        print(
            f"verify_inputs: {len(failures)} failure(s) across "
            f"{len(runnable)} runnable tool(s)",
            file=sys.stderr,
        )
        return 1
    print(
        f"verify_inputs: all {len(runnable)} tool(s) passed "
        f"({len(POSITIVE_CASES)} positive and {len(NEGATIVE_CASES)} "
        "negative cases each)"
    )
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
