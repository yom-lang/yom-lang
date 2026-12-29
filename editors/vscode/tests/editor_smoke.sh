#!/usr/bin/env bash
# Real editor smoke test for the P3.24 VS Code extension.
#
# Usage:
#   rbuild bash editors/vscode/tests/editor_smoke.sh <path-to-yom-binary>
# or:
#   YOM_CLI=/absolute/path/to/yom rbuild bash editors/vscode/tests/editor_smoke.sh
# With neither argument nor YOM_CLI, the CLI defaults to the
# absolute path <repo>/target/debug/yom. A relative CLI path is
# resolved against the repository root (not the caller's cwd), so
# the path handed to the editor host is always absolute.
#
# This launches a real (headless) VS Code with the extension loaded
# from editors/vscode/ and runs tests/editor_test_runner.js inside
# it. There is no mock editor and no substitute CLI: if `code`,
# `xvfb-run` (on Linux), or the Yom binary is missing, the script
# exits 77 with a MISSING PREREQUISITE message. Exit 77 is the
# conventional "prerequisite unavailable" code; scripts wrapping this
# one must treat it as "not validated", never as a pass.
#
# The editor process is bounded by YOM_EDITOR_SMOKE_TIMEOUT_SECONDS
# (default 600) via timeout(1) in the foreground. (Launching under
# setsid in the background was tried and abandoned: the VS Code
# launcher returns immediately in that mode, the test host never
# runs to completion, and no marker is written.) A zero exit code
# alone is never trusted:
# the in-host runner must write the completion marker
# ($YOM_EDITOR_SMOKE_MARKER inside the temporary profile dir, first
# line YOM_EDITOR_SMOKE_PASSED) after every assertion passes, and
# this script verifies that marker before reporting success.
#
# VS Code runs with a temporary --user-data-dir profile (removed on
# exit unless KEEP_EDITOR_SMOKE_DIR is set) seeded with telemetry
# off and updates disabled, plus --disable-telemetry and
# --disable-crash-reporter.
set -u

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
EXT_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
REPO_ROOT="$(cd "$EXT_DIR/../.." && pwd)"
# Launch the Electron binary directly, not the `code` launcher
# script on PATH (/usr/share/code/bin/code): the launcher returns
# immediately after handing off to a detached instance, so the
# test host never runs under our timeout/marker supervision.
CODE_BIN="${YOM_CODE_BIN:-/usr/share/code/code}"
export YOM_CODE_APP_DIR="${YOM_CODE_APP_DIR:-$(dirname "$CODE_BIN")/resources/app}"

missing=0
for tool in xvfb-run xauth; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    echo "MISSING PREREQUISITE: '$tool' is not on PATH" >&2
    missing=1
  fi
done
if [ ! -x "$CODE_BIN" ]; then
  echo "MISSING PREREQUISITE: VS Code Electron binary not executable at $CODE_BIN (set YOM_CODE_BIN)" >&2
  missing=1
fi

YOM_CLI_PATH="${1:-${YOM_CLI:-$REPO_ROOT/target/debug/yom}}"
if [ -z "$YOM_CLI_PATH" ]; then
  echo "MISSING PREREQUISITE: pass the path to a built yom binary as argument 1 or set YOM_CLI" >&2
  missing=1
