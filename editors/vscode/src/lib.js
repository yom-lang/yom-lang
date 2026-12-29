'use strict';

// Pure helpers for the Yom VS Code extension.
//
// This module must not require the `vscode` module: the unit tests
// (tests/unit.test.js) load it in plain Node.js. Everything here is
// deterministic string/path logic so it can be checked without an
// editor host.

const crypto = require('crypto');
const path = require('path');
const { StringDecoder } = require('string_decoder');

const SCHEMA_VERSION = 1;
const SEVERITIES = new Set(['error', 'warning', 'note']);
const DEFAULT_COMMAND_TIMEOUT_MS = 120000;

// ---------------------------------------------------------------------------
// UTF-8 byte offsets -> zero-based line / UTF-16 character positions
//
// The compiler reports spans as half-open UTF-8 byte offsets
// (docs/DIAGNOSTICS.md). VS Code positions count UTF-16 code units in a
// line, so a span inside a string such as print("é😀") does not shift by
// the number of Unicode scalar values: é is 2 UTF-8 bytes / 1 UTF-16
// unit and 😀 is 4 UTF-8 bytes / 2 UTF-16 units (a surrogate pair).
// ---------------------------------------------------------------------------

function utf16IndexFromByteOffset(text, byteOffset) {
  if (typeof byteOffset !== 'number' || !Number.isFinite(byteOffset)) {
    throw new TypeError('byte offset must be a finite number');
  }
  const target = Math.max(0, Math.floor(byteOffset));
  let bytePos = 0;
  let index = 0;
  for (const ch of text) {
    const len = Buffer.byteLength(ch, 'utf8');
    if (target < bytePos + len) {
      // Start of this character, or strictly inside its multi-byte
      // encoding. Compiler spans start on character boundaries; an
      // offset inside a character is clamped to the character start
      // rather than guessing.
      return index;
    }
    bytePos += len;
    index += ch.length;
  }
  // At or beyond the end of the text.
  return text.length;
}

function positionFromUtf16Index(text, utf16Index) {
  const target = Math.max(0, Math.min(utf16Index, text.length));
  let line = 0;
  let lineStart = 0;
  for (let i = 0; i < target; i += 1) {
    const ch = text[i];
    if (ch === '\r') {
      line += 1;
      if (i + 1 < target && text[i + 1] === '\n') {
        i += 1;
      }
      lineStart = i + 1;
    } else if (ch === '\n') {
      line += 1;
      lineStart = i + 1;
    }
  }
  return { line, character: Math.max(0, target - lineStart) };
}

function byteOffsetToPosition(text, byteOffset) {
  return positionFromUtf16Index(text, utf16IndexFromByteOffset(text, byteOffset));
}

function rangeFromSpan(text, start, end) {
  const safeStart = Math.max(0, Math.floor(start));
  const safeEnd = Math.max(safeStart, Math.floor(end));
  const startIndex = utf16IndexFromByteOffset(text, safeStart);
  let endIndex = utf16IndexFromByteOffset(text, safeEnd);
  if (safeEnd === safeStart && endIndex === startIndex && startIndex < text.length) {
    // A zero-width span has no visible squiggle in the editor. Widen it
    // by one character (never across a line break) so it can be seen;
    // an empty span at end of file stays zero-width.
    const ch = text[startIndex];
    if (ch !== '\n' && ch !== '\r') {
      const cp = text.codePointAt(startIndex);
      endIndex = startIndex + (cp > 0xffff ? 2 : 1);
    }
  }
  return {
    start: positionFromUtf16Index(text, startIndex),
    end: positionFromUtf16Index(text, endIndex),
  };
}

// ---------------------------------------------------------------------------
// Schema-version-1 check JSON (docs/DIAGNOSTICS.md)
// ---------------------------------------------------------------------------

function invalidJson(message) {
  return new Error(`Invalid Yom check JSON: ${message}`);
}

function validateSpan(span, where) {
  if (span === null || span === undefined) {
    return null;
  }
  if (typeof span !== 'object' || Array.isArray(span)) {
    throw invalidJson(`${where} span must be an object or null`);
  }
  if (typeof span.file !== 'string') {
    throw invalidJson(`${where} span.file must be a string`);
  }
  if (!Number.isInteger(span.start) || span.start < 0) {
    throw invalidJson(`${where} span.start must be a non-negative integer`);
  }
  if (!Number.isInteger(span.end) || span.end < span.start) {
    throw invalidJson(`${where} span.end must be an integer >= span.start`);
  }
  return { file: span.file, start: span.start, end: span.end };
}

