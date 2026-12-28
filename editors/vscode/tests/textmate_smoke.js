'use strict';

// Test-only real TextMate tokenization for P3.24.
//
// This script is NOT part of the extension runtime and adds no
// dependencies. It runs under VS Code's bundled Node
// (ELECTRON_RUN_AS_NODE=1 /usr/share/code/code) and loads the
// vscode-textmate and vscode-oniguruma modules installed inside
// the VS Code application, tokenizing syntaxes/yom.tmLanguage.json
// with the real TextMate engine and Oniguruma WASM.
//
//   env ELECTRON_RUN_AS_NODE=1 /usr/share/code/code \
//     editors/vscode/tests/textmate_smoke.js --synthetic
//   env ELECTRON_RUN_AS_NODE=1 /usr/share/code/code \
//     editors/vscode/tests/textmate_smoke.js --examples
//   (no flag runs both)
//
// --synthetic tokenizes a fixed fixture and asserts actual token
// scopes for fn/struct/pub, else if, len, to_string, strings,
// comments, and numbers. --examples tokenizes all seven
// examples/core/*.yom files and asserts tokenization succeeds
// with source.yom-rooted scopes plus content-derived scope
// checks. The --examples mode is wired into the final editor
// profile (run_editor.sh) but must not be run for integration
// until P3.22 is accepted.
//
// Failure policy: unavailable bundled internals (missing files,
// unexpected exports, no tokenizeLine) fail loudly with exit
// code 2; scope assertion failures exit 1. Nothing is mocked: if
// the installed VS Code internals differ from what this script
// expects, it stops instead of guessing.
//
// Limitation: this verifies token scopes (the grammar engine's
// scope stack), not rendered colours. Colour themes map scopes
// to colours in the UI layer, which this headless test does not
// exercise; scopes are the stable, assertable evidence.

const fs = require('node:fs');
const path = require('node:path');

const CODE_APP = process.env.YOM_CODE_APP_DIR || '/usr/share/code/resources/app';
const TEXTMATE_MAIN = path.join(
  CODE_APP,
  'node_modules.asar',
  'vscode-textmate',
  'release',
  'main.js'
);
const ONIGURUMA_MAIN = path.join(
  CODE_APP,
  'node_modules.asar',
  'vscode-oniguruma',
  'release',
  'main.js'
);
const ONIGURUMA_WASM = path.join(
  CODE_APP,
  'node_modules.asar.unpacked',
  'vscode-oniguruma',
  'release',
  'onig.wasm'
);
const GRAMMAR_PATH = path.join(__dirname, '..', 'syntaxes', 'yom.tmLanguage.json');

const CORE_EXAMPLES = [
  'bank_account.yom',
  'calculator.yom',
  'inventory_tracker.yom',
  'loan_repayment.yom',
  'shopping_cart.yom',
  'sorting_searching.yom',
  'student_grades.yom',
];

let checks = 0;
const failures = [];

class MissingInternal extends Error {}

function check(condition, label) {
  checks += 1;
  if (condition) {
    console.log(`PASS ${label}`);
  } else {
    failures.push(label);
    console.log(`FAIL ${label}`);
  }
}

function requireBundled(absolutePath, label) {
  if (!fs.existsSync(absolutePath)) {
    throw new MissingInternal(
      `missing bundled VS Code internal for ${label}: ${absolutePath} ` +
        `(CODE_APP=${CODE_APP}; is this a real installed VS Code tree?)`
    );
  }
  try {
    return require(absolutePath);
  } catch (err) {
    throw new MissingInternal(
      `could not require bundled ${label} at ${absolutePath}: ${err && err.message}`
    );
  }
}

