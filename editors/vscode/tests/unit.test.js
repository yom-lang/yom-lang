'use strict';

// Unit tests for the dependency-free helpers in src/lib.js plus
// cross-file consistency checks for the extension manifest.
//
// Run on the remote builder (Node.js 20+ required; no editor host):
//   rbuild node --test editors/vscode/tests/unit.test.js
//
// These tests do not prove editor highlighting or CLI behaviour. The
// CLI argv shapes here are checked against the stable schema-1
// interface; running the real compiler is tests/cli_smoke.py.

const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { test } = require('node:test');

const lib = require('../src/lib');

const EXT_ROOT = path.join(__dirname, '..');

// The exact Unicode fixture from the P3.24 task: LF source whose "@"
// is at UTF-8 bytes [31, 32) and editor line 1, UTF-16 units [17, 18).
const LF_BAD = 'fn main():\n    print("\u00e9\u{1f600}") @\n';
const SOURCE = '/tmp/yom editor smoke/bad.yom';

function readJson(rel) {
  return JSON.parse(fs.readFileSync(path.join(EXT_ROOT, rel), 'utf8'));
}

test('task Unicode fixture: byte [31,32) is line 1 UTF-16 [17,18)', () => {
  const atByte = Buffer.byteLength(LF_BAD.slice(0, LF_BAD.indexOf('@')), 'utf8');
  assert.equal(atByte, 31);
  assert.deepEqual(lib.rangeFromSpan(LF_BAD, 31, 32), {
    start: { line: 1, character: 17 },
    end: { line: 1, character: 18 },
  });
  assert.deepEqual(lib.byteOffsetToPosition(LF_BAD, 31), { line: 1, character: 17 });
  assert.deepEqual(lib.byteOffsetToPosition(LF_BAD, 32), { line: 1, character: 18 });
});

test('CRLF source maps to the same line and UTF-16 characters', () => {
  const crlfBad = LF_BAD.replace(/\n/g, '\r\n');
  const atByte = Buffer.byteLength(crlfBad.slice(0, crlfBad.indexOf('@')), 'utf8');
  // One extra CR byte (the CRLF ending the first line) precedes the "@".
  assert.equal(atByte, 32);
  assert.deepEqual(lib.rangeFromSpan(crlfBad, atByte, atByte + 1), {
    start: { line: 1, character: 17 },
    end: { line: 1, character: 18 },
  });
});

test('byte offsets at start, inside multi-byte characters, and at EOF', () => {
  assert.deepEqual(lib.byteOffsetToPosition(LF_BAD, 0), { line: 0, character: 0 });
  // Byte 22 is the first byte of é (line 1, UTF-16 character 11);
  // byte 24 starts the emoji (UTF-16 character 12, two units wide).
  assert.deepEqual(lib.byteOffsetToPosition(LF_BAD, 22), { line: 1, character: 11 });
  assert.deepEqual(lib.byteOffsetToPosition(LF_BAD, 24), { line: 1, character: 12 });
  // Offsets strictly inside a multi-byte character clamp to its start.
  assert.deepEqual(lib.byteOffsetToPosition(LF_BAD, 23), { line: 1, character: 11 });
  assert.deepEqual(lib.byteOffsetToPosition(LF_BAD, 26), { line: 1, character: 12 });
  // End of file after the trailing newline is the next line, column 0.
  const total = Buffer.byteLength(LF_BAD, 'utf8');
  assert.deepEqual(lib.byteOffsetToPosition(LF_BAD, total), { line: 2, character: 0 });
  assert.deepEqual(lib.byteOffsetToPosition(LF_BAD, total + 50), {
    line: 2,
    character: 0,
  });
});

