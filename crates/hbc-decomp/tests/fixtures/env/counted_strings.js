// `x++` on a string counts; `x + 1` appended to it.
(function () {
  function inc(x) { x++; return x; } function dec(x) { x--; return x; } function up(o) { o.n++; return o.n; } function upi(o, k) { ++o[k]; return o[k]; }
  function post(x) { var a = x++; return [typeof a, a, x].join(); } function pre(x) { var a = ++x; return [a, x].join(); }
  function cnt(s) { var n = 0; for (var i = s; i < 12; i++) { n++; } return [n, i].join(); }
  function down(n) { var o = []; while (n--) o.push(n); return o.join(); }
  function cl(x) { return { up: function () { return ++x; }, post: function () { return x++; }, get: function () { return x; } }; }
  function other(x, y) { var z = x; z++; return [x, z, y].join(); }
  function bigo(o) { o.n--; return o.n; }
  function plus(x) { return [+x + 1, x + 1, x - 1, -x].join(); }
  function arr(a, i) { a[i++] = "p"; a[i++] = "q"; return a.length + "," + i; }
  function sw(c, x) { if (c) x = "5"; else x = 5; x++; return x; }
  print(inc("7"), dec("7"), up({ n: "7" }), upi({ k: "3" }, "k"), post("4"), pre("4"), cnt("9"), down("3"));
  var c = cl("1"); print(c.up(), c.post(), c.get(), other("5", 1), plus("2"), arr([], "0"), sw(1), sw(0), inc(null), inc(undefined));
  print([{ n: 5n }, { n: 7n }].map(bigo).join());
  globalThis.k = [inc, dec, up, upi, post, pre, cnt, down, cl, other, bigo, plus, arr, sw];
})();
