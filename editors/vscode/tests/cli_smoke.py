#!/usr/bin/env python3
"""CLI integration smoke checks for the P3.24 editor commands.

Usage: rbuild python3 editors/vscode/tests/cli_smoke.py target/debug/yom

Exercises the stable CLI argv the extension uses, against a copy of
examples/hello.yom under a temporary path containing spaces:

  * check --json <source>  -> schema 1, empty diagnostics
  * run <source>           -> prints Yom three times
  * build -o <output> <source> -> separate output builds and runs
  * test <source>          -> the addition test passes

Plus the Unicode fixtures: an LF and a CRLF source whose stray "@"
must be reported at the exact UTF-8 byte span, and the same source
with "@" removed must check cleanly. No shell is used anywhere.

This script needs a real built `yom` binary (argv[1]). It does not
test the editor itself; that is tests/editor_smoke.sh.
"""

import json
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
FAILURES = []
CHECKS = 0


def check(condition, label):
    global CHECKS
    CHECKS += 1
    if condition:
        print(f"PASS {label}")
    else:
        FAILURES.append(label)
        print(f"FAIL {label}")


def run_cli(binary, args):
    try:
        return subprocess.run(
            [str(binary)] + [str(arg) for arg in args],
            shell=False,
            capture_output=True,
            timeout=120,
        )
    except subprocess.TimeoutExpired as err:
        check(False, f"{args[0]} timed out after 120s ({err})")
        return None


def parse_json(proc, label):
    try:
        return json.loads(proc.stdout.decode("utf-8"))
    except (ValueError, UnicodeDecodeError) as err:
        check(False, f"{label}: stdout is valid JSON ({err})")
        return None


def main():
    if len(sys.argv) != 2:
        print("usage: cli_smoke.py <path-to-yom-binary>", file=sys.stderr)
        return 2
    binary = Path(sys.argv[1])
    if not binary.is_absolute():
        binary = Path.cwd() / binary
    if not binary.is_file():
        print(f"MISSING PREREQUISITE: no yom binary at {binary}", file=sys.stderr)
        return 2

    hello_source = ROOT / "examples" / "hello.yom"
    if not hello_source.is_file():
        print(f"MISSING PREREQUISITE: {hello_source} not found", file=sys.stderr)
        return 2

    fixtures = sorted(Path(__file__).with_name("language").glob("*.yom"))
    check(any(f.name == "snippets_completed.yom" for f in fixtures), "snippet examples present")
    for fixture in fixtures:
        proc = run_cli(binary, ["check", fixture.resolve()])
        if proc is not None:
            check(proc.returncode == 0, f"check {fixture.name}: {proc.stderr.decode('utf-8', 'replace')}")

    with tempfile.TemporaryDirectory(prefix="yom-cli-smoke-") as tmp:
        spaced = Path(tmp) / "dir with spaces"
        spaced.mkdir(parents=True)
        hello = spaced / "hello.yom"
        hello.write_bytes(hello_source.read_bytes())

        # check --json on the valid program.
        proc = run_cli(binary, ["check", "--json", hello])
        if proc is not None:
            envelope = parse_json(proc, "check hello.yom")
            check(proc.returncode == 0, "check hello.yom exits 0")
            if envelope is not None:
                check(envelope.get("schema_version") == 1,
                      "check hello.yom returns schema_version 1")
                check(envelope.get("diagnostics") == [],
                      "check hello.yom returns empty diagnostics")

        # run prints Yom three times.
        proc = run_cli(binary, ["run", hello])
        if proc is not None:
            check(proc.returncode == 0, "run hello.yom exits 0")
            check(proc.stdout.decode("utf-8", "replace") == "Yom\nYom\nYom\n",
                  "run hello.yom prints Yom three times")

        # build to a separate output path, then execute that output.
        suffix = ".exe" if sys.platform.startswith("win") else ""
        built = spaced / "build output" / f"hello{suffix}"
        proc = run_cli(binary, ["build", "-o", built, hello])
        if proc is not None:
            check(proc.returncode == 0, "build hello.yom exits 0")
            check(built.is_file(), "build produced the separate output file")
            check(built.is_file() and built.read_bytes() != hello.read_bytes(),
                  "build output is not the source file")
        if built.is_file():
            try:
                ran = subprocess.run([str(built)], shell=False, capture_output=True,
                                     timeout=30)
                check(ran.returncode == 0
                      and ran.stdout.decode("utf-8", "replace") == "Yom\nYom\nYom\n",
                      "built program prints Yom three times")
            except subprocess.TimeoutExpired:
                check(False, "built program timed out")

        # test runs the addition test successfully.
        proc = run_cli(binary, ["test", hello])
        if proc is not None:
            out = proc.stdout.decode("utf-8", "replace")
            check(proc.returncode == 0, "test hello.yom exits 0")
            check("addition" in out and "1 passed" in out,
                  "test hello.yom reports the addition test passed")

        # Unicode fixtures: stray "@" after a multi-byte string.
        bad_text = 'fn main():\n    print("\u00e9\U0001f600") @\n'
        bad = spaced / "bad.yom"
        bad.write_bytes(bad_text.encode("utf-8"))
        proc = run_cli(binary, ["check", "--json", bad])
        if proc is not None:
            envelope = parse_json(proc, "check bad.yom")
            check(proc.returncode == 1, "check bad.yom exits 1")
            spans = []
            if envelope is not None:
                for diag in envelope.get("diagnostics", []):
                    if diag.get("code") == "E1001" and diag.get("span"):
                        spans.append((diag["span"].get("start"), diag["span"].get("end")))
            check((31, 32) in spans,
                  f"bad.yom LF reports E1001 at bytes [31,32) (got {spans})")

        crlf_text = bad_text.replace("\n", "\r\n")
        crlf = spaced / "bad_crlf.yom"
        crlf.write_bytes(crlf_text.encode("utf-8"))
        expected = len(crlf_text[:crlf_text.index("@")].encode("utf-8"))
        proc = run_cli(binary, ["check", "--json", crlf])
        if proc is not None:
            envelope = parse_json(proc, "check bad_crlf.yom")
            spans = []
            if envelope is not None:
                for diag in envelope.get("diagnostics", []):
                    if diag.get("code") == "E1001" and diag.get("span"):
                        spans.append((diag["span"].get("start"), diag["span"].get("end")))
            check((expected, expected + 1) in spans,
                  f"bad_crlf.yom reports E1001 at bytes [{expected},{expected + 1}) (got {spans})")

        # Removing " @" clears the diagnostic.
        good = spaced / "good.yom"
        good.write_bytes('fn main():\n    print("\u00e9\U0001f600")\n'.encode("utf-8"))
        proc = run_cli(binary, ["check", "--json", good])
        if proc is not None:
            envelope = parse_json(proc, "check good.yom")
            check(proc.returncode == 0, "check good.yom exits 0")
            if envelope is not None:
                check(envelope.get("diagnostics") == [],
                      "check good.yom returns empty diagnostics")

    print(f"\n{CHECKS - len(FAILURES)}/{CHECKS} CLI smoke checks passed.")
    if FAILURES:
        print("Failures:")
        for failure in FAILURES:
            print(f"  - {failure}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
