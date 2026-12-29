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

test('a missing-linker E0106 diagnostic parses and maps like any schema-1 error', () => {
  const parsed = lib.parseCheckJson(
    JSON.stringify({
      schema_version: 1,
      diagnostics: [
        {
          code: 'E0106',
          severity: 'error',
          message: 'could not find the host C linker',
          span: null,
          related: [],
          fixes: [],
        },
      ],
    })
  );
  const mapped = lib.mapDiagnostics(LF_BAD, parsed, SOURCE, 'linux');
  assert.equal(mapped.diagnostics.length, 1);
  assert.equal(mapped.diagnostics[0].code, 'E0106');
  assert.deepEqual(mapped.diagnostics[0].range, {
    start: { line: 0, character: 0 },
    end: { line: 0, character: 1 },
  });
});

test('mapDiagnostics is platform-aware for drive, UNC, and POSIX backslash paths', () => {
  const diag = (file) => [
    {
      code: 'E1001',
      severity: 'error',
      message: 'unexpected character',
      span: { file, start: 31, end: 32 },
      related: [],
      fixes: [],
    },
  ];
  // Windows drive path: separator style and case differ, the folder
  // name contains a space, and the diagnostic still belongs here.
  let result = lib.mapDiagnostics(
    LF_BAD,
    diag('c:/users/test user/proj/bad.yom'),
    'C:\\Users\\Test User\\proj\\bad.yom',
    'win32'
  );
  assert.equal(result.diagnostics.length, 1);
  assert.equal(result.skippedCount, 0);
  // Windows UNC path: case-insensitive like every Windows path.
  result = lib.mapDiagnostics(
    LF_BAD,
    diag('//server/share/bad.yom'),
    '\\\\SERVER\\Share\\bad.yom',
    'win32'
  );
  assert.equal(result.diagnostics.length, 1);
  // POSIX: a backslash is a literal filename character, so the
  // one-file path "/tmp/a\b.yom" and the subdirectory path
  // "/tmp/a/b.yom" are different files.
  result = lib.mapDiagnostics(LF_BAD, diag('/tmp/a/b.yom'), '/tmp/a\\b.yom', 'linux');
  assert.equal(result.diagnostics.length, 0);
  assert.equal(result.skippedCount, 1);
  result = lib.mapDiagnostics(LF_BAD, diag('/tmp/a\\b.yom'), '/tmp/a\\b.yom', 'linux');
  assert.equal(result.diagnostics.length, 1);
  // POSIX paths are case-sensitive.
  result = lib.mapDiagnostics(LF_BAD, diag('/tmp/bad.yom'), '/tmp/BAD.yom', 'linux');
  assert.equal(result.diagnostics.length, 0);
  assert.equal(result.skippedCount, 1);
});

test('windowsFallbackCandidate builds the per-user install path only on Windows', () => {
  const local = 'C:\\Users\\Test User\\AppData\\Local';
  const expected = 'C:\\Users\\Test User\\AppData\\Local\\Programs\\Yom\\bin\\yom.exe';
  assert.equal(lib.windowsFallbackCandidate({ LOCALAPPDATA: local }, 'win32'), expected);
  // A trailing separator and forward-slash spelling normalize alike.
  assert.equal(
    lib.windowsFallbackCandidate({ LOCALAPPDATA: 'C:/Users/Test User/AppData/Local/' }, 'win32'),
    expected
  );
  assert.equal(lib.windowsFallbackCandidate({}, 'win32'), null);
  assert.equal(lib.windowsFallbackCandidate({ LOCALAPPDATA: '' }, 'win32'), null);
  // A relative LOCALAPPDATA would resolve against the working
  // directory, so it is never an install source.
  assert.equal(lib.windowsFallbackCandidate({ LOCALAPPDATA: 'AppData\\Local' }, 'win32'), null);
  assert.equal(lib.windowsFallbackCandidate({ LOCALAPPDATA: local }, 'linux'), null);
  assert.equal(lib.windowsFallbackCandidate({ LOCALAPPDATA: local }, 'darwin'), null);
});

test('findOnWindowsPath searches absolute PATH entries only, never the working directory', () => {
  const existsFrom = (list) => {
    const present = new Set(list);
    return (candidate) => present.has(candidate);
  };
  const pathext = '.com;.exe;.bat;.cmd';
  // Refreshed PATH: the install on PATH is found, spaces intact.
  assert.equal(
    lib.findOnWindowsPath(
      'C:\\Windows;C:\\Program Files\\Yom\\bin',
      'yom',
      pathext,
      existsFrom(['C:\\Program Files\\Yom\\bin\\yom.exe'])
    ),
    'C:\\Program Files\\Yom\\bin\\yom.exe'
  );
  // Stale PATH: a yom.exe in the working/project directory is not a
  // PATH hit, and a relative PATH entry is skipped even if a file
  // would exist relative to the working directory.
  assert.equal(
    lib.findOnWindowsPath(
      'relative\\bin;C:\\Windows',
      'yom',
      pathext,
      existsFrom(['relative\\bin\\yom.exe', 'C:\\proj\\yom.exe'])
    ),
    null
  );
  // Empty entries are skipped; later absolute entries still match.
  assert.equal(
    lib.findOnWindowsPath(
      ';;C:\\Tools;',
      'yom',
      pathext,
      existsFrom(['C:\\Tools\\yom.exe'])
    ),
    'C:\\Tools\\yom.exe'
  );
  // A .cmd-only shim is not a candidate: it cannot be spawned
  // without a shell, and this extension never uses one.
  assert.equal(
    lib.findOnWindowsPath('C:\\Tools', 'yom', pathext, existsFrom(['C:\\Tools\\yom.cmd'])),
    null
  );
  // A name that already carries .exe finds the exact file.
  assert.equal(
    lib.findOnWindowsPath(
      'C:\\Tools',
      'yom.exe',
      pathext,
      existsFrom(['C:\\Tools\\yom.exe'])
    ),
    'C:\\Tools\\yom.exe'
  );
});

test('prepareExecutablePath orders user setting, PATH, then per-user fallback on Windows', () => {
  const existsFrom = (list) => {
    const present = new Set(list);
    return (candidate) => present.has(candidate);
  };
  const localAppData = 'C:\\Users\\Test User\\AppData\\Local';
  const fallback = 'C:\\Users\\Test User\\AppData\\Local\\Programs\\Yom\\bin\\yom.exe';
  const staleEnv = {
    LOCALAPPDATA: localAppData,
    PATH: 'C:\\Windows;D:\\old tools',
    PATHEXT: '.com;.exe;.bat;.cmd',
  };
  const fallbackOnly = existsFrom([fallback]);

  // Stale PATH (desktop editor launched before install): the
  // per-user install is used for the no-override default.
  let prepared = lib.prepareExecutablePath(
    { executable: 'yom', source: 'path-default' },
    { platform: 'win32', env: staleEnv, exists: fallbackOnly }
  );
  assert.equal(prepared.executable, fallback);
  assert.equal(prepared.usedFallback, true);
  assert.equal(prepared.spawnErrorCode, null);

  // Refreshed PATH wins over the fallback when both exist.
  prepared = lib.prepareExecutablePath(
    { executable: 'yom', source: 'path-default' },
    {
      platform: 'win32',
      env: { ...staleEnv, PATH: 'C:\\Windows;E:\\Yom\\bin' },
      exists: existsFrom(['E:\\Yom\\bin\\yom.exe', fallback]),
    }
  );
  assert.equal(prepared.executable, 'E:\\Yom\\bin\\yom.exe');
  assert.equal(prepared.usedFallback, false);

  // Neither PATH nor fallback: report ENOENT for the bare name
  // (the caller must not spawn it and risk a working-directory
  // lookup), with guidance naming the per-user install path.
  prepared = lib.prepareExecutablePath(
    { executable: 'yom', source: 'path-default' },
    { platform: 'win32', env: staleEnv, exists: existsFrom([]) }
  );
  assert.equal(prepared.executable, 'yom');
  assert.equal(prepared.spawnErrorCode, 'ENOENT');
  assert.equal(prepared.usedFallback, false);
  assert.ok(prepared.missingHint.includes(fallback), prepared.missingHint);

  // Without LOCALAPPDATA the hint still names the install layout.
  prepared = lib.prepareExecutablePath(
    { executable: 'yom', source: 'path-default' },
    { platform: 'win32', env: { PATH: 'C:\\Windows' }, exists: existsFrom([]) }
  );
  assert.equal(prepared.spawnErrorCode, 'ENOENT');
  assert.ok(prepared.missingHint.includes('LOCALAPPDATA'), prepared.missingHint);

  // An explicit absolute user override is used unchanged and is
  // never silently replaced by PATH or the fallback.
  prepared = lib.prepareExecutablePath(
    { executable: 'C:\\tools\\yom-nightly.exe', source: 'user-setting' },
    { platform: 'win32', env: staleEnv, exists: fallbackOnly }
  );
  assert.equal(prepared.executable, 'C:\\tools\\yom-nightly.exe');
  assert.equal(prepared.spawnErrorCode, null);
  assert.equal(prepared.usedFallback, false);

  // An explicit bare user name resolves through PATH only: a miss
  // is ENOENT for that name, never the fallback executable.
  prepared = lib.prepareExecutablePath(
    { executable: 'yom-nightly', source: 'user-setting' },
    { platform: 'win32', env: staleEnv, exists: fallbackOnly }
  );
  assert.equal(prepared.executable, 'yom-nightly');
  assert.equal(prepared.spawnErrorCode, 'ENOENT');
  assert.equal(prepared.usedFallback, false);
  assert.equal(prepared.missingHint, '');

  prepared = lib.prepareExecutablePath(
    { executable: 'yom-nightly', source: 'user-setting' },
    {
      platform: 'win32',
      env: { ...staleEnv, PATH: 'C:\\Tools' },
      exists: existsFrom(['C:\\Tools\\yom-nightly.exe']),
    }
  );
  assert.equal(prepared.executable, 'C:\\Tools\\yom-nightly.exe');

  // POSIX keeps the plain PATH-spawn behaviour: no fallback, no
  // synthesized ENOENT, the bare name is handed to spawn.
  prepared = lib.prepareExecutablePath(
    { executable: 'yom', source: 'path-default' },
    { platform: 'linux', env: {}, exists: fallbackOnly }
  );
  assert.equal(prepared.executable, 'yom');
  assert.equal(prepared.spawnErrorCode, null);
  assert.equal(prepared.usedFallback, false);
});

