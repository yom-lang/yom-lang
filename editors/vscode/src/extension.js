'use strict';

// Yom extension entry point.
//
// Live language features (DX.10) come from the installed `yom lsp`
// stdio server (see lsp.js): the extension sends buffer text with
// full-sync didOpen/didChange and maps standard LSP replies to
// completion, hover, definition, signature help, formatting, and
// versioned diagnostics. Queries never save the buffer and never
// execute user code. When no server is available (older CLI without
// `lsp`, Restricted Mode, or `yom.lsp.enabled` off), saving a file
// still runs only `yom check --json <file>` with a separate argv
// array and no shell. Running, building, and testing are explicit
// commands. Every CLI or server invocation is gated on workspace
// trust and resolves its executable from user settings only
// (see lib.js).
//
// Project mode (DX.09/10 trusted integration): the server starts
// buffer-only and reads project files from disk only under roots
// this client explicitly grants at initialize time
// (`initializationOptions.yom.trustedRoots` = the absolute local
// workspace folders, filtered in lib.js). Folder or trust changes
// restart the server with fresh grants, dropping every snapshot.
// Disk changes to closed dependencies arrive through a file
// watcher as workspace/didChangeWatchedFiles. Every
// project-affecting notification carries one global
// `params.yomGeneration`; replies and diagnostics stamped with an
// older generation (a dependency changed underneath them) are
// discarded. Older servers that echo no generation keep working
// through the per-document version check alone.

const vscode = require('vscode');
const { spawn } = require('child_process');
const fs = require('fs');
const path = require('path');
const lib = require('./lib');
const { LspClient } = require('./lsp');

let diagnosticCollection;
let output;
let statusItem;
let gate;
let lspClient;
let lspStartInFlight = null;
let lspStartingRootsKey = null;
let lspLastFailureAt = 0;
let lspLastFailureExecutable = null;
// JSON of the trusted roots the running server was initialized
// with; a mismatch means the grants changed under a live server
// and it must restart before anything else is sent to it.
let lspInitTrustedRootsKey = null;
let lspWorkspaceRestartInFlight = null;
const lspDiagnosticUris = new Map();
let extensionVersion = 'unknown';
const activeChildren = new Set();
const suppressedSaveChecks = new Set();
const warnedWorkspaceValues = new Set();
const notifiedMissingExecutables = new Set();

function logLine(message) {
  if (output) {
    output.appendLine(message);
  }
}

function setStatus(text) {
  if (statusItem) {
    statusItem.text = text;
  }
}

function timeoutMs() {
  const value = vscode.workspace.getConfiguration('yom').get('timeoutSeconds');
  return lib.timeoutMsFromSeconds(value);
}

function openCliPathSettings() {
  // Reveal the exact setting in the user settings JSON (available
  // since VS Code 1.81; the extension requires ^1.85). A plain
  // string query to openSettings only pre-fills search and does
  // not reliably land on this setting.
  const promise = vscode.commands.executeCommand('workbench.action.openSettingsJson', {
    revealSetting: { key: 'yom.cliPath', edit: true },
  });
  if (promise && typeof promise.catch === 'function') {
    promise.catch(() => undefined);
  }
}

function showErrorWithSettings(message) {
  logLine(`[yom] ${message}`);
  const action = 'Open User Settings';
  const promise = vscode.window.showErrorMessage(message, action);
  if (promise && typeof promise.then === 'function') {
    promise.then((choice) => {
      if (choice === action) {
        openCliPathSettings();
      }
    });
  }
}

function showError(message) {
  logLine(`[yom] ${message}`);
  const promise = vscode.window.showErrorMessage(message);
  if (promise && typeof promise.catch === 'function') {
    promise.catch(() => undefined);
  }
}

// Returns the detailed resolveCliPath result, or null after reporting
// why no CLI invocation may happen. Save-triggered (non-explicit)
// failures are logged only, so saving in an untrusted workspace or
// with a broken override does not pop an error on every save; the
// ignored-workspace log line is bounded to once per distinct value.
function resolveExecutableDetailed(explicit) {
  const inspect = vscode.workspace.getConfiguration('yom').inspect('cliPath');
  const resolved = lib.resolveCliPath(inspect, vscode.workspace.isTrusted, process.platform);
  if (resolved.ignoredWorkspace) {
    const key = JSON.stringify([
      inspect ? inspect.workspaceValue : undefined,
      inspect ? inspect.workspaceFolderValue : undefined,
    ]);
    if (!warnedWorkspaceValues.has(key)) {
      warnedWorkspaceValues.add(key);
      logLine(
        '[yom] Ignored a yom.cliPath value from workspace or folder settings. ' +
          'Only the user setting is honoured, so a repository cannot choose the program the editor runs.'
      );
    }
  }
  if (!resolved.ok) {
    if (explicit === false) {
      logLine(`[yom] ${resolved.message}`);
    } else {
      showErrorWithSettings(resolved.message);
    }
    return null;
  }
  return resolved;
}

function isFilePath(candidate) {
  try {
    return fs.statSync(candidate).isFile();
  } catch (ignored) {
    return false;
  }
}

function synthesizedSpawnError(executable) {
  const err = new Error(`spawn ${executable} ENOENT`);
  err.code = 'ENOENT';
  err.syscall = 'spawn';
  err.path = executable;
  return err;
}

// Applies the Windows discovery policy in lib.js (explicit user
// setting, then PATH, then the per-user install for the default
// only; never a workspace or working-directory candidate) and
// returns the executable to spawn, or a synthesized ENOENT when a
// bare Windows name resolved nowhere and must not be spawned.
function prepareExecutable(resolved) {
  const prepared = lib.prepareExecutablePath(resolved, {
    platform: process.platform,
    env: process.env,
    exists: isFilePath,
  });
  if (prepared.usedFallback) {
    logLine(
      `[yom] "${resolved.executable}" was not found on PATH; ` +
        `using the per-user Yom installation at ${prepared.executable}.`
    );
  }
  return {
    executable: prepared.executable,
    spawnError: prepared.spawnErrorCode ? synthesizedSpawnError(prepared.executable) : null,
    missingHint: prepared.missingHint || '',
  };
}

async function executeCli(resolved, argv, options) {
  const prepared = prepareExecutable(resolved);
  logLine(`[yom] ${JSON.stringify([prepared.executable].concat(argv))}`);
  if (prepared.spawnError) {
    return {
      executable: prepared.executable,
      missingHint: prepared.missingHint,
      result: {
        exitCode: null,
        signal: null,
        timedOut: false,
        spawnError: prepared.spawnError,
        stdout: Buffer.alloc(0),
        stderr: Buffer.from(prepared.spawnError.message),
      },
    };
  }
  const result = await spawnCli(prepared.executable, argv, options);
  return { executable: prepared.executable, missingHint: '', result };
}

function reportSpawnFailure(result, executable, explicit, missingHint) {
  if (!result.spawnError) {
    return false;
  }
  const err = result.spawnError;
  const isMissing = err && err.code === 'ENOENT';
  const message = isMissing
    ? `Could not find the Yom CLI "${executable}". Set yom.cliPath in your user settings to the full path of the yom executable, or install it and make sure it is on PATH.${missingHint || ''}`
    : `Could not start the Yom CLI "${executable}": ${err && err.message ? err.message : err}`;
  logLine(`[yom] ${message}`);
  if (explicit) {
    showErrorWithSettings(message);
  } else if (!notifiedMissingExecutables.has(executable)) {
    // A save-triggered failure must not pop an error on every save.
    notifiedMissingExecutables.add(executable);
    const action = 'Open User Settings';
    const promise = vscode.window.showWarningMessage(message, action);
    if (promise && typeof promise.then === 'function') {
      promise.then((choice) => {
        if (choice === action) {
          openCliPathSettings();
        }
      });
    }
  }
  return true;
}

