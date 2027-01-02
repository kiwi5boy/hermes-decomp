// Turn decompiled output into scripts hermesc compiles, for recompile_check.py.
//
// Each `// === Module N` section becomes one function named __m_N: an import is a call of the
// loader, as is the `require` codegen binds, an export a store on the exports parameter, JSX a
// jsx() call, and `import(…)` the call Metro makes of it. With --lower (Hermes before v98, which
// has neither), a class becomes a function with prototype stores and an async
// function a generator whose `await` is `yield`. The result is only compiled, never run: it has
// to hold the same names, strings and calls, not to behave the same.
//
// usage: node recompile_wrap.mjs <out.js> <work dir> <modules per batch> [--lower] [--modules]
//   writes <work dir>/w<i>.json, each a list of [module id, text]
import fs from 'node:fs';
import { createRequire } from 'node:module';
const req = createRequire(import.meta.url);
const Parser = req('acorn').Parser.extend(req('acorn-jsx')());

const [, , input, work, size, ...flags] = process.argv;
const lower = flags.includes('--lower');
const named = flags.includes('--modules');
const parts = fs.readFileSync(input, 'utf8').split(/^(?=\/\/ === Module -?\d+)/m).filter((p) => /^\/\/ === Module -?\d/.test(p));
const ids = new Set(parts.map((p) => Number(p.match(/-?\d+/)[0])));