test('absolute Windows overrides validate against Windows rules on any host', () => {
  const drive = lib.resolveCliPath({ globalValue: 'C:\\tools\\yom.exe' }, true, 'win32');
  assert.equal(drive.ok, true);
  assert.equal(drive.executable, 'C:\\tools\\yom.exe');
  assert.equal(drive.source, 'user-setting');
  const unc = lib.resolveCliPath(
    { globalValue: '\\\\server\\share\\yom.exe' },
    true,
    'win32'
  );
  assert.equal(unc.ok, true);
  assert.equal(unc.executable, '\\\\server\\share\\yom.exe');
});

test('invalid user overrides are reported with their value and never replaced', () => {
  const relative = lib.resolveCliPath({ globalValue: 'tools/yom' }, true, 'linux');
  assert.equal(relative.ok, false);
  assert.equal(relative.reason, 'relative-path');
  assert.ok(relative.message.includes('tools/yom'), relative.message);
  const nonString = lib.resolveCliPath({ globalValue: 42 }, true, 'linux');
  assert.equal(nonString.ok, false);
  assert.ok(nonString.message.includes('42'), nonString.message);
  assert.equal(lib.missingCliHint('win32', 'user-setting', 'C:\\x\\yom.exe'), '');
  assert.equal(lib.missingCliHint('linux', 'path-default', 'C:\\x\\yom.exe'), '');
});

test('all four commands share the trust-before-save and save-outcome gates', () => {
  for (const kind of ['check', 'run', 'build', 'test']) {
    // Denied trust or an invalid override blocks before any save.
    assert.equal(
      lib.preSaveBlocker({ isTrusted: false, resolutionOk: true }),
      'untrusted-workspace',
      kind
    );
    assert.equal(
      lib.preSaveBlocker({ isTrusted: true, resolutionOk: false }),
      'invalid-cli-path',
      kind
    );
    assert.equal(lib.preSaveBlocker({ isTrusted: true, resolutionOk: true }), null, kind);
    // A cancelled/failed save (save() resolved false) aborts.
    assert.equal(
      lib.postSaveBlocker({ wasDirty: true, saveSucceeded: false, isDirtyAfterSave: true }),
      'save-failed-or-cancelled',
      kind
    );
    // A save that reports success but leaves the buffer dirty
    // (edited during the save) also aborts: disk bytes are stale.
    assert.equal(
      lib.postSaveBlocker({ wasDirty: true, saveSucceeded: true, isDirtyAfterSave: true }),
      'still-dirty',
      kind
    );
    assert.equal(
      lib.postSaveBlocker({ wasDirty: false, saveSucceeded: true, isDirtyAfterSave: true }),
      'still-dirty',
      kind
    );
    // Clean before and after: the command may launch.
    assert.equal(
      lib.postSaveBlocker({ wasDirty: true, saveSucceeded: true, isDirtyAfterSave: false }),
      null,
      kind
    );
    assert.equal(
      lib.postSaveBlocker({ wasDirty: false, saveSucceeded: true, isDirtyAfterSave: false }),
      null,
      kind
    );
  }
});

test('closing one split view preserves diagnostics; closing the last view forgets them', () => {
  const key = 'file:///tmp/bad.yom';
  // The same document is still visible/open in another split view.
  assert.equal(lib.shouldForgetDocumentOnTabClose(key, [key, 'file:///tmp/other.yom']), false);
  assert.equal(lib.shouldForgetDocumentOnTabClose(key, ['file:///tmp/other.yom']), true);
  assert.equal(lib.shouldForgetDocumentOnTabClose(key, []), true);
  assert.equal(lib.shouldForgetDocumentOnTabClose(key, undefined), true);
  assert.equal(lib.shouldForgetDocumentOnTabClose('', []), false);
});

test('separate stream decoders preserve split multi-byte scalars across interleaved streams', () => {
  const decoders = lib.createStreamDecoders();
  const stdoutText = '\u00e9\u{1f600}\u00e9';
  const stderrText = 'ERR\u00e9\u{1f600}!';
  const outBytes = Buffer.from(stdoutText, 'utf8'); // 2 + 4 + 2 bytes
  const errBytes = Buffer.from(stderrText, 'utf8'); // 3 + 2 + 4 + 1 bytes
  let stdout = '';
  let stderr = '';
  // Split inside the first é on stdout, then interleave stderr
  // split inside its own é: a shared decoder would corrupt both.
  stdout += decoders.writeStdout(outBytes.subarray(0, 1));
  assert.equal(stdout, '');
  stderr += decoders.writeStderr(errBytes.subarray(0, 4));
  assert.equal(stderr, 'ERR');
  stdout += decoders.writeStdout(outBytes.subarray(1, 4));
  assert.equal(stdout, '\u00e9');
  stderr += decoders.writeStderr(errBytes.subarray(4, 7));
  assert.equal(stderr, 'ERR\u00e9');
  stdout += decoders.writeStdout(outBytes.subarray(4));
  stderr += decoders.writeStderr(errBytes.subarray(7));
  stdout += decoders.endStdout();
  stderr += decoders.endStderr();
  assert.equal(stdout, stdoutText);
  assert.equal(stderr, stderrText);
  // An incomplete trailing sequence flushes as U+FFFD at end.
  const lone = lib.createStreamDecoders();
  assert.equal(lone.writeStdout(Buffer.from([0xc3])), '');
  assert.equal(lone.endStdout(), '\uFFFD');
});

test('registered commands never spawn after denied trust or an unsuccessful save', async () => {
  const handlers = new Map();
  let saves = 0;
  let launches = 0;
  const document = {
    languageId: 'yom', isDirty: true,
    uri: { scheme: 'file', fsPath: SOURCE, toString: () => SOURCE },
  };
  const vscode = {
    StatusBarAlignment: { Left: 1 },
    languages: { createDiagnosticCollection: () => ({}) },
    commands: { registerCommand: (id, handler) => handlers.set(id, handler) },
    window: {
      activeTextEditor: { document },
      createOutputChannel: () => ({ appendLine() {} }),
      createStatusBarItem: () => ({ show() {} }),
      showErrorMessage() {},
    },
    workspace: {
      textDocuments: [document],
      getConfiguration: () => ({ inspect: () => ({}), get: () => undefined }),
      onDidSaveTextDocument() {}, onDidCloseTextDocument() {}, onDidGrantWorkspaceTrust() {},
    },
  };
  // Load the actual entry point with controlled host APIs, without changing
  // Node's module cache or exposing test hooks to the installed extension.
  const entry = path.join(EXT_ROOT, 'src', 'extension.js');
  const load = require('node:vm').compileFunction(fs.readFileSync(entry, 'utf8'), ['require', 'module']);
  const instance = { exports: {} };
  load((id) => {
    if (id === 'vscode') return vscode;
    if (id === 'child_process') return { spawn() { launches++; assert.fail('unexpected launch'); } };
    if (id === './lib') return lib;
    if (id === './lsp') return require('../src/lsp');
    return require(id);
  }, instance);
  instance.exports.activate({ subscriptions: [] });
  for (const id of ['yom.check', 'yom.run', 'yom.build', 'yom.test']) {
    for (const outcome of ['untrusted', 'cancelled', 'error', 'still dirty']) {
      vscode.workspace.isTrusted = outcome !== 'untrusted';
      saves = 0;
      document.save = async () => {
        saves++;
        if (outcome === 'error') throw new Error('save refused');
        return outcome === 'still dirty';
      };
      assert.equal((await handlers.get(id)()).cancelled, true, `${id}: ${outcome}`);
      assert.equal(saves, vscode.workspace.isTrusted ? 1 : 0);
      assert.equal(launches, 0);
    }
  }
  instance.exports.deactivate();
});