// Terminates a spawned CLI and, on POSIX, its whole process
// group (the CLI is spawned detached there, so descendants such
// as a `yom run` program share its group). On Windows there is no
// portable group kill without Job Objects, so only the direct
// child is terminated and a spawned program may survive; that
// limitation is documented in the README. Descendants that put
// themselves in a new session can also escape the group on POSIX.
function killProcessTree(child, signal) {
  if (!child) {
    return;
  }
  if (process.platform !== 'win32' && typeof child.pid === 'number') {
    try {
      process.kill(-child.pid, signal);
      return;
    } catch (ignored) {
      // Fall through to killing the direct child.
    }
  }
  try {
    child.kill(signal);
  } catch (ignored) {
    // Process already gone.
  }
}

// Spawns the CLI with a separate argv array and no shell. Stdin is
// explicitly ignored, so a program under `run`/`test` sees EOF
// instead of inheriting or blocking on the editor's stdin.
// Resolves for every process outcome (nonzero exit, spawn
// failure, timeout) so callers decide how to report it; it
// rejects only on internal misuse.
function spawnCli(executable, argv, options) {
  const opts = options || {};
  const onStdout = opts.onStdout || null;
  const onStderr = opts.onStderr || null;
  return new Promise((resolve) => {
    let child;
    try {
      child = spawn(executable, argv, {
        shell: false,
        windowsHide: true,
        // Own process group on POSIX so timeouts/deactivation can
        // terminate descendants too (see killProcessTree).
        detached: process.platform !== 'win32',
        stdio: ['ignore', 'pipe', 'pipe'],
        cwd: opts.cwd || undefined,
      });
    } catch (err) {
      resolve({
        exitCode: null,
        signal: null,
        timedOut: false,
        spawnError: err,
        stdout: Buffer.alloc(0),
        stderr: Buffer.from(String(err && err.message ? err.message : err)),
      });
      return;
    }
    activeChildren.add(child);
    const stdoutChunks = [];
    const stderrChunks = [];
    let timedOut = false;
    let settled = false;
    let killTimer = null;
    const timer = setTimeout(() => {
      timedOut = true;
      killProcessTree(child, 'SIGTERM');
      killTimer = setTimeout(() => {
        killProcessTree(child, 'SIGKILL');
      }, 2000);
      if (typeof killTimer.unref === 'function') {
        killTimer.unref();
      }
    }, opts.timeoutMs || lib.DEFAULT_COMMAND_TIMEOUT_MS);
    function finish(result) {
      if (settled) {
        return;
      }
      settled = true;
      clearTimeout(timer);
      if (killTimer) {
        clearTimeout(killTimer);
      }
      activeChildren.delete(child);
      resolve({
        exitCode: result.exitCode,
        signal: result.signal || null,
        timedOut,
        spawnError: result.spawnError || null,
        stdout: Buffer.concat(stdoutChunks),
        stderr: Buffer.concat(stderrChunks),
      });
    }
    if (child.stdout) {
      child.stdout.on('data', (chunk) => {
        stdoutChunks.push(chunk);
        if (onStdout) {
          onStdout(chunk);
        }
      });
    }
    if (child.stderr) {
      child.stderr.on('data', (chunk) => {
        stderrChunks.push(chunk);
        if (onStderr) {
          onStderr(chunk);
        }
      });
    }
    child.on('error', (err) => {
      finish({ exitCode: null, spawnError: err });
    });
    child.on('close', (code, signal) => {
      finish({ exitCode: code, signal });
    });
  });
}

function severityToVscode(severity) {
  switch (severity) {
    case 'warning':
      return vscode.DiagnosticSeverity.Warning;
    case 'note':
      return vscode.DiagnosticSeverity.Information;
    case 'error':
    default:
      return vscode.DiagnosticSeverity.Error;
  }
}

function toVscodeRange(range) {
  return new vscode.Range(
    range.start.line,
    range.start.character,
    range.end.line,
    range.end.character
  );
}

function toVscodeDiagnostic(mapped, uri) {
  const diagnostic = new vscode.Diagnostic(
    toVscodeRange(mapped.range),
    mapped.message,
    severityToVscode(mapped.severity)
  );
  diagnostic.code = mapped.code;
  diagnostic.source = 'yom';
  if (mapped.related && mapped.related.length > 0) {
    diagnostic.relatedInformation = mapped.related.map(
      (entry) =>
        new vscode.DiagnosticRelatedInformation(
          new vscode.Location(uri, toVscodeRange(entry.range)),
          entry.message
        )
    );
  }
  // Compiler fixes are intentionally not offered or applied here:
  // P3.24 has no code actions, and a fix must never be applied blindly.
  return diagnostic;
}

function setCliDiagnostic(uri, text, message) {
  const range = lib.rangeFromSpan(text, 0, 0);
  const diagnostic = new vscode.Diagnostic(
    toVscodeRange(range),
    message,
    vscode.DiagnosticSeverity.Error
  );
  diagnostic.code = 'yom-vscode-cli';
  diagnostic.source = 'yom-vscode';
  diagnosticCollection.set(uri, [diagnostic]);
}

function workspaceFolderPathFor(document) {
  const folder = vscode.workspace.getWorkspaceFolder(document.uri);
  return folder ? folder.uri.fsPath : path.dirname(document.uri.fsPath);
}

