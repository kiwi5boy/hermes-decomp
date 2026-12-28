// versions: 98 99
// Parameter defaults: the values, the order they run in, and the `length`.
const K = 7; let hits = 0; const g = () => ++hits;
const fs = {
  one(a, b = 2) { return [a, b]; },
  first(a = 1, b, c = "x") { return [a, b, c]; },
  call(a, b = g(), c = g() + 1) { return [a, b, c]; },
  earlier(a, b = a, c = b + 1) { return [a, b, c]; },
  obj(a = {}, b = []) { a.z = 1; b.push(2); return [a, b]; },
  outer(a = K, b = Math.max(1, 2)) { return a + b; },
  cap(a = 3, b = 4) { const f = () => a + b; a = f(); return f(); },
  capw(a, b = 5) { const f = () => { b++; return b; }; f(); return b; },
  fnd(a, cb = (x) => x * 2) { return cb(a); },
  fnc(a, cb = () => a) { a = 9; return cb(); },
  src_test(a, b) { if (b === undefined) { b = 2; } return [a, b]; },
  rest(a = 1, ...r) { return [a, r]; },
  args(a, b = 2) { return [arguments.length, a, b]; },
  destr({ p, q = 2 } = {}, r = 3) { return [p, q, r]; },
  adestr([p, q = 2] = [1], r = 3) { return [p, q, r]; },
  loop(a, n = 3) { let t = a; for (let i = 0; i < n; i++) t += i; return t; },
  nul(a, b = null, c = undefined) { return [a, b, c]; },
  cond(a, b = a ? 1 : 2) { return [a, b]; },
  thr(a = (() => { throw "req"; })()) { return a; },
  *gen(a = 1, b = a + 1) { yield a; yield b; },
  unused(a, b = g()) { return a; },
};
class C { constructor(a, b = 2) { this.v = [a, b]; } m(a = 1) { return a; } static s(a, b = 3) { return [a, b]; } set x(v = 4) { this.v = v; } }
function decl(a, b = "d") { return a + b; } const arrow = (a, b = 1) => a + b; const arrow1 = (a = 1) => ({ a });
fs.decl = decl; fs.arrow = arrow; fs.arrow1 = arrow1; fs.ctor = (...a) => new C(...a).v; fs.m = (...a) => new C().m(...a); fs.s = C.s; fs.setter = (v) => { const c = new C(); c.x = v; return c.v; };
// Defaults of several statements, or that capture a parameter, still print in the body.
const open = new Set(["call", "cond", "thr", "unused", "fnc", "destr", "adestr"]);
for (const k in fs) { print("#" + k, open.has(k) ? "" : fs[k].length); for (const args of [[], [5], [5, 6], [undefined, 6], [null, null, null], [{ p: 1 }, undefined, 3]]) { try { let r = fs[k](...args); if (r && r.next) r = [...r]; print(JSON.stringify(r), hits); } catch (e) { print("threw"); } } }
print(C.length, C.prototype.m.length);
