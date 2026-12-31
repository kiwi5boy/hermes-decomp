// Assignments to a `const` in decompiled output: a `const x = ...` the program
// later writes (`x = ...`, `x++`, `[x] = ...`). Such a file parses and every
// name is declared, so neither undeclared.mjs nor a parse check sees it, but the
// write throws a TypeError when it runs. A write from a nested function (a
// callback assigning a captured variable) is counted apart: that is the shape a
// wrong declaration kind for a captured slot takes.
//
// Also counts a comparison compared again without parentheses: `a === b === c` is
// `(a === b) === c`, and our printer writes them on either side, so a chain is one it lost.
//
// And an object nothing reads whose call the element after it makes again: `({ onPress: f() });
// return <View onPress={f()} />`. The props were copied into the element and left behind too.
//
// usage: node const_assign.mjs <decompiled.js> [--list <rows.tsv>]
import fs from 'node:fs';
import * as acorn from 'acorn';
import jsx from 'acorn-jsx';
import * as eslintScope from 'eslint-scope';

const Parser = acorn.Parser.extend(jsx());
const args = process.argv.slice(2);
const file = args[0];
const listAt = args.indexOf('--list');
const listOut = listAt >= 0 ? args[listAt + 1] : undefined;
if (!file) {
  console.error('usage: node const_assign.mjs <decompiled.js> [--list <rows.tsv>]');
  process.exit(2);
}

// Split like undeclared.mjs: one chunk per module, and per orphan function.
const src = fs.readFileSync(file, 'utf8');
const chunks = [];
const starts = [];
let cur = [];
let lineNo = 0;
let start = 1;
let inOrphans = false;
for (const l of src.split('\n')) {
  const marker = /^\/\/ === (Module|Orphan)/.test(l);
  if (marker) inOrphans = l.startsWith('// === Orphan');
  const orphanFn = inOrphans && /^(?:async )?function/.test(l);
  if ((marker || orphanFn) && cur.length) {
    chunks.push(cur.join('\n'));
    starts.push(start);
    start = lineNo + 1;
    cur = [];
  }
  cur.push(l);
  lineNo++;
}
chunks.push(cur.join('\n'));
starts.push(start);

const fnScope = (s) => {
  while (s && s.type !== 'function' && s.type !== 'module' && s.type !== 'global') s = s.upper;
  return s;
};

let consts = 0;
let sameFunction = 0;
let nested = 0;
let unparsed = 0;
let chained = 0;
let repeated = 0;
const EQUALITY = new Set(['==', '!=', '===', '!==']);
const isEquality = (n) => n?.type === 'BinaryExpression' && EQUALITY.has(n.operator);
const rows = [];