async function runCheck(document, trigger) {
  const explicit = trigger === 'command';
  // Disk byte offsets must never be mapped onto unsaved text.
  // Explicit commands save first, so this only fires for stale
  // automatic triggers racing an edit.
  if (document.isDirty || !lib.isFileUriScheme(document.uri.scheme)) {
    logLine('[yom] Skipped check for a dirty or non-file document.');
    return { skipped: 'dirty-or-non-file' };
  }
  const uriKey = document.uri.toString();
  // Live LSP diagnostics (DX.10) are computed from the current
  // buffer text and supersede the save-triggered disk check while
  // the server owns this document. The explicit Check command
  // still re-checks the saved file on disk.
  if (
    trigger === 'save' &&
    lspClient &&
    lspClient.isReady &&
    lspClient.isDocumentOpen(uriKey) &&
    lspEnabled() &&
    vscode.workspace.isTrusted
  ) {
    logLine('[yom] Skipped save check: live LSP diagnostics for the current buffer are authoritative.');
    return { skipped: 'lsp-live' };
  }
  const token = gate.begin(uriKey);
  const versionAtStart = document.version;
  const sourcePath = document.uri.fsPath;
  const resolved = resolveExecutableDetailed(explicit);
  if (resolved === null) {
    gate.invalidate(uriKey);
    return { cancelled: true };
  }
  const argv = lib.buildArgv('check', sourcePath);
  setStatus('$(sync~spin) Yom: checking');
  let outcome;
  try {
    outcome = await executeCli(resolved, argv, {
      cwd: workspaceFolderPathFor(document),
      timeoutMs: timeoutMs(),
    });
  } finally {
    setStatus('$(file-code) Yom');
  }
  const executable = outcome.executable;
  const result = outcome.result;
  if (reportSpawnFailure(result, executable, explicit, outcome.missingHint)) {
    return { cancelled: true };
  }
  if (result.timedOut) {
    logLine('[yom] Check timed out; keeping the previous diagnostics.');
    return { cancelled: true, timedOut: true };
  }
  const current = vscode.workspace.textDocuments.find(
    (doc) => doc.uri.toString() === uriKey
  );
  const stillCurrent =
    Boolean(current) &&
    lib.isCheckResultCurrent({
      tokenCurrent: gate.isCurrent(uriKey, token),
      capturedVersion: versionAtStart,
      currentVersion: current ? current.version : undefined,
      documentIsDirty: current ? current.isDirty : undefined,
      workspaceIsTrusted: vscode.workspace.isTrusted,
    });
  if (!stillCurrent) {
    logLine('[yom] Discarded a stale check result for a document that changed or closed.');
    return { stale: true };
  }
  const text = current.getText();
  let parsed;
  try {
    parsed = lib.parseCheckJson(result.stdout.toString('utf8'));
  } catch (err) {
    const stderrText = result.stderr.toString('utf8').trim();
    const detail = stderrText.length > 0 ? ` Compiler stderr: ${stderrText}` : '';
    const message =
      `The Yom CLI did not return readable schema-version-1 JSON (${err.message}).${detail} ` +
      'Check the "Yom" output channel and your yom.cliPath setting.';
    logLine(`[yom] ${message}`);
    setCliDiagnostic(current.uri, text, message);
    if (explicit) {
      showErrorWithSettings(message);
    }
    return { diagnostics: 1, parseError: true };
  }
  if (result.exitCode !== 0 && result.exitCode !== 1) {
    logLine(
      `[yom] Warning: check exited with code ${result.exitCode} but returned JSON diagnostics.`
    );
  }
  const mapped = lib.mapDiagnostics(text, parsed, sourcePath);
  if (mapped.skippedCount > 0) {
    logLine(
      `[yom] Ignored ${mapped.skippedCount} diagnostic(s) reported for a different file.`
    );
  }
  diagnosticCollection.set(
    current.uri,
    mapped.diagnostics.map((entry) => toVscodeDiagnostic(entry, current.uri))
  );
  return { diagnostics: mapped.diagnostics.length };
}

// Returns true only when the document is clean on disk afterwards:
// document.save() resolves false on a cancelled/failed save, and a
// buffer edited during/right after the save is dirty again. Callers
// must abort the command on false instead of letting the CLI act on
// the stale bytes still on disk.
async function saveDocumentForCommand(document) {
  if (!document.isDirty) {
    return true;
  }
  // The explicit command runs the CLI itself after saving; suppress
  // the duplicate save-triggered check for this one save. The
  // suppression entry is always removed again, including when the
  // save is rejected or cancelled, so a later genuine save is not
  // silently swallowed.
  const uriKey = document.uri.toString();
  suppressedSaveChecks.add(uriKey);
  try {
    const saved = await document.save();
    return saved === true && !document.isDirty;
  } catch (err) {
    logLine(
      `[yom] Saving ${document.uri.fsPath} failed: ${err && err.message ? err.message : err}`
    );
    return false;
  } finally {
    suppressedSaveChecks.delete(uriKey);
  }
}

function requireYomDocument() {
  const editor = vscode.window.activeTextEditor;
  if (!editor || editor.document.languageId !== 'yom') {
    showErrorWithSettings('Open a Yom (.yom) file, then run the command again.');
    return null;
  }
  if (!lib.isFileUriScheme(editor.document.uri.scheme)) {
    showErrorWithSettings(
      'Yom commands need a saved file on disk. Untitled and virtual documents are not supported.'
    );
    return null;
  }
  return editor.document;
}

async function runExplicit(kind, document) {
  const sourcePath = document.uri.fsPath;
  const resolved = resolveExecutableDetailed(true);
  if (resolved === null) {
    return { cancelled: true };
  }
  // Belt and braces behind the command handler's save gate: never
  // launch on a dirty buffer, whose disk bytes may be stale.
  if (document.isDirty) {
    logLine('[yom] Skipped explicit command for a dirty document; the CLI would read stale disk contents.');
    return { cancelled: true, reason: 'still-dirty' };
  }
  let outputPath = null;
  let argv;
  if (kind === 'build') {
    outputPath = lib.buildOutputPath(sourcePath, workspaceFolderPathFor(document), process.platform);
    if (path.resolve(outputPath) === path.resolve(sourcePath)) {
      showErrorWithSettings('Refusing to build over the source file itself.');
      return { cancelled: true };
    }
    try {
      fs.mkdirSync(path.dirname(outputPath), { recursive: true });
    } catch (err) {
      showErrorWithSettings(
        `Could not create the build output directory for ${outputPath}: ${err.message}`
      );
      return { cancelled: true };
    }
    argv = lib.buildArgv('build', sourcePath, { outputPath });
  } else {
    argv = lib.buildArgv(kind, sourcePath);
  }
  output.show(true);
  // Stream through SEPARATE StringDecoders per stream (see
  // lib.createStreamDecoders): one shared decoder mangles a
  // multi-byte UTF-8 sequence split across pipe chunks whenever the
  // other stream's bytes arrive in between.
  const decoders = lib.createStreamDecoders();
  const outcome = await executeCli(resolved, argv, {
    cwd: workspaceFolderPathFor(document),
    timeoutMs: timeoutMs(),
    onStdout: (chunk) => output.append(decoders.writeStdout(chunk)),
    onStderr: (chunk) => output.append(decoders.writeStderr(chunk)),
  });
  const stdoutTail = decoders.endStdout();
  if (stdoutTail) {
    output.append(stdoutTail);
  }
  const stderrTail = decoders.endStderr();
  if (stderrTail) {
    output.append(stderrTail);
  }
  const executable = outcome.executable;
  const result = outcome.result;
  if (reportSpawnFailure(result, executable, true, outcome.missingHint)) {
    return {
      cancelled: true,
      exitCode: result.exitCode,
      stdout: result.stdout.toString('utf8'),
      stderr: result.stderr.toString('utf8'),
    };
  }
  if (result.timedOut) {
    logLine(`[yom] ${kind} timed out and was cancelled.`);
  } else {
    logLine(`[yom] ${kind} exited with code ${result.exitCode}.`);
  }
  return {
    ...(result.timedOut ? { cancelled: true } : {}),
    exitCode: result.exitCode,
    timedOut: result.timedOut,
    stdout: result.stdout.toString('utf8'),
    stderr: result.stderr.toString('utf8'),
    outputPath,
  };
}

function commandHandler(kind) {
  return async () => {
    const document = requireYomDocument();
    if (document === null) {
      return { cancelled: true };
    }
    // Trust and CLI-path validity are resolved BEFORE any save: a
    // denied-trust or invalid-override refusal must cause neither a
    // save nor a launch. All four commands share this gate.
    const preflight = resolveExecutableDetailed(true);
    const blockerBeforeSave = lib.preSaveBlocker({
      isTrusted: vscode.workspace.isTrusted,
      resolutionOk: preflight !== null,
    });
    if (blockerBeforeSave !== null) {
      return { cancelled: true, reason: blockerBeforeSave };
    }
    const wasDirty = document.isDirty;
    const saved = await saveDocumentForCommand(document);
    const blockerAfterSave = lib.postSaveBlocker({
      wasDirty,
      saveSucceeded: saved,
      isDirtyAfterSave: document.isDirty,
    });
    if (blockerAfterSave !== null) {
      gate.invalidate(document.uri.toString());
      showError(
        'Yom command cancelled: the file was not saved, so the CLI was not run on the previously saved contents. ' +
          'Save the file and run the command again.'
      );
      return { cancelled: true, reason: blockerAfterSave };
    }
    if (kind === 'check') {
      return runCheck(document, 'command');
    }
    return runExplicit(kind, document);
  };
}

