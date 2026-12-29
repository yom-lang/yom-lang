#!/usr/bin/env python3
"""Clean-install smoke test for a staged Yom release archive.

The script runs outside the source checkout, extracts the archive into a fresh
temporary directory below ``--work-dir``, puts the extracted ``bin`` directory
on ``PATH``, and exercises the installed ``yom`` executable only: ``new``,
``check``, ``test``, ``run``, ``build``, direct execution, the seven Core
examples, scripted interactive input (CRLF, EOF, invalid integers, recoverable
errors, overflow), the bundled standard-library catalog, the multi-file
Restock application (arguments, local imports, environment lookup and JSON
settings persistence) and generated project guidance. It never invokes Cargo
or uses checkout examples.
"""

from __future__ import annotations

import argparse
import os
import re
import shutil
import subprocess
import sqlite3
import sys
import tarfile
import tempfile
import zipfile
from pathlib import Path, PurePosixPath
from typing import NoReturn

VERSION_RE = re.compile(r"^[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?$")
CORE_PROGRAMS = (
    "calculator",
    "bank_account",
    "student_grades",
    "inventory_tracker",
    "shopping_cart",
    "sorting_searching",
    "loan_repayment",
)
CORE_EXPECTED = {
    "calculator": (
        "20 + 6\n26\n20 - 6\n14\n20 * 6\n120\n20 / 6\n3\n20 % 6\n2\n"
        "20 / 0\nError: division by zero\nOperation code: 9\n"
        "Error: unknown operation\n"
    ),
    "bank_account": (
        "Amina\nStarting balance (cents): 12500\n"
        "Balance after deposit (cents): 15000\nWithdrew 4000 cents:\ntrue\n"
        "Balance after withdrawal (cents): 11000\nWithdrew 20000 cents:\n"
        "false\nBalance after failed withdrawal (cents): 11000\n"
    ),
    "student_grades": (
        "Amina\n91\nA\nBen\n82\nB\nChidi\n73\nC\nDana\n64\nD\nEli\n55\nF\n"
        "Total score: 365\nAverage score: 73\nHighest score: 91\n"
        "Lowest score: 55\nInvalid score: 105\nError: score out of range\n"
    ),
    "inventory_tracker": (
        "Sold 2 notebooks:\ntrue\nSold 5 mugs:\nfalse\n"
        "Error: insufficient stock\nInventory:\nNotebook\n10\n350\nPen\n50\n"
        "125\nBackpack\n10\n4999\nMug\n0\n899\nTotal units: 70\n"
        "Total value (cents): 59740\nLow stock (5 or fewer):\nMug\n0\n"
    ),
    "shopping_cart": (
        "Shopping cart:\nBread\n2\n250\n500\nMilk\n1\n199\n199\nEggs\n1\n549\n"
        "549\nSubtotal (cents): 1248\nRequested discount (cents): 5000\n"
        "Error: discount exceeds subtotal\nDiscount (cents): 200\n"
        "Tax (cents): 83\nTotal (cents): 1131\n"
    ),
    "sorting_searching": (
        "Original: 42\n17\n88\n5\n23\nSorted: 5\n17\n23\n42\n88\n"
        "Search 23:\nFound at index: 2\nSearch 99:\nNot found\n"
    ),
    "loan_repayment": (
        "Principal (cents): 1200000\nAnnual rate (basis points): 850\n"
        "Term (months): 12\nMonthly interest (cents): 8500\n"
        "Total interest (cents): 102000\nTotal repayment (cents): 1302000\n"
        "Monthly payment (cents): 108500\nInvalid term (months): 0\n"
        "Error: term must be positive\n"
    ),
}
INTERACTIVE_CASES = {
    "student_grades": [
        (b"+90\r\n", b"Score:\nA\n"),
        (b"101\n", b"Score:\nout of range\n"),
        (b"-1\n", b"Score:\nout of range\n"),
        (b"\n", b"Score:\ninvalid integer\n"),
        (b"", b"Score:\nend of input\n"),
        (b"9223372036854775808\n", b"Score:\ninteger overflow\n"),
    ],
    "calculator": [
        (b"12\n3\n", b"Dividend:\nDivisor:\n4\n"),
        (b"12\n0\n", b"Dividend:\nDivisor:\ndivision by zero\n"),
        (b"-9223372036854775808\n-1\n", b"Dividend:\nDivisor:\ninteger overflow\n"),
        (b"x\n", b"Dividend:\ninvalid integer\n"),
        (b"12\n", b"Dividend:\nDivisor:\nend of input\n"),
        (b"", b"Dividend:\nend of input\n"),
    ],
}
LIBRARY_SMOKE_SOURCE = """import std.convert
import std.testing
import std.io
import std.string
import std.math

fn score() -> Result[int, InputError]:
    let text = io.read_line()?
    let value = convert.parse_int(string.trim(text))?
    return Result.Ok(math.clamp(value, 0, 100))

fn main():
    match score():
        case Result.Ok(value):
            print(string.concat("score:", to_string(value)))
        case Result.Err(error):
            print("error")

test "bounds":
    testing.assert_eq_int(math.min(1, 2), 1)
    testing.assert_ne_int(math.max(1, 2), 1)
    testing.assert_eq_int(string.byte_len("\\u00e9"), 2)
    assert string.is_empty("")
""".replace("\\u00e9", "\u00e9")


