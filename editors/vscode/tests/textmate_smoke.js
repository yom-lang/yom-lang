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
//   env ELECTRON_RUN_AS_NODE=1 /usr/share/code/code \
//     editors/vscode/tests/textmate_smoke.js --language
//   (no flag runs synthetic, which includes the language
//   fixtures, plus examples)
//
// --synthetic tokenizes a fixed fixture and asserts actual token
// scopes for fn/struct/pub, else if, len, to_string, strings,
// comments, and numbers, plus the DX.02 coverage: enum/match/
// case, contextual resource/with, imports, contracts (including
// the ensures Result selector), Option/Result bracket types,
// ? propagation, and negative controls (keywords inside
// comments and strings, keyword-prefix identifiers, contextual
// resource/with used as ordinary identifiers, unsupported for).
// --synthetic also tokenizes every valid-Yom fixture under
// tests/language/ and asserts rooted scopes plus per-fixture
// positive and negative scope expectations; --language runs
// only those fixtures. --examples tokenizes all seven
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

function expectScopeAbsent(lines, lineIncludes, needle, absentScope, label) {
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
    Boolean(token) && !token.scopes.includes(absentScope),
    `${label}: token covering ${JSON.stringify(needle)} does not have scope ${absentScope} ` +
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
  'import std.io',
  'import std.convert',
  '',
  'enum Color:',
  '    Red',
  '    Circle(float) = 2',
  '',
  'pub enum Shape:',
  '    Empty',
  '',
  'resource Ticket:',
  '    id: int',
  '',
  '    fn close(mut self):',
  '        print(self.id)',
  '',
  'fn quantity(n: int) -> Result[int, string]:',
  '    return Result.Ok(n)',
  '',
  'fn read_it() -> Result[int, InputError]:',
  '    ensures Result.Ok: result == result',
  '    let text = io.read_line()?',
  '    return convert.parse_int(text)',
  '',
  'fn show(value: Option[int]) -> int:',
  '    match value:',
  '        case Option.Some(n):',
  '            return n',
  '        case Option.None:',
  '            return 0',
  '',
  'fn ordinary(value: Result[int, string]) -> bool:',
  '    ensures Result.Ok(1) == result',
  '    return true',
  '',
  'fn with() -> int:',
  '    return 7',
  '',
  'fn outer():',
  '    with ticket = Ticket { id: 1 }:',
  '        print(ticket.id)',
  '    let resource = 1',
  '    print(resource)',
  '    # match case enum with resource for in a comment',
  '    let note = "match case enum with resource for in a string"',
  '    let matcha = 1',
  '    let letter = 2',
  '    let format = 3',
  '    for score in scores:',
  '        print(score)',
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
  // DX.02 coverage: imports, enum/match/case, contextual
  // resource/with, contracts, bracket types, propagation.
  expectScope(lines, 'import std.io', 'import', 'storage.type.yom', 'import keyword');
  expectScope(lines, 'import std.io', 'std.io', 'entity.name.module.yom', 'import std.io path');
  expectScope(lines, 'import std.convert', 'std.convert', 'entity.name.module.yom', 'import std.convert path');
  expectScope(lines, 'enum Color:', 'enum', 'storage.type.enum.yom', 'enum keyword');
  expectScope(lines, 'enum Color:', 'Color', 'entity.name.type.enum.yom', 'enum name');
  expectScope(lines, '    Red', 'Red', 'entity.name.enum.variant.yom', 'enum unit variant');
  expectScope(lines, 'Circle(float)', 'Circle', 'entity.name.enum.variant.yom', 'enum payload variant');
  expectScope(lines, 'Circle(float)', 'float', 'support.type.primitive.yom', 'enum payload primitive type');
  expectScope(lines, 'pub enum Shape:', 'pub', 'storage.modifier.yom', 'pub enum modifier');
  expectScope(lines, 'pub enum Shape:', 'enum', 'storage.type.enum.yom', 'pub enum keyword');
  expectScope(lines, 'pub enum Shape:', 'Shape', 'entity.name.type.enum.yom', 'pub enum name');
  expectScope(lines, '    Empty', 'Empty', 'entity.name.enum.variant.yom', 'pub enum variant');
  expectScope(lines, 'resource Ticket:', 'resource', 'storage.type.resource.yom', 'resource keyword');
  expectScope(lines, 'resource Ticket:', 'Ticket', 'entity.name.type.resource.yom', 'resource name');
  expectScope(lines, 'fn close(mut self):', 'close', 'entity.name.function.yom', 'resource close hook name');
  expectScope(lines, 'print(self.id)', 'self', 'variable.language.self.yom', 'self in resource hook');
  expectScope(lines, 'fn quantity(n: int) -> Result[int, string]:', 'Result', 'support.type.concrete.yom', 'Result bracket type head');
  expectScope(lines, 'return Result.Ok(n)', 'Result', 'entity.name.type.yom', 'qualified Result qualifier');
  expectScope(lines, 'return Result.Ok(n)', 'Ok', 'entity.name.enum.variant.yom', 'ordinary Result.Ok variant');
  expectScopeAbsent(lines, 'return Result.Ok(n)', 'Ok', 'entity.name.enum.variant.selector.yom', 'ordinary Result.Ok is not a selector');
  expectScope(lines, 'fn read_it() -> Result[int, InputError]:', 'InputError', 'entity.name.type.yom', 'InputError type');
  expectScope(lines, 'ensures Result.Ok: result == result', 'ensures', 'keyword.control.contract.yom', 'selector ensures keyword');
  expectScope(lines, 'ensures Result.Ok: result == result', 'Result', 'entity.name.type.yom', 'selector Result head');
  expectScope(lines, 'ensures Result.Ok: result == result', 'Ok', 'entity.name.enum.variant.selector.yom', 'selector Ok tag');
  expectScope(lines, 'ensures Result.Ok: result == result', 'result', 'variable.language.result.yom', 'selector predicate result');
  expectScope(lines, 'ensures Result.Ok(1) == result', 'Ok', 'entity.name.enum.variant.yom', 'predicate Result.Ok(1) variant');
  expectScopeAbsent(lines, 'ensures Result.Ok(1) == result', 'Ok', 'entity.name.enum.variant.selector.yom', 'predicate Result.Ok(1) is not a selector');
  expectScope(lines, 'let text = io.read_line()?', '?', 'keyword.operator.propagation.yom', 'io.read_line propagation');
  expectScope(lines, 'let text = io.read_line()?', 'read_line', 'entity.name.function.call.yom', 'io.read_line member call');
  expectScope(lines, 'return convert.parse_int(text)', 'parse_int', 'entity.name.function.call.yom', 'convert.parse_int member call');
  expectScope(lines, 'fn show(value: Option[int])', 'Option', 'support.type.concrete.yom', 'Option bracket type head');
  expectScope(lines, '    match value:', 'match', 'keyword.control.match.yom', 'match keyword');
  expectScope(lines, 'case Option.Some(n):', 'case', 'keyword.control.case.yom', 'case keyword');
  expectScope(lines, 'case Option.Some(n):', 'Option', 'entity.name.type.yom', 'case Option qualifier');
  expectScope(lines, 'case Option.Some(n):', 'Some', 'entity.name.enum.variant.yom', 'case Option.Some variant');
  expectScope(lines, 'case Option.None:', 'None', 'entity.name.enum.variant.yom', 'case Option.None variant');
  expectScope(lines, 'fn with() -> int:', 'with', 'entity.name.function.yom', 'fn named with is a function name');
  expectScopeAbsent(lines, 'fn with() -> int:', 'with', 'keyword.control.with.yom', 'fn named with is not the with keyword');
  expectScope(lines, 'with ticket = Ticket { id: 1 }:', 'with', 'keyword.control.with.yom', 'with scoped resource keyword');
  expectScope(lines, 'with ticket = Ticket { id: 1 }:', 'Ticket', 'entity.name.type.yom', 'with initializer resource type');
  expectScopeAbsent(lines, 'let resource = 1', 'resource', 'storage.type.resource.yom', 'let resource is an ordinary identifier');
  // Negative controls: keywords in comments/strings and
  // keyword-prefix identifiers keep their enclosing scope.
  expectScopeAbsent(lines, '# match case enum with resource for in a comment', 'match', 'keyword.control.match.yom', 'match inside a comment');
  expectScope(lines, 'let note = "match case enum', '"match', 'string.quoted.double.yom', 'string containing keywords');
  expectScopeAbsent(lines, 'let note = "match case enum', 'match', 'keyword.control.match.yom', 'match inside a string');
  expectScopeAbsent(lines, 'let matcha = 1', 'matcha', 'keyword.control.match.yom', 'identifier with match prefix');
  expectScopeAbsent(lines, 'let letter = 2', 'letter', 'storage.type.yom', 'identifier with let prefix');
  expectScopeAbsent(lines, 'let format = 3', 'format', 'support.function.builtin.yom', 'identifier with fn prefix is not a builtin');
  expectScopeAbsent(lines, 'for score in scores:', 'for', 'keyword.control.yom', 'unsupported for is not a keyword');
  runLanguageFixtures(tm, grammar);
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
    if (text.includes('ensures result')) {
      expectScope(lines, 'ensures result', 'result', 'variable.language.result.yom', `${name} ensures result`);
    }
    if (text.includes('invariant ')) {
      expectScope(lines, 'invariant ', 'invariant', 'keyword.control.contract.yom', `${name} invariant keyword`);
    }
    if (text.includes('old(')) {
      expectScope(lines, 'old(', 'old', 'keyword.control.contract.yom', `${name} old keyword`);
    }
    if (/"[^"\n]*"/.test(text)) {
      const quoteLine = text.split('\n').find((line) => line.includes('"'));
      if (quoteLine) {
        expectScope(lines, quoteLine.trim(), '"', 'string.quoted.double.yom', `${name} string`);
      }
    }
  }
}

