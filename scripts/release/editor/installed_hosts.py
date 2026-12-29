#!/usr/bin/env python3
"""DX.05 final installed-product qualification harness (both hosts).

Modes (argv subcommands):

``fetch``
    Download the candidate CLI archive, its checksum manifest and the
    candidate VSIX from already-completed ``release.yml`` /
    ``package-vsix.yml`` runs with ``gh run download``. Both runs'
    ``headSha`` must equal ``--expected-sha``; artifact names are
    discovered from the runs (the attempt suffix is not assumed);
    SHA-256 values in the published checksum manifests must match the
    downloaded bytes. Writes a manifest JSON and appends the resolved
    paths/hashes/versions to ``$GITHUB_ENV`` when present. Nothing is
    built here.

``run``
    Strict installed-product qualification on one native host
    (``--host linux|windows``). Installs the candidate CLI archive by
    the documented manual layout (Windows
    ``%LOCALAPPDATA%\\Programs\\Yom\\bin\\yom.exe`` plus the bin
    directory on the user PATH; Linux ``$HOME/.local/opt/yom/bin/yom``
    with the bin directory on the launched processes' PATH), installs
    the exact candidate VSIX into fresh isolated profiles with
    ``code --install-extension`` outside the checkout, and launches
    ordinary VS Code (``--user-data-dir``/``--extensions-dir`` only;
    never ``--extensionDevelopmentPath``/``--extensionTestsPath``)
    driven by the tiny qualification probe under
    ``editors/vscode/tests/installed/qualification/`` (itself packaged
    by this harness into a minimal VSIX and installed into the same
    fresh profile). Every scenario is strict: any unmet expectation,
    missing observation or missing screenshot fails the run.
    ``observations.json`` is written even on failure.

``compare``
    Small cross-host gate: loads both hosts' observations, fails if
    either failed/is missing, if the shared candidate identity
    (source SHA, VSIX SHA-256, CLI version, VSIX version) differs, if
    any required scenario is missing/unmet, or if the theme
    screenshots are absent/tampered. Writes a compare JSON and a
    step-summary with run/job URLs when available.

Evidence limits: the probe records API-observable facts only.
Light/dark theme evidence is a real window screenshot captured by the
harness (ImageMagick ``import`` under Xvfb on Linux, PowerShell/
System.Drawing ``CopyFromScreen`` on Windows); if capture is
unavailable the scenario fails and the gap is recorded rather than
claimed. Notification/output text is read through the public output
text-document API, which is how save-phase CLI invocations (check
only, never run/build/test) are evidenced. On Linux the bin directory
is placed on PATH for the launched processes (the ephemeral runner has
no persistent user PATH to rewrite); on Windows the real user PATH
registry value is updated and restored, as in ``windows_audit.py``.

Standard library only. Every subprocess is an argv list; no shell is
used anywhere. Helpers shared with the early modes (hashing, member
checks, PATH arithmetic, Windows user-PATH registry access, tree
kill) are imported from ``windows_audit`` without changing its
behaviour.
"""

from __future__ import annotations

import argparse
import io
import json
import os
import platform
import re
import shutil
import subprocess
import sys
import tarfile
import time
import zipfile
from contextlib import contextmanager
from datetime import datetime, timezone
from pathlib import Path, PurePosixPath
from typing import NoReturn
from xml.sax.saxutils import escape, quoteattr

import windows_audit as early

VERSION_RE = re.compile(r"^[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?$")
SHA_RE = re.compile(r"^[0-9a-fA-F]{40}$")
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
CHECKSUM_LINE_RE = re.compile(r"^([0-9a-f]{64})  (\S+)$")
RUN_ID_RE = re.compile(r"^[0-9]+$")
HELLO_STDOUT = "Yom\nYom\nYom\n"
PROBE_EXTENSION_ID = "local.yom-installed-qualification-probe"
YOM_EXTENSION_ID = "yom-language.yom"
FIXED_ZIP_DATE = (1980, 1, 1, 0, 0, 0)
LAUNCH_TIMEOUT_SECONDS = 300
INSTALL_TIMEOUT_SECONDS = 300

PLATFORM_INFO = {
    "linux-x86_64": {"host": "linux", "suffix": ".tar.gz", "binary": "yom"},
    "windows-x86_64": {"host": "windows", "suffix": ".zip", "binary": "yom.exe"},
}
HOST_PLATFORM_LABEL = {"linux": "linux-x86_64", "windows": "windows-x86_64"}

CORE_EXAMPLE_NAMES = (
    "bank_account.yom",
    "calculator.yom",
    "inventory_tracker.yom",
    "loan_repayment.yom",
    "shopping_cart.yom",
    "sorting_searching.yom",
    "student_grades.yom",
)

SCENARIO_IDS_LINUX = (
    "installed-full-exercise",
    "installed-valid-override",
    "installed-missing-cli",
    "installed-missing-linker",
    "installed-untrusted",
    "installed-save-failure",
    "installed-uninstall-reinstall",
    "installed-theme-light",
    "installed-theme-dark",
)
SCENARIO_IDS_WINDOWS = (
    "installed-full-exercise",
    "installed-stale-path",
) + SCENARIO_IDS_LINUX[1:]

THEME_LIGHT = "Light Modern"
THEME_DARK = "Dark Modern"

BAD_CRLF_TEXT = 'fn main():\r\n    print("\u00e9\U0001f600") @\r\n'

THEME_FIXTURE = '''# Syntax-rich fixture for visible theme evidence (installed probe).
struct Point:
    x: int = 0
    y: int = 0

enum Colour:
    Red
    Green(int)

fn describe(point: Point) -> int:
    # A comment the grammar must colour as a comment.
    let label = "theme \\"quoted\\" text"
    var total = point.x + point.y
    if total >= 10:
        print(label)
    else if total == 0:
        print("zero")
    while total < 3:
        total += 1
    match Colour.Green(7):
        case Colour.Green(value):
            print(value)
        case Colour.Red:
            print(0)
    return total

test "theme fixture parses":
    assert describe(Point { x: 1, y: 2 }) == 3
'''


def fail(message: str) -> NoReturn:
    raise SystemExit(f"installed_hosts.py: {message}")


def now_iso() -> str:
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def read_json(path: Path) -> dict | None:
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None
    return data if isinstance(data, dict) else None


