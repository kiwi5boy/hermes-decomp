// versions: 96 98 99
// HBC 96 adds a literal's later properties one by one, each as its value is ready.
(function (mod, log) {
  function one(on) {
    return { a: on ? mod.get("x") : mod.get("y"), b: 2 };
  }
  function some(on, list) {
    var o = { first: 1, size: on ? list.length : 0, name: on && mod.get("n"), last: on ? "l" : mod.get("m") };
    mod.use(o);
    return o;
  }
  function nested(on) {
    return { k: 1, inner: { p: on ? mod.get("p") : null, q: 3 }, z: on ? 4 : mod.get("z") };
  }
  // An assignment, after something has the object.
  function assigned(on) {
    var o = { a: on ? 1 : mod.get("a") };
    mod.use(o);
    o.b = mod.get("b");
    return o;
  }
  // The object is out before its value is known.
  function early(on) {
    var o = { a: on ? 1 : mod.get("a") }, v;
    mod.keep = o;
    v = mod.seen();
    o.b = v;
    return o;
  }
  // The keys stay in order where a value cannot move.
  function ordered(c) {
    var o = { x: mod.n, y: c ? mod.get("y") : 0, w: mod.n };
    return o;
  }
  // A throw in the middle leaves nothing of it.
  function thrown(on) {
    try { return { a: on ? mod.get("a") : 1, b: mod.fail() }; } catch (e) { return e; }
  }
  [true, false].forEach(function (on) {
    [one(on), some(on, [1, 2]), nested(on), assigned(on), early(on), ordered(on), thrown(on)].forEach(function (x) {
      print(JSON.stringify(x));
    });
    print(log.splice(0).join());
  });
})(
  (function () {
    var m = {
      n: 0,
      keep: null,
      get: function (k) { m.n++; m.log.push(k); return k + m.n; },
      use: function (o) { m.log.push("use" + Object.keys(o).length); },
      seen: function () { return Object.keys(m.keep).length; },
      fail: function () { m.log.push("fail"); throw "failed"; },
      log: [],
    };
    globalThis.shared = m;
    return m;
  })(),
  globalThis.shared.log
);
