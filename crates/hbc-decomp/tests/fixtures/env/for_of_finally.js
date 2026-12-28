// versions: 96 98 99
// A generator stopped (.return, .throw) at each of its yields, in and around for...of
// loops and finallys: leaving a loop closes its iterator, then the finally runs.
function src(name, n) {
  let i = 0;
  return {
    [Symbol.iterator]() { return this; },
    next() { i++; return i > n ? { value: undefined, done: true } : { value: name + i, done: false }; },
    return() { print("close " + name); return {}; },
  };
}
function* around(n) { try { for (const x of src("a", n)) yield x; } finally { print("fin around"); } }
function* inside(n) { for (const x of src("b", n)) { try { yield x; } finally { print("fin inside " + x); } } }
function* both(n) {
  try {
    for (const x of src("c", n)) {
      try { yield x; } finally { print("inner"); }
    }
  } finally { print("outer"); }
}
function* twoLoops(n) {
  try {
    for (const x of src("d", n)) for (const y of src("e", n)) yield x + y;
  } finally { print("fin two"); }
}
function* apart(n) {
  for (const x of src("f", n)) yield x;
  try { yield "mid"; } finally { print("fin apart"); }
}
function* branchy(n, log) {
  try { for (const x of src("g", n)) { if (x === "g1") continue; yield x; } }
  finally { if (log) print("fin branchy"); }
}
function* early(n) {
  try { for (const x of src("h", n)) { if (x === "h2") return "early"; yield x; } }
  finally { print("fin early"); }
}
function* closing(n) {
  const it = src("k", n);
  try { yield it.next().value; } finally { it.return(); print("fin closing"); }
}
function run(name, make, takes, how) {
  print("-- " + name + " " + takes + " " + how);
  const g = make();
  try {
    for (let i = 0; i < takes; i++) { const r = g.next(); print(JSON.stringify(r)); }
    print(JSON.stringify(how === "return" ? g.return(7) : g.throw(new Error("boom"))));
    print(JSON.stringify(g.next()));
  } catch (e) { print("threw " + e.message); }
}
const all = { around: () => around(2), inside: () => inside(2), both: () => both(2), twoLoops: () => twoLoops(2),
  apart: () => apart(1), branchy: () => branchy(3, true), quiet: () => branchy(3, false), early: () => early(3), closing: () => closing(2) };
for (const name of Object.keys(all))
  for (let takes = 0; takes < 6; takes++)
    for (const how of ["return", "throw"]) run(name, all[name], takes, how);
