// A `catch` that goes on past the code right behind its `try`, which can throw.
(function () {
  function may(m) { if (m > 1) throw new Error("big " + m); return m; }
  function note(m) { print("note", m); if (m === 0) throw new Error("zero"); return m * 10; }
  function ends(a, b) { var r = b; if (b) { r = (function () { try { may(a); } catch (e) { return e.message; } return note(a); })(); } return "e " + r; }
  function loop(l) { var out = []; for (var i = 0; i < l.length; i++) { var r = (function () { try { may(l[i]); } catch (e) { return e.message; } return note(l[i]); })(); out.push(r); } return out.join(); }
  function goes(l) { var out = []; for (var x of l) { lab: { try { may(x); } catch (e) { out.push(e.message); break lab; } out.push(note(x)); } out.push("|"); } return out.join(""); }
  print(ends(1, 1), ends(2, 1), ends(2, 0)); print(loop([1, 2, 1])); print(goes([1, 3, 1]));
  try { print(ends(0, 1)); } catch (e) { print("out", e.message); }
})();
