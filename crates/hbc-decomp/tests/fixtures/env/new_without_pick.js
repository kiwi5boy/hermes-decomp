// `new C(a)` of a constructor hermesc knows and still constructs: with no `SelectObject`,
// the object itself is used where C returns nothing, the call's result where C returns one.
(function () {
var M = globalThis.M = {};
// Built the way TypeScript builds a class: hermesc knows what C returns, not which
// function it is, and keeps the `Construct`.
var Args = (function () {
  function Args(method, args) {
    try { this.method = method; this.args = args; } catch (e) { print(e); }
  }
  Args.prototype.show = function () { return this.method + ":" + this.args; };
  return Args;
})();
var Boxed = (function () {
  function Boxed(v) {
    try { this.lost = v; } catch (e) { print(e); }
    return { boxed: v };
  }
  Boxed.prototype.show = function () { return "never"; };
  return Boxed;
})();
function Plain(v) { try { this.lost = v; } catch (e) { print(e); } return { plain: v }; }
M.either = function (a, b) {
  var n;
  if (a) { a = String(a); n = new Args("first", a); }
  if (b) { b = [b].map(String).join(); n = new Args("second", b); }
  if (!n) throw Error("none");
  return n.show();
};
M.plain = function (a) { var b = new Plain(a); return [b.plain, b.lost].join(); };
M.stored = function (o, a) { o.queue = new Args("store", a); return o; };
M.returned = function (a) { return new Args("return", a); };
M.passed = function (f, a) { return f.call(null, new Args("pass", a)); };
M.many = function (f, a) { return f(1, 2, 3, 4, new Args("many", a), 6); };
M.method = function (a) { return new Args("method", a).show(); };
M.branch = function (a, b) { var n = new Args("branch", a); if (b) n.args = b; else print("no b"); return n; };
M.loop = function (k) { var out = []; for (var i = 0; i < k; i++) out.push(new Args("loop", i)); return out; };
M.dropped = function (a) { new Args("drop", a); return a; };
M.boxed = function (a) { var b = new Boxed(a); return [b.boxed, b.lost].join(); };
M.boxedBranch = function (a, k) { var b = new Boxed(a); if (k) b.boxed = k; return b; };
var show = function (x) { return x instanceof Args ? x.show() : "not Args"; };
print(show(M.stored({}, 1).queue), show(M.returned(2)), M.passed(show, 3), M.method(4));
print(M.many(function (a, b, c, d, e, f) { return [a, b, c, d, show(e), f].join(); }, 5));
print(show(M.branch(6)), show(M.branch(6, 7)), M.loop(3).map(show).join(), String(M.dropped(8)));
print(M.either(1, 0), M.either(0, 2), M.either(1, 2));
print(M.boxed(9), M.plain(12), String(M.boxedBranch(10).boxed), String(M.boxedBranch(10, 11).boxed), Args.prototype.method === undefined);
})();