// The tab model is updated before the close event. visibleTextEditors
// can still contain the just-closed editor until a later event.
function remainingOpenUriKeys() {
  const keys = new Set();
  const tabGroupsApi = vscode.window.tabGroups;
  if (tabGroupsApi && Array.isArray(tabGroupsApi.all)) {
    for (const group of tabGroupsApi.all) {
      for (const tab of group.tabs || []) {
        const input = tab && tab.input;
        if (input && input.uri) {
          keys.add(input.uri.toString());
        }
      }
    }
  }
  return Array.from(keys);
}

// ---------------------------------------------------------------------------
// Live language-server support (DX.10)
//
// The server is the same installed CLI (`yom lsp`), resolved and
// gated exactly like the explicit commands: user settings only,
// never in Restricted Mode, never for workspace-chosen executables.
// Providers answer from buffer text only; they never save and never
// run the user's program. A reply captured at one document version
// is discarded if the document moved on while it was in flight.
// ---------------------------------------------------------------------------

function lspEnabled() {
  try {
    return vscode.workspace.getConfiguration('yom').get('lsp.enabled') !== false;
  } catch (ignored) {
    return true;
  }
}

function lspDocLike(document) {
  return {
    uri: document.uri.toString(),
    languageId: document.languageId,
    version: document.version,
    text: document.getText(),
  };
}

function findTextDocument(uriKey) {
  return vscode.workspace.textDocuments.find((doc) => doc.uri.toString() === uriKey);
}

function isLiveTextDocument(document) {
  return Boolean(document) && findTextDocument(document.uri.toString()) === document;
}

// Clearing only URIs whose diagnostics came from the language server
// leaves ordinary save-triggered CLI diagnostics untouched.
function clearLspDiagnostics() {
  if (diagnosticCollection) {
    for (const uri of lspDiagnosticUris.values()) {
      diagnosticCollection.delete(uri);
    }
  }
  lspDiagnosticUris.clear();
}

function syncOpenDocuments() {
  if (!lspClient || !lspClient.isReady) {
    return;
  }
  for (const document of vscode.workspace.textDocuments) {
    if (lib.isLspDocumentCandidate(document)) {
      lspClient.syncDocument(lspDocLike(document));
    }
  }
}

function lspSeverityToVscode(name) {
  switch (name) {
    case 'warning':
      return vscode.DiagnosticSeverity.Warning;
    case 'information':
      return vscode.DiagnosticSeverity.Information;
    case 'hint':
      return vscode.DiagnosticSeverity.Hint;
    default:
      return vscode.DiagnosticSeverity.Error;
  }
}

function toPlainMarkdown(text) {
  const markdown = new vscode.MarkdownString(text);
  markdown.isTrusted = false;
  markdown.supportThemeIcons = false;
  return markdown;
}

// Applies one versioned publishDiagnostics. The client already
// filtered by snapshot version; re-checking the live document
// version here closes the race where an edit landed between the
// snapshot send and this notification.
function applyLspDiagnostics(params) {
  if (!params || typeof params.uri !== 'string' || !vscode.workspace.isTrusted) {
    return;
  }
  const document = findTextDocument(params.uri);
  if (!document || document.languageId !== 'yom') {
    return;
  }
  const snapshotVersion = lspClient ? lspClient.snapshotVersion(params.uri) : undefined;
  const current = lib.isPublishDiagnosticsCurrent({
    notificationVersion: params.version,
    snapshotVersion,
    isOpen: snapshotVersion !== undefined,
    workspaceIsTrusted: vscode.workspace.isTrusted,
    // A generation echo older than the latest supplied generation
    // was computed before a dependency changed: discard it even
    // when this document's own version still matches. No echo
    // (older server) falls back to the version check alone.
    notificationYomGeneration: params.yomGeneration,
    latestYomGeneration: lspClient ? lspClient.yomGeneration : undefined,
  });
  if (!current || document.version !== snapshotVersion) {
    logLine(
      `[yom] Discarded stale LSP diagnostics for ${params.uri} ` +
        `(notification version ${JSON.stringify(params.version)}, snapshot ${snapshotVersion}, ` +
        `document ${document.version}, notification yomGeneration ` +
        `${JSON.stringify(params.yomGeneration)}, latest yomGeneration ` +
        `${lspClient ? lspClient.yomGeneration : '<none>'}).`
    );
    return;
  }
  const diagnostics = [];
  for (const raw of params.diagnostics || []) {
    if (raw === null || typeof raw !== 'object') {
      continue;
    }
    const range = lib.normalizeLspRange(raw.range);
    if (range === null || typeof raw.message !== 'string') {
      continue;
    }
    const diagnostic = new vscode.Diagnostic(
      toVscodeRange(range),
      raw.message,
      lspSeverityToVscode(lib.mapLspSeverityName(raw.severity))
    );
    if (typeof raw.code === 'string' || typeof raw.code === 'number') {
      diagnostic.code = String(raw.code);
    }
    diagnostic.source =
      typeof raw.source === 'string' && raw.source !== '' ? raw.source : 'yom';
    if (Array.isArray(raw.relatedInformation) && raw.relatedInformation.length > 0) {
      const related = [];
      for (const entry of raw.relatedInformation) {
        if (
          entry !== null &&
          typeof entry === 'object' &&
          entry.location !== null &&
          typeof entry.location === 'object' &&
          typeof entry.location.uri === 'string' &&
          typeof entry.message === 'string'
        ) {
          const relatedRange = lib.normalizeLspRange(entry.location.range);
          if (relatedRange !== null) {
            try {
              related.push(
                new vscode.DiagnosticRelatedInformation(
                  new vscode.Location(
                    vscode.Uri.parse(entry.location.uri),
                    toVscodeRange(relatedRange)
                  ),
                  entry.message
                )
              );
            } catch (ignored) {
              // Skip a malformed related URI; keep the diagnostic.
            }
          }
        }
      }
      if (related.length > 0) {
        diagnostic.relatedInformation = related;
      }
    }
    if (Array.isArray(raw.tags)) {
      const tags = [];
      for (const tag of raw.tags) {
        if (tag === 1) {
          tags.push(vscode.DiagnosticTag.Unnecessary);
        } else if (tag === 2) {
          tags.push(vscode.DiagnosticTag.Deprecated);
        }
      }
      if (tags.length > 0) {
        diagnostic.tags = tags;
      }
    }
    diagnostics.push(diagnostic);
  }
  diagnosticCollection.set(document.uri, diagnostics);
  if (diagnostics.length > 0) {
    lspDiagnosticUris.set(params.uri, document.uri);
  } else {
    lspDiagnosticUris.delete(params.uri);
  }
}

