#!/usr/bin/env python3
"""Static checks for the P3.24 VS Code extension.

This script needs only Python 3. It validates the checked-in files:
JSON manifests parse, contributions are wired to files that exist,
the grammar/language configuration/snippets cover the supported
syntax, the JavaScript sources stay dependency-free, spawn the CLI
without a shell, gate on workspace trust, keep stale responses out,
and document the required fixtures.

It does NOT verify editor behaviour (highlighting, indentation on
Enter, diagnostics in the Problems panel) or real CLI behaviour.
Those need Node.js, VS Code, and a built `yom` binary on the remote
host; see tests/editor_smoke.sh and tests/cli_smoke.py.

Run: rbuild python3 editors/vscode/tests/static_smoke.py
"""

import ast
import json
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent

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


def load_json(rel):
    with open(ROOT / rel, encoding="utf-8") as handle:
        return json.load(handle)


def read_text(rel):
    return (ROOT / rel).read_text(encoding="utf-8")


REQUIRED_FILES = [
    "package.json",
    "language-configuration.json",
    "syntaxes/yom.tmLanguage.json",
    "snippets/yom.json",
    ".vscodeignore",
    "README.md",
    "src/extension.js",
    "src/lib.js",
    "src/lsp.js",
    "tests/unit.test.js",
    "tests/static_smoke.py",
    "tests/cli_smoke.py",
    "tests/editor_smoke.sh",
    "tests/editor_test_runner.js",
    "tests/lsp_test_runner.js",
    "tests/lsp_smoke.py",
    "tests/lsp_smoke.sh",
]


def check_files_exist():
    for rel in REQUIRED_FILES:
        check((ROOT / rel).is_file(), f"exists: {rel}")


def check_package():
    pkg = load_json("package.json")
    check(not pkg.get("dependencies"), "package.json has no runtime dependencies")
    check(not pkg.get("devDependencies"), "package.json has no dev dependencies")
    check(pkg.get("engines", {}).get("vscode"), "package.json declares a VS Code engine")
    check((ROOT / pkg.get("main", "")).is_file(), "package.json main entry exists")

    contributes = pkg.get("contributes", {})
    languages = contributes.get("languages", [])
    check(len(languages) == 1 and languages[0].get("id") == "yom",
          "exactly one language contributed: yom")
    if languages:
        check(languages[0].get("extensions") == [".yom"],
              "yom language is bound to .yom files")
        config_path = languages[0].get("configuration", "")
        check((ROOT / config_path).is_file(),
              "language configuration file exists")

    defaults = contributes.get("configurationDefaults", {}).get("[yom]", {})
    check(defaults.get("editor.insertSpaces") is True
          and defaults.get("editor.tabSize") == 4
          and defaults.get("editor.detectIndentation") is False,
          "Yom defaults to four spaces even for a new file")
    grammars = contributes.get("grammars", [])
    check(len(grammars) == 1 and grammars[0].get("scopeName") == "source.yom",
          "grammar scopeName is source.yom")
    if grammars:
        check((ROOT / grammars[0].get("path", "")).is_file(), "grammar file exists")

    snippets = contributes.get("snippets", [])
    check(len(snippets) == 1 and (ROOT / snippets[0].get("path", "")).is_file(),
          "snippet file exists")

    command_ids = sorted(c.get("command") for c in contributes.get("commands", []))
    check(command_ids == ["yom.build", "yom.check", "yom.run", "yom.test"],
          "exactly the four explicit commands are contributed")

    props = contributes.get("configuration", {}).get("properties", {})
    cli_path = props.get("yom.cliPath", {})
    check(cli_path.get("type") == "string", "yom.cliPath is a string setting")
    check(cli_path.get("scope") == "machine",
          "yom.cliPath is machine-scoped (workspace settings cannot set it)")
    check(props.get("yom.checkOnSave", {}).get("default") is True,
          "yom.checkOnSave defaults to true")
    lsp_enabled = props.get("yom.lsp.enabled", {})
    check(lsp_enabled.get("type") == "boolean", "yom.lsp.enabled is a boolean setting")
    check(lsp_enabled.get("default") is True, "yom.lsp.enabled defaults to true")
    check(lsp_enabled.get("scope") == "window", "yom.lsp.enabled is window-scoped")

    check("onLanguage:yom" in pkg.get("activationEvents", []),
          "extension activates on the yom language")

    trust = pkg.get("capabilities", {}).get("untrustedWorkspaces", {})
    check(trust.get("supported") is True,
          "Restricted Mode is explicitly supported (extension activates there)")
    check("Restricted Mode" in trust.get("description", ""),
          "Restricted Mode description is declared")
    check("disabled" in trust.get("description", ""),
          "Restricted Mode description states the CLI is disabled")
    return pkg


