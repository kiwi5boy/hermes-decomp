// Count uses of a `let`, `const` or `class` above its own declaration, in decompiled output.
//
// usage: node tdz.mjs <decompiled.js> [<rows.tsv>]
//
// Such a use throws a ReferenceError when it runs ("Cannot access before
// initialization"), and undeclared.mjs does not see it: the name is declared. Only uses
// in the function that holds the declaration count. One in a nested function is fine as
// long as the function is called later, which the text alone does not say.
// <rows.tsv> gets `module<TAB>name<TAB>count<TAB>first line`, sorted. The output is split
// at the module markers as undeclared.mjs splits it.
import fs from 'node:fs';
import * as acorn from 'acorn';
import jsx from 'acorn-jsx';
import * as eslintScope from 'eslint-scope';

const Parser = acorn.Parser.extend(jsx());
const [file, out] = process.argv.slice(2);
if (!file) {
  console.error('usage: node tdz.mjs <decompiled.js> [<rows.tsv>]');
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
let uses = 0;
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
  for (const scope of manager.scopes) {
    for (const v of scope.variables) {
      const def = v.defs[0];
      const kind = def?.type === 'Variable' ? def.parent.kind : def?.type === 'ClassName' ? 'class' : 'var';
      if (kind === 'var' || (kind === 'class' && def.node.type === 'ClassExpression')) continue;
      // Initialised once its own declarator ends: `const x = x` is a use before that.
      // A `for (const x of xs)` sets it before the body.
      const head = def.type === 'Variable' && def.node.init === null;
      const from = head ? def.name.range[0] : def.node.range[1];
      // `{ p, q = p }`: a default reads what the pattern set before it.
      const id = def.type === 'Variable' ? def.node.id : null;
      const inPattern = (r) => id && r.identifier.range[0] >= id.range[0] && r.identifier.range[1] <= id.range[1];
      const early = v.references.filter(
        (r) => !r.init && r.from.variableScope === scope.variableScope && r.identifier.range[0] < from
          && r.identifier !== def.name && !(inPattern(r) && r.identifier.range[0] > def.name.range[1]),
      );
      if (!early.length) continue;
      uses += early.length;
      const key = `${module}\t${v.name}`;
      const row = rows.get(key) ?? { n: 0, line: line + early[0].identifier.loc.start.line - 1 };
      row.n += early.length;
      rows.set(key, row);
    }
  }
}
if (out) {
  const text = [...rows].sort(([a], [b]) => (a < b ? -1 : 1)).map(([k, r]) => `${k}\t${r.n}\t${r.line}\n`);
  fs.writeFileSync(out, text.join(''));
}
console.log(JSON.stringify({ uses, variables: rows.size, unparsedChunks: unparsed }));
