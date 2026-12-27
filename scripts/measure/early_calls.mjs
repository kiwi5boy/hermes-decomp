// Count variables a nested function reads that is called above their `let`, `const` or
// `class`, in decompiled output.
//
// usage: node early_calls.mjs <decompiled.js> [<rows.tsv>]
//
// The call throws a ReferenceError if the path to it runs. tdz.mjs counts uses in the
// declaring function itself; this counts the ones a call reaches: a function called by its
// name (also through others of the same function), called where it stands, or given to a
// method that calls it at once (`xs.map(f)`, `new Promise(f)`). Calls through anything else
// are not seen, and a branch around the read is not looked at, so rows are to be read.
// <rows.tsv> gets `module<TAB>name<TAB>kind<TAB>how<TAB>call line<TAB>declaration line`.
import fs from 'node:fs';
import * as acorn from 'acorn';
import jsx from 'acorn-jsx';
import * as eslintScope from 'eslint-scope';

const Parser = acorn.Parser.extend(jsx());
const [file, out] = process.argv.slice(2);
if (!file) {
  console.error('usage: node early_calls.mjs <decompiled.js> [<rows.tsv>]');
  process.exit(2);
}
const AT_ONCE = new Set(['forEach', 'map', 'filter', 'some', 'every', 'find', 'findIndex', 'reduce', 'reduceRight',
  'flatMap', 'sort', 'replace', 'useMemo', 'from']);
const isFn = (n) => /^(Function|ArrowFunction)/.test(n.type);

const parts = [];
let cur = { line: 1, text: [] };
let orphans = false;
fs.readFileSync(file, 'utf8').split('\n').forEach((l, i) => {
  const marker = /^\/\/ === (Module|Orphan)/.test(l);
  if (marker) orphans = l.startsWith('// === Orphan');
  if ((marker || (orphans && /^(?:async )?function/.test(l))) && cur.text.length) {
    parts.push(cur);
    cur = { line: i + 1, text: [] };
  }
  cur.text.push(l);
});
parts.push(cur);

function parents(root) {
  const stack = [root];
  while (stack.length) {
    const n = stack.pop();
    for (const k of Object.keys(n)) {
      if (k === 'parent' || k === 'loc' || k === 'range') continue;
      for (const c of Array.isArray(n[k]) ? n[k] : [n[k]]) {
        if (c && typeof c.type === 'string') { c.parent = n; stack.push(c); }
      }
    }
  }
}
const functionOf = (n) => {
  let p = n.parent;
  while (p && !isFn(p)) p = p.parent;
  return p ?? null;
};

const rows = [];
let unparsed = 0;
let inOrphans = false;
for (const { line, text } of parts) {
  const m = /^\/\/ === Module (-?\d+)/.exec(text[0]);
  if (m) inOrphans = false;
  else if (text[0].startsWith('// === Orphan')) inOrphans = true;
  const module = m ? m[1] : inOrphans ? 'orphan' : 'prelude';
  let ast;
  try {
    ast = Parser.parse(text.join('\n'), { ecmaVersion: 'latest', sourceType: 'module', ranges: true, locations: true,
      allowReturnOutsideFunction: true, allowAwaitOutsideFunction: true });
  } catch {
    unparsed++;
    continue;
  }
  const manager = eslintScope.analyze(ast, { ecmaVersion: 2022, sourceType: 'module', fallback: 'iteration' });
  parents(ast);
  // The variable each function is bound to, and the calls of each variable.
  const nameOf = new Map();
  for (const s of manager.scopes) {
    for (const v of s.variables) {
      const d = v.defs[0];
      if (d?.type === 'FunctionName') nameOf.set(d.node, v);
      else if (d?.type === 'Variable' && d.node.init && isFn(d.node.init) && d.node.id === d.name) nameOf.set(d.node.init, v);
    }
  }
  // The calls that run `fn`: where it stands, or by its name.
  const calls = (fn) => {
    if (fn.generator) return [];
    const p = fn.parent;
    if (p.type === 'CallExpression' && p.callee === fn) return [[p, 'where it stands']];
    if (p.type === 'NewExpression' && p.callee.name === 'Promise') return [[p, 'new Promise']];
    if (p.type === 'CallExpression' && p.arguments.includes(fn) && AT_ONCE.has(p.callee.property?.name)) return [[p, p.callee.property.name]];
    const v = nameOf.get(fn);
    return (v?.references ?? []).map((r) => r.identifier)
      .filter((id) => /^(Call|New)Expression$/.test(id.parent?.type) && id.parent.callee === id)
      .map((id) => [id.parent, `${v.name}()`]);
  };
  // The places in `home` (a function node, or null for the module) from where `fn` runs:
  // a call in another function counts where that one runs.
  const runs = (fn, home, seen = new Set()) => {
    if (seen.has(fn)) return [];
    seen.add(fn);
    return calls(fn).flatMap(([c, how]) => {
      const f = functionOf(c);
      if (f === home) return [[c.range[0], how, c]];
      return f ? runs(f, home, seen).map(([a, h, n]) => [a, h.endsWith('through another') ? h : `${h} through another`, n]) : [];
    });
  };
  for (const scope of manager.scopes) {
    for (const v of scope.variables) {
      const def = v.defs[0];
      const kind = def?.type === 'Variable' ? def.parent.kind : def?.type === 'ClassName' && def.node.type === 'ClassDeclaration' ? 'class' : 'var';
      if (kind === 'var') continue;
      const parent = def.type === 'Variable' ? def.parent.parent : null;
      if (parent && /^For(In|Of)/.test(parent.type)) continue;
      const from = def.node.range[0];
      const home = functionOf(def.node);
      const block = scope.block.range;
      const fns = new Set();
      for (const r of v.references) {
        if (r.from.variableScope === scope.variableScope) continue;
        const f = functionOf(r.identifier);
        if (f) fns.add(f);
      }
      let first = null;
      for (const f of fns) {
        for (const [at, how, node] of runs(f, home)) {
          if (at < from && at >= block[0] && (!first || at < first[0])) first = [at, how, node];
        }
      }
      if (first) rows.push([module, v.name, kind, first[1], line + first[2].loc.start.line - 1, line + def.name.loc.start.line - 1]);
    }
  }
}
rows.sort((a, b) => (`${a[0]}\t${a[1]}` < `${b[0]}\t${b[1]}` ? -1 : 1));
if (out) fs.writeFileSync(out, rows.map((r) => `${r.join('\t')}\n`).join(''));
console.log(JSON.stringify({ variables: rows.length, unparsedChunks: unparsed }));