const LANGUAGE_FIXTURES = [
  'contracts.yom',
  'enum_match.yom',
  'hello.yom',
  'library_option.yom',
  'negative_lexical.yom',
  'propagation_input.yom',
  'resource_with.yom',
  'snippets_completed.yom',
];

// Each entry is [lineIncludes, needle, scope, label]. Every fixture
// is a valid Yom program (checkable with the CLI); negative entries
// assert that lexical look-alikes keep their ordinary scope.
const LANGUAGE_EXPECTATIONS = {
  'contracts.yom': [
    ['ensures Result.Ok: sender.balance', 'Ok', 'entity.name.enum.variant.selector.yom', 'contracts Ok selector tag'],
    ['ensures Result.Err: sender.balance', 'Err', 'entity.name.enum.variant.selector.yom', 'contracts Err selector tag'],
    ['ensures Result.Ok: sender.balance', 'Result', 'entity.name.type.yom', 'contracts selector Result head'],
    ['old(sender.balance)', 'old', 'keyword.control.contract.yom', 'contracts old keyword'],
    ['ensures result == n + n', 'result', 'variable.language.result.yom', 'contracts ensures result'],
    ['ensures result == n + n', 'ensures', 'keyword.control.contract.yom', 'contracts ensures keyword'],
    ['requires n >= 0 and', 'requires', 'keyword.control.contract.yom', 'contracts multiline requires'],
    ['return Result.Ok(1)', 'Ok', 'entity.name.enum.variant.yom', 'contracts ordinary Result.Ok(1) variant'],
    ['case TransferError.InsufficientFunds:', 'InsufficientFunds', 'entity.name.enum.variant.yom', 'contracts nested case variant'],
    ['enum TransferError:', 'enum', 'storage.type.enum.yom', 'contracts enum keyword'],
    ['    InsufficientFunds', 'InsufficientFunds', 'entity.name.enum.variant.yom', 'contracts enum variant declaration'],
  ],
  'enum_match.yom': [
    ['enum Message:', 'enum', 'storage.type.enum.yom', 'enum_match enum keyword'],
    ['enum Message:', 'Message', 'entity.name.type.enum.yom', 'enum_match enum name'],
    ['    Empty = 4294967295', 'Empty', 'entity.name.enum.variant.yom', 'enum_match unit variant with discriminant'],
    ['    Text(string) = 7', 'Text', 'entity.name.enum.variant.yom', 'enum_match payload variant'],
    ['    Text(string) = 7', 'string', 'support.type.primitive.yom', 'enum_match payload type'],
    ['fn show(take m: Message):', 'take', 'storage.modifier.ownership.yom', 'enum_match take parameter'],
    ['    match m:', 'match', 'keyword.control.match.yom', 'enum_match match keyword'],
    ['case Message.Pair(a, b):', 'case', 'keyword.control.case.yom', 'enum_match case keyword'],
    ['case Message.Pair(a, b):', 'Message', 'entity.name.type.yom', 'enum_match case qualifier'],
    ['case Message.Pair(a, b):', 'Pair', 'entity.name.enum.variant.yom', 'enum_match case variant'],
    ['var pair = Message.Pair(3, 4)', 'Pair', 'entity.name.enum.variant.yom', 'enum_match constructed variant'],
    ['show(move pair)', 'move', 'storage.modifier.ownership.yom', 'enum_match move argument'],
  ],
  'hello.yom': [
    ['fn add(a: int, b: int)', 'add', 'entity.name.function.yom', 'hello add fn name'],
    ['test "addition":', 'test', 'storage.type.yom', 'hello test keyword'],
    ['while count < 3:', 'while', 'keyword.control.yom', 'hello while keyword'],
  ],
  'library_option.yom': [
    ['import std.csv', 'std.csv', 'entity.name.module.yom', 'library_option import path'],
    ['fn show_field(label: string, take value: Option[string]):', 'take', 'storage.modifier.ownership.yom', 'library_option take parameter'],
    ['value: Option[int]', 'Option', 'support.type.concrete.yom', 'library_option Option bracket type'],
    ['case Option.Some(text):', 'Some', 'entity.name.enum.variant.yom', 'library_option Option.Some case'],
    ['case Option.None:', 'None', 'entity.name.enum.variant.yom', 'library_option Option.None case'],
    ['csv.field_at(record, 0)', 'field_at', 'entity.name.function.call.yom', 'library_option csv.field_at call'],
    ['show_field("f0", move field)', 'move', 'storage.modifier.ownership.yom', 'library_option move argument'],
  ],
  'negative_lexical.yom': [
    ['fn format_value(matcha: int)', 'format_value', 'entity.name.function.yom', 'negative_lexical format_value fn name'],
    ['let needle = "match', '"match', 'string.quoted.double.yom', 'negative_lexical string containing keywords'],
  ],
  'propagation_input.yom': [
    ['import std.io', 'std.io', 'entity.name.module.yom', 'propagation_input std.io import'],
    ['import std.convert', 'std.convert', 'entity.name.module.yom', 'propagation_input std.convert import'],
    ['io.read_line()?', 'read_line', 'entity.name.function.call.yom', 'propagation_input io.read_line call'],
    ['io.read_line()?', '?', 'keyword.operator.propagation.yom', 'propagation_input read_line propagation'],
    ['convert.parse_int(text)', 'parse_int', 'entity.name.function.call.yom', 'propagation_input convert.parse_int call'],
    ['-> Result[int, InputError]:', 'Result', 'support.type.concrete.yom', 'propagation_input Result bracket type'],
    ['-> Result[int, InputError]:', 'InputError', 'entity.name.type.yom', 'propagation_input InputError type'],
    ['case InputError.EndOfInput:', 'EndOfInput', 'entity.name.enum.variant.yom', 'propagation_input InputError case variant'],
    ['let value = quantity(n)?', '?', 'keyword.operator.propagation.yom', 'propagation_input other propagation'],
    ['    perform()?', '?', 'keyword.operator.propagation.yom', 'propagation_input void propagation'],
    ['discard_result(read_number())', 'discard_result', 'support.function.builtin.yom', 'propagation_input discard_result builtin'],
  ],
  'resource_with.yom': [
    ['resource Ticket:', 'resource', 'storage.type.resource.yom', 'resource_with resource keyword'],
    ['resource Ticket:', 'Ticket', 'entity.name.type.resource.yom', 'resource_with resource name'],
    ['fn close(mut self):', 'close', 'entity.name.function.yom', 'resource_with close hook name'],
    ['        print(self.id)', 'self', 'variable.language.self.yom', 'resource_with self in hook'],
    ['with outer = Ticket { id: 1 }:', 'with', 'keyword.control.with.yom', 'resource_with outer with'],
    ['with iter = Ticket { id: 2 + i }:', 'with', 'keyword.control.with.yom', 'resource_with nested with'],
    ['fn with() -> int:', 'with', 'entity.name.function.yom', 'resource_with fn named with'],
  ],
  'snippets_completed.yom': [
    ['import std.math', 'std.math', 'entity.name.module.yom', 'snippets_completed import path'],
    ['enum Color:', 'enum', 'storage.type.enum.yom', 'snippets_completed enum keyword'],
    ['enum Color:', 'Color', 'entity.name.type.enum.yom', 'snippets_completed enum name'],
    ['    Red', 'Red', 'entity.name.enum.variant.yom', 'snippets_completed enum variant'],
    ['struct Name:', 'struct', 'storage.type.struct.yom', 'snippets_completed struct keyword'],
    ['    invariant true', 'invariant', 'keyword.control.contract.yom', 'snippets_completed invariant keyword'],
    ['resource Ticket:', 'resource', 'storage.type.resource.yom', 'snippets_completed resource keyword'],
    ['    requires true', 'requires', 'keyword.control.contract.yom', 'snippets_completed requires keyword'],
    ['    ensures true', 'ensures', 'keyword.control.contract.yom', 'snippets_completed ensures keyword'],
    ['    ensures Result.Ok: true', 'Ok', 'entity.name.enum.variant.selector.yom', 'snippets_completed guarded Ok selector'],
    ['    with ticket = Ticket { id: 0 }:', 'with', 'keyword.control.with.yom', 'snippets_completed with keyword'],
    ['    match Option.Some(0):', 'match', 'keyword.control.match.yom', 'snippets_completed match keyword'],
    ['        case Option.Some(value):', 'Some', 'entity.name.enum.variant.yom', 'snippets_completed match case variant'],
    ['print(len([0]))', 'len', 'support.function.builtin.yom', 'snippets_completed len builtin'],
    ['print(to_string(0))', 'to_string', 'support.function.builtin.yom', 'snippets_completed to_string builtin'],
    ['let value = 0', 'let', 'storage.type.yom', 'snippets_completed let keyword'],
    ['test "name":', 'test', 'storage.type.yom', 'snippets_completed test keyword'],
  ],
};

