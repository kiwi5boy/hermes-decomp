// versions: 98 99
// A default that suspends: a `.return()` or `.throw()` there closes the iterator. v96's VM
// does not close it, so its bytecode is no reference.
function log(...a) { print(a.map((x) => JSON.stringify(x)).join(" ")); }
let n = 0; function side(x) { print("side", x); return x + ++n; }
function src(...xs) { let i = 0; return { [Symbol.iterator]() { return this; }, next() { print("next", i); return i < xs.length ? { value: xs[i++], done: false } : { value: undefined, done: true }; }, return() { print("return"); return {}; } }; }
function* susp(s) { const [a = yield 7, b = yield 8] = s; yield [a, b]; }
for (const how of ["return", "throw"]) for (const xs of [[], [1], [1, 2], [undefined, 2]]) for (let stop = 0; stop < 5; stop++) {
  print(how, xs.length, stop);
  const g = susp(src(...xs));
  for (let i = 0; i < stop; i++) log(g.next("s" + i));
  try { log(g[how]("R")); } catch (e) { print("threw", e); }
}