async function loadGrammar() {
  const tm = requireBundled(TEXTMATE_MAIN, 'vscode-textmate');
  for (const name of ['Registry', 'parseRawGrammar', 'INITIAL']) {
    if (tm[name] === undefined) {
      throw new MissingInternal(
        `bundled vscode-textmate at ${TEXTMATE_MAIN} does not export ${name}`
      );
    }
  }
  const onig = requireBundled(ONIGURUMA_MAIN, 'vscode-oniguruma');
  for (const name of ['loadWASM', 'createOnigString', 'createOnigScanner']) {
    if (typeof onig[name] !== 'function') {
      throw new MissingInternal(
        `bundled vscode-oniguruma at ${ONIGURUMA_MAIN} does not export ${name}()`
      );
    }
  }
  if (!fs.existsSync(ONIGURUMA_WASM)) {
    throw new MissingInternal(`missing oniguruma WASM at ${ONIGURUMA_WASM}`);
  }
  const wasmBytes = fs.readFileSync(ONIGURUMA_WASM);
  // vscode-oniguruma's loadWASM expects an ArrayBuffer in the
  // bundled version; a Node Buffer is not accepted there.
  const wasmArrayBuffer = wasmBytes.buffer.slice(
    wasmBytes.byteOffset,
    wasmBytes.byteOffset + wasmBytes.byteLength
  );
  await onig.loadWASM(wasmArrayBuffer);

  if (!fs.existsSync(GRAMMAR_PATH)) {
    throw new MissingInternal(`missing Yom grammar at ${GRAMMAR_PATH}`);
  }
  const grammarText = fs.readFileSync(GRAMMAR_PATH, 'utf8');
  let rawGrammar;
  try {
    // The .json path matters: parseRawGrammar selects its JSON
    // parser from the file extension and otherwise expects plist.
    rawGrammar = tm.parseRawGrammar(grammarText, GRAMMAR_PATH);
  } catch (err) {
    throw new MissingInternal(
      `parseRawGrammar rejected ${GRAMMAR_PATH}: ${err && err.message}`
    );
  }
  const registry = new tm.Registry({
    // The bundled vscode-textmate Registry takes a ready onigLib
    // object here (verified against the installed build's
    // constructor); bound wrappers avoid `this` surprises when
    // it invokes the factories as methods.
    onigLib: {
      createOnigScanner: (patterns) => onig.createOnigScanner(patterns),
      createOnigString: (text) => onig.createOnigString(text),
    },
    loadGrammar: (scopeName) =>
      Promise.resolve(scopeName === 'source.yom' ? rawGrammar : null),
  });
  const grammar = await registry.loadGrammar('source.yom');
  if (!grammar) {
    throw new MissingInternal('bundled vscode-textmate registry returned no source.yom grammar');
  }
  if (typeof grammar.tokenizeLine !== 'function') {
    throw new MissingInternal(
      'bundled vscode-textmate grammar has no tokenizeLine(); installed internals differ from expectations'
    );
  }
  return { tm, grammar };
}

function tokenizeText(tm, grammar, text) {
  let state = tm.INITIAL;
  return text.split('\n').map((lineText) => {
    const result = grammar.tokenizeLine(lineText, state);
    if (!result || !Array.isArray(result.tokens)) {
      throw new MissingInternal(
        `tokenizeLine returned no tokens array for line ${JSON.stringify(lineText)}`
      );
    }
    state = result.ruleStack;
    return { text: lineText, tokens: result.tokens };
  });
}

function tokenCovering(lineResult, charIndex) {
  return lineResult.tokens.find(
    (token) => charIndex >= token.startIndex && charIndex < token.endIndex
  );
}

function expectScope(lines, lineIncludes, needle, scope, label) {
  const lineIndex = lines.findIndex((entry) => entry.text.includes(lineIncludes));
  check(lineIndex >= 0, `${label}: fixture line containing ${JSON.stringify(lineIncludes)} exists`);
  if (lineIndex < 0) {
    return;
  }
  const lineResult = lines[lineIndex];
  const charIndex = lineResult.text.indexOf(needle);
  check(charIndex >= 0, `${label}: ${JSON.stringify(needle)} found on that line`);
  if (charIndex < 0) {
    return;
  }
  const token = tokenCovering(lineResult, charIndex);
  check(
    Boolean(token) && token.scopes.includes(scope),
    `${label}: token covering ${JSON.stringify(needle)} has scope ${scope} ` +
      `(got ${token ? JSON.stringify(token.scopes) : 'no token'})`
  );
}

