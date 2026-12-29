'use strict';

// Yom extension entry point.
//
// The extension never analyses Yom itself and never runs user programs
// implicitly. Saving a file runs only `yom check --json <file>` with a
// separate argv array and no shell. Running, building, and testing are
// explicit commands. Every CLI invocation is gated on workspace trust
// and resolves its executable from user settings only (see lib.js).

const vscode = require('vscode');
const { spawn } = require('child_process');
const fs = require('fs');
const path = require('path');
const lib = require('./lib');

let diagnosticCollection;
let output;
let statusItem;
let gate;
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
  if (result.timedOut) {
    logLine(`[yom] Command timed out and was cancelled: ${executable}`);
    return true;
  }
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

// URI keys still shown in an editor or present as a tab right now.
// Used by the tab-close handler so closing one split view of a
// document does not clear diagnostics still visible in another.
function remainingOpenUriKeys() {
  const keys = new Set();
  const visibleEditors = vscode.window.visibleTextEditors || [];
  for (const editor of visibleEditors) {
    if (editor && editor.document && editor.document.uri) {
      keys.add(editor.document.uri.toString());
    }
  }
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

function activate(context) {
  diagnosticCollection = vscode.languages.createDiagnosticCollection('yom');
  output = vscode.window.createOutputChannel('Yom');
  statusItem = vscode.window.createStatusBarItem(vscode.StatusBarAlignment.Left, 90);
  statusItem.text = '$(file-code) Yom';
  statusItem.tooltip = 'Yom: check the active file';
  statusItem.command = 'yom.check';
  statusItem.show();
  gate = new lib.RequestGate();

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
      gate.invalidate(document.uri.toString());
      diagnosticCollection.delete(document.uri);
    }),
    // Current VS Code retains document models after the last
    // editor closes, so onDidCloseTextDocument alone may not fire
    // promptly. Closing the tab is the user-visible close: clear
    // diagnostics and invalidate late checks there too. The
    // registration below is guarded so an API surface without a
    // tab-close event cannot abort activation.
    vscode.workspace.onDidGrantWorkspaceTrust(() => {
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
            gate.invalidate(doc.uri.toString());
            diagnosticCollection.delete(doc.uri);
          }
        }
        logLine('[yom] Workspace trust was revoked; Yom diagnostics were cleared and CLI commands are disabled.');
      })
    );
  }
}

function deactivate() {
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
