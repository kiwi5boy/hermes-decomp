// Count `let` and `var` variables that are read but never given a value, in decompiled output.
//
// usage: node never.mjs <decompiled.js> [<rows.tsv>]
//
// Every read of one is `undefined`: the store was lost, or went to another name. It is
// declared, so undeclared.mjs does not see it. A variable the app itself leaves undefined
// counts too (`let x = undefined` prints as `let x;`).
// <rows.tsv> gets `module<TAB>name<TAB>reads<TAB>line<TAB>how<TAB>first read`, sorted by module and
// name; how is the worst of
//   called, property   `x()` or `x.y` with no test of `x` anywhere: throws when it runs
//   read               the value is used some other way
//   tested             the code asks whether `x` is set (`if (x) x()`): often the app's own
//                      optional argument, inlined where it was not passed
//   unused             only copied into variables nothing reads
// The output is split at the module markers as undeclared.mjs splits it.
import fs from 'node:fs';
import * as acorn from 'acorn';
import jsx from 'acorn-jsx';
import * as eslintScope from 'eslint-scope';

const Parser = acorn.Parser.extend(jsx());
const [file, out] = process.argv.slice(2);
if (!file) {
  console.error('usage: node never.mjs <decompiled.js> [<rows.tsv>]');
  process.exit(2);
}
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

const rows = new Map();
let unparsed = 0;
let reads = 0;
const kinds = {};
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
  const parents = new Map();
  const link = (node) => {
    for (const key in node) {
      const child = node[key];
      if (!child || typeof child !== 'object' || key === 'loc' || key === 'range') continue;
      for (const c of Array.isArray(child) ? child : [child]) {
        if (c && typeof c.type === 'string') {
          parents.set(c, node);
          link(c);
        }
      }
    }
  };
  for (const scope of manager.scopes) {
    for (const v of scope.variables) {
      if (!v.defs.length || v.defs.some((d) => d.type !== 'Variable' || d.parent.kind === 'const')) continue;
      if (v.references.some((r) => r.isWrite())) continue;
      const read = v.references.filter((r) => r.isRead());
      if (!read.length) continue;
      if (!parents.size) link(ast);
      const test = (id) => {
        const p = parents.get(id);
        return (
          (p.type === 'LogicalExpression' && p.left === id) ||
          (p.type === 'UnaryExpression' && (p.operator === '!' || p.operator === 'typeof')) ||
          (p.type === 'BinaryExpression' && /^[!=]==?$/.test(p.operator)) ||
          ((p.type === 'IfStatement' || p.type === 'ConditionalExpression' || p.type === 'WhileStatement') && p.test === id)
        );
      };
      const unused = ({ identifier: id }) => {
        const p = parents.get(id);
        if (p.type === 'ExpressionStatement') return true;
        if (p.type !== 'VariableDeclarator' || p.init !== id || p.id.type !== 'Identifier') return false;
        const copy = manager.getDeclaredVariables(p)[0];
        return !!copy && !copy.references.some((r) => r.isRead());
      };
      const tested = read.some((r) => test(r.identifier));
      const how = read.map((r) => (unused(r) ? 'unused' : tested ? 'tested' : null)).map((h, i) => {
        if (h) return h;
        const id = read[i].identifier;
        const p = parents.get(id);
        if ((p.type === 'CallExpression' || p.type === 'NewExpression') && p.callee === id) return 'called';
        return p.type === 'MemberExpression' && p.object === id && !p.optional ? 'property' : 'read';
      });
      const worst = ['called', 'property', 'read', 'tested', 'unused'].find((h) => how.includes(h));
      reads += read.length;
      kinds[worst] = (kinds[worst] ?? 0) + 1;
      const at = read[how.indexOf(worst)].identifier.loc.start.line;
      const key = `${module}\t${v.name}`;
      const row = rows.get(key);
      if (row) row.n += read.length;
      else rows.set(key, { n: read.length, line: line + at - 1, how: worst, text: text[at - 1].trim().slice(0, 120) });
    }
  }
}
if (out) {
  const text = [...rows].sort(([a], [b]) => (a < b ? -1 : 1)).map(([k, r]) => `${k}\t${r.n}\t${r.line}\t${r.how}\t${r.text}\n`);
  fs.writeFileSync(out, text.join(''));
}
console.log(JSON.stringify({ variables: rows.size, reads, ...kinds, unparsedChunks: unparsed }));