// With --modules, for module_check.py: each use of an import inside a function is `mod$N`, N the
// module, or `mod$N.x` for `import { x }`, and so are `require("name" /* N */)` and a loader kept in a
// variable, `tmp2(304)`. A worklet's id, a hash, is left: ours prints most of those in place.
function mark(ast, p) {
  const top = new Map();
  const numbered = (s, end) => p.slice(s.end, end).match(/\/\* (\d{1,6}) \*\//)?.[1] ?? String(s.value).match(/^module_(\d{1,6})$/)?.[1];
  for (const n of ast.body) {
    if (n.type !== 'ImportDeclaration') continue;
    const id = numbered(n.source, n.end);
    if (id) for (const s of n.specifiers) top.set(s.local.name, `mod$${id}${s.type === 'ImportSpecifier' ? `.${s.imported.name}` : ''}`);
  }
  const names = (x, out) => {
    if (!x) return;
    if (x.type === 'Identifier') out.add(x.name);
    else if (x.type === 'ObjectPattern') x.properties.forEach((q) => names(q.type === 'RestElement' ? q.argument : q.value, out));
    else if (x.type === 'ArrayPattern') x.elements.forEach((q) => names(q, out));
    else if (x.type === 'AssignmentPattern') names(x.left, out);
    else if (x.type === 'RestElement') names(x.argument, out);
  };
  const isFn = (n) => /Function/.test(n.type);
  const declared = (n) => {
    const out = new Set();
    if (isFn(n)) {
      n.params.forEach((q) => names(q, out));
      if (n.id && n.type === 'FunctionExpression') out.add(n.id.name);
    }
    if (n.type === 'CatchClause') names(n.param, out);
    const list = n.type === 'BlockStatement' ? n.body : n.type === 'SwitchStatement' ? n.cases.flatMap((c) => c.consequent)
      : /^For/.test(n.type) ? [n.init ?? n.left].filter(Boolean) : [];
    for (const s of list) {
      if (s.type === 'VariableDeclaration') s.declarations.forEach((d) => names(d.id, out));
      else if (s.id && /Declaration$/.test(s.type)) out.add(s.id.name);
    }
    return out;
  };
  const go = (n, up, hidden, inside) => {
    const within = inside || isFn(n);
    const own = within ? declared(n) : null;
    if (own?.size) hidden = [...hidden, own];
    if (inside && n.type === 'CallExpression' && n.callee.type === 'Identifier' && n.arguments.length === 1) {
      const given = n.arguments[0];
      const id = typeof given.value === 'number' ? ids.has(given.value) && given.value
        : /^(require|importDefault|importAll)$/.test(n.callee.name) && typeof given.value === 'string' && numbered(given, n.end);
      if (id) n.mod = `mod$${id}`;
      if (id) return;
    }
    if (inside && /^(JSX)?Identifier$/.test(n.type) && top.has(n.name) && !hidden.some((h) => h.has(n.name))) {
      const member = /^(JSX)?MemberExpression$/.test(up.type) && up.property === n && !up.computed;
      const key = /^(Property|MethodDefinition|PropertyDefinition)$/.test(up.type) && up.key === n && !up.computed;
      if (up.type === 'Property' && up.shorthand) up.mod = top.get(n.name);
      else if (!member && !key && !/^(LabeledStatement|BreakStatement|ContinueStatement|JSXAttribute|JSXClosingElement)$/.test(up.type)) n.mod = top.get(n.name);
      return;
    }
    for (const k in n) {
      const v = n[k];
      if (Array.isArray(v)) v.forEach((x) => x && x.type && go(x, n, hidden, within));
      else if (v && v.type) go(v, n, hidden, within);
    }
  };
  go(ast, { type: '' }, [], false);
}

// `imported`: the modules `p` imports with `import(…)`, by where `__deps` has them; 0 is every other import.
function wrap(p, imported) {
  const ast = Parser.parse(p, { ecmaVersion: 'latest', sourceType: 'module', allowReturnOutsideFunction: true });
  const str = JSON.stringify;
  if (named) mark(ast, p);
  const kids = (n) => {
    const out = [];
    for (const k in n) {
      const v = n[k];
      if (Array.isArray(v)) v.forEach((x) => x && x.type && out.push(x));
      else if (v && v.type) out.push(v);
    }
    return out.sort((a, b) => a.start - b.start || b.end - a.end);
  };
  // The source of `n`, with its children rewritten. A child spanning the same text as one
  // already printed (a shorthand property's key and value) is skipped.
  const plain = (n) => {
    let out = '';
    let at = n.start;
    for (const k of kids(n)) {
      if (k.start < at) continue;
      out += p.slice(at, k.start) + g(k);
      at = k.end;
    }
    return out + p.slice(at, n.end);
  };
  const params = (f) => `(${f.params.map(g).join(', ')})`;
  // A function as `function*` where it was async; an arrow's expression body becomes a return.
  const fn = (f, name = '') => {
    const star = f.async || f.generator ? '*' : '';
    const body = f.body.type === 'BlockStatement' ? g(f.body) : `{ return ${g(f.body)}; }`;
    return `function${star} ${name}${params(f)}${body}`;
  };
  // `<div>` is the string, `<View>` and `<ns.View>` are variables, whatever `ns`'s case.
  const member = (x) => (x.type === 'JSXMemberExpression' ? `${member(x.object)}.${x.property.name}` : x.mod ?? x.name);
  const jsxName = (x) =>
    x.type === 'JSXMemberExpression' ? member(x)
      : x.type === 'JSXNamespacedName' ? str(`${x.namespace.name}:${x.name.name}`)
        : x.mod ?? (/^[a-z]/.test(x.name) ? str(x.name) : x.name);
  const attrValue = (v) =>
    v === null ? 'true' : v.type === 'JSXExpressionContainer' ? g(v.expression) : v.type === 'Literal' ? str(v.value) : g(v);
  const attrName = (x) => str(x.type === 'JSXNamespacedName' ? `${x.namespace.name}:${x.name.name}` : x.name);
  const children = (list) =>
    list.map((x) => {
      if (x.type === 'JSXText') return x.value.trim() ? str(x.value.trim()) : null;
      if (x.type === 'JSXSpreadChild') return `...${g(x.expression)}`;
      if (x.type === 'JSXExpressionContainer') return x.expression.type === 'JSXEmptyExpression' ? null : g(x.expression);
      return g(x);
    }).filter(Boolean);

  const key = (m) => (m.computed ? g(m.key) : str(m.key.name ?? String(m.key.value)));
  // Classes are lowered inside out, so `super` needs the innermost class: every one is __S.
  function lowerClass(c) {
    const name = c.id ? c.id.name : '__C';
    const at = (m) => (m.static ? name : `${name}.prototype`);
    const own = [];
    const fields = [];
    let ctor = c.superClass ? '() { __S.apply(this, arguments);' : '() {';
    let end = '}';
    for (const m of c.body.body) {
      if (m.type === 'StaticBlock') own.push(`(function () {${m.body.map(g).join('\n')}})();`);
      else if (m.type === 'PropertyDefinition') {
        const v = m.value ? g(m.value) : 'undefined';
        if (m.static) own.push(`${name}[${key(m)}] = ${v};`);
        else fields.push(`this[${key(m)}] = ${v};`);
      } else if (m.kind === 'constructor') {
        ctor = `${params(m.value)} {`;
        end = `${m.value.body.body.map(g).join('\n')}}`;
      } else if (m.kind === 'method') own.push(`${at(m)}[${key(m)}] = ${fn(m.value)};`);
      else own.push(`Object.defineProperty(${at(m)}, ${key(m)}, { ${m.kind}: ${fn(m.value)} });`);
    }
    const parent = c.superClass ? g(c.superClass) : '';
    return `(function (__S) { function ${name}${ctor}${fields.join('\n')}${end}\n${own.join('\n')}\nreturn ${name}; })(${parent})`;
  }

  function g(n) {
    if (n.mod) return n.type === 'Property' ? `${p.slice(n.key.start, n.key.end)}: ${n.mod}` : n.mod;
    switch (n.type) {
      case 'JSXElement': {
        // `key` is jsx()'s third argument, not a prop.
        const attributes = n.openingElement.attributes;
        const keyed = attributes.find((x) => x.type === 'JSXAttribute' && x.name.name === 'key');
        const props = attributes.filter((x) => x !== keyed).map((x) =>
          x.type === 'JSXSpreadAttribute' ? `...${g(x.argument)}` : `${attrName(x.name)}: ${attrValue(x.value)}`);
        const c = children(n.children);
        if (c.length) props.push(`children: ${c.length > 1 || c[0].startsWith('...') ? `[${c.join(', ')}]` : c[0]}`);
        // Not `jsx`: our text may have one of its own, and the call would be that one.
        return `__jsx(${jsxName(n.openingElement.name)}, { ${props.join(', ')} }${keyed ? `, ${attrValue(keyed.value)}` : ''})`;
      }
      case 'JSXFragment':
        return `__jsx(Fragment, { children: [${children(n.children).join(', ')}] })`;
      case 'ImportDeclaration':
        return n.specifiers.map((s) => {
          const load = '__load(__deps[0])';
          const from = s.type === 'ImportSpecifier' ? `${load}[${str(s.imported.name ?? s.imported.value)}]` : load;
          return `var ${s.local.name} = ${from};`;
        }).join(' ') || '__load(__deps[0]);';
      // Metro's call for `import("./x")`, which hermesc does not compile: of `asyncRequire`, with
      // the module, the list of bundles and, where the app has it, the path as written. The module
      // is read off a list of ours, as the app reads it off its own: wrap.json has the ids printed
      // beside the names, for input_check.py. Without one it is no module's.
      case 'ImportExpression': {
        const id = Number(p.slice(n.source.end, n.end).match(/\/\* (\d+) \*\//)?.[1] ?? -1);
        const at = imported.indexOf(id, 1) > 0 ? imported.indexOf(id, 1) : imported.push(id) - 1;
        return `__load(__deps[0])(__deps[${at}], __deps.paths${/^["']\.\.?\//.test(g(n.source)) ? `, ${g(n.source)}` : ''})`;
      }
      case 'ExportAllDeclaration':
        return `${n.exported ? `__exports[${str(n.exported.name ?? n.exported.value)}] = ` : ''}__load(__deps[0]);`;
      case 'ExportDefaultDeclaration': {
        const d = n.declaration;
        if (d.type === 'FunctionDeclaration' || d.type === 'ClassDeclaration') {
          return d.id ? `${g(d)}; __exports.default = ${d.id.name};`
            : `__exports.default = ${d.type === 'ClassDeclaration' ? (lower ? lowerClass(d) : plain(d)) : `(${lower ? fn(d) : plain(d)})`};`;
        }
        return `__exports.default = (${g(d)});`;
      }
      case 'ExportNamedDeclaration': {
        if (n.declaration) {
          const d = n.declaration;
          const names = d.id ? [d.id.name] : d.declarations.map((x) => x.id.name).filter(Boolean);
          return `${g(d)}; ${names.map((x) => `__exports.${x} = ${x};`).join(' ')}`;
        }
        return n.specifiers.map((s) => {
          const to = str(s.exported.name ?? s.exported.value);
          const what = s.local.name ?? s.local.value;
          return `__exports[${to}] = ${n.source ? `__load(__deps[0]).${what}` : what};`;
        }).join(' ');
      }
    }
    if (lower) {
      switch (n.type) {
        case 'ClassDeclaration':
          return `var ${n.id.name} = ${lowerClass(n)};`;
        case 'ClassExpression':
          return lowerClass(n);
        case 'FunctionDeclaration':
        case 'FunctionExpression':
          if (n.async) return n.type === 'FunctionExpression' ? `(${fn(n, n.id?.name)})` : fn(n, n.id.name);
          break;
        case 'ArrowFunctionExpression':
          if (n.async) return `(${fn(n)})`;
          break;
        case 'Property':
          if (n.value.async && (n.method || n.value.type === 'FunctionExpression')) {
            return `${n.computed ? `[${g(n.key)}]` : key(n)}: ${fn(n.value)}`;
          }
          break;
        case 'AwaitExpression':
          return `(yield ${g(n.argument)})`;
        case 'ForOfStatement':
          return `for (${g(n.left)} of ${g(n.right)}) ${g(n.body)}`;
        case 'CallExpression':
          if (n.callee.type === 'Super') return `__S.call(${['this', ...n.arguments.map(g)].join(', ')})`;
          break;
        case 'Super':
          return '__S.prototype';
        case 'PrivateIdentifier':
          return `__p_${n.name}`;
      }
    }
    return plain(n);
  }
  // The line codegen binds a kept `require(...)` with. The app calls its loader parameter there.
  const own = (n) => /^const (?:require = globalThis\.__r|(importDefault|importAll) = globalThis\.__r\.\1);$/.test(p.slice(n.start, n.end));
  return ast.body.map((n) => (own(n) ? `var ${n.declarations[0].id.name} = __load;` : g(n))).join('\n');
}

const failed = [];
const imports = {};
let batch = [];
let count = 0;
const flush = () => {
  if (batch.length) fs.writeFileSync(`${work}/w${count++}.json`, JSON.stringify(batch));
  batch = [];
};
for (const p of parts) {
  const id = Number(p.match(/^\/\/ === Module (-?\d+)/)[1]);
  const imported = [-1];
  try {
    batch.push([id, `globalThis["m${id}"] = function __m_${String(id).replace("-", "n")}(__load, __exports, __deps) {\n${wrap(p, imported)}\n};\n`]);
  } catch (e) {
    failed.push([id, String(e.message).slice(0, 120)]);
  }
  if (imported.length > 1) imports[id] = imported;
  if (batch.length >= Number(size)) flush();
}
flush();
fs.writeFileSync(`${work}/wrap.json`, JSON.stringify({ modules: parts.length, batches: count, failed, imports }));
