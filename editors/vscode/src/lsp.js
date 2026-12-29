'use strict';

// Dependency-free LSP stdio client for the `yom lsp` server (DX.10).
//
// Interface freeze F-A3: JSON-RPC 2.0 with Content-Length framing
// over stdio, LSP 3.17, full document sync, UTF-16 positions, and
// versioned publishDiagnostics. Only Node builtins are used (no
// vscode-languageclient): framing lives in lib.js and this module
// owns the child process, request correlation, document snapshots,
// and stale-reply rejection. It never requires `vscode`, so plain
// Node unit tests drive it against a fake in-memory server.
//
// Safety invariants:
// - The executable is resolved by extension.js (user setting only,
//   workspace trust checked there) and always spawned with a
//   separate argv array, no shell. This module only appends `lsp`.
// - Queries answer from buffer text sent with didOpen/didChange;
//   nothing is saved to disk and user code is never executed by a
//   query. The server analyzes text, it does not run programs.
// - A newer full change replaces the immutable URI/version/text
//   snapshot; closing a document deletes it and cancels its pending
//   requests, so late replies for a closed document are discarded.
// - publishDiagnostics applies only to the exact snapshot version
//   it was computed from (see lib.isPublishDiagnosticsCurrent).
// - Project mode (DX.09/10): initialize carries
//   `initializationOptions.yom.trustedRoots` with only absolute
//   local `file:` workspace-folder URIs (see
//   lib.trustedRootsFromFolders); every didOpen/didChange/didClose
//   and workspace/didChangeWatchedFiles notification is stamped
//   with one global `params.yomGeneration`, and a server that
//   echoes that generation on publishDiagnostics must match the
//   latest generation supplied here. Servers that echo nothing
//   (older CLIs) still work through the version check alone.

const { spawn } = require('child_process');
const { StringDecoder } = require('string_decoder');
const lib = require('./lib');

const DEFAULT_REQUEST_TIMEOUT_MS = 10000;
const DEFAULT_SHUTDOWN_TIMEOUT_MS = 1500;

class LspClient {
  constructor(options) {
    const opts = options || {};
    this._spawnImpl = typeof opts.spawnImpl === 'function' ? opts.spawnImpl : spawn;
    this._log = typeof opts.log === 'function' ? opts.log : () => undefined;
    this._onDiagnostics =
      typeof opts.onDiagnostics === 'function' ? opts.onDiagnostics : () => undefined;
    this._onSpawn = typeof opts.onSpawn === 'function' ? opts.onSpawn : () => undefined;
    this._onExit = typeof opts.onExit === 'function' ? opts.onExit : () => undefined;
    this._onProtocolError =
      typeof opts.onProtocolError === 'function' ? opts.onProtocolError : () => undefined;
    this._killTree =
      typeof opts.killTree === 'function'
        ? opts.killTree
        : (child, signal) => {
            try {
              child.kill(signal);
            } catch (ignored) {
              // Process already gone.
            }
          };
    this._requestTimeoutMs =
      Number.isFinite(opts.requestTimeoutMs) && opts.requestTimeoutMs > 0
        ? opts.requestTimeoutMs
        : DEFAULT_REQUEST_TIMEOUT_MS;
    this._shutdownTimeoutMs =
      Number.isFinite(opts.shutdownTimeoutMs) && opts.shutdownTimeoutMs > 0
        ? opts.shutdownTimeoutMs
        : DEFAULT_SHUTDOWN_TIMEOUT_MS;

    this._child = null;
    this._executable = null;
    this._nextId = 1;
    this._pending = new Map();
    this._snapshots = new Map();
    this._capabilities = null;
    this._ready = false;
    this._generation = 0;
    this._yomGeneration = new lib.YomGenerationTracker();
    this._startPromise = null;
    this._startExecutable = null;
    this._stopPromise = null;
    this._expectExitFor = null;
    this._stderrDecoder = new StringDecoder('utf8');
    this._stderrBuffer = '';
  }

  get isReady() {
    return this._ready && this._child !== null;
  }

  get child() {
    return this._child;
  }

  get capabilities() {
    return this._capabilities;
  }

  // Latest global project generation supplied to the server on
  // this connection (0 when nothing has been supplied yet).
  // Providers capture it alongside the document version so a
  // dependency-only change invalidates in-flight replies.
  get yomGeneration() {
    return this._yomGeneration.current;
  }