else
  case "$YOM_CLI_PATH" in
    /*) ;;
    *)
      YOM_CLI_PATH="$REPO_ROOT/$YOM_CLI_PATH"
      ;;
  esac
  if [ ! -f "$YOM_CLI_PATH" ]; then
    echo "MISSING PREREQUISITE: no Yom binary at $YOM_CLI_PATH" >&2
    missing=1
  fi
fi

if [ "$missing" -ne 0 ]; then
  echo "Editor smoke test NOT run. Put VS Code (code) and xvfb-run on PATH and provide a built yom binary on the rbuild host first (no installs are performed by this script)." >&2
  exit 77
fi

if [ ! -f "$REPO_ROOT/examples/hello.yom" ]; then
  echo "MISSING PREREQUISITE: $REPO_ROOT/examples/hello.yom not found" >&2
  exit 77
fi

WORK_DIR="$(mktemp -d)"
cleanup() {
  if [ -z "${KEEP_EDITOR_SMOKE_DIR:-}" ]; then
    rm -rf "$WORK_DIR"
  else
    echo "Kept smoke directory: $WORK_DIR"
  fi
}
trap cleanup EXIT

export YOM_EDITOR_SMOKE_CLI="$YOM_CLI_PATH"
export YOM_EDITOR_SMOKE_MARKER="$WORK_DIR/editor-smoke-passed.txt"
export YOM_EDITOR_SMOKE_EXAMPLES_DIR="$REPO_ROOT/examples/core"

TIMEOUT_SECONDS="${YOM_EDITOR_SMOKE_TIMEOUT_SECONDS:-600}"
case "$TIMEOUT_SECONDS" in
  ''|*[!0-9]*)
    echo "Invalid YOM_EDITOR_SMOKE_TIMEOUT_SECONDS: $TIMEOUT_SECONDS" >&2
    exit 2
    ;;
esac
if [ "$TIMEOUT_SECONDS" -lt 1 ]; then
  echo "YOM_EDITOR_SMOKE_TIMEOUT_SECONDS must be at least 1" >&2
  exit 2
fi

# Temporary VS Code profile: telemetry off, updates off, no window
# restore. The whole directory is removed by the EXIT trap unless
# KEEP_EDITOR_SMOKE_DIR is set.
# Exercise the disk-only command and save-check fallback in this profile.
# lsp_smoke.py launches a separate live-buffer profile with LSP enabled.
mkdir -p "$WORK_DIR/user-data/User"
cat > "$WORK_DIR/user-data/User/settings.json" <<'EOF'
{
  "telemetry.telemetryLevel": "off",
  "yom.lsp.enabled": false,
  "editor.insertSpaces": false,
  "editor.tabSize": 2,
  "update.mode": "none",
  "extensions.autoUpdate": false,
  "window.restoreWindows": "none"
}
EOF

echo "Launching headless VS Code (extension: $EXT_DIR, CLI: $YOM_CLI_PATH, timeout: ${TIMEOUT_SECONDS}s)"

# xvfb-run gives the Editor a display on headless Linux hosts. The
# --extensionTestsPath runner is tests/editor_test_runner.js, which
# exits nonzero when any in-editor assertion fails. No workspace
# folder is opened on purpose: the runner creates its own files
# under the system temp directory, and an empty window cannot be
# blocked by a workspace-trust prompt in a headless host.
#
# Foreground under timeout(1): without --foreground, timeout
# runs the command in its own process group and signals that
# group on expiry (TERM, then KILL after the grace period),
# exiting 124 (or 137 if KILL was needed).
LOG_FILE="$WORK_DIR/code.log"
timeout -k 15s "${TIMEOUT_SECONDS}s" xvfb-run -a "$CODE_BIN" \
  --no-sandbox \
  --disable-gpu \
  --disable-dev-shm-usage \
  --disable-telemetry \
  --disable-crash-reporter \
  --user-data-dir="$WORK_DIR/user-data" \
  --extensions-dir="$WORK_DIR/extensions" \
  --extensionDevelopmentPath="$EXT_DIR" \
  --extensionTestsPath="$EXT_DIR/tests/editor_test_runner.js" \
  --disable-extensions >"$LOG_FILE" 2>&1
status=$?

cat "$LOG_FILE"

if [ "$status" -eq 124 ] || [ "$status" -eq 137 ]; then
  echo "Editor smoke test TIMED OUT after ${TIMEOUT_SECONDS}s." >&2
  exit 124
fi

if [ "$status" -ne 0 ]; then
  echo "Editor smoke test FAILED with exit code $status." >&2
  exit "$status"
fi

# Trust the in-host completion marker, not the exit code alone: it
# is written by editor_test_runner.js only after every in-editor
# assertion has passed, inside this same VS Code process tree.
MARKER_LINE="$(head -n 1 "$YOM_EDITOR_SMOKE_MARKER" 2>/dev/null || true)"
if [ "$MARKER_LINE" != "YOM_EDITOR_SMOKE_PASSED" ]; then
  echo "Editor smoke test FAILED: in-host completion marker missing or invalid at $YOM_EDITOR_SMOKE_MARKER" >&2
  exit 1
fi
if ! grep -qx "cli=$YOM_CLI_PATH" "$YOM_EDITOR_SMOKE_MARKER"; then
  echo "Editor smoke test FAILED: completion marker does not name the CLI that was run" >&2
  exit 1
fi

echo "Editor smoke test passed. Verified in-host completion marker:"
cat "$YOM_EDITOR_SMOKE_MARKER"
exit 0
