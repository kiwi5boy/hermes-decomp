// A `finally` after a `catch` that cannot throw, with several ways out of the `try`.
(function () {
  var log = [];
  function test(Client, race, clear) {
    return async function (host, kind) {
      var c = new Client(host), id;
      try {
        id = kind;
        var r = await race(c);
        if (r === "timeout") return false;
        await c.ping();
        return true;
      } catch (e) { return false; } finally { if (id) clear(id); c.close(); }
    };
  }
  function gen(clear) {
    return function* (id) {
      try { var r = yield 1; if (r === "t") return "early"; yield 2; return "late"; } catch (e) { return "caught"; } finally { if (id) clear(id); }
    };
  }
  function C(h) { this.h = h; }
  C.prototype.ping = function () { log.push("ping " + this.h); return this.h === "bad" ? Promise.reject("x") : Promise.resolve(); };
  C.prototype.close = function () { log.push("close " + this.h); };
  var clear = function (x) { log.push("clear " + x); };
  function drive(steps, id) { var it = gen(clear)(id); steps.forEach(function (s) { var r = it[s[0]](s[1]); log.push(s[0] + " " + r.value + " " + r.done); }); }
  drive([["next"], ["next", "t"], ["next"]], 1); drive([["next"], ["next", "u"], ["next"]], 2); drive([["next"], ["throw", "e"]], 0);
  drive([["next"], ["return", 9]], 3); drive([["next"], ["next"], ["return", 8]], 4); drive([["next"], ["next"], ["throw", 8]], 5);
  (async function () {
    var t = test(C, function (c) { return Promise.resolve(c.h === "slow" ? "timeout" : "ok"); }, clear);
    log.push(await t("a", 1)); log.push(await t("slow", 2)); log.push(await t("bad", 0));
    print(log.join("\n"));
  })();
  globalThis.k = [test, gen];
})();
