// versions: 98 99
// Two functions creating each other through inlined helpers (`ping` into `pong`'s
// method and back), one outside creator, both reading `outer`'s `t`: the case a cycle in
// `parent_function` leaves unplaced (PARENT_CYCLES_PLAN.md).
(function () {
  function outer(t) {
    function ping(n) { return { kind: "ping", n: n, go: function () { return pong(n + 1); }, val: function () { return t + n; } }; }
    function pong(n) { return { kind: "pong", n: n, go: function () { return ping(n + 1); }, val: function () { return t * n; } }; }
    return ping(0);
  }
  var p = outer(3).go().go().go();
  print(p.kind, p.n, p.val(), outer(7).go().val());
})();