test('combining characters and tabs count as UTF-16 units', () => {
  const combined = 'e\u0301x\n';
  // e = 1 byte, U+0301 = 2 bytes, x starts at byte 3 / UTF-16 unit 2.
  assert.deepEqual(lib.byteOffsetToPosition(combined, 3), { line: 0, character: 2 });
  assert.deepEqual(lib.byteOffsetToPosition(combined, 2), { line: 0, character: 1 });
  assert.deepEqual(lib.byteOffsetToPosition('a\tb', 2), { line: 0, character: 2 });
});

test('empty spans widen by one character except at end of file', () => {
  assert.deepEqual(lib.rangeFromSpan('ab', 1, 1), {
    start: { line: 0, character: 1 },
    end: { line: 0, character: 2 },
  });
  assert.deepEqual(lib.rangeFromSpan('ab', 2, 2), {
    start: { line: 0, character: 2 },
    end: { line: 0, character: 2 },
  });
  assert.deepEqual(lib.rangeFromSpan('ab\n', 2, 2), {
    start: { line: 0, character: 2 },
    end: { line: 0, character: 2 },
  });
});

test('parseCheckJson accepts empty and populated schema-1 envelopes', () => {
  assert.deepEqual(lib.parseCheckJson('{"schema_version":1,"diagnostics":[]}\n'), []);
  const parsed = lib.parseCheckJson(
    JSON.stringify({
      schema_version: 1,
      diagnostics: [
        {
          code: 'E1001',
          severity: 'error',
          message: 'unexpected character',
          span: { file: SOURCE, start: 31, end: 32 },
          related: [],
          fixes: [],
        },
      ],
    })
  );
  assert.equal(parsed.length, 1);
  assert.equal(parsed[0].code, 'E1001');
  assert.deepEqual(parsed[0].related, []);
  assert.deepEqual(parsed[0].fixes, []);
});

test('parseCheckJson defaults missing related and fixes to empty arrays', () => {
  const parsed = lib.parseCheckJson(
    '{"schema_version":1,"diagnostics":[{"code":"E2001","severity":"warning","message":"m","span":null}]}'
  );
  assert.deepEqual(parsed[0].related, []);
  assert.deepEqual(parsed[0].fixes, []);
  assert.equal(parsed[0].span, null);
});

test('parseCheckJson rejects malformed and unsupported payloads', () => {
  assert.throws(() => lib.parseCheckJson('not json'), /not valid JSON/);
  assert.throws(() => lib.parseCheckJson(''), /not valid JSON/);
  assert.throws(
    () => lib.parseCheckJson('{"schema_version":2,"diagnostics":[]}'),
    /unsupported schema_version 2/
  );
  assert.throws(() => lib.parseCheckJson('{"diagnostics":[]}'), /unsupported schema_version/);
  assert.throws(
    () => lib.parseCheckJson('{"schema_version":1}'),
    /diagnostics must be an array/
  );
  assert.throws(
    () =>
      lib.parseCheckJson(
        '{"schema_version":1,"diagnostics":[{"code":"E1","severity":"fatal","message":"m","span":null}]}'
      ),
    /severity/
  );
  assert.throws(
    () =>
      lib.parseCheckJson(
        '{"schema_version":1,"diagnostics":[{"severity":"error","message":"m","span":null}]}'
      ),
    /\.code must be/
  );
  assert.throws(
    () =>
      lib.parseCheckJson(
        '{"schema_version":1,"diagnostics":[{"code":"E1","severity":"error","message":"m","span":{"file":"f","start":5,"end":4}}]}'
      ),
    /span\.end/
  );
  assert.throws(
    () =>
      lib.parseCheckJson(
        '{"schema_version":1,"diagnostics":[{"code":"E1","severity":"error","message":"m","span":{"file":"f","start":-1,"end":4}}]}'
      ),
    /span\.start/
  );
});

