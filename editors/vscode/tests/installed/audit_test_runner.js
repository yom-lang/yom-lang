'use strict';

// DX.05 early Windows probe (audit and discovery modes). VS Code
// loads this file given --extensionTestsPath and calls run(). The
// harness (scripts/release/editor/windows_audit.py) copies this file
// to a neutral directory outside any extension tree and launches the
// installed VS Code with a clean profile, with and without
// --extensionDevelopmentPath pointing at editors/vscode, under a
// stale or a refreshed PATH, with an optional harness-written
// yom.cliPath user setting and, for the untrusted scenario, the
// fixture folder opened as the workspace with trust prompting
// disabled. This probe never asserts product expectations: it records
// observable facts (language id, extension/command registration,
// cliPath inspection, workspace folders and trust, process-PATH
// contents, diagnostics and command results) into the JSON file named
// by YOM_AUDIT_OBSERVATION, and classification happens in the harness.
// It rejects only on its own internal errors, after writing an
// observation with status "error".
//
// Environment (set by the harness):
//   YOM_AUDIT_OBSERVATION   absolute path of the observation JSON
//   YOM_AUDIT_SCENARIO      scenario id, recorded verbatim
//   YOM_AUDIT_FIXTURE_HELLO absolute path of the hello.yom fixture
//   YOM_AUDIT_FIXTURE_BAD   absolute path of the Unicode bad.yom fixture
//   YOM_AUDIT_YOM_BIN_DIR   installed Yom bin directory (fact only;
//                           never handed to the extension)
//   YOM_AUDIT_EXERCISE_FULL "1" adds the bad.yom check and hello run
//   YOM_AUDIT_EXERCISE_RUN  "1" adds the hello run even without FULL
//
// Evidence limits: languageId and command registration only. This
// probe cannot inspect TextMate token scopes, rendered theme colours
// or notification/output-channel message text (no public API), and it
// does not claim any of them.

const fs = require('node:fs');
const path = require('node:path');
const vscode = require('vscode');

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function waitBrief(predicate, timeoutMs) {
  const deadline = Date.now() + timeoutMs;
  let lastError = null;
  while (Date.now() < deadline) {
    try {
      if (await predicate()) {
        return true;
      }
    } catch (err) {
      lastError = err;
    }
    await sleep(150);
  }
  if (lastError) {
    console.log(`[windows-audit] waitBrief last error: ${lastError.message}`);
  }
  return false;
}

function explicitValue(value) {
  return value === undefined ? null : value;
}

function serializeDiagnostics(uri) {
  return vscode.languages.getDiagnostics(uri).map((diagnostic) => ({
    code: diagnostic.code === undefined || diagnostic.code === null ? null : String(diagnostic.code),
    severity: diagnostic.severity,
    message: diagnostic.message,
    startLine: diagnostic.range.start.line,
    startCharacter: diagnostic.range.start.character,
    endLine: diagnostic.range.end.line,
    endCharacter: diagnostic.range.end.character,
  }));
}

function normalizeDir(entry) {
  return entry.trim().replace(/[\\/]+$/, '').toLowerCase();
}