const LANGUAGE_ABSENT_EXPECTATIONS = {
  'contracts.yom': [
    ['return Result.Ok(1)', 'Ok', 'entity.name.enum.variant.selector.yom', 'contracts ordinary Result.Ok(1) is not a selector'],
  ],
  'negative_lexical.yom': [
    ['# match case enum resource with for requires ensures:', 'match', 'keyword.control.match.yom', 'negative_lexical match in comment'],
    ['let needle = "match case enum', 'match', 'keyword.control.match.yom', 'negative_lexical match in string'],
    ['let needle = "match case enum', 'enum', 'storage.type.enum.yom', 'negative_lexical enum in string'],
    ['let letter = matcha + 1', 'matcha', 'keyword.control.match.yom', 'negative_lexical matcha identifier'],
    ['let letter = matcha + 1', 'letter', 'storage.type.yom', 'negative_lexical letter identifier'],
    ['let ensures_value = withered', 'ensures_value', 'keyword.control.contract.yom', 'negative_lexical ensures_value identifier'],
  ],
  'resource_with.yom': [
    ['let resource = 1', 'resource', 'storage.type.resource.yom', 'resource_with let resource is ordinary'],
    ['fn with() -> int:', 'with', 'keyword.control.with.yom', 'resource_with fn named with is ordinary'],
    ['print(with())', 'with', 'keyword.control.with.yom', 'resource_with with() call is ordinary'],
    ['    var with = 0', 'with', 'keyword.control.with.yom', 'resource_with var named with is ordinary'],
    ['    with = 1', 'with', 'keyword.control.with.yom', 'resource_with assignment to with is ordinary'],
  ],
};

