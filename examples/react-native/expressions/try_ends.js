// What follows a `try` runs outside it: a throw there must not reach the
// `catch`, nor run the `finally` again. Each log call may be the one to throw.
var bad = "", out = [];
function log(x){ out.push(x); if (x === bad) throw "E" + x; return x; }
var all = {
  after: function(){ try { log("a"); } catch (e) { log("c" + e); return "caught"; } log("b"); return "end"; },
  once: function(){ try { log("a"); } finally { log("b"); log("c"); } log("d"); },
  nested: function(){ try { log("a"); } finally { try { log("b"); } finally { log("c"); } } return log("d"); },
  both: function(){ try { return log("a"); } catch (e) { log("b"); throw e; } finally { log("c"); } },
  loop: function(){ for (var i = 0; i < 2; i++) { try { log("a" + i); } finally { log("b" + i); } log("d"); } },
};
// The value saved before the `try` goes back, not the one the `try` left.
var held = { cap: 1 };
all.saved = function(){ var prev = held.cap; try { held.cap = 2; log("a"); log(held.cap); } finally { held.cap = prev; } return held.cap; };
all.slot = (function(){ var cap = 1; return function(){ var prev = cap, r; try { cap = 2; r = [log("a"), cap]; } finally { cap = prev; } return r.concat(cap).join(); }; })();
for (var name in all) for (var b of ["", "a", "b", "c", "d", "a1", "b0", "b1"]) {
  bad = b; out = [];
  try { out.push("= " + all[name]()); } catch (e) { out.push("threw " + e); }
  print(name, b, out.join(","), held.cap);
}
