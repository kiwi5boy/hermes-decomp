// versions: 96 98 99
// Array patterns in a generator: the elements are slots, and v98/v99 leave labels of the
// `try` around the pattern that nothing stores.
function log(...a) { print(a.map((x) => JSON.stringify(x)).join(" ")); }
let n = 0; function side(x) { print("side", x); return x + ++n; }
function src(...xs) { let i = 0; return { [Symbol.iterator]() { return this; }, next() { print("next", i); return i < xs.length ? { value: xs[i++], done: false } : { value: undefined, done: true }; }, return() { print("return"); return {}; } }; }
function* plain(s) { const [a, b, c] = s; yield a; yield b; yield c; }
function* hole(s) { const [, b, , d] = s; yield b; yield d; }
function* deflt(s) { const [a, b = 5, c = "x"] = s; yield a; yield [b, c]; }
function* call(s) { const [a = side(1), b = side(2)] = s; yield a; yield b; }
function* loop(s) { for (const [k, v = 9] of [s, [4]]) { yield k; yield v; } }
function* capt(s) { const [a, b = 3] = s; yield 1; yield (() => [a, b])(); }
function* objd(s) { const [a, o = {}] = s; yield a; yield o; }
function* sent() { const [a, b = 5] = yield 1; yield [a, b]; }
const fs = { plain, hole, deflt, call, loop, capt, objd };
for (const k in fs) for (const xs of [[], [1], [1, 2], [undefined, 2], [undefined, undefined, 3], [1, 2, 3, 4, 5]]) for (let stop = 0; stop < 5; stop++) { print(k, xs.length, stop); const g = fs[k](src(...xs)); for (let i = 0; i < stop; i++) log(g.next("s" + i)); log(g.return("R")); }
const g = sent(); g.next(); log(g.next(src(1)));
async function as(s) { const [a, b = await 6] = s; await 0; return [a, b]; }
as(src(1)).then(log).then(() => as(src(1, 2))).then(log);