  hasCapability(name) {
    const caps = this._capabilities;
    if (!caps || typeof caps !== 'object') {
      return false;
    }
    return lib.capabilityEnabled(caps[name]);
  }

  isDocumentOpen(uri) {
    return this._snapshots.has(uri);
  }

  snapshotVersion(uri) {
    const snapshot = this._snapshots.get(uri);
    return snapshot ? snapshot.version : undefined;
  }

  // Starts the server (or joins the in-flight start for the same
  // executable) and resolves to its capabilities, or null when the
  // server could not be started. Never rejects: callers treat null
  // as "language-server features unavailable" and fall back to
  // highlighting/snippets and the save-time CLI check.
  async start(executable, initOptions) {
    if (typeof executable !== 'string' || executable === '') {
      return null;
    }
    if (this._stopPromise) return null;
    const roots = lib.trustedRootsFromFolders((initOptions && initOptions.trustedRoots) || []);
    const rootsKey = JSON.stringify(roots);
    const sameRoots = this._rootsKey === rootsKey;
    if (sameRoots && this.isReady && this._executable === executable) {
      return this._capabilities;
    }
    if (sameRoots && this._startPromise && this._startExecutable === executable) {
      return this._startPromise;
    }
    if (this._child !== null || this._startPromise !== null) {
      await this.stop({ graceful: true });
    }
    const generation = ++this._generation;
    this._rootsKey = rootsKey;
    this._startExecutable = executable;
    const promise = this._startInner(executable, { ...initOptions, trustedRoots: roots }, generation);
    this._startPromise = promise;
    try {
      return await promise;
    } finally {
      if (this._startPromise === promise) {
        this._startPromise = null;
        this._startExecutable = null;
      }
    }
  }

