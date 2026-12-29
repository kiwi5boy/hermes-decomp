// A generator's defaults run at the call, not at its first step.
(function () {
  function boom(m) { throw new Error(m); }
  function* one(a = boom("one")) { print("in one"); yield a; }
  function* many(a = (print("many"), 1), b = a ? (print("yes"), 2) : 3) { print("in many", a, b); yield a + b; }
  function* caught(a = (function () { try { return boom("x"); } catch (e) { return e.message; } })()) { yield a; }
  function* pattern({ p, q = p } = boom("pattern")) { print("in pattern"); yield p + q; }
  async function later(a = boom("later")) { print("in later"); return a; }
  function run(name, f, x) {
    var it;
    try { it = f(x); print(name, "called"); } catch (e) { print(name, "threw at the call", e.message); return; }
    if (it.then) { it.then(function (v) { print(name, v); }, function (e) { print(name, "rejected", e.message); }); return; }
    try { var r = it.next(); print(name, r.then ? "promise" : r.value); } catch (e) { print(name, "threw at a step", e.message); }
  }
  run("one", one); run("one", one, 7); run("many", many); run("many", many, 5); run("caught", caught);
  run("pattern", pattern); run("pattern", pattern, { p: 1 }); run("later", later); run("later", later, 3);
})();