function parseCheckJson(stdoutText) {
  let envelope;
  try {
    envelope = JSON.parse(stdoutText);
  } catch (err) {
    throw invalidJson(`not valid JSON (${err.message})`);
  }
  if (envelope === null || typeof envelope !== 'object' || Array.isArray(envelope)) {
    throw invalidJson('top level must be a JSON object');
  }
  if (envelope.schema_version !== SCHEMA_VERSION) {
    throw invalidJson(
      `unsupported schema_version ${JSON.stringify(envelope.schema_version)} (expected ${SCHEMA_VERSION})`
    );
  }
  if (!Array.isArray(envelope.diagnostics)) {
    throw invalidJson('diagnostics must be an array');
  }
  return envelope.diagnostics.map((diagnostic, i) => {
    const where = `diagnostics[${i}]`;
    if (diagnostic === null || typeof diagnostic !== 'object' || Array.isArray(diagnostic)) {
      throw invalidJson(`${where} must be an object`);
    }
    if (typeof diagnostic.code !== 'string' || diagnostic.code.length === 0) {
      throw invalidJson(`${where}.code must be a non-empty string`);
    }
    if (!SEVERITIES.has(diagnostic.severity)) {
      throw invalidJson(`${where}.severity must be one of error, warning, note`);
    }
    if (typeof diagnostic.message !== 'string') {
      throw invalidJson(`${where}.message must be a string`);
    }
    const relatedRaw = diagnostic.related === undefined ? [] : diagnostic.related;
    const fixesRaw = diagnostic.fixes === undefined ? [] : diagnostic.fixes;
    if (!Array.isArray(relatedRaw)) {
      throw invalidJson(`${where}.related must be an array`);
    }
    if (!Array.isArray(fixesRaw)) {
      throw invalidJson(`${where}.fixes must be an array`);
    }
    const related = relatedRaw.map((entry, j) => {
      if (entry === null || typeof entry !== 'object' || Array.isArray(entry)) {
        throw invalidJson(`${where}.related[${j}] must be an object`);
      }
      if (typeof entry.message !== 'string') {
        throw invalidJson(`${where}.related[${j}].message must be a string`);
      }
      return {
        message: entry.message,
        span: validateSpan(entry.span, `${where}.related[${j}]`),
      };
    });
    const fixes = fixesRaw.map((entry, j) => {
      if (entry === null || typeof entry !== 'object' || Array.isArray(entry)) {
        throw invalidJson(`${where}.fixes[${j}] must be an object`);
      }
      if (typeof entry.message !== 'string') {
        throw invalidJson(`${where}.fixes[${j}].message must be a string`);
      }
      if (typeof entry.replacement !== 'string') {
        throw invalidJson(`${where}.fixes[${j}].replacement must be a string`);
      }
      if (typeof entry.applicability !== 'string' || entry.applicability.length === 0) {
        throw invalidJson(`${where}.fixes[${j}].applicability must be a non-empty string`);
      }
      const fixSpan = validateSpan(entry.span, `${where}.fixes[${j}]`);
      if (fixSpan === null) {
        throw invalidJson(`${where}.fixes[${j}].span must be an object`);
      }
      return {
        message: entry.message,
        span: fixSpan,
        replacement: entry.replacement,
        applicability: entry.applicability,
      };
    });
    return {
      code: diagnostic.code,
      severity: diagnostic.severity,
      message: diagnostic.message,
      span: validateSpan(diagnostic.span, where),
      related,
      fixes,
    };
  });
}

// ---------------------------------------------------------------------------
// Mapping compiler diagnostics onto one document
// ---------------------------------------------------------------------------

function normalizePathForCompare(p, platform) {
  const platformName = platform || process.platform;
  const value = String(p === null || p === undefined ? '' : p);
  if (platformName !== 'win32') {
    // POSIX: a backslash is an ordinary filename character and case
    // is significant, so paths compare exactly. Converting '\' to
    // '/' here would conflate two distinct files such as
    // "/tmp/a\b.yom" (one file) and "/tmp/a/b.yom" (a subdirectory).
    return value;
  }
  // Windows: '/' and '\' are both separators and paths (drive-letter
  // and UNC alike) compare case-insensitively. Duplicate separators
  // collapse so "C:\\a" and "C:/a" (and "\\server\share" versus
  // "//server/share") compare equal. A Windows filename can never
  // contain a backslash, so this folding cannot conflate files.
  const slashed = value.replace(/\\/g, '/').replace(/\/{2,}/g, '/');
  return slashed.toLowerCase();
}

function spanBelongsToSource(span, sourcePath, platform) {
  if (span === null || span === undefined) {
    return true;
  }
  if (span.file === '<unknown>') {
    return true;
  }
  if (sourcePath === null || sourcePath === undefined) {
    return true;
  }
  return (
    normalizePathForCompare(span.file, platform) ===
    normalizePathForCompare(sourcePath, platform)
  );
}

function mapDiagnostics(text, diagnostics, sourcePath, platform) {
  const mapped = [];
  let skippedCount = 0;
  for (const diagnostic of diagnostics) {
    if (!spanBelongsToSource(diagnostic.span, sourcePath, platform)) {
      // A diagnostic for a different file must never be drawn in this
      // document. The caller logs the count.
      skippedCount += 1;
      continue;
    }
    const range = diagnostic.span
      ? rangeFromSpan(text, diagnostic.span.start, diagnostic.span.end)
      : rangeFromSpan(text, 0, 0);
    const related = [];
    for (const entry of diagnostic.related || []) {
      if (!spanBelongsToSource(entry.span, sourcePath, platform)) {
        continue;
      }
      related.push({
        message: entry.message,
        range: entry.span
          ? rangeFromSpan(text, entry.span.start, entry.span.end)
          : rangeFromSpan(text, 0, 0),
      });
    }
    const fixes = [];
    for (const entry of diagnostic.fixes || []) {
      if (!spanBelongsToSource(entry.span, sourcePath, platform)) {
        continue;
      }
      fixes.push({
        message: entry.message,
        range: rangeFromSpan(text, entry.span.start, entry.span.end),
        replacement: entry.replacement,
        applicability: entry.applicability,
      });
    }
    mapped.push({
      code: diagnostic.code,
      severity: diagnostic.severity,
      message: diagnostic.message,
      range,
      related,
      fixes,
    });
  }
  return { diagnostics: mapped, skippedCount };
}

// ---------------------------------------------------------------------------
// Executable resolution: user settings only, never workspace settings
//
// `inspect` is the result of Configuration.inspect('cliPath'): each scope
// is reported separately so this policy can ignore workspace values even
// if a hand-edited settings file puts one there (the package.json
// declaration also scopes the setting to machine settings).
// ---------------------------------------------------------------------------