// Resolves the executable for the language server with the same
// policy as every CLI invocation, but silently (log only): a hover
// must never pop a settings error. Returns null when no server may
// be started.
function resolveLspExecutable() {
  const resolved = resolveExecutableDetailed(false);
  if (resolved === null) {
    return null;
  }
  const prepared = prepareExecutable(resolved);
  if (prepared.spawnError) {
    logLine(
      `[yom] LSP unavailable: ${prepared.spawnError.message}.${prepared.missingHint || ''}`
    );
    return null;
  }
  return prepared.executable;
}

// The only roots the client may grant: the current workspace
// folders, filtered to absolute local file URIs in lib.js. No
// setting, manifest, or rootUri can widen this list.
function trustedRootsForCurrentWorkspace() {
  return lib.trustedRootsFromFolders(vscode.workspace.workspaceFolders || []);
}

async function forgetLspClient(reason) {
  clearLspDiagnostics();
  lspInitTrustedRootsKey = null;
  lspStartInFlight = null;
  lspStartingRootsKey = null;
  if (!lspClient) {
    return;
  }
  try {
    await lspClient.stop({ graceful: reason !== 'trust-revoked' });
  } catch (ignored) {
    // Stopping is best-effort; termination already happened.
  }
  lspLastFailureAt = 0;
  lspLastFailureExecutable = null;
}

// Serialized restart for workspace-shape changes (folders added or
// removed, trust granted): drop the old connection with all of its
// snapshots and pending queries, then start fresh against the
// current trusted roots and replay the open buffers. Overlapping
// events chain instead of racing two starts.
function restartLspForWorkspaceChange() {
  const stopped = forgetLspClient('workspace-folders-changed');
  const run = async () => {
    await stopped;
    if (lspWorkspaceRestartInFlight !== next) return;
    registerWatchedFileWatchers();
    if (vscode.workspace.isTrusted && lspEnabled()) {
      await ensureLspStarted({ force: true, restart: next });
    }
  };
  const previous = lspWorkspaceRestartInFlight || Promise.resolve();
  const next = previous.then(run, run);
  lspWorkspaceRestartInFlight = next;
  const clear = () => {
    if (lspWorkspaceRestartInFlight === next) {
      lspWorkspaceRestartInFlight = null;
    }
  };
  next.then(clear, clear);
  return next.catch(() => undefined);
}

// Starts the server when trusted and enabled, then replays didOpen
// for every open candidate document. Concurrent callers share one
// start. A failed start is not retried for the same executable
// within a short cooldown unless forced (activation, trust grant,
// or a cliPath/enabled configuration change).
async function ensureLspStarted(options) {
  const opts = options || {};
  // Only the newest restart can start a server during a folder change.
  // It replays every open buffer, including edits received while stopping.
  if (lspWorkspaceRestartInFlight && opts.restart !== lspWorkspaceRestartInFlight) {
    return null;
  }
  if (!lspClient || !vscode.workspace.isTrusted || !lspEnabled()) {
    return null;
  }
  const trustedRoots = trustedRootsForCurrentWorkspace();
  const trustedRootsKey = JSON.stringify(trustedRoots);
  if (lspClient.isReady && trustedRootsKey === lspInitTrustedRootsKey) {
    return lspClient;
  }
  if (lspClient.isReady || (lspStartInFlight && lspStartingRootsKey !== trustedRootsKey)) {
    // The grants changed under a live server (a folder event this
    // host delivered late or not at all): restart with fresh
    // roots before anything else reaches the old connection.
    await forgetLspClient('workspace-folders-changed');
    return ensureLspStarted(opts);
  }
  if (lspStartInFlight) {
    return lspStartInFlight;
  }
  // Cooldown before even resolving/logging: document-change events
  // arrive per keystroke and must not spam the output channel (or
  // respawn a known-bad executable) while a failure is fresh.
  if (!opts.force && lspLastFailureAt > 0 && Date.now() - lspLastFailureAt < 3000) {
    return null;
  }
  const executable = resolveLspExecutable();
  if (executable === null) {
    return null;
  }
  if (
    !opts.force &&
    lspLastFailureExecutable === executable &&
    Date.now() - lspLastFailureAt < 3000
  ) {
    return null;
  }
  const folders = vscode.workspace.workspaceFolders || [];
  const initOptions = {
    rootUri: folders.length > 0 ? folders[0].uri.toString() : null,
    workspaceFolders:
      folders.length > 0
        ? folders.map((folder) => ({ uri: folder.uri.toString(), name: folder.name }))
        : null,
    // Explicit client grant for project reads: local workspace
    // folders only. An empty list grants nothing (buffer-only).
    trustedRoots,
    clientVersion: extensionVersion,
  };
  const promise = (async () => {
    try {
      const caps = await lspClient.start(executable, initOptions);
      if (lspStartInFlight !== promise) return null;
      if (!vscode.workspace.isTrusted || !lspEnabled() ||
          JSON.stringify(trustedRootsForCurrentWorkspace()) !== trustedRootsKey) {
        await forgetLspClient('workspace-folders-changed');
        return null;
      }
      if (caps !== null && caps !== undefined) {
        lspLastFailureAt = 0;
        lspLastFailureExecutable = null;
        lspInitTrustedRootsKey = trustedRootsKey;
        syncOpenDocuments();
        return lspClient;
      }
      lspLastFailureAt = Date.now();
      lspLastFailureExecutable = executable;
      return null;
    } catch (err) {
      lspLastFailureAt = Date.now();
      lspLastFailureExecutable = executable;
      logLine(`[yom] LSP start failed unexpectedly: ${err && err.message ? err.message : err}`);
      return null;
    } finally {
      if (lspStartInFlight === promise) {
        lspStartInFlight = null;
        lspStartingRootsKey = null;
      }
    }
  })();
  lspStartInFlight = promise;
  lspStartingRootsKey = trustedRootsKey;
  return promise;
}

// Waits briefly for readiness without making a provider hang on a
// server that will never answer (for example a configured
// executable that is not a language server): the start continues
// in the background and later requests pick it up if it comes up.
async function awaitLspReady() {
  let timer = null;
  const client = await Promise.race([
    ensureLspStarted(),
    new Promise((resolve) => {
      timer = setTimeout(() => resolve(null), 3000);
    }),
  ]).finally(() => {
    if (timer !== null) {
      clearTimeout(timer);
    }
  });
  if (client && client.isReady) {
    return client;
  }
  return lspClient && lspClient.isReady ? lspClient : null;
}

async function prepareLspRequest(document, token) {
  if (!document || !lib.isLspDocumentCandidate(document)) {
    return null;
  }
  if (token && token.isCancellationRequested) {
    return null;
  }
  if (!vscode.workspace.isTrusted || !lspEnabled()) {
    return null;
  }
  const client = await awaitLspReady();
  if (!client || token?.isCancellationRequested || !isLiveTextDocument(document)) {
    return null;
  }
  // Opening (or catching up) the snapshot for the exact buffer the
  // user is pointing at; this also re-opens the server-side
  // document after a tab close whose model VS Code retained.
  client.syncDocument(lspDocLike(document));
  if (!client.isDocumentOpen(document.uri.toString())) {
    return null;
  }
  return client;
}

const LSP_CAPABILITY_BY_METHOD = {
  'textDocument/completion': 'completionProvider',
  'textDocument/hover': 'hoverProvider',
  'textDocument/definition': 'definitionProvider',
  'textDocument/signatureHelp': 'signatureHelpProvider',
  'textDocument/formatting': 'documentFormattingProvider',
};

