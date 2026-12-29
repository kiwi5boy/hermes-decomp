// A helper inlined into its caller, whose `catch` returns the value.
(function () {
  function boom(m) { throw new Error(m); }
  function may(m) { if (m > 1) throw new Error("big " + m); return m; }
  function plain(a) { var r = (function () { try { return boom(a); } catch (e) { return e.message; } })(); return "p " + r; }
  function some(a) { var r = (function () { try { return may(a); } catch (e) { return e.message; } })(); return "s " + r; }
  function tested(a) { if (a === undefined) { a = (function () { try { return boom("x"); } catch (e) { return e.message; } })(); } return "t " + a; }
  function nothing(a) { var r = (function () { try { boom(a); } catch (e) { return e.message; } })(); return "n " + r; }
  function maybe(a) { var r = (function () { try { may(a); } catch (e) { return e.message; } })(); return "m " + r; }
  function* gen(a) { var r = (function () { try { return boom(a); } catch (e) { return e.message; } })(); yield r; }
  function* gend(a = (function () { try { return boom("x"); } catch (e) { return e.message; } })()) { yield a; }
  print(plain("a"), some(1), some(2), tested(), tested(4), nothing("q"), maybe(1), maybe(3));
  var g = gen("z"); print(g.next().value); g = gend(); print(g.next().value); g = gend(3); print(g.next().value);
})();
