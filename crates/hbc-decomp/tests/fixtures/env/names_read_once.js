// A name copied and read once, with an `if` in between, is read by its own name. The
// copy stays where the variable is written before the read, by the code itself, in a
// branch, in a loop or by a function called in between. And a property read written
// out late is made once, whatever took it.
(function () {
  var log = [];
  function Made(o) { this.o = o; }
  var shared = 1;
  var reads = 0;
  var box = { get item() { reads += 1; return { easing: "in", left: "l" }; } };
  // Called by a name put together at run time, so that none is inlined.
  var fns = {
    pick(flag) { return flag ? "yes" : "no"; },
    make(o, flag) {
      var C = Made;
      var text = "none";
      if (flag) { text = fns["pi" + "ck"](flag); }
      return new C({ o: o, text: text });
    },
    direct(n) { var old = n; n = n + 1; if (n > 5) { log.push("big"); } return old * 100 + n; },
    branch(n, c) { var old = n; if (c) { log.push("c"); n = 7; } return old * 100 + n; },
    loop(n) { var old = n; for (var i = 0; i < 3; i++) { n += i; } return old * 100 + n; },
    swap(a, b) { var t = a; if (b) { log.push("s"); a = b; } b = t; return a + "," + b; },
    bump() { shared += 1; return shared; },
    called(c) { var old = shared; if (c) { fns.bump(); } return old * 100 + shared; },
    caught(n) {
      var old = n;
      try { n = 9; fns.pick(n.a.b); } catch (e) { log.push("e"); }
      return old * 100 + n;
    },
    once(b) {
      var it = b.item;
      var kept = function () { return Object.keys(it).join("+"); };
      var easing = it.easing;
      delete it.easing;
      log.push(kept);
      return easing + ":" + it.left;
    },
  };
  function run(name, a, b) { log.push(fns[name](a, b)); }
  var calls = [["make", 1, true], ["make", 2, false], ["direct", 5], ["branch", 1, true],
    ["branch", 1, false], ["loop", 1], ["swap", 3, 4], ["swap", 3, 0], ["called", true],
    ["called", false], ["caught", 2], ["once", box]];
  for (var i = 0; i < calls.length; i++) run(calls[i][0], calls[i][1], calls[i][2]);
  print(log.map(function (x) {
    return typeof x === "function" ? x() : x.o ? x.o.text : x;
  }).join(" "), reads);
})();
