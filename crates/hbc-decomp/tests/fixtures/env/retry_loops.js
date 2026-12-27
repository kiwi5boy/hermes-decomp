// versions: 96 98 99
// Loops that only go round again from a `catch`: the `try` returns, so the one jump back
// to the start is in the handler.
(function (global) {
  function failing(times, value) {
    var n = 0;
    return function () { n++; if (n <= times) throw new Error("try " + n); return value + " after " + n; };
  }
  global.tryUntil = function (f, log) {
    for (var i = 0; i < 5; i++) {
      try { return f(); } catch (e) { log.push(i + ":" + e.message); }
    }
    return null;
  };
  global.forever = function (f, log) {
    while (true) {
      try { return f(); } catch (e) { log.push(e.message); if (log.length > 3) throw e; }
    }
  };
  global.withCleanup = function (f, log) {
    var left = 3;
    do {
      try { return f(); } catch (e) { log.push("left " + left); } finally { log.push("done"); }
      left--;
    } while (left > 0);
    return "gave up";
  };
  global.nested = function (fs, log) {
    var out = [];
    for (var k = 0; k < fs.length; k++) {
      out.push(global.tryUntil(fs[k], log));
    }
    return out.join("|");
  };
  function run(label, f) {
    var log = [], r;
    try { r = f(log); } catch (e) { r = "threw " + e.message; }
    print(label, r, log.join(","));
  }
  run("until ok", function (log) { return global.tryUntil(failing(2, "a"), log); });
  run("until null", function (log) { return global.tryUntil(failing(9, "a"), log); });
  run("forever ok", function (log) { return global.forever(failing(3, "b"), log); });
  run("forever throws", function (log) { return global.forever(failing(9, "b"), log); });
  run("cleanup ok", function (log) { return global.withCleanup(failing(1, "c"), log); });
  run("cleanup gave up", function (log) { return global.withCleanup(failing(9, "c"), log); });
  run("nested", function (log) { return global.nested([failing(1, "d"), failing(7, "e")], log); });
})(typeof globalThis !== "undefined" ? globalThis : this);
