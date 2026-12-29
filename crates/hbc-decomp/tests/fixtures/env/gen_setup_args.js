// As gen_setup_kept, with a generator that reads its call's arguments and `this`.
(function () {
  function wrapGen(fn) { return function () { return fn.apply(this, arguments); }; }
  function make(limit) {
    return wrapGen(function* (a, b) {
      var c1, n = 0;
      function step() { n += a; if (c1 && n < limit) { c1(); c1 = null; } }
      c1 = function () { print("c1", n, b); };
      yield this.tag + a;
      step();
      yield n + arguments.length;
      step();
      yield n;
    });
  }
  var o = { tag: "t", run: make(9) };
  for (var v of o.run(2, "b", 0)) print(v);
})();