// One request round-trip with the stale guards: the document
// version captured synchronously at provider entry and the global
// project generation captured at send time must both still be
// current (and the document still open server-side) when the reply
// arrives, otherwise the reply is discarded wholesale. The
// generation guard is what invalidates a reply when a *dependency*
// changed while this document's own version never moved.
async function lspCall(document, position, method, buildParams, token) {
  const versionAtStart = document ? document.version : undefined;
  const uriKey = document ? document.uri.toString() : '';
  const client = await prepareLspRequest(document, token);
  if (!client) {
    return { available: false };
  }
  const capability = LSP_CAPABILITY_BY_METHOD[method];
  if (capability && !client.hasCapability(capability)) {
    logLine(`[yom] LSP server does not offer ${capability}; ignoring ${method}.`);
    return { available: false };
  }
  // Captured in the same synchronous stretch that sends the
  // request, so it is exactly the latest generation the server
  // has received notifications for when the request lands.
  const generationAtStart =
    typeof client.yomGeneration === 'number' ? client.yomGeneration : undefined;
  const result = await client.request(method, buildParams(document, position), { token });
  if (token && token.isCancellationRequested) {
    return { available: true, stale: true };
  }
  const current = findTextDocument(uriKey);
  const replyCurrent = lib.isLspReplyCurrent({
    versionAtStart,
    currentVersion: current ? current.version : undefined,
    generationAtStart,
    currentGeneration: client.yomGeneration,
    isOpen: client.isDocumentOpen(uriKey),
    isReady: client.isReady,
    workspaceIsTrusted: vscode.workspace.isTrusted,
    isCancellationRequested: Boolean(token && token.isCancellationRequested),
  });
  if (!current || !replyCurrent) {
    logLine(
      `[yom] Discarded a stale ${method} reply for ${uriKey} ` +
        `(document version ${versionAtStart} -> ${current ? current.version : '<closed>'}, ` +
        `yomGeneration ${generationAtStart} -> ${client.yomGeneration}).`
    );
    return { available: true, stale: true };
  }
  return { available: true, result };
}

function lspPositionParams(document, position) {
  return {
    textDocument: { uri: document.uri.toString() },
    position: { line: position.line, character: position.character },
  };
}

const completionProvider = {
  async provideCompletionItems(document, position, token, context) {
    const outcome = await lspCall(document, position, 'textDocument/completion', (doc, pos) => {
      const params = lspPositionParams(doc, pos);
      if (context && typeof context.triggerKind === 'number') {
        params.context = { triggerKind: context.triggerKind };
        if (typeof context.triggerCharacter === 'string') {
          params.context.triggerCharacter = context.triggerCharacter;
        }
      }
      return params;
    }, token);
    if (!outcome.available || outcome.stale) {
      return [];
    }
    return lib.extractCompletionItems(outcome.result).map((raw) => {
      const kindName = lib.completionKindName(raw.kind);
      const kind =
        kindName && vscode.CompletionItemKind[kindName] !== undefined
          ? vscode.CompletionItemKind[kindName]
          : vscode.CompletionItemKind.Text;
      const item = new vscode.CompletionItem(raw.label, kind);
      if (typeof raw.detail === 'string') {
        item.detail = raw.detail;
      }
      const documentation = lib.lspDocumentationText(raw.documentation);
      if (documentation !== null) {
        item.documentation = toPlainMarkdown(documentation);
      }
      if (typeof raw.filterText === 'string' && raw.filterText !== '') {
        item.filterText = raw.filterText;
      }
      if (typeof raw.insertText === 'string' && raw.insertText !== '') {
        item.insertText =
          raw.insertTextFormat === 2 ? new vscode.SnippetString(raw.insertText) : raw.insertText;
      }
      if (typeof raw.sortText === 'string') {
        item.sortText = raw.sortText;
      }
      return item;
    });
  },
};

function hoverTextOf(contents) {
  if (typeof contents === 'string') {
    return contents;
  }
  if (Array.isArray(contents)) {
    const parts = contents
      .map((entry) => lib.lspDocumentationText(entry))
      .filter((entry) => entry !== null);
    return parts.length > 0 ? parts.join('\n\n') : null;
  }
  return lib.lspDocumentationText(contents);
}

const hoverProvider = {
  async provideHover(document, position, token) {
    const outcome = await lspCall(document, position, 'textDocument/hover', lspPositionParams, token);
    if (!outcome.available || outcome.stale) {
      return undefined;
    }
    const result = outcome.result;
    if (result === null || typeof result !== 'object') {
      return undefined;
    }
    const text = hoverTextOf(result.contents);
    if (text === null || text === '') {
      return undefined;
    }
    const range = lib.normalizeLspRange(result.range);
    return new vscode.Hover(
      toPlainMarkdown(text),
      range !== null ? toVscodeRange(range) : undefined
    );
  },
};

const definitionProvider = {
  async provideDefinition(document, position, token) {
    const outcome = await lspCall(
      document,
      position,
      'textDocument/definition',
      lspPositionParams,
      token
    );
    if (!outcome.available || outcome.stale) {
      return undefined;
    }
    const locations = [];
    for (const location of lib.extractDefinitionLocations(outcome.result)) {
      try {
        locations.push(
          new vscode.Location(vscode.Uri.parse(location.uri), toVscodeRange(location.range))
        );
      } catch (ignored) {
        // Skip a malformed URI instead of failing the whole lookup.
      }
    }
    if (locations.length === 0) {
      return undefined;
    }
    return locations.length === 1 ? locations[0] : locations;
  },
};

const signatureHelpProvider = {
  async provideSignatureHelp(document, position, token, context) {
    const outcome = await lspCall(
      document,
      position,
      'textDocument/signatureHelp',
      (doc, pos) => {
        const params = lspPositionParams(doc, pos);
        if (context && typeof context.triggerKind === 'number') {
          params.context = { triggerKind: context.triggerKind };
          if (typeof context.triggerCharacter === 'string') {
            params.context.triggerCharacter = context.triggerCharacter;
          }
          if (typeof context.isRetrigger === 'boolean') {
            params.context.isRetrigger = context.isRetrigger;
          }
        }
        return params;
      },
      token
    );
    if (!outcome.available || outcome.stale) {
      return undefined;
    }
    const normalized = lib.normalizeSignatureHelp(outcome.result);
    if (normalized === null) {
      return undefined;
    }
    const signatures = normalized.signatures.map((signature) => {
      const info = new vscode.SignatureInformation(
        signature.label,
        signature.documentation !== null ? toPlainMarkdown(signature.documentation) : undefined
      );
      info.parameters = signature.parameters.map(
        (parameter) =>
          new vscode.ParameterInformation(
            parameter.label,
            parameter.documentation !== null
              ? toPlainMarkdown(parameter.documentation)
              : undefined
          )
      );
      return info;
    });
    const help = new vscode.SignatureHelp();
    help.signatures = signatures;
    help.activeSignature = normalized.activeSignature;
    help.activeParameter = normalized.activeParameter;
    return help;
  },
};

