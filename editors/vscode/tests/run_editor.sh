#!/usr/bin/env bash
# Single fail-fast validation pipeline for the isolated P3.24
# `editor` rbuild profile (project YomEditor, image
# rbuild-yom-editor:1). This is the profile's defaultCommand:
#
#   rbuild --profile editor
#
# Steps, in order, each aborting the whole run on failure:
#   1. tool preflight (python3, node, cargo, code, xvfb-run, xauth)
#   2. python3 editors/vscode/tests/static_smoke.py
#   3. node --test editors/vscode/tests/unit.test.js
#   4. cargo build --locked -p yom-cli
#   5. python3 editors/vscode/tests/cli_smoke.py target/debug/yom
#   6. TextMate tokenization of the synthetic fixture, and of all
#      seven Core examples, using VS Code's bundled
#      vscode-textmate/oniguruma under ELECTRON_RUN_AS_NODE
#      (tests/textmate_smoke.js; scopes, not colours). The
#      examples step is part of final integration and must only
#      run once P3.22 is accepted.
#   7. bash editors/vscode/tests/editor_smoke.sh target/debug/yom
#      (bounded internally; requires the in-host completion marker
#      written by editor_test_runner.js, verified by editor_smoke.sh)
#   8. python3 editors/vscode/tests/lsp_smoke.py --cli <abs yom>
#      --code <VS Code binary> (DX.10 real-server host test:
#      completion, hover, definition, signature help, formatting,
#      live diagnostics; requires the YOM_LSP_SMOKE_PASSED marker
#      written by lsp_test_runner.js, verified by the launcher)
#
# The whole pipeline is bounded by YOM_EDITOR_TIMEOUT_SECONDS
# (default 1800) via timeout(1): rbuild's .rbuild.json schema has
# no profile timeout key, so the bound lives here, not in the
# profile. Queue waiting for a busy container is a separate rbuild
# client concern (--no-wait / --queue-timeout).
#
# A completion marker is written only after every step succeeds:
#   <repo>/target/yom-editor-smoke/passed.txt
# inside the dedicated editor target volume. Any stale marker from
# a previous run is removed before step 1, so a present marker with
# the exact first line YOM_EDITOR_PROFILE_PASSED is evidence that
# this run completed in-host; a failed or timed-out run leaves no
# marker. Override the location with YOM_EDITOR_MARKER_FILE.
set -u

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../../.." && pwd)"
cd "$REPO_ROOT"

echo "== Yom editor profile pipeline =="
echo "repo: $REPO_ROOT"

# Outer bound: re-exec under timeout(1) once. timeout runs the
# inner pipeline in its own process group and kills that group on
# TERM, then KILL after the grace period, exiting 124.
if [ -z "${YOM_EDITOR_WRAPPED:-}" ]; then
  TOTAL_TIMEOUT="${YOM_EDITOR_TIMEOUT_SECONDS:-1800}"
  case "$TOTAL_TIMEOUT" in
    ''|*[!0-9]*)
      echo "Invalid YOM_EDITOR_TIMEOUT_SECONDS: $TOTAL_TIMEOUT" >&2
      exit 2
      ;;
  esac
  if [ "$TOTAL_TIMEOUT" -lt 1 ]; then
    echo "YOM_EDITOR_TIMEOUT_SECONDS must be at least 1" >&2
    exit 2
  fi
  echo "Bounding the whole pipeline to ${TOTAL_TIMEOUT}s (YOM_EDITOR_TIMEOUT_SECONDS)."
  YOM_EDITOR_WRAPPED=1 exec timeout -k 15s "${TOTAL_TIMEOUT}s" \
    env YOM_EDITOR_WRAPPED=1 bash "$SCRIPT_DIR/run_editor.sh" "$@"
fi

set -euo pipefail