def check_language_configuration():
    config = load_json("language-configuration.json")
    check(config.get("comments", {}).get("lineComment") == "#",
          "line comments start with #")
    brackets = {pair[0]: pair[1] for pair in config.get("brackets", []) if len(pair) == 2}
    check(brackets.get("(") == ")" and brackets.get("[") == "]" and brackets.get("{") == "}",
          "brackets (), [] and {} are configured")
    rules = config.get("indentationRules", {})
    increase = rules.get("increaseIndentPattern", "")
    check("fn" in increase and "else" in increase and "while" in increase,
          "indentation increases after fn/else if/while block headers")
    check(rules.get("decreaseIndentPattern", "").startswith("^\\s*else"),
          "indentation decreases at else lines")
    check(bool(config.get("wordPattern")), "word pattern is configured")


def check_grammar():
    grammar = load_json("syntaxes/yom.tmLanguage.json")
    check(grammar.get("scopeName") == "source.yom", "grammar scopeName is source.yom")
    patterns_text = json.dumps(grammar.get("patterns", []))
    for needle in [
        "if|else|while",
        "requires|ensures|invariant",
        "fn|let|var|struct|test|import",
        "len|to_string",
        "print|clone",
        "buffer_push",
        "string_len",
        "keyword.operator.propagation.yom",
        "entity.name.module.yom",
        "support.type.concrete.yom",
        "entity.name.enum.variant.selector.yom",
        "true|false",
        "self",
        "mut|take",
        "usize",
        "i32",
        "#.*",
    ]:
        check(needle in patterns_text, f"grammar covers: {needle}")


def check_snippets():
    snippets = load_json("snippets/yom.json")
    prefixes = []
    for name, snippet in snippets.items():
        prefix = snippet.get("prefix")
        if isinstance(prefix, list):
            prefixes.extend(prefix)
        else:
            prefixes.append(prefix)
        check(bool(prefix) and bool(snippet.get("body")),
              f"snippet '{name}' has a prefix and body")
    for expected in ["fn", "main", "if", "else if", "while", "test", "struct", "len",
                     "to_string", "print", "let", "var", "enum", "resource", "with",
                     "match", "import", "ensures", "ensures-ok", "ensures-err"]:
        check(expected in prefixes, f"snippet prefix present: {expected}")