  async _startInner(executable, initOptions, generation) {
    let child;
    try {
      child = this._spawnImpl(executable, ['lsp'], {
        shell: false,
        windowsHide: true,
        // Own process group on POSIX so shutdown can terminate the
        // server's descendants too (mirrors the CLI spawn policy).
        detached: process.platform !== 'win32',
        stdio: ['pipe', 'pipe', 'pipe'],
      });
    } catch (err) {
      this._log(
        `[yom] LSP: could not start "${executable}": ${err && err.message ? err.message : err}. ` +
          'Language-server features are unavailable; highlighting and CLI commands still work.'
      );
      return null;
    }
    if (generation !== this._generation) {
      try {
        this._killTree(child, 'SIGTERM');
      } catch (ignored) {
        // Already gone.
      }
      return null;
    }
    // A fresh connection supplies fresh generations from 1: echoes
    // belonging to a previous connection can never match.
    this._yomGeneration.reset();
    this._child = child;
    this._executable = executable;
    this._stderrDecoder = new StringDecoder('utf8');
    this._stderrBuffer = '';
    this._expectExitFor = null;
    this._onSpawn(child);
    const parser = new lib.LspMessageParser(
      (message) => this._handleMessage(message, generation),
      (err) => {
        if (generation !== this._generation) {
          return;
        }
        this._log(`[yom] LSP protocol error: ${err.message}. The language server was stopped.`);
        this._onProtocolError(err);
        this._terminateConnection(generation, err);
      }
    );
    if (child.stdout) {
      child.stdout.on('data', (chunk) => parser.push(chunk));
    }
    if (child.stderr) {
      child.stderr.on('data', (chunk) => {
        this._stderrBuffer += this._stderrDecoder.write(chunk);
        const lines = this._stderrBuffer.split(/\r?\n/);
        this._stderrBuffer = lines.pop() || '';
        for (const line of lines) {
          if (line !== '') {
            this._log(`[yom-lsp] ${line}`);
          }
        }
      });
    }
    if (child.stdin) {
      child.stdin.on('error', (err) => {
        if (generation === this._generation) {
          this._log(`[yom] LSP stdin error: ${err && err.message ? err.message : err}.`);
        }
      });
    }
    child.on('error', (err) => {
      if (generation !== this._generation) {
        return;
      }
      this._log(
        `[yom] LSP: could not run "${executable}": ${err && err.message ? err.message : err}. ` +
          'Language-server features are unavailable; check yom.cliPath in your user settings.'
      );
      this._terminateConnection(generation, err);
    });
    child.on('close', (code, signal) => {
      parser.finish();
      if (generation !== this._generation) {
        return;
      }
      this._terminateConnection(
        generation,
        null,
        `LSP server exited (code ${code}, signal ${signal}).`
      );
    });

    // Only the extension's explicit grant authorizes reads.
    const trustedRoots = initOptions.trustedRoots;
    const initParams = {
      processId: process.pid,
      rootUri: initOptions.rootUri !== undefined ? initOptions.rootUri : null,
      workspaceFolders:
        initOptions.workspaceFolders !== undefined ? initOptions.workspaceFolders : null,
      initializationOptions: {
        yom: { trustedRoots },
      },
      clientInfo: {
        name: initOptions.clientName || 'yom-vscode',
        version: initOptions.clientVersion || 'unknown',
      },
      capabilities: {
        workspace: {
          configuration: false,
          applyEdit: false,
          didChangeWatchedFiles: { dynamicRegistration: true },
        },
        textDocument: {
          publishDiagnostics: {
            relatedInformation: true,
            versionSupport: true,
            tagSupport: { valueSet: [1, 2] },
          },
          completion: {
            completionItem: {
              snippetSupport: true,
              documentationFormat: ['plaintext', 'markdown'],
            },
          },
          hover: { contentFormat: ['plaintext', 'markdown'] },
          definition: { linkSupport: true },
          signatureHelp: {
            contextSupport: true,
            signatureInformation: {
              documentationFormat: ['plaintext', 'markdown'],
              parameterInformation: {
                labelOffsetSupport: true,
                documentationFormat: ['plaintext', 'markdown'],
              },
            },
          },
          formatting: {},
        },
      },
    };
    let result;
    try {
      result = await this._sendRequest('initialize', initParams, {
        generation,
        timeoutMs: this._requestTimeoutMs,
      });
    } catch (err) {
      if (generation !== this._generation) {
        return null;
      }
      this._log(
        `[yom] LSP initialize failed (${executable}): ${err && err.message ? err.message : err}. ` +
          'Language-server features are unavailable; highlighting and CLI commands still work.'
      );
      this._terminateConnection(generation, err);
      return null;
    }
    if (generation !== this._generation || this._child !== child) {
      return null;
    }
    const caps =
      result !== null &&
      typeof result === 'object' &&
      result.capabilities !== null &&
      typeof result.capabilities === 'object'
        ? result.capabilities
        : {};
    this._capabilities = caps;
    this._ready = true;
    this._send(generation, { jsonrpc: '2.0', method: 'initialized', params: {} });
    this._log(`[yom] LSP ready (${executable}).`);
    return caps;
  }

  // Public request: resolves to the server result, or undefined for
  // any failure (not ready, server error, timeout, cancellation).
  // Cancellation of token sends $/cancelRequest and settles at once;
  // a late response for that id is ignored.
  async request(method, params, options) {
    const opts = options || {};
    if (!this.isReady) {
      return undefined;
    }
    if (opts.token && opts.token.isCancellationRequested) {
      return undefined;
    }
    try {
      return await this._sendRequest(method, params || {}, {
        generation: this._generation,
        timeoutMs: opts.timeoutMs,
        token: opts.token,
      });
    } catch (err) {
      this._log(`[yom] LSP ${method} failed: ${err && err.message ? err.message : err}.`);
      return undefined;
    }
  }

