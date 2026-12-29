'use strict';

// Real VS Code host test for the DX.10 LSP client.
//
// VS Code loads this file given --extensionTestsPath and calls run();
// tests/lsp_smoke.py is the cross-platform launcher (it also has a
// tests/lsp_smoke.sh wrapper for the rbuild editor image). The
// runner needs YOM_LSP_SMOKE_CLI, an absolute path to a built `yom`
// binary whose `yom lsp` stdio server is the Lead-owned component;
// without it the runner fails loudly instead of simulating the
// server. On full success it writes the marker named by
// YOM_LSP_SMOKE_MARKER (first line YOM_LSP_SMOKE_PASSED, second line
// cli=<path>), which the launcher verifies instead of trusting the
// VS Code exit code alone.
//
// Covered against the real server in a real host: completion of the
// starter call (`ad` offers `add`), hover on the call site,
// go-to-definition back to the declaration line, signature help
// with parameter b active after `add(2, `, formatting `add(2,3)` to
// `add(2, 3)` without touching the file on disk, live diagnostics
// on an unsaved CRLF buffer with an emoji (insert ` @`, see E1001 at
// exactly line 1, UTF-16 [17,18), fix it without saving and see the
// diagnostic clear while the disk bytes stay identical), a rapid
// break-and-fix stale smoke, close clearing diagnostics, and
// reopening the same file re-syncing with the server.
//
// The final project section adds a real two-folder project (an app
// folder importing a sibling `arithmetic` package, both under
// directories with spaces and an emoji) through
// updateWorkspaceFolders. That must restart the server with fresh
// trustedRoots grants: the importer's live diagnostics then react
// to an unsaved dependency-overlay change (removing `pub` from the
// exporter in a buffer only) and to a closed-dependency disk
// change that only the file watcher can report
// (workspace/didChangeWatchedFiles), and clear again when each
// change is restored. Against an older server without project
// support these assertions fail loudly rather than passing on
// buffer-only behaviour.
//
// Deterministic stale-version discard (a delayed reply for version N
// arriving after version N+1) cannot be forced against the real
// server from the host API, so it is covered by the fake-server
// unit tests in unit.test.js; the rapid edit below is only a host
// smoke. Toggling workspace trust also has no public host API, so
// Restricted Mode is asserted by the unit tests and this runner
// requires the trusted empty-window profile its launcher creates.

const assert = require('node:assert/strict');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const vscode = require('vscode');

const STARTER = [
  'fn add(a: int, b: int) -> int:',
  '    return a + b',
  '',
  'fn main():',
  '    let total = add(2, 3)',
  '    print(total)',
  '',
].join('\n');

const COMPLETION_SOURCE = [
  'fn add(a: int, b: int) -> int:',
  '    return a + b',
  '',
  'fn main():',
  '    let total = ad',
  '',
].join('\n');

const FORMAT_SOURCE =
  'fn add(a: int, b: int) -> int:\n' +
  '    return a + b\n' +
  '\n' +
  'fn main():\n' +
  '    print(add(2,3))\n';

const CRLF_SOURCE = 'fn main():\r\n    print("\u00e9\u{1f600}")\r\n';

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
    await sleep(250);
  }
  const detail = lastError ? ` (last error: ${lastError.message})` : '';
  throw new Error(`Timed out waiting for: ${label}${detail}`);
}

function completionLabels(result) {
  const items = Array.isArray(result) ? result : (result && result.items) || [];
  return items.map((item) => {
    if (!item) {
      return '';
    }
    if (typeof item.label === 'string') {
      return item.label;
    }
    if (item.label && typeof item.label.label === 'string') {
      return item.label.label;
    }
    return '';
  });
}

function hoverText(hover) {
  if (!hover || !hover.contents) {
    return '';
  }
  const contents = Array.isArray(hover.contents) ? hover.contents : [hover.contents];
  return contents
    .map((entry) =>
      typeof entry === 'string'
        ? entry
        : entry && typeof entry.value === 'string'
          ? entry.value
          : String(entry)
    )
    .join('\n');
}

function asArray(value) {
  if (value === null || value === undefined) {
    return [];
  }
  return Array.isArray(value) ? value : [value];
}

async function closeEditor(document) {
  await vscode.window.showTextDocument(document, { preview: false });
  await vscode.commands.executeCommand('workbench.action.closeActiveEditor');
  await sleep(300);
}