const formattingProvider = {
  async provideDocumentFormattingEdits(document, options, token) {
    const outcome = await lspCall(
      document,
      null,
      'textDocument/formatting',
      (doc) => ({
        textDocument: { uri: doc.uri.toString() },
        options: {
          tabSize: options && Number.isFinite(options.tabSize) ? options.tabSize : 4,
          insertSpaces: !options || options.insertSpaces !== false,
          trimTrailingWhitespace: Boolean(options && options.trimTrailingWhitespace),
          properties: {},
        },
      }),
      token
    );
    if (!outcome.available || outcome.stale) {
      return [];
    }
    // Standard replies are TextEdit[]; a bare single edit object is
    // tolerated defensively rather than silently dropped.
    const rawEdits = Array.isArray(outcome.result)
      ? outcome.result
      : outcome.result !== null && typeof outcome.result === 'object'
        ? [outcome.result]
        : [];
    const edits = [];
    for (const raw of rawEdits) {
      if (raw === null || typeof raw !== 'object' || typeof raw.newText !== 'string') {
        continue;
      }
      const range = lib.normalizeLspRange(raw.range);
      if (range === null) {
        continue;
      }
      edits.push(new vscode.TextEdit(toVscodeRange(range), raw.newText));
    }
    return edits;
  },
};

// Disk changes to files that are not open buffers — a closed
// dependency source or a yom.toml manifest — reach the server as
// workspace/didChangeWatchedFiles. Open buffers already arrive
// through didOpen/didChange overlays; the watcher report for them
// (for example the write behind a save) only bumps the generation
// and lets the server re-read disk under the same overlay rules.
// Nothing is sent while untrusted or disabled: a cold server reads
// the current disk state when it next starts.
function notifyWatchedFile(uri, type) {
  if (!vscode.workspace.isTrusted || !lspEnabled()) {
    return;
  }
  if (!lib.isWatchedFileUri(uri)) {
    return;
  }
  if (lspClient && lspClient.isReady) {
    lspClient.didChangeWatchedFiles([{ uri, type }]);
    return;
  }
  ensureLspStarted()
    .then((client) => {
      if (client && client.isReady) {
        client.didChangeWatchedFiles([{ uri, type }]);
      }
    })
    .catch(() => undefined);
}

const watchedFileWatchers = [];

function disposeWatchedFileWatchers() {
  for (const disposable of watchedFileWatchers.splice(0)) {
    try {
      disposable.dispose();
    } catch (ignored) {
      // Already disposed by the host.
    }
  }
}

// Watchers are (re)created per workspace folder (or one global
// watcher while no folder is open) and refreshed on every
// workspace-shape restart, so folders added after activation are
// watched too instead of relying on a watcher created for the
// previous folder set still tracking them.
function registerWatchedFileWatchers() {
  disposeWatchedFileWatchers();
  const createWatcher = vscode.workspace && vscode.workspace.createFileSystemWatcher;
  if (typeof createWatcher !== 'function') {
    return;
  }
  const register = (registration) => {
    if (registration && typeof registration.dispose === 'function') {
      watchedFileWatchers.push(registration);
    }
  };
  const folders = vscode.workspace.workspaceFolders || [];
  const bases =
    folders.length > 0 && typeof vscode.RelativePattern === 'function' ? folders : [null];
  for (const base of bases) {
    for (const pattern of lib.WATCHED_FILE_GLOB_PATTERNS) {
      let watcher;
      try {
        const glob = base ? new vscode.RelativePattern(base, pattern) : pattern;
        watcher = createWatcher.call(vscode.workspace, glob);
      } catch (err) {
        logLine(
          `[yom] Could not create a file watcher for ${pattern}: ${
            err && err.message ? err.message : err
          }`
        );
        continue;
      }
      if (!watcher) {
        continue;
      }
      register(watcher);
      const on = (registration, type) => {
        if (typeof registration === 'function') {
          register(
            registration.call(watcher, (uri) => {
              notifyWatchedFile(uri, type);
            })
          );
        }
      };
      on(watcher.onDidCreate, lib.FILE_CHANGE_CREATED);
      on(watcher.onDidChange, lib.FILE_CHANGE_CHANGED);
      on(watcher.onDidDelete, lib.FILE_CHANGE_DELETED);
    }
  }
}

function registerLspProviders(context) {
  const selector = { language: 'yom' };
  const register = (registration) => {
    if (registration && typeof registration.dispose === 'function') {
      context.subscriptions.push(registration);
    }
  };
  const languages = vscode.languages || {};
  if (typeof languages.registerCompletionItemProvider === 'function') {
    register(languages.registerCompletionItemProvider(selector, completionProvider));
  }
  if (typeof languages.registerHoverProvider === 'function') {
    register(languages.registerHoverProvider(selector, hoverProvider));
  }
  if (typeof languages.registerDefinitionProvider === 'function') {
    register(languages.registerDefinitionProvider(selector, definitionProvider));
  }
  if (typeof languages.registerSignatureHelpProvider === 'function') {
    register(
      languages.registerSignatureHelpProvider(selector, signatureHelpProvider, '(', ',')
    );
  }
  if (typeof languages.registerDocumentFormattingEditProvider === 'function') {
    register(
      languages.registerDocumentFormattingEditProvider(selector, formattingProvider)
    );
  }
}

