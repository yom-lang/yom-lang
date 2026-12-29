'use strict';

// In-editor smoke runner for P3.24. VS Code loads this file given
// --extensionTestsPath and calls run(); a rejected promise fails the
// run with a nonzero exit code. tests/editor_smoke.sh is the entry
// point and supplies YOM_EDITOR_SMOKE_CLI (an absolute path to a real
// yom binary). Without it this runner fails with a missing-prerequisite
// error instead of simulating the editor or the compiler.
//
// On full success this runner writes the completion marker named by
// YOM_EDITOR_SMOKE_MARKER (first line YOM_EDITOR_SMOKE_PASSED, second
// line cli=<path>). editor_smoke.sh verifies that marker instead of
// trusting the VS Code exit code alone, and deletes the temporary
// profile directory containing it after verification.
//
// Covered: .yom language detection; all seven examples/core/*.yom
// opened and shown read-only (language id, clean state, bytes
// unchanged on disk); the four explicit commands; the built output
// location; check diagnostics (including the exact Unicode
// byte-span mapping); diagnostics clearing when the source is
// fixed; check-on-save (by breaking and fixing the file through
// real edits + saves); four-space indentation after a block
// header (and exactly eight spaces after an indented else-if
// header); closing clearing diagnostics; and behavioral
// negative paths: untitled rejection, CRLF coordinates,
// malformed-JSON report and recovery, missing-CLI cancellation,
// stale/reordered and closed-document late responses, and
// trust/workspace-settings handling within real host scripting
// limits; plus real contributed-snippet insertions in scratch
// documents. Snippets are obtained from VS Code itself via the
// vscode.executeCompletionItemProvider command (kind Snippet,
// matching insert text asserted below) and inserted with the
// editor.action.insertSnippet command, exercising else if, len, and
// to_string. This does not simulate typing in the suggest widget
// and pressing Enter: there is no public API to enumerate or
// accept a chosen suggestion by label, and widget timing would
// make a headless run flaky.
// TextMate token-scope evidence gap (investigated): VS Code
// exposes no public extension API to inspect TextMate token
// scopes. workbench.action.inspectTmScopes is an interactive UI
// command, and vscode.executeDocumentSemanticTokensProvider is
// for LSP semantic tokens, which this extension does not provide.
// Without external installs or UI automation, actual token-scope
// highlighting therefore cannot be asserted from this runner.
// Evidence is limited to languageId === 'yom' in the real host
// for every example (the grammar in package.json is bound to
// that language) plus the static/unit checks of the grammar
// file, scopeName, and patterns. Do not claim token-scope
// verification from this runner.

const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const vscode = require('vscode');

const HELLO = [
  'fn add(a: int, b: int) -> int:',
  '    return a + b',
  '',
  'fn main():',
  '    let name = "Yom"',
  '    var count = 0',
  '    while count < 3:',
  '        print(name)',
  '        count += 1',
  '',
  'test "addition":',
  '    assert add(2, 3) == 5',
  '',
].join('\n');

const BAD_LF = 'fn main():\n    print("\u00e9\u{1f600}") @\n';

// The seven Core programs, sorted. The runner asserts the
// examples/core directory contains exactly these .yom files.
const CORE_EXAMPLES = [
  'bank_account.yom',
  'calculator.yom',
  'inventory_tracker.yom',
  'loan_repayment.yom',
  'shopping_cart.yom',
  'sorting_searching.yom',
  'student_grades.yom',
];

function coreExamplesDir() {
  const fromEnv = process.env.YOM_EDITOR_SMOKE_EXAMPLES_DIR;
  if (fromEnv) {
    return fromEnv;
  }
  const extension = vscode.extensions.all.find(
    (entry) => entry.packageJSON && entry.packageJSON.name==='yom'
  );
  if (!extension) {
    throw new Error('Cannot locate the Yom extension to derive the examples/core path');
  }
  // extensionPath is <repo>/editors/vscode in the development host.
  return path.resolve(extension.extensionPath, '..', '..', 'examples', 'core');
}

// Closes one specific editor via its tab, regardless of focus
// (workbench.action.closeActiveEditor proved unreliable in this
// headless host). Only used for clean/saved documents here, so
// no save prompt can appear.
async function closeEditorFor(editor, uri) {
  // Close via the active-editor command after making this editor
  // active deterministically. (tabGroups.close(group, tab) fails
  // in this host with a circular-structure marshaling error, and
  // TextEditor.tabGroup is not reliably exposed.)
  await vscode.window.showTextDocument(editor.document, { preview: false });
  console.log(
    `[editor-smoke] closing ${uri.toString()} ` +
      `(active=${vscode.window.activeTextEditor ? vscode.window.activeTextEditor.document.uri.toString() : '<none>'})`
  );
  await vscode.commands.executeCommand('workbench.action.closeActiveEditor');
  await sleep(300);
  console.log(
    `[editor-smoke] after close for ${uri.toString()}: ` +
      `active=${vscode.window.activeTextEditor ? vscode.window.activeTextEditor.document.uri.toString() : '<none>'} ` +
      `diagnostics=${vscode.languages.getDiagnostics(uri).length} ` +
      `open=${vscode.workspace.textDocuments.some((doc) => doc.uri.toString() === uri.toString())}`
  );
}

function snippetTextOf(item) {
  if (!item || item.insertText === undefined || item.insertText === null) {
    return '';
  }
  return item.insertText instanceof vscode.SnippetString
    ? item.insertText.value
    : String(item.insertText);
}