def check_javascript_sources():
    src_files = sorted((ROOT / "src").glob("**/*.js"))
    check(bool(src_files), "src/ contains JavaScript sources")
    builtins = {"assert", "child_process", "crypto", "fs", "os", "path", "string_decoder"}
    combined = ""
    for src in src_files:
        text = src.read_text(encoding="utf-8")
        combined += text + "\n"
        for spec in re.findall(r"require\(\s*['\"]([^'\"]+)['\"]\s*\)", text):
            if spec.startswith("."):
                target = (src.parent / spec)
                check(target.with_suffix(".js").is_file() or (target / "index.js").is_file(),
                      f"{src.name} resolves relative require {spec}")
            elif spec == "vscode":
                check(src.name == "extension.js",
                      "only extension.js requires the vscode module")
            elif spec.startswith("node:"):
                check(spec[5:] in builtins or spec[5:].split("/")[0] in builtins,
                      f"{src.name} uses only Node builtins ({spec})")
            else:
                check(spec in builtins,
                      f"{src.name} uses only Node builtins ({spec})")
    check("spawn(" in combined, "extension spawns the CLI")
    check("shell: false" in combined, "CLI spawn uses shell: false")
    check(not re.search(r"shell\s*:\s*true", combined), "no shell: true anywhere in src/")
    check(not re.search(r"\bexec\s*\(", combined), "no shell exec( anywhere in src/")
    check("execSync" not in combined and "spawnSync" not in combined,
          "no synchronous process execution in src/")
    for command in ["yom.check", "yom.run", "yom.build", "yom.test"]:
        check(f"registerCommand('{command}'" in combined,
              f"extension registers {command}")
    check("onDidSaveTextDocument" in combined, "check-on-save is wired")
    check("onDidCloseTextDocument" in combined,
          "closing a document clears its diagnostics bookkeeping")
    check("vscode.workspace.isTrusted" in combined, "workspace trust is checked")
    check(".inspect('cliPath')" in combined,
          "cliPath is read per-scope so workspace values can be ignored")
    check("diagnosticCollection.delete" in combined,
          "diagnostics are deleted when a document closes")
    check("stdio: ['ignore', 'pipe', 'pipe']" in combined,
          "CLI stdin is explicitly ignored")
    check("StringDecoder" in combined, "streamed output uses StringDecoder")
    check("killProcessTree" in combined, "CLI descendants are terminated as a group")
    check("workbench.action.openSettingsJson" in combined and "revealSetting" in combined,
          "settings action reveals yom.cliPath precisely")
    # The save handler runs check only.
    start = combined.find("onDidSaveTextDocument")
    end = combined.find("onDidCloseTextDocument")
    if start >= 0 and end > start:
        save_block = combined[start:end]
        check("runCheck(document, 'save')" in save_block, "save runs check")
        check("runExplicit" not in save_block and "buildArgv('run'" not in save_block,
              "save never runs, builds, or tests the program")
    for needle in ["registerCompletionItemProvider", "registerHoverProvider",
                   "registerDefinitionProvider", "registerSignatureHelpProvider",
                   "registerDocumentFormattingEditProvider", "publishDiagnostics",
                   "didOpen", "didChange", "didClose", "yom lsp",
                   "trustedRoots", "onDidChangeWorkspaceFolders",
                   "createFileSystemWatcher", "didChangeWatchedFiles",
                   "yomGeneration"]:
        check(needle in combined, f"extension/LSP client wires: {needle}")
    lib = read_text("src/lib.js")
    for needle in ["schema_version", "RequestGate", "resolveCliPath", "ignoredWorkspace",
                   "parseCheckJson", "byteOffset", "machineValue", "canAutoCheckDocument",
                   "isCheckResultCurrent", "LspMessageParser", "encodeLspMessage",
                   "isPublishDiagnosticsCurrent", "nextSyncAction",
                   "extractCompletionItems", "normalizeSignatureHelp",
                   "extractDefinitionLocations", "capabilityEnabled",
                   "trustedRootsFromFolders", "localFileUriString",
                   "YomGenerationTracker", "isValidYomGeneration",
                   "isLspReplyCurrent", "normalizeWatchedFileChanges",
                   "buildWatchedFilesParams", "WATCHED_FILE_GLOB_PATTERNS",
                   "isWatchedFileUri"]:
        check(needle in lib, f"lib.js contains {needle}")
    lsp_client = read_text("src/lsp.js")
    for needle in ["textDocument/didOpen", "textDocument/didChange", "textDocument/didClose",
                   "$/cancelRequest", "shutdown", "closeDocument",
                   "initializationOptions", "trustedRoots",
                   "workspace/didChangeWatchedFiles", "yomGeneration"]:
        check(needle in lsp_client, f"lsp.js contains {needle}")
    check("require('vscode')" not in lsp_client and 'require("vscode")' not in lsp_client,
          "lsp.js does not require the vscode module (plain-Node testable)")


def check_python_runners_parse():
    for rel in ["tests/static_smoke.py", "tests/cli_smoke.py"]:
        try:
            ast.parse(read_text(rel), filename=rel)
            check(True, f"parses as Python: {rel}")
        except SyntaxError as err:
            check(False, f"parses as Python: {rel} ({err})")