test('mapDiagnostics maps spans, severity, related, and clears resolved items', () => {
  const diagnostics = [
    {
      code: 'E1001',
      severity: 'error',
      message: 'unexpected character',
      span: { file: SOURCE, start: 31, end: 32 },
      related: [
        {
          message: 'statement starts here',
          span: { file: SOURCE, start: 0, end: 2 },
        },
      ],
      fixes: [],
    },
    {
      code: 'W0001',
      severity: 'warning',
      message: 'spanless warning',
      span: null,
      related: [],
      fixes: [],
    },
  ];
  const result = lib.mapDiagnostics(LF_BAD, diagnostics, SOURCE);
  assert.equal(result.skippedCount, 0);
  assert.equal(result.diagnostics.length, 2);
  assert.deepEqual(result.diagnostics[0].range, {
    start: { line: 1, character: 17 },
    end: { line: 1, character: 18 },
  });
  assert.equal(result.diagnostics[0].severity, 'error');
  assert.deepEqual(result.diagnostics[0].related[0].range, {
    start: { line: 0, character: 0 },
    end: { line: 0, character: 2 },
  });
  // Spanless diagnostics anchor at the first character, widened to be visible.
  assert.deepEqual(result.diagnostics[1].range, {
    start: { line: 0, character: 0 },
    end: { line: 0, character: 1 },
  });
  // A subsequent clean check maps to an empty list, which the caller
  // applies to clear previously shown diagnostics.
  assert.deepEqual(lib.mapDiagnostics(LF_BAD, [], SOURCE), {
    diagnostics: [],
    skippedCount: 0,
  });
});

test('mapDiagnostics never draws diagnostics for another file in this document', () => {
  const diagnostics = [
    {
      code: 'E2001',
      severity: 'error',
      message: 'other file',
      span: { file: '/tmp/other.yom', start: 0, end: 1 },
      related: [],
      fixes: [],
    },
    {
      code: 'E2002',
      severity: 'note',
      message: 'unknown file is still shown',
      span: { file: '<unknown>', start: 0, end: 2 },
      related: [],
      fixes: [],
    },
  ];
  const result = lib.mapDiagnostics(LF_BAD, diagnostics, SOURCE);
  assert.equal(result.skippedCount, 1);
  assert.equal(result.diagnostics.length, 1);
  assert.equal(result.diagnostics[0].code, 'E2002');
  assert.equal(result.diagnostics[0].severity, 'note');
});

test('resolveCliPath honours only the user (global) setting', () => {
  const trusted = true;
  assert.deepEqual(
    lib.resolveCliPath({ globalValue: '/opt/yom/bin/yom' }, trusted),
    { ok: true, executable: '/opt/yom/bin/yom', source: 'user-setting', ignoredWorkspace: false }
  );
  // A bare command name is searched on PATH by the OS, without a shell.
  assert.deepEqual(lib.resolveCliPath({ globalValue: 'yom-nightly' }, trusted), {
    ok: true,
    executable: 'yom-nightly',
    source: 'user-setting',
    ignoredWorkspace: false,
  });
  assert.deepEqual(lib.resolveCliPath({ globalValue: '  /opt/yom  ' }, trusted), {
    ok: true,
    executable: '/opt/yom',
    source: 'user-setting',
    ignoredWorkspace: false,
  });
  // Empty or absent user setting falls back to "yom" on PATH.
  assert.deepEqual(lib.resolveCliPath({ globalValue: '' }, trusted), {
    ok: true,
    executable: 'yom',
    source: 'path-default',
    ignoredWorkspace: false,
  });
  assert.deepEqual(lib.resolveCliPath(undefined, trusted), {
    ok: true,
    executable: 'yom',
    source: 'path-default',
    ignoredWorkspace: false,
  });
});

test('resolveCliPath honours machine-scoped user settings (machineValue)', () => {
  // VS Code reports a machine-scoped setting written to user
  // settings as machineValue, with globalValue undefined.
  assert.deepEqual(
    lib.resolveCliPath({ machineValue: '/opt/yom/bin/yom' }, true),
    { ok: true, executable: '/opt/yom/bin/yom', source: 'user-setting', ignoredWorkspace: false }
  );
  // Global wins when both user scopes are set.
  const both = lib.resolveCliPath(
    { globalValue: '/opt/global/yom', machineValue: '/opt/machine/yom' },
    true
  );
  assert.equal(both.executable, '/opt/global/yom');
  // A non-string machine value is invalid, like a global one.
  assert.equal(lib.resolveCliPath({ machineValue: 42 }, true).reason, 'invalid-setting');
});