function checkAllTokensRooted(lines, label) {
  let total = 0;
  let unrooted = 0;
  let empty = 0;
  for (const lineResult of lines) {
    for (const token of lineResult.tokens) {
      total += 1;
      if (!Array.isArray(token.scopes) || token.scopes.length === 0) {
        empty += 1;
      } else if (token.scopes[0] !== 'source.yom') {
        unrooted += 1;
      }
    }
  }
  check(total > 0, `${label}: tokenization produced ${total} tokens`);
  check(empty === 0, `${label}: no token has empty scopes (${empty} empty)`);
  check(unrooted === 0, `${label}: every token is rooted at source.yom (${unrooted} unrooted)`);
}

const SYNTHETIC = [
  'struct Account:',
  '    balance: int = 100',
  '',
  'pub fn describe(account: Account) -> string:',
  '    return "acct"',
  '',
  'fn add(a: int, b: int) -> int:',
  '    return a + b',
  '',
  'fn main():',
  '    let name = "Yom"',
  '    var count = 0',
  '    var ratio = 1.5',
  '    while count < 3:',
  '        print(name)',
  '        count += 1',
  '    if count >= 90:',
  '        print("A")',
  '    else if count >= 70:',
  '        print(len(values))',
  '        print("Total: " + to_string(count))',
  '    else:',
  '        print(42)',
  '    # a comment',
  '',
].join('\n');

function runSynthetic(tm, grammar) {
  console.log('== TextMate synthetic fixture ==');
  const lines = tokenizeText(tm, grammar, SYNTHETIC);
  checkAllTokensRooted(lines, 'synthetic');
  expectScope(lines, 'struct Account:', 'struct', 'storage.type.struct.yom', 'struct keyword');
  expectScope(lines, 'struct Account:', 'Account', 'entity.name.type.struct.yom', 'struct name');
  expectScope(lines, 'pub fn describe', 'pub', 'storage.modifier.yom', 'pub modifier');
  expectScope(lines, 'pub fn describe', 'fn', 'storage.type.function.yom', 'fn keyword');
  expectScope(lines, 'pub fn describe', 'describe', 'entity.name.function.yom', 'fn name');
  expectScope(lines, 'describe(account: Account)', 'Account', 'entity.name.type.yom', 'capitalised type');
  expectScope(lines, 'return "acct"', '"acct"', 'string.quoted.double.yom', 'return string');
  expectScope(lines, 'fn add(a: int', 'add', 'entity.name.function.yom', 'add fn name');
  expectScope(lines, 'fn add(a: int', 'int', 'support.type.primitive.yom', 'int type');
  expectScope(lines, 'return a + b', 'return', 'keyword.control.yom', 'return keyword');
  expectScope(lines, 'let name = "Yom"', '"Yom"', 'string.quoted.double.yom', 'string literal');
  expectScope(lines, 'var count = 0', '0', 'constant.numeric.integer.yom', 'integer literal');
  expectScope(lines, 'var ratio = 1.5', '1.5', 'constant.numeric.float.yom', 'float literal');
  expectScope(lines, 'while count < 3:', 'while', 'keyword.control.yom', 'while keyword');
  expectScope(lines, 'else if count >= 70:', 'else', 'keyword.control.yom', 'else keyword');
  expectScope(lines, 'else if count >= 70:', 'if', 'keyword.control.yom', 'else-if if keyword');
  expectScope(lines, 'print(len(values))', 'len', 'support.function.builtin.yom', 'len builtin');
  expectScope(lines, 'to_string(count)', 'to_string', 'support.function.builtin.yom', 'to_string builtin');
  expectScope(lines, 'print(42)', '42', 'constant.numeric.integer.yom', '42 literal');
  expectScope(lines, '# a comment', '#', 'comment.line.number-sign.yom', 'comment');
}

