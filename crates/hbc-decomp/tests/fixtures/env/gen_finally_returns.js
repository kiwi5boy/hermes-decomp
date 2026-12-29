// A `finally` that returns, in a generator: it ends whatever way the `try` was left.
(function () {
  function drain(it, how) {
    var out = [];
    try {
      var r = it.next(); out.push(JSON.stringify(r));
      while (!r.done) { r = how && out.length === 2 ? it[how](how === "throw" ? new Error("t") : "R") : it.next(out.length); out.push(JSON.stringify(r)); }
    } catch (e) { out.push("threw " + e.message); }
    return out.join(" ");
  }
  function* plain(n) { try { yield n; yield n + 1; } finally { return "f"; } }
  function* body(n) { try { if (n > 5) throw new Error("x"); yield n; return "b"; } finally { return "f" + n; } }
  function* some(n) { try { yield n; if (n === 2) return "b"; yield 9; } finally { if (n < 3) return "f"; print("fin", n); } yield "after"; return "end"; }
  function* pause(n) { try { yield n; } finally { var g = yield "in"; return g; } }
  function* both(n) { try { yield n; throw new Error("y"); } catch (e) { yield e.message; } finally { return "z"; } }
  var g = [["plain", plain], ["body", body], ["some", some], ["pause", pause], ["both", both]];
  for (var i = 0; i < g.length; i++) for (var n = 1; n < 8; n += 3)
    print(g[i][0], n, "|", drain(g[i][1](n)), "|", drain(g[i][1](n), "return"), "|", drain(g[i][1](n), "throw"));
})();
