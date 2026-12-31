// A comparison compared again: `a !== (b === c)` is not `a !== b === c`.
var o = { last: true, a: 7, n: 0, check: function () { this.n++; } };
function one(s) { if (o.last !== (s === "active")) o.check(); return o.n; }
function two(s, f) { if ((o.a === 7) === (s === f)) o.check(); return o.n; }
function memo(c, x, y) {
  if (c[0] !== (x === y)) { o.check(); c[0] = x === y; }
  return o.n;
}
function not(c, x, y) { var t = !(x === y); if (c[0] !== t) o.check(); return o.n; }
function value(c, x, y) { return c[0] === !(x == y); }
function loose(x, y, z) { return (x == y) != (y == z); }
function sum(x, y) { return -!(x === y) + !(x !== y) * 2; }
function both(x, y, z) { return [(x < y) === (y < z), (x === y) < z, !((x === y) === z)].join(); }
print([one("active"), one("x"), one("active")].join());
print([two(1, 1), two(1, 2)].join());
print([memo([true], 1, 1), memo([false], 1, 1), memo([1], 2, 1)].join());
print([not([true], 1, 2), not([true], 1, 1)].join());
print([value([true], 1, 2), value([true], 1, 1), value([1], 2, 1)].join());
print([loose(1, 1, 2), loose(1, 1, 1), sum(1, 2), sum(1, 1)].join());
print(both(1, 2, 3)); print(both(1, 1, true)); print(both(3, 2, false));
