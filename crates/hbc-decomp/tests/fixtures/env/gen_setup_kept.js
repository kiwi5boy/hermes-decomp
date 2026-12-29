// A generator whose variables its nested functions share before the first `yield`: on
// v96 the function that makes the generator holds them, and returns it.
(function () {
  function wrapGen(fn) { return function () { return fn.apply(this, arguments); }; }
  function make(limit, src) {
    return wrapGen(function* () {
      var c1, c2 = 0, done = false;
      function onCatch() { done = true; after(); }
      function after() { c2 -= 1; maybe(); }
      function maybe() { if (c1 && !done && c2 < limit) { c1(); c1 = null; } }
      try {
        for (var i = 0; i < src.length; i++) {
          c2 += 1;
          c1 = function () { print("c1", i, c2); };
          if (src[i] < 0) onCatch(); else after();
          yield src[i];
        }
      } finally { print("done", done, c2); }
    });
  }
  for (var v of make(2, [1, 2, -1, 4])()) print(v);
  function* def(a, b = a + 1) { var f = () => a + b; yield f(); a = 10; yield f(); }
  for (var w of def(1)) print(w);
  function* rest(...r) { for (var x of r) yield () => x; }
  for (var g of rest(3, 4)) print(g());
})();