function activate(context) {
  diagnosticCollection = vscode.languages.createDiagnosticCollection('yom');
  output = vscode.window.createOutputChannel('Yom');
  statusItem = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 90);
  statusItem.text = '$(file-code) Yom';
  statusItem.tooltip = 'Yom: check the active file';
  statusItem.command = 'yom.check';
  statusItem.show();
  gate = new lib.RequestGate();
  extensionVersion =
    context.extension &&
    context.extension.packageJSON &&
    typeof context.extension.packageJSON.version === 'string'
      ? context.extension.packageJSON.version
      : 'unknown';
  lspClient = new LspClient({
    log: (line) => logLine(line),
    onDiagnostics: (params) => applyLspDiagnostics(params),
    onSpawn: (child) => activeChildren.add(child),
    onExit: (child) => {
      activeChildren.delete(child);
      clearLspDiagnostics();
    },
    onProtocolError: (err) => {
      clearLspDiagnostics();
      logLine(`[yom] LSP protocol error: ${err && err.message ? err.message : err}`);
    },
    killTree: killProcessTree,
  });
  registerLspProviders(context);
  registerWatchedFileWatchers();

  context.subscriptions.push(
    diagnosticCollection,
    output,
    statusItem,
    vscode.commands.registerCommand('yom.check', commandHandler('check')),
    vscode.commands.registerCommand('yom.run', commandHandler('run')),
    vscode.commands.registerCommand('yom.build', commandHandler('build')),
    vscode.commands.registerCommand('yom.test', commandHandler('test')),
    vscode.workspace.onDidSaveTextDocument((document) => {
      const uriKey = document.uri.toString();
      if (suppressedSaveChecks.has(uriKey)) {
        suppressedSaveChecks.delete(uriKey);
        return;
      }
      const checkOnSave = vscode.workspace.getConfiguration('yom').get('checkOnSave');
      if (!lib.canAutoCheckDocument(document, { checkOnSave })) {
        return;
      }
      // Check only. Saving never runs, builds, or tests the program.
      runCheck(document, 'save').catch((err) => {
        logLine(`[yom] Check failed unexpectedly: ${err && err.message ? err.message : err}`);
      });
    }),
    vscode.workspace.onDidCloseTextDocument((document) => {
      const uriKey = document.uri.toString();
      gate.invalidate(uriKey);
      diagnosticCollection.delete(document.uri);
      lspDiagnosticUris.delete(uriKey);
      // The server forgets this document too; snapshots are gone
      // before any late reply for the URI can arrive.
      if (lspClient) {
        lspClient.closeDocument(uriKey);
      }
    }),
    // Current VS Code retains document models after the last
    // editor closes, so onDidCloseTextDocument alone may not fire
    // promptly. Closing the tab is the user-visible close: clear
    // diagnostics and invalidate late checks there too. The
    // registration below is guarded so an API surface without a
    // tab-close event cannot abort activation.
    vscode.workspace.onDidGrantWorkspaceTrust(() => {
      // The language server may only start once trusted; restart
      // it with fresh trusted roots (dropping any prior
      // connection), then replay didOpen for the open buffers so
      // it starts publishing live diagnostics against their
      // current text.
      restartLspForWorkspaceChange().catch(() => undefined);
      const editor = vscode.window.activeTextEditor;
      // canAutoCheckDocument requires a clean (saved) file document:
      // the CLI reads disk bytes, so a dirty buffer's diagnostics
      // must never be mapped onto unsaved text here.
      const checkOnSave = vscode.workspace.getConfiguration('yom').get('checkOnSave');
      if (editor && lib.canAutoCheckDocument(editor.document, { checkOnSave })) {
        runCheck(editor.document, 'save').catch(() => undefined);
      }
    })
  );

  const tabGroupsApi = vscode.window.tabGroups;
  // Hosts differ: older expose onDidCloseTabs, current ones only
  // onDidChangeTabs with a `closed` array. Support both shapes.
  const onDidCloseTabs =
    tabGroupsApi &&
    (tabGroupsApi.onDidCloseTabs || tabGroupsApi.onDidCloseTab || tabGroupsApi.onDidChangeTabs);
  if (typeof onDidCloseTabs === 'function') {
    context.subscriptions.push(
      onDidCloseTabs.call(tabGroupsApi, (event) => {
        for (const tab of event.tabs || event.closed || []) {
          // Structural check instead of instanceof TabInputText:
          // tab inputs cross the host/workbench boundary and their
          // class identity is not reliable in every host version.
          const input = tab.input;
          if (input && input.uri) {
            const uriKey = input.uri.toString();
            if (lib.shouldForgetDocumentOnTabClose(uriKey, remainingOpenUriKeys())) {
              gate.invalidate(uriKey);
              diagnosticCollection.delete(input.uri);
              lspDiagnosticUris.delete(uriKey);
              if (lspClient) {
                lspClient.closeDocument(uriKey);
              }
            } else {
              logLine(`[yom] Kept diagnostics for ${uriKey}: another editor still shows this document.`);
            }
          }
        }
      })
    );
  }

  // Revoking trust mid-flight must discard pending checks and clear
  // CLI diagnostics (Restricted Mode never shows them). Guarded:
  // hosts without a trust-change event simply skip registration,
  // and runCheck's completion-time trust check still applies.
  const onDidChangeWorkspaceTrust = vscode.workspace.onDidChangeWorkspaceTrust;
  if (typeof onDidChangeWorkspaceTrust === 'function') {
    context.subscriptions.push(
      onDidChangeWorkspaceTrust.call(vscode.workspace, () => {
        if (vscode.workspace.isTrusted) {
          return; // Granting trust is handled by the listener above.
        }
        for (const doc of vscode.workspace.textDocuments) {
          if (doc.languageId === 'yom') {
            const uriKey = doc.uri.toString();
            gate.invalidate(uriKey);
            diagnosticCollection.delete(doc.uri);
            lspDiagnosticUris.delete(uriKey);
          }
        }
        // Restricted Mode must not keep a server running: stop it
        // immediately (no graceful handshake with a revoked trust),
        // which also forgets every document snapshot.
        forgetLspClient('trust-revoked').catch(() => undefined);
        logLine('[yom] Workspace trust was revoked; Yom diagnostics were cleared, the language server was stopped, and CLI commands are disabled.');
      })
    );
  }

  // Buffer-text sync for the language server. Full sync only: every
  // change sends the whole current text with its document version,
  // and the client replaces its immutable snapshot atomically.
  const onDidOpenTextDocument = vscode.workspace.onDidOpenTextDocument;
  if (typeof onDidOpenTextDocument === 'function') {
    context.subscriptions.push(
      onDidOpenTextDocument.call(vscode.workspace, (document) => {
        if (lib.isLspDocumentCandidate(document)) {
          ensureLspStarted()
            .then((client) => {
              if (client && isLiveTextDocument(document)) {
                client.syncDocument(lspDocLike(document));
              }
            })
            .catch(() => undefined);
        }
      })
    );
  }
  const onDidChangeTextDocument = vscode.workspace.onDidChangeTextDocument;
  if (typeof onDidChangeTextDocument === 'function') {
    context.subscriptions.push(
      onDidChangeTextDocument.call(vscode.workspace, (event) => {
        const document = event.document;
        if (!lib.isLspDocumentCandidate(document)) {
          return;
        }
        if (lspClient && lspClient.isDocumentOpen(document.uri.toString())) {
          lspClient.syncDocument(lspDocLike(document));
          return;
        }
        ensureLspStarted()
          .then((client) => {
            if (client && isLiveTextDocument(document)) {
              client.syncDocument(lspDocLike(document));
            }
          })
          .catch(() => undefined);
      })
    );
  }

  // Workspace folders define the trusted roots, so adding or
  // removing a folder restarts the server with fresh grants and
  // drops every prior snapshot and pending query (the restart
  // replays the open buffers). Guarded for hosts without the
  // event; ensureLspStarted's roots-key check is the backstop.
  const onDidChangeWorkspaceFolders = vscode.workspace.onDidChangeWorkspaceFolders;
  if (typeof onDidChangeWorkspaceFolders === 'function') {
    context.subscriptions.push(
      onDidChangeWorkspaceFolders.call(vscode.workspace, () => {
        restartLspForWorkspaceChange().catch(() => undefined);
      })
    );
  }

  // A cliPath or lsp.enabled change restarts the server against the
  // newly resolved executable and replays the open buffers, so the
  // old server's snapshots and diagnostics lineage never leak into
  // the new connection.
  const onDidChangeConfiguration = vscode.workspace.onDidChangeConfiguration;
  if (typeof onDidChangeConfiguration === 'function') {
    context.subscriptions.push(
      onDidChangeConfiguration.call(vscode.workspace, (event) => {
        const affects =
          event &&
          typeof event.affectsConfiguration === 'function' &&
          (event.affectsConfiguration('yom.cliPath') ||
            event.affectsConfiguration('yom.lsp.enabled'));
        if (!affects) {
          return;
        }
        (async () => {
          await forgetLspClient('configuration-change');
          if (vscode.workspace.isTrusted && lspEnabled()) {
            await ensureLspStarted({ force: true });
          }
        })().catch(() => undefined);
      })
    );
  }

  if (vscode.workspace.isTrusted && lspEnabled()) {
    ensureLspStarted({ force: true }).catch(() => undefined);
  }
}

async function deactivate() {
  if (lspClient) {
    try {
      await lspClient.stop({ graceful: true });
    } catch (ignored) {
      // Termination below is the backstop.
    }
    lspClient = null;
  }
  lspStartInFlight = null;
  lspInitTrustedRootsKey = null;
  lspWorkspaceRestartInFlight = null;
  disposeWatchedFileWatchers();
  for (const child of activeChildren) {
    killProcessTree(child, 'SIGTERM');
  }
  activeChildren.clear();
  suppressedSaveChecks.clear();
  if (gate) {
    gate = null;
  }
}

module.exports = {
  activate,
  deactivate,
};