function runExamples(tm, grammar) {
  console.log('== TextMate Core examples ==');
  const examplesDir =
    process.env.YOM_EDITOR_SMOKE_EXAMPLES_DIR ||
    path.resolve(__dirname, '..', '..', '..', 'examples', 'core');
  if (!fs.existsSync(examplesDir)) {
    throw new MissingInternal(`examples/core directory not found at ${examplesDir}`);
  }
  const discovered = fs
    .readdirSync(examplesDir)
    .filter((entry) => entry.endsWith('.yom'))
    .sort();
  check(
    JSON.stringify(discovered) === JSON.stringify([...CORE_EXAMPLES].sort()),
    `examples/core contains exactly the seven Core programs (got ${JSON.stringify(discovered)})`
  );
  for (const name of CORE_EXAMPLES) {
    const examplePath = path.join(examplesDir, name);
    if (!fs.existsSync(examplePath)) {
      check(false, `${name}: example file exists at ${examplePath}`);
      continue;
    }
    const text = fs.readFileSync(examplePath, 'utf8');
    const lines = tokenizeText(tm, grammar, text);
    checkAllTokensRooted(lines, name);
    if (text.includes('fn ')) {
      expectScope(lines, 'fn ', 'fn', 'storage.type.function.yom', `${name} fn keyword`);
    }
    if (text.includes('else if')) {
      expectScope(lines, 'else if', 'else', 'keyword.control.yom', `${name} else keyword`);
      expectScope(lines, 'else if', 'if', 'keyword.control.yom', `${name} else-if if keyword`);
    }
    if (text.includes('len(')) {
      expectScope(lines, 'len(', 'len', 'support.function.builtin.yom', `${name} len builtin`);
    }
    if (text.includes('to_string(')) {
      expectScope(
        lines,
        'to_string(',
        'to_string',
        'support.function.builtin.yom',
        `${name} to_string builtin`
      );
    }
    if (/"[^"\n]*"/.test(text)) {
      const quoteLine = text.split('\n').find((line) => line.includes('"'));
      if (quoteLine) {
        expectScope(lines, quoteLine.trim(), '"', 'string.quoted.double.yom', `${name} string`);
      }
    }
  }
}

async function main() {
  const args = process.argv.slice(2);
  let synthetic = true;
  let examples = true;
  for (const arg of args) {
    if (arg === '--synthetic') {
      synthetic = true;
      examples = false;
    } else if (arg === '--examples') {
      synthetic = false;
      examples = true;
    } else {
      console.error(
        `Unknown argument ${JSON.stringify(arg)}; usage: textmate_smoke.js [--synthetic|--examples]`
      );
      process.exitCode = 2;
      return;
    }
  }
  const { tm, grammar } = await loadGrammar();
  if (synthetic) {
    runSynthetic(tm, grammar);
  }
  if (examples) {
    runExamples(tm, grammar);
  }
  console.log(`\n${checks - failures.length}/${checks} TextMate checks passed.`);
  console.log('Scopes only: rendered colours/themes are not verified by this script.');
  if (failures.length > 0) {
    console.log('Failures:');
    for (const failure of failures) {
      console.log(`  - ${failure}`);
    }
    process.exitCode = 1;
  }
}

main().catch((err) => {
  if (err instanceof MissingInternal) {
    console.error(`MISSING INTERNAL: ${err.message}`);
    process.exitCode = 2;
  } else {
    console.error(`TextMate smoke failed unexpectedly: ${(err && err.stack) || err}`);
    process.exitCode = 1;
  }
});