function resolveCliPath(inspect, isTrusted, platform) {
  const ignoredWorkspace = Boolean(
    inspect &&
      (inspect.workspaceValue !== undefined || inspect.workspaceFolderValue !== undefined)
  );
  if (!isTrusted) {
    return {
      ok: false,
      reason: 'untrusted-workspace',
      ignoredWorkspace,
      message:
        'Yom commands are disabled in an untrusted workspace. Trust this workspace to run the Yom CLI.',
    };
  }
  const describeValue = (candidate) => {
    try {
      const described = JSON.stringify(candidate);
      return described === undefined ? String(candidate) : described;
    } catch (ignored) {
      return String(candidate);
    }
  };
  const globalValue = inspect ? inspect.globalValue : undefined;
  // yom.cliPath is machine-scoped: VS Code reports a value written
  // to user/machine settings as machineValue, not globalValue.
  // Both are user-controlled scopes, so either is honoured (the
  // global value wins when both are set); workspace values above
  // remain ignored.
  const machineValue = inspect ? inspect.machineValue : undefined;
  for (const candidate of [globalValue, machineValue]) {
    if (candidate !== undefined && candidate !== null && typeof candidate !== 'string') {
      return {
        ok: false,
        reason: 'invalid-setting',
        ignoredWorkspace,
        message:
          'The yom.cliPath user setting must be a string path to the yom executable ' +
          `(got ${describeValue(candidate)}). Fix it in your user settings; no other executable was run.`,
      };
    }
  }
  const preferred = [globalValue, machineValue].find(
    (candidate) => typeof candidate === 'string' && candidate.trim() !== ''
  );
  const trimmed = typeof preferred === 'string' ? preferred.trim() : '';
  const executable = trimmed === '' ? 'yom' : trimmed;
  const source = trimmed === '' ? 'path-default' : 'user-setting';
  if (executable.includes('\0')) {
    return {
      ok: false,
      reason: 'invalid-setting',
      ignoredWorkspace,
      message:
        'The yom.cliPath user setting contains a NUL character ' +
        `(${describeValue(executable)}). Fix it in your user settings; no other executable was run.`,
    };
  }
  if (executable === '.' || executable === '..') {
    return {
      ok: false,
      reason: 'invalid-setting',
      ignoredWorkspace,
      message:
        'The yom.cliPath user setting must name the yom executable, not a directory ' +
        `(${describeValue(executable)}). Fix it in your user settings; no other executable was run.`,
    };
  }
  // Only the host platform's separator makes a value path-like:
  // on POSIX a backslash is an ordinary filename character and a
  // bare name containing one is a legitimate PATH lookup, while
  // on Windows it is a separator and must be absolute.
  const platformName = platform || process.platform;
  const hasSeparator =
    platformName === 'win32'
      ? executable.includes('/') || executable.includes('\\')
      : executable.includes('/');
  // Absolute means absolute for the target platform, so a Windows
  // override validates the same way when unit-tested on POSIX.
  const isAbsolute =
    platformName === 'win32'
      ? path.win32.isAbsolute(executable)
      : path.posix.isAbsolute(executable);
  if (hasSeparator && !isAbsolute) {
    return {
      ok: false,
      reason: 'relative-path',
      ignoredWorkspace,
      message:
        `The yom.cliPath user setting ${describeValue(executable)} looks like a relative path. ` +
        'Use an absolute path, or a bare command name such as "yom" to search PATH. ' +
        'Fix it in your user settings; no other executable was run.',
    };
  }
  return { ok: true, executable, source, ignoredWorkspace };
}

// ---------------------------------------------------------------------------
// Windows CLI discovery for a stale PATH.
//
// A desktop-launched editor can inherit a PATH from before Yom was
// installed, so bare "yom" fails even though the per-user install at
// %LOCALAPPDATA%\Programs\Yom\bin\yom.exe exists. Discovery order on
// Windows for a bare command name is therefore:
//   1. an explicit trusted user setting (absolute path, unchanged),
//   2. a normal PATH lookup (absolute directories only),
//   3. only for the no-override default, the documented per-user
//      install location above.
// There is deliberately no workspace or current-directory fallback:
// relative PATH entries are skipped, and a bare name is never handed
// to spawn on Windows (the OS search could consult the working
// directory). Workspace settings are ignored upstream in
// resolveCliPath and never consulted here.
// ---------------------------------------------------------------------------

function windowsFallbackCandidate(envLike, platform) {
  const platformName = platform || process.platform;
  if (platformName !== 'win32') {
    return null;
  }
  const env = envLike || {};
  const localAppData =
    typeof env.LOCALAPPDATA === 'string' ? env.LOCALAPPDATA.trim() : '';
  if (localAppData === '' || localAppData.includes('\0')) {
    return null;
  }
  if (!path.win32.isAbsolute(localAppData)) {
    // A relative LOCALAPPDATA would resolve against the process
    // working directory, which must never act as an install source.
    return null;
  }
  return path.win32.join(localAppData, 'Programs', 'Yom', 'bin', 'yom.exe');
}

function parsePathext(pathextValue) {
  const raw =
    typeof pathextValue === 'string' && pathextValue.trim() !== ''
      ? pathextValue
      : '.COM;.EXE;.BAT;.CMD';
  const extensions = [];
  for (const part of raw.split(';')) {
    const trimmed = part.trim();
    if (trimmed === '') {
      continue;
    }
    const withDot = trimmed.startsWith('.') ? trimmed : `.${trimmed}`;
    // Batch/cmd shims cannot be spawned without a shell (which this
    // extension never uses), so they are never discovery candidates.
    const lower = withDot.toLowerCase();
    if (lower === '.bat' || lower === '.cmd') {
      continue;
    }
    extensions.push(withDot);
  }
  return extensions.length > 0 ? extensions : ['.EXE'];
}

function findOnWindowsPath(pathEnv, name, pathextValue, exists) {
  if (typeof name !== 'string' || name === '' || typeof exists !== 'function') {
    return null;
  }
  if (name.includes('\0')) {
    return null;
  }
  const extensions = parsePathext(pathextValue);
  const lowerName = name.toLowerCase();
  const suffixes = extensions.filter((ext) => !lowerName.endsWith(ext.toLowerCase()));
  for (const dir of String(pathEnv || '').split(';')) {
    if (dir.trim() === '' || dir.includes('\0')) {
      continue;
    }
    if (!path.win32.isAbsolute(dir)) {
      // Relative PATH entries resolve against the working directory;
      // they are not a trusted PATH location.
      continue;
    }
    const candidates = suffixes.map((ext) => path.win32.join(dir, name + ext));
    candidates.push(path.win32.join(dir, name));
    for (const candidate of candidates) {
      if (exists(candidate)) {
        return candidate;
      }
    }
  }
  return null;
}

function missingCliHint(platform, source, fallbackCandidate) {
  if ((platform || process.platform) !== 'win32') {
    return '';
  }
  if (source !== 'path-default') {
    // The executable already named in the main message is the user's
    // explicit choice; never suggest silently running another one.
    return '';
  }
  if (typeof fallbackCandidate === 'string' && fallbackCandidate !== '') {
    return (
      ` A per-user install at "${fallbackCandidate}" was also not found. ` +
      'Install Yom so that path exists (or add its bin folder to PATH and restart the editor), ' +
      'or set yom.cliPath in your user settings to the full path of the yom executable.'
    );
  }
  return (
    ' Install Yom per-user (so %LOCALAPPDATA%\\Programs\\Yom\\bin\\yom.exe exists), ' +
    'add its bin folder to PATH and restart the editor, ' +
    'or set yom.cliPath in your user settings to the full path of the yom executable.'
  );
}

