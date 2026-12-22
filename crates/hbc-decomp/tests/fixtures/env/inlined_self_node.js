// versions: 98 99
// A self-creating method that also reads its factory's parameter: `node` inlined into
// `next`, so `next` creates `next` and `get`, which read `n` and `make`'s `t`.
(function () {
  function make(t) {
    function node(n) {
      return { n: n, next: function () { return node(n + 1); }, get: function () { return t + n; } };
    }
    return node(0);
  }
  print(make(10).next().next().get(), make(5).get());
})();