test('extension gates trust before save, aborts failed saves, and honours split tabs', () => {
  const source = fs.readFileSync(path.join(EXT_ROOT, 'src/extension.js'), 'utf8');
  // Every explicit command runs through the same handler factory,
  // so the gates below apply identically to check/run/build/test.
  for (const [id, kind] of [
    ['yom.check', 'check'],
    ['yom.run', 'run'],
    ['yom.build', 'build'],
    ['yom.test', 'test'],
  ]) {
    assert.ok(
      source.includes(`registerCommand('${id}', commandHandler('${kind}'))`),
      `${id} via commandHandler('${kind}')`
    );
  }
  const handlerStart = source.indexOf('function commandHandler');
  const handlerEnd = source.indexOf('function remainingOpenUriKeys');
  assert.ok(handlerStart >= 0 && handlerEnd > handlerStart);
  const handler = source.slice(handlerStart, handlerEnd);
  // Resolution (trust + cliPath validity) precedes the save, and
  // the save outcome gates the launch.
  const preflight = handler.indexOf('resolveExecutableDetailed(true)');
  const save = handler.indexOf('saveDocumentForCommand(document)');
  const postGate = handler.indexOf('postSaveBlocker');
  assert.ok(preflight >= 0 && save > preflight && postGate > save, 'trust before save');
  assert.ok(handler.includes('preSaveBlocker'));
  assert.ok(handler.includes('blockerBeforeSave'));
  assert.ok(handler.includes('blockerAfterSave'));
  // document.save() is honoured strictly: only an explicit true
  // with a clean buffer afterwards lets the command proceed.
  const saveStart = source.indexOf('async function saveDocumentForCommand');
  const saveEnd = source.indexOf('function requireYomDocument');
  const saveBlock = source.slice(saveStart, saveEnd);
  assert.ok(saveBlock.includes('saved === true'));
  assert.ok(saveBlock.includes('return false'));
  // The explicit runner re-checks dirtiness and streams stdout and
  // stderr through separate decoders.
  const runStart = source.indexOf('async function runExplicit');
  const runEnd = source.indexOf('function commandHandler');
  const runBlock = source.slice(runStart, runEnd);
  assert.ok(runBlock.includes('document.isDirty'));
  assert.ok(runBlock.includes('createStreamDecoders'));
  assert.ok(runBlock.includes('writeStdout'));
  assert.ok(runBlock.includes('writeStderr'));
  assert.ok(!runBlock.includes('new StringDecoder'));
  // Windows discovery, split-tab lifetime, and trust-change
  // handling are wired through lib.js policy helpers.
  assert.ok(source.includes('prepareExecutablePath'));
  assert.ok(source.includes('shouldForgetDocumentOnTabClose'));
  assert.ok(source.includes('remainingOpenUriKeys'));
  assert.ok(source.includes('onDidChangeWorkspaceTrust'));
  assert.ok(source.includes('workspaceIsTrusted'));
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
  // DX.10: the language server can be switched off per window; the
  // executable it would spawn stays user-setting-only (cliPath).
  assert.equal(props['yom.lsp.enabled'].type, 'boolean');
  assert.equal(props['yom.lsp.enabled'].default, true);
  assert.equal(props['yom.lsp.enabled'].scope, 'window');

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
  // Separate per-stream decoders live in lib.js; extension.js must
  // route stdout and stderr through their own decoder (a single
  // shared decoder corrupts split multi-byte scalars).
  assert.ok(source.includes('createStreamDecoders'));
  assert.ok(source.includes('writeStdout'));
  assert.ok(source.includes('writeStderr'));
  assert.ok(!source.includes('new StringDecoder'));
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
  // Trust revoked while the check was in flight rejects the result;
  // trusted-at-completion applies it.
  assert.equal(lib.isCheckResultCurrent({ ...base, workspaceIsTrusted: false }), false);
  assert.equal(lib.isCheckResultCurrent({ ...base, workspaceIsTrusted: true }), true);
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
  for (const line of ['else:', '    else if x:', 'else: # comment', '        case Option.None:']) {
    assert.ok(decrease.test(line), `decrease: ${JSON.stringify(line)}`);
  }
  for (const line of ['fn main():', 'if x:', 'while x:', 'let elsex = 1', '    casey = 1']) {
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
    "'else if ${1:true}:'",
    "'len(${0:[0]})'",
    "'to_string(${0:0})'",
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

// ---------------------------------------------------------------------------
// DX.10 LSP client helpers and protocol (interface freeze F-A3)
// ---------------------------------------------------------------------------

const { LspClient } = require('../src/lsp');

test('LSP framing survives byte-by-byte splits and batched messages', () => {
  const messages = [];
  const errors = [];
  const parser = new lib.LspMessageParser(
    (m) => messages.push(m),
    (e) => errors.push(e)
  );
  const first = lib.encodeLspMessage({ jsonrpc: '2.0', id: 1, method: 'initialize', params: { text: 'é😀' } });
  const second = lib.encodeLspMessage({ jsonrpc: '2.0', method: 'initialized', params: {} });
  const wire = Buffer.concat([first, second]);
  // One byte at a time: splits land inside headers, inside the
  // multi-byte body, and between the two messages.
  for (const byte of wire) {
    parser.push(Buffer.from([byte]));
  }
  parser.finish();
  assert.deepEqual(errors, []);
  assert.equal(messages.length, 2);
  assert.equal(messages[0].params.text, 'é😀');
  assert.equal(messages[1].method, 'initialized');
});

test('LSP framing fails closed on garbage, bad lengths, and oversize bodies', () => {
  const collect = () => {
    const errors = [];
    return {
      errors,
      parser: new lib.LspMessageParser(() => assert.fail('no message expected'), (e) => errors.push(e)),
    };
  };
  // A fake CLI that prints plain text is not an LSP server.
  let { parser, errors } = collect();
  parser.push(Buffer.from('not json\n'));
  parser.finish();
  assert.equal(errors.length, 1);
  assert.match(errors[0].message, /incomplete/);
  // After a protocol failure the parser stays failed, even for valid frames.
  parser.push(lib.encodeLspMessage({ jsonrpc: '2.0', id: 1, result: null }));
  assert.equal(errors.length, 1);

  ({ parser, errors } = collect());
  parser.push(Buffer.from('Content-Type: application/vscode-jsonrpc; charset=utf-8\r\n\r\n{}'));
  assert.equal(errors.length, 1);
  assert.match(errors[0].message, /Content-Length/);

  ({ parser, errors } = collect());
  parser.push(Buffer.from(`Content-Length: ${lib.LSP_MAX_MESSAGE_BYTES + 1}\r\n\r\n`));
  assert.equal(errors.length, 1);
  assert.match(errors[0].message, /out of range/);

  ({ parser, errors } = collect());
  parser.push(Buffer.from('Content-Length: 5\r\n\r\nnope!'));
  assert.equal(errors.length, 1);
  assert.match(errors[0].message, /invalid JSON/);
});

test('extractCompletionItems accepts the frozen [{label}] shape and drops junk', () => {
  assert.deepEqual(lib.extractCompletionItems(null), []);
  assert.deepEqual(lib.extractCompletionItems(42), []);
  assert.deepEqual(lib.extractCompletionItems({}), []);
  assert.deepEqual(lib.extractCompletionItems([]), []);
  const items = lib.extractCompletionItems([
    { label: 'add' },
    { label: 'print', kind: 3 },
    { label: '' },
    { label: 7 },
    'naked',
    null,
  ]);
  assert.deepEqual(items.map((i) => i.label), ['add', 'print']);
  // Standard CompletionList is tolerated defensively.
  assert.deepEqual(
    lib.extractCompletionItems({ isIncomplete: false, items: [{ label: 'add' }] }).map((i) => i.label),
    ['add']
  );
  assert.equal(lib.completionKindName(1), 'Text');
  assert.equal(lib.completionKindName(3), 'Function');
  assert.equal(lib.completionKindName(15), 'Snippet');
  assert.equal(lib.completionKindName(25), 'TypeParameter');
  assert.equal(lib.completionKindName(0), null);
  assert.equal(lib.completionKindName(26), null);
  assert.equal(lib.completionKindName(undefined), null);
});

test('normalizeSignatureHelp maps string, object, and offset labels and clamps indexes', () => {
  const normalized = lib.normalizeSignatureHelp({
    signatures: [
      {
        label: 'add(a: int, b: int) -> int',
        parameters: [{ label: 'a: int' }, { label: 'b: int' }, 'extra'],
      },
      {
        label: 'add(a: int, b: int) -> int',
        parameters: [{ label: [4, 9] }],
      },
    ],
    activeSignature: 9,
    activeParameter: 9,
  });
  assert.ok(normalized);
  // activeSignature 9 clamps to the last signature, whose single
  // parameter was the offset label [4,9] into the signature label.
  assert.equal(normalized.activeSignature, 1);
  assert.equal(normalized.signatures[1].parameters[0].label, 'a: in');
  assert.equal(normalized.activeParameter, 0);
  const first = lib.normalizeSignatureHelp({
    signatures: [
      {
        label: 'add(a: int, b: int) -> int',
        parameters: [{ label: 'a: int' }, { label: 'b: int' }],
      },
    ],
    activeSignature: 0,
    activeParameter: 1,
  });
  assert.equal(first.activeParameter, 1);
  assert.deepEqual(first.signatures[0].parameters.map((p) => p.label), ['a: int', 'b: int']);
  assert.equal(lib.normalizeSignatureHelp(null), null);
  assert.equal(lib.normalizeSignatureHelp({ signatures: [] }), null);
  assert.equal(lib.normalizeSignatureHelp({ signatures: [{ label: [0, 3] }] }), null);
});

test('extractDefinitionLocations handles a single Location, lists, and links', () => {
  const range = { start: { line: 0, character: 3 }, end: { line: 0, character: 6 } };
  assert.deepEqual(lib.extractDefinitionLocations({ uri: 'file:///a.yom', range }), [
    { uri: 'file:///a.yom', range },
  ]);
  assert.deepEqual(
    lib.extractDefinitionLocations([
      { targetUri: 'file:///b.yom', targetSelectionRange: range, targetRange: range },
      { uri: 42, range },
      { uri: 'file:///c.yom', range: { start: { line: 2, character: 1 }, end: { line: 1, character: 0 } } },
    ]),
    [{ uri: 'file:///b.yom', range }]
  );
  assert.deepEqual(lib.extractDefinitionLocations(null), []);
  assert.equal(lib.normalizeLspRange({ start: { line: -1, character: 0 }, end: { line: 0, character: 0 } }), null);
  assert.equal(lib.mapLspSeverityName(2), 'warning');
  assert.equal(lib.mapLspSeverityName(4), 'hint');
  assert.equal(lib.mapLspSeverityName(undefined), 'error');
});

test('isPublishDiagnosticsCurrent accepts only the exact open snapshot version', () => {
  const base = { notificationVersion: 3, snapshotVersion: 3, isOpen: true, workspaceIsTrusted: true };
  assert.equal(lib.isPublishDiagnosticsCurrent(base), true);
  assert.equal(lib.isPublishDiagnosticsCurrent({ ...base, notificationVersion: 2 }), false);
  assert.equal(lib.isPublishDiagnosticsCurrent({ ...base, notificationVersion: 4 }), false);
  assert.equal(lib.isPublishDiagnosticsCurrent({ ...base, notificationVersion: undefined }), true);
  assert.equal(lib.isPublishDiagnosticsCurrent({ ...base, notificationVersion: null }), true);
  assert.equal(lib.isPublishDiagnosticsCurrent({ ...base, isOpen: false }), false);
  assert.equal(lib.isPublishDiagnosticsCurrent({ ...base, workspaceIsTrusted: false }), false);
  assert.equal(lib.isPublishDiagnosticsCurrent({ ...base, snapshotVersion: undefined }), false);
  assert.equal(lib.isPublishDiagnosticsCurrent(null), false);
});

test('nextSyncAction opens, replaces on newer versions, and ignores stale or same versions', () => {
  assert.deepEqual(lib.nextSyncAction(null, { version: 1, text: 'a' }), {
    action: 'open',
    snapshot: { version: 1, text: 'a' },
  });
  const existing = { version: 2, text: 'b' };
  // Same version (even with different text) and older versions never
  // downgrade the immutable snapshot.
  assert.equal(lib.nextSyncAction(existing, { version: 2, text: 'changed' }).action, 'none');
  assert.equal(lib.nextSyncAction(existing, { version: 1, text: 'old' }).action, 'none');
  assert.deepEqual(lib.nextSyncAction(existing, { version: 3, text: 'c' }), {
    action: 'change',
    snapshot: { version: 3, text: 'c' },
  });
  // After a close the snapshot is null, so a reopen is an open again
  // whatever version the retained model now carries.
  assert.equal(lib.nextSyncAction(null, { version: 9, text: 'reopened' }).action, 'open');
  assert.throws(() => lib.nextSyncAction(null, { version: 'x', text: 'a' }), TypeError);
  assert.equal(lib.isLspDocumentCandidate({ languageId: 'yom', uri: { scheme: 'file' } }), true);
  assert.equal(lib.isLspDocumentCandidate({ languageId: 'yom', scheme: 'untitled' }), true);
  assert.equal(lib.isLspDocumentCandidate({ languageId: 'yom', uri: { scheme: 'output' } }), false);
  assert.equal(lib.isLspDocumentCandidate({ languageId: 'python', uri: { scheme: 'file' } }), false);
});

function fakeLspChild(onMessage) {
  const { EventEmitter } = require('node:events');
  const { PassThrough } = require('node:stream');
  const child = new EventEmitter();
  child.stdin = new PassThrough();
  child.stdout = new PassThrough();
  child.stderr = new PassThrough();
  child.pid = 424242;
  child.killedWith = [];
  child.kill = (signal) => {
    child.killedWith.push(signal);
    queueMicrotask(() => child.emit('close', null, signal));
    return true;
  };
  child.sendMessage = (msg) => child.stdout.write(lib.encodeLspMessage(msg));
  const parser = new lib.LspMessageParser((msg) => onMessage(msg, child));
  child.stdin.on('data', (chunk) => parser.push(chunk));
  return child;
}

function makeFakeLsp(customHandler) {
  const received = [];
  const diagnostics = [];
  const logs = [];
  const children = [];
  const spawnImpl = () => {
    const child = fakeLspChild((msg, serverChild) => {
      received.push(msg);
      if (customHandler && customHandler(msg, serverChild) === 'handled') {
        return;
      }
      if (msg.method === 'initialize') {
        serverChild.sendMessage({
          jsonrpc: '2.0',
          id: msg.id,
          result: {
            capabilities: {
              completionProvider: {},
              hoverProvider: true,
              definitionProvider: true,
              signatureHelpProvider: { triggerCharacters: ['(', ','] },
              documentFormattingProvider: true,
            },
          },
        });
      } else if (msg.method === 'shutdown') {
        serverChild.sendMessage({ jsonrpc: '2.0', id: msg.id, result: null });
      } else if (msg.method === 'exit') {
        queueMicrotask(() => serverChild.emit('close', 0, null));
      }
    });
    children.push(child);
    return child;
  };
  const client = new LspClient({
    spawnImpl,
    log: (line) => logs.push(line),
    onDiagnostics: (params) => diagnostics.push(params),
    requestTimeoutMs: 1500,
    shutdownTimeoutMs: 200,
  });
  return { client, received, diagnostics, logs, children };
}

function tick(ms) {
  return new Promise((resolve) => setTimeout(resolve, ms || 30));
}

async function waitUntil(predicate, label) {
  for (let attempt = 0; attempt < 300; attempt++) {
    if (await predicate()) {
      return;
    }
    await tick(10);
  }
  throw new Error(`Timed out waiting for: ${label}`);
}

// A vscode-Uri-like object for folder/watched-file fixtures, using
// the same shape the real host hands the extension.
function makeUriLike(uri) {
  return {
    scheme: uri.split(':')[0],
    authority: '',
    fsPath: uri.replace(/^file:\/\//, ''),
    toString: () => uri,
  };
}

function makeWorkspaceFolderSpec(uri, name) {
  return { uri: makeUriLike(uri), name: name || uri };
}

function makeLspDocument(uri, text, version) {
  return {
    uri: {
      scheme: uri.split(':')[0],
      fsPath: uri.replace(/^file:\/\//, ''),
      toString: () => uri,
    },
    languageId: 'yom',
    version: version === undefined ? 1 : version,
    text,
    getText() {
      return this.text;
    },
  };
}

function loadExtensionHarness(options) {
  const opts = options || {};
  const providers = new Map();
  const commandHandlers = new Map();
  const listeners = new Map();
  const diagnosticMap = new Map();
  const logs = [];
  const received = [];
  const children = [];
  const watchers = [];
  let launches = 0;
  let lspEnabled = opts.enabled !== false;
  const disposable = () => ({ dispose() {} });
  const addListener = (name) => (callback) => {
    const list = listeners.get(name) || [];
    list.push(callback);
    listeners.set(name, list);
    return disposable();
  };
  const fire = (name, ...args) => {
    for (const callback of listeners.get(name) || []) {
      callback(...args);
    }
  };
  const cliPath = process.platform === 'win32' ? 'C:\\fake\\yom.exe' : '/fake/yom';
  class FakePosition {
    constructor(line, character) {
      this.line = line;
      this.character = character;
    }
  }
  class FakeRange {
    constructor(startLine, startCharacter, endLine, endCharacter) {
      this.start = new FakePosition(startLine, startCharacter);
      this.end = new FakePosition(endLine, endCharacter);
    }
  }
  class FakeDiagnostic {
    constructor(range, message, severity) {
      this.range = range;
      this.message = message;
      this.severity = severity;
    }
  }
  class FakeLocation {
    constructor(uri, range) {
      this.uri = uri;
      this.range = range;
    }
  }
  class FakeMarkdownString {
    constructor(value) {
      this.value = value;
      this.isTrusted = false;
    }
  }
  class FakeCompletionItem {
    constructor(label, kind) {
      this.label = label;
      this.kind = kind;
    }
  }
  const vscode = {
    Position: FakePosition,
    Range: FakeRange,
    Diagnostic: FakeDiagnostic,
    Location: FakeLocation,
    MarkdownString: FakeMarkdownString,
    CompletionItem: FakeCompletionItem,
    CompletionItemKind: { Text: 0 },
    DiagnosticSeverity: { Error: 0, Warning: 1, Information: 2, Hint: 3 },
    DiagnosticTag: { Unnecessary: 1, Deprecated: 2 },
    StatusBarAlignment: { Left: 1 },
    languages: {
      createDiagnosticCollection: () => ({
        set(uri, diagnostics) {
          diagnosticMap.set(uri.toString(), diagnostics);
        },
        delete(uri) {
          diagnosticMap.delete(uri.toString());
        },
        clear() {
          diagnosticMap.clear();
        },
        dispose() {},
      }),
      registerCompletionItemProvider: (selector, provider) => (
        providers.set('completion', provider),
        disposable()
      ),
      registerHoverProvider: (selector, provider) => (
        providers.set('hover', provider),
        disposable()
      ),
      registerDefinitionProvider: (selector, provider) => (
        providers.set('definition', provider),
        disposable()
      ),
      registerSignatureHelpProvider: (selector, provider) => (
        providers.set('signature', provider),
        disposable()
      ),
      registerDocumentFormattingEditProvider: (selector, provider) => (
        providers.set('formatting', provider),
        disposable()
      ),
    },
    commands: {
      registerCommand: (id, handler) => (commandHandlers.set(id, handler), disposable()),
      executeCommand: async () => undefined,
    },
    window: {
      createOutputChannel: () => ({
        appendLine(line) {
          logs.push(line);
        },
        dispose() {},
      }),
      createStatusBarItem: () => ({ show() {}, dispose() {} }),
      showErrorMessage() {},
      showWarningMessage() {},
    },
    workspace: {
      isTrusted: opts.trusted !== false,
      textDocuments: opts.textDocuments || [],
      workspaceFolders: opts.workspaceFolders || [],
      createFileSystemWatcher: (pattern) => {
        const byKind = { create: [], change: [], delete: [] };
        const watcher = {
          pattern,
          _byKind: byKind,
          onDidCreate: (cb) => (byKind.create.push(cb), disposable()),
          onDidChange: (cb) => (byKind.change.push(cb), disposable()),
          onDidDelete: (cb) => (byKind.delete.push(cb), disposable()),
          dispose() {},
        };
        watchers.push(watcher);
        return watcher;
      },
      getConfiguration: () => ({
        inspect: (key) => (key === 'cliPath' ? { globalValue: cliPath } : {}),
        get: (key) => {
          if (key === 'lsp.enabled') {
            return lspEnabled;
          }
          if (key === 'checkOnSave') {
            return true;
          }
          return undefined;
        },
      }),
      onDidOpenTextDocument: addListener('open'),
      onDidChangeTextDocument: addListener('change'),
      onDidCloseTextDocument: addListener('close'),
      onDidSaveTextDocument: addListener('save'),
      onDidGrantWorkspaceTrust: addListener('grant'),
      onDidChangeWorkspaceTrust: addListener('trustChange'),
      onDidChangeConfiguration: addListener('config'),
      onDidChangeWorkspaceFolders: addListener('workspaceFolders'),
    },
  };
  const spawnImpl = (executable, args, spawnOptions) => {
    launches += 1;
    const child = fakeLspChild((msg, serverChild) => {
      received.push(msg);
      if (opts.onMessage && opts.onMessage(msg, serverChild) === 'handled') {
        return;
      }
      if (msg.method === 'initialize') {
        serverChild.sendMessage({
          jsonrpc: '2.0',
          id: msg.id,
          result: {
            capabilities: {
              completionProvider: {},
              hoverProvider: true,
              definitionProvider: true,
              signatureHelpProvider: { triggerCharacters: ['(', ','] },
              documentFormattingProvider: true,
            },
          },
        });
      } else if (msg.method === 'shutdown') {
        serverChild.sendMessage({ jsonrpc: '2.0', id: msg.id, result: null });
      } else if (msg.method === 'exit') {
        queueMicrotask(() => serverChild.emit('close', 0, null));
      }
    });
    children.push(child);
    return child;
  };
  const loadScript = (file, requireShim) => {
    const module = { exports: {} };
    const factory = require('node:vm').compileFunction(
      fs.readFileSync(file, 'utf8'),
      ['require', 'module']
    );
    factory(requireShim, module);
    return module.exports;
  };
  const fakeChildProcess = { spawn: spawnImpl };
  const lspModule = loadScript(path.join(EXT_ROOT, 'src', 'lsp.js'), (id) => {
    if (id === 'child_process') {
      return fakeChildProcess;
    }
    if (id === './lib') {
      return lib;
    }
    return require(id);
  });
  const extensionModule = loadScript(path.join(EXT_ROOT, 'src', 'extension.js'), (id) => {
    if (id === 'vscode') {
      return vscode;
    }
    if (id === 'child_process') {
      return fakeChildProcess;
    }
    if (id === './lib') {
      return lib;
    }
    if (id === './lsp') {
      return lspModule;
    }
    return require(id);
  });
  extensionModule.activate({
    subscriptions: [],
    extension: { packageJSON: { version: 'test' } },
  });
  return {
    vscode,
    providers,
    commandHandlers,
    listeners,
    fire,
    diagnosticMap,
    logs,
    received,
    children,
    watchers,
    launches: () => launches,
    setLspEnabled: (value) => {
      lspEnabled = value;
    },
    setWorkspaceFolders: (folders) => {
      vscode.workspace.workspaceFolders = folders;
    },
    // Fires one fake watcher event (type 1 create, 2 change,
    // 3 delete) with a Uri-like object, as the real host would.
    fireWatched: (pattern, uri, type) => {
      const kind = { 1: 'create', 2: 'change', 3: 'delete' }[type];
      const uriLike = typeof uri === 'string' ? makeUriLike(uri) : uri;
      for (const watcher of watchers) {
        if (watcher.pattern !== pattern) {
          continue;
        }
        for (const callback of watcher._byKind[kind] || []) {
          callback(uriLike);
        }
      }
    },
    deactivate: () => extensionModule.deactivate(),
  };
}

test('LSP client handshakes, syncs snapshots, correlates out-of-order replies, and drops stale diagnostics', async () => {
  const pendingCompletions = [];
  const { client, received, diagnostics, logs, children } = makeFakeLsp((msg, child) => {
    if (msg.method === 'textDocument/completion') {
      pendingCompletions.push({ msg, child });
      if (pendingCompletions.length === 2) {
        const [first, second] = pendingCompletions;
        // Deliberately answer the second request first.
        second.child.sendMessage({
          jsonrpc: '2.0',
          id: second.msg.id,
          result: [{ label: 'second' }],
        });
        first.child.sendMessage({
          jsonrpc: '2.0',
          id: first.msg.id,
          result: [{ label: 'first' }],
        });
      }
      return 'handled';
    }
    return undefined;
  });
  const uri = 'file:///tmp/dir with spaces/starter.yom';
  const caps = await client.start('yom', { rootUri: null, workspaceFolders: null, clientVersion: 'test' });
  assert.ok(caps && caps.completionProvider, 'initialize returned capabilities');
  assert.equal(received[0].method, 'initialize');
  assert.equal(received[0].params.capabilities.textDocument.publishDiagnostics.versionSupport, true);
  assert.equal(received[0].params.clientInfo.name, 'yom-vscode');
  assert.equal(received[1].method, 'initialized');
  assert.equal(client.hasCapability('hoverProvider'), true);
  assert.equal(client.hasCapability('renameProvider'), false);

  assert.equal(client.syncDocument({ uri, languageId: 'yom', version: 1, text: 'v1' }), true);
  let methods = received.map((m) => m.method);
  assert.ok(methods.includes('textDocument/didOpen'), 'first sync sends didOpen');
  const openParams = received.find((m) => m.method === 'textDocument/didOpen').params;
  assert.deepEqual(openParams.textDocument, { uri, languageId: 'yom', version: 1, text: 'v1' });
  assert.equal(openParams.yomGeneration, 1, 'first notification carries generation 1');

  // Same version and stale versions send nothing; a newer version
  // replaces the snapshot with a full didChange.
  const countAfterOpen = received.length;
  client.syncDocument({ uri, languageId: 'yom', version: 1, text: 'same-version rewrite' });
  client.syncDocument({ uri, languageId: 'yom', version: 1, text: 'v1' });
  assert.equal(received.length, countAfterOpen);
  client.syncDocument({ uri, languageId: 'yom', version: 2, text: 'v2' });
  const change = received[received.length - 1];
  assert.equal(change.method, 'textDocument/didChange');
  assert.deepEqual(change.params, {
    textDocument: { uri, version: 2 },
    contentChanges: [{ text: 'v2' }],
    yomGeneration: 2,
  });
  client.syncDocument({ uri, languageId: 'yom', version: 1, text: 'stale' });
  assert.equal(received[received.length - 1].method, 'textDocument/didChange');

  const first = client.request('textDocument/completion', {
    textDocument: { uri },
    position: { line: 0, character: 0 },
  });
  const second = client.request('textDocument/completion', {
    textDocument: { uri },
    position: { line: 0, character: 1 },
  });
  assert.deepEqual(await first, [{ label: 'first' }]);
  assert.deepEqual(await second, [{ label: 'second' }]);

  // Version 1 diagnostics are stale against snapshot 2; version 2 applies.
  const publish = (version) =>
    children[0].sendMessage({
      jsonrpc: '2.0',
      method: 'textDocument/publishDiagnostics',
      params: { uri, version, diagnostics: [{ message: 'm' }] },
    });
  publish(1);
  await tick();
  assert.equal(diagnostics.length, 0, 'stale publishDiagnostics was discarded');
  publish(2);
  await tick();
  assert.equal(diagnostics.length, 1, 'current publishDiagnostics was applied');
  assert.ok(logs.some((l) => l.includes('stale publishDiagnostics')), 'stale discard is logged');

  // A held request settles (undefined) when its document closes, and
  // diagnostics for the closed URI no longer apply.
  const held = client.request('textDocument/completion', {
    textDocument: { uri },
    position: { line: 0, character: 2 },
  });
  assert.equal(client.closeDocument(uri), true);
  assert.equal(await held, undefined);
  assert.ok(received.some((m) => m.method === 'textDocument/didClose'));
  assert.equal(client.isDocumentOpen(uri), false);
  publish(2);
  await tick();
  assert.equal(diagnostics.length, 1, 'diagnostics after close do not resurrect');
  assert.equal(client.closeDocument(uri), false, 'duplicate close sends nothing');

  await client.stop();
  assert.ok(received.some((m) => m.method === 'shutdown'), 'stop performs the shutdown handshake');
  assert.equal(client.isReady, false);
});

test('LSP client sends $/cancelRequest on token cancellation and ignores the late reply', async () => {
  const { client, received, children } = makeFakeLsp((msg, child) => {
    if (msg.method === 'textDocument/completion') {
      // Never answer: only cancellation can settle this request.
      child._heldCompletion = msg;
      return 'handled';
    }
    return undefined;
  });
  await client.start('yom', {});
  const token = {
    isCancellationRequested: false,
    _callback: null,
    onCancellationRequested(cb) {
      this._callback = cb;
      return { dispose() {} };
    },
  };
  const uri = 'file:///tmp/cancel.yom';
  const pending = client.request(
    'textDocument/completion',
    { textDocument: { uri }, position: { line: 0, character: 0 } },
    { token }
  );
  await tick();
  token.isCancellationRequested = true;
  token._callback();
  assert.equal(await pending, undefined);
  const cancel = received.find((m) => m.method === '$/cancelRequest');
  assert.ok(cancel, 'cancellation notification was sent');
  assert.equal(cancel.params.id, children[0]._heldCompletion.id);
  // The server's late response is discarded without disturbing state.
  children[0].sendMessage({
    jsonrpc: '2.0',
    id: children[0]._heldCompletion.id,
    result: [{ label: 'late' }],
  });
  await tick();
  await client.stop();
});

test('LSP client surfaces server errors as undefined and garbage stdout as a stopped client', async () => {
  const failing = makeFakeLsp((msg, child) => {
    if (msg.method === 'textDocument/hover') {
      child.sendMessage({
        jsonrpc: '2.0',
        id: msg.id,
        error: { code: -32000, message: 'boom' },
      });
      return 'handled';
    }
    return undefined;
  });
  await failing.client.start('yom', {});
  const hover = await failing.client.request('textDocument/hover', {
    textDocument: { uri: 'file:///tmp/x.yom' },
    position: { line: 0, character: 0 },
  });
  assert.equal(hover, undefined, 'a server error reply resolves to undefined for providers');
  assert.ok(failing.logs.some((l) => l.includes('textDocument/hover failed: boom')));
  await failing.client.stop();

  const garbage = makeFakeLsp((msg) => {
    if (msg.method === 'initialize') {
      // Hold the handshake so the garbage arrives before readiness.
      return 'handled';
    }
    return undefined;
  });
  const startPromise = garbage.client.start('yom', {});
  await tick();
  garbage.children[0].stdout.write(Buffer.from('this is not LSP framing\n'));
  garbage.children[0].emit('close', 1, null);
  assert.equal(await startPromise, null, 'garbage-framed server never becomes ready');
  assert.equal(garbage.client.isReady, false);
  assert.ok(
    garbage.logs.some((l) => l.includes('protocol error') || l.includes('exited')),
    `termination was logged: ${garbage.logs.join(' | ')}`
  );
});

test('LSP provider replies for a superseded document version are discarded', async () => {
  const uri = 'file:///tmp/stale-provider.yom';
  const document = makeLspDocument(uri, 'fn main():\n    let total = ad\n', 1);
  let held = null;
  const harness = loadExtensionHarness({
    textDocuments: [document],
    onMessage(msg, child) {
      if (msg.method === 'textDocument/completion') {
        held = { msg, child };
        return 'handled';
      }
      return undefined;
    },
  });
  const token = {
    isCancellationRequested: false,
    onCancellationRequested: () => ({ dispose() {} }),
  };
  const pending = harness
    .providers.get('completion')
    .provideCompletionItems(document, { line: 1, character: 16 }, token, {});
  await waitUntil(() => held !== null, 'completion request');
  document.version = 2;
  document.text = 'fn main():\n    let total = add\n';
  held.child.sendMessage({
    jsonrpc: '2.0',
    id: held.msg.id,
    result: [{ label: 'stale' }],
  });
  assert.deepEqual(await pending, []);
  assert.ok(
    harness.logs.some((line) => line.includes('Discarded a stale textDocument/completion reply'))
  );
  await harness.deactivate();
});

test('stopping the language server clears its live diagnostics', async () => {
  const uri = 'file:///tmp/live-diagnostics.yom';
  const document = makeLspDocument(uri, 'fn main():\n', 1);
  const harness = loadExtensionHarness({
    textDocuments: [document],
    onMessage(msg, child) {
      if (
        msg.method === 'textDocument/didOpen' ||
        msg.method === 'textDocument/didChange'
      ) {
        child.sendMessage({
          jsonrpc: '2.0',
          method: 'textDocument/publishDiagnostics',
          params: {
            uri: msg.params.textDocument.uri,
            version: msg.params.textDocument.version,
            diagnostics: [
              {
                range: {
                  start: { line: 0, character: 0 },
                  end: { line: 0, character: 1 },
                },
                severity: 1,
                code: 'E2002',
                source: 'yom',
                message: 'unknown name',
              },
            ],
          },
        });
        return 'handled';
      }
      return undefined;
    },
  });
  await waitUntil(() => {
    const items = harness.diagnosticMap.get(uri);
    return Array.isArray(items) && items.length === 1;
  }, 'live diagnostics');
  assert.equal(harness.diagnosticMap.get(uri)[0].code, 'E2002');
  const cliOnlyUri = 'file:///tmp/cli-only.yom';
  harness.diagnosticMap.set(cliOnlyUri, ['cli diagnostic']);

  harness.setLspEnabled(false);
  harness.fire('config', {
    affectsConfiguration: (key) => key === 'yom.lsp.enabled',
  });
  assert.equal(harness.diagnosticMap.has(uri), false, 'disabling clears live diagnostics');
  assert.deepEqual(
    harness.diagnosticMap.get(cliOnlyUri),
    ['cli diagnostic'],
    'CLI-owned diagnostics are preserved'
  );
  await tick(50);
  assert.equal(harness.launches(), 1, 'disabled server is not restarted');

  // Re-enable, wait for fresh live diagnostics, then simulate a server crash.
  harness.setLspEnabled(true);
  harness.fire('config', {
    affectsConfiguration: (key) => key === 'yom.lsp.enabled',
  });
  await waitUntil(() => {
    const items = harness.diagnosticMap.get(uri);
    return harness.children.length === 2 && Array.isArray(items) && items.length === 1;
  }, 'live diagnostics after restart');
  harness.children[1].emit('close', 1, null);
  assert.equal(harness.diagnosticMap.has(uri), false, 'server exit clears live diagnostics');
  await harness.deactivate();
});

test('documents closed while the language server is starting are not synced', async () => {
  let heldInitialize = null;
  const documents = [];
  const openDoc = makeLspDocument('file:///tmp/closed-open.yom', 'fn main():\n', 1);
  const queryDoc = makeLspDocument('file:///tmp/closed-query.yom', 'fn main():\n', 1);
  const harness = loadExtensionHarness({
    textDocuments: documents,
    onMessage(msg, child) {
      if (msg.method === 'initialize') {
        heldInitialize = { msg, child };
        return 'handled';
      }
      return undefined;
    },
  });
  await waitUntil(() => heldInitialize !== null, 'initialize request');
  documents.push(openDoc, queryDoc);
  harness.fire('open', openDoc);
  const token = {
    isCancellationRequested: false,
    onCancellationRequested: () => ({ dispose() {} }),
  };
  const query = harness
    .providers.get('completion')
    .provideCompletionItems(queryDoc, { line: 0, character: 0 }, token, {});
  documents.splice(0, documents.length);
  harness.fire('close', openDoc);
  harness.fire('close', queryDoc);
  heldInitialize.child.sendMessage({
    jsonrpc: '2.0',
    id: heldInitialize.msg.id,
    result: { capabilities: { completionProvider: {} } },
  });
  assert.deepEqual(await query, []);
  await tick(100);
  const synced = harness.received.filter(
    (msg) => msg.method === 'textDocument/didOpen' || msg.method === 'textDocument/didChange'
  );
  assert.deepEqual(synced, [], 'closed documents are not re-opened after the start completes');
  await harness.deactivate();
});

test('LSP providers stay empty and spawn nothing while untrusted or disabled', async () => {
  const loadExtension = (trusted, enabled) => {
    const providers = new Map();
    let launches = 0;
    const disposable = () => ({ dispose() {} });
    const vscode = {
      StatusBarAlignment: { Left: 1 },
      DiagnosticSeverity: { Error: 0, Warning: 1, Information: 2, Hint: 3 },
      languages: {
        createDiagnosticCollection: () => ({ set() {}, delete() {}, dispose() {} }),
        registerCompletionItemProvider: (sel, p) => (providers.set('completion', p), disposable()),
        registerHoverProvider: (sel, p) => (providers.set('hover', p), disposable()),
        registerDefinitionProvider: (sel, p) => (providers.set('definition', p), disposable()),
        registerSignatureHelpProvider: (sel, p) => (providers.set('signature', p), disposable()),
        registerDocumentFormattingEditProvider: (sel, p) => (providers.set('formatting', p), disposable()),
      },
      commands: { registerCommand: () => disposable() },
      window: {
        createOutputChannel: () => ({ appendLine() {}, dispose() {} }),
        createStatusBarItem: () => ({ show() {}, dispose() {} }),
        showErrorMessage() {},
        showWarningMessage() {},
      },
      workspace: {
        isTrusted: trusted,
        textDocuments: [],
        workspaceFolders: [],
        getConfiguration: () => ({
          inspect: () => ({}),
          get: (key) => (key === 'lsp.enabled' ? enabled : undefined),
        }),
        onDidSaveTextDocument: disposable,
        onDidCloseTextDocument: disposable,
        onDidGrantWorkspaceTrust: disposable,
        onDidOpenTextDocument: disposable,
        onDidChangeTextDocument: disposable,
        onDidChangeConfiguration: disposable,
      },
    };
    const fakeChildProcess = {
      spawn() {
        launches++;
        assert.fail('unexpected spawn');
      },
    };
    const loadModule = (file, requireShim) => {
      const module = { exports: {} };
      const factory = require('node:vm').compileFunction(
        fs.readFileSync(file, 'utf8'),
        ['require', 'module']
      );
      factory(requireShim, module);
      return module.exports;
    };
    const lspModule = loadModule(path.join(EXT_ROOT, 'src', 'lsp.js'), (id) => {
      if (id === 'child_process') return fakeChildProcess;
      if (id === './lib') return lib;
      return require(id);
    });
    const entry = path.join(EXT_ROOT, 'src', 'extension.js');
    const instance = {
      exports: loadModule(entry, (id) => {
        if (id === 'vscode') return vscode;
        if (id === 'child_process') return fakeChildProcess;
        if (id === './lib') return lib;
        if (id === './lsp') return lspModule;
        return require(id);
      }),
    };
    instance.exports.activate({ subscriptions: [], extension: { packageJSON: { version: 'test' } } });
    return { providers, instance, launches: () => launches };
  };
  const document = {
    languageId: 'yom',
    version: 1,
    uri: { scheme: 'file', fsPath: SOURCE, toString: () => 'file:///tmp/x.yom' },
    getText: () => 'fn main():\n',
  };
  const token = {
    isCancellationRequested: false,
    onCancellationRequested: () => ({ dispose() {} }),
  };
  for (const [trusted, enabled] of [[false, true], [true, false]]) {
    const { providers, instance, launches } = loadExtension(trusted, enabled);
    assert.deepEqual(
      await providers.get('completion').provideCompletionItems(document, { line: 0, character: 0 }, token, {}),
      [],
      `completion empty when trusted=${trusted} enabled=${enabled}`
    );
    assert.equal(
      await providers.get('hover').provideHover(document, { line: 0, character: 0 }, token),
      undefined
    );
    assert.equal(launches(), 0, 'no server process was spawned');
    await instance.exports.deactivate();
  }
});

// ---------------------------------------------------------------------------
// DX.09/10 project support: trusted roots, global generation,
// watched files, dependency stale protection, workspace restart
// ---------------------------------------------------------------------------

test('trustedRootsFromFolders grants only absolute local file folders', () => {
  const app = 'file:///tmp/project%20workspace';
  const localhost = 'file://localhost/tmp/local';
  const allergic = makeUriLike('file:///tmp/arithmetic%20%F0%9F%98%80');
  // Valid local folders survive, in order, deduplicated.
  assert.deepEqual(
    lib.trustedRootsFromFolders([
      { uri: makeUriLike(app), name: 'app' },
      { uri: allergic, name: 'sibling' },
      app, // duplicate plain string
      { uri: localhost, name: 'localhost' },
      'file:///C:/Users/Test%20User/proj',
    ]),
    [app, allergic.toString(), 'file:///C:/Users/Test%20User/proj']
  );
  // Remote and network authorities grant nothing.
  assert.deepEqual(
    lib.trustedRootsFromFolders([
      { uri: 'vscode-remote://ssh-host/tmp/app', name: 'remote' },
      'file://server/share/app',
      'https://example.invalid/app',
      { uri: { scheme: 'file', authority: 'server', toString: () => 'file://server/share' }, name: 'unc' },
      { uri: { scheme: 'untitled', toString: () => 'untitled:Untitled-1' }, name: 'untitled' },
    ]),
    []
  );
  // Malformed or absent grants stay empty: never widened, never an
  // error that could fall back to granting more than was granted.
  assert.deepEqual(lib.trustedRootsFromFolders(undefined), []);
  assert.deepEqual(lib.trustedRootsFromFolders(null), []);
  assert.deepEqual(lib.trustedRootsFromFolders('file:///tmp/app'), []);
  assert.deepEqual(lib.trustedRootsFromFolders([null, 42, {}, { uri: 7 }, 'file:relative', '']), []);
  assert.equal(lib.localFileUriString('file:///tmp/a.yom?x=1'), null);
  assert.equal(lib.localFileUriString('file:///tmp/a.yom#frag'), null);
  assert.equal(lib.localFileUriString('file://LOCALHOST/tmp/a'), null);
});

test('publishDiagnostics generation echo must match the latest supplied generation', () => {
  const base = {
    notificationVersion: 3,
    snapshotVersion: 3,
    isOpen: true,
    workspaceIsTrusted: true,
  };
  // Matching echo applies; any older echo is stale even when the
  // document version matches (the dependency-change case).
  assert.equal(
    lib.isPublishDiagnosticsCurrent({
      ...base,
      notificationYomGeneration: 5,
      latestYomGeneration: 5,
    }),
    true
  );
  assert.equal(
    lib.isPublishDiagnosticsCurrent({
      ...base,
      notificationYomGeneration: 4,
      latestYomGeneration: 5,
    }),
    false
  );
  assert.equal(
    lib.isPublishDiagnosticsCurrent({
      ...base,
      notificationYomGeneration: 6,
      latestYomGeneration: 5,
    }),
    false
  );
  // Malformed echoes, or an echo with no generation ever supplied,
  // never apply.
  for (const bad of ['5', 5.5, -1, Number.NaN]) {
    assert.equal(
      lib.isPublishDiagnosticsCurrent({
        ...base,
        notificationYomGeneration: bad,
        latestYomGeneration: 5,
      }),
      false,
      `echo ${String(bad)}`
    );
  }
  assert.equal(
    lib.isPublishDiagnosticsCurrent({ ...base, notificationYomGeneration: 5 }),
    false
  );
  // Old-server compatibility: no echo falls back to the version
  // check exactly as before (match applies, mismatch discards).
  assert.equal(lib.isPublishDiagnosticsCurrent({ ...base, latestYomGeneration: 5 }), true);
  assert.equal(
    lib.isPublishDiagnosticsCurrent({
      ...base,
      notificationYomGeneration: null,
      notificationVersion: 2,
      latestYomGeneration: 5,
    }),
    false
  );
  // The version check still applies alongside a matching echo.
  assert.equal(
    lib.isPublishDiagnosticsCurrent({
      ...base,
      notificationVersion: 2,
      notificationYomGeneration: 5,
      latestYomGeneration: 5,
    }),
    false
  );
});

test('watched-file normalization, params, and reply-currency guards', () => {
  assert.deepEqual(
    lib.normalizeWatchedFileChanges([
      { uri: 'file:///tmp/app/src/lib.yom', type: 2 },
      { uri: 'file:///tmp/app/src/lib.yom', type: 2 }, // duplicate dropped
      { uri: makeUriLike('file:///tmp/app/yom.toml'), type: 1 },
      { uri: 'untitled:Untitled-1', type: 2 },
      { uri: 'file://server/share/lib.yom', type: 2 },
      { uri: 'file:///tmp/app/src/lib.yom', type: 9 },
      { uri: 'file:///tmp/app/src/lib.yom', type: '2' },
      null,
      'junk',
    ]),
    [
      { uri: 'file:///tmp/app/src/lib.yom', type: 2 },
      { uri: 'file:///tmp/app/yom.toml', type: 1 },
    ]
  );
  assert.deepEqual(lib.normalizeWatchedFileChanges(undefined), []);
  assert.deepEqual(lib.buildWatchedFilesParams([{ uri: 'file:///tmp/a.yom', type: 3 }], 7), {
    changes: [{ uri: 'file:///tmp/a.yom', type: 3 }],
    yomGeneration: 7,
  });
  assert.equal(lib.buildWatchedFilesParams([], 7), null);
  assert.equal(lib.buildWatchedFilesParams([{ uri: 'file:///tmp/a.yom', type: 2 }], -1), null);
  assert.deepEqual(lib.WATCHED_FILE_GLOB_PATTERNS, ['**/*.yom', '**/yom.toml']);
  assert.equal(lib.isWatchedFileUri('file:///tmp/app/src/main.yom'), true);
  assert.equal(lib.isWatchedFileUri('file:///tmp/app/yom.toml'), true);
  assert.equal(lib.isWatchedFileUri('file:///tmp/app/src/main.txt'), false);
  assert.equal(lib.isWatchedFileUri('untitled:Untitled-1'), false);

  const reply = {
    versionAtStart: 2,
    currentVersion: 2,
    generationAtStart: 4,
    currentGeneration: 4,
    isOpen: true,
    isReady: true,
    workspaceIsTrusted: true,
    isCancellationRequested: false,
  };
  assert.equal(lib.isLspReplyCurrent(reply), true);
  // Dependency-only change: version unchanged, generation moved.
  assert.equal(lib.isLspReplyCurrent({ ...reply, currentGeneration: 5 }), false);
  assert.equal(lib.isLspReplyCurrent({ ...reply, currentVersion: 3 }), false);
  assert.equal(lib.isLspReplyCurrent({ ...reply, isOpen: false }), false);
  assert.equal(lib.isLspReplyCurrent({ ...reply, isReady: false }), false);
  assert.equal(lib.isLspReplyCurrent({ ...reply, workspaceIsTrusted: false }), false);
  assert.equal(lib.isLspReplyCurrent({ ...reply, isCancellationRequested: true }), false);
  // Legacy callers without a captured generation keep the
  // version-only behaviour.
  assert.equal(
    lib.isLspReplyCurrent({ ...reply, generationAtStart: undefined, currentGeneration: 9 }),
    true
  );
});

test('revoked grants reject replies, diagnostics and edits before shutdown completes', async () => {
  const { client, received, children, diagnostics } = makeFakeLsp((msg) =>
    msg.method === 'shutdown' ? 'handled' : undefined
  );
  await client.start('yom', { trustedRoots: ['file:///tmp/app'] });
  const uri = 'file:///tmp/app/main.yom';
  client.syncDocument({ uri, version: 1, text: 'original' });
  const pending = client.request('textDocument/hover', { textDocument: { uri } });
  await waitUntil(() => received.some(m => m.method === 'textDocument/hover'), 'hover');
  const stop = client.stop();
  assert.equal(client.syncDocument({ uri, version: 2, text: 'edit' }), false);
  await waitUntil(() => received.some(m => m.method === 'shutdown'), 'shutdown');
  const respond = (method, result) => children[0].sendMessage({
    jsonrpc: '2.0', id: received.find(m => m.method === method).id, result,
  });
  respond('textDocument/hover', { contents: 'stale' });
  children[0].sendMessage({
    jsonrpc: '2.0', method: 'textDocument/publishDiagnostics',
    params: { uri, version: 1, diagnostics: [{ message: 'stale' }] },
  });
  respond('shutdown', null);
  await stop;
  assert.equal(await pending, undefined);
  assert.deepEqual(diagnostics, []);
});

test('rootUri alone never grants project reads', async () => {
  const { client, received } = makeFakeLsp();
  await client.start('yom', { rootUri: 'file:///tmp/project' });
  const init = received.find((m) => m.method === 'initialize');
  assert.deepEqual(init.params.initializationOptions.yom.trustedRoots, []);
  await client.stop();
});

test('LSP client initializes with filtered trustedRoots and stamps every project notification', async () => {
  const { client, received } = makeFakeLsp();
  const appUri = 'file:///tmp/project%20workspace';
  const caps = await client.start('yom', {
    rootUri: appUri,
    trustedRoots: [appUri, 'file://server/share/app'],
    workspaceFolders: [
      { uri: appUri, name: 'app' },
      { uri: 'vscode-remote://ssh-host/tmp/remote', name: 'remote' },
      { uri: 'file://server/share/app', name: 'network' },
    ],
    clientVersion: 'test',
  });
  assert.ok(caps, 'initialize returned capabilities');
  const init = received.find((m) => m.method === 'initialize');
  assert.deepEqual(init.params.initializationOptions, {
    yom: { trustedRoots: [appUri] },
  });
  assert.equal(
    init.params.capabilities.workspace.didChangeWatchedFiles.dynamicRegistration,
    true
  );
  assert.equal(client.yomGeneration, 0, 'no generation supplied before the first sync');

  const uri = 'file:///tmp/project%20workspace/src/main.yom';
  const depUri = 'file:///tmp/arithmetic/src/lib.yom';
  client.syncDocument({ uri, languageId: 'yom', version: 1, text: 'v1' });
  assert.equal(client.yomGeneration, 1);
  client.syncDocument({ uri, languageId: 'yom', version: 1, text: 'same-version rewrite' });
  assert.equal(client.yomGeneration, 1, 'a no-op sync supplies no new generation');
  client.syncDocument({ uri, languageId: 'yom', version: 2, text: 'v2' });
  assert.equal(client.yomGeneration, 2);

  // Watched files: valid changes are reported with the next
  // generation; invalid or empty batches bump nothing.
  assert.equal(
    client.didChangeWatchedFiles([
      { uri: depUri, type: lib.FILE_CHANGE_CHANGED },
      { uri: 'vscode-remote://host/tmp/lib.yom', type: 2 },
      { uri: depUri, type: 9 },
    ]),
    true
  );
  assert.equal(client.yomGeneration, 3);
  const watched = received[received.length - 1];
  assert.equal(watched.method, 'workspace/didChangeWatchedFiles');
  assert.deepEqual(watched.params, {
    changes: [{ uri: depUri, type: 2 }],
    yomGeneration: 3,
  });
  assert.equal(client.didChangeWatchedFiles([]), false);
  assert.equal(client.didChangeWatchedFiles([{ uri: depUri, type: 9 }]), false);
  assert.equal(client.yomGeneration, 3, 'empty batches do not bump the generation');

  client.closeDocument(uri);
  assert.equal(client.yomGeneration, 4, 'didClose supplies the next generation');
  const close = received[received.length - 1];
  assert.equal(close.method, 'textDocument/didClose');
  assert.equal(close.params.yomGeneration, 4);
  assert.equal(client.closeDocument(uri), false);
  assert.equal(client.yomGeneration, 4, 'a duplicate close supplies nothing');

  // A restart is a fresh connection: generations start again at 1
  // and the new initialize re-grants only what it is given now.
  const restartedCaps = await client.restart('yom', { workspaceFolders: null });
  assert.ok(restartedCaps, 'restart returned capabilities');
  assert.equal(client.yomGeneration, 0);
  const inits = received.filter((m) => m.method === 'initialize');
  assert.equal(inits.length, 2);
  assert.deepEqual(inits[1].params.initializationOptions, { yom: { trustedRoots: [] } });
  client.syncDocument({ uri, languageId: 'yom', version: 1, text: 'v1' });
  assert.equal(client.yomGeneration, 1);
  assert.equal(
    received[received.length - 1].params.yomGeneration,
    1,
    'first sync on the new connection is generation 1 again'
  );
  await client.stop();
});

test('a dependency watched-file change invalidates an in-flight reply for an unchanged document', async () => {
  const uri = 'file:///tmp/app/src/main.yom';
  const depUri = 'file:///tmp/app/src/lib.yom';
  const document = makeLspDocument(uri, 'import lib\n\nfn main():\n    print(lib.value())\n', 1);
  let held = null;
  const harness = loadExtensionHarness({
    textDocuments: [document],
    onMessage(msg, child) {
      if (msg.method === 'textDocument/completion') {
        held = { msg, child };
        return 'handled';
      }
      return undefined;
    },
  });
  await waitUntil(
    () => harness.received.some((m) => m.method === 'textDocument/didOpen'),
    'didOpen for the importer'
  );
  const token = {
    isCancellationRequested: false,
    onCancellationRequested: () => ({ dispose() {} }),
  };
  const pending = harness
    .providers.get('completion')
    .provideCompletionItems(document, { line: 3, character: 12 }, token, {});
  await waitUntil(() => held !== null, 'completion request');
  // The dependency changes on disk; the importer's own document
  // version never moves, so only the generation guard can catch
  // this reply as stale.
  harness.fireWatched('**/*.yom', depUri, lib.FILE_CHANGE_CHANGED);
  await waitUntil(
    () => harness.received.some((m) => m.method === 'workspace/didChangeWatchedFiles'),
    'watched-files notification'
  );
  const watched = harness.received.find((m) => m.method === 'workspace/didChangeWatchedFiles');
  assert.deepEqual(watched.params.changes, [{ uri: depUri, type: 2 }]);
  assert.equal(typeof watched.params.yomGeneration, 'number');
  held.child.sendMessage({
    jsonrpc: '2.0',
    id: held.msg.id,
    result: [{ label: 'stale-after-dependency-change' }],
  });
  assert.deepEqual(await pending, [], 'reply computed before the dependency change is discarded');
  assert.ok(
    harness.logs.some((line) => line.includes('Discarded a stale textDocument/completion reply'))
  );
  await harness.deactivate();
});

test('generation-echoed diagnostics apply only at the latest generation; unversioned ones still apply', async () => {
  const uri = 'file:///tmp/app/src/main.yom';
  const depUri = 'file:///tmp/app/src/lib.yom';
  const document = makeLspDocument(uri, 'fn main():\n', 1);
  const harness = loadExtensionHarness({ textDocuments: [document] });
  await waitUntil(
    () => harness.received.some((m) => m.method === 'textDocument/didOpen'),
    'didOpen'
  );
  const home = harness.children[0];
  const crlfDiag = (message, extra) => ({
    range: { start: { line: 0, character: 0 }, end: { line: 0, character: 1 } },
    severity: 1,
    code: 'E2002',
    source: 'yom',
    message,
    ...extra,
  });
  const publish = (params) =>
    home.sendMessage({
      jsonrpc: '2.0',
      method: 'textDocument/publishDiagnostics',
      params: { uri, version: 1, ...params },
    });
  // Generation 0 was never the latest supplied generation (the
  // didOpen supplied 1): discarded despite the matching version.
  publish({ diagnostics: [crlfDiag('never-supplied generation')], yomGeneration: 0 });
  await tick();
  assert.equal(harness.diagnosticMap.has(uri), false, 'unknown-generation diagnostics discarded');
  // The latest generation applies.
  publish({ diagnostics: [crlfDiag('current generation')], yomGeneration: 1 });
  await waitUntil(
    () => (harness.diagnosticMap.get(uri) || []).length === 1,
    'current-generation diagnostics'
  );
  assert.equal(harness.diagnosticMap.get(uri)[0].message, 'current generation');

  // A dependency change bumps the generation; the previous echo is
  // now stale and must not overwrite the shown diagnostics.
  harness.fireWatched('**/*.yom', depUri, lib.FILE_CHANGE_CHANGED);
  await waitUntil(
    () => harness.received.some((m) => m.method === 'workspace/didChangeWatchedFiles'),
    'watched-files notification'
  );
  const latest = harness.received.find((m) => m.method === 'workspace/didChangeWatchedFiles')
    .params.yomGeneration;
  assert.ok(latest > 1, 'watched change advanced the generation');
  publish({ diagnostics: [crlfDiag('stale after dependency change')], yomGeneration: 1 });
  await tick(60);
  assert.equal(
    harness.diagnosticMap.get(uri)[0].message,
    'current generation',
    'pre-change diagnostics do not overwrite newer state'
  );
  publish({ diagnostics: [], yomGeneration: latest });
  await waitUntil(
    () => (harness.diagnosticMap.get(uri) || []).length === 0,
    'diagnostics cleared at the latest generation'
  );

  // Old-server compatibility: an unversioned echo-free
  // notification at the snapshot version still applies.
  publish({ diagnostics: [crlfDiag('unversioned legacy')] });
  await waitUntil(
    () => (harness.diagnosticMap.get(uri) || []).length === 1,
    'unversioned diagnostics'
  );
  assert.equal(harness.diagnosticMap.get(uri)[0].message, 'unversioned legacy');
  await harness.deactivate();
});

test('edits during overlapping folder changes cannot install superseded grants', async () => {
  const document = makeLspDocument('file:///tmp/a/main.yom', 'fn main():\n', 1);
  const folders = ['a', 'b', 'c'].map(name => makeWorkspaceFolderSpec(`file:///tmp/${name}`, name));
  let release;
  const harness = loadExtensionHarness({
    textDocuments: [document],
    workspaceFolders: [folders[0]],
    onMessage(msg, server) {
      if (msg.method === 'shutdown' && !release) {
        release = () => server.sendMessage({ jsonrpc: '2.0', id: msg.id, result: null });
        return 'handled';
      }
    },
  });
  const messages = method => harness.received.filter(m => m.method === method);
  await waitUntil(() => messages('textDocument/didOpen').length === 1, 'initial open');
  for (const index of [1, 2]) {
    harness.setWorkspaceFolders([folders[index]]);
    harness.fire('workspaceFolders', { added: [folders[index]], removed: [folders[index - 1]] });
    await waitUntil(() => !!release, 'delayed shutdown');
    harness.fire('change', { document, contentChanges: [{ text: 'edit' }] });
  }
  release();
  await waitUntil(() => messages('textDocument/didOpen').length === 2, 'replayed open');
  assert.deepEqual(messages('initialize').map(m => m.params.initializationOptions.yom.trustedRoots),
    [['file:///tmp/a'], ['file:///tmp/c']]);
  await harness.deactivate();
});

test('changing workspace folders restarts the server with fresh trusted roots and replays buffers', async () => {
  const uri = 'file:///tmp/app-a/src/main.yom';
  const document = makeLspDocument(uri, 'fn main():\n', 1);
  const folderA = makeWorkspaceFolderSpec('file:///tmp/app-a', 'app-a');
  const folderB = makeWorkspaceFolderSpec('file:///tmp/app-b', 'app-b');
  const harness = loadExtensionHarness({
    textDocuments: [document],
    workspaceFolders: [folderA],
  });
  await waitUntil(
    () => harness.received.some((m) => m.method === 'initialize'),
    'initial initialize'
  );
  await waitUntil(
    () => harness.received.some((m) => m.method === 'textDocument/didOpen'),
    'initial didOpen'
  );
  const firstInit = harness.received.find((m) => m.method === 'initialize');
  assert.deepEqual(firstInit.params.initializationOptions.yom.trustedRoots, [
    'file:///tmp/app-a',
  ]);

  harness.setWorkspaceFolders([folderB]);
  harness.fire('workspaceFolders', { added: [folderB], removed: [folderA] });
  await waitUntil(
    () => harness.received.filter((m) => m.method === 'initialize').length === 2,
    'restart initialize after folder change'
  );
  const secondInit = harness.received.filter((m) => m.method === 'initialize')[1];
  assert.deepEqual(secondInit.params.initializationOptions.yom.trustedRoots, [
    'file:///tmp/app-b',
  ]);
  // The old connection was shut down, not left running with the
  // old grants, and the open buffer was replayed onto the new one.
  assert.ok(harness.received.some((m) => m.method === 'shutdown'), 'old server was stopped');
  const secondInitIndex = harness.received.indexOf(secondInit);
  await waitUntil(
    () =>
      harness.received
        .slice(secondInitIndex)
        .some((m) => m.method === 'textDocument/didOpen' && m.params.textDocument.uri === uri),
    'buffer replayed after folder-change restart'
  );
  assert.equal(harness.children.length, 2, 'exactly one replacement server was spawned');
  await harness.deactivate();
});

test('extension wires trusted roots, folder restart, and watched files without a shell', () => {
  const source = fs.readFileSync(path.join(EXT_ROOT, 'src/extension.js'), 'utf8');
  const lspSource = fs.readFileSync(path.join(EXT_ROOT, 'src/lsp.js'), 'utf8');
  for (const needle of [
    'trustedRootsForCurrentWorkspace',
    'restartLspForWorkspaceChange',
    'onDidChangeWorkspaceFolders',
    'createFileSystemWatcher',
    'registerWatchedFileWatchers',
    'didChangeWatchedFiles',
    'isLspReplyCurrent',
    'yomGeneration',
  ]) {
    assert.ok(source.includes(needle), `extension.js wires ${needle}`);
  }
  for (const needle of [
    'initializationOptions',
    'trustedRoots',
    'workspace/didChangeWatchedFiles',
    'yomGeneration',
    'didChangeWatchedFiles',
  ]) {
    assert.ok(lspSource.includes(needle), `lsp.js wires ${needle}`);
  }
  // No user setting may grant roots: the grant derives from the
  // workspace folders alone (see trustedRootsForCurrentWorkspace).
  assert.ok(!source.includes("getConfiguration('yom').get('trustedRoots')"));
  assert.ok(!source.includes('trustedRootsFromFolders(vscode.workspace.getConfiguration'));
});