function envPathValue(env) {
  if (!env || typeof env !== 'object') {
    return '';
  }
  if (typeof env.PATH === 'string') {
    return env.PATH;
  }
  return typeof env.Path === 'string' ? env.Path : '';
}

// Turns a resolveCliPath result into the executable to spawn.
// `exists` is injected so the policy is testable without a real
// filesystem. On Windows a bare name is resolved to an absolute PATH
// hit or (for the default only) the per-user install; when neither
// exists spawnErrorCode is 'ENOENT' and the caller must not spawn a
// bare name at all. An explicit user setting is never silently
// replaced by the fallback: absolute values pass through unchanged
// and bare values only ever resolve through PATH.
function prepareExecutablePath(resolved, options) {
  const opts = options || {};
  const platformName = opts.platform || process.platform;
  const env = opts.env || {};
  const exists = typeof opts.exists === 'function' ? opts.exists : () => false;
  if (!resolved || typeof resolved.executable !== 'string' || resolved.executable === '') {
    return {
      executable: 'yom',
      source: 'path-default',
      spawnErrorCode: null,
      missingHint: '',
      usedFallback: false,
    };
  }
  const executable = resolved.executable;
  const source = resolved.source || 'path-default';
  if (platformName !== 'win32') {
    return { executable, source, spawnErrorCode: null, missingHint: '', usedFallback: false };
  }
  const hasSeparator = executable.includes('/') || executable.includes('\\');
  if (hasSeparator) {
    return { executable, source, spawnErrorCode: null, missingHint: '', usedFallback: false };
  }
  const onPath = findOnWindowsPath(envPathValue(env), executable, env.PATHEXT, exists);
  if (onPath !== null) {
    return { executable: onPath, source, spawnErrorCode: null, missingHint: '', usedFallback: false };
  }
  const fallback = windowsFallbackCandidate(env, 'win32');
  if (source === 'path-default' && fallback !== null && exists(fallback)) {
    return {
      executable: fallback,
      source: 'windows-install-fallback',
      spawnErrorCode: null,
      missingHint: '',
      usedFallback: true,
    };
  }
  return {
    executable,
    source,
    spawnErrorCode: 'ENOENT',
    missingHint: missingCliHint('win32', source, fallback),
    usedFallback: false,
  };
}

// ---------------------------------------------------------------------------
// CLI argv construction. Arguments are always a separate argv array for
// spawn with no shell, so a source path containing spaces (or shell
// metacharacters) stays a single argument.
// ---------------------------------------------------------------------------

function assertUsablePath(value, what) {
  if (typeof value !== 'string' || value.length === 0 || value.includes('\0')) {
    throw new TypeError(`${what} must be a non-empty path string`);
  }
}

function buildArgv(kind, sourcePath, options) {
  assertUsablePath(sourcePath, 'source path');
  const opts = options || {};
  switch (kind) {
    case 'check':
      return ['check', '--json', sourcePath];
    case 'run':
      return ['run', sourcePath];
    case 'test':
      return ['test', sourcePath];
    case 'build': {
      assertUsablePath(opts.outputPath, 'build output path');
      return ['build', '-o', opts.outputPath, sourcePath];
    }
    default:
      throw new Error(`unknown Yom command kind: ${String(kind)}`);
  }
}

function buildOutputPath(sourcePath, baseDir, platform) {
  assertUsablePath(sourcePath, 'source path');
  assertUsablePath(baseDir, 'build base directory');
  const base = path.basename(sourcePath);
  const stem = base.replace(/\.yom$/i, '') || 'program';
  const suffix = platform === 'win32' ? '.exe' : '';
  // Two sources with the same stem in different directories must
  // not collide on one output path, so the file name carries a
  // short digest of the full resolved source path. It is stable
  // for a given source path across runs on the same machine.
  const digest = crypto
    .createHash('sha256')
    .update(path.resolve(sourcePath))
    .digest('hex')
    .slice(0, 8);
  return path.join(baseDir, 'target', 'yom-vscode', `${stem}-${digest}${suffix}`);
}

function timeoutMsFromSeconds(value) {
  const n = Number(value);
  if (!Number.isFinite(n)) {
    return DEFAULT_COMMAND_TIMEOUT_MS;
  }
  const clamped = Math.min(3600, Math.max(1, n));
  return Math.round(clamped * 1000);
}

function isFileUriScheme(scheme) {
  return scheme === 'file';
}

// Whether an automatic (save- or trust-grant-triggered) check may
// run for a document. The CLI reads the file on disk, so its
// byte-offset diagnostics are only meaningful against the saved
// text: a dirty buffer, a non-file scheme, a non-Yom document, or
// checkOnSave disabled all skip the automatic check. Accepts both
// a vscode TextDocument ({languageId, uri:{scheme}, isDirty}) and
// a plain {languageId, scheme, isDirty} shape for unit tests.
function canAutoCheckDocument(documentLike, configLike) {
  if (!documentLike || documentLike.languageId !== 'yom') {
    return false;
  }
  const scheme =
    documentLike.scheme !== undefined
      ? documentLike.scheme
      : documentLike.uri && documentLike.uri.scheme;
  if (!isFileUriScheme(scheme)) {
    return false;
  }
  if (documentLike.isDirty) {
    return false;
  }
  if (configLike && configLike.checkOnSave === false) {
    return false;
  }
  return true;
}

// Whether a check response may still be applied when it returns:
// it must be the newest request for its document, the document
// must not have changed since the request started (version), and
// it must not currently hold unsaved text the disk offsets would
// be mapped onto.
function isCheckResultCurrent(outcome) {
  if (!outcome || !outcome.tokenCurrent) {
    return false;
  }
  if (outcome.capturedVersion !== outcome.currentVersion) {
    return false;
  }
  if (outcome.documentIsDirty) {
    return false;
  }
  // Trust revoked (or never granted) while the check was in flight:
  // disk diagnostics from the CLI must not be applied. Callers that
  // predate this field may omit it; an explicit false always rejects.
  if (outcome.workspaceIsTrusted === false) {
    return false;
  }
  return true;
}

