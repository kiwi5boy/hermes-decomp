// The iterator protocol where no for-of or destructuring recogniser applies
// (the targets are captured): IteratorNext also writes the iterator (undefined
// when done, and the value is undefined then, not a generator's return value),
// and IteratorClose calls `return` only if the iterator is held and has one.
function pair(src) { let a, b; [a, b] = src; return () => a + "," + b; }
print(pair([1, 2])(), pair([7])());
function holes(s) { let a, c; [a, , c] = s; return () => a + "|" + c; }
print(holes([1, 2, 3])(), holes([1])());
function defs(s) { let a, b; [a = 10, b = 20] = s; return () => a + b; }
print(defs([1])(), defs([])(), defs([undefined, 5])());
function rest(s) { let a, r; [a, ...r] = s; return () => a + ":" + r.join(","); }
print(rest([1, 2, 3])(), rest([])());
let closed = 0;
const counted = {};
counted[Symbol.iterator] = function () {
  let i = 0;
  return {
    next() { return { done: i >= 5, value: i++ }; },
    return() { closed++; return {}; },
  };
};
function early(src) { let x, y; [x, y] = src; return () => x + y; }
print(early(counted)(), closed);
function brk(src) { let s = 0; for (const v of src) { if (v > 2) break; s += v; } return s; }
print(brk(counted), closed);
function* gen() { yield 1; yield 2; return 99; }
function three(src) { let a, b, c; [a, b, c] = src; return () => [a, b, c].join(","); }
print(three(gen())());
function* pairs(m) { for (const [k, v] of m) yield k + "=" + v; }
print([...pairs([[1, 2], [3, 4]])].join(" "));
