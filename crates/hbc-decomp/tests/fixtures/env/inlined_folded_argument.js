// versions: 98 99
// `ping` and `pong` create each other, and `ping(0)` is inlined with its argument folded
// into the object (`n: 0`), where the copy inside `pong` reads it (`n: n`): one function.
(function () {
  function ping(n) { return { kind: "ping", n: n, go: function () { return pong(n + 1); }, val: function () { return 10 + n; } }; }
  function pong(n) { return { kind: "pong", n: n, go: function () { return ping(n + 1); }, val: function () { return 10 * n; } }; }
  var p = ping(0).go().go().go();
  print(p.kind, p.n, p.val(), ping(0).go().val(), ping(0).go().go().val());
})();