// Trust/CLI-resolution gate evaluated BEFORE an explicit command is
// allowed to save anything: a denied-trust or invalid-override
// refusal must cause neither a save nor a launch. Returns the
// blocker reason, or null when the command may proceed to the save
// step. Used identically by check/run/build/test.
function preSaveBlocker(input) {
  const gate = input || {};
  if (!gate.isTrusted) {
    return 'untrusted-workspace';
  }
  if (!gate.resolutionOk) {
    return 'invalid-cli-path';
  }
  return null;
}

// Save-outcome gate evaluated after an explicit command's save: a
// cancelled or failed save (document.save() resolves false) or a
// buffer that is dirty again (edited during/right after the save)
// must abort the command instead of running the CLI on the stale
// bytes still on disk. Returns the blocker reason, or null.
function postSaveBlocker(input) {
  const save = input || {};
  if (save.wasDirty && !save.saveSucceeded) {
    return 'save-failed-or-cancelled';
  }
  if (save.isDirtyAfterSave) {
    return 'still-dirty';
  }
  return null;
}

// Tab-close lifetime: closing one of two split views of a document
// must preserve its diagnostics (and its in-flight check token);
// only closing the last view/ tab clears and forgets them.
function shouldForgetDocumentOnTabClose(uriKey, remainingUriKeys) {
  if (typeof uriKey !== 'string' || uriKey === '') {
    return false;
  }
  const remaining = Array.isArray(remainingUriKeys) ? remainingUriKeys : [];
  return !remaining.includes(uriKey);
}

// Separate UTF-8 decoders for stdout and stderr. One shared decoder
// corrupts both streams when a multi-byte scalar is split across
// pipe chunks with the other stream's bytes in between: the partial
// sequence is held in the decoder and the interleaved bytes are
// misread as its continuation.
function createStreamDecoders() {
  const stdoutDecoder = new StringDecoder('utf8');
  const stderrDecoder = new StringDecoder('utf8');
  return {
    writeStdout(chunk) {
      return stdoutDecoder.write(chunk);
    },
    writeStderr(chunk) {
      return stderrDecoder.write(chunk);
    },
    endStdout() {
      return stdoutDecoder.end();
    },
    endStderr() {
      return stderrDecoder.end();
    },
  };
}

// ---------------------------------------------------------------------------
// LSP stdio framing (DX.10, interface freeze F-A3)
//
// The server (`yom lsp`, owned by the Lead) speaks JSON-RPC 2.0 over
// stdio with Content-Length headers and UTF-16 positions. These
// helpers are the pure client half: message encoding, a streaming
// frame parser that survives arbitrary pipe-chunk splits, result
// normalization for the standard wire shapes, and the stale-version
// guards that keep late replies out of the editor. No editor APIs
// and no outer I/O live here, so plain Node unit tests cover them.
// ---------------------------------------------------------------------------

const LSP_MAX_MESSAGE_BYTES = 8 * 1024 * 1024;
const LSP_MAX_HEADER_BYTES = 16384;

function encodeLspMessage(message) {
  const body = Buffer.from(JSON.stringify(message), 'utf8');
  const header = Buffer.from(`Content-Length: ${body.length}\r\n\r\n`, 'ascii');
  return Buffer.concat([header, body]);
}

class LspMessageParser {
  constructor(onMessage, onError) {
    this._onMessage = onMessage;
    this._onError = typeof onError === 'function' ? onError : () => undefined;
    this._buffer = Buffer.alloc(0);
    this._failed = false;
  }

  push(chunk) {
    if (this._failed) {
      return;
    }
    const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(String(chunk), 'utf8');
    this._buffer =
      this._buffer.length === 0 ? buf : Buffer.concat([this._buffer, buf]);
    try {
      this._drain();
    } catch (err) {
      this._failed = true;
      this._onError(err);
    }
  }

  finish() {
    if (!this._failed && this._buffer.length > 0) {
      this._failed = true;
      this._onError(new Error('LSP stream ended with an incomplete message'));
    }
  }

  _drain() {
    for (;;) {
      const headerEnd = this._buffer.indexOf('\r\n\r\n');
      if (headerEnd === -1) {
        if (this._buffer.length > LSP_MAX_HEADER_BYTES) {
          throw new Error(
            `LSP header exceeds ${LSP_MAX_HEADER_BYTES} bytes without a header terminator`
          );
        }
        return;
      }
      const headerText = this._buffer.subarray(0, headerEnd).toString('ascii');
      let contentLength = null;
      for (const line of headerText.split('\r\n')) {
        const colon = line.indexOf(':');
        if (colon <= 0) {
          throw new Error(`malformed LSP header line: ${JSON.stringify(line)}`);
        }
        const name = line.slice(0, colon).trim().toLowerCase();
        const value = line.slice(colon + 1).trim();
        if (name === 'content-length') {
          if (!/^\d+$/.test(value)) {
            throw new Error(`invalid LSP Content-Length: ${JSON.stringify(value)}`);
          }
          contentLength = Number(value);
        }
      }
      if (contentLength === null) {
        throw new Error('LSP message header has no Content-Length');
      }
      if (contentLength <= 0 || contentLength > LSP_MAX_MESSAGE_BYTES) {
        throw new Error(`LSP Content-Length out of range: ${contentLength}`);
      }
      const bodyStart = headerEnd + 4;
      if (this._buffer.length < bodyStart + contentLength) {
        return;
      }
      const body = this._buffer.subarray(bodyStart, bodyStart + contentLength);
      this._buffer = this._buffer.subarray(bodyStart + contentLength);
      let message;
      try {
        message = JSON.parse(body.toString('utf8'));
      } catch (err) {
        throw new Error(`invalid JSON in LSP message: ${err.message}`);
      }
      this._onMessage(message);
    }
  }
}