// Every node below `node`, itself included.
function* within(node) {
  const todo = [node];
  while (todo.length) {
    const n = todo.pop();
    yield n;
    for (const key in n) {
      const v = n[key];
      if (key === 'loc' || !v || typeof v !== 'object') continue;
      for (const x of Array.isArray(v) ? v : [v]) if (x?.type) todo.push(x);
    }
  }
}
// The calls an object makes when it is built: none inside a function it holds.
function* callsOf(node) {
  if (/Function/.test(node.type)) return;
  if (node.type === 'CallExpression' || node.type === 'NewExpression') yield node;
  for (const key in node) {
    const v = node[key];
    if (key === 'loc' || !v || typeof v !== 'object') continue;
    for (const x of Array.isArray(v) ? v : [v]) if (x?.type) yield* callsOf(x);
  }
}
// The object a statement builds and nothing reads.
function unreadObject(s, unread) {
  if (s.type === 'ExpressionStatement') return s.expression.type === 'ObjectExpression' ? s.expression : undefined;
  if (s.type !== 'VariableDeclaration' || s.declarations.length !== 1) return undefined;
  const [d] = s.declarations;
  return d.init?.type === 'ObjectExpression' && unread.has(d.id) ? d.init : undefined;
}
const keyOf = (k) => String(k.name ?? k.value);
// What an element or an object is given, by name: the text of each value.
function given(node, text) {
  const say = (v) => text.slice(v.start, v.end).replace(/\s+/g, ' ');
  const out = new Map();
  if (node.type === 'JSXElement') {
    for (const a of node.openingElement.attributes) {
      if (a.type !== 'JSXAttribute') continue;
      const v = a.value?.type === 'JSXExpressionContainer' ? a.value.expression : a.value;
      out.set(keyOf(a.name), v ? say(v) : 'true');
    }
  } else {
    for (const p of node.properties) if (p.type === 'Property' && !p.computed) out.set(keyOf(p.key), say(p.value));
  }
  return out;
}
// Whether `later` has an element, or an object, given all `object` holds, its calls included.
function madeAgain(object, later, text) {
  const calls = [...callsOf(object)].map((c) => text.slice(c.start, c.end));
  if (!calls.length || !calls.some((c) => text.slice(later.start, later.end).includes(c))) return false;
  const held = [...given(object, text)].filter(([key]) => key !== 'children');
  for (const n of within(later)) {
    if (n.type !== 'JSXElement' && n.type !== 'ObjectExpression') continue;
    const whole = text.slice(n.start, n.end);
    const has = given(n, text);
    if (calls.every((c) => whole.includes(c)) && held.every(([key, value]) => has.get(key) === value)) return true;
  }
  return false;
}
chunks.forEach((text, i) => {
  let ast;
  try {
    ast = Parser.parse(text, {
      ecmaVersion: 'latest', sourceType: 'module', ranges: true, locations: true,
      allowReturnOutsideFunction: true, allowAwaitOutsideFunction: true,
    });
  } catch {
    unparsed++;
    return;
  }
  const manager = eslintScope.analyze(ast, {
    ecmaVersion: 2022, sourceType: 'module', fallback: 'iteration',
  });
  const header = text.slice(0, text.indexOf('\n'));
  const unread = new Set();
  for (const scope of manager.scopes) {
    for (const v of scope.variables) {
      if (!v.references.some((r) => r.isRead())) for (const id of v.identifiers) unread.add(id);
    }
  }
  const todo = [ast];
  while (todo.length) {
    const node = todo.pop();
    // With parentheses the left side starts after the `(`.
    if (isEquality(node) && isEquality(node.left) && node.left.start === node.start) {
      chained++;
      rows.push([
        starts[i] + node.loc.start.line - 1,
        'chained',
        text.slice(node.start, node.end).split('\n')[0].slice(0, 120),
        header,
      ].join('\t'));
    }
    const list = node.type === 'SwitchCase' ? node.consequent : Array.isArray(node.body) ? node.body : [];
    list.forEach((s, at) => {
      const object = unreadObject(s, unread);
      if (!object || !list.slice(at + 1, at + 6).some((later) => madeAgain(object, later, text))) return;
      repeated++;
      rows.push([
        starts[i] + s.loc.start.line - 1,
        'repeated',
        text.slice(s.start, s.end).split('\n')[0].slice(0, 120),
        header,
      ].join('\t'));
    });
    for (const key in node) {
      const v = node[key];
      if (key === 'loc' || !v || typeof v !== 'object') continue;
      if (Array.isArray(v)) {
        for (const x of v) if (x?.type) todo.push(x);
      } else if (v.type) todo.push(v);
    }
  }
  for (const scope of manager.scopes) {
    for (const v of scope.variables) {
      const def = v.defs.find((d) => d.type === 'Variable' && d.parent.kind === 'const');
      if (!def) continue;
      const writes = v.references.filter((r) => r.isWrite() && !r.init);
      if (!writes.length) continue;
      consts++;
      for (const r of writes) {
        const inner = fnScope(r.from) !== fnScope(scope);
        if (inner) nested++;
        else sameFunction++;
        rows.push([
          starts[i] + r.identifier.loc.start.line - 1,
          inner ? 'nested' : 'same',
          v.name,
          header,
          starts[i] + def.name.loc.start.line - 1,
        ].join('\t'));
      }
    }
  }
});
if (listOut) fs.writeFileSync(listOut, rows.join('\n') + '\n');
console.log(JSON.stringify({ constsWritten: consts, writesSameFunction: sameFunction, writesNested: nested, chainedComparisons: chained, repeatedProps: repeated, unparsedChunks: unparsed }));
