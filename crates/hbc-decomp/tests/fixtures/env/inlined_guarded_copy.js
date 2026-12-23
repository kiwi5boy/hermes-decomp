// versions: 98 99
// B2 (INLINED_HELPERS_PLAN.md, GUARDED_COPY_PLAN.md): hermesc inlines `send` at a call
// guarded by `null != a`. The copy creates `send`'s scope inside the `if`, but the
// slot fill reaches B2 before the `if`, merged with the local `a`; the copy is the
// then-branch, called as `send(a)` there.
(function () {
  var log = [];
  function send(action) {
    log.push(function () { return action.type; });
  }
  function ready(data) {
    var a = data.pick(data);
    if (null != a) send(a);
    if (null != data.token) send({ type: "token", token: data.token });
    return log.length;
  }
  globalThis.keep = send;
  var n1 = ready({ token: "t1", pick: function (d) { return { type: "picked" }; } });
  var n2 = ready({ token: null, pick: function (d) { return null; } });
  globalThis.keep({ type: "kept" });
  print(n1, n2, log.map(function (f) { return f(); }).join(","));
})();
