// versions: 96 98 99
// Array patterns: holes, defaults that call or read an earlier element, a rest element,
// targets a closure captures or a branch swaps. The source prints each step and its close.
function log(...a) { print(a.map((x) => JSON.stringify(x)).join(" ")); }
let n = 0; function side(x) { print("side", x); return x + ++n; }
function src(...xs) { let i = 0; return { [Symbol.iterator]() { return this; }, next() { print("next", i); return i < xs.length ? { value: xs[i++], done: false } : { value: undefined, done: true }; }, return() { print("return"); return {}; } }; }
function plain(s) { const [a, b, c] = s; return [a, b, c]; }
function hole(s) { const [, b, , d] = s; return [b, d]; }
function deflt(s) { const [a, b = 5, c = "x"] = s; return [a, b, c]; }
function call(s) { const [a = side(1), b = side(2)] = s; return [a, b]; }
function ref(s) { const [a, b = a] = s; return [a, b]; }
function capt(s) { const [a, b = 3] = s; return () => [a, b]; }
function branch(s, w) { let x = 0, y = 0; if (w) { [x, y] = s; } else { [y, x] = s; } return [x, y]; }
function member(s) { const o = {}; [o.x, o.y] = s; return o; }
function swap(a, b) { [a, b] = [b, a]; return [a, b]; }
function objd(s) { const [a, o = {}] = s; return [a, o]; }
function nest(s) { const [a, { p, q = 4 }] = s; return [a, p, q]; }
function nestd(s) { const [a, { p } = {}] = s; return [a, p]; }
function rest(s) { const [a, ...r] = s; return [a, r]; }
function deep(s) { const [[a, b], c] = s; return [a, b, c]; }
function loop(ss) { const out = []; for (const [k, v = 9] of ss) out.push(k, v); return out; }
function unread(s) { const [a = side(3), b] = s; return b; }
function param([a, b = 2], c) { return [a, b, c]; }
const fs = { plain, hole, deflt, call, ref, member, objd, unread, param, rest };
for (const k in fs) for (const xs of [[], [1], [1, 2], [undefined, 2], [undefined, undefined, 3], [1, 2, 3, 4, 5]]) { print(k, xs.length); log(fs[k](src(...xs))); }
for (const w of [true, false]) log(branch(src(1, 2), w));
log(capt(src(1))(), capt(src(1, 2))());
log(swap(1, 2)); log(nest(src(1, { p: 2 }))); log(nestd(src(1))); log(deep(src(src(1, 2), 3))); log(loop([src(1), src(2, 3)]));
try { nest(src(1)); } catch (e) { print(e.name); }