MARKER_FILE="${YOM_EDITOR_MARKER_FILE:-$REPO_ROOT/target/yom-editor-smoke/passed.txt}"
case "$MARKER_FILE" in
  /*) ;;
  *) MARKER_FILE="$(pwd)/$MARKER_FILE" ;;
esac
mkdir -p "$(dirname "$MARKER_FILE")"
rm -f "$MARKER_FILE"
echo "Completion marker (written only on full success): $MARKER_FILE"

step() {
  echo ""
  echo "== $1 =="
}

fail_prereq() {
  echo "MISSING PREREQUISITE: $1" >&2
  exit 2
}

step "Tool preflight"
for tool in python3 node cargo xvfb-run xauth timeout; do
  command -v "$tool" >/dev/null 2>&1 || fail_prereq "'$tool' is not on PATH in the editor image"
done
CODE_BIN="${YOM_CODE_BIN:-/usr/share/code/code}"
test -x "$CODE_BIN" || fail_prereq "VS Code binary not executable at $CODE_BIN (set YOM_CODE_BIN)"
python3 --version
node --version
cargo --version
xvfb-run -a true
# Do not use `code --version` here: as root it needs a
# --user-data-dir, and under a display it launches the GUI main
# process and hangs (observed job 20261226T222434Z-2e1b31c0efed,
# killed by the pipeline timeout in preflight). The installed
# product.json is the deterministic version source; capture it
# once and reuse it for the completion marker below.
CODE_APP_DIR="${YOM_CODE_APP_DIR:-$(dirname "$CODE_BIN")/resources/app}"
test -f "$CODE_APP_DIR/product.json" || fail_prereq "VS Code product.json not found at $CODE_APP_DIR/product.json"
CODE_VERSION="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1], encoding="utf-8"))["version"])' "$CODE_APP_DIR/product.json")"
echo "$CODE_VERSION"
echo "xvfb-run + Xvfb + xauth preflight OK"

step "Static smoke (python3)"
python3 editors/vscode/tests/static_smoke.py

step "Node unit tests"
node --test editors/vscode/tests/unit.test.js

step "Locked CLI build"
cargo build --locked -p yom-cli
test -x target/debug/yom || fail_prereq "cargo build did not produce target/debug/yom"

step "CLI smoke against the real binary"
python3 editors/vscode/tests/cli_smoke.py target/debug/yom

step "TextMate tokenization (synthetic fixture, real bundled engine)"
env ELECTRON_RUN_AS_NODE=1 YOM_CODE_APP_DIR="$CODE_APP_DIR" "$CODE_BIN" editors/vscode/tests/textmate_smoke.js --synthetic

step "TextMate tokenization (seven Core examples, real bundled engine)"
env ELECTRON_RUN_AS_NODE=1 YOM_CODE_APP_DIR="$CODE_APP_DIR" "$CODE_BIN" editors/vscode/tests/textmate_smoke.js --examples

step "Editor smoke in headless VS Code"
YOM_EDITOR_SMOKE_TIMEOUT_SECONDS="${YOM_EDITOR_SMOKE_TIMEOUT_SECONDS:-600}" \
  bash editors/vscode/tests/editor_smoke.sh target/debug/yom

step "LSP host smoke in headless VS Code (DX.10, real yom lsp server)"
python3 editors/vscode/tests/lsp_smoke.py \
  --cli "$(pwd)/target/debug/yom" \
  --code "$CODE_BIN"

step "Writing verified completion marker"
TMP_MARKER="$MARKER_FILE.tmp.$$"
CARGO_VERSION="$(cargo --version)"
{
  echo "YOM_EDITOR_PROFILE_PASSED"
  echo "completedAt=$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  echo "node=$(node --version)"
  echo "cargo=${CARGO_VERSION%%$'\n'*}"
  echo "code=${CODE_VERSION%%$'\n'*}"
  echo "steps=static_smoke,unit_tests,cli_build,cli_smoke,textmate_synthetic,textmate_examples,editor_smoke,lsp_smoke"
} > "$TMP_MARKER"
mv "$TMP_MARKER" "$MARKER_FILE"

if [ "$(head -n 1 "$MARKER_FILE")" != "YOM_EDITOR_PROFILE_PASSED" ]; then
  echo "Completion marker verification failed for $MARKER_FILE" >&2
  exit 1
fi
cat "$MARKER_FILE"
echo ""
echo "Yom editor profile pipeline PASSED (all steps, in-host)."