def check_unicode_fixture_constants():
    # Recompute the task fixture independently of the JavaScript tests.
    text = 'fn main():\n    print("\u00e9\U0001f600") @\n'
    at = text.index("@")
    byte_offset = len(text[:at].encode("utf-8"))
    check(byte_offset == 31, "LF fixture @ is at UTF-8 byte 31")
    line = text.split("\n")[1]
    utf16_before = len(line[:line.index("@")].encode("utf-16-le")) // 2
    check(utf16_before == 17, "LF fixture @ is at UTF-16 unit 17 of line 2 (index 1)")
    crlf = text.replace("\n", "\r\n")
    crlf_offset = len(crlf[:crlf.index("@")].encode("utf-8"))
    check(crlf_offset == 32, "CRLF fixture @ is at UTF-8 byte 32")


def check_editor_and_cli_runners():
    editor_script = read_text("tests/editor_smoke.sh")
    for needle in ["xvfb-run", "--extensionDevelopmentPath", "--extensionTestsPath",
                   "MISSING PREREQUISITE"]:
        check(needle in editor_script, f"editor_smoke.sh handles: {needle}")
    cli_script = read_text("tests/cli_smoke.py")
    for needle in ["--json", '"run"', '"build"', '"test"', "dir with spaces"]:
        check(needle in cli_script, f"cli_smoke.py exercises: {needle}")
    runner = read_text("tests/editor_test_runner.js")
    for needle in ["yom.check", "yom.run", "yom.build", "yom.test"]:
        check(needle in runner, f"editor_test_runner.js exercises {needle}")
    lsp_runner = read_text("tests/lsp_test_runner.js")
    for needle in ["vscode.executeCompletionItemProvider", "vscode.executeHoverProvider",
                   "vscode.executeDefinitionProvider", "vscode.executeSignatureHelpProvider",
                   "vscode.executeFormatDocumentProvider", "YOM_LSP_SMOKE_PASSED",
                   "YOM_LSP_SMOKE_CLI", "updateWorkspaceFolders",
                   "project workspace", "arithmetic", "yom.toml",
                   "closed dependency disk change", "dependency overlay"]:
        check(needle in lsp_runner, f"lsp_test_runner.js exercises {needle}")
    extension_source = read_text("src/extension.js")
    check("getConfiguration('yom').get('trustedRoots')" not in extension_source,
          "no setting can grant trusted roots (folders only)")
    lsp_launcher = read_text("tests/lsp_smoke.py")
    for needle in ["YOM_LSP_SMOKE_PASSED", "MISSING PREREQUISITE", "extensionTestsPath",
                   "xvfb-run"]:
        check(needle in lsp_launcher, f"lsp_smoke.py handles: {needle}")
    ignore = read_text(".vscodeignore")
    check("tests/**" in ignore, ".vscodeignore excludes tests from packaging")


def check_readme():
    readme = read_text("README.md")
    for needle in ["yom.cliPath", "else if", "len(", "to_string(", "checkOnSave",
                   "yom.lsp.enabled", "yom lsp", "lsp_smoke.py",
                   "untrusted", "static_smoke.py", "editor_smoke.sh", "cli_smoke.py"]:
        check(needle in readme, f"README documents: {needle}")


def main():
    check_files_exist()
    if FAILURES:
        print(f"\n{len(FAILURES)} of {CHECKS} static checks FAILED (missing files).")
        return 1
    check_package()
    check_language_configuration()
    check_grammar()
    check_snippets()
    check_javascript_sources()
    check_python_runners_parse()
    check_unicode_fixture_constants()
    check_editor_and_cli_runners()
    check_readme()
    print(f"\n{CHECKS - len(FAILURES)}/{CHECKS} static checks passed.")
    print("Static checks only: editor behaviour and real CLI behaviour are NOT verified here.")
    if FAILURES:
        print("Failures:")
        for failure in FAILURES:
            print(f"  - {failure}")
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