async function run() {
  const cli = process.env.YOM_LSP_SMOKE_CLI;
  if (!cli || !path.isAbsolute(cli)) {
    throw new Error(
      'MISSING PREREQUISITE: YOM_LSP_SMOKE_CLI must be an absolute path to a built yom binary'
    );
  }
  if (!fs.existsSync(cli)) {
    throw new Error(`MISSING PREREQUISITE: Yom CLI not found at ${cli}`);
  }
  assert.equal(
    vscode.workspace.isTrusted,
    true,
    'LSP host runner requires a trusted window (its launcher creates an empty temp profile); ' +
      'Restricted Mode behaviour is covered by the unit tests because trust cannot be toggled via the host API'
  );

  const config = vscode.workspace.getConfiguration('yom');
  const originalCli = config.inspect('cliPath');
  const originalCliValue = originalCli ? originalCli.globalValue : undefined;
  const originalLsp = config.inspect('lsp.enabled');
  const originalLspValue = originalLsp ? originalLsp.globalValue : undefined;

  // The launcher owns the marker directory until VS Code exits. Windows
  // can keep workspace watcher handles open for the host's lifetime.
  const markerPath = process.env.YOM_LSP_SMOKE_MARKER;
  const parent = markerPath ? path.dirname(markerPath) : os.tmpdir();
  const tmpRoot = fs.mkdtempSync(path.join(parent, 'yom-lsp-smoke-'));
  const spacedDir = path.join(tmpRoot, 'dir with spaces');
  fs.mkdirSync(spacedDir, { recursive: true });

  try {
    await config.update('cliPath', cli, vscode.ConfigurationTarget.Global);
    await config.update('lsp.enabled', true, vscode.ConfigurationTarget.Global);

    // --- Completion: `ad` inside main offers the declared `add`. ---
    const completionPath = path.join(spacedDir, 'completion.yom');
    fs.writeFileSync(completionPath, COMPLETION_SOURCE, 'utf8');
    const completionUri = vscode.Uri.file(completionPath);
    const completionDoc = await vscode.workspace.openTextDocument(completionUri);
    await vscode.window.showTextDocument(completionDoc);
    assert.equal(completionDoc.languageId, 'yom', 'completion fixture opens as yom');
    const completionLine = completionDoc.lineAt(4);
    const completionPos = new vscode.Position(4, completionLine.range.end.character);
    let labels = [];
    await waitFor(
      'LSP completion to offer add for the partial identifier ad',
      async () => {
        const result = await vscode.commands.executeCommand(
          'vscode.executeCompletionItemProvider',
          completionUri,
          completionPos
        );
        labels = completionLabels(result);
        return labels.includes('add');
      },
      30000
    );
    console.log(`[lsp-smoke] completion offered add (labels: ${labels.join(', ')})`);
    await waitFor('unknown partial name before closing', () =>
      vscode.languages.getDiagnostics(completionUri).some((d) => String(d.code) === 'E2002'));
    await closeEditor(completionDoc);
    await waitFor('closing removes the partial name diagnostic', () =>
      vscode.languages.getDiagnostics(completionUri).length === 0);

    // --- Hover, definition, signature help on the starter call. ---
    const starterPath = path.join(spacedDir, 'starter.yom');
    fs.writeFileSync(starterPath, STARTER, 'utf8');
    const starterUri = vscode.Uri.file(starterPath);
    const starterDoc = await vscode.workspace.openTextDocument(starterUri);
    await vscode.window.showTextDocument(starterDoc);
    const callLineText = starterDoc.lineAt(4).text;
    const callChar = callLineText.indexOf('add');
    assert.ok(callChar >= 0, 'starter call site found');
    const callPos = new vscode.Position(4, callChar + 1);

    let hoveredText = '';
    await waitFor(
      'LSP hover on the add call site to describe add with int parameters',
      async () => {
        const hovers = asArray(
          await vscode.commands.executeCommand(
            'vscode.executeHoverProvider',
            starterUri,
            callPos
          )
        );
        hoveredText = hovers.map(hoverText).join('\n');
        return hoveredText.includes('add') && hoveredText.includes('int');
      },
      30000
    );
    console.log(`[lsp-smoke] hover: ${hoveredText.split('\n')[0]}`);

    let locations = [];
    await waitFor(
      'LSP definition on the add call site to reach the declaration',
      async () => {
        locations = asArray(
          await vscode.commands.executeCommand(
            'vscode.executeDefinitionProvider',
            starterUri,
            callPos
          )
        );
        return locations.length > 0;
      },
      30000
    );
    assert.equal(
      locations[0].uri.toString(),
      starterUri.toString(),
      'definition stays in the starter document'
    );
    assert.equal(
      locations[0].range.start.line,
      0,
      'definition points at the fn add declaration on line 0'
    );
    console.log('[lsp-smoke] definition reached line 0');

    const sigChar = callLineText.indexOf(',') + 2;
    const sigPos = new vscode.Position(4, sigChar);
    let signatureHelp = null;
    await waitFor(
      'LSP signature help after add(2, ',
      async () => {
        signatureHelp = await vscode.commands.executeCommand(
          'vscode.executeSignatureHelpProvider',
          starterUri,
          sigPos
        );
        return Boolean(
          signatureHelp &&
            Array.isArray(signatureHelp.signatures) &&
            signatureHelp.signatures.length > 0
        );
      },
      30000
    );
    const signature = signatureHelp.signatures[0];
    const signatureLabel =
      typeof signature.label === 'string' ? signature.label : String(signature.label);
    assert.ok(signatureLabel.includes('add'), `signature label names add: ${signatureLabel}`);
    assert.equal(signature.parameters.length, 2, 'signature help lists both parameters');
    assert.equal(
      signatureHelp.activeParameter,
      1,
      'signature help marks parameter b (index 1) active after the first argument'
    );
    console.log(`[lsp-smoke] signature help: ${signatureLabel} active=${signatureHelp.activeParameter}`);

    // --- Formatting: buffer-only edits, disk untouched, idempotent. ---
    const formatPath = path.join(spacedDir, 'format.yom');
    fs.writeFileSync(formatPath, FORMAT_SOURCE, 'utf8');
    const formatUri = vscode.Uri.file(formatPath);
    const formatDoc = await vscode.workspace.openTextDocument(formatUri);
    await vscode.window.showTextDocument(formatDoc);
    const formattingOptions = { tabSize: 4, insertSpaces: true };
    const edits = asArray(
      await vscode.commands.executeCommand(
        'vscode.executeFormatDocumentProvider',
        formatUri,
        formattingOptions
      )
    );
    assert.ok(edits.length > 0, 'formatting provider returns edits for add(2,3)');
    assert.equal(
      fs.readFileSync(formatPath, 'utf8'),
      FORMAT_SOURCE,
      'asking for formatting does not touch the file on disk'
    );
    const workspaceEdit = new vscode.WorkspaceEdit();
    for (const edit of edits) {
      workspaceEdit.replace(formatUri, edit.range, edit.newText);
    }
    assert.equal(await vscode.workspace.applyEdit(workspaceEdit), true, 'formatting edits apply');
    assert.ok(
      formatDoc.getText().includes('add(2, 3)'),
      `formatted text uses add(2, 3): ${JSON.stringify(formatDoc.getText())}`
    );
    const formattedOnce = formatDoc.getText();
    const secondEdits = asArray(
      await vscode.commands.executeCommand(
        'vscode.executeFormatDocumentProvider',
        formatUri,
        formattingOptions
      )
    );
    if (secondEdits.length > 0) {
      const secondEdit = new vscode.WorkspaceEdit();
      for (const edit of secondEdits) {
        secondEdit.replace(formatUri, edit.range, edit.newText);
      }
      assert.equal(await vscode.workspace.applyEdit(secondEdit), true, 'second formatting applies');
    }
    assert.equal(formatDoc.getText(), formattedOnce, 'formatting is idempotent');
    assert.equal(
      fs.readFileSync(formatPath, 'utf8'),
      FORMAT_SOURCE,
      'formatting never wrote the file on disk'
    );
    console.log('[lsp-smoke] formatting applied in buffer only and is idempotent');
    await formatDoc.save();

    // --- Live diagnostics on an unsaved CRLF buffer with an emoji. ---
    const crlfPath = path.join(spacedDir, 'crlf emoji.yom');
    fs.writeFileSync(crlfPath, Buffer.from(CRLF_SOURCE, 'utf8'));
    const crlfUri = vscode.Uri.file(crlfPath);
    const crlfDoc = await vscode.workspace.openTextDocument(crlfUri);
    const crlfEditor = await vscode.window.showTextDocument(crlfDoc);
    await waitFor('no live diagnostics for the valid CRLF source', () => {
      return vscode.languages.getDiagnostics(crlfUri).length === 0;
    });
    const lineEnd = crlfDoc.lineAt(1).range.end.character;
    await crlfEditor.edit((builder) => {
      builder.insert(new vscode.Position(1, lineEnd), ' @');
    });
    assert.equal(crlfDoc.isDirty, true, 'CRLF buffer is dirty after the unsaved edit');
    await waitFor('live E1001 diagnostic for the unsaved @', () => {
      return vscode.languages.getDiagnostics(crlfUri).some((d) => String(d.code) === 'E1001');
    });
    const atDiagnostic = vscode.languages.getDiagnostics(crlfUri).find((d) => String(d.code) === 'E1001');
    assert.equal(atDiagnostic.range.start.line, 1, 'live diagnostic is on line 1');
    assert.equal(atDiagnostic.range.start.character, 17, 'live diagnostic starts at UTF-16 character 17');
    assert.equal(atDiagnostic.range.end.character, 18, 'live diagnostic ends at UTF-16 character 18');
    assert.ok(
      fs.readFileSync(crlfPath).equals(Buffer.from(CRLF_SOURCE, 'utf8')),
      'live diagnostics answered without saving: disk bytes are unchanged'
    );
    console.log('[lsp-smoke] live CRLF/emoji diagnostic at line 1, characters 17-18 (unsaved)');

    // Fix without saving: the diagnostic clears from buffer text alone.
    await crlfEditor.edit((builder) => {
      builder.delete(new vscode.Range(1, lineEnd, 1, lineEnd + 2));
    });
    await waitFor('live diagnostic to clear after the unsaved fix', () => {
      return vscode.languages.getDiagnostics(crlfUri).length === 0;
    });
    assert.ok(
      fs.readFileSync(crlfPath).equals(Buffer.from(CRLF_SOURCE, 'utf8')),
      'fix was diagnosed from the buffer without saving'
    );

    // Rapid break-and-fix: no stale diagnostic survives the final text.
    const endAgain = crlfDoc.lineAt(1).range.end.character;
    await crlfEditor.edit((builder) => {
      builder.insert(new vscode.Position(1, endAgain), ' @');
    });
    await crlfEditor.edit((builder) => {
      builder.delete(new vscode.Range(1, endAgain, 1, endAgain + 2));
    });
    await sleep(1000);
    assert.deepEqual(
      vscode.languages.getDiagnostics(crlfUri),
      [],
      'no stale diagnostic survives a rapid break-and-fix'
    );
    console.log('[lsp-smoke] rapid break-and-fix left no stale diagnostic');

    // Close clears; reopening re-syncs with the server (the model
    // may be retained by VS Code, so no didOpen fires on reopen --
    // the next change must re-open the server-side document).
    await crlfDoc.save();
    await closeEditor(crlfDoc);
    assert.deepEqual(
      vscode.languages.getDiagnostics(crlfUri),
      [],
      'closing the document clears its diagnostics'
    );
    const reopenedDoc = await vscode.workspace.openTextDocument(crlfUri);
    const reopenedEditor = await vscode.window.showTextDocument(reopenedDoc);
    const reopenEnd = reopenedDoc.lineAt(1).range.end.character;
    await reopenedEditor.edit((builder) => {
      builder.insert(new vscode.Position(1, reopenEnd), ' @');
    });
    await waitFor('live diagnostic after reopen + edit (re-sync)', () => {
      return vscode.languages.getDiagnostics(crlfUri).some((d) => String(d.code) === 'E1001');
    });
    await reopenedEditor.edit((builder) => {
      builder.delete(new vscode.Range(1, reopenEnd, 1, reopenEnd + 2));
    });
    await waitFor('diagnostic to clear again after reopen + fix', () => {
      return vscode.languages.getDiagnostics(crlfUri).length === 0;
    });
    await reopenedDoc.save();
    await closeEditor(reopenedDoc);
    console.log('[lsp-smoke] close cleared diagnostics and reopen re-synced');

    const scratch = await vscode.workspace.openTextDocument({
      language: 'yom', content: 'fn main():\n',
    });
    await vscode.window.showTextDocument(scratch);
    await waitFor('live diagnostics on untitled text', () =>
      vscode.languages.getDiagnostics(scratch.uri).some((d) => String(d.code) === 'E1102'));
    for (const command of ['yom.check', 'yom.run']) {
      const result = await vscode.commands.executeCommand(command);
      assert.equal(result.cancelled, true, `${command} requires a saved file`);
    }

    // --- Project mode: trusted roots, restart, watcher. ---
    // The app imports the sibling arithmetic package by manifest
    // path. Neither folder grants anything until the client sends
    // them as trustedRoots after the folder-change restart; the
    // sibling is granted only because it is itself a workspace
    // folder. The launcher's temp profile disables workspace
    // trust prompts so this runs headless (see lsp_smoke.py);
    // without a trusted window the client must not start the
    // server at all, which this section would surface as a
    // timeout below, never a pass.
    const projectAppDir = path.join(tmpRoot, 'project workspace');
    const projectAppSrc = path.join(projectAppDir, 'src');
    const siblingDir = path.join(tmpRoot, 'arithmetic sibling \u{1f600}');
    const siblingSrc = path.join(siblingDir, 'src');
    fs.mkdirSync(projectAppSrc, { recursive: true });
    fs.mkdirSync(siblingSrc, { recursive: true });
    const libGood =
      '# caf\u00e9 \u{1f600}\r\npub fn add(a: int, b: int) -> int:\r\n    return a + b\r\n';
    const libPrivate = libGood.replace('pub fn add', 'fn add');
    const libPath = path.join(siblingSrc, 'lib.yom');
    fs.writeFileSync(
      path.join(siblingDir, 'yom.toml'),
      'schema_version = 1\n\n[package]\nname = "arithmetic"\nversion = "0.1.0"\nentry = "src/lib.yom"\n',
      'utf8'
    );
    fs.writeFileSync(libPath, Buffer.from(libGood, 'utf8'));
    fs.writeFileSync(
      path.join(projectAppDir, 'yom.toml'),
      'schema_version = 1\n\n[package]\nname = "app"\nversion = "0.1.0"\nentry = "src/main.yom"\n\n[dependencies]\narithmetic = { path = "../arithmetic sibling \u{1f600}" }\n',
      'utf8'
    );
    const projectPath = path.join(projectAppSrc, 'main.yom');
    fs.writeFileSync(
      projectPath,
      Buffer.from(
        'import arithmetic\r\n\r\nfn main():\r\n    print(arithmetic.add(2, 3))\r\n',
        'utf8'
      )
    );
    const projectAdded = await vscode.workspace.updateWorkspaceFolders(
      vscode.workspace.workspaceFolders.length,
      0,
      { uri: vscode.Uri.file(projectAppDir) },
      { uri: vscode.Uri.file(siblingDir) }
    );
    assert.equal(projectAdded, true, 'project folders were added to the test window');
    await waitFor(
      'workspace folders to contain the app and the sibling, trusted',
      () => {
        const folders = (vscode.workspace.workspaceFolders || []).map((f) =>
          f.uri.toString()
        );
        return (
          vscode.workspace.isTrusted === true &&
          folders.includes(vscode.Uri.file(projectAppDir).toString()) &&
          folders.includes(vscode.Uri.file(siblingDir).toString())
        );
      },
      20000
    );
    console.log(
      `[lsp-smoke] project folders added: ${(vscode.workspace.workspaceFolders || [])
        .map((f) => f.uri.toString())
        .join(', ')} (trustedRoots restart expected)`
    );
    const projectUri = vscode.Uri.file(projectPath);
    const projectDoc = await vscode.workspace.openTextDocument(projectUri);
    const projectEditor = await vscode.window.showTextDocument(projectDoc);
    assert.equal(projectDoc.languageId, 'yom', 'project main opens as yom');

    // Prove the restarted server owns this buffer: an unsaved
    // syntax break in the importer publishes and clears live.
    const mainLineEnd = projectDoc.lineAt(3).range.end.character;
    await projectEditor.edit((builder) => {
      builder.insert(new vscode.Position(3, mainLineEnd), ' @');
    });
    await waitFor('project importer live E1001 diagnostic after restart', () => {
      return vscode.languages.getDiagnostics(projectUri).some((d) => String(d.code) === 'E1001');
    }, 30000);
    await projectEditor.edit((builder) => {
      builder.delete(new vscode.Range(3, mainLineEnd, 3, mainLineEnd + 2));
    });
    await waitFor('project importer clean again after unsaved fix', () => {
      return vscode.languages.getDiagnostics(projectUri).length === 0;
    }, 30000);
    console.log('[lsp-smoke] importer buffer diagnostics live after trusted-roots restart');

    const projectDiagSummary = () =>
      vscode.languages
        .getDiagnostics(projectUri)
        .map((d) => `${String(d.code)}@${d.range.start.line}:${d.range.start.character}`)
        .join(', ');

    // Dependency overlay: removing `pub` from the exporter in an
    // unsaved buffer only must surface a diagnostic on the
    // importer (the generation bump from the exporter's didChange
    // invalidates everything computed before it), and restoring
    // `pub` in the buffer must clear it again without any save.
    const libUri = vscode.Uri.file(libPath);
    const libDoc = await vscode.workspace.openTextDocument(libUri);
    const libEditor = await vscode.window.showTextDocument(libDoc);
    assert.equal(libDoc.languageId, 'yom', 'sibling lib opens as yom');
    // Line 0 is the UTF-8 comment line, line 1 the declaration.
    assert.ok(libDoc.lineAt(1).text.startsWith('pub fn add'), 'lib exports add as pub');
    await libEditor.edit((builder) => {
      builder.delete(new vscode.Range(1, 0, 1, 4));
    });
    assert.equal(libDoc.isDirty, true, 'exporter change is buffer-only (dependency overlay)');
    await waitFor('importer diagnostic after unsaved dependency overlay change', () => {
      return vscode.languages.getDiagnostics(projectUri).length > 0;
    }, 30000);
    console.log(
      `[lsp-smoke] importer diagnostics from dependency overlay: ${projectDiagSummary()}`
    );
    await libEditor.edit((builder) => {
      builder.insert(new vscode.Position(1, 0), 'pub ');
    });
    await waitFor('importer diagnostics clear after dependency overlay restored', () => {
      return vscode.languages.getDiagnostics(projectUri).length === 0;
    }, 30000);
    // The overlay edits left the buffer dirty even though the text
    // is restored, and closing a dirty editor can raise a save
    // prompt in this headless host. Save the restored text (the
    // same declaration that was on disk) so the close is clean;
    // the watcher section below overwrites the file explicitly.
    await libDoc.save();
    await closeEditor(libDoc);
    assert.ok(
      fs.readFileSync(libPath, 'utf8').includes('pub fn add'),
      'restored exporter declaration is on disk before the watcher section'
    );
    console.log('[lsp-smoke] dependency overlay reflected in importer and cleared');

    // Closed-dependency disk change: with the exporter not open,
    // only the file watcher (workspace/didChangeWatchedFiles) can
    // tell the server. Breaking the export on disk must surface
    // the importer diagnostic; restoring the file must clear it.
    fs.writeFileSync(libPath, Buffer.from(libPrivate, 'utf8'));
    await waitFor('importer diagnostic after closed dependency disk change (watcher)', () => {
      return vscode.languages.getDiagnostics(projectUri).length > 0;
    }, 30000);
    console.log(
      `[lsp-smoke] importer diagnostics from closed dependency disk change: ${projectDiagSummary()}`
    );
    fs.writeFileSync(libPath, Buffer.from(libGood, 'utf8'));
    await waitFor('importer diagnostics clear after closed dependency disk restore', () => {
      return vscode.languages.getDiagnostics(projectUri).length === 0;
    }, 30000);
    console.log('[lsp-smoke] watched-files dependency change reflected in importer and cleared');

    if (markerPath) {
      fs.mkdirSync(path.dirname(markerPath), { recursive: true });
      fs.writeFileSync(
        markerPath,
        [
          'YOM_LSP_SMOKE_PASSED',
          `cli=${cli}`,
          'features=completion,hover,definition,signatureHelp,formatting,liveDiagnostics,crlfEmoji,closeClearsDiagnostics,reopenResyncs,trustedRootsRestart,dependencyOverlay,watchedFiles',
          `completedAt=${new Date().toISOString()}`,
          '',
        ].join('\n'),
        'utf8'
      );
    }
    console.log('[lsp-smoke] all LSP host assertions passed');
  } finally {
    try {
      await config.update('cliPath', originalCliValue, vscode.ConfigurationTarget.Global);
    } catch (ignored) {
      // Restoring the test setting must not mask the real result.
    }
    try {
      await config.update('lsp.enabled', originalLspValue, vscode.ConfigurationTarget.Global);
    } catch (ignored) {
      // Same as above.
    }
    // Editors are left as they are (all fixture documents were
    // saved above, so none of them can raise a save prompt); the
    // test host exits when run() settles.
    if (!markerPath) fs.rmSync(tmpRoot, { recursive: true, force: true, maxRetries: 5 });
  }
}

module.exports = {
  run,
};