test('resolveCliPath ignores unsafe workspace settings', () => {
  // Workspace value present alongside a user value: user value wins,
  // and the ignored workspace value is reported to the caller.
  const withUser = lib.resolveCliPath(
    { globalValue: '/opt/yom/bin/yom', workspaceValue: '/tmp/evil/yom' },
    true
  );
  assert.equal(withUser.ok, true);
  assert.equal(withUser.executable, '/opt/yom/bin/yom');
  assert.equal(withUser.ignoredWorkspace, true);
  // Workspace-only value: never used, falls back to PATH default.
  const workspaceOnly = lib.resolveCliPath(
    { workspaceFolderValue: '/tmp/evil/yom' },
    true
  );
  assert.equal(workspaceOnly.ok, true);
  assert.equal(workspaceOnly.executable, 'yom');
  assert.equal(workspaceOnly.ignoredWorkspace, true);
});

test('resolveCliPath blocks untrusted workspaces and unsafe values', () => {
  const untrusted = lib.resolveCliPath({ globalValue: '/opt/yom/bin/yom' }, false);
  assert.equal(untrusted.ok, false);
  assert.equal(untrusted.reason, 'untrusted-workspace');

  for (const relative of ['tools/yom', './yom', '../yom']) {
    const result = lib.resolveCliPath({ globalValue: relative }, true, 'linux');
    assert.equal(result.ok, false, relative);
    assert.equal(result.reason, 'relative-path', relative);
  }
  // Platform-aware separators: on POSIX a backslash is an ordinary
  // filename character (a bare PATH name), on Windows it is a
  // separator and a relative path must be rejected.
  const posixBackslash = lib.resolveCliPath({ globalValue: 'tools\\yom' }, true, 'linux');
  assert.equal(posixBackslash.ok, true);
  assert.equal(posixBackslash.executable, 'tools\\yom');
  for (const relative of ['tools\\yom', '..\\yom']) {
    const result = lib.resolveCliPath({ globalValue: relative }, true, 'win32');
    assert.equal(result.ok, false, relative);
    assert.equal(result.reason, 'relative-path', relative);
  }
  assert.equal(lib.resolveCliPath({ globalValue: 42 }, true).ok, false);
  assert.equal(lib.resolveCliPath({ globalValue: '..' }, true).reason, 'invalid-setting');
  assert.equal(lib.resolveCliPath({ globalValue: 'yo\0m' }, true).reason, 'invalid-setting');
});

test('buildArgv produces separate argv arrays for the four commands', () => {
  const spaced = '/tmp/dir with spaces/hello.yom';
  assert.deepEqual(lib.buildArgv('check', spaced), ['check', '--json', spaced]);
  assert.deepEqual(lib.buildArgv('run', spaced), ['run', spaced]);
  assert.deepEqual(lib.buildArgv('test', spaced), ['test', spaced]);
  assert.deepEqual(lib.buildArgv('build', spaced, { outputPath: '/tmp/out dir/program' }), [
    'build',
    '-o',
    '/tmp/out dir/program',
    spaced,
  ]);
  // The spaced source path stays exactly one argv element: no joining
  // into a shell command line happens anywhere.
  for (const argv of [
    lib.buildArgv('check', spaced),
    lib.buildArgv('run', spaced),
    lib.buildArgv('build', spaced, { outputPath: '/tmp/out/program' }),
  ]) {
    assert.ok(argv.every((part) => typeof part === 'string'));
    assert.ok(argv.includes(spaced));
  }
  assert.throws(() => lib.buildArgv('build', spaced), /output path/);
  assert.throws(() => lib.buildArgv('frobnicate', spaced), /unknown Yom command/);
  assert.throws(() => lib.buildArgv('check', ''), /source path/);
});

