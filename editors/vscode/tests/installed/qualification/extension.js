'use strict';

// DX.05 final installed-product probe.
//
// This tiny extension is packaged by scripts/release/editor/
// installed_hosts.py into a minimal VSIX and installed (with the
// candidate Yom VSIX) into a fresh, isolated VS Code profile. It is
// launched in ordinary VS Code: --user-data-dir/--extensions-dir only,
// never --extensionDevelopmentPath/--extensionTestsPath, so nothing is
// loaded from the checkout. Activation is automatic onStartupFinished.
// The probe records observable facts (installed Yom extension identity,
// version and extensionPath, commands, language ids, diagnostics,
// command results, the Yom output-channel CLI invocations, workspace
// trust, PATH/YOM_CC facts and theme) into the JSON file named by
// YOM_INSTALLED_OBSERVATION and then lets the harness terminate the
// process. For the theme scenarios it additionally writes the ready
// marker named by YOM_INSTALLED_READY and holds the window open so the
// harness can capture a real screenshot; token scopes or API facts
// never substitute for that visible evidence.
//
// The probe itself asserts only its own prerequisites (its env-named
// fixtures exist). Product expectations are classified by the Python
// harness from the recorded facts. Public VS Code APIs only.

const fs = require('node:fs');
const path = require('node:path');
const vscode = require('vscode');

let probeContext = null;

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function waitFor(predicate, timeoutMs) {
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
    console.log(`[yom-installed-probe] waitFor last error: ${lastError.message}`);
  }
  return false;
}

function explicitValue(value) {
  return value === undefined ? null : value;
}