function runLanguageFixtures(tm, grammar) {
  console.log('== TextMate language fixtures (DX.02) ==');
  const languageDir =
    process.env.YOM_EDITOR_LANGUAGE_DIR ||
    path.join(__dirname, 'language');
  if (!fs.existsSync(languageDir)) {
    throw new MissingInternal(`tests/language directory not found at ${languageDir}`);
  }
  const discovered = fs
    .readdirSync(languageDir)
    .filter((entry) => entry.endsWith('.yom'))
    .sort();
  check(
    JSON.stringify(discovered) === JSON.stringify([...LANGUAGE_FIXTURES].sort()),
    `tests/language contains exactly the DX.02 fixtures (got ${JSON.stringify(discovered)})`
  );
  for (const name of LANGUAGE_FIXTURES) {
    const fixturePath = path.join(languageDir, name);
    if (!fs.existsSync(fixturePath)) {
      check(false, `${name}: language fixture exists at ${fixturePath}`);
      continue;
    }
    const text = fs.readFileSync(fixturePath, 'utf8');
    const lines = tokenizeText(tm, grammar, text);
    checkAllTokensRooted(lines, name);
    for (const [lineIncludes, needle, scope, label] of LANGUAGE_EXPECTATIONS[name] || []) {
      expectScope(lines, lineIncludes, needle, scope, `${name} ${label}`);
    }
    for (const [lineIncludes, needle, absentScope, label] of LANGUAGE_ABSENT_EXPECTATIONS[name] || []) {
      expectScopeAbsent(lines, lineIncludes, needle, absentScope, `${name} ${label}`);
    }
  }
}

async function main() {
  const args = process.argv.slice(2);
  let synthetic = true;
  let examples = true;
  let language = false;
  for (const arg of args) {
    if (arg === '--synthetic') {
      synthetic = true;
      examples = false;
      language = false;
    } else if (arg === '--examples') {
      synthetic = false;
      examples = true;
      language = false;
    } else if (arg === '--language') {
      synthetic = false;
      examples = false;
      language = true;
    } else {
      console.error(
        `Unknown argument ${JSON.stringify(arg)}; usage: textmate_smoke.js [--synthetic|--examples|--language]`
      );
      process.exitCode = 2;
      return;
    }
  }
  const { tm, grammar } = await loadGrammar();
  if (synthetic) {
    // runSynthetic also runs the DX.02 tests/language fixtures, so
    // the existing --synthetic pipeline step covers them; --language
    // runs only those fixtures.
    runSynthetic(tm, grammar);
  }
  if (examples) {
    runExamples(tm, grammar);
  }
  if (language) {
    runLanguageFixtures(tm, grammar);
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
