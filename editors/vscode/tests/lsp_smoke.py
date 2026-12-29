#!/usr/bin/env python3
"""Real VS Code host test launcher for the DX.10 LSP client.

Launches a real (headless) VS Code with this extension loaded from
``editors/vscode/`` and runs ``tests/lsp_test_runner.js`` inside it
against an absolute path to a built ``yom`` binary (the runner
exercises the real ``yom lsp`` stdio server: completion, hover,
definition, signature help, formatting and live diagnostics). No
mock editor and no substitute server: missing prerequisites exit 77
("not validated", never a pass), and a zero VS Code exit code alone
is never trusted -- the runner must write the completion marker
(first line ``YOM_LSP_SMOKE_PASSED``, second line ``cli=<path>``)
and this launcher verifies it.

The temporary profile disables VS Code workspace trust
(`security.workspace.trust.enabled: false`) purely so the runner
can add its temporary project folders through
``updateWorkspaceFolders`` without a headless trust prompt: the
runner's project section then exercises the real restart path
(fresh `trustedRoots` grants on the new folders, watched
dependency files). Restricted Mode itself cannot be produced or
verified in this host and stays covered by the unit tests; this
profile setting is not a product claim.

This is the entry point GitHub Actions should use (see README.md,
"DX.10 host test in Actions"). It is stdlib-only and cross-platform:

  Linux (Actions ubuntu runner or the rbuild editor image):
      python3 editors/vscode/tests/lsp_smoke.py \
          --cli "$PWD/target/debug/yom" --code /path/to/VSCode-linux-x64/code

  Windows (Actions windows-2025 runner, PowerShell):
      python editors\\vscode\\tests\\lsp_smoke.py `
          --cli "$PWD\\target\\debug\\yom.exe" `
          --code "$env:ProgramFiles\\Microsoft VS Code\\Code.exe"

``--code`` defaults to ``YOM_CODE_BIN``, then the conventional
install location for the host platform. On Linux the Electron
binary is launched directly (the ``code`` launcher script detaches
and cannot be supervised); when no DISPLAY is present the command
is wrapped in ``xvfb-run -a``. The editor process is bounded by
``--timeout-seconds`` / ``YOM_LSP_SMOKE_TIMEOUT_SECONDS``
(default 600).
"""

import argparse
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent  # editors/vscode
REPO_ROOT = ROOT.parents[1]


def default_code() -> Path | None:
    env_bin = os.environ.get("YOM_CODE_BIN")
    if env_bin:
        return Path(env_bin)
    if sys.platform.startswith("win"):
        candidates = []
        program_files = os.environ.get("ProgramFiles")
        if program_files:
            candidates.append(Path(program_files) / "Microsoft VS Code" / "Code.exe")
        local_app_data = os.environ.get("LOCALAPPDATA")
        if local_app_data:
            candidates.append(
                Path(local_app_data) / "Programs" / "Microsoft VS Code" / "Code.exe"
            )
        for candidate in candidates:
            if candidate.is_file():
                return candidate
        return candidates[0] if candidates else None
    return Path("/usr/share/code/code")


