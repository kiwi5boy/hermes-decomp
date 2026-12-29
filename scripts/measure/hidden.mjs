// List the variables of decompiled output that are read before anything can have set them, where that
// is a fault and not the app's own `undefined`, and those named as a value (`NaN`, `Infinity`).
//
// usage: node hidden.mjs <decompiled.js> [<rows.tsv>]
//
// `for (let x of xs) { let x; if (x == null) … }` parses, and every name in it is declared, so
// undeclared.mjs, tdz.mjs and never.mjs all pass it; the body reads the inner `x`, which is
// `undefined`. `let NaN; … return NaN;` is the same with a global.
// <rows.tsv> gets `module<TAB>name<TAB>how<TAB>line<TAB>declaration<TAB>first read`, sorted; how is
//   hidden   a variable with no value of its own, of the name of one around it (a loop's item, a
//            parameter, a `let`), whose first use in its function is a
//            read no write can come before (none in a loop around both, none in a closure made above).
//            The app's own happens too: `let x; if (a == null) y = x; else …`
//   looped   the same read in a loop that writes the variable below it: the first round has no value
//            (htmlparser's `decodeHTML` added to an empty `sum` of its own)
//   lost     a variable of the name of one around it that is given a parameter and never read: a store
//            into the outer one that became a local (react-query's `setScheduler`)
//   throws   such a read is `x.y`, `x()` or `new x`, and a write follows: `let X; X.a; X = X_mod;`
//            (with no write at all, never.mjs counts it)
//   value    a variable named `NaN`, `Infinity` or `undefined` that something reads
// A temporary (`tmp5`) is no variable of the app's and crosses no function: hiding one is chance.
// The output is split at the module markers as undeclared.mjs splits it.
import fs from 'node:fs';
import * as acorn from 'acorn';
import jsx from 'acorn-jsx';
import * as eslintScope from 'eslint-scope';

const Parser = acorn.Parser.extend(jsx());
const [file, out] = process.argv.slice(2);
if (!file) {
  console.error('usage: node hidden.mjs <decompiled.js> [<rows.tsv>]');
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

const VALUES = new Set(['NaN', 'Infinity', 'undefined']);
const isUndefined = (e) => !e || (e.type === 'Identifier' && e.name === 'undefined');
// `x = x ?? {}`: the write comes first in the text and runs last.
const runs = (r) => (r.isRead() || !r.writeExpr ? r.identifier.range[0] : r.writeExpr.range[1]);
const rows = [];
const TEMPORARY = /^tmp\d*(_\d+)?$/;
const kinds = { hidden: 0, looped: 0, lost: 0, throws: 0, value: 0 };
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
  const loops = [];
  const patterns = [];
  const updates = [];
  const plain = new Set();
  const tags = new Set();
  const used = new Map();
  const collect = (node) => {
    if (/^(For|While|DoWhile)\w*Statement$/.test(node.type)) loops.push(node);
    if (node.type === 'ForStatement' && node.update) updates.push(node.update);
    if (node.type === 'AssignmentExpression' && node.left.type === 'Identifier') plain.add(node.left);
    if (node.type === 'JSXIdentifier') tags.add(node.name);
    if (/Pattern$/.test(node.type)) patterns.push(node);
    if (node.type === 'MemberExpression' && !node.optional) used.set(node.object, true);
    if ((node.type === 'CallExpression' && !node.optional) || node.type === 'NewExpression') used.set(node.callee, true);
    for (const key in node) {
      if (key === 'loc' || key === 'range') continue;
      const child = node[key];
      for (const c of Array.isArray(child) ? child : [child]) if (c && typeof c.type === 'string') collect(c);
    }
  };
  collect(ast);
  const row = (how, v, declared, read) => {
    kinds[how]++;
    const at = (n) => text[n - 1].trim().slice(0, 100).replace(/\t/g, ' ');
    rows.push([module, v.name, how, line + declared - 1, at(declared), at(read)]);
  };
  for (const scope of manager.scopes) {
    for (const v of scope.variables) {
      if (!v.defs.length) continue;
      const declared = v.defs[0].name.loc.start.line;
      const reads = v.references.filter((r) => r.isRead());
      const above = () => {
        let up = scope.upper;
        while (up && !(up.set.get(v.name)?.defs.length)) up = up.upper;
        return up && !TEMPORARY.test(v.name);
      };
      if (!reads.length) {
        // Only a parameter: `let c3 = arg0;` was a store. Any other value named and left unread
        // (`const result = f();`, one whose reader hermesc dropped) is only a name.
        const saved = v.references.find((w) => (plain.has(w.identifier) || (w.init && w.identifier === v.defs[0].node.id))
          && w.writeExpr?.type === 'Identifier' && scope.references.some((r) => r.identifier === w.writeExpr && r.resolved?.defs[0]?.type === 'Parameter'));
        if (saved && !tags.has(v.name) && v.defs.every((d) => d.type === 'Variable') && above()) row('lost', v, declared, saved.identifier.loc.start.line);
        continue;
      }
      if (VALUES.has(v.name)) {
        row('value', v, declared, reads[0].identifier.loc.start.line);
        continue;
      }
      // Set by nothing at its declaration, a `for (let x of …)` head included.
      if (v.defs.some((d) => d.type !== 'Variable' || !isUndefined(d.node.init))) continue;
      const own = v.references
        .filter((r) => r.from.variableScope === scope.variableScope && !(r.init && isUndefined(r.writeExpr)))
        .sort((a, b) => runs(a) - runs(b));
      if (!own.length || !own[0].isRead()) continue;
      // A write may still run before it: a round earlier, or from a closure made above.
      const at = own[0].identifier.range[0];
      const around = (n) => n.range[0] <= at && at < n.range[1];
      const inScope = loops.filter((n) => around(n) && n.range[0] >= scope.block.range[0] && n.range[0] >= v.defs[0].name.range[0]);
      const writes = v.references.filter((w) => w.isWrite() && !(w.init && isUndefined(w.writeExpr)));
      if (writes.some((w) => w.from.variableScope === scope.variableScope
        ? inScope.some((n) => n.range[0] <= w.identifier.range[0] && w.identifier.range[0] < n.range[1])
        : w.identifier.range[0] < at || inScope.length)) {
        // `for (…; x > y;) { … y = 1; }`'s update runs below the body.
        if (above() && !updates.some(around) && !writes.some((w) => w.identifier.range[0] < at)) row('looped', v, declared, own[0].identifier.loc.start.line);
        continue;
      }
      const node = own[0].identifier;
      // In a pattern's target the names before it are set already: `({ a, b: o[a.c] } = x)`.
      const throws = writes.length && used.get(node) && !patterns.some((n) => around(n) && writes.some((w) => around(n) && n.range[0] <= w.identifier.range[0] && w.identifier.range[0] < n.range[1]));
      if (throws) row('throws', v, declared, node.loc.start.line);
      else if (above()) row('hidden', v, declared, node.loc.start.line);
    }
  }
}
if (out) {
  const text = rows.map((r) => `${r.join('\t')}\n`).sort();
  fs.writeFileSync(out, text.join(''));
}
console.log(JSON.stringify({ ...kinds, unparsedChunks: unparsed }));
