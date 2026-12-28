// Patterns inside an array pattern: an object, an array, with defaults and holes.
function objects(state) { const [{ view, other }, set] = state; return view + other + set; }
function arrays(m) { const [a, [b, c], d] = m; return a + b + c + d; }
function pairs(list) { const out = []; for (const [k, { v }] of list) out.push(k + v); return out.join(); }
function deep(x) { const [[p, { q }], r] = x; return p + q + r; }
function first(entries) { return entries.map(([, { id }]) => id).join(); }
function last(entries) { return entries.map(([n, { id, m }]) => n + id + m).join(); }
function withDefault(x) { const [{ w } = { w: 9 }, z] = x; return w + z; }
function captured(x) { const [{ s }, t] = x; return () => s + t; }
print(objects([{ view: 1, other: 2 }, 3]), arrays([1, [2, 3], 4]), pairs([["a", { v: 1 }], ["b", { v: 2 }]]));
print(deep([["p", { q: "q" }], "r"]), first([[0, { id: 5 }], [0, { id: 6 }]]), last([["n", { id: 1, m: 2 }]]));
print(withDefault([undefined, 1]), withDefault([{ w: 2 }, 1]), captured([{ s: 3 }, 4])());
// The order: the inner read runs before the outer iterator goes on.
const log = [];
const it = { [Symbol.iterator]() { let n = 0; return { next() { log.push("next" + n); return { value: { get k() { log.push("k"); return n; } }, done: n++ > 5 }; }, return() { log.push("return"); return {}; } }; } };
function ordered(x) { const [{ k }, y] = x; return k + typeof y; }
print(ordered(it), log.join());