def write_json_atomic(path: Path, payload: dict) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    tmp = path.with_name(path.name + ".tmp")
    tmp.write_text(json.dumps(payload, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    tmp.replace(path)


# ---------------------------------------------------------------------------
# Pure parsing / validation helpers (unit-tested)
# ---------------------------------------------------------------------------


def validate_sha256(value: str, what: str) -> str:
    lowered = value.strip().lower()
    if not SHA256_RE.fullmatch(lowered):
        raise ValueError(f"{what} must be a 64-character lowercase SHA-256 hex digest: {value!r}")
    return lowered


def validate_source_sha(value: str) -> str:
    lowered = value.strip().lower()
    if not SHA_RE.fullmatch(lowered):
        raise ValueError(f"source SHA must be a 40-character git SHA: {value!r}")
    return lowered


def parse_sha256sums(text: str) -> dict[str, str]:
    """Parse a SHA256SUMS.txt manifest ('<sha256>  <name>' lines)."""
    entries: dict[str, str] = {}
    for line in text.splitlines():
        if line == "":
            continue
        match = CHECKSUM_LINE_RE.fullmatch(line)
        if match is None:
            raise ValueError(f"malformed checksum manifest line: {line!r}")
        digest, name = match.groups()
        if name in entries:
            raise ValueError(f"duplicate checksum manifest entry for {name!r}")
        entries[name] = digest
    if not entries:
        raise ValueError("checksum manifest is empty")
    return entries


def verify_file_sha256(path: Path, expected: str, what: str) -> str:
    expected = validate_sha256(expected, what)
    if not path.is_file():
        raise ValueError(f"missing {what} file: {path}")
    observed = early.sha256_file(path)
    if observed != expected:
        raise ValueError(
            f"{what} SHA-256 mismatch for {path.name}: observed {observed}, expected {expected}"
        )
    return observed


def parse_cli_archive_name(name: str) -> tuple[str, str]:
    """Return (version, platform label) for a release archive file name."""
    for label, info in PLATFORM_INFO.items():
        prefix = "yom-v"
        suffix = f"-{label}{info['suffix']}"
        if name.startswith(prefix) and name.endswith(suffix):
            version = name[len(prefix) : -len(suffix)]
            if VERSION_RE.fullmatch(version):
                return version, label
            raise ValueError(f"release archive version is malformed: {name!r}")
    raise ValueError(f"not a recognised candidate CLI archive name: {name!r}")


def parse_vsix_name(name: str) -> str:
    match = re.fullmatch(r"yom-([0-9A-Za-z.-]+)\.vsix", name)
    if match is None or not VERSION_RE.fullmatch(match.group(1)):
        raise ValueError(f"not a recognised candidate VSIX name: {name!r}")
    return match.group(1)


def validate_member_name(name: str) -> None:
    """Reject absolute/traversal/drive archive members (pure)."""
    if not name or "\0" in name:
        raise ValueError(f"unsafe archive member: {name!r}")
    if re.match(r"^[A-Za-z]:", name) or name.startswith(("/", "\\")):
        raise ValueError(f"unsafe archive member: {name!r}")
    parts = PurePosixPath(name.replace("\\", "/")).parts
    if any(part == ".." for part in parts):
        raise ValueError(f"unsafe archive member: {name!r}")


def safe_member_destination(destination: Path, name: str) -> Path:
    validate_member_name(name)
    dest_root = destination.resolve()
    target = (dest_root / Path(*PurePosixPath(name).parts)).resolve()
    if target != dest_root and dest_root not in target.parents:
        raise ValueError(f"archive member escapes destination: {name!r}")
    return target


def extract_zip_safe(archive: Path, destination: Path) -> None:
    destination.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(archive) as handle:
        for info in handle.infolist():
            validate_member_name(info.filename)
            file_type = (info.external_attr >> 16) & 0o170000
            if file_type == 0o120000:
                raise ValueError(f"symlink member is not allowed: {info.filename!r}")
            safe_member_destination(destination, info.filename)
        handle.extractall(destination)


def extract_tar_gz_safe(archive: Path, destination: Path) -> None:
    destination.mkdir(parents=True, exist_ok=True)
    with tarfile.open(archive, "r:gz") as handle:
        members = handle.getmembers()
        for member in members:
            validate_member_name(member.name)
            if member.issym() or member.islnk() or member.isdev():
                raise ValueError(f"link/device tar member is not allowed: {member.name!r}")
            if not (member.isfile() or member.isdir()):
                raise ValueError(f"unsupported tar member type: {member.name!r}")
            safe_member_destination(destination, member.name)
        for member in members:
            target = safe_member_destination(destination, member.name)
            if member.isdir():
                target.mkdir(parents=True, exist_ok=True)
                continue
            target.parent.mkdir(parents=True, exist_ok=True)
            source = handle.extractfile(member)
            if source is None:
                raise ValueError(f"tar member has no readable content: {member.name!r}")
            data = source.read()
            target.write_bytes(data)
            if "/bin/" in f"/{member.name}" or member.name.rsplit("/", 1)[-1].startswith("yom"):
                target.chmod(0o755)


def extract_archive(archive: Path, destination: Path, platform_label: str) -> None:
    suffix = PLATFORM_INFO[platform_label]["suffix"]
    if not archive.name.endswith(suffix):
        raise ValueError(f"archive {archive.name!r} does not match {platform_label} suffix {suffix!r}")
    if suffix == ".zip":
        extract_zip_safe(archive, destination)
    else:
        extract_tar_gz_safe(archive, destination)


def find_package_root(extract_dir: Path, version: str, platform_label: str) -> Path:
    expected = f"yom-v{version}-{platform_label}"
    roots = sorted(entry for entry in extract_dir.iterdir() if entry.is_dir())
    if len(roots) != 1 or roots[0].name != expected:
        raise ValueError(
            f"archive must contain exactly one top-level directory {expected!r}, "
            f"found {[p.name for p in roots]}"
        )
    return roots[0]


def verify_package_layout(root: Path, platform_label: str, version: str) -> dict:
    binary_name = PLATFORM_INFO[platform_label]["binary"]
    required = [
        "VERSION",
        f"bin/{binary_name}",
        "examples/hello.yom",
        "runtime/yom_runtime.c",
    ]
    required += [f"examples/core/{name}" for name in CORE_EXAMPLE_NAMES]
    missing = [rel for rel in required if not (root / Path(*rel.split("/"))).is_file()]
    if missing:
        raise ValueError(f"candidate CLI package is missing required file(s): {missing}")
    version_text = (root / "VERSION").read_text(encoding="utf-8")
    if version_text.strip() != version:
        raise ValueError(
            f"candidate VERSION file {version_text.strip()!r} != expected version {version!r}"
        )
    core_dir = root / "examples" / "core"
    discovered = sorted(p.name for p in core_dir.glob("*.yom"))
    if discovered != sorted(CORE_EXAMPLE_NAMES):
        raise ValueError(
            f"candidate examples/core must contain exactly the seven Core programs, found {discovered}"
        )
    return {"versionFile": version_text.strip(), "coreExamples": discovered}


def read_vsix_identity(vsix_path: Path) -> dict:
    """Read publisher/name/version from extension/package.json inside a VSIX."""
    if not vsix_path.is_file():
        raise ValueError(f"missing VSIX file: {vsix_path}")
    try:
        with zipfile.ZipFile(vsix_path) as handle:
            raw = handle.read("extension/package.json")
    except (zipfile.BadZipFile, KeyError) as error:
        raise ValueError(f"VSIX does not contain a readable extension/package.json: {error}") from error
    try:
        pkg = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise ValueError(f"VSIX package.json is not valid UTF-8 JSON: {error}") from error
    if not isinstance(pkg, dict):
        raise ValueError("VSIX package.json top level must be an object")
    identity = {
        "publisher": pkg.get("publisher"),
        "name": pkg.get("name"),
        "version": pkg.get("version"),
    }
    if identity["publisher"] != "yom-language" or identity["name"] != "yom":
        raise ValueError(f"VSIX identity is not yom-language.yom: {identity!r}")
    if not isinstance(identity["version"], str) or not VERSION_RE.fullmatch(identity["version"]):
        raise ValueError(f"VSIX version is malformed: {identity!r}")
    return identity


def normalize_path_for_compare(value: str, host: str) -> str:
    normalized = os.path.normpath(value.strip())
    return normalized.lower() if host == "windows" else normalized


def paths_equal(left: str, right: str, host: str) -> bool:
    return normalize_path_for_compare(left, host) == normalize_path_for_compare(right, host)


def linux_path_with_bin(current: str, bin_dir: Path) -> str:
    target = bin_dir.as_posix()
    kept = [e for e in early.path_entries(current) if e.rstrip("/") != target.rstrip("/")]
    return os.pathsep.join([target, *kept])


def select_latest_artifact(names: list[str], prefix: str) -> str:
    """Pick the highest-attempt artifact name under prefix (no assumed attempt)."""
    candidates = [name for name in names if name.startswith(prefix)]
    if not candidates:
        raise ValueError(f"no artifact named with prefix {prefix!r}; found {sorted(names)}")
    def attempt_of(name: str) -> int:
        match = re.search(r"([0-9]+)$", name[len(prefix) :])
        return int(match.group(1)) if match else 0
    best_attempt = max(attempt_of(name) for name in candidates)
    best = [name for name in candidates if attempt_of(name) == best_attempt]
    if len(best) != 1:
        raise ValueError(f"ambiguous artifacts for prefix {prefix!r}: {best}")
    return best[0]


def parse_gh_artifacts(payload: object) -> list[str]:
    if not isinstance(payload, dict) or not isinstance(payload.get("artifacts"), list):
        raise ValueError("gh artifacts payload must be an object with an artifacts list")
    names = []
    for entry in payload["artifacts"]:
        if not isinstance(entry, dict):
            continue
        name = entry.get("name")
        if isinstance(name, str) and entry.get("expired") is not True:
            names.append(name)
    return names


def parse_gh_run_view(payload: object, expected_sha: str) -> dict:
    if not isinstance(payload, dict):
        raise ValueError("gh run view payload must be a JSON object")
    head_sha = payload.get("headSha")
    if not isinstance(head_sha, str) or head_sha.lower() != expected_sha.lower():
        raise ValueError(
            f"candidate run headSha {head_sha!r} does not equal expected SHA {expected_sha.lower()!r}"
        )
    if payload.get("status") != "completed" or payload.get("conclusion") != "success":
        raise ValueError(
            f"candidate run is not a completed success: status={payload.get('status')!r} "
            f"conclusion={payload.get('conclusion')!r}"
        )
    return {
        "headSha": head_sha.lower(),
        "url": payload.get("url"),
        "workflowName": payload.get("workflowName"),
        "status": payload.get("status"),
        "conclusion": payload.get("conclusion"),
    }


def is_png_bytes(data: bytes) -> bool:
    return data[:8] == b"\x89PNG\r\n\x1a\n"


def windows_capture_script() -> str:
    return (
        "Add-Type -AssemblyName System.Drawing\n"
        "Add-Type -AssemblyName System.Windows.Forms\n"
        "$bounds = [System.Windows.Forms.SystemInformation]::VirtualScreen\n"
        "$bitmap = New-Object System.Drawing.Bitmap $bounds.Width, $bounds.Height\n"
        "$graphics = [System.Drawing.Graphics]::FromImage($bitmap)\n"
        "$graphics.CopyFromScreen($bounds.X, $bounds.Y, 0, 0, $bitmap.Size)\n"
        "$bitmap.Save($args[0], [System.Drawing.Imaging.ImageFormat]::Png)\n"
        "$graphics.Dispose()\n"
        "$bitmap.Dispose()\n"
    )


# ---------------------------------------------------------------------------
# Classification helpers (pure; facts come from the probe/harness)
# ---------------------------------------------------------------------------


def _diag_list(value: object) -> list:
    return value if isinstance(value, list) else []


def command_clean(result: object) -> bool:
    if not isinstance(result, dict):
        return False
    return (
        result.get("attempted") is True
        and result.get("cancelled") is False
        and not result.get("error")
        and result.get("timedOut") is False
        and result.get("resultDiagnostics") == 0
        and result.get("parseError") is not True
        and result.get("diagnostics") == []
    )


def command_cancelled_clean(result: object) -> bool:
    if not isinstance(result, dict):
        return False
    return (
        result.get("attempted") is True
        and result.get("cancelled") is True
        and result.get("timedOut") is False
        and not result.get("error")
        and result.get("diagnostics") == []
        and result.get("stdout") in (None, "")
    )


def exact_e1001(diagnostics: object) -> bool:
    diags = _diag_list(diagnostics)
    if len(diags) != 1:
        return False
    diag = diags[0]
    return (
        isinstance(diag, dict)
        and diag.get("code") == "E1001"
        and diag.get("startLine") == 1
        and diag.get("startCharacter") == 17
        and diag.get("endLine") == 1
        and diag.get("endCharacter") == 18
    )


def _path_parts(value: str) -> list[str]:
    return [part for part in re.split(r"[\\/]+", value) if part]


def installed_identity_ok(facts: dict, expected_vsix_version: str) -> bool:
    """Installed VSIX identity/version/path, never a checkout extension path."""
    ext = facts.get("yomExtension")
    if not isinstance(ext, dict):
        return False
    if ext.get("id") != YOM_EXTENSION_ID:
        return False
    if ext.get("version") != expected_vsix_version:
        return False
    ext_path = ext.get("extensionPath")
    if not isinstance(ext_path, str) or not ext_path:
        return False
    parts = [part.lower() for part in _path_parts(ext_path)]
    if "extensions" not in parts:
        return False
    tail = parts[-2:] if len(parts) >= 2 else parts
    if tail == ["editors", "vscode"]:
        return False
    probe = facts.get("probeExtension")
    if not isinstance(probe, dict) or "extensions" not in [
        part.lower() for part in _path_parts(str(probe.get("extensionPath") or ""))
    ]:
        return False
    return True


def host_facts_ok(facts: dict) -> bool:
    return bool(facts.get("vscodeVersion")) and facts.get("yomLanguageRegistered") is True


def command_linker_failed(result: object) -> bool:
    if not isinstance(result, dict):
        return False
    combined = f"{result.get('stderr') or ''}\n{result.get('stdout') or ''}"
    return (
        result.get("attempted") is True and result.get("cancelled") is False
        and result.get("exitCode") == 1 and "E0106" in combined
    )


def invocation_is_check_only(invocations: object) -> bool:
    if not isinstance(invocations, list) or not invocations:
        return False
    for argv in invocations:
        if not isinstance(argv, list) or len(argv) < 2 or argv[1] != "check":
            return False
    return True


def full_exercise_reasons(facts: dict, harness_facts: dict, expected_vsix_version: str) -> list[str]:
    reasons: list[str] = []
    if not installed_identity_ok(facts, expected_vsix_version):
        reasons.append("installed Yom extension identity/version/extensionPath mismatch")
    if not host_facts_ok(facts):
        reasons.append("VS Code version or yom language registration missing")
    commands = facts.get("yomCommands") or []
    for command in ("yom.check", "yom.run", "yom.build", "yom.test"):
        if command not in commands:
            reasons.append(f"command {command} is not registered")
    if facts.get("processPathHasYomBin") is not True:
        reasons.append("refreshed PATH does not contain the Yom bin directory")
    if facts.get("isTrusted") is not True:
        reasons.append("full-exercise workspace is not trusted")
    main = facts.get("main") or {}
    if main.get("languageId") != "yom" or not command_clean(main.get("check")):
        reasons.append("new-project src/main.yom did not open as yom or check cleanly")
    if facts.get("hello", {}).get("languageId") != "yom":
        reasons.append("examples/hello.yom did not open as yom")
    if not command_clean(facts.get("helloCleanCheck")):
        reasons.append("examples/hello.yom clean check failed")
    if not exact_e1001((facts.get("badCheck") or {}).get("diagnostics")):
        reasons.append("CRLF+Unicode bad fixture did not produce exactly E1001 at [1,17)-[1,18)")
    live = facts.get("liveSave") or {}
    if not (live.get("cleared") is True and live.get("returned") is True
            and exact_e1001(live.get("diagnostics")) and live.get("skipped") is True
            and live.get("invocationsSince") == []):
        reasons.append("live diagnostics did not track edits and suppress duplicate save commands")
    correction = facts.get("correctionSave") or {}
    if correction.get("cleared") is not True or _diag_list(correction.get("diagnosticsAfter")) != []:
        reasons.append("correcting the @ error and saving did not clear diagnostics")
    if not invocation_is_check_only(correction.get("invocationsSince")):
        reasons.append("correction save did not run check only (save-triggered check evidence)")
    run = facts.get("run") or {}
    if not (
        run.get("attempted") is True
        and run.get("cancelled") is not True
        and run.get("exitCode") == 0
        and run.get("stdout") == HELLO_STDOUT
    ):
        reasons.append("explicit Run did not print Yom three times with exit 0")
    test = facts.get("test") or {}
    if not (
        test.get("attempted") is True
        and test.get("cancelled") is not True
        and test.get("exitCode") == 0
        and "addition" in (test.get("stdout") or "")
    ):
        reasons.append("explicit Test did not pass the addition test")
    build = facts.get("build") or {}
    if not (
        build.get("attempted") is True
        and build.get("cancelled") is not True
        and build.get("exitCode") == 0
        and build.get("outputPath")
        and build.get("artifactExists") is True
    ):
        reasons.append("explicit Build did not succeed or returned no existing output path")
    built_run = harness_facts.get("builtDirectRun") or {}
    if not (built_run.get("exitCode") == 0 and built_run.get("stdout") == HELLO_STDOUT):
        reasons.append("directly launching the built executable did not print Yom three times")
    env_initial = harness_facts.get("envInitial") or {}
    if env_initial:
        if env_initial.get("host") == "windows":
            if env_initial.get("clOnPath"):
                reasons.append("Build environment unexpectedly has cl.exe on PATH (developer shell)")
            if env_initial.get("includePresent") or env_initial.get("libPresent"):
                reasons.append("Build environment unexpectedly carries INCLUDE/LIB (developer shell)")
        elif env_initial.get("host") == "linux":
            if not env_initial.get("ccOnPath"):
                reasons.append("Linux Build environment has no cc on PATH")
    core = facts.get("coreExamples") or []
    core_names = sorted(entry.get("name") for entry in core if isinstance(entry, dict))
    if core_names != sorted(CORE_EXAMPLE_NAMES):
        reasons.append(f"installed Core examples mismatch: {core_names}")
    else:
        for entry in core:
            if entry.get("languageId") != "yom" or not command_clean(entry.get("check")):
                reasons.append(f"Core example {entry.get('name')} did not open as yom/check clean")
    snippet = facts.get("snippet") or {}
    if not (
        snippet.get("providerFound") is True
        and snippet.get("inserted") is True
        and "else if true:" in (snippet.get("text") or "")
    ):
        reasons.append("Yom snippet was not inserted from the provider")
    indentation = facts.get("indentation") or {}
    if not (
        indentation.get("insertSpaces") is True
        and indentation.get("tabSize") == 4
        and indentation.get("newLineText") == "    "
    ):
        reasons.append("four-space indentation did not win over tab-preferring user settings")
    save_check = facts.get("saveCheck") or {}
    if save_check.get("diagnosticReturned") is not True:
        reasons.append("save-triggered check did not return E1001 after re-breaking the file")
    if not invocation_is_check_only(save_check.get("invocationsSince")):
        reasons.append("save phase invoked something other than check (implicit run/build/test?)")
    return reasons


def missing_linker_reasons(facts: dict, expected_vsix_version: str) -> list[str]:
    reasons: list[str] = []
    if not installed_identity_ok(facts, expected_vsix_version):
        reasons.append("installed Yom extension identity/version/extensionPath mismatch")
    if not command_clean(facts.get("checkBefore")):
        reasons.append("Check did not succeed with YOM_CC absent")
    if not command_linker_failed(facts.get("run")):
        reasons.append("Run with missing linker did not exit 1 with E0106")
    build = facts.get("build") or {}
    if not command_linker_failed(build):
        reasons.append("Build with YOM_CC absent did not exit 1 with E0106")
    if not build.get("outputPath"):
        reasons.append("failed Build returned no output path to prove absence of an artifact")
    if build.get("artifactExists") is not False:
        reasons.append("failed Build left a build artifact behind")
    for key in ("checkBefore", "run", "build", "test"):
        result = facts.get(key) or {}
        if _diag_list(result.get("diagnostics")) != []:
            reasons.append(f"{key} left Problems diagnostics behind")
    if not command_linker_failed(facts.get("test")):
        reasons.append("Test with missing linker did not exit 1 with E0106")
    if not command_clean(facts.get("checkAfter")):
        reasons.append("Check did not recover after the missing-linker failures")
    return reasons


def scenario_reasons(scenario_id: str, facts: dict, harness_facts: dict, expected_vsix_version: str) -> list[str]:
    if scenario_id == "installed-full-exercise":
        return full_exercise_reasons(facts, harness_facts, expected_vsix_version)
    reasons: list[str] = []
    if not installed_identity_ok(facts, expected_vsix_version):
        reasons.append("installed Yom extension identity/version/extensionPath mismatch")
    if not host_facts_ok(facts):
        reasons.append("VS Code version or yom language registration missing")
    commands = facts.get("yomCommands") or []
    if scenario_id == "installed-stale-path":
        if facts.get("processPathHasYomBin") is not False:
            reasons.append("stale-PATH scenario process PATH unexpectedly contains the Yom bin")
        if not command_clean(facts.get("staleCheck")):
            reasons.append("stale-PATH Check did not find the per-user CLI and check clean")
    elif scenario_id == "installed-valid-override":
        if not command_clean(facts.get("overrideCheck")):
            reasons.append("valid user override Check did not succeed")
        expected_cli = harness_facts.get("expectedOverrideCliPath")
        cli = facts.get("cliPath") or {}
        host = harness_facts.get("host", "windows")
        observed = [cli.get("globalValue"), cli.get("machineValue")]
        if expected_cli and not any(
            isinstance(value, str) and paths_equal(value, expected_cli, host) for value in observed
        ):
            reasons.append("observed yom.cliPath setting does not name the override executable")
    elif scenario_id == "installed-missing-cli":
        if not command_cancelled_clean(facts.get("missingCheck")):
            reasons.append("missing-CLI Check did not cancel with no diagnostics")
    elif scenario_id == "installed-missing-linker":
        reasons.extend(missing_linker_reasons(facts, expected_vsix_version))
        # identity/host failures already appended above would duplicate;
        # missing_linker_reasons re-checks identity, so drop its duplicate.
        deduped: list[str] = []
        for reason in reasons:
            if reason not in deduped:
                deduped.append(reason)
        reasons = deduped
    elif scenario_id == "installed-untrusted":
        if facts.get("isTrusted") is not False:
            reasons.append("Restricted Mode scenario workspace is unexpectedly trusted")
        if facts.get("languageId") != "yom":
            reasons.append("yom language is not recognised in Restricted Mode")
        if not command_cancelled_clean(facts.get("check")):
            reasons.append("Restricted Mode Check did not cancel with no diagnostics")
        run = facts.get("run") or {}
        if not (
            run.get("attempted") is True
            and run.get("cancelled") is True
            and _diag_list(run.get("diagnostics")) == []
            and run.get("stdout") in (None, "")
        ):
            reasons.append("Restricted Mode Run did not cancel with no output/diagnostics")
    elif scenario_id == "installed-save-failure":
        attempts = facts.get("attempts") or {}
        for kind in ("check", "run", "build", "test"):
            attempt = attempts.get(kind) or {}
            if not (
                command_cancelled_clean(attempt)
                and attempt.get("stillDirty") is True
                and attempt.get("diskUnchanged") is True
            ):
                reasons.append(f"failed-save {kind} did not cancel cleanly leaving disk/dirty state intact")
        if facts.get("diskUnchanged") is not True or facts.get("stillDirty") is not True:
            reasons.append("failed-save source changed on disk or lost its dirty state")
        if _diag_list(facts.get("diagnostics")) != []:
            reasons.append("failed-save scenario left diagnostics behind")
    elif scenario_id == "installed-uninstall-reinstall":
        # Handled by the dedicated classifier below; this branch is kept
        # unreachable because run_installed merges phase facts itself.
        reasons.append("uninstall/reinstall must use classify_uninstall")
    elif scenario_id in ("installed-theme-light", "installed-theme-dark"):
        expected_theme = THEME_LIGHT if scenario_id.endswith("light") else THEME_DARK
        if facts.get("colorTheme") != expected_theme:
            reasons.append(f"theme setting is {facts.get('colorTheme')!r}, expected {expected_theme!r}")
        theme_file = facts.get("themeFile") or {}
        if facts.get("languageId") != "yom" or theme_file.get("languageId") != "yom":
            reasons.append("syntax-rich theme fixture did not open as yom")
        shot = harness_facts.get("screenshot") or {}
        if shot.get("captured") is not True:
            reasons.append(
                "screenshot capture unavailable (gap reported, no visual evidence claimed): "
                + str(shot.get("error") or "no capture result")
            )
        elif not shot.get("sha256") or not int(shot.get("sizeBytes") or 0) > 0:
            reasons.append("captured screenshot has no recorded hash/size")
    else:
        reasons.append(f"unknown installed scenario: {scenario_id}")
    return reasons


def classify_uninstall(facts: dict, harness_facts: dict, expected_vsix_version: str) -> list[str]:
    reasons: list[str] = []
    before = facts.get("before") or {}
    if not installed_identity_ok(before, expected_vsix_version):
        reasons.append("pre-uninstall installed identity mismatch")
    if not command_clean(before.get("check")):
        reasons.append("pre-uninstall Check did not succeed")
    uninstall = harness_facts.get("uninstall") or {}
    if uninstall.get("exitCode") != 0:
        reasons.append(f"code --uninstall-extension failed: exit {uninstall.get('exitCode')!r}")
    gone = facts.get("afterUninstall") or {}
    if gone.get("yomExtensionPresent") is not False:
        reasons.append("Yom extension still present after uninstall")
    if gone.get("languageId") == "yom":
        reasons.append(".yom file still recognised as yom after uninstall")
    if "yom.check" in (gone.get("yomCommands") or []):
        reasons.append("Yom commands still registered after uninstall")
    after = facts.get("afterReinstall") or {}
    if not installed_identity_ok(after, expected_vsix_version):
        reasons.append("reinstalled extension identity mismatch")
    if not command_clean(after.get("check")):
        reasons.append("reinstalled Check did not succeed")
    return reasons


# ---------------------------------------------------------------------------
# Probe VSIX packaging (deterministic, stdlib only)
# ---------------------------------------------------------------------------


def build_probe_vsix(source_dir: Path, output: Path) -> dict:
    package_path = source_dir / "package.json"
    main_path = source_dir / "extension.js"
    if not package_path.is_file() or not main_path.is_file():
        raise ValueError(f"probe source is incomplete under {source_dir}")
    pkg = json.loads(package_path.read_text(encoding="utf-8"))
    name = pkg["name"]
    publisher = pkg["publisher"]
    version = pkg["version"]
    description = pkg.get("description", name)
    entries: dict[str, bytes] = {
        "extension/package.json": package_path.read_bytes(),
        "extension/extension.js": main_path.read_bytes(),
    }
    readme = source_dir / "README.md"
    assets = [("Microsoft.VisualStudio.Code.Manifest", "extension/package.json")]
    if readme.is_file():
        entries["extension/README.md"] = readme.read_bytes()
        assets.append(("Microsoft.VisualStudio.Code.Content.Details", "extension/README.md"))
    manifest_lines = [
        '<?xml version="1.0" encoding="utf-8"?>',
        '<PackageManifest Version="2.0.0" '
        'xmlns="http://schemas.microsoft.com/vsx/manifest/2011" '
        'xmlns:d="http://schemas.microsoft.com/vsx/manifest/2016">',
        "  <Metadata>",
        f"    <Identity Language=\"en-US\" Id={quoteattr(name)} "
        f"Version={quoteattr(version)} Publisher={quoteattr(publisher)} />",
        f"    <DisplayName>{escape(pkg.get('displayName', name))}</DisplayName>",
        f"    <Description xml:space=\"preserve\">{escape(description)}</Description>",
        "  </Metadata>",
        "  <Installation>",
        "    <InstallationTarget Id=\"Microsoft.VisualStudio.Code\" Version=\"[1.85.0, )\" />",
        "  </Installation>",
        "  <Dependencies />",
        "  <Assets>",
    ]
    for asset_type, asset_path in assets:
        manifest_lines.append(
            f"    <Asset Type={quoteattr(asset_type)} Path={quoteattr(asset_path)} Addressable=\"true\" />"
        )
    manifest_lines.extend(["  </Assets>", "</PackageManifest>"])
    entries["extension.vsixmanifest"] = ("\n".join(manifest_lines) + "\n").encode("utf-8")
    content_types = [
        '<?xml version="1.0" encoding="utf-8"?>',
        '<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">',
        '  <Default Extension="json" ContentType="application/json" />',
        '  <Default Extension="js" ContentType="application/javascript" />',
        '  <Default Extension="md" ContentType="text/markdown" />',
        '  <Default Extension="vsixmanifest" ContentType="text/xml" />',
        "</Types>",
    ]
    entries["[Content_Types].xml"] = ("\n".join(content_types) + "\n").encode("utf-8")
    output.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(output, mode="w", compression=zipfile.ZIP_STORED) as archive:
        for arc in sorted(entries):
            info = zipfile.ZipInfo(arc, date_time=FIXED_ZIP_DATE)
            info.compress_type = zipfile.ZIP_STORED
            info.create_system = 0
            info.external_attr = 0o600 << 16
            archive.writestr(info, entries[arc])
    return {
        "path": str(output),
        "sha256": early.sha256_file(output),
        "publisher": publisher,
        "name": name,
        "version": version,
    }


# ---------------------------------------------------------------------------
# fetch: candidate artifacts from completed runs (gh CLI, argv only)
# ---------------------------------------------------------------------------


def append_github_env(mapping: dict[str, str]) -> None:
    target = os.environ.get("GITHUB_ENV")
    if not target:
        return
    with open(target, "a", encoding="utf-8") as handle:
        for key, value in mapping.items():
            handle.write(f"{key}={value}\n")


def gh_json(args: list[str]) -> object:
    gh = shutil.which("gh")
    if not gh:
        raise ValueError("GitHub CLI 'gh' is not available on this runner")
    result = subprocess.run(
        [gh, *args],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=300,
    )
    if result.returncode != 0:
        detail = result.stderr.decode("utf-8", "replace").strip()[-2000:]
        raise ValueError(f"gh {' '.join(args)} failed (exit {result.returncode}): {detail}")
    try:
        return json.loads(result.stdout.decode("utf-8"))
    except ValueError as error:
        raise ValueError(f"gh {' '.join(args)} did not return JSON: {error}") from error


def gh_download(run_id: str, repo: str, artifact_name: str, destination: Path) -> None:
    gh = shutil.which("gh")
    if not gh:
        raise ValueError("GitHub CLI 'gh' is not available on this runner")
    destination.mkdir(parents=True, exist_ok=True)
    result = subprocess.run(
        [gh, "run", "download", run_id, "--repo", repo, "--name", artifact_name, "--dir", str(destination)],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=600,
    )
    if result.returncode != 0:
        detail = result.stderr.decode("utf-8", "replace").strip()[-2000:]
        raise ValueError(
            f"gh run download {run_id} --name {artifact_name} failed (exit {result.returncode}): {detail}"
        )


def find_one_file(root: Path, predicate, what: str) -> Path:
    found = sorted(p for p in root.rglob("*") if p.is_file() and predicate(p))
    if len(found) != 1:
        raise ValueError(f"expected exactly one {what} under {root}, found {[str(p) for p in found]}")
    return found[0]


def fetch_candidate(args: argparse.Namespace) -> int:
    try:
        expected_sha = validate_source_sha(args.expected_sha)
        if not RUN_ID_RE.fullmatch(args.cli_run_id or ""):
            fail("installed mode requires a numeric --cli-run-id (release.yml run)")
        if not RUN_ID_RE.fullmatch(args.vsix_run_id or ""):
            fail("installed mode requires a numeric --vsix-run-id (package-vsix.yml run)")
        repo = args.repo or os.environ.get("GITHUB_REPOSITORY") or ""
        if "/" not in repo:
            fail("--repo must be owner/repo (or set GITHUB_REPOSITORY)")
        platform_label = args.platform
        dest = args.dest.resolve()
        dest.mkdir(parents=True, exist_ok=True)

        cli_view = parse_gh_run_view(
            gh_json(["run", "view", args.cli_run_id, "--repo", repo,
                     "--json", "headSha,url,workflowName,status,conclusion"]),
            expected_sha,
        )
        vsix_view = parse_gh_run_view(
            gh_json(["run", "view", args.vsix_run_id, "--repo", repo,
                     "--json", "headSha,url,workflowName,status,conclusion"]),
            expected_sha,
        )
        cli_artifacts = parse_gh_artifacts(
            gh_json(["api", f"repos/{repo}/actions/runs/{args.cli_run_id}/artifacts?per_page=100"])
        )
        vsix_artifacts = parse_gh_artifacts(
            gh_json(["api", f"repos/{repo}/actions/runs/{args.vsix_run_id}/artifacts?per_page=100"])
        )
        cli_artifact = select_latest_artifact(cli_artifacts, f"yom-release-{platform_label}-")
        checksums_artifact = select_latest_artifact(cli_artifacts, "yom-release-checksums-")
        vsix_artifact = select_latest_artifact(vsix_artifacts, "yom-vsix-provisional-")

        gh_download(args.cli_run_id, repo, cli_artifact, dest / "cli-artifact")
        gh_download(args.cli_run_id, repo, checksums_artifact, dest / "cli-checksums")
        gh_download(args.vsix_run_id, repo, vsix_artifact, dest / "vsix-artifact")

        suffix = PLATFORM_INFO[platform_label]["suffix"]
        cli_archive = find_one_file(
            dest / "cli-artifact",
            lambda p: parse_cli_archive_name(p.name)[1] == platform_label
            if _looks_like_cli_archive(p.name)
            else False,
            f"{platform_label} CLI archive",
        )
        cli_version, parsed_label = parse_cli_archive_name(cli_archive.name)
        if parsed_label != platform_label or not cli_archive.name.endswith(suffix):
            raise ValueError(f"CLI archive {cli_archive.name!r} does not match platform {platform_label}")
        release_sums_path = find_one_file(
            dest / "cli-checksums", lambda p: p.name == "SHA256SUMS.txt", "release SHA256SUMS.txt"
        )
        release_sums = parse_sha256sums(release_sums_path.read_text(encoding="utf-8"))
        if cli_archive.name not in release_sums:
            raise ValueError(f"release checksums do not name {cli_archive.name!r}")
        cli_sha256 = verify_file_sha256(cli_archive, release_sums[cli_archive.name], "CLI archive")

        vsix_path = find_one_file(dest / "vsix-artifact", lambda p: p.suffix == ".vsix", "candidate VSIX")
        vsix_version = parse_vsix_name(vsix_path.name)
        vsix_sums_path = find_one_file(
            dest / "vsix-artifact", lambda p: p.name == "SHA256SUMS.txt", "VSIX SHA256SUMS.txt"
        )
        vsix_sums = parse_sha256sums(vsix_sums_path.read_text(encoding="utf-8"))
        if vsix_path.name not in vsix_sums:
            raise ValueError(f"VSIX checksums do not name {vsix_path.name!r}")
        vsix_sha256 = verify_file_sha256(vsix_path, vsix_sums[vsix_path.name], "VSIX")
        vsix_identity = read_vsix_identity(vsix_path)
        if vsix_identity["version"] != vsix_version:
            raise ValueError(
                f"VSIX file name version {vsix_version!r} != package.json version {vsix_identity['version']!r}"
            )
        contents_paths = sorted((dest / "vsix-artifact").rglob("*.contents.json"))
        contents_version = None
        if len(contents_paths) == 1:
            contents = read_json(contents_paths[0]) or {}
            contents_version = ((contents.get("extension") or {}).get("version"))
            if contents_version is not None and contents_version != vsix_version:
                raise ValueError("VSIX contents manifest version does not match the VSIX file")

        manifest = {
            "schemaVersion": 1,
            "expectedSha": expected_sha,
            "repo": repo,
            "platform": platform_label,
            "version": cli_version,
            "vsixVersion": vsix_version,
            "cliRun": {"id": args.cli_run_id, **cli_view, "artifactName": cli_artifact},
            "vsixRun": {"id": args.vsix_run_id, **vsix_view, "artifactName": vsix_artifact},
            "checksumsArtifactName": checksums_artifact,
            "cliArchive": {
                "fileName": cli_archive.name,
                "path": str(cli_archive),
                "sha256": cli_sha256,
                "sizeBytes": cli_archive.stat().st_size,
            },
            "vsix": {
                "fileName": vsix_path.name,
                "path": str(vsix_path),
                "sha256": vsix_sha256,
                "sizeBytes": vsix_path.stat().st_size,
                "identity": vsix_identity,
                "contentsVersion": contents_version,
            },
            "generatedAt": now_iso(),
        }
        write_json_atomic(args.manifest.resolve(), manifest)
        append_github_env(
            {
                "CANDIDATE_CLI_ARCHIVE": str(cli_archive),
                "CANDIDATE_CLI_SHA256": cli_sha256,
                "CANDIDATE_VSIX_PATH": str(vsix_path),
                "CANDIDATE_VSIX_SHA256": vsix_sha256,
                "CANDIDATE_VERSION": cli_version,
                "CANDIDATE_VSIX_VERSION": vsix_version,
                "CANDIDATE_MANIFEST": str(args.manifest.resolve()),
            }
        )
        print(f"fetch cli_run={args.cli_run_id} headSha={cli_view['headSha']} url={cli_view['url']}")
        print(f"fetch vsix_run={args.vsix_run_id} headSha={vsix_view['headSha']} url={vsix_view['url']}")
        print(f"fetch version={cli_version} vsixVersion={vsix_version}")
        print(f"fetch cliArchive={cli_archive.name} sha256={cli_sha256}")
        print(f"fetch vsix={vsix_path.name} sha256={vsix_sha256}")
        print(f"fetch manifest={args.manifest.resolve()}")
        return 0
    except SystemExit:
        raise
    except Exception as error:  # fail closed with a readable reason
        print(f"installed_hosts.py fetch: {error}", file=sys.stderr)
        return 1


def _looks_like_cli_archive(name: str) -> bool:
    try:
        parse_cli_archive_name(name)
        return True
    except ValueError:
        return False


# ---------------------------------------------------------------------------
# run: strict installed-product qualification on one host
# ---------------------------------------------------------------------------


def base_scenario(scenario_id: str, kind: str, path_mode: str) -> dict:
    return {
        "id": scenario_id,
        "kind": kind,
        "profile": "installed",
        "pathMode": path_mode,
        "status": "missing",
        "classification": "harness-failure",
        "durationMs": None,
        "coldWarm": None,
        "expected": "",
        "observedSummary": "not run",
        "facts": {},
        "launch": {},
        "harnessFacts": {},
    }


def resolve_code_binary(launcher: Path) -> tuple[Path, str]:
    """Resolve a code launcher to the foreground VS Code binary (pure-ish)."""
    if not launcher.is_file():
        raise ValueError(f"VS Code executable not found: {launcher}")
    if launcher.suffix.lower() in (".cmd", ".bat"):
        sibling = launcher.resolve().parent.parent / "Code.exe"
        if not sibling.is_file():
            raise ValueError(
                f"Windows code launcher {launcher} has no sibling Code.exe at {sibling}"
            )
        return sibling, "windows code.cmd launcher sibling Code.exe"
    if sys.platform != "win32":
        try:
            head = launcher.read_bytes()[:64]
        except OSError:
            head = b""
        if head.startswith(b"#!"):
            sibling = launcher.resolve().parent.parent / "code"
            if sibling.is_file() and os.access(sibling, os.X_OK):
                return sibling, "POSIX bin/code sibling Electron binary"
    return launcher, "launcher used directly"


def resolve_code_cli(binary: Path) -> Path:
    root = binary.resolve().parent
    relative = "resources/app/out/cli.js"
    if (root / relative).is_file():
        return root / relative
    # Windows archive builds can place resources under a revision directory.
    matches = list(root.glob(f"*/{relative}"))
    if len(matches) != 1 or not matches[0].is_file():
        raise ValueError(f"expected one VS Code CLI under {root}, found {matches}")
    return matches[0]


def run_argv(
    command: list[str],
    *,
    cwd: Path,
    env: dict[str, str],
    timeout: int = 120,
    input_bytes: bytes | None = None,
) -> subprocess.CompletedProcess[bytes]:
    return subprocess.run(
        command,
        cwd=str(cwd),
        env=env,
        input=input_bytes,
        stdin=subprocess.DEVNULL if input_bytes is None else None,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=timeout,
    )


def tail_text(data: bytes, limit: int = 2000) -> str:
    return data.decode("utf-8", "replace")[-limit:]


def kill_process_tree(pid: int, host: str) -> None:
    if host == "windows":
        early.kill_tree(pid)
        return
    try:
        os.killpg(pid, 15)
    except (ProcessLookupError, PermissionError, OSError):
        try:
            os.kill(pid, 15)
        except (ProcessLookupError, PermissionError, OSError):
            pass


@contextmanager
def ensure_display():
    """Start Xvfb on a headless Linux host; always clean it up."""
    if sys.platform == "win32" or os.environ.get("DISPLAY"):
        yield os.environ.get("DISPLAY")
        return
    xvfb = shutil.which("Xvfb")
    if not xvfb:
        yield None
        return
    display = ":99"
    process = subprocess.Popen(
        [xvfb, display, "-screen", "0", "1920x1080x24", "-nolisten", "tcp"],
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
    )
    os.environ["DISPLAY"] = display
    try:
        time.sleep(1.5)
        if process.poll() is not None:
            yield None
        else:
            yield display
    finally:
        if process.poll() is None:
            try:
                process.terminate()
                process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                process.kill()
                process.wait(timeout=10)
        os.environ.pop("DISPLAY", None)
        if process.stdout is not None:
            try:
                process.stdout.close()
            except OSError:
                pass


def capture_screenshot(host: str, png_path: Path, env: dict[str, str], work_root: Path) -> dict:
    png_path.parent.mkdir(parents=True, exist_ok=True)
    result: dict = {
        "captured": False,
        "fileName": png_path.name,
        "path": str(png_path),
        "sha256": None,
        "sizeBytes": None,
        "error": None,
        "tool": None,
    }
    try:
        time.sleep(2)
        if host == "linux":
            tool = shutil.which("import", path=env.get("PATH", ""))
            result["tool"] = "imagemagick-import" if tool else None
            if not tool:
                raise ValueError("ImageMagick 'import' is not available on PATH")
            proc = run_argv([tool, "-window", "root", str(png_path)], cwd=work_root, env=env, timeout=60)
            if proc.returncode != 0:
                raise ValueError(f"import failed (exit {proc.returncode}): {tail_text(proc.stderr)}")
        else:
            result["tool"] = "powershell-system-drawing-copyfromscreen"
            powershell = shutil.which("powershell.exe") or shutil.which("powershell")
            if not powershell:
                raise ValueError("PowerShell is not available for screen capture")
            script = work_root / "capture-screen.ps1"
            script.write_text(windows_capture_script(), encoding="utf-8", newline="\n")
            proc = run_argv(
                [powershell, "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass",
                 "-File", str(script), str(png_path)],
                cwd=work_root, env=env, timeout=60,
            )
            if proc.returncode != 0:
                raise ValueError(f"PowerShell capture failed (exit {proc.returncode}): {tail_text(proc.stderr)}")
        data = png_path.read_bytes()
        if not is_png_bytes(data):
            raise ValueError("captured screenshot is not a PNG file")
        result["captured"] = True
        result["sha256"] = early.sha256_file(png_path)
        result["sizeBytes"] = len(data)
    except Exception as error:  # gap is reported in facts, never claimed as evidence
        result["error"] = f"{type(error).__name__}: {error}"
    return result


class InstalledRunner:
    def __init__(self, args: argparse.Namespace, state: dict) -> None:
        self.args = args
        self.state = state
        self.host = args.host
        self.platform_label = HOST_PLATFORM_LABEL[args.host]
        self.repo_root = Path(__file__).resolve().parents[3]
        self.work_root = args.work_dir.resolve()
        self.output_root = args.output.resolve().parent
        self.launch_count = 0
        self.code_launcher = args.code_executable
        self.code_binary: Path | None = None
        self.install_root: Path | None = None
        self.yom_binary: Path | None = None
        self.yom_bin_dir: Path | None = None
        self.probe_vsix: Path | None = None
        self.probe_info: dict = {}
        self.candidate_vsix_version = ""
        self.screenshot_dir = self.output_root / "screenshots"
        self.logs_dir = self.output_root / "logs"
        self.observations_dir = self.output_root / "runner-observations"

    # -- environment helpers -------------------------------------------------
    def initial_env_facts(self, env: dict[str, str]) -> dict:
        path_value = env.get("PATH", "")
        facts = {
            "host": self.host,
            "includePresent": "INCLUDE" in env,
            "libPresent": "LIB" in env,
        }
        if self.host == "windows":
            facts["clOnPath"] = shutil.which("cl.exe", path=path_value) is not None
            facts["ccOnPath"] = shutil.which("cc.exe", path=path_value) is not None
        else:
            facts["ccOnPath"] = shutil.which("cc", path=path_value) is not None
            facts["clOnPath"] = False
        return facts

    def refreshed_path(self, base_path: str) -> str:
        assert self.yom_bin_dir is not None
        if self.host == "windows":
            _existed, user_path = early.read_user_path()
            refreshed, _has = early.path_with_dir_from_user(base_path, user_path, self.yom_bin_dir)
            return refreshed
        return linux_path_with_bin(base_path, self.yom_bin_dir)

    def scenario_env(self, path_mode: str, extra: dict[str, str] | None = None) -> dict[str, str]:
        env = os.environ.copy()
        env.pop("YOM_CC", None)
        base_path = early.path_without_dir(env.get("PATH", ""), self.yom_bin_dir) if self.yom_bin_dir else env.get("PATH", "")
        if path_mode == "refreshed":
            env["PATH"] = self.refreshed_path(base_path)
        elif path_mode == "stale":
            env["PATH"] = base_path
        elif path_mode == "none":
            env["PATH"] = env.get("PATH", "")
        if extra:
            env.update(extra)
        return env

    # -- VS Code launches ------------------------------------------------------
    def extension_cli(self, profile: Path, env: dict[str, str], action: str, target: str):
        # Same entry point as bin/code and code.cmd. Running Electron directly
        # without Node mode opens the desktop and waits for the window to close.
        assert self.code_binary is not None
        cli = resolve_code_cli(self.code_binary)
        return run_argv(
            [str(self.code_binary), str(cli), action, target,
             f"--user-data-dir={profile / 'user-data'}", f"--extensions-dir={profile / 'extensions'}"],
            cwd=self.work_root, env={**env, "ELECTRON_RUN_AS_NODE": "1"},
            timeout=INSTALL_TIMEOUT_SECONDS,
        )

    def launch(
        self,
        *,
        scenario_id: str,
        profile_root: Path,
        env: dict[str, str],
        probe_env: dict[str, str],
        settings_extra: dict | None = None,
        workspace_dir: Path | None = None,
        install_candidate: bool = True,
        install_probe: bool = True,
        screenshot: bool = False,
        screenshot_name: str | None = None,
        keep_profile: bool = False,
        timeout_seconds: int | None = None,
    ) -> dict:
        timeout = timeout_seconds or self.args.launch_timeout_seconds
        user_data_dir = profile_root / "user-data"
        extensions_dir = profile_root / "extensions"
        settings_dir = user_data_dir / "User"
        settings_dir.mkdir(parents=True, exist_ok=True)
        extensions_dir.mkdir(parents=True, exist_ok=True)
        settings = {
            "telemetry.telemetryLevel": "off",
            "update.mode": "none",
            "extensions.autoUpdate": False,
            "window.restoreWindows": "none",
            "workbench.startupEditor": "none",
            "workbench.tips.enabled": False,
            # Deterministic trust for headless fresh profiles; the
            # untrusted scenario overrides both values explicitly.
            "security.workspace.trust.enabled": False,
            "security.workspace.trust.startupPrompt": "never",
            # Tab-preferring user settings: the [yom] contribution
            # defaults (insertSpaces/tabSize 4) must still win in .yom.
            "editor.insertSpaces": False,
            "editor.tabSize": 2,
        }
        if settings_extra:
            settings.update(settings_extra)
        (settings_dir / "settings.json").write_text(
            json.dumps(settings, indent=2) + "\n", encoding="utf-8", newline="\n"
        )
        installs: list[dict] = []
        assert self.code_binary is not None
        for label, vsix_path, wanted in (
            ("candidate", Path(self.args.vsix_path), install_candidate),
            ("probe", self.probe_vsix, install_probe),
        ):
            if not wanted:
                continue
            assert vsix_path is not None
            try:
                proc = self.extension_cli(profile_root, env, "--install-extension", str(vsix_path))
                if proc.returncode:
                    raise RuntimeError(f"{label} install: {tail_text(proc.stdout)} {tail_text(proc.stderr)}")
                installs.append({
                    "label": label,
                    "vsix": vsix_path.name,
                    "exitCode": proc.returncode,
                    "stdoutTail": tail_text(proc.stdout),
                    "stderrTail": tail_text(proc.stderr),
                })
            except Exception as error:
                raise RuntimeError(f"Cannot install {vsix_path.name}: {error}") from error

        self.observations_dir.mkdir(parents=True, exist_ok=True)
        observation_path = self.observations_dir / f"{scenario_id}.json"
        ready_path = self.observations_dir / f"{scenario_id}.ready"
        for stale in (observation_path, ready_path):
            try:
                stale.unlink()
            except OSError:
                pass
        self.logs_dir.mkdir(parents=True, exist_ok=True)
        log_path = self.logs_dir / f"{scenario_id}.log"

        launch_env = dict(env)
        launch_env.update(probe_env)
        launch_env["YOM_INSTALLED_OBSERVATION"] = str(observation_path)
        launch_env["YOM_INSTALLED_READY"] = str(ready_path)
        launch_env["YOM_INSTALLED_SCENARIO"] = probe_env.get("YOM_INSTALLED_SCENARIO", "")

        argv = [str(self.code_binary)]
        if workspace_dir is not None:
            argv.append(str(workspace_dir))
        argv += [
            f"--user-data-dir={user_data_dir}",
            f"--extensions-dir={extensions_dir}",
            "--disable-gpu",
            "--disable-telemetry",
            "--disable-crash-reporter",
        ]
        if self.host == "linux":
            argv.append("--no-sandbox")

        self.launch_count += 1
        cold_warm = "cold" if self.launch_count == 1 else "warm"
        started = time.monotonic()
        observation: dict | None = None
        timed_out = False
        screenshot_result: dict = {"captured": False, "fileName": None, "error": "not requested"}
        exited_at: float | None = None
        with log_path.open("wb") as log_handle:
            popen_kwargs: dict = {}
            if self.host == "linux":
                popen_kwargs["start_new_session"] = True
            process = subprocess.Popen(
                argv, env=launch_env, cwd=str(self.work_root),
                stdin=subprocess.DEVNULL, stdout=log_handle, stderr=subprocess.STDOUT,
                **popen_kwargs,
            )
            deadline = started + timeout
            while True:
                current = read_json(observation_path)
                if current is not None:
                    observation = current
                if screenshot:
                    if ready_path.is_file():
                        png = self.screenshot_dir / (screenshot_name or f"{scenario_id}.png")
                        screenshot_result = capture_screenshot(self.host, png, launch_env, self.work_root)
                        kill_process_tree(process.pid, self.host)
                        try:
                            process.wait(timeout=20)
                        except subprocess.TimeoutExpired:
                            pass
                        break
                if observation is not None and (
                    observation.get("status") == "error"
                    or (not screenshot and observation.get("status") == "complete")
                ):
                    kill_process_tree(process.pid, self.host)
                    try:
                        process.wait(timeout=10)
                    except subprocess.TimeoutExpired:
                        process.kill()
                    break
                if process.poll() is not None:
                    if exited_at is None:
                        exited_at = time.monotonic()
                    elif time.monotonic() - exited_at > 30:
                        observation = read_json(observation_path) or observation
                        break
                if time.monotonic() >= deadline:
                    timed_out = True
                    kill_process_tree(process.pid, self.host)
                    try:
                        process.wait(timeout=15)
                    except subprocess.TimeoutExpired:
                        pass
                    observation = read_json(observation_path) or observation
                    break
                time.sleep(0.25)
        duration_ms = round((time.monotonic() - started) * 1000)
        if not keep_profile:
            shutil.rmtree(user_data_dir, ignore_errors=True)
            shutil.rmtree(extensions_dir, ignore_errors=True)
        facts = (observation or {}).get("facts") or {}
        if isinstance(facts, dict) and facts.get("vscodeVersion") and not self.state["vscode"].get("version"):
            self.state["vscode"]["version"] = facts["vscodeVersion"]
            self.state["vscode"]["versionSource"] = "in-host installed probe vscode.version"
        return {
            "observation": observation,
            "timedOut": timed_out,
            "durationMs": duration_ms,
            "coldWarm": cold_warm,
            "logName": log_path.name,
            "runnerObservationName": observation_path.name,
            "installs": installs,
            "screenshot": screenshot_result,
            "extensionsDir": str(extensions_dir),
            "userDataDir": str(user_data_dir),
        }

    # -- scenario classification ---------------------------------------------
    def classify(self, scenario: dict, launch: dict, harness_facts: dict, expected: str) -> None:
        scenario["durationMs"] = launch.get("durationMs")
        scenario["coldWarm"] = launch.get("coldWarm")
        scenario["launch"] = {
            "logName": launch.get("logName"),
            "runnerObservationName": launch.get("runnerObservationName"),
            "timedOut": launch.get("timedOut"),
            "installs": launch.get("installs"),
            "screenshot": launch.get("screenshot"),
        }
        scenario["harnessFacts"] = harness_facts
        scenario["expected"] = expected
        observation = launch.get("observation")
        if observation is None:
            scenario["observedSummary"] = (
                "no probe observation was written"
                + (" (launch timed out)" if launch.get("timedOut") else " (VS Code exited early)")
            )
            install_failed = any(
                entry.get("exitCode") != 0 for entry in (launch.get("installs") or [])
            )
            scenario["classification"] = "unexpected-failure" if install_failed else "harness-failure"
            return
        facts = observation.get("facts") or {}
        scenario["facts"] = facts
        if harness_facts.get("screenshot") is None and launch.get("screenshot"):
            scenario["launch"]["screenshot"] = launch.get("screenshot")
            harness_facts = {**harness_facts, "screenshot": launch.get("screenshot")}
            scenario["harnessFacts"] = harness_facts
        if observation.get("status") != "complete":
            scenario["status"] = "failed"
            scenario["classification"] = "harness-failure"
            scenario["observedSummary"] = (
                f"probe reported an internal error: {(observation.get('error') or {}).get('message', 'unknown')}"
            )
            return
        scenario["status"] = "observed"
        failures = [entry.get("label") for entry in (launch.get("installs") or []) if entry.get("exitCode") != 0]
        reasons = scenario_reasons(scenario["id"], facts, harness_facts, self.candidate_vsix_version)
        if failures:
            reasons = [f"extension install failed for {failures}"] + reasons
        if launch.get("timedOut"):
            reasons = ["launch timed out"] + reasons
        if reasons:
            scenario["classification"] = "unexpected-failure"
            scenario["observedSummary"] = "; ".join(reasons)
        else:
            scenario["classification"] = "pass"
            scenario["observedSummary"] = "all strict expectations met"

    # -- main flow -------------------------------------------------------------
    def run(self) -> int:
        state = self.state
        windows_host = self.host == "windows"
        if windows_host and sys.platform != "win32":
            fail("--host windows requires native Windows")
        if not windows_host and sys.platform == "win32":
            fail("--host linux requires a Linux host")
        self.work_root.mkdir(parents=True, exist_ok=True)
        self.output_root.mkdir(parents=True, exist_ok=True)
        for directory in (self.logs_dir, self.screenshot_dir, self.observations_dir):
            directory.mkdir(parents=True, exist_ok=True)
        if self.work_root == self.repo_root or self.repo_root in self.work_root.parents:
            fail("--work-dir must be outside the source checkout")

        initial_env = self.initial_env_facts(os.environ.copy())
        state["host"] = {
            "platform": platform.platform(),
            "pythonVersion": sys.version.split()[0],
            "runnerName": os.environ.get("RUNNER_NAME"),
            "runnerOs": os.environ.get("RUNNER_OS"),
            "imageOs": os.environ.get("ImageOS"),
            "imageVersion": os.environ.get("ImageVersion"),
            "home": str(Path.home()),
            "initialEnv": initial_env,
        }
        server = os.environ.get("GITHUB_SERVER_URL", "https://github.com")
        repository = os.environ.get("GITHUB_REPOSITORY", "")
        run_id = os.environ.get("GITHUB_RUN_ID", "")
        state["workflow"] = {
            "runId": run_id or None,
            "runUrl": f"{server}/{repository}/actions/runs/{run_id}" if repository and run_id else None,
            "repository": repository or None,
            "jobSlug": os.environ.get("GITHUB_JOB"),
        }

        # Candidate identity: hashes and VSIX/CLI versions fail closed.
        try:
            cli_sha = verify_file_sha256(Path(self.args.cli_archive), self.args.cli_sha256, "CLI archive")
            vsix_sha = verify_file_sha256(Path(self.args.vsix_path), self.args.vsix_sha256, "VSIX")
            _version, parsed_label = parse_cli_archive_name(Path(self.args.cli_archive).name)
            if parsed_label != self.platform_label:
                raise ValueError(f"CLI archive platform {parsed_label} != host platform {self.platform_label}")
            if _version != self.args.expected_version:
                raise ValueError(f"CLI archive version {_version!r} != expected version {self.args.expected_version!r}")
            vsix_identity = read_vsix_identity(Path(self.args.vsix_path))
        except ValueError as error:
            scenario = base_scenario("candidate-identity", "candidate", "n/a")
            scenario["status"] = "failed"
            scenario["classification"] = "unexpected-failure"
            scenario["observedSummary"] = str(error)
            state["scenarios"].append(scenario)
            return 1
        self.candidate_vsix_version = vsix_identity["version"]
        candidate_identity = {
            "sourceSha": state["sourceSha"],
            "vsixSha256": vsix_sha,
            "cliVersion": self.args.expected_version,
            "vsixVersion": self.candidate_vsix_version,
        }
        state["candidate"] = {
            "cliArchive": {
                "name": Path(self.args.cli_archive).name,
                "path": str(Path(self.args.cli_archive)),
                "sha256Expected": validate_sha256(self.args.cli_sha256, "CLI archive"),
                "sha256Observed": cli_sha,
                "sizeBytes": Path(self.args.cli_archive).stat().st_size,
            },
            "vsix": {
                "name": Path(self.args.vsix_path).name,
                "path": str(Path(self.args.vsix_path)),
                "sha256Expected": validate_sha256(self.args.vsix_sha256, "VSIX"),
                "sha256Observed": vsix_sha,
                "sizeBytes": Path(self.args.vsix_path).stat().st_size,
                "identity": vsix_identity,
            },
            "identity": candidate_identity,
        }

        # VS Code binary resolution.
        try:
            self.code_binary, resolution_note = resolve_code_binary(self.code_launcher)
        except ValueError as error:
            scenario = base_scenario("vscode-discovery", "harness", "n/a")
            scenario["observedSummary"] = str(error)
            state["scenarios"].append(scenario)
            return 1
        state["vscode"] = {
            "launcher": str(self.code_launcher),
            "binary": str(self.code_binary),
            "resolution": resolution_note,
            "version": None,
            "versionSource": None,
        }

        # Extract + verify layout + manual per-user install.
        extract_dir = self.work_root / "extract"
        if extract_dir.exists():
            shutil.rmtree(extract_dir)
        try:
            extract_archive(Path(self.args.cli_archive), extract_dir, self.platform_label)
            package_root = find_package_root(extract_dir, self.args.expected_version, self.platform_label)
            layout = verify_package_layout(package_root, self.platform_label, self.args.expected_version)
        except (ValueError, OSError) as error:
            scenario = base_scenario("candidate-layout", "candidate", "n/a")
            scenario["status"] = "failed"
            scenario["classification"] = "unexpected-failure"
            scenario["observedSummary"] = f"candidate archive layout: {error}"
            state["scenarios"].append(scenario)
            return 1
        state["candidate"]["layout"] = layout

        if windows_host:
            local_app_data = os.environ.get("LOCALAPPDATA")
            if not local_app_data:
                fail("LOCALAPPDATA is not set; cannot model the per-user installation")
            self.install_root = Path(local_app_data) / "Programs" / "Yom"
        else:
            self.install_root = Path.home() / ".local" / "opt" / "yom"
        self.yom_bin_dir = self.install_root / "bin"
        binary_name = PLATFORM_INFO[self.platform_label]["binary"]
        self.yom_binary = self.yom_bin_dir / binary_name
        backup_root = self.work_root / "preexisting-yom-install"
        had_install = self.install_root.exists()
        original_path_existed, original_user_path = (False, "")
        user_path_changed = False
        state["cli"] = {
            "installRoot": str(self.install_root),
            "yomBinary": str(self.yom_binary),
            "preexistingInstallBackedUp": had_install,
            "userPathMode": "registry" if windows_host else "process PATH for refreshed launches",
        }
        try:
            with ensure_display() as display:
                exit_code = self._run_scenarios(
                    package_root=package_root,
                    backup_root=backup_root,
                    had_install=had_install,
                    display=display,
                    initial_env=initial_env,
                )
                return exit_code
        finally:
            # Lifecycle cleanup: restore pre-existing install/PATH.
            try:
                if windows_host and user_path_changed:
                    if original_path_existed:
                        early.write_user_path(original_user_path)
                    else:
                        early.delete_user_path()
            except OSError:
                pass
            if self.install_root is not None and self.install_root.exists():
                shutil.rmtree(self.install_root, ignore_errors=True)
            if backup_root.exists():
                backup_root.rename(self.install_root)

    def _run_scenarios(
        self,
        *,
        package_root: Path,
        backup_root: Path,
        had_install: bool,
        display: str | None,
        initial_env: dict,
    ) -> int:
        state = self.state
        # Re-read original user PATH before mutation (Windows registry).
        original_existed, original_user_path = (False, "")
        if self.host == "windows":
            original_existed, original_user_path = early.read_user_path()
        if had_install:
            if backup_root.exists():
                shutil.rmtree(backup_root) if backup_root.is_dir() else backup_root.unlink()
            assert self.install_root is not None
            self.install_root.rename(backup_root)
        assert self.install_root is not None and self.yom_binary is not None and self.yom_bin_dir is not None
        shutil.copytree(package_root, self.install_root)
        if not self.yom_binary.is_file():
            fail(f"manual installation did not produce {self.yom_binary}")
        if self.host == "linux":
            self.yom_binary.chmod(0o755)
        if self.host == "windows":
            entries_before = early.path_entries(original_user_path)
            target = early.normalized_dir(str(self.yom_bin_dir))
            had_bin = any(early.normalized_dir(e) == target for e in entries_before)
            state["cli"]["userPathHadBinBefore"] = had_bin
            if not had_bin:
                user_path = original_user_path
                if user_path:
                    user_path = f"{user_path}{os.pathsep}{self.yom_bin_dir}"
                else:
                    user_path = str(self.yom_bin_dir)
                early.write_user_path(user_path)
                # Recorded for the finally-restore in run(); the flag is
                # informational here because restore reads the recorded
                # originals at the end of this method via state.
                state["cli"]["userPathChanged"] = True
                state["cli"]["_originalUserPathExisted"] = original_existed
                state["cli"]["_originalUserPath"] = original_user_path
            existed_after, after_user_path = early.read_user_path()
            state["cli"]["userPathHasBinAfter"] = bool(
                existed_after
                and any(early.normalized_dir(e) == target for e in early.path_entries(after_user_path))
            )

        try:
            return self._scenarios_body(package_root, display, initial_env)
        finally:
            if self.host == "windows" and state["cli"].get("userPathChanged"):
                try:
                    if state["cli"].get("_originalUserPathExisted"):
                        early.write_user_path(str(state["cli"].get("_originalUserPath") or ""))
                    else:
                        early.delete_user_path()
                except OSError:
                    pass
                state["cli"].pop("_originalUserPathExisted", None)
                state["cli"].pop("_originalUserPath", None)

    def _scenarios_body(self, package_root: Path, display: str | None, initial_env: dict) -> int:
        state = self.state
        assert self.install_root is not None and self.yom_binary is not None and self.yom_bin_dir is not None

        # --- Direct installed-CLI sanity (absolute binary, refreshed env). ---
        refreshed_env = self.scenario_env("refreshed")
        if display and self.host == "linux":
            refreshed_env["DISPLAY"] = display
        direct = base_scenario("cli-direct", "cli", "refreshed")
        direct["expected"] = (
            f"--version prints 'yom {self.args.expected_version.split('-', 1)[0]}', "
            "installed hello.yom checks clean and runs Yom three times"
        )
        direct_root = self.work_root / "cli-direct"
        direct_root.mkdir(parents=True, exist_ok=True)
        hello_installed = self.install_root / "examples" / "hello.yom"
        try:
            resolved_yom = shutil.which("yom", path=refreshed_env.get("PATH", ""))
            version_proc = run_argv([str(self.yom_binary), "--version"], cwd=direct_root, env=refreshed_env)
            check_proc = run_argv([str(self.yom_binary), "check", str(hello_installed)], cwd=direct_root, env=refreshed_env)
            run_proc = run_argv([str(self.yom_binary), "run", str(hello_installed)], cwd=direct_root, env=refreshed_env)
            state["cli"]["yomVersionOutput"] = version_proc.stdout.decode("utf-8", "replace").strip()
            state["cli"]["pathResolvedYom"] = resolved_yom
            direct["facts"] = {
                "resolvedYom": resolved_yom,
                "versionExitCode": version_proc.returncode,
                "checkExitCode": check_proc.returncode,
                "runExitCode": run_proc.returncode,
                "runStdout": run_proc.stdout.decode("utf-8", "replace"),
            }
            expected_version_bytes = f"yom {self.args.expected_version.split('-', 1)[0]}\n".encode()
            path_ok = resolved_yom is not None and Path(resolved_yom).resolve() == self.yom_binary.resolve()
            if (
                version_proc.returncode == 0
                and version_proc.stdout == expected_version_bytes
                and check_proc.returncode == 0
                and check_proc.stdout == b""
                and check_proc.stderr == b""
                and run_proc.returncode == 0
                and run_proc.stdout == HELLO_STDOUT.encode()
                and path_ok
            ):
                direct["status"] = "observed"
                direct["classification"] = "pass"
                direct["observedSummary"] = "installed CLI version/check/run and PATH resolution match"
            else:
                direct["status"] = "observed"
                direct["classification"] = "unexpected-failure"
                direct["observedSummary"] = (
                    f"pathOk={path_ok} version={version_proc.stdout!r} checkExit={check_proc.returncode} "
                    f"run={run_proc.stdout!r} runExit={run_proc.returncode}"
                )
        except Exception as error:
            direct["status"] = "failed"
            direct["classification"] = "unexpected-failure"
            direct["observedSummary"] = f"direct CLI invocation failed: {error}"
        state["scenarios"].append(direct)

        # --- Fixtures outside the checkout, under paths with spaces. ---
        fixture_dir = self.work_root / "installed fixtures with spaces"
        fixture_dir.mkdir(parents=True, exist_ok=True)
        hello_fixture = fixture_dir / "hello.yom"
        shutil.copyfile(hello_installed, hello_fixture)
        bad_fixture = fixture_dir / "bad-crlf.yom"
        bad_fixture.write_bytes(BAD_CRLF_TEXT.encode("utf-8"))
        theme_fixture = fixture_dir / "syntax-rich.yom"
        theme_fixture.write_text(THEME_FIXTURE, encoding="utf-8", newline="\n")
        save_failure_fixture = fixture_dir / "save-failure.yom"
        shutil.copyfile(hello_installed, save_failure_fixture)
        state["fixtures"] = {
            "helloSha256": early.sha256_file(hello_fixture),
            "helloSource": "byte copy of the installed archive examples/hello.yom",
            "badCrlfSource": "CRLF UTF-8 print with U+00E9/U+1F600 and trailing @",
            "directoryHasSpaces": " " in str(fixture_dir),
            "coreExamplesSource": str(self.install_root / "examples" / "core"),
        }

        # --- New project via the installed CLI under a path with spaces. ---
        project_parent = self.work_root / "new project with spaces"
        project_parent.mkdir(parents=True, exist_ok=True)
        project_main: Path | None = None
        project_facts: dict = {}
        try:
            new_proc = run_argv(
                [str(self.yom_binary), "new", "hello-yom"],
                cwd=project_parent, env=refreshed_env, timeout=120,
            )
            candidate_main = project_parent / "hello-yom" / "src" / "main.yom"
            project_facts = {
                "exitCode": new_proc.returncode,
                "stdout": new_proc.stdout.decode("utf-8", "replace"),
                "stderrTail": tail_text(new_proc.stderr),
                "mainYomExists": candidate_main.is_file(),
            }
            if new_proc.returncode == 0 and candidate_main.is_file():
                project_main = candidate_main
        except Exception as error:
            project_facts = {"error": f"{type(error).__name__}: {error}"}
        state["fixtures"]["newProject"] = project_facts

        # --- Probe VSIX (built from the qualification source, installed). ---
        qualification_source = (
            self.repo_root / "editors" / "vscode" / "tests" / "installed" / "qualification"
        )
        probe_output = self.work_root / "probe" / (
            f"yom-installed-qualification-probe-{self._probe_version(qualification_source)}.vsix"
        )
        try:
            self.probe_info = build_probe_vsix(qualification_source, probe_output)
            self.probe_vsix = probe_output
        except Exception as error:
            scenario = base_scenario("probe-packaging", "harness", "n/a")
            scenario["status"] = "failed"
            scenario["observedSummary"] = f"probe VSIX packaging failed: {error}"
            state["scenarios"].append(scenario)
            return 1
        state["harness"] = {
            "probeSource": str(qualification_source),
            "probeVsix": self.probe_info,
            "probeExtensionJsSha256": early.sha256_file(qualification_source / "extension.js"),
        }

        def probe_env_base(scenario_name: str) -> dict[str, str]:
            env = {
                "YOM_INSTALLED_SCENARIO": scenario_name,
                "YOM_INSTALLED_FIXTURE_HELLO": str(hello_fixture),
                "YOM_INSTALLED_FIXTURE_BAD_CRLF": str(bad_fixture),
                "YOM_INSTALLED_FIXTURE_THEME": str(theme_fixture),
                "YOM_INSTALLED_FIXTURE_SAVE_FAILURE": str(save_failure_fixture),
                "YOM_INSTALLED_CORE_DIR": str(self.install_root / "examples" / "core"),
                "YOM_INSTALLED_YOM_BIN_DIR": str(self.yom_bin_dir),
            }
            if project_main is not None:
                env["YOM_INSTALLED_FIXTURE_MAIN"] = str(project_main)
            return env

        # Override copy under a path with spaces (full install copy).
        override_root = self.work_root / "override install with spaces"
        if override_root.exists():
            shutil.rmtree(override_root)
        shutil.copytree(self.install_root, override_root)
        override_binary = override_root / "bin" / PLATFORM_INFO[self.platform_label]["binary"]

        hidden_binary = self.yom_binary.with_name(self.yom_binary.name + ".hidden-by-harness")

        @contextmanager
        def hidden_standard():
            self.yom_binary.rename(hidden_binary)
            try:
                yield
            finally:
                if hidden_binary.is_file():
                    hidden_binary.rename(self.yom_binary)

        def profile_path(scenario_id: str) -> Path:
            return self.work_root / "profiles" / scenario_id

        specs: list[dict] = [
            {
                "id": "installed-full-exercise", "probe": "full", "pathMode": "refreshed",
                "expected": "refreshed PATH full exercise: new project, hello clean, CRLF E1001 span, correction/save, run/test/build+direct launch, seven Core examples, snippet, indentation, save-triggered check only",
            },
            {
                "id": "installed-valid-override", "probe": "valid-override", "pathMode": "stale",
                "settings": {"yom.cliPath": str(override_binary)},
                "hideInstalled": True,
                "harnessFacts": {"expectedOverrideCliPath": str(override_binary), "host": self.host},
                "expected": "yom.cliPath override to a copied CLI under a path with spaces is used (standard install hidden)",
            },
            {
                "id": "installed-missing-cli", "probe": "missing-cli", "pathMode": "stale",
                "hideInstalled": True,
                "expected": "stale PATH, standard install hidden, no override: Check cancels with no diagnostics",
            },
            {
                "id": "installed-missing-linker", "probe": "missing-linker", "pathMode": "refreshed",
                "envExtra": {"YOM_CC": str(self.work_root / "missing linker tools" / "cc-absent")},
                "expected": "Missing linker: Check succeeds, Run/Build/Test exit 1 with E0106, no artifact/diagnostics, Check recovers",
            },
            {
                "id": "installed-untrusted", "probe": "untrusted", "pathMode": "refreshed",
                "settings": {
                    "security.workspace.trust.enabled": True,
                    "security.workspace.trust.startupPrompt": "never",
                },
                "workspaceDir": fixture_dir,
                "expected": "Restricted Mode: isTrusted false, yom recognised, Check/Run cancel with no diagnostics/output",
            },
            {
                "id": "installed-save-failure", "probe": "save-failure", "pathMode": "refreshed",
                "readonlyFixture": True,
                "expected": "read-only source edited dirty: Check/Run/Build/Test cancel, disk unchanged, still dirty, no diagnostics",
            },
            {
                "id": "installed-theme-light", "probe": "theme", "pathMode": "refreshed",
                "settings": {"workbench.colorTheme": THEME_LIGHT},
                "screenshot": True,
                "expected": f"syntax-rich fixture visibly rendered under {THEME_LIGHT} (screenshot artifact)",
            },
            {
                "id": "installed-theme-dark", "probe": "theme", "pathMode": "refreshed",
                "settings": {"workbench.colorTheme": THEME_DARK},
                "screenshot": True,
                "expected": f"syntax-rich fixture visibly rendered under {THEME_DARK} (screenshot artifact)",
            },
        ]
        if self.host == "windows":
            specs.insert(1, {
                "id": "installed-stale-path", "probe": "stale-path", "pathMode": "stale",
                "expected": "stale PATH without Yom bin: Check finds %LOCALAPPDATA%\\Programs\\Yom\\bin\\yom.exe and succeeds",
            })

        # Uninstall/reinstall runs after the single-launch specs so its
        # multi-phase profile handling stays together; its scenario id
        # is recorded after themes in the summary order below.
        for spec in specs:
            scenario = base_scenario(spec["id"], spec["probe"], spec["pathMode"])
            env_extra = dict(spec.get("envExtra") or {})
            env = self.scenario_env(spec["pathMode"], env_extra)
            if display and self.host == "linux":
                env["DISPLAY"] = display
            harness_facts = {
                "envInitial": initial_env,
                "host": self.host,
                **(spec.get("harnessFacts") or {}),
            }
            readonly_path: Path | None = None
            if spec.get("readonlyFixture"):
                readonly_path = save_failure_fixture
                readonly_path.chmod(0o444)
            try:
                if spec.get("hideInstalled"):
                    hidden_ctx = hidden_standard()
                    hidden_ctx.__enter__()
                else:
                    hidden_ctx = None
                try:
                    launch = self.launch(
                        scenario_id=spec["id"],
                        profile_root=profile_path(spec["id"]),
                        env=env,
                        probe_env=probe_env_base(spec["probe"]),
                        settings_extra=spec.get("settings"),
                        workspace_dir=spec.get("workspaceDir"),
                        screenshot=bool(spec.get("screenshot")),
                        screenshot_name=f"{spec['id']}.png",
                    )
                finally:
                    if hidden_ctx is not None:
                        hidden_ctx.__exit__(None, None, None)
            finally:
                if readonly_path is not None:
                    try:
                        readonly_path.chmod(0o644)
                    except OSError:
                        pass
            # Full-exercise post-check: launch the built executable directly.
            if spec["id"] == "installed-full-exercise":
                build_result = ((launch.get("observation") or {}).get("facts") or {}).get("build") or {}
                output_path_value = build_result.get("outputPath")
                built_facts: dict = {}
                if output_path_value and Path(output_path_value).is_file():
                    try:
                        built = run_argv(
                            [output_path_value], cwd=fixture_dir, env=refreshed_env, timeout=60
                        )
                        built_facts = {
                            "exitCode": built.returncode,
                            "stdout": built.stdout.decode("utf-8", "replace"),
                            "stderrTail": tail_text(built.stderr),
                            "outputPath": output_path_value,
                        }
                    except Exception as error:
                        built_facts = {"error": f"{type(error).__name__}: {error}"}
                else:
                    built_facts = {"error": "build output path missing or not a file", "outputPath": output_path_value}
                harness_facts["builtDirectRun"] = built_facts
                if project_main is None:
                    harness_facts["newProject"] = project_facts
            self.classify(scenario, launch, harness_facts, spec["expected"])
            state["scenarios"].append(scenario)
            print(spec["id"], scenario["classification"], scenario["observedSummary"], flush=True)
            if launch.get("timedOut") and not launch.get("observation"):
                return 1

        # --- Uninstall / reinstall (three launches, one profile). ---
        self._run_uninstall_reinstall(
            probe_env_base=probe_env_base,
            refreshed_env=refreshed_env,
            display=display,
            initial_env=initial_env,
            profile_root=profile_path("installed-uninstall-reinstall"),
        )

        # Order scenarios deterministically for the summary/compare.
        wanted = SCENARIO_IDS_WINDOWS if self.host == "windows" else SCENARIO_IDS_LINUX
        by_id = {entry["id"]: entry for entry in state["scenarios"]}
        ordered = [by_id[sid] for sid in wanted if sid in by_id]
        ordered += [entry for entry in state["scenarios"] if entry["id"] not in wanted and entry["id"] != "installed-uninstall-reinstall"]
        uninstall = by_id.get("installed-uninstall-reinstall")
        if uninstall is not None:
            ordered = [e for e in ordered if e["id"] != "installed-uninstall-reinstall"]
            insert_at = wanted.index("installed-uninstall-reinstall") if "installed-uninstall-reinstall" in wanted else len(ordered)
            ordered.insert(insert_at, uninstall)
        state["scenarios"] = ordered
        required_ok = all(
            by_id.get(sid, {}).get("classification") == "pass" for sid in wanted
        )
        return 0 if (required_ok and not any(early.is_failure(s) for s in state["scenarios"])) else 1

    def _probe_version(self, qualification_source: Path) -> str:
        try:
            pkg = json.loads((qualification_source / "package.json").read_text(encoding="utf-8"))
            version = pkg.get("version")
            return version if isinstance(version, str) and version else "0.1.0"
        except Exception:
            return "0.1.0"

    def _run_uninstall_reinstall(
        self,
        *,
        probe_env_base,
        refreshed_env: dict[str, str],
        display: str | None,
        initial_env: dict,
        profile_root: Path,
    ) -> None:
        state = self.state
        scenario = base_scenario(
            "installed-uninstall-reinstall", "uninstall-reinstall", "refreshed"
        )
        scenario["expected"] = (
            "install, uninstall (extension gone, .yom no longer yom, commands absent), "
            "reinstall same VSIX: recognised and Check works again"
        )
        env = refreshed_env
        facts: dict = {"before": {}, "afterUninstall": {}, "afterReinstall": {}}
        harness_facts: dict = {"envInitial": initial_env, "host": self.host}
        launches: dict = {}
        try:
            launch1 = self.launch(
                scenario_id="install-before-uninstall",
                profile_root=profile_root,
                env=env,
                probe_env=probe_env_base("basic-check"),
                keep_profile=True,
            )
            launches["before"] = launch1
            facts["before"] = (launch1.get("observation") or {}).get("facts") or {}

            assert self.code_binary is not None and self.probe_vsix is not None
            uninstall_proc = self.extension_cli(profile_root, env, "--uninstall-extension", YOM_EXTENSION_ID)
            harness_facts["uninstall"] = {
                "exitCode": uninstall_proc.returncode,
                "stdoutTail": tail_text(uninstall_proc.stdout),
                "stderrTail": tail_text(uninstall_proc.stderr),
                "extensionId": YOM_EXTENSION_ID,
            }

            launch2 = self.launch(
                scenario_id="install-after-uninstall",
                profile_root=profile_root,
                env=env,
                probe_env=probe_env_base("basic-open"),
                install_candidate=False,
                install_probe=False,
                keep_profile=True,
            )
            launches["afterUninstall"] = launch2
            facts["afterUninstall"] = (launch2.get("observation") or {}).get("facts") or {}

            launch3 = self.launch(
                scenario_id="install-after-reinstall",
                profile_root=profile_root,
                env=env,
                probe_env=probe_env_base("basic-check"),
                install_candidate=True,
                install_probe=False,
                keep_profile=False,
            )
            launches["afterReinstall"] = launch3
            facts["afterReinstall"] = (launch3.get("observation") or {}).get("facts") or {}

            duration = sum(int(entry.get("durationMs") or 0) for entry in launches.values())
            scenario["durationMs"] = duration
            scenario["coldWarm"] = launches["before"].get("coldWarm")
            scenario["launch"] = {
                key: {
                    "durationMs": entry.get("durationMs"),
                    "timedOut": entry.get("timedOut"),
                    "installs": entry.get("installs"),
                    "logName": entry.get("logName"),
                }
                for key, entry in launches.items()
            }
            scenario["harnessFacts"] = harness_facts
            scenario["facts"] = facts
            reasons = classify_uninstall(facts, harness_facts, self.candidate_vsix_version)
            for phase, launch_entry in launches.items():
                if launch_entry.get("observation") is None:
                    reasons.append(f"{phase} phase produced no probe observation")
                elif (launch_entry.get("observation") or {}).get("status") != "complete":
                    reasons.append(f"{phase} phase probe status is not complete")
                for install in launch_entry.get("installs") or []:
                    if install.get("exitCode") != 0:
                        reasons.append(f"{phase} phase install of {install.get('label')} exited {install.get('exitCode')}")
            if reasons:
                scenario["status"] = "observed" if facts["before"] else "failed"
                scenario["classification"] = "unexpected-failure"
                scenario["observedSummary"] = "; ".join(reasons)
            else:
                scenario["status"] = "observed"
                scenario["classification"] = "pass"
                scenario["observedSummary"] = "uninstall removed Yom recognition/commands; reinstall restored Check"
            if facts["before"].get("vscodeVersion") and not state["vscode"].get("version"):
                state["vscode"]["version"] = facts["before"]["vscodeVersion"]
                state["vscode"]["versionSource"] = "in-host installed probe vscode.version"
        except Exception as error:
            scenario["status"] = "failed"
            scenario["classification"] = "harness-failure"
            scenario["observedSummary"] = f"uninstall/reinstall harness error: {type(error).__name__}: {error}"
            scenario["facts"] = facts
            scenario["harnessFacts"] = harness_facts
        state["scenarios"].append(scenario)


def summarize(state: dict, exit_code: int) -> dict:
    failures = [
        entry["id"] for entry in state["scenarios"] if entry.get("classification") != "pass"
    ]
    return {
        "status": "fail" if exit_code != 0 else "pass",
        "failureScenarios": failures,
        "scenarios": [
            {
                "id": entry["id"],
                "status": entry.get("status"),
                "classification": entry.get("classification"),
                "durationMs": entry.get("durationMs"),
                "coldWarm": entry.get("coldWarm"),
            }
            for entry in state["scenarios"]
        ],
    }


def write_run_output(output: Path, state: dict, exit_code: int) -> None:
    state["summary"] = summarize(state, exit_code)
    state["generatedAt"] = now_iso()
    write_json_atomic(output, state)
    logs_dir = output.parent / "logs"
    logs_dir.mkdir(parents=True, exist_ok=True)
    if not any(logs_dir.glob("*.log")):
        (logs_dir / f"{state.get('job', 'installed')}.log").write_text(
            f"{state.get('job')} aborted before any VS Code launch; result={state['summary']['status']}\n",
            encoding="utf-8",
        )
    candidate = state.get("candidate") or {}
    identity = candidate.get("identity") or {}
    lines = [
        "",
        f"## DX.05 installed qualification ({state.get('hostKind')})",
        "",
        f"- Result: **{state['summary']['status']}** (exit {exit_code})",
        f"- Run: {state.get('workflow', {}).get('runUrl')}",
        f"- Source SHA: `{state.get('sourceSha')}`",
        f"- CLI version: `{identity.get('cliVersion')}` archive SHA-256 `{candidate.get('cliArchive', {}).get('sha256Observed')}`",
        f"- VSIX version: `{identity.get('vsixVersion')}` SHA-256 `{identity.get('vsixSha256')}`",
        f"- VS Code: `{state.get('vscode', {}).get('version')}` at `{state.get('vscode', {}).get('binary')}`",
        "",
        "| Scenario | Status | Classification | Duration ms | Cold/warm |",
        "|---|---|---|---|---|",
    ]
    for entry in state["summary"]["scenarios"]:
        lines.append(
            f"| {entry['id']} | {entry['status']} | {entry['classification']} | "
            f"{entry['durationMs'] if entry['durationMs'] is not None else '-'} | {entry['coldWarm'] or '-'} |"
        )
    if state["summary"]["failureScenarios"]:
        lines += ["", f"Failing scenarios: {', '.join(state['summary']['failureScenarios'])}"]
        for entry in state["scenarios"]:
            if entry.get("classification") != "pass":
                lines.append(f"- {entry['id']}: {entry.get('observedSummary')}")
    summary_path = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary_path:
        try:
            with open(summary_path, "a", encoding="utf-8") as handle:
                handle.write("\n".join(lines) + "\n")
        except OSError:
            pass
    for entry in state["summary"]["scenarios"]:
        print(
            f"{state.get('job')} {entry['id']}: {entry['status']} "
            f"classification={entry['classification']} durationMs={entry['durationMs']}"
        )
    print(f"{state.get('job')} observations: {output}")
    print(f"{state.get('job')} result: {state['summary']['status']}")


def parse_run_args(parser: argparse.ArgumentParser) -> None:
    parser.add_argument("--host", required=True, choices=("linux", "windows"))
    parser.add_argument("--code-executable", required=True, type=Path)
    parser.add_argument("--vsix-path", required=True, type=Path)
    parser.add_argument("--vsix-sha256", required=True)
    parser.add_argument("--cli-archive", required=True, type=Path)
    parser.add_argument("--cli-sha256", required=True)
    parser.add_argument("--expected-version", required=True)
    parser.add_argument("--source-sha", required=True)
    parser.add_argument("--work-dir", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--launch-timeout-seconds", type=int, default=LAUNCH_TIMEOUT_SECONDS)


def validate_run_args(args: argparse.Namespace, parser: argparse.ArgumentParser) -> None:
    try:
        args.vsix_sha256 = validate_sha256(args.vsix_sha256, "VSIX")
        args.cli_sha256 = validate_sha256(args.cli_sha256, "CLI archive")
        args.source_sha = validate_source_sha(args.source_sha)
    except ValueError as error:
        parser.error(str(error))
    if not VERSION_RE.fullmatch(args.expected_version):
        parser.error(f"invalid expected version: {args.expected_version!r}")
    if args.launch_timeout_seconds < 60:
        parser.error("--launch-timeout-seconds must be at least 60")


def run_installed(args: argparse.Namespace) -> int:
    validate_run_args(args, _RUN_PARSER)
    state: dict = {
        "schemaVersion": 1,
        "job": f"installed-{args.host}",
        "hostKind": args.host,
        "mode": "installed",
        "sourceSha": args.source_sha,
        "harnessSha": os.environ.get("GITHUB_SHA"),
        "expectedVersion": args.expected_version,
        "generatedAt": None,
        "workflow": {},
        "candidate": {},
        "host": {},
        "vscode": {},
        "cli": {},
        "fixtures": {},
        "harness": {},
        "scenarios": [],
        "summary": {},
    }
    exit_code = 1
    try:
        exit_code = InstalledRunner(args, state).run()
    except SystemExit as error:
        if error.code in (0, None):
            raise
        scenario = base_scenario("harness-fatal", "harness", "n/a")
        scenario["status"] = "failed"
        scenario["observedSummary"] = f"installed qualification aborted: {error.code}"
        state["scenarios"].append(scenario)
        exit_code = 1
    except Exception as error:  # harness bug: still emit observations
        import traceback

        traceback.print_exc()
        scenario = base_scenario("harness-fatal", "harness", "n/a")
        scenario["status"] = "failed"
        scenario["observedSummary"] = f"unhandled harness error: {type(error).__name__}: {error}"
        state["scenarios"].append(scenario)
        exit_code = 1
    write_run_output(args.output.resolve(), state, exit_code)
    return exit_code


# ---------------------------------------------------------------------------
# compare: cross-host identity + strictness gate
# ---------------------------------------------------------------------------


def _identity_of(state: dict) -> dict:
    candidate = state.get("candidate") or {}
    identity = candidate.get("identity") or {}
    return {
        "sourceSha": identity.get("sourceSha") or state.get("sourceSha"),
        "vsixSha256": identity.get("vsixSha256"),
        "cliVersion": identity.get("cliVersion") or state.get("expectedVersion"),
        "vsixVersion": identity.get("vsixVersion"),
    }


def compare_observations(
    linux_path: Path,
    windows_path: Path,
    jobs_payload: dict | None = None,
) -> tuple[dict, bool]:
    reasons: list[str] = []
    loaded: dict[str, dict | None] = {}
    for label, path in (("linux", linux_path), ("windows", windows_path)):
        state = read_json(path) if path.is_file() else None
        loaded[label] = state
        if state is None:
            reasons.append(f"{label} observations missing or malformed: {path}")
    report: dict = {
        "schemaVersion": 1,
        "generatedAt": now_iso(),
        "status": "fail",
        "reasons": reasons,
        "hosts": {},
        "identity": {},
        "hostJobUrls": {},
    }
    if jobs_payload and isinstance(jobs_payload.get("jobs"), list):
        for job in jobs_payload["jobs"]:
            if not isinstance(job, dict):
                continue
            name = str(job.get("name") or "")
            url = job.get("html_url")
            if isinstance(url, str):
                if name.startswith("Installed qualification (Linux)"):
                    report["hostJobUrls"]["linux"] = url
                elif name.startswith("Installed qualification (Windows)"):
                    report["hostJobUrls"]["windows"] = url
    scenario_maps: dict[str, dict[str, dict]] = {}
    identities: dict[str, dict] = {}
    for label in ("linux", "windows"):
        state = loaded.get(label)
        if state is None:
            continue
        identities[label] = _identity_of(state)
        summary = state.get("summary") or {}
        if summary.get("status") != "pass":
            reasons.append(f"{label} observations summary status is {summary.get('status')!r}, expected 'pass'")
        workflow = state.get("workflow") or {}
        report["hosts"][label] = {
            "observationsPath": str(linux_path if label == "linux" else windows_path),
            "sourceSha": state.get("sourceSha"),
            "runUrl": workflow.get("runUrl"),
            "runId": workflow.get("runId"),
            "jobSlug": workflow.get("jobSlug"),
            "vscodeVersion": (state.get("vscode") or {}).get("version"),
            "identity": identities[label],
            "scenarios": summary.get("scenarios") or [],
        }
        scenario_maps[label] = {
            entry.get("id"): entry
            for entry in (state.get("scenarios") or [])
            if isinstance(entry, dict) and entry.get("id")
        }
        wanted = SCENARIO_IDS_WINDOWS if label == "windows" else SCENARIO_IDS_LINUX
        for scenario_id in wanted:
            entry = scenario_maps[label].get(scenario_id)
            if entry is None:
                reasons.append(f"{label} scenario {scenario_id} is missing")
            elif entry.get("classification") != "pass":
                reasons.append(
                    f"{label} scenario {scenario_id} classification is "
                    f"{entry.get('classification')!r}: {entry.get('observedSummary')}"
                )
        # Screenshot artifacts must exist beside the observations and
        # match the recorded hash when the artifact directory is present.
        obs_path = linux_path if label == "linux" else windows_path
        for scenario_id in ("installed-theme-light", "installed-theme-dark"):
            entry = scenario_maps[label].get(scenario_id) or {}
            shot = ((entry.get("launch") or {}).get("screenshot") or {})
            file_name = shot.get("fileName") or f"{scenario_id}.png"
            candidate_png = obs_path.parent / "screenshots" / file_name
            if shot.get("captured") is not True:
                reasons.append(f"{label} {scenario_id} did not capture a screenshot")
            elif not shot.get("sha256"):
                reasons.append(f"{label} {scenario_id} has no screenshot SHA-256")
            elif candidate_png.is_file():
                try:
                    observed = early.sha256_file(candidate_png)
                except OSError as error:
                    reasons.append(f"{label} {scenario_id} screenshot unreadable: {error}")
                else:
                    if observed != shot["sha256"]:
                        reasons.append(f"{label} {scenario_id} screenshot SHA-256 mismatch")
            else:
                reasons.append(f"{label} {scenario_id} screenshot file missing beside observations: {candidate_png}")

    linux_identity = identities.get("linux") or {}
    windows_identity = identities.get("windows") or {}
    shared: dict = {}
    for field in ("sourceSha", "vsixSha256", "cliVersion", "vsixVersion"):
        left = linux_identity.get(field)
        right = windows_identity.get(field)
        shared[field] = {"linux": left, "windows": right, "equal": left == right and bool(left)}
        if left != right or not left:
            reasons.append(f"candidate identity field {field} differs or is missing: linux={left!r} windows={right!r}")
    report["identity"] = shared
    report["reasons"] = reasons
    report["status"] = "pass" if not reasons else "fail"
    return report, not reasons


def run_compare(args: argparse.Namespace) -> int:
    jobs_payload = read_json(args.jobs_json) if args.jobs_json else None
    report, ok = compare_observations(args.linux_observations, args.windows_observations, jobs_payload)
    write_json_atomic(args.output.resolve(), report)
    lines = [
        "",
        "## DX.05 installed qualification compare",
        "",
        f"- Result: **{report['status']}**",
        f"- Source SHA: `{report['identity'].get('sourceSha', {}).get('linux')}`",
        f"- VSIX SHA-256: `{report['identity'].get('vsixSha256', {}).get('linux')}`",
        f"- CLI version: `{report['identity'].get('cliVersion', {}).get('linux')}`",
        f"- VSIX version: `{report['identity'].get('vsixVersion', {}).get('linux')}`",
    ]
    for label in ("linux", "windows"):
        host = report["hosts"].get(label) or {}
        job_url = report["hostJobUrls"].get(label)
        lines.append(
            f"- {label}: run `{host.get('runUrl')}` job `{job_url or host.get('jobSlug')}` "
            f"VS Code `{host.get('vscodeVersion')}`"
        )
    if reasons := report["reasons"]:
        lines += ["", "Compare failures:"]
        lines += [f"- {reason}" for reason in reasons]
    summary_path = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary_path:
        try:
            with open(summary_path, "a", encoding="utf-8") as handle:
                handle.write("\n".join(lines) + "\n")
        except OSError:
            pass
    for reason in report["reasons"]:
        print(f"compare: {reason}")
    print(f"compare result: {report['status']}")
    print(f"compare report: {args.output.resolve()}")
    return 0 if ok else 1


# ---------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------

_RUN_PARSER = argparse.ArgumentParser(add_help=False)


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    subparsers = parser.add_subparsers(dest="command", required=True)

    fetch_parser = subparsers.add_parser(
        "fetch", help="download candidate artifacts from completed runs (no builds)"
    )
    fetch_parser.add_argument("--cli-run-id", required=True)
    fetch_parser.add_argument("--vsix-run-id", required=True)
    fetch_parser.add_argument("--expected-sha", required=True)
    fetch_parser.add_argument("--repo", default=None)
    fetch_parser.add_argument("--platform", required=True, choices=sorted(PLATFORM_INFO))
    fetch_parser.add_argument("--dest", required=True, type=Path)
    fetch_parser.add_argument("--manifest", required=True, type=Path)
    fetch_parser.set_defaults(func=fetch_candidate)

    run_parser = subparsers.add_parser("run", help="strict installed qualification on one host")
    parse_run_args(run_parser)
    run_parser.set_defaults(func=lambda args: run_installed(args))

    compare_parser = subparsers.add_parser("compare", help="cross-host identity/strictness gate")
    compare_parser.add_argument("--linux-observations", required=True, type=Path)
    compare_parser.add_argument("--windows-observations", required=True, type=Path)
    compare_parser.add_argument("--jobs-json", type=Path, default=None)
    compare_parser.add_argument("--output", required=True, type=Path)
    compare_parser.set_defaults(func=run_compare)
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    if getattr(args, "command", None) == "run":
        validate_run_args(args, parser)
    return args.func(args)


if __name__ == "__main__":
    sys.exit(main())