function isValidLspPosition(position) {
  return (
    position !== null &&
    typeof position === 'object' &&
    Number.isInteger(position.line) &&
    position.line >= 0 &&
    Number.isInteger(position.character) &&
    position.character >= 0
  );
}

function normalizeLspRange(range) {
  if (range === null || typeof range !== 'object') {
    return null;
  }
  if (!isValidLspPosition(range.start) || !isValidLspPosition(range.end)) {
    return null;
  }
  const start = { line: range.start.line, character: range.start.character };
  const end = { line: range.end.line, character: range.end.character };
  if (
    end.line < start.line ||
    (end.line === start.line && end.character < start.character)
  ) {
    return null;
  }
  return { start, end };
}

// LSP CompletionItemKind numbers (1-based) -> vscode.CompletionItemKind
// property names, so extension.js can map through the real enum.
const LSP_COMPLETION_KIND_NAMES = [
  null,
  'Text', 'Method', 'Function', 'Constructor', 'Field', 'Variable',
  'Class', 'Interface', 'Module', 'Property', 'Unit', 'Value', 'Enum',
  'Keyword', 'Snippet', 'Color', 'File', 'Reference', 'Folder',
  'EnumMember', 'Constant', 'Struct', 'Event', 'Operator', 'TypeParameter',
];

function completionKindName(kind) {
  if (!Number.isInteger(kind) || kind < 1 || kind >= LSP_COMPLETION_KIND_NAMES.length) {
    return null;
  }
  return LSP_COMPLETION_KIND_NAMES[kind];
}

// The frozen server shape is a bare CompletionItem[] of {label}, but a
// standard CompletionList {items:[...]} is tolerated defensively.
// Items without a non-empty string label are dropped, never shown.
function extractCompletionItems(result) {
  let items = null;
  if (Array.isArray(result)) {
    items = result;
  } else if (result !== null && typeof result === 'object' && Array.isArray(result.items)) {
    items = result.items;
  } else {
    return [];
  }
  const out = [];
  for (const item of items) {
    if (
      item !== null &&
      typeof item === 'object' &&
      typeof item.label === 'string' &&
      item.label.length > 0
    ) {
      out.push(item);
    }
  }
  return out;
}

function mapLspSeverityName(severity) {
  switch (severity) {
    case 2:
      return 'warning';
    case 3:
      return 'information';
    case 4:
      return 'hint';
    case 1:
    default:
      return 'error';
  }
}

// MarkupContent / MarkedString / plain string -> its text, or null.
function lspDocumentationText(documentation) {
  if (typeof documentation === 'string') {
    return documentation;
  }
  if (
    documentation !== null &&
    typeof documentation === 'object' &&
    typeof documentation.value === 'string'
  ) {
    return documentation.value;
  }
  return null;
}

// A signature/parameter label is either the string itself or a
// [start, end] pair of offsets into the signature label string.
function resolveLspLabel(label, baseString) {
  if (typeof label === 'string') {
    return label;
  }
  if (
    Array.isArray(label) &&
    label.length === 2 &&
    Number.isInteger(label[0]) &&
    Number.isInteger(label[1]) &&
    typeof baseString === 'string' &&
    label[0] >= 0 &&
    label[1] >= label[0] &&
    label[1] <= baseString.length
  ) {
    return baseString.slice(label[0], label[1]);
  }
  return null;
}

function clampIndex(value, min, max) {
  if (!Number.isInteger(value)) {
    return min;
  }
  return Math.min(max, Math.max(min, value));
}

function normalizeSignatureHelp(result) {
  if (result === null || typeof result !== 'object' || !Array.isArray(result.signatures)) {
    return null;
  }
  const signatures = [];
  for (const raw of result.signatures) {
    if (raw === null || typeof raw !== 'object') {
      continue;
    }
    const label = resolveLspLabel(raw.label, null);
    if (label === null) {
      continue;
    }
    const parameters = [];
    const rawParameters = Array.isArray(raw.parameters) ? raw.parameters : [];
    for (const parameter of rawParameters) {
      if (typeof parameter === 'string') {
        parameters.push({ label: parameter, documentation: null });
        continue;
      }
      if (parameter === null || typeof parameter !== 'object') {
        continue;
      }
      const parameterLabel = resolveLspLabel(parameter.label, label);
      if (parameterLabel === null) {
        continue;
      }
      parameters.push({
        label: parameterLabel,
        documentation: lspDocumentationText(parameter.documentation),
      });
    }
    signatures.push({
      label,
      documentation: lspDocumentationText(raw.documentation),
      parameters,
    });
  }
  if (signatures.length === 0) {
    return null;
  }
  const activeSignature = clampIndex(result.activeSignature, 0, signatures.length - 1);
  const activeParameters = signatures[activeSignature].parameters;
  const activeParameter =
    activeParameters.length === 0
      ? 0
      : clampIndex(result.activeParameter, 0, activeParameters.length - 1);
  return { signatures, activeSignature, activeParameter };
}

// A single Location (the frozen shape), an array of them, or
// LocationLinks ({targetUri, targetSelectionRange|targetRange}).
function extractDefinitionLocations(result) {
  if (result === null || result === undefined) {
    return [];
  }
  const entries = Array.isArray(result) ? result : [result];
  const out = [];
  for (const entry of entries) {
    if (entry === null || typeof entry !== 'object') {
      continue;
    }
    if (typeof entry.uri === 'string' && entry.uri !== '') {
      const range = normalizeLspRange(entry.range);
      if (range !== null) {
        out.push({ uri: entry.uri, range });
      }
      continue;
    }
    if (typeof entry.targetUri === 'string' && entry.targetUri !== '') {
      const range = normalizeLspRange(entry.targetSelectionRange || entry.targetRange);
      if (range !== null) {
        out.push({ uri: entry.targetUri, range });
      }
    }
  }
  return out;
}

