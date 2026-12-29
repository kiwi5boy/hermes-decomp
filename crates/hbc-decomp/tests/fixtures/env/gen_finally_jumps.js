// A `finally` that jumps, in a generator: `break` and `continue` drop what the `try` was left with.
(function () {
  function drain(it, how) {
    var out = [];
    try {
      var r = it.next(); out.push(JSON.stringify(r));
      while (!r.done) { r = how && out.length === 2 ? it[how](how === "throw" ? new Error("t") : "R") : it.next(out.length); out.push(JSON.stringify(r)); }
    } catch (e) { out.push("threw " + e.message); }
    return out.join(" ");
  }
  function* loop(n) { for (var i = 0; i < n; i++) { try { yield i; } finally { if (i === 1) break; else continue; } } return "L" + i; }
  var g = [["loop", loop]];
  for (var i = 0; i < g.length; i++) for (var n = 1; n < 8; n += 3)
    print(g[i][0], n, "|", drain(g[i][1](n)), "|", drain(g[i][1](n), "return"), "|", drain(g[i][1](n), "throw"));
})();
