// A literal made for one value of another that is still being filled, where what makes each
// value says when it ran.
(function () {
  var seen = [], count = 0;
  // Out of a list, or hermesc writes it out at each call.
  var t = [function (k, o) { seen.push("t " + k); count++; return k + (o ? JSON.stringify(o) : ""); }][0];
  function box(name) { return { get n() { seen.push("read " + name); return name + count; }, t: function (o) { seen.push("m " + name); return [name, o]; } }; }
  function show(name, v) { print(name, JSON.stringify(v), seen.join(",")); seen = []; count = 0; }
  function after(o, n) { return { title: t("a"), prompt: t("b", { count: n }), last: t("c") }; }
  function reads(o, n) { return { title: t("a"), prompt: t("b", { count: o.n }), more: t("c", { count: o.n, n: n }) }; }
  function changing(o) { return { title: t("a"), prompt: t("b", { count: count }), more: [count, t("c", [count, o.n])] }; }
  function deep(o, n) { return { a: t("a"), b: t("b", { c: t("c", { d: [n, t("d", { e: o.n })] }) }), f: o.t({ g: n }) }; }
  function twice(o, n) { var one = { count: n }; return { a: t("a", one), b: t("b", one), c: one }; }
  function calls(o, p) { return { a: o.t({ x: p.n }), b: p.t({ y: o.n, z: t("z") }), c: o.t([p.t({ w: o.n })]) }; }
  function kept(o, n) { var made = { count: n }; var out = { a: t("a"), f: function () { return made.count; }, b: t("b", made) }; made.count = 9; return [out.a, out.b, out.f()]; }
  function rows(o, n) { return [t("a"), t("b", { r: n }), { s: t("c", { r: o.n }) }, n]; }
  function branches(o, n) { return { a: t("a"), b: n > 1 ? t("b", { r: n }) : null, c: t("c", { r: n > 1 ? o.n : 0 }) }; }
  var all = { after: after, reads: reads, changing: changing, deep: deep, twice: twice, calls: calls, kept: kept, rows: rows, branches: branches };
  for (var k in all) for (var n = 1; n < 3; n++) show(k, all[k](box("o"), k === "calls" ? box("p") : n));
})();
