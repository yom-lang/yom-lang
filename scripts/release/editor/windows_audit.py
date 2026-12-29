#!/usr/bin/env python3
"""Early DX.05 Windows harness (Alpha 1 CLI, native Windows).

Downloads the pinned, published Alpha 1 Windows archive, verifies its
SHA-256 against the value recorded in
``planning/releases/v0.1.0-alpha.1.md``, installs it per-user at
``%LOCALAPPDATA%\\Programs\\Yom`` (the manual DX.06 procedure), updates
the user PATH, and exercises the *installed* native VS Code with clean
profiles outside this checkout on ``windows-2025``. Two modes share
this setup; no sources are built in either mode (no Cargo, no Rust,
no VSIX -- the development extension is loaded from this checkout):

``--mode audit`` (``windows-audit``, manual dispatch only)
    plain profile and development extension, each x stale/refreshed
    PATH. The plain-profile language gap and the stale-PATH discovery
    gap are classified expected gaps and do not fail the job.

``--mode discovery`` (``windows-discovery``, DX.03 qualification)
    Development extension only, strict: stale and refreshed PATH must
    both check cleanly, a valid ``yom.cliPath`` override must win over
    a decoy PATH entry and a hidden standard install, an invalid
    override and a missing CLI must cancel with no diagnostics (no
    silent fallback), and an untrusted workspace must refuse check
    and run. Any gap fails the job.

"Stale" models a desktop editor launched before the PATH update: the
VS Code process inherits a PATH without the Yom ``bin`` directory
although the user PATH registry value already contains it.
"Refreshed" models restarting the editor afterwards: the process PATH
is built from the updated user PATH.

The compiler under test is always the extracted Alpha 1
``bin\\yom.exe``. The in-host probe (``editors/vscode/tests/installed/
audit_test_runner.js``) is copied to a neutral directory outside any
extension tree before each launch so the test host cannot turn the
plain profile into a development host by adopting a nearby
``package.json``. The VS Code version is the in-host probe's
``vscode.version`` observation (no ``Code.exe --version`` launch).
Notification/output-channel message text is not observable through
the VS Code API; guidance scenarios are judged on the command result
(cancelled, no diagnostics, no fallback execution).

Standard library only; every subprocess is an argv list, never a shell.
``observations.json`` is written even on failure. The pre-existing
user PATH entry and any pre-existing per-user Yom installation are
restored afterwards (both are normally absent/owned by the ephemeral
runner); a temporarily hidden installed ``yom.exe`` is restored after
its launch.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import shutil
import subprocess
import sys
import tempfile
import time
import urllib.request
import zipfile
from datetime import datetime, timezone
from pathlib import Path, PurePosixPath
from typing import NoReturn

ALPHA1_VERSION = "0.1.0-alpha.1"
ALPHA1_TAG = "v0.1.0-alpha.1"
ZIP_NAME = f"yom-{ALPHA1_TAG}-windows-x86_64.zip"
ZIP_URL = (
    "https://github.com/yom-lang/yom-lang/releases/download/"
    f"{ALPHA1_TAG}/{ZIP_NAME}"
)
# Recorded in planning/releases/v0.1.0-alpha.1.md ("Checksums and
# published release") and matching the GitHub release asset digest.
ZIP_SHA256 = "c88524c4c3cf4bf8efc0bdd0f5de121d72aaaa0ce4830db3bf994d6f775d16b0"
HELLO_STDOUT = b"Yom\nYom\nYom\n"
GAP_PLAIN_LANGUAGE = "DX05-EARLY-PLAIN-PROFILE-NO-YOM-LANGUAGE"
GAP_STALE_PATH = "DX03-STALE-PATH-NO-CLI-DISCOVERY"
SCENARIO_IDS = (
    "plain-stale-path",
    "plain-refreshed-path",
    "development-stale-path",
    "development-refreshed-path",
)
DISCOVERY_SCENARIO_IDS = (
    "development-stale-path",
    "development-refreshed-path",
    "development-valid-override",
    "development-invalid-override",
    "development-missing-cli",
    "development-untrusted",
)
LAUNCH_TIMEOUT_SECONDS = 240


def fail(message: str) -> NoReturn:
    raise SystemExit(f"windows_audit.py: {message}")


def now_iso() -> str:
    return datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 128), b""):
            digest.update(chunk)
    return digest.hexdigest()


def add_scenario(state: dict, scenario: dict) -> None:
    state["scenarios"].append(scenario)


def base_scenario(scenario_id: str, profile: str, path_mode: str) -> dict:
    return {
        "id": scenario_id,
        "profile": profile,
        "pathMode": path_mode,
        "status": "missing",
        "classification": "harness-failure",
        "gapId": None,
        "gapPresent": None,
        "durationMs": None,
        "expectedCurrent": "",
        "observedSummary": "not run",
        "kind": None,
        "expectedCliPath": None,
        "facts": {},
    }


def is_failure(scenario: dict) -> bool:
    return scenario["classification"] in ("unexpected-failure", "harness-failure")


# ---------------------------------------------------------------------------
# Archive download, verification, extraction and per-user install
# ---------------------------------------------------------------------------


def download_archive(destination: Path) -> str:
    destination.parent.mkdir(parents=True, exist_ok=True)
    request = urllib.request.Request(ZIP_URL, headers={"User-Agent": "yom-windows-audit"})
    digest = hashlib.sha256()
    with urllib.request.urlopen(request, timeout=180) as response, destination.open("wb") as out:
        while True:
            chunk = response.read(1024 * 128)
            if not chunk:
                break
            digest.update(chunk)
            out.write(chunk)
    return digest.hexdigest()


def check_member_name(name: str) -> None:
    path = PurePosixPath(name)
    if path.is_absolute() or ".." in path.parts:
        fail(f"unsafe archive member: {name!r}")


def extract_zip(archive: Path, destination: Path) -> None:
    destination.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(archive) as handle:
        for info in handle.infolist():
            check_member_name(info.filename)
            file_type = (info.external_attr >> 16) & 0o170000
            if file_type == 0o120000:
                fail(f"symlink member is not allowed: {info.filename!r}")
        handle.extractall(destination)


def read_user_path() -> tuple[bool, str]:
    import winreg

    with winreg.OpenKey(winreg.HKEY_CURRENT_USER, "Environment") as key:
        try:
            value, _kind = winreg.QueryValueEx(key, "PATH")
        except FileNotFoundError:
            return False, ""
    return True, value


def write_user_path(value: str) -> None:
    import winreg

    with winreg.OpenKey(
        winreg.HKEY_CURRENT_USER, "Environment", 0, winreg.KEY_SET_VALUE
    ) as key:
        winreg.SetValueEx(key, "PATH", 0, winreg.REG_EXPAND_SZ, value)


def delete_user_path() -> None:
    import winreg

    with winreg.OpenKey(
        winreg.HKEY_CURRENT_USER, "Environment", 0, winreg.KEY_SET_VALUE
    ) as key:
        try:
            winreg.DeleteValue(key, "PATH")
        except FileNotFoundError:
            pass


def path_entries(path_value: str) -> list[str]:
    return [entry for entry in path_value.split(os.pathsep) if entry]


def normalized_dir(entry: str) -> str:
    return os.path.normcase(os.path.normpath(os.path.expandvars(entry.strip())))


def path_without_dir(path_value: str, directory: Path) -> str:
    target = normalized_dir(str(directory))
    kept = [e for e in path_entries(path_value) if normalized_dir(e) != target]
    return os.pathsep.join(kept)


def path_with_dir_from_user(inherited: str, user_path: str, directory: Path) -> tuple[str, bool]:
    """Keep existing tools and append newly visible user PATH entries."""
    target = normalized_dir(str(directory))
    entries = path_entries(path_without_dir(inherited, directory))
    seen = {normalized_dir(entry) for entry in entries}
    for entry in path_entries(os.path.expandvars(user_path)):
        key = normalized_dir(entry)
        if key not in seen:
            entries.append(entry)
            seen.add(key)
    return os.pathsep.join(entries), target in seen


def run_direct(
    command: list[str], *, cwd: Path, env: dict[str, str], timeout: int = 120
) -> subprocess.CompletedProcess[bytes]:
    return subprocess.run(
        command,
        cwd=cwd,
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=timeout,
    )


# ---------------------------------------------------------------------------
# VS Code discovery and clean-profile launches
# ---------------------------------------------------------------------------


def locate_code_exe(override: str | None) -> Path | None:
    candidates: list[Path] = []
    if override:
        candidates.append(Path(override))
    local = os.environ.get("LOCALAPPDATA")
    if local:
        candidates.append(
            Path(local) / "Programs" / "Microsoft VS Code" / "Code.exe"
        )
    for variable in ("ProgramFiles", "ProgramFiles(x86)"):
        base = os.environ.get(variable)
        if base:
            candidates.append(Path(base) / "Microsoft VS Code" / "Code.exe")
    for name in ("Code.exe", "code.exe"):
        found = shutil.which(name)
        if found:
            candidates.append(Path(found))
    # Last resort: the bin\code.cmd launcher's sibling Code.exe. The
    # .cmd itself is never launched; Code.exe is the foreground
    # Electron binary (see editors/vscode/tests/editor_smoke.sh).
    for name in ("code.cmd", "code"):
        found = shutil.which(name)
        if found:
            sibling = Path(found).resolve().parent.parent / "Code.exe"
            candidates.append(sibling)
    seen: set[str] = set()
    for candidate in candidates:
        key = os.path.normcase(str(candidate))
        if key in seen:
            continue
        seen.add(key)
        if candidate.is_file():
            return candidate
    return None


def kill_tree(pid: int) -> None:
    taskkill = shutil.which("taskkill.exe") or shutil.which("taskkill")
    if not taskkill:
        return
    try:
        subprocess.run(
            [taskkill, "/PID", str(pid), "/T", "/F"],
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            timeout=30,
        )
    except (OSError, subprocess.TimeoutExpired):
        pass


def read_observation(path: Path) -> dict | None:
    try:
        data = json.loads(path.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return None
    return data if isinstance(data, dict) else None


def launch_vscode(
    *,
    code_exe: Path,
    scenario_id: str,
    profile: str,
    development_extension: Path | None,
    probe_runner: Path,
    fixture_hello: Path,
    fixture_bad: Path,
    yom_bin_dir: Path,
    base_env: dict[str, str],
    work_root: Path,
    audit_root: Path,
    timeout_seconds: int,
    cli_path: str | None = None,
    full: bool = False,
    exercise_run: bool = False,
    trust_restricted: bool = False,
    workspace_dir: Path | None = None,
) -> dict:
    """Run one clean-profile VS Code test-host launch; return its facts."""
    launch_root = work_root / "profiles" / scenario_id
    user_data_dir = launch_root / "user-data"
    extensions_dir = launch_root / "extensions"
    settings_dir = user_data_dir / "User"
    settings_dir.mkdir(parents=True, exist_ok=True)
    extensions_dir.mkdir(parents=True, exist_ok=True)
    settings = {
        "telemetry.telemetryLevel": "off",
        "update.mode": "none",
        "extensions.autoUpdate": False,
        "window.restoreWindows": "none",
    }
    if cli_path is not None:
        settings["yom.cliPath"] = cli_path
    if trust_restricted:
        # Never prompt for trust: the fixture folder opened by this
        # launch stays in Restricted Mode, so no modal prompt can
        # block the headless test host.
        settings["security.workspace.trust.enabled"] = True
        settings["security.workspace.trust.startupPrompt"] = "never"
    (settings_dir / "settings.json").write_text(
        json.dumps(settings, indent=2) + "\n",
        encoding="utf-8",
        newline="\n",
    )
    observations_dir = audit_root / "runner-observations"
    observations_dir.mkdir(parents=True, exist_ok=True)
    observation_path = observations_dir / f"{scenario_id}.json"
    logs_dir = audit_root / "logs"
    logs_dir.mkdir(parents=True, exist_ok=True)
    log_path = logs_dir / f"{scenario_id}.log"

    env = dict(base_env)
    env["YOM_AUDIT_SCENARIO"] = scenario_id
    env["YOM_AUDIT_OBSERVATION"] = str(observation_path)
    env["YOM_AUDIT_FIXTURE_HELLO"] = str(fixture_hello)
    env["YOM_AUDIT_FIXTURE_BAD"] = str(fixture_bad)
    env["YOM_AUDIT_YOM_BIN_DIR"] = str(yom_bin_dir)
    env["YOM_AUDIT_EXERCISE_FULL"] = "1" if full else "0"
    env["YOM_AUDIT_EXERCISE_RUN"] = "1" if exercise_run else "0"

    args = [str(code_exe)]
    if workspace_dir is not None:
        args.append(str(workspace_dir))
    args += [
        f"--user-data-dir={user_data_dir}",
        f"--extensions-dir={extensions_dir}",
        f"--extensionTestsPath={probe_runner}",
        "--disable-telemetry",
        "--disable-crash-reporter",
        "--disable-gpu",
    ]
    # VS Code only starts the test runner in extension development mode.
    # The plain control loads a probe with no contributions, never Yom.
    args.append(f"--extensionDevelopmentPath={development_extension or probe_runner.parent}")

    started = time.monotonic()
    observation: dict | None = None
    timed_out = False
    with log_path.open("wb") as log_handle:
        process = subprocess.Popen(
            args,
            env=env,
            cwd=str(work_root),
            stdin=subprocess.DEVNULL,
            stdout=log_handle,
            stderr=subprocess.STDOUT,
        )
        deadline = started + timeout_seconds
        exited_at: float | None = None
        while True:
            observation = read_observation(observation_path)
            if observation is not None and observation.get("status") in ("complete", "error"):
                try:
                    process.wait(timeout=10)
                except subprocess.TimeoutExpired:
                    kill_tree(process.pid)
                    try:
                        process.wait(timeout=15)
                    except subprocess.TimeoutExpired:
                        pass
                break
            if process.poll() is not None:
                # Code.exe normally stays in the foreground in test
                # mode. If a launcher ever detaches while its test
                # host keeps running, keep polling briefly for the
                # observation instead of declaring it missing at once.
                if exited_at is None:
                    exited_at = time.monotonic()
                elif time.monotonic() - exited_at > 30:
                    observation = read_observation(observation_path)
                    break
            if time.monotonic() >= deadline:
                timed_out = True
                kill_tree(process.pid)
                try:
                    process.wait(timeout=15)
                except subprocess.TimeoutExpired:
                    pass
                observation = read_observation(observation_path)
                break
            time.sleep(0.25)
    duration_ms = round((time.monotonic() - started) * 1000)
    # The profile is single-use; remove it so later launches cannot
    # inherit state. Logs and the runner observation are kept.
    shutil.rmtree(launch_root, ignore_errors=True)
    return {
        "observation": observation,
        "timedOut": timed_out,
        "durationMs": duration_ms,
        "logName": log_path.name,
        "runnerObservationName": observation_path.name,
        "profile": profile,
    }


# ---------------------------------------------------------------------------
# Classification: expected current gaps vs unexpected failures
# ---------------------------------------------------------------------------


def _classify_prefix(scenario: dict, launch: dict) -> dict | None:
    """Record launch bookkeeping; return facts, or None if unusable."""
    scenario["durationMs"] = launch["durationMs"]
    scenario["logName"] = launch["logName"]
    scenario["runnerObservationName"] = launch["runnerObservationName"]
    observation = launch["observation"]
    if observation is None:
        scenario["observedSummary"] = (
            "no runner observation was written"
            + (" (launch timed out)" if launch["timedOut"] else " (VS Code exited early)")
        )
        return None
    scenario["facts"] = observation.get("facts") or {}
    if observation.get("status") != "complete":
        scenario["status"] = "failed"
        scenario["observedSummary"] = (
            f"runner reported an internal error: {(observation.get('error') or {}).get('message', 'unknown')}"
        )
        return None
    scenario["status"] = "observed"
    return scenario["facts"]


def _full_exercise_ok(facts: dict) -> bool:
    """Refreshed-PATH full exercise: bad.yom E1001 span + hello run."""
    hello_check = facts.get("helloCheck") or {}
    hello_run = facts.get("helloRun") or {}
    bad_diagnostics = (facts.get("badCheck") or {}).get("diagnostics") or []
    bad_ok = (
        len(bad_diagnostics) == 1
        and bad_diagnostics[0].get("code") == "E1001"
        and bad_diagnostics[0].get("startLine") == 1
        and bad_diagnostics[0].get("startCharacter") == 17
        and bad_diagnostics[0].get("endLine") == 1
        and bad_diagnostics[0].get("endCharacter") == 18
    )
    hello_ok = (
        hello_check.get("attempted") is True
        and hello_check.get("cancelled") is not True
        and not hello_check.get("diagnostics")
    )
    run_ok = (
        hello_run.get("attempted") is True
        and hello_run.get("cancelled") is not True
        and hello_run.get("exitCode") == 0
        and hello_run.get("stdout") == HELLO_STDOUT.decode("utf-8")
    )
    return hello_ok and bad_ok and run_ok


def classify_launch(scenario: dict, launch: dict) -> None:
    facts = _classify_prefix(scenario, launch)
    if facts is None:
        return
    language_id = facts.get("languageId")
    extension_present = facts.get("yomExtensionPresent") is True
    commands = facts.get("yomCommands") or []
    has_check = "yom.check" in commands

    if scenario["profile"] == "plain":
        scenario["gapId"] = GAP_PLAIN_LANGUAGE
        scenario["expectedCurrent"] = (
            "plain profile has no Yom language: languageId is not 'yom', the "
            "yom-language.yom extension is absent and no yom.* commands exist"
        )
        if language_id != "yom" and not extension_present and not has_check:
            scenario["classification"] = "expected-gap"
            scenario["gapPresent"] = True
            scenario["observedSummary"] = (
                f"languageId={language_id!r}, yom extension absent, no yom commands"
            )
        elif language_id == "yom" and extension_present and has_check:
            scenario["classification"] = "pass"
            scenario["gapPresent"] = False
            scenario["observedSummary"] = "plain profile unexpectedly recognizes .yom"
        else:
            scenario["classification"] = "unexpected-failure"
            scenario["gapPresent"] = None
            scenario["observedSummary"] = (
                f"partial registration: languageId={language_id!r}, "
                f"extensionPresent={extension_present}, commands={commands!r}"
            )
        return

    # Development-extension profile.
    scenario["expectedCurrent"] = (
        "yom-language.yom is loaded: .yom opens as language 'yom' and the "
        "yom.* commands are registered"
    )
    if not (language_id == "yom" and extension_present and has_check):
        scenario["classification"] = "unexpected-failure"
        scenario["gapPresent"] = None
        scenario["observedSummary"] = (
            f"development extension not fully registered: languageId={language_id!r}, "
            f"extensionPresent={extension_present}, commands={commands!r}"
        )
        return

    hello_check = facts.get("helloCheck") or {}
    if scenario["pathMode"] == "stale":
        scenario["gapId"] = GAP_STALE_PATH
        scenario["expectedCurrent"] = (
            "the extension resolves 'yom' from PATH only; with a stale PATH "
            "the explicit check is cancelled and produces no diagnostics, "
            "although %LOCALAPPDATA%\\Programs\\Yom\\bin is on the user PATH"
        )
        if (
            hello_check.get("attempted") is True
            and hello_check.get("cancelled") is True
            and facts.get("processPathHasYomBin") is False
        ):
            scenario["classification"] = "expected-gap"
            scenario["gapPresent"] = True
            scenario["observedSummary"] = (
                "check cancelled with stale PATH (CLI not discovered); "
                f"processPathHasYomBin={facts.get('processPathHasYomBin')!r}"
            )
        elif (
            hello_check.get("attempted") is True
            and hello_check.get("cancelled") is not True
            and not hello_check.get("diagnostics")
        ):
            scenario["classification"] = "pass"
            scenario["gapPresent"] = False
            scenario["observedSummary"] = "check succeeded despite stale PATH (discovery works)"
        else:
            scenario["classification"] = "unexpected-failure"
            scenario["gapPresent"] = None
            scenario["observedSummary"] = f"unexpected stale-PATH check result: {hello_check!r}"
        return

    # Development + refreshed PATH: the documented current workaround
    # must work end to end, so anything else is a product failure.
    scenario["expectedCurrent"] = (
        "with the refreshed PATH (editor restarted after the user PATH "
        "update) the check on hello.yom is clean, the Unicode bad.yom "
        "check reports exactly E1001 at line 1, UTF-16 [17,18), and the "
        "explicit run prints 'Yom' three times"
    )
    bad_check = facts.get("badCheck") or {}
    hello_run = facts.get("helloRun") or {}
    if _full_exercise_ok(facts):
        scenario["classification"] = "pass"
        scenario["gapPresent"] = False
        scenario["observedSummary"] = (
            "refreshed-PATH check clean, Unicode E1001 at [1,17)-[1,18), run prints Yom x3"
        )
    else:
        scenario["classification"] = "unexpected-failure"
        scenario["gapPresent"] = None
        scenario["observedSummary"] = (
            f"helloCheck={hello_check!r} badCheck={bad_check!r} helloRun={hello_run!r}"
        )


DISCOVERY_EXPECTED = {
    "stale": "stale PATH (no Yom bin): the installed CLI is still found and hello.yom checks clean",
    "refreshed": "refreshed PATH: clean hello check, Unicode E1001 at [1,17)-[1,18), run prints Yom x3",
    "valid-override": "valid yom.cliPath wins over a decoy PATH yom.exe and a hidden standard install; hello.yom checks clean",
    "invalid-override": "invalid yom.cliPath cancels with no diagnostics and no silent fallback to the installed CLI",
    "missing-cli": "no CLI reachable (stale PATH, no override, standard install hidden): check cancels with no diagnostics",
    "untrusted": "untrusted workspace: isTrusted is false and check and run both cancel without invoking the CLI",
}


def classify_discovery(scenario: dict, launch: dict) -> None:
    """Strict DX.03 expectations: every unmet expectation fails."""
    facts = _classify_prefix(scenario, launch)
    if facts is None:
        return
    kind = scenario.get("kind") or "unknown"
    scenario["expectedCurrent"] = DISCOVERY_EXPECTED.get(kind, "unknown discovery scenario")
    if (facts.get("processPathHasYomBin") is not (scenario["pathMode"] == "refreshed")
            or facts.get("isTrusted") is not (kind != "untrusted")):
        scenario["classification"] = "unexpected-failure"
        scenario["observedSummary"] = "Editor PATH or workspace trust differs from the requested scenario"
        return
    commands = facts.get("yomCommands") or []
    if not (
        facts.get("languageId") == "yom"
        and facts.get("yomExtensionPresent") is True
        and "yom.check" in commands
    ):
        scenario["classification"] = "unexpected-failure"
        scenario["gapPresent"] = None
        scenario["observedSummary"] = (
            f"development extension not fully registered: languageId={facts.get('languageId')!r}, "
            f"extensionPresent={facts.get('yomExtensionPresent')!r}, commands={commands!r}"
        )
        return
    hello = facts.get("helloCheck") or {}
    hello_ok = (
        hello.get("attempted") is True
        and hello.get("cancelled") is False
        and hello.get("parseError") is False
        and hello.get("resultDiagnostics") == 0
        and hello.get("diagnostics") == []
    )
    cancelled_clean = (
        hello.get("attempted") is True
        and hello.get("cancelled") is True
        and hello.get("diagnostics") == []
    )
    cli_ok = True
    if scenario.get("expectedCliPath"):
        cli = facts.get("cliPath") or {}
        cli_ok = scenario["expectedCliPath"] in (cli.get("globalValue"), cli.get("machineValue"))
    run = facts.get("helloRun") or {}
    if kind in ("stale", "valid-override"):
        ok = hello_ok and cli_ok
    elif kind == "refreshed":
        ok = hello_ok and _full_exercise_ok(facts)
    elif kind in ("invalid-override", "missing-cli"):
        ok = cancelled_clean and cli_ok
    elif kind == "untrusted":
        ok = (
            facts.get("isTrusted") is False
            and cancelled_clean
            and run.get("attempted") is True
            and run.get("cancelled") is True
            and run.get("stdout") in (None, "")
        )
    else:
        ok = False
    if ok:
        scenario["classification"] = "pass"
        scenario["gapPresent"] = False
        scenario["observedSummary"] = f"strict {kind} expectation met: helloCheck={hello!r}"
    else:
        scenario["classification"] = "unexpected-failure"
        scenario["gapPresent"] = None
        scenario["observedSummary"] = (
            f"strict {kind} expectation unmet (cliPathFactOk={cli_ok!r}): "
            f"helloCheck={hello!r} helloRun={run!r} isTrusted={facts.get('isTrusted')!r}"
        )


# ---------------------------------------------------------------------------
# Main audit flow
# ---------------------------------------------------------------------------


def run_audit(args: argparse.Namespace, state: dict) -> int:
    if sys.platform != "win32":
        fail("windows_audit.py runs only on native Windows (windows-2025)")
    repo_root = Path(__file__).resolve().parents[3]
    runner_source = repo_root / "editors" / "vscode" / "tests" / "installed" / "audit_test_runner.js"
    development_extension = repo_root / "editors" / "vscode"
    work_root = args.work_dir.resolve()
    if work_root == repo_root or repo_root in work_root.parents:
        fail("--work-dir must be outside the source checkout")
    work_root.mkdir(parents=True, exist_ok=True)
    audit_root = args.output.resolve().parent
    audit_root.mkdir(parents=True, exist_ok=True)
    (audit_root / "logs").mkdir(parents=True, exist_ok=True)

    state["host"] = {
        "platform": platform.platform(),
        "pythonVersion": sys.version.split()[0],
        "runnerName": os.environ.get("RUNNER_NAME"),
        "runnerOs": os.environ.get("RUNNER_OS"),
        "imageOs": os.environ.get("ImageOS"),
        "imageVersion": os.environ.get("ImageVersion"),
        "localAppData": os.environ.get("LOCALAPPDATA"),
        "clOnPath": shutil.which("cl.exe") is not None,
        "includeVarPresent": "INCLUDE" in os.environ,
        "libVarPresent": "LIB" in os.environ,
    }

    if not runner_source.is_file() or not (development_extension / "package.json").is_file():
        scenario = base_scenario("harness-prerequisites", "harness", "n/a")
        scenario["observedSummary"] = (
            f"probe runner or development extension missing under {repo_root}"
        )
        add_scenario(state, scenario)
        return 1

    # --- Download and verify the pinned Alpha 1 archive. ---
    archive_path = work_root / "download" / ZIP_NAME
    state["archive"] = {
        "name": ZIP_NAME,
        "url": ZIP_URL,
        "tag": ALPHA1_TAG,
        "version": ALPHA1_VERSION,
        "sha256Expected": ZIP_SHA256,
        "sha256Observed": None,
    }
    try:
        observed_hash = download_archive(archive_path)
    except Exception as error:  # network, HTTP, disk
        state["archive"]["error"] = f"{type(error).__name__}: {error}"
        scenario = base_scenario("archive-download", "harness", "n/a")
        scenario["status"] = "failed"
        scenario["observedSummary"] = f"download failed: {error}"
        add_scenario(state, scenario)
        return 1
    state["archive"]["sha256Observed"] = observed_hash
    state["archive"]["sizeBytes"] = archive_path.stat().st_size
    if observed_hash != ZIP_SHA256:
        scenario = base_scenario("archive-checksum", "harness", "n/a")
        scenario["status"] = "failed"
        scenario["classification"] = "unexpected-failure"
        scenario["observedSummary"] = (
            f"SHA-256 mismatch: observed {observed_hash}, expected {ZIP_SHA256}"
        )
        add_scenario(state, scenario)
        return 1

    # --- Extract, verify layout, install per-user. ---
    extract_dir = Path(tempfile.mkdtemp(prefix="extract-", dir=work_root))
    extract_zip(archive_path, extract_dir)
    roots = [entry for entry in extract_dir.iterdir() if entry.is_dir()]
    package_root = roots[0] if len(roots) == 1 else None
    required = ("VERSION", "bin/yom.exe", "examples/hello.yom")
    if package_root is None or any(
        not (package_root / Path(*rel.split("/"))).is_file() for rel in required
    ):
        scenario = base_scenario("archive-layout", "harness", "n/a")
        scenario["status"] = "failed"
        scenario["classification"] = "unexpected-failure"
        scenario["observedSummary"] = (
            f"archive layout does not contain {required}: roots={[p.name for p in roots]}"
        )
        add_scenario(state, scenario)
        return 1
    version_text = (package_root / "VERSION").read_text(encoding="utf-8")

    local_app_data = os.environ.get("LOCALAPPDATA")
    if not local_app_data:
        fail("LOCALAPPDATA is not set; cannot model the per-user installation")
    install_root = Path(local_app_data) / "Programs" / "Yom"
    yom_bin_dir = install_root / "bin"
    yom_exe = yom_bin_dir / "yom.exe"
    backup_root = work_root / "preexisting-yom-install"
    had_install = install_root.exists()
    state["cli"] = {
        "installRoot": str(install_root),
        "yomExe": str(yom_exe),
        "packageVersionFile": version_text.strip(),
        "preexistingInstallBackedUp": had_install,
        "userPathHadBinBefore": None,
        "userPathHasBinAfter": None,
        "yomVersionOutput": None,
    }
    if had_install:
        if backup_root.exists():
            shutil.rmtree(backup_root) if backup_root.is_dir() else backup_root.unlink()
        install_root.rename(backup_root)
    original_user_path_existed, original_user_path = read_user_path()
    user_path_changed = False
    try:
        shutil.copytree(package_root, install_root)
        if not yom_exe.is_file():
            fail(f"per-user installation did not produce {yom_exe}")

        entries_before = path_entries(original_user_path)
        target = normalized_dir(str(yom_bin_dir))
        state["cli"]["userPathHadBinBefore"] = any(
            normalized_dir(e) == target for e in entries_before
        )
        user_path = original_user_path
        if not state["cli"]["userPathHadBinBefore"]:
            separator = os.pathsep if user_path else ""
            user_path = f"{user_path}{separator}{yom_bin_dir}"
            write_user_path(user_path)
            user_path_changed = True
        after_existed, after_user_path = read_user_path()
        state["cli"]["userPathHasBinAfter"] = any(
            normalized_dir(e) == target for e in path_entries(after_user_path)
        ) if after_existed else False

        stale_path = path_without_dir(os.environ.get("PATH", ""), yom_bin_dir)
        refreshed_path, refreshed_from_user_path = path_with_dir_from_user(
            stale_path, after_user_path if after_existed else user_path, yom_bin_dir
        )
        state["cli"]["refreshedPathFromUserPath"] = refreshed_from_user_path

        def scenario_env(path_mode: str) -> dict[str, str]:
            env = os.environ.copy()
            env.pop("YOM_CC", None)
            env["PATH"] = stale_path if path_mode == "stale" else refreshed_path
            return env

        # --- Direct installed-CLI sanity (absolute .exe, no PATH). ---
        direct = base_scenario("cli-direct", "cli", "n/a")
        direct["expectedCurrent"] = (
            f"installed yom.exe prints 'yom {ALPHA1_VERSION.split('-', 1)[0]}' for "
            "--version, checks the installed hello.yom cleanly and runs it "
            "(Yom three times)"
        )
        direct_root = work_root / "cli-direct"
        direct_root.mkdir(parents=True, exist_ok=True)
        direct_env = scenario_env("stale")
        hello_installed = install_root / "examples" / "hello.yom"
        try:
            version_out = run_direct([str(yom_exe), "--version"], cwd=direct_root, env=direct_env)
            state["cli"]["yomVersionOutput"] = version_out.stdout.decode("utf-8", "replace").strip()
            check_out = run_direct(
                [str(yom_exe), "check", str(hello_installed)], cwd=direct_root, env=direct_env
            )
            run_out = run_direct(
                [str(yom_exe), "run", str(hello_installed)], cwd=direct_root, env=direct_env
            )
            direct["facts"] = {
                "versionExitCode": version_out.returncode,
                "checkExitCode": check_out.returncode,
                "runExitCode": run_out.returncode,
                "runStdout": run_out.stdout.decode("utf-8", "replace"),
            }
            expected_version = f"yom {ALPHA1_VERSION.split('-', 1)[0]}\n".encode()
            if (
                version_out.returncode == 0
                and version_out.stdout == expected_version
                and check_out.returncode == 0
                and check_out.stdout == b""
                and check_out.stderr == b""
                and run_out.returncode == 0
                and run_out.stdout == HELLO_STDOUT
            ):
                direct["status"] = "observed"
                direct["classification"] = "pass"
                direct["observedSummary"] = "version, check and run match the Alpha 1 record"
            else:
                direct["status"] = "observed"
                direct["classification"] = "unexpected-failure"
                direct["observedSummary"] = (
                    f"version={version_out.stdout!r} checkExit={check_out.returncode} "
                    f"run={run_out.stdout!r} runExit={run_out.returncode}"
                )
        except Exception as error:
            direct["status"] = "failed"
            direct["classification"] = "unexpected-failure"
            direct["observedSummary"] = f"direct CLI invocation failed: {error}"
        add_scenario(state, direct)

        # --- Installed VS Code discovery. Its version is taken from
        # the in-host probe observations below (vscode.version); no
        # separate Code.exe --version launch is made. ---
        code_exe = locate_code_exe(args.code_exe)
        state["vscode"] = {
            "exe": str(code_exe) if code_exe else None,
            "version": None,
            "versionSource": None,
        }

        # --- Fixtures outside the checkout, under a path with spaces. ---
        fixture_dir = work_root / "audit fixtures"
        fixture_dir.mkdir(parents=True, exist_ok=True)
        fixture_hello = fixture_dir / "hello.yom"
        fixture_bad = fixture_dir / "bad.yom"
        shutil.copyfile(hello_installed, fixture_hello)
        bad_text = 'fn main():\n    print("\u00e9\U0001f600") @\n'
        fixture_bad.write_text(bad_text, encoding="utf-8", newline="\n")
        state["fixtures"] = {
            "helloSha256": sha256_file(fixture_hello),
            "helloSource": "installed Alpha 1 examples/hello.yom (byte copy)",
            "badSource": 'fn main(): print("<U+00E9><U+1F600>") @ (LF, UTF-8)',
            "directoryHasSpaces": " " in str(fixture_dir),
        }

        # Neutral test extension outside the checkout for the plain profile.
        probe_dir = work_root / "probe"
        probe_dir.mkdir(parents=True, exist_ok=True)
        (probe_dir / "package.json").write_text(json.dumps({
            "name": "audit-control", "publisher": "local", "version": "0.0.1",
            "engines": {"vscode": "^1.85.0"}
        }), encoding="utf-8")
        probe_runner = probe_dir / "audit_test_runner.js"
        shutil.copyfile(runner_source, probe_runner)
        state["harness"] = {
            "runnerSourceSha256": sha256_file(runner_source),
            "runnerProbeSha256": sha256_file(probe_runner),
            "developmentExtension": str(development_extension),
        }

        # --- Scenario specs for the selected mode. ---
        decoy_dir: Path | None = None
        if args.mode == "discovery":
            # A PATH-first decoy (where.exe cannot check Yom) plus a
            # full install copy under a path with spaces as the valid
            # override target; the installed exe is hidden during the
            # override and missing-CLI launches (restored in finally).
            decoy_dir = work_root / "decoy path"
            decoy_dir.mkdir(parents=True, exist_ok=True)
            where_exe = Path(os.environ.get("SystemRoot", r"C:\Windows")) / "System32" / "where.exe"
            if not where_exe.is_file():
                fail(f"PATH decoy source not found: {where_exe}")
            shutil.copyfile(where_exe, decoy_dir / "yom.exe")
            override_root = work_root / "override install with spaces"
            if override_root.exists():
                shutil.rmtree(override_root)
            shutil.copytree(install_root, override_root)
            override_exe = str(override_root / "bin" / "yom.exe")
            invalid_override = str(work_root / "missing override with spaces" / "yom.exe")
            state["discovery"] = {
                "decoyYomExe": str(decoy_dir / "yom.exe"),
                "validOverride": override_exe,
                "invalidOverride": invalid_override,
            }
            dev = {"profile": "development", "development": True}
            specs = [
                {**dev, "id": "development-stale-path", "pathMode": "stale", "kind": "stale"},
                {**dev, "id": "development-refreshed-path", "pathMode": "refreshed", "kind": "refreshed", "full": True},
                {**dev, "id": "development-valid-override", "pathMode": "stale", "kind": "valid-override", "cliPath": override_exe, "decoy": True, "hideInstalled": True},
                {**dev, "id": "development-invalid-override", "pathMode": "refreshed", "kind": "invalid-override", "cliPath": invalid_override},
                {**dev, "id": "development-missing-cli", "pathMode": "stale", "kind": "missing-cli", "hideInstalled": True},
                {**dev, "id": "development-untrusted", "pathMode": "refreshed", "kind": "untrusted", "trustRestricted": True, "exerciseRun": True, "workspaceDir": fixture_dir},
            ]
        else:
            specs = [
                {"id": "plain-stale-path", "profile": "plain", "development": False, "pathMode": "stale", "kind": "plain"},
                {"id": "plain-refreshed-path", "profile": "plain", "development": False, "pathMode": "refreshed", "kind": "plain"},
                {"id": "development-stale-path", "profile": "development", "development": True, "pathMode": "stale", "kind": "audit-stale"},
                {"id": "development-refreshed-path", "profile": "development", "development": True, "pathMode": "refreshed", "kind": "audit-refreshed", "full": True},
            ]

        if code_exe is None:
            state["vscode"]["versionError"] = "no installed VS Code Code.exe found"
            for spec in specs:
                scenario = base_scenario(spec["id"], spec["profile"], spec["pathMode"])
                scenario["kind"] = spec["kind"]
                scenario["observedSummary"] = "installed native VS Code not found"
                add_scenario(state, scenario)
            return 1

        # --- The clean-profile launches. ---
        for spec in specs:
            scenario = base_scenario(spec["id"], spec["profile"], spec["pathMode"])
            scenario["kind"] = spec["kind"]
            if spec.get("cliPath"):
                scenario["expectedCliPath"] = spec["cliPath"]
            env = scenario_env(spec["pathMode"])
            if spec.get("decoy") and decoy_dir is not None:
                env["PATH"] = str(decoy_dir) + os.pathsep + env.get("PATH", "")
            hidden_exe = yom_exe.with_name("yom.exe.hidden-by-harness") if spec.get("hideInstalled") else None
            if hidden_exe is not None:
                yom_exe.rename(hidden_exe)
            try:
                launch = launch_vscode(
                    code_exe=code_exe,
                    scenario_id=spec["id"],
                    profile=spec["profile"],
                    development_extension=development_extension if spec["development"] else None,
                    probe_runner=probe_runner,
                    fixture_hello=fixture_hello,
                    fixture_bad=fixture_bad,
                    yom_bin_dir=yom_bin_dir,
                    base_env=env,
                    work_root=work_root,
                    audit_root=audit_root,
                    timeout_seconds=args.launch_timeout_seconds,
                    cli_path=spec.get("cliPath"),
                    full=bool(spec.get("full")),
                    exercise_run=bool(spec.get("exerciseRun")),
                    trust_restricted=bool(spec.get("trustRestricted")),
                    workspace_dir=spec.get("workspaceDir"),
                )
            finally:
                if hidden_exe is not None and hidden_exe.is_file():
                    hidden_exe.rename(yom_exe)
            if args.mode == "discovery":
                classify_discovery(scenario, launch)
            else:
                classify_launch(scenario, launch)
            if not state["vscode"].get("version"):
                observed_version = (scenario.get("facts") or {}).get("vscodeVersion")
                if observed_version:
                    state["vscode"]["version"] = observed_version
                    state["vscode"]["versionSource"] = "in-host probe vscode.version"
            add_scenario(state, scenario)
    finally:
        if user_path_changed:
            try:
                if original_user_path_existed:
                    write_user_path(original_user_path)
                else:
                    delete_user_path()
            except OSError:
                pass
        shutil.rmtree(install_root, ignore_errors=True)
        if backup_root.exists():
            backup_root.rename(install_root)

    return 1 if any(is_failure(s) for s in state["scenarios"]) else 0


def summarize(state: dict, exit_code: int) -> dict:
    failures = [s["id"] for s in state["scenarios"] if is_failure(s)]
    gaps = [
        {"gapId": s["gapId"], "scenario": s["id"]}
        for s in state["scenarios"]
        if s["classification"] == "expected-gap"
    ]
    return {
        "status": "fail" if exit_code != 0 else "pass",
        "failureScenarios": failures,
        "expectedGaps": gaps,
        "scenarios": [
            {
                "id": s["id"],
                "status": s["status"],
                "classification": s["classification"],
                "gapId": s["gapId"],
                "gapPresent": s["gapPresent"],
            }
            for s in state["scenarios"]
        ],
    }


def write_output(output: Path, state: dict, exit_code: int) -> None:
    state["summary"] = summarize(state, exit_code)
    state["generatedAt"] = now_iso()
    output.parent.mkdir(parents=True, exist_ok=True)
    tmp = output.with_suffix(output.suffix + ".tmp")
    tmp.write_text(json.dumps(state, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    tmp.replace(output)
    # Guarantee the uploaded log glob matches even when the audit
    # aborted before any VS Code launch produced a log.
    job_label = str(state.get("job") or "windows-audit")
    logs_dir = output.parent / "logs"
    logs_dir.mkdir(parents=True, exist_ok=True)
    if not any(logs_dir.glob("*.log")):
        (logs_dir / f"{job_label}.log").write_text(
            f"{job_label} aborted before any VS Code launch; result={state['summary']['status']}\n",
            encoding="utf-8",
        )
    lines = [
        "",
        f"## DX.05 {job_label} (Alpha 1 CLI)",
        "",
        f"- Result: **{state['summary']['status']}** (exit {exit_code})",
        f"- Source SHA: `{state.get('sourceSha')}`",
        f"- Archive SHA-256 observed: `{state.get('archive', {}).get('sha256Observed')}`",
        f"- VS Code: `{state.get('vscode', {}).get('version')}` at `{state.get('vscode', {}).get('exe')}`",
        "",
        "| Scenario | Status | Classification | Gap |",
        "|---|---|---|---|",
    ]
    for entry in state["summary"]["scenarios"]:
        lines.append(
            f"| {entry['id']} | {entry['status']} | {entry['classification']} | {entry['gapId'] or '-'} |"
        )
    if state["summary"]["expectedGaps"]:
        lines += ["", "Expected current product gaps (deferred, not failures):"]
        for gap in state["summary"]["expectedGaps"]:
            lines.append(f"- `{gap['gapId']}` in {gap['scenario']}")
    if state["summary"]["failureScenarios"]:
        lines += ["", f"Failing scenarios: {', '.join(state['summary']['failureScenarios'])}"]
    summary_path = os.environ.get("GITHUB_STEP_SUMMARY")
    if summary_path:
        try:
            with open(summary_path, "a", encoding="utf-8") as handle:
                handle.write("\n".join(lines) + "\n")
        except OSError:
            pass
    for entry in state["summary"]["scenarios"]:
        print(
            f"{job_label} {entry['id']}: {entry['status']} "
            f"classification={entry['classification']} gap={entry['gapId']}"
        )
    print(f"{job_label} observations: {output}")
    print(f"{job_label} result: {state['summary']['status']}")


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--work-dir", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    parser.add_argument("--code-exe", default=None, help="path to installed Code.exe (auto-detected)")
    parser.add_argument(
        "--mode",
        choices=("audit", "discovery"),
        default="audit",
        help="audit: expected-gap-tolerant DX.01 audit; discovery: strict DX.03 qualification",
    )
    parser.add_argument(
        "--source-sha",
        default=os.environ.get("EXPECTED_SHA") or os.environ.get("GITHUB_SHA"),
    )
    parser.add_argument("--launch-timeout-seconds", type=int, default=LAUNCH_TIMEOUT_SECONDS)
    args = parser.parse_args(argv)
    if args.launch_timeout_seconds < 30:
        parser.error("--launch-timeout-seconds must be at least 30")
    return args


def main(argv: list[str] | None = None) -> int:
    args = parse_args(argv)
    state: dict = {
        "schemaVersion": 1,
        "job": f"windows-{args.mode}",
        "mode": args.mode,
        "sourceSha": args.source_sha,
        "generatedAt": None,
        "archive": {},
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
        exit_code = run_audit(args, state)
    except SystemExit as error:
        if error.code in (0, None):
            raise
        # A fail() inside the audit: still emit observations so the
        # uploaded artifact explains the missing-prerequisite failure.
        scenario = base_scenario("harness-fatal", "harness", "n/a")
        scenario["status"] = "failed"
        scenario["observedSummary"] = f"audit aborted: {error.code}"
        add_scenario(state, scenario)
        exit_code = 1
    except Exception as error:  # harness bug: still emit observations
        import traceback

        traceback.print_exc()
        scenario = base_scenario("harness-fatal", "harness", "n/a")
        scenario["status"] = "failed"
        scenario["observedSummary"] = f"unhandled harness error: {type(error).__name__}: {error}"
        add_scenario(state, scenario)
        exit_code = 1
    write_output(args.output.resolve(), state, exit_code)
    return exit_code


if __name__ == "__main__":
    sys.exit(main())