// Versioned publishDiagnostics guard: a notification applies only to
// the exact snapshot version it was computed from, only while that
// document is still open, and never while untrusted. An unversioned
// notification is tolerated (the extension re-checks the live
// document version before applying), but a mismatched one never is.
//
// Project generation: a server that echoes `params.yomGeneration`
// stamps the latest global generation it had received when it
// published. Such a notification applies only when that echo still
// equals the client's latest supplied generation; an older echo was
// computed before a dependency changed and is discarded even when
// the document version matches. A server that sends no echo (older
// CLIs) falls back to the version check alone, so old servers keep
// working; the dependency-stale limitation that leaves is confined
// to unversioned notifications.
function isPublishDiagnosticsCurrent(outcome) {
  if (!outcome || outcome.isOpen !== true) {
    return false;
  }
  if (outcome.workspaceIsTrusted === false) {
    return false;
  }
  const snapshotVersion = outcome.snapshotVersion;
  if (!Number.isInteger(snapshotVersion) || snapshotVersion < 0) {
    return false;
  }
  const notificationGeneration = outcome.notificationYomGeneration;
  if (notificationGeneration !== undefined && notificationGeneration !== null) {
    if (!isValidYomGeneration(notificationGeneration)) {
      return false;
    }
    if (!isValidYomGeneration(outcome.latestYomGeneration)) {
      return false;
    }
    if (notificationGeneration !== outcome.latestYomGeneration) {
      return false;
    }
  }
  const notificationVersion = outcome.notificationVersion;
  if (notificationVersion === undefined || notificationVersion === null) {
    return true;
  }
  return Number.isInteger(notificationVersion) && notificationVersion === snapshotVersion;
}

// Full-sync snapshot transition. `existing` is the immutable
// {version, text} last sent for a URI (null when never opened or
// already closed); `incoming` is the document's current state.
function nextSyncAction(existing, incoming) {
  if (
    incoming === null ||
    typeof incoming !== 'object' ||
    !Number.isInteger(incoming.version) ||
    incoming.version < 0 ||
    typeof incoming.text !== 'string'
  ) {
    throw new TypeError('sync input must carry an integer version and string text');
  }
  const snapshot = { version: incoming.version, text: incoming.text };
  if (existing === null || existing === undefined) {
    return { action: 'open', snapshot };
  }
  if (incoming.version === existing.version) {
    return { action: 'none', snapshot: existing };
  }
  if (incoming.version < existing.version) {
    return { action: 'none', snapshot: existing };
  }
  return { action: 'change', snapshot };
}

// Only file and untitled Yom documents are synced to the server:
// both deliver in-memory text, which is all a query ever needs.
// Accepts a vscode TextDocument or a plain {languageId, scheme|uri}.
function isLspDocumentCandidate(documentLike) {
  if (!documentLike || documentLike.languageId !== 'yom') {
    return false;
  }
  const scheme =
    documentLike.scheme !== undefined
      ? documentLike.scheme
      : documentLike.uri && documentLike.uri.scheme;
  return scheme === 'file' || scheme === 'untitled';
}

// Server capabilities may be `true` or an options object; both mean
// the feature is offered. Absent/null/false mean it is not.
function capabilityEnabled(capability) {
  return capability !== undefined && capability !== null && capability !== false;
}

// ---------------------------------------------------------------------------
// Project-aware editor support (DX.09/10 trusted integration)
//
// The server starts buffer-only and reads project files from disk
// only for roots the *client* explicitly grants in
// `initialize.initializationOptions.yom.trustedRoots`. Only absolute
// local `file:` workspace-folder URIs may be granted, so a remote
// folder, a UNC/network authority, or a malformed entry grants
// nothing for that entry. Manifest paths and `rootUri` never grant
// access by themselves (rootUri reaches this helper only as the
// single-folder fallback when a caller sent no workspace folders).
// ---------------------------------------------------------------------------