def missing(message: str) -> int:
    print(f"MISSING PREREQUISITE: {message}", file=sys.stderr)
    return 77


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--cli",
        help="absolute path to a built yom binary (default: $YOM_CLI or <repo>/target/debug/yom)",
    )
    parser.add_argument(
        "--code",
        help="absolute path to the VS Code binary (default: $YOM_CODE_BIN or the conventional install path)",
    )
    parser.add_argument("--timeout-seconds", type=int, default=None)
    args = parser.parse_args(argv)

    cli_value = args.cli or os.environ.get("YOM_CLI") or str(REPO_ROOT / "target" / "debug" / "yom")
    cli = Path(cli_value)
    if cli.suffix == "" and sys.platform.startswith("win") and (Path(str(cli) + ".exe").is_file()):
        cli = Path(str(cli) + ".exe")
    if not cli.is_absolute():
        cli = (REPO_ROOT / cli).resolve()
    if not cli.is_file():
        return missing(f"no Yom binary at {cli} (build it first, e.g. cargo build --locked -p yom-cli)")

    code = Path(args.code) if args.code else default_code()
    if code is None or not code.is_file():
        return missing(
            f"VS Code binary not found at {code} (pass --code or set YOM_CODE_BIN)"
        )
    if not code.is_absolute():
        code = code.resolve()

    timeout_raw = (
        args.timeout_seconds
        if args.timeout_seconds is not None
        else os.environ.get("YOM_LSP_SMOKE_TIMEOUT_SECONDS", "600")
    )
    try:
        timeout_seconds = int(timeout_raw)
    except (TypeError, ValueError):
        print(f"Invalid timeout: {timeout_raw!r}", file=sys.stderr)
        return 2
    if timeout_seconds < 1:
        print("timeout must be at least 1 second", file=sys.stderr)
        return 2

    is_windows = sys.platform.startswith("win")
    xvfb = None
    if not is_windows and not os.environ.get("DISPLAY"):
        xvfb = shutil.which("xvfb-run")
        if xvfb is None:
            return missing("'xvfb-run' is not on PATH and DISPLAY is unset (install xvfb on Linux runners)")

    with tempfile.TemporaryDirectory(prefix="yom-lsp-smoke-") as work:
        work_dir = Path(work)
        user_dir = work_dir / "user-data" / "User"
        user_dir.mkdir(parents=True, exist_ok=True)
        (user_dir / "settings.json").write_text(
            json.dumps(
                {
                    "telemetry.telemetryLevel": "off",
                    "update.mode": "none",
                    "extensions.autoUpdate": False,
                    "editor.wordBasedSuggestions": "off",
                    "window.restoreWindows": "none",
                    # Test-profile only: lets the runner add temp
                    # project folders without a trust prompt so the
                    # trusted-roots restart path runs for real.
                    # Restricted Mode is covered by unit tests.
                    "security.workspace.trust.enabled": False,
                    "security.workspace.trust.startupPrompt": "never",
                },
                indent=2,
            )
            + "\n",
            encoding="utf-8",
        )
        marker = work_dir / "lsp-smoke-passed.txt"
        # Adding the first folder to an empty window reloads the extension
        # host. Append to an existing multi-root workspace instead.
        (work_dir / "seed").mkdir()
        workspace = work_dir / "test.code-workspace"
        workspace.write_text(json.dumps({"folders": [{"path": "seed"}]}), encoding="utf-8")
        log_file = work_dir / "code.log"

        command = [str(code)]
        if not is_windows:
            command += ["--no-sandbox", "--disable-gpu", "--disable-dev-shm-usage"]
        app_dir = os.environ.get("YOM_CODE_APP_DIR")
        if app_dir:
            env_extra = {"YOM_CODE_APP_DIR": app_dir}
        else:
            env_extra = {}
        command += [
            "--disable-telemetry",
            "--disable-crash-reporter",
            f"--user-data-dir={work_dir / 'user-data'}",
            f"--extensions-dir={work_dir / 'extensions'}",
            f"--extensionDevelopmentPath={ROOT}",
            f"--extensionTestsPath={ROOT / 'tests' / 'lsp_test_runner.js'}",
            "--disable-extensions",
            str(workspace),
        ]
        if xvfb:
            command = [xvfb, "-a", *command]

        env = {
            **os.environ,
            **env_extra,
            "YOM_LSP_SMOKE_CLI": str(cli),
            "YOM_LSP_SMOKE_MARKER": str(marker),
        }
        print(f"Launching headless VS Code LSP host test (extension: {ROOT}, CLI: {cli}, timeout: {timeout_seconds}s)")
        try:
            with open(log_file, "wb") as log:
                status = subprocess.run(
                    command,
                    stdout=log,
                    stderr=subprocess.STDOUT,
                    env=env,
                    timeout=timeout_seconds,
                    check=False,
                ).returncode
        except subprocess.TimeoutExpired:
            print(f"LSP host test TIMED OUT after {timeout_seconds}s.", file=sys.stderr)
            print(log_file.read_text(encoding="utf-8", errors="replace"), file=sys.stderr)
            return 124

        log_text = log_file.read_text(encoding="utf-8", errors="replace")
        print(log_text)
        if status != 0:
            print(f"LSP host test FAILED with exit code {status}.", file=sys.stderr)
            return status

        marker_lines = marker.read_text(encoding="utf-8").splitlines() if marker.is_file() else []
        if not marker_lines or marker_lines[0] != "YOM_LSP_SMOKE_PASSED":
            print("LSP host test FAILED: in-host completion marker missing or invalid.", file=sys.stderr)
            return 1
        if len(marker_lines) < 2 or marker_lines[1] != f"cli={cli}":
            print("LSP host test FAILED: completion marker does not name the CLI that was run.", file=sys.stderr)
            return 1
        print("LSP host test passed. Verified in-host completion marker:")
        print(marker.read_text(encoding="utf-8"))
    return 0


if __name__ == "__main__":
    sys.exit(main())
