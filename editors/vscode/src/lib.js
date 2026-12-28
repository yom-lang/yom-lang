'use strict';

// Pure helpers for the Yom VS Code extension.
//
// This module must not require the `vscode` module: the unit tests
// (tests/unit.test.js) load it in plain Node.js. Everything here is
// deterministic string/path logic so it can be checked without an
// editor host.

const crypto = require('crypto');
const path = require('path');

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

function normalizePathForCompare(p) {
  const slashed = String(p).replace(/\\/g, '/');
  // Windows paths compare case-insensitively; POSIX paths do not.
  return /^[A-Za-z]:\//.test(slashed) ? slashed.toLowerCase() : slashed;
}

function spanBelongsToSource(span, sourcePath) {
  if (span === null || span === undefined) {
    return true;
  }
  if (span.file === '<unknown>') {
    return true;
  }
  if (sourcePath === null || sourcePath === undefined) {
    return true;
  }
  return normalizePathForCompare(span.file) === normalizePathForCompare(sourcePath);
}

function mapDiagnostics(text, diagnostics, sourcePath) {
  const mapped = [];
  let skippedCount = 0;
  for (const diagnostic of diagnostics) {
    if (!spanBelongsToSource(diagnostic.span, sourcePath)) {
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
      if (!spanBelongsToSource(entry.span, sourcePath)) {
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
      if (!spanBelongsToSource(entry.span, sourcePath)) {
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
        message: 'The yom.cliPath user setting must be a string path to the yom executable.',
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
      message: 'The yom.cliPath user setting contains a NUL character.',
    };
  }
  if (executable === '.' || executable === '..') {
    return {
      ok: false,
      reason: 'invalid-setting',
      ignoredWorkspace,
      message: 'The yom.cliPath user setting must name the yom executable, not a directory.',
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
  if (hasSeparator && !path.isAbsolute(executable)) {
    return {
      ok: false,
      reason: 'relative-path',
      ignoredWorkspace,
      message:
        'The yom.cliPath user setting looks like a relative path. Use an absolute path, or a bare command name such as "yom" to search PATH.',
    };
  }
  return { ok: true, executable, source, ignoredWorkspace };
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
  return true;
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
  buildArgv,
  buildOutputPath,
  timeoutMsFromSeconds,
  isFileUriScheme,
  canAutoCheckDocument,
  isCheckResultCurrent,
  RequestGate,
};