function serializeDiagnostics(uri) {
  return vscode.languages.getDiagnostics(uri).map((diagnostic) => ({
    code:
      diagnostic.code === undefined || diagnostic.code === null
        ? null
        : String(diagnostic.code),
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

function extensionFact(extension) {
  if (!extension) {
    return null;
  }
  const pkg = extension.packageJSON || {};
  return {
    id: extension.id,
    version: explicitValue(pkg.version),
    packageVersion: explicitValue(pkg.version),
    packageName: explicitValue(pkg.name),
    packagePublisher: explicitValue(pkg.publisher),
    extensionPath: extension.extensionPath,
    isActive: Boolean(extension.isActive),
  };
}

function outputText() {
  const texts = [];
  for (const doc of vscode.workspace.textDocuments) {
    if (doc.uri && doc.uri.scheme === 'output') {
      const text = doc.getText();
      if (text.includes('[yom]')) {
        texts.push(text);
      }
    }
  }
  return texts.join('\n');
}

function outputInvocations() {
  const invocations = [];
  for (const line of outputText().split(/\r?\n/)) {
    const match = /^\[yom\] (\[.*\])$/.exec(line.trim());
    if (!match) {
      continue;
    }
    try {
      const parsed = JSON.parse(match[1]);
      if (Array.isArray(parsed)) {
        invocations.push(parsed);
      }
    } catch (ignored) {
      // A partial output line; the harness judges only complete lines.
    }
  }
  return invocations;
}

async function openShow(filePath) {
  const uri = vscode.Uri.file(filePath);
  const doc = await vscode.workspace.openTextDocument(uri);
  const editor = await vscode.window.showTextDocument(doc, { preview: false });
  return { uri, doc, editor };
}

async function runYomCommand(kind, uri) {
  const result = {
    attempted: false,
    cancelled: null,
    reason: null,
    timedOut: null,
    parseError: null,
    exitCode: null,
    signal: null,
    stdout: null,
    stderr: null,
    outputPath: null,
    diagnostics: serializeDiagnostics(uri),
    error: null,
  };
  // Registration follows onLanguage activation asynchronously on first open.
  if (!await waitFor(async () =>
    (await vscode.commands.getCommands(true)).includes(`yom.${kind}`), 10000)) {
    result.error = `yom.${kind} is not registered`;
    return result;
  }
  result.attempted = true;
  try {
    const started = Date.now();
    const raw = await vscode.commands.executeCommand(`yom.${kind}`);
    result.durationMs = Date.now() - started;
    if (raw && typeof raw === 'object') {
      result.cancelled = Boolean(raw.cancelled);
      result.reason = explicitValue(raw.reason);
      result.timedOut = Boolean(raw.timedOut);
      result.parseError = Boolean(raw.parseError);
      result.exitCode = typeof raw.exitCode === 'number' ? raw.exitCode : null;
      result.signal = explicitValue(raw.signal);
      result.stdout = typeof raw.stdout === 'string' ? raw.stdout : null;
      result.stderr = typeof raw.stderr === 'string' ? raw.stderr : null;
      result.outputPath = typeof raw.outputPath === 'string' ? raw.outputPath : null;
      if (typeof raw.diagnostics === 'number') {
        result.resultDiagnostics = raw.diagnostics;
      }
    }
  } catch (err) {
    result.error = err && err.message ? err.message : String(err);
  }
  result.diagnostics = serializeDiagnostics(uri);
  return result;
}

async function timed(facts, name, fn) {
  const started = Date.now();
  try {
    return await fn();
  } finally {
    if (!facts.timings) {
      facts.timings = {};
    }
    facts.timings[name] = Date.now() - started;
  }
}

function requireEnv(name) {
  const value = process.env[name];
  if (!value) {
    throw new Error(`MISSING PREREQUISITE: ${name} is not set`);
  }
  return value;
}

function requireFixture(name) {
  const filePath = requireEnv(name);
  if (!fs.existsSync(filePath)) {
    throw new Error(`MISSING FIXTURE: ${name} not found at ${filePath}`);
  }
  return filePath;
}

async function collectCommonFacts() {
  const facts = {};
  facts.vscodeVersion = vscode.version || null;
  facts.processPlatform = process.platform;
  facts.processArch = process.arch;
  facts.isTrusted = vscode.workspace.isTrusted;
  facts.workspaceFolders = (vscode.workspace.workspaceFolders || []).map(
    (folder) => folder.uri.fsPath,
  );
  facts.colorTheme = explicitValue(
    vscode.workspace.getConfiguration('workbench').get('colorTheme'),
  );
  facts.envFacts = {
    yomCc: explicitValue(process.env.YOM_CC),
    includePresent: Object.prototype.hasOwnProperty.call(process.env, 'INCLUDE'),
    libPresent: Object.prototype.hasOwnProperty.call(process.env, 'LIB'),
  };
  const binDir = process.env.YOM_INSTALLED_YOM_BIN_DIR || '';
  const pathEntries = (process.env.PATH || '').split(path.delimiter).filter(Boolean);
  facts.processPathEntries = pathEntries;
  facts.processPathHasYomBin = binDir
    ? pathEntries.some((entry) => normalizeDir(entry) === normalizeDir(binDir))
    : null;

  const yomExtension = vscode.extensions.all.find(
    (entry) => entry.id === 'yom-language.yom',
  );
  facts.yomExtension = extensionFact(yomExtension);
  facts.yomExtensionPresent = Boolean(yomExtension);
  facts.probeExtension = probeContext
    ? {
        id: probeContext.extension.id,
        version: probeContext.extension.packageJSON.version,
        extensionPath: probeContext.extensionPath,
      }
    : null;
  facts.yomLikeExtensionIds = vscode.extensions.all
    .map((entry) => entry.id)
    .filter((id) => /yom/i.test(id))
    .sort();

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

  return facts;
}

async function refreshCommandFacts(facts) {
  if (facts.yomExtensionPresent) {
    await waitFor(async () => {
      const ids = await vscode.commands.getCommands(true);
      return ids.includes('yom.check');
    }, 20000);
  }
  const allCommands = await vscode.commands.getCommands(true);
  facts.yomCommands = allCommands.filter((id) => id.startsWith('yom.')).sort();
  const languageIds = await vscode.languages.getLanguages();
  facts.yomLanguageRegistered = languageIds.includes('yom');
}

async function exerciseFull(facts) {
  const mainPath = requireFixture('YOM_INSTALLED_FIXTURE_MAIN');
  const helloPath = requireFixture('YOM_INSTALLED_FIXTURE_HELLO');
  const badPath = requireFixture('YOM_INSTALLED_FIXTURE_BAD_CRLF');
  const coreDir = requireEnv('YOM_INSTALLED_CORE_DIR');

  const main = await timed(facts, 'open-main', () => openShow(mainPath));
  facts.main = {
    languageId: main.doc.languageId,
    uri: main.uri.toString(),
    check: await timed(facts, 'main-check', () => runYomCommand('check', main.uri)),
  };

  const hello = await timed(facts, 'open-hello', () => openShow(helloPath));
  facts.hello = { languageId: hello.doc.languageId, uri: hello.uri.toString() };
  facts.helloCleanCheck = await timed(facts, 'hello-check', () =>
    runYomCommand('check', hello.uri),
  );

  // Run reveals the output channel. Check alone leaves it hidden.
  facts.run = await timed(facts, 'hello-run', () => runYomCommand('run', hello.uri));
  await waitFor(() => outputInvocations().some((argv) => argv[1] === 'run'), 5000);
  const bad = await timed(facts, 'open-bad', () => openShow(badPath));
  facts.badLanguageId = bad.doc.languageId;
  facts.badCheck = await timed(facts, 'bad-check', () =>
    runYomCommand('check', bad.uri),
  );

  // First prove the default server sees unsaved edits. Saving while
  // it owns the buffer deliberately does not launch a CLI check.
  await waitFor(() => outputInvocations().some((argv) =>
    argv[1] === 'check' && argv.some((arg) => String(arg).endsWith('bad-crlf.yom'))), 5000);
  const beforeLive = outputInvocations().length;
  const skipMarker = '[yom] Skipped save check: live LSP diagnostics';
  const priorSkips = outputText().split(skipMarker).length;
  await bad.editor.edit((builder) => builder.delete(new vscode.Range(1, 17, 1, 18)));
  const liveClear = await waitFor(
    () => bad.doc.isDirty && vscode.languages.getDiagnostics(bad.uri).length === 0,
    20000,
  );
  await bad.editor.edit((builder) => builder.insert(new vscode.Position(1, 17), '@ '));
  const liveReturn = await waitFor(
    () => bad.doc.isDirty && vscode.languages.getDiagnostics(bad.uri).some((d) => String(d.code) === 'E1001'),
    20000,
  );
  const liveDiagnostics = serializeDiagnostics(bad.uri);
  const saved = await bad.doc.save();
  facts.liveSave = {
    cleared: liveClear,
    returned: liveReturn,
    diagnostics: liveDiagnostics,
    skipped: saved && await waitFor(() => outputText().split(skipMarker).length > priorSkips, 5000),
    invocationsSince: outputInvocations().slice(beforeLive),
  };

  // Exercise the CLI fallback independently in this disposable profile.
  await vscode.workspace.getConfiguration('yom').update(
    'lsp.enabled', false, vscode.ConfigurationTarget.Global,
  );
  await runYomCommand('check', bad.uri);
  await waitFor(() => outputInvocations().length > beforeLive, 5000);
  const beforeCorrection = outputInvocations().length;
  await bad.editor.edit((builder) => {
    builder.delete(new vscode.Range(1, 17, 1, 18));
  });
  await bad.doc.save();
  const cleared = await waitFor(
    () => vscode.languages.getDiagnostics(bad.uri).length === 0 &&
      outputInvocations().length > beforeCorrection,
    20000,
  );
  facts.correctionSave = {
    cleared,
    diagnosticsAfter: serializeDiagnostics(bad.uri),
    invocationsSince: outputInvocations().slice(beforeCorrection),
  };

  // Breaking it again and saving brings E1001 back with no explicit
  // command: saving runs check only, never run/build/test.
  const beforeBreakSave = outputInvocations().length;
  const lineLength = bad.doc.lineAt(1).range.end.character;
  await bad.editor.edit((builder) => {
    builder.insert(new vscode.Position(1, lineLength), ' @');
  });
  await bad.doc.save();
  const returned = await waitFor(
    () =>
      outputInvocations().length > beforeBreakSave && vscode.languages
        .getDiagnostics(bad.uri)
        .some((diagnostic) => String(diagnostic.code) === 'E1001'),
    20000,
  );
  facts.saveCheck = {
    diagnosticReturned: Boolean(returned),
    diagnosticsAfter: serializeDiagnostics(bad.uri),
    invocationsSince: outputInvocations().slice(beforeBreakSave),
  };

  // Explicit test and build on the hello fixture.
  await vscode.window.showTextDocument(hello.doc);
  facts.test = await timed(facts, 'hello-test', () => runYomCommand('test', hello.uri));
  facts.build = await timed(facts, 'hello-build', () => runYomCommand('build', hello.uri));
  if (facts.build && facts.build.outputPath) {
    facts.build.artifactExists = fs.existsSync(facts.build.outputPath);
    if (facts.build.artifactExists) {
      facts.build.artifactSizeBytes = fs.statSync(facts.build.outputPath).size;
    }
  } else {
    facts.build.artifactExists = false;
  }

  // All seven installed Core examples, opened read-only and checked.
  facts.coreExamples = [];
  const discovered = fs
    .readdirSync(coreDir)
    .filter((entry) => entry.endsWith('.yom'))
    .sort();
  facts.coreExamplesDiscovered = discovered;
  for (const name of discovered) {
    const examplePath = path.join(coreDir, name);
    const opened = await openShow(examplePath);
    const check = await runYomCommand('check', opened.uri);
    facts.coreExamples.push({
      name,
      languageId: opened.doc.languageId,
      check,
    });
  }

  // Four-space indentation even though the harness user settings
  // prefer tabs/no insertSpaces (the [yom] defaults must win).
  try {
    const indentPath = path.join(path.dirname(helloPath), 'indent.yom');
    fs.writeFileSync(indentPath, 'fn main():\n', 'utf8');
    const indent = await openShow(indentPath);
    const indentation = {
      insertSpaces: indent.editor.options.insertSpaces,
      tabSize: indent.editor.options.tabSize,
      newLineText: null,
      languageId: indent.doc.languageId,
    };
    const endOfHeader = new vscode.Position(
      0,
      indent.doc.lineAt(0).range.end.character,
    );
    indent.editor.selection = new vscode.Selection(endOfHeader, endOfHeader);
    await vscode.commands.executeCommand('editor.action.insertLineAfter');
    await waitFor(
      () => indent.doc.lineCount > 1 && indent.doc.lineAt(1).text === '    ',
      5000,
    );
    if (indent.doc.lineCount > 1) {
      indentation.newLineText = indent.doc.lineAt(1).text;
    }
    facts.indentation = indentation;
  } catch (err) {
    facts.indentation = { error: err && err.message ? err.message : String(err) };
  }

  // Real contributed snippet insertion from the Yom provider, via
  // vscode.executeCompletionItemProvider + editor.action.insertSnippet.
  try {
    facts.snippet = await timed(facts, 'snippet', async () => {
      const scratchPath = path.join(path.dirname(helloPath), 'snippet-full.yom');
      fs.writeFileSync(scratchPath, 'fn main():\n    \n', 'utf8');
      const scratch = await openShow(scratchPath);
      const start = new vscode.Position(1, 4);
      scratch.editor.selection = new vscode.Selection(start, start);
      await scratch.editor.edit((builder) => {
        builder.insert(start, 'else if');
      });
      const end = new vscode.Position(1, 11);
      let providerSnippetText = null;
      const found = await waitFor(async () => {
        const providerResult = await vscode.commands.executeCommand(
          'vscode.executeCompletionItemProvider',
          scratch.uri,
          end,
        );
        const items = Array.isArray(providerResult)
          ? providerResult
          : (providerResult && providerResult.items) || [];
        const item = items.find((candidate) => {
          if (candidate.kind !== vscode.CompletionItemKind.Snippet) {
            return false;
          }
          const text =
            candidate.insertText instanceof vscode.SnippetString
              ? candidate.insertText.value
              : String(candidate.insertText);
          return text.includes('else if ${1:true}:');
        });
        if (item) {
          providerSnippetText =
            item.insertText instanceof vscode.SnippetString
              ? item.insertText.value
              : String(item.insertText);
        }
        return Boolean(item);
      }, 10000);
      const providerFound = Boolean(providerSnippetText);
      let inserted = false;
      if (found && providerSnippetText) {
        await scratch.editor.edit((builder) => {
          builder.delete(new vscode.Range(start, end));
        });
        scratch.editor.selection = new vscode.Selection(start, start);
        const insertPromise = Promise.resolve(
          vscode.commands.executeCommand('editor.action.insertSnippet', {
            snippet: providerSnippetText,
          }),
        ).catch(() => undefined);
        await Promise.race([insertPromise, sleep(5000)]);
        inserted = await waitFor(
          () => scratch.doc.getText().includes('else if true:'),
          10000,
        );
      }
      return {
        languageId: scratch.doc.languageId,
        providerFound: Boolean(found && providerFound),
        inserted: Boolean(inserted),
        lineText: scratch.doc.lineCount > 1 ? scratch.doc.lineAt(1).text : null,
        text: scratch.doc.getText(),
      };
    });
  } catch (err) {
    facts.snippet = { error: err && err.message ? err.message : String(err) };
  }
}

async function checkHello(facts, key) {
  const helloPath = requireFixture('YOM_INSTALLED_FIXTURE_HELLO');
  const opened = await openShow(helloPath);
  facts.languageId = opened.doc.languageId;
  facts[key] = await timed(facts, key, () => runYomCommand('check', opened.uri));
  return opened;
}

async function exerciseMissingLinker(facts) {
  // A successful earlier Build leaves its executable in the same fixture folder.
  const original = requireFixture('YOM_INSTALLED_FIXTURE_HELLO');
  const helloPath = path.join(path.dirname(original), 'missing-linker.yom');
  fs.copyFileSync(original, helloPath);
  const opened = await openShow(helloPath);
  facts.languageId = opened.doc.languageId;
  facts.checkBefore = await runYomCommand('check', opened.uri);
  facts.run = await runYomCommand('run', opened.uri);
  facts.build = await runYomCommand('build', opened.uri);
  if (facts.build && facts.build.outputPath) {
    facts.build.artifactExists = fs.existsSync(facts.build.outputPath);
  } else {
    facts.build.artifactExists = false;
  }
  facts.test = await runYomCommand('test', opened.uri);
  facts.checkAfter = await runYomCommand('check', opened.uri);
}

async function exerciseUntrusted(facts) {
  const helloPath = requireFixture('YOM_INSTALLED_FIXTURE_HELLO');
  const opened = await openShow(helloPath);
  facts.languageId = opened.doc.languageId;
  facts.check = await runYomCommand('check', opened.uri);
  facts.run = await runYomCommand('run', opened.uri);
}

async function exerciseSaveFailure(facts) {
  const targetPath = requireFixture('YOM_INSTALLED_FIXTURE_SAVE_FAILURE');
  const diskBefore = fs.readFileSync(targetPath, 'utf8');
  const opened = await openShow(targetPath);
  facts.languageId = opened.doc.languageId;
  await opened.editor.edit((builder) => {
    builder.insert(new vscode.Position(0, 0), '# dirty edit that cannot be saved\n');
  });
  facts.dirtyAfterEdit = opened.doc.isDirty;
  facts.attempts = {};
  for (const kind of ['check', 'run', 'build', 'test']) {
    await vscode.window.showTextDocument(opened.doc);
    const result = await runYomCommand(kind, opened.uri);
    result.stillDirty = opened.doc.isDirty;
    result.diskUnchanged = fs.readFileSync(targetPath, 'utf8') === diskBefore;
    facts.attempts[kind] = result;
  }
  facts.diskUnchanged = fs.readFileSync(targetPath, 'utf8') === diskBefore;
  facts.stillDirty = opened.doc.isDirty;
  facts.diagnostics = serializeDiagnostics(opened.uri);
}

async function exerciseTheme(facts) {
  const themePath = requireFixture('YOM_INSTALLED_FIXTURE_THEME');
  const opened = await openShow(themePath);
  facts.languageId = opened.doc.languageId;
  facts.themeFile = {
    languageId: opened.doc.languageId,
    lineCount: opened.doc.lineCount,
    visible: Boolean(vscode.window.activeTextEditor),
  };
  try {
    await vscode.commands.executeCommand('workbench.action.focusActiveEditorGroup');
  } catch (ignored) {
    // Focus is a courtesy for the screenshot; the file stays visible.
  }
  await sleep(1200);
}

function writeObservation(observation) {
  const outputPath = requireEnv('YOM_INSTALLED_OBSERVATION');
  fs.mkdirSync(path.dirname(outputPath), { recursive: true });
  const tmpPath = `${outputPath}.tmp`;
  fs.writeFileSync(tmpPath, `${JSON.stringify(observation, null, 2)}\n`, 'utf8');
  fs.renameSync(tmpPath, outputPath);
}

async function runScenario(observation) {
  const scenario = process.env.YOM_INSTALLED_SCENARIO || 'unknown';
  observation.scenario = scenario;
  const facts = await collectCommonFacts();
  observation.facts = facts;

  switch (scenario) {
    case 'full':
      await exerciseFull(facts);
      break;
    case 'stale-path':
      await checkHello(facts, 'staleCheck');
      break;
    case 'valid-override':
      await checkHello(facts, 'overrideCheck');
      break;
    case 'missing-cli':
      await checkHello(facts, 'missingCheck');
      break;
    case 'basic-check':
      await checkHello(facts, 'check');
      break;
    case 'basic-open': {
      const helloPath = requireFixture('YOM_INSTALLED_FIXTURE_HELLO');
      const opened = await openShow(helloPath);
      facts.languageId = opened.doc.languageId;
      facts.diagnostics = serializeDiagnostics(opened.uri);
      break;
    }
    case 'missing-linker':
      await exerciseMissingLinker(facts);
      break;
    case 'untrusted':
      await exerciseUntrusted(facts);
      break;
    case 'save-failure':
      await exerciseSaveFailure(facts);
      break;
    case 'theme':
      await exerciseTheme(facts);
      break;
    default:
      throw new Error(`unknown YOM_INSTALLED_SCENARIO: ${scenario}`);
  }
  await refreshCommandFacts(facts);
  facts.outputInvocations = outputInvocations();
  return facts;
}

async function run() {
  const observation = {
    schemaVersion: 1,
    scenario: process.env.YOM_INSTALLED_SCENARIO || 'unknown',
    startedAt: new Date().toISOString(),
    status: 'running',
    facts: { timings: {} },
    error: null,
  };
  let holdForScreenshot = false;
  try {
    await runScenario(observation);
    observation.status = 'complete';
    holdForScreenshot = observation.scenario === 'theme';
  } catch (err) {
    observation.status = 'error';
    observation.error = {
      message: err && err.message ? err.message : String(err),
      stack: err && err.stack ? String(err.stack).slice(0, 4000) : null,
    };
  }
  observation.completedAt = new Date().toISOString();
  writeObservation(observation);
  if (holdForScreenshot) {
    const readyPath = process.env.YOM_INSTALLED_READY;
    if (readyPath) {
      fs.mkdirSync(path.dirname(readyPath), { recursive: true });
      fs.writeFileSync(readyPath, 'screenshot-ready\n', 'utf8');
    }
    // Hold the rendered window until the harness captures it and
    // terminates this process tree.
    await sleep(10 * 60 * 1000);
  }
  if (observation.status !== 'complete') {
    throw new Error(
      `installed qualification probe failed: ${observation.error.message}`,
    );
  }
}

function activate(context) {
  probeContext = context;
  context.subscriptions.push(
    vscode.commands.registerCommand(
      'yomInstalledQualification.ping',
      () => 'pong',
    ),
  );
  run().catch((err) => {
    console.log(`[yom-installed-probe] ${err && err.message ? err.message : err}`);
  });
}

module.exports = { activate };