// Returns the URI string when `value` is an absolute local file URI,
// or null. Accepts a plain string URI or a vscode-Uri-like object
// ({scheme, authority, toString()}). Require an empty authority before
// URL normalization can silently turn a relative path into a grant.
function localFileUriString(value) {
  if (typeof value === 'string') {
    const trimmed = value.trim();
    if (!trimmed.startsWith('file:///') || /[?#\\\0]/.test(trimmed)) {
      return null;
    }
    let parsed;
    try {
      parsed = new URL(trimmed);
      const decoded = decodeURIComponent(trimmed.slice('file://'.length));
      if (decoded.startsWith('//') || /[\\\0]/.test(decoded) ||
          decoded.split('/').some(part => part === '.' || part === '..')) {
        return null;
      }
    } catch (ignored) {
      return null;
    }
    if (parsed.protocol !== 'file:') {
      return null;
    }
    const host = String(parsed.hostname || '').toLowerCase();
    if (host !== '') {
      return null;
    }
    if (parsed.search !== '' || parsed.hash !== '') {
      return null;
    }
    if (!parsed.pathname.startsWith('/')) {
      return null;
    }
    return trimmed;
  }
  if (value !== null && typeof value === 'object') {
    if (value.scheme !== undefined && value.scheme !== 'file') {
      return null;
    }
    if (typeof value.authority === 'string') {
      const authority = value.authority.toLowerCase();
      if (authority !== '') {
        return null;
      }
    }
    if (typeof value.toString === 'function') {
      const text = value.toString();
      if (typeof text === 'string' && text !== '') {
        return localFileUriString(text);
      }
    }
    return null;
  }
  return null;
}

// Filters workspace folders (or URI strings / Uri-like objects) down
// to the deduplicated list of absolute local file URIs that may be
// sent as trustedRoots. Anything else is dropped silently: an
// omitted or malformed list grants nothing, never a wider grant.
function trustedRootsFromFolders(folders) {
  if (!Array.isArray(folders)) {
    return [];
  }
  const out = [];
  const seen = new Set();
  for (const entry of folders) {
    const candidate =
      entry !== null && typeof entry === 'object' && entry.uri !== undefined
        ? entry.uri
        : entry;
    const uri = localFileUriString(candidate);
    if (uri !== null && !seen.has(uri)) {
      seen.add(uri);
      out.push(uri);
    }
  }
  return out;
}

// The client stamps every project-affecting notification (didOpen,
// didChange, didClose, didChangeWatchedFiles) with one global,
// monotonically increasing generation. A reply or diagnostic
// computed before a *dependency* changed is stale even when the
// queried document's own version never moved, so providers and the
// publishDiagnostics guard compare against this latest generation.
function isValidYomGeneration(value) {
  return Number.isInteger(value) && value >= 0;
}

class YomGenerationTracker {
  constructor() {
    this._current = 0;
  }

  get current() {
    return this._current;
  }

  next() {
    this._current += 1;
    return this._current;
  }

  reset() {
    this._current = 0;
  }

  isCurrent(generation) {
    return isValidYomGeneration(generation) && generation === this._current;
  }
}

// Whether an LSP request reply may still be shown: the document
// version and the global project generation captured when the
// request was sent must both still be current, the document must
// still be open, and the server connection must still be ready.
// A generation captured by a caller that predates project support
// (undefined) falls back to the document-version check alone.
function isLspReplyCurrent(outcome) {
  if (!outcome || outcome.isReady !== true || outcome.isOpen !== true) {
    return false;
  }
  if (outcome.workspaceIsTrusted === false || outcome.isCancellationRequested) {
    return false;
  }
  if (
    !Number.isInteger(outcome.versionAtStart) ||
    outcome.versionAtStart !== outcome.currentVersion
  ) {
    return false;
  }
  const generationAtStart = outcome.generationAtStart;
  if (generationAtStart !== undefined && generationAtStart !== null) {
    if (!isValidYomGeneration(generationAtStart)) {
      return false;
    }
    if (!isValidYomGeneration(outcome.currentGeneration)) {
      return false;
    }
    if (generationAtStart !== outcome.currentGeneration) {
      return false;
    }
  }
  return true;
}

// File types for workspace/didChangeWatchedFiles (LSP FileChangeType).
const FILE_CHANGE_CREATED = 1;
const FILE_CHANGE_CHANGED = 2;
const FILE_CHANGE_DELETED = 3;

// Filters watcher events to well-formed local file changes with a
// valid change type, deduplicated in first-seen order. URIs may be
// strings or vscode Uri-like objects; the wire form is the string.
function normalizeWatchedFileChanges(changes) {
  if (!Array.isArray(changes)) {
    return [];
  }
  const out = [];
  const seen = new Set();
  for (const change of changes) {
    if (change === null || typeof change !== 'object') {
      continue;
    }
    if (
      change.type !== FILE_CHANGE_CREATED &&
      change.type !== FILE_CHANGE_CHANGED &&
      change.type !== FILE_CHANGE_DELETED
    ) {
      continue;
    }
    const uri = localFileUriString(change.uri);
    if (uri === null) {
      continue;
    }
    const key = `${change.type}\0${uri}`;
    if (!seen.has(key)) {
      seen.add(key);
      out.push({ uri, type: change.type });
    }
  }
  return out;
}

// Builds the workspace/didChangeWatchedFiles params, or null when
// there is nothing valid to report (callers must not bump the
// generation for a notification they do not send).
function buildWatchedFilesParams(changes, generation) {
  const normalized = normalizeWatchedFileChanges(changes);
  if (normalized.length === 0 || !isValidYomGeneration(generation)) {
    return null;
  }
  return { changes: normalized, yomGeneration: generation };
}

// Workspace-relative watcher patterns for project inputs: sources
// (open buffers arrive via didOpen/didChange; closed dependencies
// only arrive here) and manifests (never overlaid, always disk).
const WATCHED_FILE_GLOB_PATTERNS = ['**/*.yom', '**/yom.toml'];

// Whether a watcher event URI names a Yom source or manifest file
// on local disk. Remote/untitled/virtual URIs never qualify.
function isWatchedFileUri(value) {
  const uri = localFileUriString(value);
  if (uri === null) {
    return false;
  }
  const lower = uri.toLowerCase();
  return lower.endsWith('.yom') || lower.endsWith('/yom.toml');
}

// ---------------------------------------------------------------------------
// Stale-response guard. Every check for a URI takes the next token;
// only the latest token for that URI may apply its diagnostics.
// Closing a document forgets its token, so a late response for a
// closed document is discarded instead of resurrecting diagnostics.
// ---------------------------------------------------------------------------

class RequestGate {
  constructor() {
    this._next = 0;
    this._latest = new Map();
  }

  begin(key) {
    this._next += 1;
    this._latest.set(key, this._next);
    return this._next;
  }

  isCurrent(key, token) {
    return this._latest.get(key) === token;
  }

  invalidate(key) {
    this._latest.delete(key);
  }
}

module.exports = {
  SCHEMA_VERSION,
  SEVERITIES,
  DEFAULT_COMMAND_TIMEOUT_MS,
  byteOffsetToPosition,
  rangeFromSpan,
  parseCheckJson,
  normalizePathForCompare,
  spanBelongsToSource,
  mapDiagnostics,
  resolveCliPath,
  windowsFallbackCandidate,
  findOnWindowsPath,
  missingCliHint,
  prepareExecutablePath,
  preSaveBlocker,
  postSaveBlocker,
  shouldForgetDocumentOnTabClose,
  createStreamDecoders,
  buildArgv,
  buildOutputPath,
  timeoutMsFromSeconds,
  isFileUriScheme,
  canAutoCheckDocument,
  isCheckResultCurrent,
  // DX.10 LSP helpers (interface freeze F-A3).
  LSP_MAX_MESSAGE_BYTES,
  encodeLspMessage,
  LspMessageParser,
  isValidLspPosition,
  normalizeLspRange,
  completionKindName,
  extractCompletionItems,
  mapLspSeverityName,
  lspDocumentationText,
  resolveLspLabel,
  normalizeSignatureHelp,
  extractDefinitionLocations,
  isPublishDiagnosticsCurrent,
  nextSyncAction,
  isLspDocumentCandidate,
  capabilityEnabled,
  // DX.09/10 project helpers: trusted roots, global generation,
  // watched-files notifications, and stale-reply protection.
  localFileUriString,
  trustedRootsFromFolders,
  isValidYomGeneration,
  YomGenerationTracker,
  isLspReplyCurrent,
  FILE_CHANGE_CREATED,
  FILE_CHANGE_CHANGED,
  FILE_CHANGE_DELETED,
  normalizeWatchedFileChanges,
  buildWatchedFilesParams,
  WATCHED_FILE_GLOB_PATTERNS,
  isWatchedFileUri,
  RequestGate,
};