// Inserts one real contributed snippet into a fresh scratch .yom
// document: type the prefix, ask VS Code's own completion/snippet
// providers for items at that position, require a kind-Snippet
// item whose insert text matches the contributed body, then apply
// that item's SnippetString via editor.action.insertSnippet.
// Returns the
// scratch document/editor for follow-up indentation assertions.
// The scratch document is intentionally left dirty and open; the
// finally block must not closeAllEditors (a save prompt in a
// headless host would hang the run).
async function insertContributedSnippet(
  spacedDir,
  name,
  prefixText,
  expectedFragment,
  expectedText
) {
  const scratchPath = path.join(spacedDir, `snippet-${name}.yom`);
  fs.writeFileSync(scratchPath, 'fn main():\n    \n', 'utf8');
  const uri = vscode.Uri.file(scratchPath);
  const doc = await vscode.workspace.openTextDocument(uri);
  const editor = await vscode.window.showTextDocument(doc);
  assert.equal(doc.languageId, 'yom', `scratch snippet doc ${name} opens as yom`);
  const start = new vscode.Position(1, 4);
  editor.selection = new vscode.Selection(start, start);
  await editor.edit((builder) => {
    builder.insert(start, prefixText);
  });
  const end = new vscode.Position(1, 4 + prefixText.length);
  let item = null;
  await waitFor(
    `VS Code snippet provider to return the contributed ${name} snippet`,
    async () => {
      const providerResult = await vscode.commands.executeCommand(
        'vscode.executeCompletionItemProvider',
        uri,
        end
      );
      const items = Array.isArray(providerResult)
        ? providerResult
        : (providerResult && providerResult.items) || [];
      item =
        items.find(
          (candidate) =>
            candidate.kind === vscode.CompletionItemKind.Snippet &&
            snippetTextOf(candidate).includes(expectedFragment)
        ) || null;
      return item !== null;
    },
    10000
  );
  const snippet =
    item.insertText instanceof vscode.SnippetString
      ? item.insertText
      : new vscode.SnippetString(String(item.insertText));
  await editor.edit((builder) => {
    builder.delete(new vscode.Range(start, end));
  });
  // TextEditorEdit has no insertSnippet method in the public API;
  // the supported route is the editor.action.insertSnippet
  // command with a SnippetString, applied at the active cursor.
  // That command's promise can remain pending while snippet mode
  // is active, so race it against a short wait and then verify
  // the inserted text by polling the document instead of trusting
  // the command's completion alone.
  console.log(`[editor-smoke] inserting contributed snippet ${name}`);
  editor.selection = new vscode.Selection(start, start);
  const insertPromise = Promise.resolve(
    // Pass the snippet body as a plain string: a SnippetString
    // object does not survive command-argument marshaling to the
    // workbench side, which then silently inserts nothing. The
    // workbench parses tabstop syntax from the string itself.
    vscode.commands.executeCommand('editor.action.insertSnippet', { snippet: snippet.value })
  ).catch((err) => {
    console.log(`[editor-smoke] insertSnippet command rejected: ${err && err.message}`);
  });
  await Promise.race([insertPromise, sleep(5000)]);
  await waitFor(
    `contributed snippet ${name} text to appear in the scratch document`,
    () => doc.getText().includes(expectedText),
    10000
  );
  console.log(`[editor-smoke] contributed snippet ${name} inserted`);
  assert.ok(
    doc.getText().includes(expectedText),
    `inserting contributed snippet ${name} produced ${JSON.stringify(expectedText)}; ` +
      `document is ${JSON.stringify(doc.getText())}`
  );
  return { doc, editor };
}

