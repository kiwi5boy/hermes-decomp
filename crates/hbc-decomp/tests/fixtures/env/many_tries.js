// More `try`s in one generator than hermesc tests one by one: a jump table picks the catch.
(function () {
  var log = [];
  function* g(f) {
    var n = 0;
    try { n += yield 1; f(1); } catch (e) { log.push("a " + e); }
    try { n += yield 2; f(2); } catch (e) { log.push("b " + e); }
    try { n += yield 3; f(3); } catch (e) { log.push("c " + e); }
    try { n += yield 4; f(4); } finally { log.push("d"); }
    try { n += yield 5; f(5); } catch (e) { log.push("e " + e); return "left"; }
    try { n += yield 6; try { n += yield 7; f(7); } catch (e) { log.push("f " + e); throw "g"; } } catch (e) { log.push("h " + e); }
    for (var i = 0; i < 2; i++) { try { n += yield 8; f(8); } catch (e) { log.push("i " + e); continue; } }
    try { n += yield 9; f(9); } catch (e) { log.push("j " + e); }
    try { n += yield 10; f(10); } catch (e) { log.push("k " + e); }
    try { n += yield 11; f(11); } catch (e) { log.push("l " + e); }
    try { n += yield 12; f(12); } catch (e) { log.push("m " + e); }
    return n;
  }
  function* inner(f) { try { var a = yield "in"; f(20); return a; } finally { log.push("inner"); } }
  function* star(f) {
    var n = 0;
    try { n += yield 1; f(1); } catch (e) { log.push("a " + e); }
    try { n += yield 2; f(2); } catch (e) { log.push("b " + e); }
    try { n += yield 3; f(3); } catch (e) { log.push("c " + e); }
    try { n += yield 4; f(4); } catch (e) { log.push("d " + e); }
    try { log.push("got " + (yield* inner(f))); } catch (e) { log.push("e " + e); }
    try { n += yield 6; f(6); } catch (e) { log.push("f " + e); }
    try { n += yield 7; f(7); } catch (e) { log.push("g " + e); }
    try { n += yield 8; f(8); } catch (e) { log.push("h " + e); }
    try { n += yield 9; f(9); } catch (e) { log.push("i " + e); }
    try { n += yield 10; f(10); } catch (e) { log.push("j " + e); }
    return n;
  }
  function run(bad, thrown, g) {
    log.length = 0; var it = g(function (k) { if (k === bad) throw "bad" + k; }), r = it.next(), c = 0;
    try { while (!r.done && c++ < 40) r = r.value === thrown ? (thrown = 0, it.throw("sent" + r.value)) : it.next(r.value); log.push("end " + r.value); } catch (e) { log.push("out " + e); }
    print(bad + " " + log.join(", "));
  }
  for (var k = 0; k < 14; k++) run(k, 13 - k, g);
  [0, 1, 5, 10, 20].forEach(function (k) { run(k, k === 1 ? "in" : k + 2, star); });
  globalThis.k = [g, star, inner];
})();
