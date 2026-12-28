#!/usr/bin/env python3
"""Dual-host native conformance observations for P3.21 (ADR-026).

Collection mode (run on each host in the windows-native workflow):

    python scripts/conformance/native.py --output observations.json

Comparison mode (run in the dependent job after both artifacts arrive):

    python scripts/conformance/native.py --compare \
        linux/observations.json windows/observations.json

Collection exercises the already-built ``target/debug/yom`` and
``target/release/yom`` binaries (``.exe`` on Windows) through the real CLI:
``check`` / ``run`` / ``build -o`` (a path containing spaces) plus direct
execution for the seven Core programs, ``test`` and default-path ``build``
plus direct execution for ``examples/hello.yom``, and ``check`` in human and
JSON modes for the ten grammar and eighteen contract manifest rejects.
Each CLI invocation runs in its own fresh temporary working directory.
Built artifacts are checked by parsing the ELF header on Linux
(``EM_X86_64``) or the PE/COFF header on Windows (``IMAGE_FILE_MACHINE_AMD64``)
and are then executed directly by path.

The observation file records the commit, the Actions event SHA, runner and
tool versions, SHA-256 hashes of every fixture input used, and one record
per case.  Comparison requires the exact expected case-id set for both
profiles in both files (no missing, duplicate or unexpected ids), identical
commits / event SHAs / input hashes, and identical comparable case fields.

Comparable fields never include host paths: diagnostic file fields are
stored repository-relative with POSIX separators, human diagnostics have
only the known repository/source/artifact path prefixes replaced, and the
``built ...`` line stores the artifact as a symbolic token.  Source bytes
and user program output are never rewritten.  Machine-format details are
host evidence, not comparable fields; only the validated ``machine_ok``
boolean is compared.  A passing observation is test evidence, not proof
(ADR-002 / CONTRACTS.md); interpreter/native parity for the Core programs
is established by the ``core_applications`` tests in the same workflow's
``cargo test`` steps, not by this script.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import re
import subprocess
import sys
import tempfile
from pathlib import Path

SCHEMA_VERSION = 1
PROFILES = ("debug", "release")

LINUX_TRIPLE = "x86_64-unknown-linux-gnu"
WINDOWS_TRIPLE = "x86_64-pc-windows-msvc"

# ADR-026: in this order, from examples/core/README.md (identical text is
# asserted by crates/yom-driver/tests/core_applications.rs).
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

HELLO_EXPECTED = "Yom\nYom\nYom\n"

# The exact manifest rejects required by ADR-026.  Collection cross-checks
# these against fixtures/grammar/manifest.json (10) and
# fixtures/contracts/manifest.json (18, with expected_codes in order);
# comparison recomputes the expected case ids from these constants.
GRAMMAR_REJECTS = (
    ("invalid_tab_indentation", "fixtures/grammar/invalid/tab_indentation.yom"),
    ("invalid_misaligned_dedent", "fixtures/grammar/invalid/misaligned_dedent.yom"),
    ("invalid_two_space_indent", "fixtures/grammar/invalid/two_space_indent.yom"),
    ("invalid_missing_indent", "fixtures/grammar/invalid/missing_indent.yom"),
    ("invalid_chained_comparison", "fixtures/grammar/invalid/chained_comparison.yom"),
    (
        "invalid_assignment_expression",
        "fixtures/grammar/invalid/assignment_expression.yom",
    ),
    ("invalid_missing_operand", "fixtures/grammar/invalid/missing_operand.yom"),
    ("invalid_escape_sequence", "fixtures/grammar/invalid/invalid_escape.yom"),
    ("invalid_unterminated_string", "fixtures/grammar/invalid/unterminated_string.yom"),
    (
        "invalid_identifier_starts_with_digit",
        "fixtures/grammar/invalid/identifier_starts_with_digit.yom",
    ),
)

CONTRACT_REJECTS = (
    ("invalid_requires_after_ensures", "fixtures/contracts/invalid/requires_after_ensures.yom", ("E1106",)),
    ("invalid_requires_after_statement", "fixtures/contracts/invalid/requires_after_statement.yom", ("E1106",)),
    ("invalid_ensures_after_statement", "fixtures/contracts/invalid/ensures_after_statement.yom", ("E1106",)),
    ("invalid_ensures_in_test", "fixtures/contracts/invalid/ensures_in_test.yom", ("E1106",)),
    ("invalid_clause_in_nested_block", "fixtures/contracts/invalid/clause_in_nested_block.yom", ("E1106",)),
    ("invalid_requires_at_top_level", "fixtures/contracts/invalid/requires_at_top_level.yom", ("E1106",)),
    ("invalid_result_in_requires", "fixtures/contracts/invalid/result_in_requires.yom", ("E2014",)),
    ("invalid_result_in_void_ensures", "fixtures/contracts/invalid/result_in_void_ensures.yom", ("E2014",)),
    ("invalid_result_in_body_unbound", "fixtures/contracts/invalid/result_in_body_unbound.yom", ("E2002",)),
    ("invalid_non_bool_requires", "fixtures/contracts/invalid/non_bool_requires.yom", ("E2012",)),
    ("invalid_non_bool_ensures", "fixtures/contracts/invalid/non_bool_ensures.yom", ("E2012",)),
    ("invalid_effectful_call_requires", "fixtures/contracts/invalid/effectful_call_requires.yom", ("E2013",)),
    ("invalid_print_in_ensures", "fixtures/contracts/invalid/print_in_ensures.yom", ("E2013",)),
    ("invalid_old_capture_p1", "fixtures/contracts/invalid/old_capture_p1.yom", ("E2019",)),
    ("invalid_invariant_p1", "fixtures/contracts/invalid/invariant_p1.yom", ("E1107",)),
    ("invalid_local_in_requires", "fixtures/contracts/invalid/local_in_requires.yom", ("E2002",)),
    ("invalid_malformed_clause_missing_expr", "fixtures/contracts/invalid/malformed_clause_missing_expr.yom", ("E1104",)),
    ("invalid_member_access_in_contract", "fixtures/contracts/invalid/member_access_in_contract.yom", ("E2007",)),
)

MANIFEST_DIRS = {
    "grammar": ("fixtures/grammar", "manifest.json"),
    "contracts": ("fixtures/contracts", "manifest.json"),
}

CHECK_TIMEOUT = 60
BUILD_TIMEOUT = 120
RUN_TIMEOUT = 120
VERSION_TIMEOUT = 15

_COMMIT_RE = re.compile(r"^[0-9a-f]{40}$")
_SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
_HUMAN_DIAGNOSTIC_RE = re.compile(r"^(error|warning|note)\[([A-Za-z]+\d+)\]:", re.MULTILINE)


def iter_case_specs() -> list[dict]:
    """Every case, in deterministic generation order (both profiles)."""
    specs: list[dict] = []

    def add(profile, kind, case_id, command, **extra):
        spec = {
            "id": case_id,
            "profile": profile,
            "kind": kind,
            "program": None,
            "fixture": None,
            "manifest": None,
            "source_rel": None,
            "expected_codes": None,
            "command": command,
        }
        spec.update(extra)
        specs.append(spec)

    for profile in PROFILES:
        for program in CORE_PROGRAMS:
            source_rel = f"examples/core/{program}.yom"
            base = f"{profile}/core/{program}"
            add(profile, "core_check", f"{base}/check",
                ["<yom>", "check", source_rel],
                program=program, source_rel=source_rel)
            add(profile, "core_run", f"{base}/run",
                ["<yom>", "run", source_rel],
                program=program, source_rel=source_rel)
            add(profile, "core_build_spaces", f"{base}/build-spaces",
                ["<yom>", "build", source_rel, "-o", "<artifact>"],
                program=program, source_rel=source_rel)
            add(profile, "core_direct", f"{base}/direct", ["<artifact>"],
                program=program, source_rel=source_rel)
        hello_rel = "examples/hello.yom"
        add(profile, "hello_test", f"{profile}/hello/test",
            ["<yom>", "test", hello_rel], source_rel=hello_rel)
        add(profile, "hello_default_build", f"{profile}/hello/default-build",
            ["<yom>", "build", hello_rel], source_rel=hello_rel)
        add(profile, "hello_default_direct", f"{profile}/hello/default-direct",
            ["<default-artifact>"], source_rel=hello_rel)
        for fixture_id, rel in GRAMMAR_REJECTS:
            base = f"{profile}/negative/grammar/{fixture_id}"
            add(profile, "negative_human", f"{base}/human",
                ["<yom>", "check", rel],
                fixture=fixture_id, manifest="grammar", source_rel=rel)
            add(profile, "negative_json", f"{base}/json",
                ["<yom>", "check", "--json", rel],
                fixture=fixture_id, manifest="grammar", source_rel=rel)
        for fixture_id, rel, codes in CONTRACT_REJECTS:
            base = f"{profile}/negative/contracts/{fixture_id}"
            add(profile, "negative_human", f"{base}/human",
                ["<yom>", "check", rel],
                fixture=fixture_id, manifest="contracts", source_rel=rel,
                expected_codes=list(codes))
            add(profile, "negative_json", f"{base}/json",
                ["<yom>", "check", "--json", rel],
                fixture=fixture_id, manifest="contracts", source_rel=rel,
                expected_codes=list(codes))
    return specs


def expected_case_ids() -> list[str]:
    return sorted(spec["id"] for spec in iter_case_specs())


def _sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def _sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(65536), b""):
            digest.update(chunk)
    return digest.hexdigest()


def parse_machine(data: bytes, expected_format: str | None) -> dict | None:
    """Parse an ELF or PE/COFF header; return evidence or None."""
    if expected_format == "ELF":
        if len(data) < 64 or data[:4] != b"\x7fELF":
            return None
        if data[4] != 2 or data[5] != 1:  # ELFCLASS64, ELFDATA2LSB
            return None
        return {
            "format": "ELF",
            "bits": 64,
            "endianness": "little",
            "type": int.from_bytes(data[16:18], "little"),
            "machine": int.from_bytes(data[18:20], "little"),
            "machine_name": "EM_X86_64",
        }
    if expected_format == "PE":
        if len(data) < 64 or data[:2] != b"MZ":
            return None
        pe_offset = int.from_bytes(data[0x3C:0x40], "little")
        if pe_offset + 24 > len(data) or data[pe_offset:pe_offset + 4] != b"PE\0\0":
            return None
        return {
            "format": "PE/COFF",
            "machine": int.from_bytes(data[pe_offset + 4:pe_offset + 6], "little"),
            "machine_name": "AMD64",
            "sections": int.from_bytes(data[pe_offset + 6:pe_offset + 8], "little"),
        }
    return None


def machine_ok(machine: dict | None, expected_format: str | None) -> bool:
    if machine is None:
        return False
    if expected_format == "ELF":
        return machine.get("machine") == 62  # EM_X86_64
    if expected_format == "PE":
        return machine.get("machine") == 0x8664  # IMAGE_FILE_MACHINE_AMD64
    return False


class Collector:
    def __init__(self, repo_root: Path):
        self.repo_root = repo_root
        if sys.platform.startswith("linux"):
            self.host_os = "linux"
            self.triple = LINUX_TRIPLE
            self.suffix = ""
            self.machine_format = "ELF"
        elif sys.platform == "win32":
            self.host_os = "windows"
            self.triple = WINDOWS_TRIPLE
            self.suffix = ".exe"
            self.machine_format = "PE"
        else:
            self.host_os = "unknown"
            self.triple = None
            self.suffix = ""
            self.machine_format = None
        self.binary_name = f"yom{self.suffix}"
        self.harness_failures: list[str] = []
        self.temp_root: Path | None = None
        self.default_artifacts: dict[str, Path] = {}
        self.spaces_artifacts: dict[str, Path] = {}
        self.human_negatives: dict[tuple[str, str], dict] = {}

    # -- environment / evidence -------------------------------------------------

    def binary_path(self, profile: str) -> Path:
        return self.repo_root / "target" / profile / self.binary_name

    def run_text(self, argv, cwd=None, timeout=VERSION_TIMEOUT) -> str | None:
        try:
            result = subprocess.run(
                argv, cwd=cwd, stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                timeout=timeout, shell=False, check=False,
            )
        except (OSError, subprocess.TimeoutExpired):
            return None
        text = result.stdout.decode("utf-8", errors="replace").strip()
        return text.splitlines()[0] if text else None

    def commit(self) -> str | None:
        value = self.run_text(
            ["git", "rev-parse", "HEAD"], cwd=self.repo_root)
        if value is not None and _COMMIT_RE.match(value):
            return value
        return None

    def tool_versions(self) -> dict:
        versions: dict[str, str | None] = {
            "python": platform.python_version(),
            "rustc": None,
            "rustc_host": None,
            "cargo": None,
            "yom_debug": None,
            "yom_release": None,
            "msvc": os.environ.get("VCToolsVersion"),
            "windows_sdk": os.environ.get("WindowsSDKVersion"),
        }
        rustc = self.run_text(["rustc", "-vV"])
        if rustc:
            versions["rustc"] = rustc
        try:
            detailed = subprocess.run(
                ["rustc", "-vV"], stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                timeout=VERSION_TIMEOUT, shell=False, check=False,
            )
            for line in detailed.stdout.decode("utf-8", errors="replace").splitlines():
                if line.startswith("host: "):
                    versions["rustc_host"] = line[len("host: "):].strip()
        except (OSError, subprocess.TimeoutExpired):
            pass
        versions["cargo"] = self.run_text(["cargo", "--version"])
        for profile in PROFILES:
            binary = self.binary_path(profile)
            if binary.is_file():
                versions[f"yom_{profile}"] = self.run_text([str(binary), "--version"])
        return versions

    def input_hashes(self, extra_rel_paths) -> dict:
        rel_paths = {
            "examples/core/README.md",
            "examples/hello.yom",
            *(f"examples/core/{name}.yom" for name in CORE_PROGRAMS),
            *(f"{MANIFEST_DIRS[m][0]}/{MANIFEST_DIRS[m][1]}" for m in MANIFEST_DIRS),
            *(rel for _, rel in GRAMMAR_REJECTS),
            *(rel for _, rel, _ in CONTRACT_REJECTS),
            *extra_rel_paths,
        }
        hashes: dict[str, str] = {}
        for rel in sorted(rel_paths):
            path = self.repo_root / rel
            if path.is_file():
                hashes[rel] = _sha256_file(path)
            else:
                self.harness_failures.append(f"input file missing: {rel}")
        return hashes

    def check_manifests(self) -> list[str]:
        """Cross-check embedded reject constants against the manifests."""
        manifest_rel_paths: list[str] = []
        expectations = {
            "grammar": [(fid, rel, None) for fid, rel in GRAMMAR_REJECTS],
            "contracts": [(fid, rel, list(codes)) for fid, rel, codes in CONTRACT_REJECTS],
        }
        for manifest, expected_entries in expectations.items():
            dir_rel, file_name = MANIFEST_DIRS[manifest]
            manifest_path = self.repo_root / dir_rel / file_name
            try:
                data = json.loads(manifest_path.read_text(encoding="utf-8"))
                fixtures = data["fixtures"]
            except (OSError, ValueError, KeyError, TypeError) as exc:
                self.harness_failures.append(
                    f"manifest unreadable: {manifest} ({type(exc).__name__})")
                continue
            by_id = {}
            for entry in fixtures:
                if isinstance(entry, dict) and isinstance(entry.get("id"), str):
                    by_id[entry["id"]] = entry
                    entry_rel = entry.get("path")
                    if isinstance(entry_rel, str):
                        manifest_rel_paths.append(f"{dir_rel}/{entry_rel}")
            reject_ids = {
                fid for fid, entry in by_id.items() if entry.get("expect") == "reject"
            }
            expected_ids = {fid for fid, _, _ in expected_entries}
            if reject_ids != expected_ids:
                self.harness_failures.append(
                    f"{manifest} reject ids differ from required set: "
                    f"missing={sorted(expected_ids - reject_ids)} "
                    f"unexpected={sorted(reject_ids - expected_ids)}")
            for fixture_id, rel, codes in expected_entries:
                entry = by_id.get(fixture_id)
                if entry is None:
                    continue  # already reported as missing above
                if entry.get("path") != rel[len(dir_rel) + 1:]:
                    self.harness_failures.append(
                        f"{manifest} fixture {fixture_id} path differs from required path")
                if codes is not None and entry.get("expected_codes") != codes:
                    self.harness_failures.append(
                        f"contracts fixture {fixture_id} expected_codes differ from required codes")
        return manifest_rel_paths

    def check_readme_oracle(self) -> None:
        readme = self.repo_root / "examples" / "core" / "README.md"
        try:
            text = readme.read_text(encoding="utf-8")
        except OSError:
            self.harness_failures.append("examples/core/README.md unreadable")
            return
        for program in CORE_PROGRAMS:
            if CORE_EXPECTED[program] not in text:
                self.harness_failures.append(
                    f"examples/core/README.md lacks documented output for {program}")

    # -- path/text normalization (host prefixes and separators only) ------------

    def base_pairs(self) -> list[tuple[str, str]]:
        pairs: list[tuple[str, str]] = []
        if self.temp_root is not None:
            pairs.append((str(self.temp_root), "<temp>"))
            pairs.append((self.temp_root.as_posix(), "<temp>"))
        repo = str(self.repo_root)
        repo_posix = self.repo_root.as_posix()
        pairs.append((repo + os.sep, ""))
        pairs.append((repo_posix + "/", ""))
        pairs.append((repo, "<repo>"))
        pairs.append((repo_posix, "<repo>"))
        if sys.platform == "win32":
            # A canonicalized Windows path may carry the verbatim prefix.
            pairs.append(("\\\\?\\", ""))
        return pairs

    @staticmethod
    def normalize(text: str, pairs) -> str:
        seen: set[tuple[str, str]] = set()
        ordered = []
        for needle, replacement in pairs:
            if needle and (needle, replacement) not in seen:
                seen.add((needle, replacement))
                ordered.append((needle, replacement))
        for needle, replacement in sorted(ordered, key=lambda pair: -len(pair[0])):
            text = text.replace(needle, replacement)
        return text

    def source_pairs(self, source_rel: str) -> list[tuple[str, str]]:
        absolute = self.repo_root / source_rel
        return [
            (str(absolute), source_rel),
            (absolute.as_posix(), source_rel),
        ]

    def normalize_span_file(self, value) -> object:
        if not isinstance(value, str):
            return value
        posix = value.replace("\\", "/")
        if posix.startswith("//?/"):
            posix = posix[len("//?/"):]
        repo_posix = self.repo_root.as_posix()
        prefix = repo_posix + "/"
        if posix.startswith(prefix):
            return posix[len(prefix):]
        return posix

    # -- subprocess handling ------------------------------------------------------

    def run_process(self, argv, cwd: Path, timeout: int) -> dict:
        try:
            result = subprocess.run(
                argv, cwd=str(cwd), stdin=subprocess.DEVNULL,
                stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                timeout=timeout, shell=False, check=False,
            )
            return {
                "exit_code": result.returncode,
                "timed_out": False,
                "stdout": result.stdout or b"",
                "stderr": result.stderr or b"",
                "error": None,
            }
        except subprocess.TimeoutExpired as exc:
            return {
                "exit_code": None,
                "timed_out": True,
                "stdout": exc.stdout or b"",
                "stderr": exc.stderr or b"",
                "error": "timeout",
            }
        except OSError as exc:
            return {
                "exit_code": None,
                "timed_out": False,
                "stdout": b"",
                "stderr": b"",
                "error": f"{type(exc).__name__}: {exc}",
            }

    def case_dir(self, spec) -> Path:
        assert self.temp_root is not None
        path = self.temp_root / spec["id"].replace("/", "-")
        path.mkdir(parents=True, exist_ok=True)
        return path

    @staticmethod
    def new_case(spec) -> dict:
        return {
            "id": spec["id"],
            "profile": spec["profile"],
            "kind": spec["kind"],
            "program": spec["program"],
            "fixture": spec["fixture"],
            "manifest": spec["manifest"],
            "command": list(spec["command"]),
            "exit_code": None,
            "timed_out": False,
            "stdout": "",
            "stderr": "",
            "stdout_sha256": _sha256_bytes(b""),
            "stderr_sha256": _sha256_bytes(b""),
            "diagnostic_codes": [],
            "diagnostic_severities": [],
            "diagnostics": None,
            "machine": None,
            "machine_ok": None,
            "status": "failed",
            "failures": [],
        }

    def apply_process(self, case, result, pairs) -> bytes:
        case["exit_code"] = result["exit_code"]
        case["timed_out"] = result["timed_out"]
        case["stdout_sha256"] = _sha256_bytes(result["stdout"])
        case["stderr_sha256"] = _sha256_bytes(result["stderr"])
        case["stdout"] = self.normalize(
            result["stdout"].decode("utf-8", errors="replace"), pairs)
        case["stderr"] = self.normalize(
            result["stderr"].decode("utf-8", errors="replace"), pairs)
        if result["error"] is not None:
            case["failures"].append(f"process error: {result['error']}")
        if result["timed_out"]:
            case["failures"].append("process timed out")
        return result["stdout"]

    def fail(self, case, message: str) -> None:
        case["failures"].append(message)

    def expect(self, case, condition: bool, message: str) -> None:
        if not condition:
            case["failures"].append(message)

    def read_machine(self, case, artifact: Path, label: str) -> None:
        if not artifact.is_file():
            case["machine"] = None
            case["machine_ok"] = False
            self.fail(case, f"{label} artifact missing")
            return
        try:
            data = artifact.read_bytes()
        except OSError as exc:
            case["machine"] = None
            case["machine_ok"] = False
            self.fail(case, f"{label} artifact unreadable: {type(exc).__name__}")
            return
        machine = parse_machine(data, self.machine_format)
        case["machine"] = machine
        case["machine_ok"] = machine_ok(machine, self.machine_format)
        if os.name == "nt" and case["machine_ok"]:
            headers = subprocess.run(
                ["dumpbin.exe", "/headers", str(artifact)],
                capture_output=True, timeout=VERSION_TIMEOUT)
            if headers.returncode or not re.search(
                    rb"(?im)^\s*8664\s+machine\s+\(x64\)", headers.stdout):
                self.fail(case, f"dumpbin did not confirm AMD64 for {label}")
        if not case["machine_ok"]:
            self.fail(case, f"{label} artifact is not a native "
                            f"{self.machine_format or 'unknown-format'} x86-64 executable")

    def run_yom_argv(self, case, spec, argv_tail, cwd: Path, timeout: int,
                     pairs):
        binary = self.binary_path(spec["profile"])
        if not binary.is_file():
            self.fail(case, f"yom binary missing for profile {spec['profile']}")
            return None
        argv = [str(binary), *argv_tail]
        return self.apply_process(
            case, self.run_process(argv, cwd, timeout), pairs)

    # -- per-kind execution -------------------------------------------------------

    def execute_core_check(self, case, spec):
        work = self.case_dir(spec) / "work"
        work.mkdir(exist_ok=True)
        pairs = self.source_pairs(spec["source_rel"]) + self.base_pairs()
        source = str(self.repo_root / spec["source_rel"])
        self.run_yom_argv(case, spec, ["check", source], work, CHECK_TIMEOUT, pairs)
        self.expect(case, case["exit_code"] == 0, "check exit code is not 0")
        self.expect(case, case["stdout"] == "", "check wrote to stdout")
        self.expect(case, case["stderr"] == "", "check wrote to stderr")

    def execute_core_run(self, case, spec):
        work = self.case_dir(spec) / "work"
        work.mkdir(exist_ok=True)
        pairs = self.source_pairs(spec["source_rel"]) + self.base_pairs()
        source = str(self.repo_root / spec["source_rel"])
        raw = self.run_yom_argv(case, spec, ["run", source], work, RUN_TIMEOUT, pairs)
        expected = CORE_EXPECTED[spec["program"]].encode("utf-8")
        self.expect(case, case["exit_code"] == 0, "run exit code is not 0")
        self.expect(case, case["stderr"] == "", "run wrote to stderr")
        if raw is not None:
            self.expect(case, raw == expected,
                        "run stdout bytes differ from documented output")
        self.expect(case, case["stdout"] == CORE_EXPECTED[spec["program"]],
                    "run stdout text differs from documented output")

    def execute_core_build_spaces(self, case, spec):
        case_root = self.case_dir(spec)
        work = case_root / "work"
        work.mkdir(exist_ok=True)
        output_dir = case_root / "output with spaces"
        output_dir.mkdir(exist_ok=True)
        artifact = output_dir / f"{spec['program']}{self.suffix}"
        self.spaces_artifacts[spec["id"]] = artifact
        pairs = [
            (str(artifact), "<artifact>"),
            (artifact.as_posix(), "<artifact>"),
        ] + self.source_pairs(spec["source_rel"]) + self.base_pairs()
        source = str(self.repo_root / spec["source_rel"])
        self.run_yom_argv(
            case, spec, ["build", source, "-o", str(artifact)],
            work, BUILD_TIMEOUT, pairs)
        self.expect(case, case["exit_code"] == 0, "build exit code is not 0")
        self.expect(case, case["stderr"] == "", "build wrote to stderr")
        self.expect(case, case["stdout"] == "built <artifact>\n",
                    "build stdout is not the exact built-artifact line")
        self.read_machine(case, artifact, "built")

    def execute_core_direct(self, case, spec):
        work = self.case_dir(spec) / "work"
        work.mkdir(exist_ok=True)
        build_id = f"{spec['profile']}/core/{spec['program']}/build-spaces"
        artifact = self.spaces_artifacts.get(build_id)
        expected = CORE_EXPECTED[spec["program"]].encode("utf-8")
        if artifact is None or not artifact.is_file():
            self.fail(case, "built artifact missing for direct execution")
            case["machine_ok"] = False
            return
        self.read_machine(case, artifact, "built")
        pairs = [
            (str(artifact), "<artifact>"),
            (artifact.as_posix(), "<artifact>"),
        ] + self.base_pairs()
        result = self.run_process([str(artifact)], work, RUN_TIMEOUT)
        raw = self.apply_process(case, result, pairs)
        self.expect(case, case["exit_code"] == 0, "direct exit code is not 0")
        self.expect(case, case["stderr"] == "", "direct execution wrote to stderr")
        self.expect(case, raw == expected,
                    "direct stdout bytes differ from documented output")

    def execute_hello_test(self, case, spec):
        work = self.case_dir(spec) / "work"
        work.mkdir(exist_ok=True)
        pairs = self.source_pairs(spec["source_rel"]) + self.base_pairs()
        source = str(self.repo_root / spec["source_rel"])
        self.run_yom_argv(case, spec, ["test", source], work, RUN_TIMEOUT, pairs)
        self.expect(case, case["exit_code"] == 0, "test exit code is not 0")
        self.expect(case, case["stderr"] == "", "test wrote to stderr")
        self.expect(case, '"addition"' in case["stdout"],
                    "test report lacks the addition test")
        self.expect(case, "1 passed; 0 failed" in case["stdout"],
                    "test report lacks the 1-passed summary")

    def default_artifact_rel(self) -> Path:
        assert self.triple is not None
        return Path("target") / self.triple / "debug" / f"hello{self.suffix}"

    def execute_hello_default_build(self, case, spec):
        work = self.case_dir(spec) / "work"
        work.mkdir(exist_ok=True)
        rel = self.default_artifact_rel()
        artifact = work / rel
        self.default_artifacts[spec["profile"]] = artifact
        pairs = [
            (str(artifact), "<default-artifact>"),
            (artifact.as_posix(), "<default-artifact>"),
            (str(rel), "<default-artifact>"),
            (rel.as_posix(), "<default-artifact>"),
        ] + self.source_pairs(spec["source_rel"]) + self.base_pairs()
        source = str(self.repo_root / spec["source_rel"])
        self.run_yom_argv(case, spec, ["build", source], work, BUILD_TIMEOUT, pairs)
        self.expect(case, case["exit_code"] == 0, "default build exit code is not 0")
        self.expect(case, case["stderr"] == "", "default build wrote to stderr")
        self.expect(case, case["stdout"] == "built <default-artifact>\n",
                    "default build stdout is not the exact built-artifact line")
        self.read_machine(case, artifact, "default-built")

    def execute_hello_default_direct(self, case, spec):
        work = self.case_dir(spec) / "work"
        work.mkdir(exist_ok=True)
        artifact = self.default_artifacts.get(spec["profile"])
        if artifact is None:
            artifact = (self.case_dir_for(
                f"{spec['profile']}/hello/default-build") / "work"
                / self.default_artifact_rel())
        if not artifact.is_file():
            self.fail(case, "default artifact missing for direct execution")
            case["machine_ok"] = False
            return
        self.read_machine(case, artifact, "default-built")
        pairs = [
            (str(artifact), "<default-artifact>"),
            (artifact.as_posix(), "<default-artifact>"),
        ] + self.base_pairs()
        result = self.run_process([str(artifact)], work, RUN_TIMEOUT)
        raw = self.apply_process(case, result, pairs)
        self.expect(case, case["exit_code"] == 0, "direct exit code is not 0")
        self.expect(case, case["stderr"] == "", "direct execution wrote to stderr")
        self.expect(case, raw == HELLO_EXPECTED.encode("utf-8"),
                    "direct stdout bytes differ from hello output")

    def case_dir_for(self, case_id: str) -> Path:
        assert self.temp_root is not None
        path = self.temp_root / case_id.replace("/", "-")
        path.mkdir(parents=True, exist_ok=True)
        return path

    def execute_negative_human(self, case, spec):
        work = self.case_dir(spec) / "work"
        work.mkdir(exist_ok=True)
        pairs = self.source_pairs(spec["source_rel"]) + self.base_pairs()
        source = str(self.repo_root / spec["source_rel"])
        self.run_yom_argv(case, spec, ["check", source], work, CHECK_TIMEOUT, pairs)
        found = _HUMAN_DIAGNOSTIC_RE.findall(case["stderr"])
        case["diagnostic_severities"] = [severity for severity, _ in found]
        case["diagnostic_codes"] = [code for _, code in found]
        self.expect(case, case["exit_code"] == 1, "negative check exit code is not 1")
        self.expect(case, case["stdout"] == "", "human diagnostics wrote to stdout")
        self.expect(case, case["stderr"] != "", "human diagnostics wrote nothing")
        self.expect(case, bool(case["diagnostic_codes"]),
                    "human diagnostics contain no diagnostic code")
        self.expect(
            case,
            all(sev == "error" for sev in case["diagnostic_severities"]),
            "human diagnostics are not all errors")
        if spec["expected_codes"] is not None:
            self.expect(
                case, case["diagnostic_codes"] == spec["expected_codes"],
                "human diagnostic codes differ from manifest expected_codes")
        self.human_negatives[(spec["profile"], spec["fixture"])] = case

    def normalize_span(self, span):
        if span is None:
            return None
        if not isinstance(span, dict):
            return span
        return {
            "file": self.normalize_span_file(span.get("file")),
            "start": span.get("start"),
            "end": span.get("end"),
        }

    def normalize_diagnostics(self, diagnostics) -> list:
        normalized = []
        if not isinstance(diagnostics, list):
            return normalized
        for item in diagnostics:
            if not isinstance(item, dict):
                normalized.append(item)
                continue
            related = []
            for entry in item.get("related") or []:
                if isinstance(entry, dict):
                    related.append({
                        "message": entry.get("message"),
                        "span": self.normalize_span(entry.get("span")),
                    })
                else:
                    related.append(entry)
            fixes = []
            for entry in item.get("fixes") or []:
                if isinstance(entry, dict):
                    fixes.append({
                        "message": entry.get("message"),
                        "span": self.normalize_span(entry.get("span")),
                        "replacement": entry.get("replacement"),
                        "applicability": entry.get("applicability"),
                    })
                else:
                    fixes.append(entry)
            normalized.append({
                "code": item.get("code"),
                "severity": item.get("severity"),
                "message": item.get("message"),
                "span": self.normalize_span(item.get("span")),
                "related": related,
                "fixes": fixes,
            })
        return normalized

    def execute_negative_json(self, case, spec):
        work = self.case_dir(spec) / "work"
        work.mkdir(exist_ok=True)
        pairs = self.source_pairs(spec["source_rel"]) + self.base_pairs()
        source = str(self.repo_root / spec["source_rel"])
        raw = self.run_yom_argv(
            case, spec, ["check", "--json", source], work, CHECK_TIMEOUT, pairs)
        self.expect(case, case["exit_code"] == 1, "negative check exit code is not 1")
        self.expect(case, case["stderr"] == "", "JSON diagnostics wrote to stderr")
        envelope = None
        if raw is not None:
            try:
                envelope = json.loads(raw.decode("utf-8"))
            except (ValueError, UnicodeDecodeError):
                envelope = None
        self.expect(case, isinstance(envelope, dict), "JSON diagnostics did not parse")
        if not isinstance(envelope, dict):
            case["diagnostics"] = []
            return
        self.expect(case, envelope.get("schema_version") == 1,
                    "JSON diagnostics schema_version is not 1")
        diagnostics = self.normalize_diagnostics(envelope.get("diagnostics"))
        case["diagnostics"] = diagnostics
        case["stdout"] = json.dumps(
            {"schema_version": SCHEMA_VERSION, "diagnostics": diagnostics},
            ensure_ascii=False, separators=(",", ":")) + "\n"
        case["diagnostic_codes"] = [
            item.get("code") if isinstance(item, dict) else None
            for item in diagnostics
        ]
        case["diagnostic_severities"] = [
            item.get("severity") if isinstance(item, dict) else None
            for item in diagnostics
        ]
        self.expect(case, bool(diagnostics), "JSON diagnostics list is empty")
        self.expect(
            case,
            all(sev == "error" for sev in case["diagnostic_severities"]),
            "JSON diagnostics are not all errors")
        if spec["expected_codes"] is not None:
            self.expect(
                case, case["diagnostic_codes"] == spec["expected_codes"],
                "JSON diagnostic codes differ from manifest expected_codes")
        for item in diagnostics:
            if not isinstance(item, dict):
                continue
            span = item.get("span")
            if span is not None:
                self.expect(
                    case,
                    isinstance(span, dict)
                    and span.get("file") == spec["source_rel"],
                    "JSON span file is not the fixture-relative path")
            for entry in (item.get("related") or []) + (item.get("fixes") or []):
                if isinstance(entry, dict) and entry.get("span") is not None:
                    espan = entry["span"]
                    self.expect(
                        case,
                        isinstance(espan, dict)
                        and espan.get("file") == spec["source_rel"],
                        "JSON related/fix span file is not fixture-relative")
        human = self.human_negatives.get((spec["profile"], spec["fixture"]))
        if human is None:
            self.fail(case, "matching human negative case was not recorded")
        else:
            self.expect(
                case,
                case["diagnostic_codes"] == human["diagnostic_codes"],
                "JSON diagnostic codes differ from human diagnostic codes")
            self.expect(
                case,
                case["diagnostic_severities"] == human["diagnostic_severities"],
                "JSON diagnostic severities differ from human severities")

    def finalize(self, case) -> None:
        pairs = self.base_pairs()
        case["failures"] = [
            self.normalize(str(message), pairs) for message in case["failures"]
        ]
        case["status"] = "passed" if not case["failures"] else "failed"

    def execute(self, spec) -> dict:
        case = self.new_case(spec)
        kind = spec["kind"]
        try:
            if kind == "core_check":
                self.execute_core_check(case, spec)
            elif kind == "core_run":
                self.execute_core_run(case, spec)
            elif kind == "core_build_spaces":
                self.execute_core_build_spaces(case, spec)
            elif kind == "core_direct":
                self.execute_core_direct(case, spec)
            elif kind == "hello_test":
                self.execute_hello_test(case, spec)
            elif kind == "hello_default_build":
                self.execute_hello_default_build(case, spec)
            elif kind == "hello_default_direct":
                self.execute_hello_default_direct(case, spec)
            elif kind == "negative_human":
                self.execute_negative_human(case, spec)
            elif kind == "negative_json":
                self.execute_negative_json(case, spec)
            else:  # pragma: no cover - spec table is internal
                self.fail(case, f"unknown case kind {kind}")
        except Exception as exc:  # isolate one case; evidence is still written
            self.fail(case, f"harness error: {type(exc).__name__}: {exc}")
        self.finalize(case)
        return case

    def collect(self) -> dict:
        if self.host_os not in ("linux", "windows"):
            self.harness_failures.append(
                f"unsupported host platform: {sys.platform}")
        manifest_paths = self.check_manifests()
        self.check_readme_oracle()
        input_hashes = self.input_hashes(manifest_paths)
        commit = self.commit()
        if commit is None:
            self.harness_failures.append("git commit SHA unavailable")
        versions = self.tool_versions()
        for profile in PROFILES:
            if versions.get(f"yom_{profile}") is None:
                self.harness_failures.append(
                    f"yom --version unavailable for profile {profile}")
        cases: list[dict] = []
        with tempfile.TemporaryDirectory(
                prefix="yom-native-conformance-") as temp_dir:
            self.temp_root = Path(temp_dir)
            try:
                for spec in iter_case_specs():
                    cases.append(self.execute(spec))
            finally:
                self.temp_root = None
        passed = sum(1 for case in cases if case["status"] == "passed")
        failed = len(cases) - passed
        status = "passed" if failed == 0 and not self.harness_failures else "failed"
        return {
            "schema_version": SCHEMA_VERSION,
            "status": status,
            "host": {
                "os": self.host_os,
                "platform": sys.platform,
                "machine": platform.machine() or None,
                "triple": self.triple,
            },
            "commit": commit,
            "event_sha": os.environ.get("GITHUB_SHA") or None,
            "runner": {
                "os": os.environ.get("RUNNER_OS"),
                "arch": os.environ.get("RUNNER_ARCH"),
                "image": os.environ.get("ImageOS"),
                "image_version": os.environ.get("ImageVersion"),
                "run_id": os.environ.get("GITHUB_RUN_ID"),
                "run_attempt": os.environ.get("GITHUB_RUN_ATTEMPT"),
            },
            "tool_versions": versions,
            "yom_binaries": {
                profile: f"target/{profile}/{self.binary_name}"
                for profile in PROFILES
            },
            "input_sha256": input_hashes,
            "expected_case_ids": expected_case_ids(),
            "harness_failures": list(self.harness_failures),
            "summary": {
                "total": len(cases),
                "passed": passed,
                "failed": failed,
            },
            "cases": cases,
        }


def write_observation(path: Path, observation: dict) -> None:
    parent = path.parent
    if str(parent):
        parent.mkdir(parents=True, exist_ok=True)
    tmp = parent / (path.name + ".tmp")
    with tmp.open("w", encoding="utf-8", newline="\n") as handle:
        json.dump(observation, handle, ensure_ascii=False, indent=2)
        handle.write("\n")
    tmp.replace(path)


# -- comparison -------------------------------------------------------------------

COMPARABLE_FIELDS = (
    "id", "profile", "kind", "program", "fixture", "manifest", "command",
    "exit_code", "timed_out", "stdout", "stderr", "diagnostic_codes",
    "diagnostic_severities", "diagnostics", "machine_ok", "status",
)

MACHINE_KINDS = {"core_build_spaces", "core_direct",
                 "hello_default_build", "hello_default_direct"}


def _short(value) -> str:
    text = repr(value)
    return text if len(text) <= 240 else text[:237] + "..."


def load_observation(path: Path, expected_os: str, failures: list[str]):
    label = f"{expected_os} observation {path}"
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError) as exc:
        failures.append(f"{label}: unreadable ({type(exc).__name__})")
        return None
    if not isinstance(data, dict):
        failures.append(f"{label}: top level is not an object")
        return None
    if data.get("schema_version") != SCHEMA_VERSION:
        failures.append(f"{label}: schema_version is not {SCHEMA_VERSION}")
    host = data.get("host") if isinstance(data.get("host"), dict) else {}
    if host.get("os") != expected_os:
        failures.append(f"{label}: host os is {host.get('os')!r}, expected {expected_os!r}")
    expected_triple = LINUX_TRIPLE if expected_os == "linux" else WINDOWS_TRIPLE
    if host.get("triple") != expected_triple:
        failures.append(f"{label}: host triple is {host.get('triple')!r}")
    if data.get("expected_case_ids") != expected_case_ids():
        failures.append(f"{label}: expected_case_ids differ from required case ids")
    cases = data.get("cases")
    if not isinstance(cases, list):
        failures.append(f"{label}: cases is not a list")
        return data
    ids = [case.get("id") if isinstance(case, dict) else None for case in cases]
    if any(not isinstance(case_id, str) for case_id in ids):
        failures.append(f"{label}: non-string case id present")
    id_keys = [case_id if isinstance(case_id, str) else repr(case_id)
               for case_id in ids]
    if len(id_keys) != len(set(id_keys)):
        failures.append(f"{label}: duplicate case ids present")
    if set(id_keys) != set(expected_case_ids()):
        missing = sorted(set(expected_case_ids()) - set(id_keys))
        unexpected = sorted(set(id_keys) - set(expected_case_ids()))
        failures.append(f"{label}: case id set mismatch missing={missing} "
                        f"unexpected={unexpected}")
    summary = data.get("summary") if isinstance(data.get("summary"), dict) else {}
    passed = sum(1 for case in cases
                 if isinstance(case, dict) and case.get("status") == "passed")
    if (summary.get("total") != len(cases)
            or summary.get("passed") != passed
            or summary.get("failed") != len(cases) - passed):
        failures.append(f"{label}: summary counts are inconsistent with cases")
    if data.get("status") != ("passed" if passed == len(cases)
                               and not data.get("harness_failures") else "failed"):
        failures.append(f"{label}: status is inconsistent with cases/harness failures")
    if data.get("harness_failures"):
        failures.append(f"{label}: harness failures present")
    tool_versions = data.get("tool_versions")
    if not isinstance(tool_versions, dict):
        failures.append(f"{label}: tool_versions missing")
    else:
        for key in ("python", "yom_debug", "yom_release"):
            if not tool_versions.get(key):
                failures.append(f"{label}: tool_versions.{key} missing")
    expected_binaries = {
        profile: f"target/{profile}/"
                 f"{'yom.exe' if expected_os == 'windows' else 'yom'}"
        for profile in PROFILES
    }
    if data.get("yom_binaries") != expected_binaries:
        failures.append(f"{label}: yom_binaries differ from required profile paths")
    hashes = data.get("input_sha256")
    if not isinstance(hashes, dict) or not hashes:
        failures.append(f"{label}: input_sha256 missing")
    else:
        for rel, digest in hashes.items():
            if not isinstance(digest, str) or not _SHA256_RE.match(digest):
                failures.append(f"{label}: input_sha256[{rel!r}] is not a SHA-256")
                break
    for case in cases:
        if not isinstance(case, dict):
            failures.append(f"{label}: non-object case present")
            continue
        if case.get("status") != "passed":
            failures.append(f"{label}: case {case.get('id')} did not pass")
        if case.get("kind") in MACHINE_KINDS and case.get("machine_ok") is not True:
            failures.append(f"{label}: case {case.get('id')} machine check failed")
    return data


def compare_observations(linux_path: Path, windows_path: Path) -> int:
    failures: list[str] = []
    linux = load_observation(linux_path, "linux", failures)
    windows = load_observation(windows_path, "windows", failures)
    if linux is None or windows is None:
        for message in failures:
            print(f"comparison failed: {message}", file=sys.stderr)
        return 1
    for field in ("commit", "event_sha"):
        left, right = linux.get(field), windows.get(field)
        if left != right:
            failures.append(f"{field} differs: linux={left!r} windows={right!r}")
    commit = linux.get("commit")
    if not isinstance(commit, str) or not _COMMIT_RE.match(commit):
        failures.append("commit is not a 40-hex SHA in both observations")
    expected_sha = os.environ.get("EXPECTED_SHA")
    if expected_sha and (linux.get("commit") != expected_sha
                         or windows.get("commit") != expected_sha):
        failures.append("observation commit does not match EXPECTED_SHA")
    if linux.get("input_sha256") != windows.get("input_sha256"):
        failures.append("input_sha256 fixture hashes differ between hosts")
    linux_cases = {case["id"]: case for case in linux.get("cases") or []
                   if isinstance(case, dict) and isinstance(case.get("id"), str)}
    windows_cases = {case["id"]: case for case in windows.get("cases") or []
                     if isinstance(case, dict) and isinstance(case.get("id"), str)}
    for case_id in expected_case_ids():
        left = linux_cases.get(case_id)
        right = windows_cases.get(case_id)
        if left is None or right is None:
            continue  # already reported by load validation
        for field in COMPARABLE_FIELDS:
            if left.get(field) != right.get(field):
                failures.append(
                    f"case {case_id}: field {field} differs "
                    f"(linux={_short(left.get(field))} "
                    f"windows={_short(right.get(field))})")
    if failures:
        for message in failures[:100]:
            print(f"comparison failed: {message}", file=sys.stderr)
        if len(failures) > 100:
            print(f"comparison failed: ... and {len(failures) - 100} more",
                  file=sys.stderr)
        return 1
    total = (linux.get("summary") or {}).get("total")
    print(f"native conformance observations match on linux and windows "
          f"({total} cases, commit {commit})")
    return 0


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(
        description="Collect or compare dual-host native conformance "
                    "observations (P3.21, ADR-026).")
    group = parser.add_mutually_exclusive_group(required=True)
    group.add_argument("--output", metavar="PATH",
                       help="collect observations on this host into PATH")
    group.add_argument("--compare", nargs=2, metavar=("LINUX", "WINDOWS"),
                       help="compare linux and windows observation files")
    args = parser.parse_args(argv)

    if args.compare:
        return compare_observations(Path(args.compare[0]), Path(args.compare[1]))

    repo_root = Path(__file__).resolve().parents[2]
    collector = Collector(repo_root)
    try:
        observation = collector.collect()
        write_observation(Path(args.output), observation)
    except OSError as exc:
        print(f"native conformance collection failed: {exc}", file=sys.stderr)
        return 1
    summary = observation["summary"]
    print(f"native conformance ({collector.host_os}): "
          f"{summary['passed']} passed, {summary['failed']} failed, "
          f"{summary['total']} cases; status {observation['status']}")
    for case in observation["cases"]:
        if case["status"] != "passed":
            print(f"failed case {case['id']}: {'; '.join(case['failures'])}",
                  file=sys.stderr)
    for message in observation["harness_failures"]:
        print(f"harness failure: {message}", file=sys.stderr)
    return 0 if observation["status"] == "passed" else 1


if __name__ == "__main__":
    sys.exit(main())
