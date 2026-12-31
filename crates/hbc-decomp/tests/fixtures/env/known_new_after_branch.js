// `n = new C(a)` of a constructor hermesc knows and that may return an object, first used past a branch.
(function () {
function Num(v) {
  if (!(this instanceof Num)) return new Num(v);
  try { this.v = v instanceof Num ? v.v : v; } catch (e) { print(e); }
}
Num.prototype.times = function (n) { return new Num(this.v * n.v); };
var M = globalThis.M = {};
M.round = function (self, m) {
  var n = new Num(self);
  if (m == null) m = 1; else if (m < 0) throw Error("bad " + m);
  n.v = Math.round(n.v) + m;
  return n;
}
M.power = function (n, big, neg) {
  var half, odd;
  if (big) {
    half = new Num(0.5);
    if (neg) n.s = 1;
    odd = n.v % 2 === 1;
  } else {
    odd = 2;
  }
  return [half ? n.times(half).v : "none", odd].join();
}
M.larger = function (a, b, k) {
  var x = new Num(a), y = new Num(b), out = 0;
  for (var i = 0; i < k; i++) out += i;
  if (k > 2) x.v = out;
  return x.v > y.v ? x : y;
}
M.pick = function (v, k) {
  var n = new Num(v);
  switch (k) { case 1: return n.v + 1; case 2: return n; case 3: return "three"; default: n.v = k; }
  return n;
}
var one = new Num(1.6), kept = M.round(one);
print([kept.v, one.v, kept === one].join(), M.round(one, 4).v, Num.prototype.v === undefined);
print(M.power(new Num(9), true, true), M.power(new Num(8), true, false), M.power(new Num(8), false, true));
print(M.larger(5, 3, 0).v, M.larger(5, 3, 4).v, M.larger(1, 3, 1).v, Num.prototype.v === undefined);
print(M.pick(4, 1), M.pick(4, 2).v, M.pick(4, 3), M.pick(4, 7).v, Num.prototype.v === undefined);
})();