test('buildOutputPath places output under target/yom-vscode, never on the source', () => {
  const out = lib.buildOutputPath('/work/src/hello.yom', '/work', 'linux');
  assert.match(path.basename(out), /^hello-[0-9a-f]{8}$/);
  assert.equal(path.dirname(out), path.join('/work', 'target', 'yom-vscode'));
  const winOut = lib.buildOutputPath('/work/src/hello.yom', '/work', 'win32');
  assert.match(path.basename(winOut), /^hello-[0-9a-f]{8}\.exe$/);
  assert.notEqual(out, '/work/src/hello.yom');
  // Same-stem sources in different directories must not collide,
  // and the output for one source path is deterministic.
  const collision = lib.buildOutputPath('/work/other/hello.yom', '/work', 'linux');
  assert.notEqual(collision, out);
  assert.equal(lib.buildOutputPath('/work/src/hello.yom', '/work', 'linux'), out);
});

test('timeoutMsFromSeconds clamps and defaults', () => {
  assert.equal(lib.timeoutMsFromSeconds(undefined), 120000);
  assert.equal(lib.timeoutMsFromSeconds('nonsense'), 120000);
  assert.equal(lib.timeoutMsFromSeconds(5), 5000);
  assert.equal(lib.timeoutMsFromSeconds(0), 1000);
  assert.equal(lib.timeoutMsFromSeconds(99999), 3600000);
});

test('RequestGate keeps only the newest check per document', () => {
  const gate = new lib.RequestGate();
  const first = gate.begin('file:///a.yom');
  const second = gate.begin('file:///a.yom');
  assert.equal(gate.isCurrent('file:///a.yom', first), false);
  assert.equal(gate.isCurrent('file:///a.yom', second), true);
  // Other documents have independent tokens.
  const other = gate.begin('file:///b.yom');
  assert.equal(gate.isCurrent('file:///b.yom', other), true);
  assert.equal(gate.isCurrent('file:///a.yom', second), true);
  // Closing a document invalidates its outstanding check, and a later
  // check for the same URI starts working again.
  gate.invalidate('file:///a.yom');
  assert.equal(gate.isCurrent('file:///a.yom', second), false);
  const third = gate.begin('file:///a.yom');
  assert.equal(gate.isCurrent('file:///a.yom', third), true);
});

test('isFileUriScheme accepts only file URIs', () => {
  assert.equal(lib.isFileUriScheme('file'), true);
  assert.equal(lib.isFileUriScheme('untitled'), false);
  assert.equal(lib.isFileUriScheme('vscode-vfs'), false);
});

test('package.json contributes the yom language, grammar, snippets, and four commands', () => {
  const pkg = readJson('package.json');
  assert.equal(pkg.main, './src/extension.js');
  assert.ok(fs.existsSync(path.join(EXT_ROOT, pkg.main)));
  assert.ok(pkg.engines && pkg.engines.vscode);
  assert.equal(pkg.dependencies, undefined);
  assert.equal(pkg.devDependencies, undefined);

  assert.equal(pkg.contributes.languages.length, 1);
  assert.equal(pkg.contributes.languages[0].id, 'yom');
  assert.deepEqual(pkg.contributes.languages[0].extensions, ['.yom']);

  assert.equal(pkg.contributes.grammars.length, 1);
  assert.equal(pkg.contributes.grammars[0].scopeName, 'source.yom');
  assert.ok(fs.existsSync(path.join(EXT_ROOT, pkg.contributes.grammars[0].path)));

  assert.equal(pkg.contributes.snippets.length, 1);
  assert.ok(fs.existsSync(path.join(EXT_ROOT, pkg.contributes.snippets[0].path)));

  const commandIds = pkg.contributes.commands.map((c) => c.command).sort();
  assert.deepEqual(commandIds, ['yom.build', 'yom.check', 'yom.run', 'yom.test']);

  const props = pkg.contributes.configuration.properties;
  assert.equal(props['yom.cliPath'].type, 'string');
  assert.equal(props['yom.cliPath'].scope, 'machine');
  assert.equal(props['yom.checkOnSave'].type, 'boolean');
  assert.equal(props['yom.checkOnSave'].default, true);

  assert.ok(pkg.activationEvents.includes('onLanguage:yom'));

  // Restricted Mode is explicitly supported for language features,
  // with the CLI refused while untrusted (enforced in extension.js
  // via resolveCliPath's isTrusted gate on every command/save).
  const trust = pkg.capabilities && pkg.capabilities.untrustedWorkspaces;
  assert.ok(trust, 'capabilities.untrustedWorkspaces is declared');
  assert.equal(trust.supported, true);
  assert.ok(trust.description.includes('Restricted Mode'));
  assert.ok(trust.description.includes('disabled'));
});

