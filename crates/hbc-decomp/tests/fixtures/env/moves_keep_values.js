// Values read before something changes them keep the value they had. MOVES.md lists the passes that fail it.
(function () {
  var log = [], n = 0;
  function T(name, f, make) { var r; try { r = f(make()); } catch (e) { r = "threw " + e.message; } print(name + " " + JSON.stringify(r)); }
  function mk() { return { x: 1, y: 2, inc: function () { return ++this.x; } }; }
  function bump() { n += 1; return n; }
  // a literal's fill, below a store into another object
  T("fillAfterStore", function (p) { var o = { a: 0, b: p.y, c: 3 }; p.x = 5; o.a = p.x; return o; }, mk);
  T("litStoreBetween", function (p) { var o = {}; p.x = 6; o.a = p.x; o.b = p.y; return o; }, mk);
  T("litDeleteBetween", function (p) { var o = {}; delete p.x; o.a = p.x === undefined; return o; }, mk);
  T("litIndexStore", function (p) { var o = {}; p["k" + p.y] = 7; o.a = p.k2; return o; }, mk);
  // an array's elements
  T("arrStoreBetween", function (p) { var a = [p.x, 0, 0]; p.x = 8; a[1] = p.x; a[2] = p.y; return a; }, mk);
  T("arrReadThenStore", function (p) { var t = p.x; p.x = 9; return [t, p.x]; }, mk);
  T("arrCallBetween", function (p) { var t = p.x; var u = p.inc(); return [t, u, p.x]; }, mk);
  // a joined string, kept past a change
  T("strStore", function (p) { var s = "a" + p.x; p.x = 10; return [s, s + "!"]; }, mk);
  T("strStoreOnce", function (p) { var s = "b" + p.x; p.x = 11; return s; }, mk);
  T("strCall", function (p) { var s = "c" + p.x; p.inc(); return s + p.x; }, mk);
  T("strSlot", function (p) { var s = "d" + n; bump(); return [s, s, n]; }, mk);
  T("strSlotStore", function (p) { var s = "e" + n; n = 40; return s + "/" + n; }, mk);
  T("strBranch", function (p) { var s = "f" + p.x; if (p.y) { p.x = 12; } return s + p.x; }, mk);
  T("strLoop", function (p) { var s = "g" + p.x; for (var i = 0; i < p.y; i++) { p.x += i + 1; } return s + p.x; }, mk);
  // spread, after a read it could change
  T("spreadIter", function (p) { var it = {}; it[Symbol.iterator] = function () { p.x = 13; return [1, 2][Symbol.iterator](); }; var r = p.x; var a = [r, ...it]; return [a, p.x]; }, mk);
  T("spreadRead", function (p) { var it = {}; it[Symbol.iterator] = function () { p.x++; return [1][Symbol.iterator](); }; var a = [...it], r = p.x, b = [...it]; return [a, r, b]; }, mk);
  // destructuring
  T("destr", function (p) { var q = [p.x, p.y]; var a = q[0]; q[1] = 14; var b = q[1]; return [a, b]; }, mk);
  T("destrObj", function (p) { var x = p.x; p.y = 15; var y = p.y; return x + "," + y; }, mk);
  // conditions
  T("andRead", function (p) { var t = p.x; var ok = p.y && p.inc(); return [t, ok, p.x]; }, mk);
  T("ternary", function (p) { var t = p.x; p.x = 16; return t ? p.x : t; }, mk);
  T("nested", function (p) { var o = { a: { b: 0, c: p.y }, d: 1 }; p.x = 17; o.a.b = p.x; return o; }, mk);
  T("argOrder", function (p) { var t = p.x; return [p.inc(), t, p.inc(), p.x].join(); }, mk);
  T("callFill", function (p) { var o = { a: null, b: null, c: null }; o.a = p.inc(); p.x = 50; o.b = p.inc(); o.c = p.x; return o; }, mk);
  T("slotFill", function (p) { var o = { a: null, b: null, z: 1 }; n = 3; o.a = n; n = 4; o.b = n; return o; }, mk);
})();