def fail(message: str) -> NoReturn:
    raise SystemExit(f"smoke_install.py: {message}")


def check_member_name(name: str) -> None:
    path = PurePosixPath(name)
    if path.is_absolute() or ".." in path.parts:
        fail(f"unsafe archive member: {name!r}")


def extract_archive(archive: Path, destination: Path) -> None:
    destination.mkdir(parents=True, exist_ok=True)
    if archive.name.endswith(".tar.gz"):
        with tarfile.open(archive, "r:gz") as handle:
            for member in handle.getmembers():
                check_member_name(member.name)
                if not (member.isfile() or member.isdir()):
                    fail(f"unsupported tar member type: {member.name!r}")
            try:
                handle.extractall(destination, filter="data")
            except TypeError:
                handle.extractall(destination)
    elif archive.name.endswith(".zip"):
        with zipfile.ZipFile(archive) as handle:
            for info in handle.infolist():
                check_member_name(info.filename)
                file_type = (info.external_attr >> 16) & 0o170000
                if file_type == 0o120000:
                    fail(f"symlink member is not allowed: {info.filename!r}")
            handle.extractall(destination)
    else:
        fail(f"unsupported archive suffix: {archive.name}")


def run(
    command: list[str],
    *,
    cwd: Path,
    env: dict[str, str],
    input_bytes: bytes | None = None,
    expected: bytes | None = None,
    label: str = "",
    timeout: int = 120,
) -> subprocess.CompletedProcess[bytes]:
    result = subprocess.run(
        command,
        cwd=cwd,
        env=env,
        input=input_bytes,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=timeout,
    )
    if result.returncode != 0:
        fail(
            f"{label or command}: exit {result.returncode}\n"
            f"stdout={result.stdout!r}\nstderr={result.stderr!r}"
        )
    if result.stderr:
        fail(f"{label or command}: unexpected stderr {result.stderr!r}")
    if expected is not None and result.stdout != expected:
        fail(f"{label or command}: stdout {result.stdout!r} != {expected!r}")
    return result


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", required=True, type=Path)
    parser.add_argument("--expected-version", required=True)
    parser.add_argument("--work-dir", required=True, type=Path)
    args = parser.parse_args(argv)
    if not VERSION_RE.fullmatch(args.expected_version):
        fail(f"invalid expected version: {args.expected_version!r}")
    repo_root = Path(__file__).resolve().parents[2]
    work_root = args.work_dir.resolve()
    if work_root == repo_root or repo_root in work_root.parents:
        fail("--work-dir must be outside the source checkout")
    archive = args.archive.resolve()
    if not archive.is_file():
        fail(f"missing archive: {archive}")
    platform = "windows-x86_64" if sys.platform == "win32" else "linux-x86_64"
    suffix = ".zip" if sys.platform == "win32" else ".tar.gz"
    expected_archive = f"yom-v{args.expected_version}-{platform}{suffix}"
    if archive.name != expected_archive:
        fail(f"archive name {archive.name!r} does not match expected {expected_archive!r}")
    work_root.mkdir(parents=True, exist_ok=True)
    extract_dir = Path(tempfile.mkdtemp(prefix="extract-", dir=work_root))
    extract_archive(archive, extract_dir)
    roots = [entry for entry in extract_dir.iterdir() if entry.is_dir()]
    if len(roots) != 1:
        fail(f"archive must contain one top-level directory, found {[p.name for p in roots]}")
    package_root = roots[0]
    stem = expected_archive[: -len(suffix)]
    if package_root.name != stem:
        fail(f"top-level directory {package_root.name!r} != {stem!r}")
    binary_name = "yom.exe" if sys.platform == "win32" else "yom"
    yom_bin = package_root / "bin" / binary_name
    if not yom_bin.is_file():
        fail(f"missing installed binary: {yom_bin}")
    docs_dir = package_root / "docs"
    if not (docs_dir / "AI_AGENTS.md").is_file():
        fail("installed docs are missing AI_AGENTS.md")
    for required in (
        "AGENTS.md",
        "README.md",
        "GETTING_STARTED.md",
        "RELEASE_NOTES.md",
        "VERSION",
        "examples/hello.yom",
        "examples/restock/main.yom",
        "examples/restock/stock/lib.yom",
        "examples/sqlite_inventory/main.yom",
        "examples/sqlite_inventory/worker.py",
        "stdlib/std/math.yom",
        "stdlib/std/string.yom",
        "stdlib/std/time.yom",
        "runtime/yom_runtime.c",
    ):
        if not (package_root / required).is_file():
            fail(f"installed package is missing {required}")
    if (package_root / "VERSION").read_text(encoding="utf-8") != args.expected_version + "\n":
        fail("installed VERSION file does not match expected version")
    runtime_source = package_root / "runtime" / "yom_runtime.c"

    env = os.environ.copy()
    env.pop("YOM_CC", None)
    env.pop("YOM_CONTRACT_DETAILS", None)
    env["PATH"] = os.pathsep.join([str(yom_bin.parent), env.get("PATH", "")])
    resolved = shutil.which("yom", path=env["PATH"])
    if resolved is None or Path(resolved).resolve() != yom_bin.resolve():
        fail(f"installed bin is not on PATH: resolved={resolved!r}, expected={yom_bin}")

    print(f"clean-install archive={archive.name} package={package_root.name}")
    print(f"clean-install binary={yom_bin}")
    print(f"clean-install docs={docs_dir}")
    print(f"clean-install runtime_source={runtime_source}")

    version_out = run(
        [str(yom_bin), "--version"],
        cwd=work_root,
        env=env,
        label="yom --version",
    ).stdout
    expected_version = f"yom {args.expected_version.split('-', 1)[0]}\n".encode()
    if version_out != expected_version:
        fail(f"version output {version_out!r} != {expected_version!r}")
    help_out = run(
        [str(yom_bin), "--help"],
        cwd=work_root,
        env=env,
        label="yom --help",
    ).stdout
    if b"Usage: yom <COMMAND> [OPTIONS]" not in help_out:
        fail("help output lacks usage line")

    examples = package_root / "examples"
    for name in CORE_PROGRAMS:
        source = examples / "core" / f"{name}.yom"
        case_dir = Path(tempfile.mkdtemp(prefix=f"core-{name}-", dir=work_root))
        expected = CORE_EXPECTED[name].encode("utf-8")
        check = run(
            [str(yom_bin), "check", str(source)],
            cwd=case_dir,
            env=env,
            expected=b"",
            label=f"core check {name}",
        )
        assert check.returncode == 0
        run(
            [str(yom_bin), "run", str(source)],
            cwd=case_dir,
            env=env,
            expected=expected,
            label=f"core run {name}",
        )
        output_dir = case_dir / "built with spaces"
        binary = output_dir / f"{name}{'.exe' if sys.platform == 'win32' else ''}"
        build = run(
            [str(yom_bin), "build", str(source), "-o", str(binary)],
            cwd=case_dir,
            env=env,
            label=f"core build {name}",
        )
        if build.stdout != f"built {binary}\n".encode():
            fail(f"core build {name}: unexpected stdout {build.stdout!r}")
        if not binary.is_file():
            fail(f"core build {name}: missing artifact {binary}")
        run([str(binary)], cwd=case_dir, env=env, expected=expected, label=f"core direct {name}")

    hello = examples / "hello.yom"
    hello_dir = Path(tempfile.mkdtemp(prefix="hello-", dir=work_root))
    hello_test = run(
        [str(yom_bin), "test", str(hello)],
        cwd=hello_dir,
        env=env,
        label="hello test",
    ).stdout
    if b"addition" not in hello_test or b"1 passed" not in hello_test:
        fail(f"hello test report lacks expected lines: {hello_test!r}")
    hello_build = run(
        [str(yom_bin), "build", str(hello)],
        cwd=hello_dir,
        env=env,
        label="hello default build",
    )
    triple = "x86_64-pc-windows-msvc" if sys.platform == "win32" else "x86_64-unknown-linux-gnu"
    suffix_exe = ".exe" if sys.platform == "win32" else ""
    default_rel = Path("target") / triple / "debug" / f"hello{suffix_exe}"
    default_binary = hello_dir / default_rel
    if hello_build.stdout != f"built {default_rel}\n".encode():
        fail(f"hello default build stdout {hello_build.stdout!r}")
    if not default_binary.is_file():
        fail(f"hello default binary missing: {default_binary}")
    run(
        [str(default_binary)],
        cwd=hello_dir,
        env=env,
        expected=b"Yom\nYom\nYom\n",
        label="hello direct",
    )

    for name, cases in INTERACTIVE_CASES.items():
        source = examples / "interactive" / f"{name}.yom"
        case_dir = Path(tempfile.mkdtemp(prefix=f"interactive-{name}-", dir=work_root))
        for index, (input_bytes, expected) in enumerate(cases):
            run(
                [str(yom_bin), "run", str(source)],
                cwd=case_dir,
                env=env,
                input_bytes=input_bytes,
                expected=expected,
                label=f"interactive {name} run case {index}",
            )
        direct_dir = Path(tempfile.mkdtemp(prefix=f"interactive-direct-{name}-", dir=work_root))
        direct_binary = direct_dir / f"student{'.exe' if sys.platform == 'win32' else ''}"
        run(
            [str(yom_bin), "build", str(source), "-o", str(direct_binary)],
            cwd=direct_dir,
            env=env,
            label=f"interactive {name} build",
        )
        run(
            [str(direct_binary)],
            cwd=direct_dir,
            env=env,
            input_bytes=cases[0][0],
            expected=cases[0][1],
            label=f"interactive {name} direct",
        )

    library_dir = Path(tempfile.mkdtemp(prefix="library-", dir=work_root))
    library_source = library_dir / "score.yom"
    library_source.write_text(LIBRARY_SMOKE_SOURCE, encoding="utf-8", newline="\n")
    run(
        [str(yom_bin), "check", str(library_source)],
        cwd=library_dir,
        env=env,
        expected=b"",
        label="library check",
    )
    library_test = run(
        [str(yom_bin), "test", str(library_source)],
        cwd=library_dir,
        env=env,
        label="library test",
    ).stdout
    if b"bounds" not in library_test or b"1 passed" not in library_test:
        fail(f"library test report lacks expected lines: {library_test!r}")
    for label, input_bytes, expected in [
        ("upper bound", b" 120 \r\n", b"score:100\n"),
        ("bottom", b"-1\n", b"score:0\n"),
        ("empty EOF", b"", b"error\n"),
        ("invalid integer", b"nope\n", b"error\n"),
        ("overflow", b"9223372036854775808\n", b"error\n"),
    ]:
        run(
            [str(yom_bin), "run", str(library_source)],
            cwd=library_dir,
            env=env,
            input_bytes=input_bytes,
            expected=expected,
            label=f"library run {label}",
        )
    library_binary = library_dir / f"score{'.exe' if sys.platform == 'win32' else ''}"
    run(
        [str(yom_bin), "build", str(library_source), "-o", str(library_binary)],
        cwd=library_dir,
        env=env,
        label="library build",
    )
    run(
        [str(library_binary)],
        cwd=library_dir,
        env=env,
        input_bytes=b" 120 \r\n",
        expected=b"score:100\n",
        label="library direct",
    )

    # Alpha 4 multi-file application: Restock combines a local project
    # import (stock), command-line arguments (std.env), environment
    # lookup (RESTOCK_SETTINGS) and a JSON settings file (std.fs/std.json).
    restock_dir = Path(tempfile.mkdtemp(prefix="restock-", dir=work_root))
    restock_source = examples / "restock" / "main.yom"
    run(
        [str(yom_bin), "run", str(restock_source), "--", "12", "Green tea", "5"],
        cwd=restock_dir,
        env=env,
        expected=b"Green tea: order 7\n",
        label="restock three-argument run",
    )
    restock_settings = restock_dir / "tea target.txt"
    restock_env = dict(env)
    restock_env["RESTOCK_SETTINGS"] = str(restock_settings)
    run(
        [str(yom_bin), "run", str(restock_source), "--", "--set-target", "12"],
        cwd=restock_dir,
        env=restock_env,
        expected=b"Saved target: 12\n",
        label="restock set-target run",
    )
    if restock_settings.read_bytes() != b'{"target":12}':
        fail("restock settings file does not contain the compact JSON target")
    run(
        [str(yom_bin), "run", str(restock_source), "--", "Green tea", "5"],
        cwd=restock_dir,
        env=restock_env,
        expected=b"Green tea: order 7\n",
        label="restock saved-target run",
    )

    inventory = examples / "sqlite_inventory"
    database = restock_dir / "tea inventory.db"
    db = sqlite3.connect(database)
    try:
        with db:
            db.execute("CREATE TABLE items(name TEXT, quantity INTEGER, price_cents INTEGER)")
            db.execute("INSERT INTO items VALUES ('Green tea', 3, 125)")
    finally:
        db.close()
    run(
        [str(yom_bin), "run", str(inventory / "main.yom"), "--",
         sys.executable, str(inventory / "worker.py"), str(database)],
        cwd=restock_dir,
        env=env,
        expected=(
            b"worker: total query ok\nItems: 1, units: 3\n"
            b"worker: low query ok\nLow stock: LOW 5 Green tea=3\n"
            b"worker: value query ok\nStock value: 3 dollars 75 cents\n"
            b"worker: stdin closed\nWorker answered 3 requests\nWorker exited: 0\n"
        ),
        label="interactive SQLite inventory",
    )

    project_parent = Path(tempfile.mkdtemp(prefix="project-", dir=work_root))
    created = run(
        [str(yom_bin), "new", "hello-yom"],
        cwd=project_parent,
        env=env,
        expected=b"created hello-yom\n",
        label="yom new",
    )
    assert created.returncode == 0
    project = project_parent / "hello-yom"
    for relative in ("src/main.yom", "README.md", "AGENTS.md"):
        if not (project / relative).is_file():
            fail(f"yom new did not create {relative}")
    agents_text = (project / "AGENTS.md").read_text(encoding="utf-8")
    if "preview exposes 21 modules" not in " ".join(agents_text.split()):
        fail("new project AGENTS.md has a stale bundled module count")
    if "Option[Child]" not in (docs_dir / "TOOLCHAIN.md").read_text(encoding="utf-8"):
        fail("installed TOOLCHAIN.md lacks interactive child transport guidance")
    readme_text = (project / "README.md").read_text(encoding="utf-8")
    docs_text = str(docs_dir)
    for name, text in (("AGENTS.md", agents_text), ("README.md", readme_text)):
        if docs_text not in text:
            fail(f"new project {name} does not reference installed docs {docs_text}")
        if "AI_AGENTS.md" not in text or "STDLIB.md" not in text:
            fail(f"new project {name} does not reference key documentation files")
    if "yom check src/main.yom" not in agents_text:
        fail("new project AGENTS.md lacks check command")
    again = subprocess.run(
        [str(yom_bin), "new", "hello-yom"],
        cwd=project_parent,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
    )
    if again.returncode != 1 or b"error[E0105]" not in again.stderr:
        fail(f"yom new existing directory should fail with E0105: {again!r}")
    run(
        [str(yom_bin), "check", "src/main.yom"],
        cwd=project,
        env=env,
        expected=b"",
        label="project check",
    )
    project_test = run(
        [str(yom_bin), "test", "src/main.yom"],
        cwd=project,
        env=env,
        label="project test",
    ).stdout
    if b"addition" not in project_test or b"1 passed" not in project_test:
        fail(f"project test report lacks expected lines: {project_test!r}")
    run(
        [str(yom_bin), "run", "src/main.yom"],
        cwd=project,
        env=env,
        expected=b"Hello from Yom! 5\n",
        label="project run",
    )

    print(f"clean-install OK: version={expected_version.decode().strip()} host={platform}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