  _sendRequest(method, params, options) {
    const opts = options || {};
    const generation = opts.generation !== undefined ? opts.generation : this._generation;
    const child = this._child;
    if (!child || generation !== this._generation) {
      return Promise.reject(new Error('LSP server is not running'));
    }
    const id = this._nextId;
    this._nextId += 1;
    const timeoutMs =
      Number.isFinite(opts.timeoutMs) && opts.timeoutMs > 0
        ? opts.timeoutMs
        : this._requestTimeoutMs;
    return new Promise((resolve, reject) => {
      let cancelSubscription = null;
      const entry = { resolve, reject, timer: null, method, uri: methodUri(params) };
      const settle = (action) => {
        if (!this._pending.delete(id)) {
          return;
        }
        if (entry.timer) {
          clearTimeout(entry.timer);
        }
        if (cancelSubscription && typeof cancelSubscription.dispose === 'function') {
          try {
            cancelSubscription.dispose();
          } catch (ignored) {
            // Token already disposed.
          }
        }
        action();
      };
      entry.timer = setTimeout(() => {
        settle(() => {
          this._send(generation, {
            jsonrpc: '2.0',
            method: '$/cancelRequest',
            params: { id },
          });
          reject(new Error(`timed out waiting for ${method}`));
        });
      }, timeoutMs);
      if (typeof entry.timer.unref === 'function') {
        entry.timer.unref();
      }
      entry.settleCancelled = () => {
        settle(() => {
          this._send(generation, {
            jsonrpc: '2.0',
            method: '$/cancelRequest',
            params: { id },
          });
          resolve(undefined);
        });
      };
      entry.disposeCancel = () => {
        if (cancelSubscription && typeof cancelSubscription.dispose === 'function') {
          try {
            cancelSubscription.dispose();
          } catch (ignored) {
            // Token already disposed.
          }
          cancelSubscription = null;
        }
      };
      this._pending.set(id, entry);
      if (opts.token && typeof opts.token.onCancellationRequested === 'function') {
        cancelSubscription = opts.token.onCancellationRequested(() => entry.settleCancelled());
      }
      const written = this._send(generation, { jsonrpc: '2.0', id, method, params });
      if (!written) {
        settle(() => reject(new Error(`could not write ${method} to the LSP server`)));
      }
    });
  }

  _send(generation, message) {
    const child = this._child;
    if (!child || !child.stdin || generation !== this._generation) {
      return false;
    }
    try {
      child.stdin.write(lib.encodeLspMessage(message));
      return true;
    } catch (err) {
      this._log(`[yom] LSP write failed: ${err && err.message ? err.message : err}.`);
      return false;
    }
  }

  _notify(generation, method, params) {
    return this._send(generation, { jsonrpc: '2.0', method, params });
  }

  _handleMessage(message, generation) {
    if (generation !== this._generation) {
      return;
    }
    if (message === null || typeof message !== 'object' || Array.isArray(message)) {
      this._log('[yom] LSP: ignoring a non-object message from the server.');
      return;
    }
    const hasMethod = typeof message.method === 'string';
    const hasId = message.id !== undefined && message.id !== null;
    if (hasMethod && hasId) {
      // Server-to-client request: this client supports none of them.
      this._send(generation, {
        jsonrpc: '2.0',
        id: message.id,
        error: { code: -32601, message: `Method not supported by client: ${message.method}` },
      });
      return;
    }
    if (hasMethod) {
      this._handleNotification(message.method, message.params);
      return;
    }
    if (hasId) {
      const entry = this._pending.get(message.id);
      if (!entry) {
        return; // Cancelled or timed out already: discard the late reply.
      }
      this._pending.delete(message.id);
      if (entry.timer) {
        clearTimeout(entry.timer);
      }
      if (typeof entry.disposeCancel === 'function') {
        entry.disposeCancel();
      }
      if (message.error) {
        const detail =
          message.error && typeof message.error.message === 'string'
            ? message.error.message
            : JSON.stringify(message.error);
        entry.reject(new Error(detail));
      } else {
        entry.resolve(message.result === undefined ? null : message.result);
      }
    }
  }

  _handleNotification(method, params) {
    if (!this._ready) return;
    if (method === 'textDocument/publishDiagnostics') {
      if (
        params === null ||
        typeof params !== 'object' ||
        typeof params.uri !== 'string' ||
        !Array.isArray(params.diagnostics)
      ) {
        this._log('[yom] LSP: ignoring malformed publishDiagnostics.');
        return;
      }
      const snapshot = this._snapshots.get(params.uri);
      const current = lib.isPublishDiagnosticsCurrent({
        notificationVersion: params.version,
        snapshotVersion: snapshot ? snapshot.version : undefined,
        isOpen: snapshot !== undefined,
        workspaceIsTrusted: true,
        // Servers that echo the generation must match the latest
        // generation supplied on this connection; servers that
        // echo nothing fall back to the version check alone.
        notificationYomGeneration: params.yomGeneration,
        latestYomGeneration: this._yomGeneration.current,
      });
      if (!current) {
        this._log(
          `[yom] Discarded stale publishDiagnostics for ${params.uri} ` +
            `(notification version ${JSON.stringify(params.version)}, snapshot ` +
            `${snapshot ? snapshot.version : '<closed>'}, notification yomGeneration ` +
            `${JSON.stringify(params.yomGeneration)}, latest yomGeneration ` +
            `${this._yomGeneration.current}).`
        );
        return;
      }
      try {
        this._onDiagnostics(params);
      } catch (err) {
        // A malformed notification must not kill the connection.
        this._log(
          `[yom] LSP diagnostics handler failed: ${err && err.message ? err.message : err}.`
        );
      }
      return;
    }
    if (method === 'window/logMessage' || method === 'window/showMessage') {
      const text =
        params && typeof params.message === 'string' ? params.message : JSON.stringify(params);
      this._log(`[yom-lsp] ${text}`);
      return;
    }
    if (method === '$/progress' || method === 'window/workDoneProgress/cancel') {
      return;
    }
    this._log(`[yom] LSP: ignoring unsupported notification ${method}.`);
  }