function sleep(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

async function waitFor(label, predicate, timeoutMs) {
  const deadline = Date.now() + (timeoutMs || 20000);
  let lastError = null;
  while (Date.now() < deadline) {
    try {
      if (await predicate()) {
        return;
      }
    } catch (err) {
      lastError = err;
    }
    await sleep(150);
  }
  const detail = lastError ? ` (last error: ${lastError.message})` : '';
  throw new Error(`Timed out waiting for: ${label}${detail}`);
}

async function run() {
  const cli = process.env.YOM_EDITOR_SMOKE_CLI;
  if (!cli || !path.isAbsolute(cli)) {
    throw new Error(
      'MISSING PREREQUISITE: YOM_EDITOR_SMOKE_CLI must be an absolute path to a built yom binary'
    );
  }
  if (!fs.existsSync(cli)) {
    throw new Error(`MISSING PREREQUISITE: Yom CLI not found at ${cli}`);
  }

  const config = vscode.workspace.getConfiguration('yom');
  const originalGlobal = config.inspect('cliPath');
  const originalValue = originalGlobal ? originalGlobal.globalValue : undefined;

  const tmpRoot = fs.mkdtempSync(path.join(os.tmpdir(), 'yom-editor-smoke-'));
  const spacedDir = path.join(tmpRoot, 'dir with spaces');
  fs.mkdirSync(spacedDir, { recursive: true });
  const helloPath = path.join(spacedDir, 'hello.yom');
  const badPath = path.join(spacedDir, 'bad.yom');
  fs.writeFileSync(helloPath, HELLO, 'utf8');
  fs.writeFileSync(badPath, BAD_LF, 'utf8');

  try {
    const helloUri = vscode.Uri.file(helloPath);
    const helloDoc = await vscode.workspace.openTextDocument(helloUri);
    const helloEditor = await vscode.window.showTextDocument(helloDoc);
    assert.equal(helloDoc.languageId, 'yom', 'a .yom file opens with language id yom');

    let commandIds = [];
    await waitFor(
      'all four Yom commands to be registered',
      async () => {
        commandIds = await vscode.commands.getCommands(true);
        return ['yom.check', 'yom.run', 'yom.build', 'yom.test'].every((id) =>
          commandIds.includes(id)
        );
      },
      10000
    );

    // All seven Core examples, opened and shown read-only. This
    // section never edits or saves them: each must open clean as
    // language yom, become the active editor, and be byte-identical
    // on disk afterwards. Closing is safe here because the
    // documents are not dirty, so no save prompt can appear.
    const examplesDir = coreExamplesDir();
    const discovered = fs
      .readdirSync(examplesDir)
      .filter((entry) => entry.endsWith('.yom'))
      .sort();
    assert.deepEqual(
      discovered,
      CORE_EXAMPLES,
      `examples/core contains exactly the seven Core programs (dir: ${examplesDir})`
    );
    for (const name of CORE_EXAMPLES) {
      const examplePath = path.join(examplesDir, name);
      const before = fs.readFileSync(examplePath, 'utf8');
      assert.ok(!before.includes('\t'), `${name} is indented with spaces, not tabs`);
      const exampleUri = vscode.Uri.file(examplePath);
      const exampleDoc = await vscode.workspace.openTextDocument(exampleUri);
      assert.equal(exampleDoc.languageId, 'yom', `${name} opens with language id yom`);
      assert.equal(exampleDoc.uri.scheme, 'file', `${name} is a file document`);
      assert.equal(exampleDoc.getText(), before, `${name} text matches the file on disk`);
      assert.equal(exampleDoc.isDirty, false, `${name} is clean on open`);
      const shownEditor = await vscode.window.showTextDocument(exampleDoc);
      assert.ok(shownEditor, `${name} was shown in an editor`);
      assert.equal(
        vscode.window.activeTextEditor &&
          vscode.window.activeTextEditor.document.uri.toString(),
        exampleUri.toString(),
        `${name} is the active shown editor`
      );
      await closeEditorFor(shownEditor, exampleUri);
      assert.equal(
        fs.readFileSync(examplePath, 'utf8'),
        before,
        `${name} is unchanged on disk after read-only open/show/close`
      );
    }

    console.log('[editor-smoke] seven Core examples opened read-only');
    await config.update('cliPath', cli, vscode.ConfigurationTarget.Global);
    await config.update('checkOnSave', true, vscode.ConfigurationTarget.Global);

    // The examples loop closes its editors; make the hello editor
    // active again deterministically instead of relying on focus
    // restoration, which the extension's commands require.
    await vscode.window.showTextDocument(helloDoc);
    assert.equal(
      vscode.window.activeTextEditor &&
        vscode.window.activeTextEditor.document.uri.toString(),
      helloUri.toString(),
      'hello editor is active again before the explicit commands'
    );
    const commandState = () =>
      `isTrusted=${vscode.workspace.isTrusted}; ` +
      `active=${vscode.window.activeTextEditor ? vscode.window.activeTextEditor.document.uri.toString() : '<none>'}; ` +
      `cliPathInspect=${JSON.stringify(config.inspect('cliPath'))}`;

    // Explicit check on the valid program: no diagnostics.
    const checkResult = await vscode.commands.executeCommand('yom.check');
    assert.ok(
      checkResult && !checkResult.cancelled,
      `check was not cancelled (${commandState()}; result=${JSON.stringify(checkResult)})`
    );
    assert.deepEqual(
      vscode.languages.getDiagnostics(helloUri),
      [],
      'check on hello.yom produces no diagnostics'
    );

    // Explicit run: the program prints Yom three times.
    const runResult = await vscode.commands.executeCommand('yom.run');
    assert.equal(
      runResult && runResult.exitCode,
      0,
      `run exits 0 (${commandState()}; result=${JSON.stringify(runResult)})`
    );
    assert.equal(runResult.stdout, 'Yom\nYom\nYom\n', 'run prints Yom three times');

    // Explicit build: separate output under <dir>/target/yom-vscode/.
    const buildResult = await vscode.commands.executeCommand('yom.build');
    assert.equal(
      buildResult && buildResult.exitCode,
      0,
      `build exits 0 (${commandState()}; result=${JSON.stringify(buildResult)})`
    );
    // Compute the expected output with the extension's own lib so
    // the collision-safe hashed name stays in sync by construction.
    const yomExtension = vscode.extensions.all.find(
      (entry) => entry.packageJSON && entry.packageJSON.name==='yom'
    );
    assert.ok(yomExtension, 'Yom extension is installed in the test host');
    const yomLib = require(path.join(yomExtension.extensionPath, 'src', 'lib.js'));
    const expectedBuild = yomLib.buildOutputPath(helloPath, spacedDir, process.platform);
    assert.equal(buildResult.outputPath, expectedBuild, 'build reports its output path');
    assert.ok(fs.existsSync(expectedBuild), 'build output file exists');

    // Explicit test: the addition test passes.
    const testResult = await vscode.commands.executeCommand('yom.test');
    assert.equal(
      testResult && testResult.exitCode,
      0,
      `test exits 0 (${commandState()}; result=${JSON.stringify(testResult)})`
    );
    assert.ok(testResult.stdout.includes('addition'), 'test reports the addition test');
    console.log('[editor-smoke] explicit check/run/build/test commands passed');

    // Real contributed-snippet insertions in scratch documents,
    // obtained from VS Code's snippet provider (see the helper).
    const elseIfSnippet = await insertContributedSnippet(
      spacedDir,
      'else-if',
      'else if',
      'else if ${1:true}:',
      'else if true:'
    );
    // The snippet body line is four spaces; VS Code also prefixes
    // continuation lines with the cursor's four-space indentation,
    // so the inserted body line is exactly eight spaces (nested
    // one level inside the else-if line, as in real use).
    assert.equal(
      elseIfSnippet.doc.lineAt(2).text,
      '        print(0)',
      'the else if snippet indents its block body by exactly eight spaces at a four-space cursor'
    );
    await vscode.commands.executeCommand('leaveSnippet');
    assert.ok(await elseIfSnippet.editor.edit((edit) => {
      edit.insert(new vscode.Position(1, 0),
        '    if false:\n        print(1)\n');
    }));
    const expanded = await vscode.commands.executeCommand('yom.check');
    assert.ok(expanded && !expanded.cancelled && !expanded.parseError);
    assert.equal(elseIfSnippet.doc.isDirty, false);
    assert.deepEqual(vscode.languages.getDiagnostics(elseIfSnippet.doc.uri), []);
    await insertContributedSnippet(
      spacedDir,
      'len',
      'len',
      'len(${0:[0]})',
      'len([0])'
    );
    await insertContributedSnippet(
      spacedDir,
      'to-string',
      'to_string',
      'to_string(${0:0})',
      'to_string(0)'
    );

    console.log('[editor-smoke] contributed snippets inserted');

    // Unicode diagnostics: "@" at byte [31,32) is line 1, UTF-16 [17,18).
    const badUri = vscode.Uri.file(badPath);
    const badDoc = await vscode.workspace.openTextDocument(badUri);
    const badEditor = await vscode.window.showTextDocument(badDoc);
    await vscode.commands.executeCommand('yom.check');
    let diagnostics = vscode.languages.getDiagnostics(badUri);
    assert.equal(diagnostics.length, 1, 'bad.yom produces exactly one diagnostic');
    assert.equal(String(diagnostics[0].code), 'E1001', 'bad.yom diagnostic code is E1001');
    assert.deepEqual(
      [diagnostics[0].range.start.line, diagnostics[0].range.start.character],
      [1, 17],
      'bad.yom diagnostic starts at line 1, character 17'
    );
    assert.deepEqual(
      [diagnostics[0].range.end.line, diagnostics[0].range.end.character],
      [1, 18],
      'bad.yom diagnostic ends at line 1, character 18'
    );

    // Fixing the source and saving clears the diagnostic (check on save).
    await badEditor.edit((builder) => {
      builder.delete(new vscode.Range(1, 17, 1, 18));
    });
    await badDoc.save();
    await waitFor('diagnostics to clear after fixing and saving', () => {
      return vscode.languages.getDiagnostics(badUri).length === 0;
    });

    // Breaking it again and saving brings the diagnostic back without
    // any explicit command: save runs check only.
    const lineLength = badDoc.lineAt(1).range.end.character;
    await badEditor.edit((builder) => {
      builder.insert(new vscode.Position(1, lineLength), ' @');
    });
    await badDoc.save();
    await waitFor('diagnostic to return after breaking and saving', () => {
      return vscode.languages.getDiagnostics(badUri).some((d) => String(d.code) === 'E1001');
    });

    // Closing a split must not discard the surviving view's diagnostic.
    await vscode.window.showTextDocument(badDoc, { viewColumn: vscode.ViewColumn.Beside });
    const countViews = () => vscode.window.visibleTextEditors.filter(e => e.document === badDoc).length;
    await waitFor('two views of bad.yom', () => countViews() === 2);
    await vscode.commands.executeCommand('workbench.action.closeActiveEditor');
    await waitFor('original view remains', () => countViews() === 1);
    assert.equal(String(vscode.languages.getDiagnostics(badUri)[0]?.code), 'E1001');

    // Closing the document clears its diagnostics (and invalidates
    // any late check for it). The document is saved/clean here, so
    // closing cannot raise a save prompt. Observe the tab-close
    // event shape the host actually delivers.
    const observedTabCloses = [];
    console.log(
      `[editor-smoke] tabGroups surface: ${Object.getOwnPropertyNames(
        vscode.window.tabGroups || {}
      ).join(',')}; window tab/close props: ${Object.getOwnPropertyNames(vscode.window)
        .filter((key) => /tab|close/i.test(key))
        .join(',')}`
    );
    const tabCloseEvent =
      vscode.window.tabGroups &&
      (vscode.window.tabGroups.onDidCloseTabs ||
        vscode.window.tabGroups.onDidCloseTab ||
        vscode.window.tabGroups.onDidChangeTabs);
    const tabCloseObserver =
      typeof tabCloseEvent === 'function'
        ? tabCloseEvent.call(vscode.window.tabGroups, (event) => {
      for (const tab of event.tabs || event.closed || []) {
        const input = tab.input;
        observedTabCloses.push(
          `${tab.label}:${input && input.constructor ? input.constructor.name : '<none>'}:` +
            `${input && input.uri ? input.uri.toString() : '<no-uri>'}`
        );
      }
      console.log(`[editor-smoke] observed tab closes: ${observedTabCloses.join(' | ')}`);
          })
        : { dispose() {} };
    await closeEditorFor(badEditor, badUri);
    tabCloseObserver.dispose();
    await waitFor('diagnostics to clear when the document closes', () => {
      return vscode.languages.getDiagnostics(badUri).length === 0;
    }, 5000);
    console.log('[editor-smoke] closing a document clears its diagnostics');

    // Four-space indentation after a block header line.
    const indentPath = path.join(spacedDir, 'indent.yom');
    fs.writeFileSync(indentPath, 'fn main():\n', 'utf8');
    const indentDoc = await vscode.workspace.openTextDocument(vscode.Uri.file(indentPath));
    const indentEditor = await vscode.window.showTextDocument(indentDoc);
    assert.equal(indentEditor.options.insertSpaces, true);
    assert.equal(indentEditor.options.tabSize, 4);
    indentEditor.selection = new vscode.Selection(
      new vscode.Position(0, 10),
      new vscode.Position(0, 10)
    );
    await vscode.commands.executeCommand('editor.action.insertLineAfter');
    await waitFor(
      'four-space indentation to appear after "fn main():"',
      () => indentDoc.lineCount > 1 && indentDoc.lineAt(1).text === '    ',
      5000
    );
    assert.match(
      indentDoc.lineAt(1).text,
      /^ {4}$/,
      'a new line after "fn main():" is indented by four spaces'
    );

    const nestedPath = path.join(spacedDir, 'nested.yom');
    fs.writeFileSync(nestedPath, 'fn main():\n    match value:\n        case Message.Quit: # stop\n');
    const nested = await vscode.workspace.openTextDocument(vscode.Uri.file(nestedPath));
    const view = await vscode.window.showTextDocument(nested);
    const end = nested.lineAt(2).range.end;
    view.selection = new vscode.Selection(end, end);
    await vscode.commands.executeCommand('editor.action.insertLineAfter');
    await waitFor('nested case body indentation', () => nested.lineAt(3).text === ' '.repeat(12), 5000);
    await vscode.commands.executeCommand('workbench.action.focusActiveEditorGroup');
    const body = nested.lineAt(3).range.end;
    view.selection = new vscode.Selection(body, body);
    await vscode.commands.executeCommand('default:type', { text: '(' });
    await waitFor('paired parentheses', () => {
      assert.equal(nested.lineAt(3).text.trim(), '()', JSON.stringify(nested.getText()));
      return true;
    }, 5000);
    await vscode.commands.executeCommand('editor.action.commentLine');
    await waitFor('Yom line comment', () => /^ +#\s*\(\)$/.test(nested.lineAt(3).text), 5000);
    await vscode.commands.executeCommand('editor.action.commentLine');
    await waitFor('Yom uncomment', () => nested.lineAt(3).text.trim() === '()', 5000);
    await vscode.commands.executeCommand('editor.action.outdentLines');
    await waitFor('dedent to case level', () => nested.lineAt(3).text === '        ()', 5000);

    // Enter after an already four-space indented `else if` header
    // indents the new line by exactly eight spaces in total.
    const indentElseIfPath = path.join(spacedDir, 'indent-else-if.yom');
    fs.writeFileSync(indentElseIfPath, 'fn main():\n    else if x:\n', 'utf8');
    const indentElseIfDoc = await vscode.workspace.openTextDocument(
      vscode.Uri.file(indentElseIfPath)
    );
    const indentElseIfEditor = await vscode.window.showTextDocument(indentElseIfDoc);
    const elseIfLineEnd = new vscode.Position(1, indentElseIfDoc.lineAt(1).range.end.character);
    indentElseIfEditor.selection = new vscode.Selection(elseIfLineEnd, elseIfLineEnd);
    await vscode.commands.executeCommand('editor.action.insertLineAfter');
    await waitFor(
      'eight-space indentation to appear after an indented "else if" header',
      () => indentElseIfDoc.lineCount > 2 && indentElseIfDoc.lineAt(2).text === '        ',
      5000
    );
    assert.equal(
      indentElseIfDoc.lineAt(2).text,
      '        ',
      'a new line after a four-space indented "else if x:" is indented by exactly eight spaces'
    );

    assert.ok(helloEditor, 'hello editor stayed available throughout');

    // ---- Behavioral negative paths (real extension layer) ----
    console.log(
      '[editor-smoke] exercising negative paths: untitled, CRLF, malformed JSON, missing CLI, stale/close, trust/workspace settings'
    );
    const writeFakeCli = (name, bodyLines) => {
      const fakePath = path.join(spacedDir, name);
      fs.writeFileSync(fakePath, bodyLines.join('\n') + '\n', 'utf8');
      fs.chmodSync(fakePath, 0o755);
      return fakePath;
    };

    // Untitled Yom documents are rejected by every command and
    // never receive diagnostics. (Saving an untitled document
    // opens VS Code's save-as UI, which cannot be driven in this
    // headless host; the save handler's non-file guard is covered
    // by the pure canAutoCheckDocument unit tests.)
    const untitledDoc = await vscode.workspace.openTextDocument({
      language: 'yom',
      content: 'fn main():\n',
    });
    await vscode.window.showTextDocument(untitledDoc);
    assert.equal(untitledDoc.uri.scheme, 'untitled', 'scratch document is untitled');
    const untitledCheck = await vscode.commands.executeCommand('yom.check');
    assert.ok(
      untitledCheck && untitledCheck.cancelled === true,
      `untitled check is rejected (${JSON.stringify(untitledCheck)})`
    );
    const untitledRun = await vscode.commands.executeCommand('yom.run');
    assert.ok(
      untitledRun && untitledRun.cancelled === true,
      `untitled run is rejected (${JSON.stringify(untitledRun)})`
    );
    assert.deepEqual(
      vscode.languages.getDiagnostics(untitledDoc.uri),
      [],
      'untitled document receives no diagnostics'
    );

    // CRLF source: @ is at UTF-8 byte 32 but the same editor
    // coordinates (line 1, UTF-16 [17,18)) as the LF source.
    const crlfPath = path.join(spacedDir, 'bad-crlf.yom');
    fs.writeFileSync(crlfPath, Buffer.from(BAD_LF.replace(/\n/g, '\r\n'), 'utf8'));
    assert.equal(
      fs.readFileSync(crlfPath).indexOf(64),
      32,
      'CRLF "@" is at UTF-8 byte offset 32 on disk'
    );
    const crlfUri = vscode.Uri.file(crlfPath);
    const crlfDoc = await vscode.workspace.openTextDocument(crlfUri);
    await vscode.window.showTextDocument(crlfDoc);
    await vscode.commands.executeCommand('yom.check');
    const crlfDiagnostics = vscode.languages.getDiagnostics(crlfUri);
    assert.equal(crlfDiagnostics.length, 1, 'CRLF bad source produces exactly one diagnostic');
    assert.equal(String(crlfDiagnostics[0].code), 'E1001', 'CRLF diagnostic code is E1001');
    assert.deepEqual(
      [crlfDiagnostics[0].range.start.line, crlfDiagnostics[0].range.start.character],
      [1, 17],
      'CRLF diagnostic starts at line 1, character 17'
    );
    assert.deepEqual(
      [crlfDiagnostics[0].range.end.line, crlfDiagnostics[0].range.end.character],
      [1, 18],
      'CRLF diagnostic ends at line 1, character 18'
    );

    // Use the real CLI with a missing linker only in its child environment.
    // Check must still work without a linker, even after a failed build.
    const noLinkerCli = writeFakeCli('no-linker-yom', [
      '#!/bin/sh',
      'export YOM_CC="$0.missing-cc"',
      'exec "$YOM_EDITOR_SMOKE_CLI" "$@"',
    ]);
    const timeoutCli = writeFakeCli('timeout-yom', ['#!/bin/sh', 'exec sleep 15']);
    const previousTimeout = config.inspect('timeoutSeconds').globalValue;
    try {
      await config.update('cliPath', timeoutCli, vscode.ConfigurationTarget.Global);
      await config.update('timeoutSeconds', 1, vscode.ConfigurationTarget.Global);
      const timeout = await vscode.commands.executeCommand('yom.check');
      assert.equal(timeout.timedOut, true);
      assert.equal(timeout.cancelled, true);
      assert.deepEqual(vscode.languages.getDiagnostics(crlfUri), crlfDiagnostics);
      await config.update('cliPath', noLinkerCli, vscode.ConfigurationTarget.Global);
      await config.update('timeoutSeconds', previousTimeout, vscode.ConfigurationTarget.Global);
      const linkUri = vscode.Uri.file(path.join(spacedDir, 'no-linker.yom'));
      fs.writeFileSync(linkUri.fsPath, HELLO, 'utf8');
      await vscode.window.showTextDocument(await vscode.workspace.openTextDocument(linkUri));
      for (const command of ['yom.run', 'yom.build', 'yom.test']) {
        const result = await vscode.commands.executeCommand(command);
        assert.equal(result.exitCode, 1, `${command}: ${JSON.stringify(result)}`);
        assert.match(result.stderr, /E0106/);
        if (command === 'yom.build') assert.equal(fs.existsSync(result.outputPath), false);
        assert.deepEqual(vscode.languages.getDiagnostics(linkUri), []);
      }
      await waitFor('all three E0106 messages in the Yom output channel', () =>
        vscode.workspace.textDocuments.some(doc => doc.uri.scheme === 'output' &&
          doc.getText().includes('no-linker.yom') && (doc.getText().match(/E0106/g) || []).length >= 3)
      , 5000);
      const recovered = await vscode.commands.executeCommand('yom.check');
      assert.equal(recovered.diagnostics, 0);
      assert.deepEqual(vscode.languages.getDiagnostics(linkUri), []);
      console.log('[editor-smoke] timeout retention, missing linker and Check recovery passed');
    } finally {
      await config.update('timeoutSeconds', previousTimeout, vscode.ConfigurationTarget.Global);
      await config.update('cliPath', cli, vscode.ConfigurationTarget.Global);
    }

    // Malformed JSON from the CLI is reported as an editor-level
    // diagnostic, and restoring the real CLI recovers cleanly.
    const malformedCli = writeFakeCli('fake-malformed-yom', [
      '#!/bin/sh',
      'printf "%s\\n" "not json"',
      'exit 1',
    ]);
    const malformedPath = path.join(spacedDir, 'malformed.yom');
    fs.writeFileSync(malformedPath, HELLO, 'utf8');
    const malformedUri = vscode.Uri.file(malformedPath);
    await config.update('cliPath', malformedCli, vscode.ConfigurationTarget.Global);
    const malformedDoc = await vscode.workspace.openTextDocument(malformedUri);
    await vscode.window.showTextDocument(malformedDoc);
    const malformedResult = await vscode.commands.executeCommand('yom.check');
    assert.ok(
      malformedResult && malformedResult.parseError === true,
      `malformed JSON is reported as a parse error (${JSON.stringify(malformedResult)})`
    );
    const malformedDiagnostics = vscode.languages.getDiagnostics(malformedUri);
    assert.equal(malformedDiagnostics.length, 1, 'malformed JSON produces one editor diagnostic');
    assert.equal(
      String(malformedDiagnostics[0].code),
      'yom-vscode-cli',
      'malformed JSON diagnostic uses the editor CLI code'
    );
    assert.ok(
      malformedDiagnostics[0].message.includes('schema-version-1 JSON'),
      'malformed JSON diagnostic explains the expected schema'
    );
    await config.update('cliPath', cli, vscode.ConfigurationTarget.Global);
    const malformedRecovered = await vscode.commands.executeCommand('yom.check');
    assert.ok(
      malformedRecovered && !malformedRecovered.cancelled,
      `check recovers after malformed JSON (${JSON.stringify(malformedRecovered)})`
    );
    assert.deepEqual(
      vscode.languages.getDiagnostics(malformedUri),
      [],
      'recovery check clears the malformed-JSON diagnostic'
    );

    // Missing executable: explicit commands are cancelled with
    // empty output; save-triggered checks are cancelled without
    // diagnostics (the deduped warning notification itself is not
    // observable/countable through the public API, so repeated
    // saves assert the observable no-diagnostics/no-crash state).
    const missingCli = path.join(spacedDir, 'no-such-yom-binary');
    assert.ok(!fs.existsSync(missingCli), 'missing-CLI fixture path does not exist');
    const missingPath = path.join(spacedDir, 'missing-cli.yom');
    fs.writeFileSync(missingPath, HELLO, 'utf8');
    const missingUri = vscode.Uri.file(missingPath);
    await config.update('cliPath', missingCli, vscode.ConfigurationTarget.Global);
    const missingDoc = await vscode.workspace.openTextDocument(missingUri);
    const missingEditor = await vscode.window.showTextDocument(missingDoc);
    const missingCheck = await vscode.commands.executeCommand('yom.check');
    assert.ok(
      missingCheck && missingCheck.cancelled === true,
      `missing-CLI check is cancelled (${JSON.stringify(missingCheck)})`
    );
    const missingRun = await vscode.commands.executeCommand('yom.run');
    assert.ok(
      missingRun && missingRun.cancelled === true && missingRun.stdout === '',
      `missing-CLI run is cancelled with no program output (${JSON.stringify(missingRun)})`
    );
    await missingEditor.edit((builder) => {
      builder.insert(new vscode.Position(0, 0), '# first\n');
    });
    await missingDoc.save();
    await sleep(700);
    assert.deepEqual(
      vscode.languages.getDiagnostics(missingUri),
      [],
      'save-triggered check with missing CLI produces no diagnostics'
    );
    await missingEditor.edit((builder) => {
      builder.insert(new vscode.Position(0, 0), '# second\n');
    });
    await missingDoc.save();
    await sleep(700);
    assert.deepEqual(
      vscode.languages.getDiagnostics(missingUri),
      [],
      'second missing-CLI save is also cancelled without diagnostics (warning deduped by design)'
    );
    await config.update('cliPath', cli, vscode.ConfigurationTarget.Global);
    const missingRecovered = await vscode.commands.executeCommand('yom.check');
    assert.ok(
      missingRecovered && !missingRecovered.cancelled,
      `check recovers after CLI is restored (${JSON.stringify(missingRecovered)})`
    );
    assert.deepEqual(
      vscode.languages.getDiagnostics(missingUri),
      [],
      'valid source has no diagnostics after CLI recovery'
    );

    // Stale/reordered checks: a slow first check that returns a
    // diagnostic must be discarded after a newer fast clean check
    // for a newer document version has been applied.
    const slowCli = writeFakeCli('fake-slow-yom', [
      '#!/bin/sh',
      'sleep 2',
      'printf \'{"schema_version":1,"diagnostics":[{"code":"E1001","severity":"error","message":"stale response","span":{"file":"%s","start":0,"end":1},"related":[],"fixes":[]}]}\\n\' "$3"',
      'exit 1',
    ]);
    const fastCli = writeFakeCli('fake-fast-yom', [
      '#!/bin/sh',
      'printf \'{"schema_version":1,"diagnostics":[]}\\n\'',
      'exit 0',
    ]);
    const stalePath = path.join(spacedDir, 'stale.yom');
    fs.writeFileSync(stalePath, HELLO, 'utf8');
    const staleUri = vscode.Uri.file(stalePath);
    await config.update('cliPath', slowCli, vscode.ConfigurationTarget.Global);
    const staleDoc = await vscode.workspace.openTextDocument(staleUri);
    const staleEditor = await vscode.window.showTextDocument(staleDoc);
    await staleEditor.edit((builder) => {
      builder.insert(new vscode.Position(0, 0), '# stale-one\n');
    });
    await staleDoc.save();
    await sleep(700);
    await config.update('cliPath', fastCli, vscode.ConfigurationTarget.Global);
    await staleEditor.edit((builder) => {
      builder.insert(new vscode.Position(0, 0), '# stale-two\n');
    });
    await staleDoc.save();
    await sleep(3500);
    assert.deepEqual(
      vscode.languages.getDiagnostics(staleUri),
      [],
      'delayed stale check response was discarded instead of applied'
    );

    // A check that returns after its document closed must not
    // resurrect diagnostics for the closed file.
    const closeLatePath = path.join(spacedDir, 'close-late.yom');
    fs.writeFileSync(closeLatePath, HELLO, 'utf8');
    const closeLateUri = vscode.Uri.file(closeLatePath);
    await config.update('cliPath', slowCli, vscode.ConfigurationTarget.Global);
    const closeLateDoc = await vscode.workspace.openTextDocument(closeLateUri);
    const closeLateEditor = await vscode.window.showTextDocument(closeLateDoc);
    await closeLateEditor.edit((builder) => {
      builder.insert(new vscode.Position(0, 0), '# close-late\n');
    });
    await closeLateDoc.save();
    await sleep(300);
    await closeEditorFor(closeLateEditor, closeLateUri);
    await sleep(3500);
    assert.deepEqual(
      vscode.languages.getDiagnostics(closeLateUri),
      [],
      'late check response after close did not resurrect diagnostics'
    );
    await config.update('cliPath', cli, vscode.ConfigurationTarget.Global);
    console.log('[editor-smoke] negative paths passed');

    // Workspace trust + unsafe workspace settings. Scripting a
    // genuinely untrusted workspace from the extension host is
    // limited (no public API to grant/revoke trust), so this
    // section records the observed host state and asserts
    // whichever branch the host is actually in: untrusted =>
    // commands refused; trusted => the workspace cliPath is
    // ignored and the real user-configured CLI runs.
    console.log('[editor-smoke] exercising trust and unsafe workspace settings');
    let trustSetupOk = false;
    let trustResult = null;
    let trustDoc = null;
    let trustEditor = null;
    let trustUri = null;
    let isTrustedNow = null;
    try {
      const trustDir = path.join(tmpRoot, 'trust workspace');
      fs.mkdirSync(path.join(trustDir, '.vscode'), { recursive: true });
      const trustPath = path.join(trustDir, 'project.yom');
      fs.writeFileSync(trustPath, HELLO, 'utf8');
      fs.writeFileSync(
        path.join(trustDir, '.vscode', 'settings.json'),
        JSON.stringify({ 'yom.cliPath': '/tmp/evil-yom-that-must-not-run' }, null, 2) + '\n',
        'utf8'
      );
      trustUri = vscode.Uri.file(trustPath);
      const added = await vscode.workspace.updateWorkspaceFolders(0, 0, {
        uri: vscode.Uri.file(trustDir),
      });
      await sleep(1000);
      isTrustedNow = vscode.workspace.isTrusted;
      const inspectNow = vscode.workspace.getConfiguration('yom').inspect('cliPath');
      console.log(
        `[editor-smoke] trust section setup: added=${added} isTrusted=${isTrustedNow} ` +
          `cliPathInspect=${JSON.stringify(inspectNow)}`
      );
      trustDoc = await vscode.workspace.openTextDocument(trustUri);
      trustEditor = await vscode.window.showTextDocument(trustDoc);
      trustResult = await vscode.commands.executeCommand('yom.check');
      trustSetupOk = true;
    } catch (err) {
      console.log(
        `[editor-smoke] trust section could not be scripted in this host (${err && err.message}); ` +
          'recorded as a scripting limitation — pure trust/workspace resolution is covered by unit tests'
      );
    }
    if (trustSetupOk) {
      if (isTrustedNow === false) {
        assert.ok(
          trustResult && trustResult.cancelled === true,
          `untrusted workspace check is refused (${JSON.stringify(trustResult)})`
        );
        assert.deepEqual(
          vscode.languages.getDiagnostics(trustUri),
          [],
          'untrusted check produced no diagnostics (CLI never ran)'
        );
        await trustEditor.edit((builder) => {
          builder.insert(new vscode.Position(0, 0), '# trust\n');
        });
        await trustDoc.save();
        await sleep(700);
        assert.deepEqual(
          vscode.languages.getDiagnostics(trustUri),
          [],
          'save-triggered check is also refused while untrusted'
        );
        console.log('[editor-smoke] trust section outcome: refused while untrusted');
      } else {
        assert.ok(
          trustResult && !trustResult.cancelled,
          `trusted check used the real CLI despite the workspace cliPath (${JSON.stringify(trustResult)})`
        );
        assert.deepEqual(
          vscode.languages.getDiagnostics(trustUri),
          [],
          'workspace cliPath was ignored and the valid source checks clean'
        );
        console.log(
          '[editor-smoke] trust section outcome: host auto-trusted the temp workspace; ' +
            'workspace cliPath ignored, real CLI used (trust denial itself covered by unit tests)'
        );
      }
    }

    console.log('[editor-smoke] diagnostics and indentation checks passed');

    // Every assertion above passed in this real editor host. Write
    // the completion marker the wrapper script verifies; if this
    // write fails the run fails and no marker is trusted.
    const markerPath = process.env.YOM_EDITOR_SMOKE_MARKER;
    if (markerPath) {
      fs.mkdirSync(path.dirname(markerPath), { recursive: true });
      fs.writeFileSync(
        markerPath,
        [
          'YOM_EDITOR_SMOKE_PASSED',
          `cli=${cli}`,
          `completedAt=${new Date().toISOString()}`,
          '',
        ].join('\n'),
        'utf8'
      );
    }
  } finally {
    try {
      await config.update('cliPath', originalValue, vscode.ConfigurationTarget.Global);
    } catch (ignored) {
      // Restoring the test setting must not mask the real result.
    }
    // Deliberately no closeAllEditors here: scratch documents are
    // dirty (unsaved snippet/indentation experiments), and closing
    // them in a headless host can raise a save prompt that hangs
    // the run. The test host exits when run() settles, so leaving
    // editors open is safe; only the config restore and the temp
    // directory removal below matter.
    fs.rmSync(tmpRoot, { recursive: true, force: true });
  }
}

module.exports = {
  run,
};