async function collectFacts() {
  const facts = {};
  facts.vscodeVersion = vscode.version || null;
  facts.processPlatform = process.platform;

  const binDir = process.env.YOM_AUDIT_YOM_BIN_DIR || '';
  const pathEntries = (process.env.PATH || '').split(path.delimiter).filter(Boolean);
  facts.processPathHasYomBin = binDir
    ? pathEntries.some((entry) => normalizeDir(entry) === normalizeDir(binDir))
    : null;

  const extensionIds = vscode.extensions.all.map((entry) => entry.id);
  const yomExtension = vscode.extensions.all.find((entry) => entry.id === 'yom-language.yom');
  facts.yomExtensionPresent = Boolean(yomExtension);
  facts.yomExtensionPath = yomExtension ? yomExtension.extensionPath : null;
  facts.yomLikeExtensionIds = extensionIds.filter((id) => /yom/i.test(id));

  const languageIds = await vscode.languages.getLanguages();
  facts.yomLanguageRegistered = languageIds.includes('yom');

  const config = vscode.workspace.getConfiguration('yom');
  const inspect = config.inspect('cliPath') || {};
  facts.cliPath = {
    globalValue: explicitValue(inspect.globalValue),
    machineValue: explicitValue(inspect.machineValue),
    workspaceValue: explicitValue(inspect.workspaceValue),
    workspaceFolderValue: explicitValue(inspect.workspaceFolderValue),
    defaultValue: explicitValue(inspect.defaultValue),
  };
  facts.checkOnSave = explicitValue(config.get('checkOnSave'));

  const helloPath = process.env.YOM_AUDIT_FIXTURE_HELLO;
  if (!helloPath || !fs.existsSync(helloPath)) {
    throw new Error(`MISSING FIXTURE: hello fixture not found at ${helloPath}`);
  }
  const helloUri = vscode.Uri.file(helloPath);
  const helloDoc = await vscode.workspace.openTextDocument(helloUri);
  await vscode.window.showTextDocument(helloDoc);
  facts.languageId = helloDoc.languageId;
  facts.uriScheme = helloDoc.uri.scheme;
  facts.isTrusted = vscode.workspace.isTrusted;
  facts.workspaceFolders = (vscode.workspace.workspaceFolders || []).map(
    (folder) => folder.uri.fsPath,
  );
  facts.localAppData = process.env.LOCALAPPDATA || null;

  // The development extension activates on onLanguage:yom; give its
  // commands a bounded chance to register. In a plain profile there
  // is no such extension, so only a short grace period is spent.
  const commandsReady = async () => {
    const ids = await vscode.commands.getCommands(true);
    return ids.includes('yom.check');
  };
  const graceMs = facts.yomExtensionPresent ? 20000 : 3000;
  await waitBrief(commandsReady, graceMs);
  const allCommands = await vscode.commands.getCommands(true);
  facts.yomCommands = allCommands.filter((id) => id.startsWith('yom.')).sort();

  facts.helloCheck = { attempted: false, reason: 'yom.check not registered' };
  if (facts.yomCommands.includes('yom.check')) {
    const checkResult = await vscode.commands.executeCommand('yom.check');
    facts.helloCheck = {
      attempted: true,
      cancelled: Boolean(checkResult && checkResult.cancelled),
      parseError: Boolean(checkResult && checkResult.parseError),
      resultDiagnostics:
        checkResult && typeof checkResult.diagnostics === 'number' ? checkResult.diagnostics : null,
      diagnostics: serializeDiagnostics(helloUri),
    };
  }

  facts.helloRun = { attempted: false, reason: 'not exercised in this scenario' };
  if (process.env.YOM_AUDIT_EXERCISE_FULL === '1') {
    facts.badCheck = { attempted: false, reason: 'yom.check not registered' };
    const badPath = process.env.YOM_AUDIT_FIXTURE_BAD;
    if (!badPath || !fs.existsSync(badPath)) {
      throw new Error(`MISSING FIXTURE: bad fixture not found at ${badPath}`);
    }
    if (facts.yomCommands.includes('yom.check')) {
      const badUri = vscode.Uri.file(badPath);
      const badDoc = await vscode.workspace.openTextDocument(badUri);
      await vscode.window.showTextDocument(badDoc);
      facts.badLanguageId = badDoc.languageId;
      const badResult = await vscode.commands.executeCommand('yom.check');
      facts.badCheck = {
        attempted: true,
        cancelled: Boolean(badResult && badResult.cancelled),
        parseError: Boolean(badResult && badResult.parseError),
        resultDiagnostics:
          badResult && typeof badResult.diagnostics === 'number' ? badResult.diagnostics : null,
        diagnostics: serializeDiagnostics(badUri),
      };
    }
  }
  if (
    (process.env.YOM_AUDIT_EXERCISE_FULL === '1' ||
      process.env.YOM_AUDIT_EXERCISE_RUN === '1') &&
    facts.yomCommands.includes('yom.run')
  ) {
    await vscode.window.showTextDocument(helloDoc);
    const runResult = await vscode.commands.executeCommand('yom.run');
    facts.helloRun = {
      attempted: true,
      cancelled: Boolean(runResult && runResult.cancelled),
      exitCode: runResult && typeof runResult.exitCode === 'number' ? runResult.exitCode : null,
      stdout: runResult && typeof runResult.stdout === 'string' ? runResult.stdout : null,
    };
  }

  return facts;
}

function writeObservation(observation) {
  const outputPath = process.env.YOM_AUDIT_OBSERVATION;
  if (!outputPath) {
    throw new Error('MISSING OUTPUT: YOM_AUDIT_OBSERVATION is not set');
  }
  fs.mkdirSync(path.dirname(outputPath), { recursive: true });
  const tmpPath = `${outputPath}.tmp`;
  fs.writeFileSync(tmpPath, `${JSON.stringify(observation, null, 2)}\n`, 'utf8');
  fs.renameSync(tmpPath, outputPath);
}

async function run() {
  const observation = {
    schemaVersion: 1,
    scenario: process.env.YOM_AUDIT_SCENARIO || 'unknown',
    startedAt: new Date().toISOString(),
    status: 'running',
    facts: {},
    error: null,
  };
  try {
    observation.facts = await collectFacts();
    observation.status = 'complete';
  } catch (err) {
    observation.status = 'error';
    observation.error = {
      message: err && err.message ? err.message : String(err),
      stack: err && err.stack ? String(err.stack).slice(0, 4000) : null,
    };
  }
  observation.completedAt = new Date().toISOString();
  writeObservation(observation);
  if (observation.status !== 'complete') {
    throw new Error(`windows harness probe failed: ${observation.error.message}`);
  }
}

module.exports = { run };