  // Syncs one document snapshot, sending didOpen for a URI the server
  // has not seen (or has forgotten after a close) and a full
  // didChange with the immutable new snapshot for a newer version.
  // Same-version and older inputs are no-ops. Returns whether the
  // server now holds this exact version.
  syncDocument(documentLike) {
    if (!this.isReady || documentLike === null || typeof documentLike !== 'object') {
      return false;
    }
    const uri = documentLike.uri;
    if (typeof uri !== 'string' || uri === '') {
      return false;
    }
    let decision;
    try {
      decision = lib.nextSyncAction(this._snapshots.get(uri) || null, {
        version: documentLike.version,
        text: documentLike.text,
      });
    } catch (err) {
      this._log(`[yom] LSP: cannot sync ${uri}: ${err.message}.`);
      return false;
    }
    if (decision.action === 'none') {
      return true;
    }
    this._snapshots.set(uri, decision.snapshot);
    const yomGeneration = this._yomGeneration.next();
    if (decision.action === 'open') {
      return this._notify(this._generation, 'textDocument/didOpen', {
        textDocument: {
          uri,
          languageId: documentLike.languageId || 'yom',
          version: decision.snapshot.version,
          text: decision.snapshot.text,
        },
        yomGeneration,
      });
    }
    return this._notify(this._generation, 'textDocument/didChange', {
      textDocument: { uri, version: decision.snapshot.version },
      contentChanges: [{ text: decision.snapshot.text }],
      yomGeneration,
    });
  }

  openDocument(documentLike) {
    return this.syncDocument(documentLike);
  }

  changeDocument(documentLike) {
    return this.syncDocument(documentLike);
  }

  // Forgets a document server-side: deletes its snapshot first (so a
  // late publishDiagnostics or reply for it is discarded), cancels
  // its pending requests, then sends didClose. A duplicate close
  // (tab-close plus model dispose) sends nothing the second time.
  closeDocument(uri) {
    const hadSnapshot = this._snapshots.delete(uri);
    this._cancelPendingForUri(uri);
    if (!hadSnapshot) {
      return false;
    }
    if (this.isReady) {
      const yomGeneration = this._yomGeneration.next();
      this._notify(this._generation, 'textDocument/didClose', {
        textDocument: { uri },
        yomGeneration,
      });
    }
    return true;
  }

  // Reports disk changes to files that are not open buffers (a
  // closed dependency, a manifest) so the server can re-read them
  // within its trusted roots. Each reported batch bumps the global
  // generation, which invalidates in-flight replies and
  // diagnostics computed from the previous disk contents. Invalid
  // or empty batches send nothing and bump nothing. Older servers
  // ignore this notification entirely.
  didChangeWatchedFiles(changes) {
    if (!this.isReady) {
      return false;
    }
    const normalized = lib.normalizeWatchedFileChanges(changes);
    if (normalized.length === 0) {
      return false;
    }
    const yomGeneration = this._yomGeneration.next();
    const params = lib.buildWatchedFilesParams(normalized, yomGeneration);
    if (params === null) {
      return false;
    }
    return this._notify(this._generation, 'workspace/didChangeWatchedFiles', params);
  }

  notifyWatchedFiles(changes) {
    return this.didChangeWatchedFiles(changes);
  }

