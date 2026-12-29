// Exports used too early: `exports.X` read or written by code that runs while the module loads,
// above the `export` statement that gives X its value. The app stores into `exports` where the
// store stands, so a read above it finds nothing (often a throw), and a write above it is undone.
//
// Code that runs: the top-level statements, functions called on the spot, and the module's own
// functions those name in a call. `export { a as X }` counts only where `a` gets its value below
// the use, and never for a function declaration.
//
// usage: node early_exports.mjs <out.js> [rows.tsv]
//   prints {"uses":N}; rows: module, export, read|write, through (function or -), the line
import fs from 'node:fs';
import { createRequire } from 'node:module';
const req = createRequire(import.meta.url);
const Parser = req('acorn').Parser.extend(req('acorn-jsx')());

const [, , input, out] = process.argv;
const rows = [];

function module(p, id) {
  let ast;
  try {
    ast = Parser.parse(p, { ecmaVersion: 'latest', sourceType: 'module', allowReturnOutsideFunction: true });
  } catch {
    return;
  }
  const isExport = (n) => n.type === 'MemberExpression' && n.object.type === 'Identifier' && n.object.name === 'exports'
    && (n.computed ? n.property.type === 'Literal' : true);
  const functions = new Map(); // module-level name -> function node
  const given = new Map(); // module-level name -> statement that first gives it a value
  const stored = new Map(); // export -> top-level statement that stores into it by name
  const exported = new Map(); // export -> [statement, local name or null]
  const names = (d) => (d.declarations ? d.declarations.map((x) => x.id.name) : [d.id?.name]).filter(Boolean);
  ast.body.forEach((s, i) => {
    const d = s.type.startsWith('Export') ? s.declaration : s;
    if (d?.type === 'FunctionDeclaration' && d.id) functions.set(d.id.name, d);
    if (d?.type === 'VariableDeclaration') {
      for (const x of d.declarations) {
        if (x.init && /Function/.test(x.init.type)) functions.set(x.id.name, x.init);
        if (x.init && x.id.name && !given.has(x.id.name)) given.set(x.id.name, i);
      }
    } else if (d?.type === 'ClassDeclaration' && d.id) given.set(d.id.name, i);
    else if (d?.type === 'ExpressionStatement' && d.expression.type === 'AssignmentExpression') {
      const to = d.expression.left.name;
      // `exports.X = a;` above the export of X: the app gives X two values.
      if (isExport(d.expression.left)) stored.set(d.expression.left.property.name, i);
      if (to && !given.has(to)) given.set(to, i);
    }
    if (s.type !== 'ExportNamedDeclaration' || s.source) return;
    if (s.declaration && s.declaration.type !== 'FunctionDeclaration') {
      for (const x of names(s.declaration)) exported.set(x, [i, null]);
    }
    for (const x of s.specifiers) {
      const local = x.local.name;
      if (given.has(local) || ast.body.some((b) => b.type === 'VariableDeclaration' && names(b).includes(local))) {
        exported.set(x.exported.name ?? x.exported.value, [i, local]);
      }
    }
  });
  const seen = new Set();
  const use = (n, i, kind, through) => {
    const name = n.computed ? n.property.value : n.property.name;
    const e = exported.get(name);
    if (!e) return;
    const [at, local] = e;
    const from = Math.min(local === null ? at : given.get(local) ?? at, stored.get(name) ?? at);
    if (from <= i || seen.has(`${name} ${kind}`)) return;
    seen.add(`${name} ${kind}`);
    const line = p.slice(p.lastIndexOf('\n', n.start) + 1, p.indexOf('\n', n.start)).trim();
    rows.push([id, name, kind, through ?? '-', line.slice(0, 160)]);
  };
  const run = (n, i, through, stack) => {
    if (!n || typeof n !== 'object') return;
    if (Array.isArray(n)) return void n.forEach((x) => run(x, i, through, stack));
    if (!n.type || /Function/.test(n.type)) return;
    if (n.type === 'AssignmentExpression' && isExport(n.left)) {
      use(n.left, i, 'write', through);
      return void run(n.right, i, through, stack);
    }
    if (isExport(n)) use(n, i, 'read', through);
    if (n.type === 'CallExpression' || n.type === 'NewExpression') {
      const f = n.callee;
      if (/Function/.test(f.type)) run(f.body, i, through, stack);
      const g = f.type === 'Identifier' && functions.get(f.name);
      if (g && !stack.includes(f.name)) run(g.body, i, through ?? f.name, [...stack, f.name]);
    }
    for (const k in n) if (k !== 'type' && n[k] && typeof n[k] === 'object') run(n[k], i, through, stack);
  };
  ast.body.forEach((s, i) => run(s, i, null, []));
}

for (const p of fs.readFileSync(input, 'utf8').split(/^(?=\/\/ === Module -?\d+)/m)) {
  if (/^\/\/ === Module -?\d/.test(p) && /\bexports[.[]/.test(p)) module(p, p.match(/Module (-?\d+)/)[1]);
}
if (out) fs.writeFileSync(out, rows.map((r) => r.join('\t') + '\n').join(''));
console.log(JSON.stringify({ uses: rows.length }));
