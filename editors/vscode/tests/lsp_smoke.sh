#!/usr/bin/env bash
# DX.10 LSP host test wrapper for Linux/rbuild: delegates to the
# cross-platform Python launcher, which owns prerequisite checks
# (exit 77, never a pass), the headless VS Code launch, the timeout,
# and completion-marker verification.
#
# Usage:
#   rbuild --profile editor bash editors/vscode/tests/lsp_smoke.sh [<path-to-yom-binary>]
#   YOM_CLI=/absolute/path/to/yom bash editors/vscode/tests/lsp_smoke.sh
# With neither argument nor YOM_CLI, the CLI defaults to the
# absolute path <repo>/target/debug/yom. The VS Code binary comes
# from YOM_CODE_BIN (default /usr/share/code/code in the editor
# image). GitHub Actions should call lsp_smoke.py directly with its
# downloaded VS Code binary; see README.md.
set -u

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../../.." && pwd)"

YOM_CLI_PATH="${1:-${YOM_CLI:-$REPO_ROOT/target/debug/yom}}"
case "$YOM_CLI_PATH" in
  /*) ;;
  *) YOM_CLI_PATH="$REPO_ROOT/$YOM_CLI_PATH" ;;
esac

exec python3 "$SCRIPT_DIR/lsp_smoke.py" --cli "$YOM_CLI_PATH" "${@:2}"