  _cancelPendingForUri(uri) {
    for (const [id, entry] of Array.from(this._pending.entries())) {
      if (entry.uri !== uri) {
        continue;
      }
      this._pending.delete(id);
      if (entry.timer) {
        clearTimeout(entry.timer);
      }
      if (typeof entry.disposeCancel === 'function') {
        entry.disposeCancel();
      }
      this._send(this._generation, {
        jsonrpc: '2.0',
        method: '$/cancelRequest',
        params: { id },
      });
      entry.resolve(undefined);
    }
  }

  _rejectAllPending(err) {
    for (const entry of this._pending.values()) {
      if (entry.timer) {
        clearTimeout(entry.timer);
      }
      if (typeof entry.disposeCancel === 'function') {
        entry.disposeCancel();
      }
      entry.reject(err);
    }
    this._pending.clear();
  }

  _terminateConnection(generation, err, exitMessage) {
    if (generation !== this._generation) {
      return;
    }
    const child = this._child;
    this._generation += 1;
    this._ready = false;
    this._capabilities = null;
    this._snapshots.clear();
    this._yomGeneration.reset();
    this._child = null;
    this._executable = null;
    this._rejectAllPending(err || new Error('LSP connection ended'));
    if (child !== null && this._expectExitFor !== child) {
      this._killTree(child, 'SIGTERM');
      const killTimer = setTimeout(() => this._killTree(child, 'SIGKILL'), 1000);
      if (typeof killTimer.unref === 'function') {
        killTimer.unref();
      }
      if (exitMessage) {
        this._log(`[yom] ${exitMessage} Language-server features are unavailable.`);
      }
    }
    if (child !== null) {
      this._onExit(child);
    }
  }

  // Graceful stop: shutdown request + exit notification, bounded by
  // the shutdown timeout, then the process tree is terminated. All
  // snapshots and pending requests are invalidated. Safe to call
  // when never started, and concurrent calls share one stop.
  async stop(options) {
    const opts = options || {};
    if (this._stopPromise) {
      return this._stopPromise;
    }
    const child = this._child;
    if (child === null && this._startPromise === null) {
      this._generation += 1;
      this._ready = false;
      this._capabilities = null;
      this._snapshots.clear();
      this._yomGeneration.reset();
      this._executable = null;
      return undefined;
    }
    const promise = (async () => {
      const generation = this._generation;
      const wasReady = this._ready;
      // Revoke grants synchronously. Only the shutdown exchange can
      // remain live while waiting for the server to acknowledge it.
      this._ready = false;
      this._capabilities = null;
      this._snapshots.clear();
      this._yomGeneration.reset();
      this._rejectAllPending(new Error('Yom language server stopped'));
      if (opts.graceful !== false && child !== null && wasReady) {
        try {
          await this._sendRequest('shutdown', null, {
            generation,
            timeoutMs: this._shutdownTimeoutMs,
          });
          this._send(generation, { jsonrpc: '2.0', method: 'exit' });
        } catch (ignored) {
          // Timeout or server error: termination below settles it.
        }
      }
      this._generation += 1;
      if (this._child !== null) {
        this._expectExitFor = this._child;
        const stopping = this._child;
        this._killTree(stopping, 'SIGTERM');
        const killTimer = setTimeout(() => this._killTree(stopping, 'SIGKILL'), 1000);
        if (typeof killTimer.unref === 'function') {
          killTimer.unref();
        }
        this._onExit(stopping);
      }
      this._child = null;
      this._executable = null;
      this._startPromise = null;
      this._startExecutable = null;
    })();
    this._stopPromise = promise;
    try {
      return await promise;
    } finally {
      if (this._stopPromise === promise) {
        this._stopPromise = null;
      }
    }
  }

  async restart(executable, initOptions) {
    await this.stop({ graceful: true });
    return this.start(executable, initOptions);
  }
}

function methodUri(params) {
  if (
    params !== null &&
    typeof params === 'object' &&
    params.textDocument !== null &&
    typeof params.textDocument === 'object' &&
    typeof params.textDocument.uri === 'string'
  ) {
    return params.textDocument.uri;
  }
  return undefined;
}

module.exports = {
  LspClient,
  DEFAULT_REQUEST_TIMEOUT_MS,
  DEFAULT_SHUTDOWN_TIMEOUT_MS,
};