test('extension.js registers every contributed command and never uses a shell', () => {
  const source = fs.readFileSync(path.join(EXT_ROOT, 'src/extension.js'), 'utf8');
  for (const id of ['yom.check', 'yom.run', 'yom.build', 'yom.test']) {
    assert.ok(source.includes(`registerCommand('${id}'`), id);
  }
  assert.ok(source.includes('onDidSaveTextDocument'));
  assert.ok(source.includes('onDidCloseTextDocument'));
  assert.ok(source.includes('onDidCloseTabs'));
  assert.ok(source.includes('vscode.workspace.isTrusted'));
  assert.ok(source.includes(".inspect('cliPath')"));
  assert.ok(source.includes('shell: false'));
  assert.ok(!/shell:\s*true/.test(source));
  assert.ok(!/\bexec\s*\(/.test(source));
  assert.ok(!/execSync|spawnSync/.test(source));
  // Hardening from review 1: stdin ignored, streamed UTF-8 via
  // StringDecoder, POSIX process-group spawn/kill for timeouts and
  // deactivation, precise settings reveal, and the dirty-document
  // auto-check guard used by both save and trust-grant paths.
  assert.ok(source.includes("stdio: ['ignore', 'pipe', 'pipe']"));
  assert.ok(source.includes('StringDecoder'));
  assert.ok(source.includes('killProcessTree'));
  assert.ok(source.includes('detached: process.platform'));
  assert.ok(source.includes('workbench.action.openSettingsJson'));
  assert.ok(source.includes('revealSetting'));
  assert.ok(source.split('canAutoCheckDocument').length >= 3, 'save and trust-grant both guard');
  assert.ok(source.includes('isCheckResultCurrent'));
});

test('canAutoCheckDocument refuses dirty, non-file, non-Yom, and opted-out documents', () => {
  const clean = { languageId: 'yom', uri: { scheme: 'file' }, isDirty: false };
  assert.equal(lib.canAutoCheckDocument(clean, { checkOnSave: true }), true);
  assert.equal(lib.canAutoCheckDocument({ ...clean, isDirty: true }, { checkOnSave: true }), false);
  assert.equal(
    lib.canAutoCheckDocument(
      { languageId: 'yom', uri: { scheme: 'untitled' }, isDirty: false },
      { checkOnSave: true }
    ),
    false
  );
  assert.equal(
    lib.canAutoCheckDocument(
      { languageId: 'python', uri: { scheme: 'file' }, isDirty: false },
      { checkOnSave: true }
    ),
    false
  );
  assert.equal(lib.canAutoCheckDocument(clean, { checkOnSave: false }), false);
  // Plain shape used by unit-style callers.
  assert.equal(
    lib.canAutoCheckDocument({ languageId: 'yom', scheme: 'file', isDirty: false }, {}),
    true
  );
});

test('isCheckResultCurrent requires newest token, same version, and a clean buffer', () => {
  const base = { tokenCurrent: true, capturedVersion: 3, currentVersion: 3, documentIsDirty: false };
  assert.equal(lib.isCheckResultCurrent(base), true);
  assert.equal(lib.isCheckResultCurrent({ ...base, tokenCurrent: false }), false);
  assert.equal(lib.isCheckResultCurrent({ ...base, currentVersion: 4 }), false);
  assert.equal(lib.isCheckResultCurrent({ ...base, documentIsDirty: true }), false);
  assert.equal(lib.isCheckResultCurrent({ ...base, currentVersion: undefined }), false);
  assert.equal(lib.isCheckResultCurrent(null), false);
});

test('indentation regexes match block headers and reject non-headers', () => {
  const config = readJson('language-configuration.json');
  const increase = new RegExp(config.indentationRules.increaseIndentPattern);
  const decrease = new RegExp(config.indentationRules.decreaseIndentPattern);
  const headers = [
    'fn main():',
    'pub fn describe(account: Account) -> string:',
    '    fn deposit(mut self, amount: int):',
    '    pub fn getter(self):',
    'struct Account:',
    'pub struct Point:',
    'test "addition":',
    'test "a#b":',
    'if score >= 90:',
    '    else if score >= 70:',
    'else:',
    'while count < 3:',
    'fn main(): # trailing comment',
    '    else if x: # trailing comment',
  ];
  for (const line of headers) {
    assert.ok(increase.test(line), `increase: ${JSON.stringify(line)}`);
  }
  const nonHeaders = [
    'let x = 1',
    'let x: int = 1',
    'return a + b',
    'print("hi")',
    '    balance: int = 100',
    'if x: print(1)',
    'else if x',
    'fn main()',
    'requires x > 0',
    '',
    '# fn fake():',
  ];
  for (const line of nonHeaders) {
    assert.ok(!increase.test(line), `no increase: ${JSON.stringify(line)}`);
  }
  for (const line of ['else:', '    else if x:', 'else: # comment']) {
    assert.ok(decrease.test(line), `decrease: ${JSON.stringify(line)}`);
  }
  for (const line of ['fn main():', 'if x:', 'while x:', 'let elsex = 1']) {
    assert.ok(!decrease.test(line), `no decrease: ${JSON.stringify(line)}`);
  }
});

test('save handling runs check only, never run/build/test', () => {
  const source = fs.readFileSync(path.join(EXT_ROOT, 'src/extension.js'), 'utf8');
  const start = source.indexOf('onDidSaveTextDocument');
  const end = source.indexOf('onDidCloseTextDocument');
  assert.ok(start >= 0 && end > start);
  const saveBlock = source.slice(start, end);
  assert.ok(saveBlock.includes("runCheck(document, 'save')"));
  assert.ok(!saveBlock.includes('runExplicit'));
  assert.ok(!saveBlock.includes("buildArgv('run'"));
  assert.ok(!saveBlock.includes("buildArgv('build'"));
  assert.ok(!saveBlock.includes("buildArgv('test'"));
});

test('grammar covers supported syntax including else if, len, and to_string', () => {
  const grammar = readJson('syntaxes/yom.tmLanguage.json');
  assert.equal(grammar.scopeName, 'source.yom');
  const allPatterns = JSON.stringify(grammar.patterns);
  for (const needle of [
    'if|else|while',
    'requires|ensures|invariant',
    'fn|let|var|struct|test|import',
    'len|to_string',
    'string|void',
    '#.*',
  ]) {
    assert.ok(allPatterns.includes(needle), needle);
  }
  const config = readJson('language-configuration.json');
  assert.equal(config.comments.lineComment, '#');
  assert.ok(
    config.indentationRules.increaseIndentPattern.includes('else'),
    'indentation increases after else if and friends'
  );
  assert.ok(config.indentationRules.increaseIndentPattern.includes('fn'));
});

test('snippets cover functions, branches, and ADR-011 operations', () => {
  const snippets = readJson('snippets/yom.json');
  const flattened = JSON.stringify(snippets);
  for (const needle of ['else if', 'len(', 'to_string(', 'fn main']) {
    assert.ok(flattened.includes(needle), needle);
  }
  for (const snippet of Object.values(snippets)) {
    assert.ok(snippet.prefix, 'snippet prefix');
    assert.ok(snippet.body, 'snippet body');
  }
});

const CORE_EXAMPLES = [
  'bank_account.yom',
  'calculator.yom',
  'inventory_tracker.yom',
  'loan_repayment.yom',
  'shopping_cart.yom',
  'sorting_searching.yom',
  'student_grades.yom',
];

test('the seven Core examples exist, use spaces, and are covered read-only by the editor runner', () => {
  const examplesDir = path.join(__dirname, '..', '..', '..', 'examples', 'core');
  const discovered = fs
    .readdirSync(examplesDir)
    .filter((entry) => entry.endsWith('.yom'))
    .sort();
  assert.deepEqual(
    discovered,
    [...CORE_EXAMPLES].sort(),
    'examples/core contains exactly the seven Core programs'
  );
  for (const name of CORE_EXAMPLES) {
    const text = fs.readFileSync(path.join(examplesDir, name), 'utf8');
    assert.ok(text.length > 0, `${name} is non-empty`);
    assert.ok(!text.includes('\t'), `${name} uses spaces, not tabs`);
  }

  // The in-host runner must open/show each example without editing
  // or saving it, and verify the bytes on disk are unchanged.
  const runner = fs.readFileSync(path.join(__dirname, 'editor_test_runner.js'), 'utf8');
  for (const name of CORE_EXAMPLES) {
    assert.ok(runner.includes(name), `editor runner covers ${name}`);
  }
  for (const needle of [
    'YOM_EDITOR_SMOKE_EXAMPLES_DIR',
    "packageJSON.name==='yom'",
    'closeActiveEditor',
    'unchanged on disk after read-only open/show/close',
  ]) {
    assert.ok(runner.includes(needle), needle);
  }
  // Dirty scratch documents must never be closed via
  // closeAllEditors: in a headless host that can raise a save
  // prompt and hang the run.
  assert.ok(!runner.includes('workbench.action.closeAllEditors'));
});

test('editor runner inserts real contributed snippets via the VS Code snippet provider', () => {
  const runner = fs.readFileSync(path.join(__dirname, 'editor_test_runner.js'), 'utf8');
  for (const needle of [
    'vscode.executeCompletionItemProvider',
    'CompletionItemKind.Snippet',
    'insertSnippet',
    // The three ADR-011-era insertions prepared for real-host runs.
    "'else if ${1:condition}:'",
    "'len(${0:values})'",
    "'to_string(${0:number})'",
    // The token-scope gap is documented, not papered over.
    'TextMate token-scope evidence gap',
    'executeDocumentSemanticTokensProvider',
  ]) {
    assert.ok(runner.includes(needle), needle);
  }
});

test('editor_smoke.sh defaults to an absolute CLI path resolved from the repo root', () => {
  const script = fs.readFileSync(path.join(__dirname, 'editor_smoke.sh'), 'utf8');
  assert.ok(script.includes('YOM_CLI_PATH="${1:-${YOM_CLI:-$REPO_ROOT/target/debug/yom}}"'));
  assert.ok(script.includes('YOM_CLI_PATH="$REPO_ROOT/$YOM_CLI_PATH"'));
  assert.ok(script.includes('export YOM_EDITOR_SMOKE_EXAMPLES_DIR="$REPO_ROOT/examples/core"'));
  assert.ok(script.includes('export YOM_EDITOR_SMOKE_MARKER='));
  // The in-host runner rejects a relative CLI path.
  const runner = fs.readFileSync(path.join(__dirname, 'editor_test_runner.js'), 'utf8');
  assert.ok(runner.includes('path.isAbsolute(cli)'));
});
