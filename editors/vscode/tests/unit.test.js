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
      getConfiguration: () => ({ inspect: () => ({}) }),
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
