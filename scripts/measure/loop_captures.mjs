// Count variables of one loop round that every round shares, in decompiled output.
//
// usage: node loop_captures.mjs <decompiled.js> [<rows.tsv>]
//
// A variable declared above a loop, used only in it, set at the start of each round before
// anything reads it, and read by a function the round creates. If that function is kept past
// the round, it reads the last round's value. The program may have been written so (`var`, and
// every `let` on v96, are one variable a call), so a row is wrong only where the bytecode
// makes an environment inside the loop.
// <rows.tsv> gets `module<TAB>name<TAB>kept|at once<TAB>loop line<TAB>function line<TAB>declaration line`.
import fs from 'node:fs';
import * as acorn from 'acorn';
import jsx from 'acorn-jsx';
import * as eslintScope from 'eslint-scope';

const Parser = acorn.Parser.extend(jsx());
const [file, out] = process.argv.slice(2);
if (!file) {
  console.error('usage: node loop_captures.mjs <decompiled.js> [<rows.tsv>]');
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
  const at = (n) => line + n.loc.start.line - 1;
  const inside = (n, o) => o && n.range[0] >= o.range[0] && n.range[1] <= o.range[1];
  for (const scope of manager.scopes) {
    for (const v of scope.variables) {
      const def = v.defs[0];
      if (v.defs.length !== 1 || def.type !== 'Variable') continue;
      const home = functionOf(def.name);
      const refs = v.references.filter((r) => !(r.init && r.identifier === def.name));
      const own = refs.filter((r) => functionOf(r.identifier) === home);
      const nested = refs.filter((r) => functionOf(r.identifier) !== home);
      if (!nested.length || !own.length) continue;
      // The outermost loop of the function, not holding the declaration, with every use.
      let loop = null;
      for (let p = own[0].identifier.parent; p && p !== home; p = p.parent) {
        if (/^(For|While|DoWhile)/.test(p.type) && !inside(def.name, p)) loop = p;
      }
      if (!loop || !refs.every((r) => inside(r.identifier, loop.body))) continue;
      const first = own.reduce((a, b) => (a.identifier.range[0] <= b.identifier.range[0] ? a : b));
      if (!first.isWriteOnly()) continue;
      const fn = (r) => {
        let f = null;
        for (let p = r.identifier.parent; p && p !== home; p = p.parent) if (isFn(p)) f = p;
        return f;
      };
      const kept = nested.map(fn).find((f) => {
        const c = f.parent;
        if (c.type !== 'CallExpression') return true;
        return !(c.callee === f || (c.callee.type === 'MemberExpression' && AT_ONCE.has(c.callee.property.name)));
      });
      const f = kept ?? fn(nested[0]);
      rows.push([module, v.name, kept ? 'kept' : 'at once', at(loop), at(f), at(def.name)].join('\t'));
    }
  }
}
if (out) fs.writeFileSync(out, rows.map((r) => r + '\n').join(''));
console.log(JSON.stringify({ variables: rows.length, kept: rows.filter((r) => r.includes('\tkept\t')).length, unparsed }));
