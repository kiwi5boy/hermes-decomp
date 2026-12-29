// A comparison of the resumed value with a constant, computed before the state switch.
(function () {
  var log = [];
  function make(get, ask, say, state) {
    return async function (mode) {
      try {
        if (mode !== "active") return;
        var off = (await get("k")) === "true";
        if (off) return;
        var p = await ask();
        if (p === state.p) return;
        state.p = p;
        if (p !== "granted") return;
        await say();
      } catch (e) { log.push("failed " + e); }
    };
  }
  function two(a, b) { return function* () { var x = (yield a) === "yes"; var y = (yield b) === "yes"; log.push(x + " " + y); return x && y ? "both" : "no"; }; }
  function drive(vals) { var it = two(1, 2)(), r = it.next(), i = 0; while (!r.done) r = it.next(vals[i++]); log.push(r.value); }
  drive(["yes", "yes"]); drive(["yes", "no"]); drive(["no", "yes"]);
  (async function () {
    var s = {}, say = function () { log.push("say"); return Promise.resolve(); };
    var g = function (v) { return function (k) { log.push(k + v); return Promise.resolve(v); }; };
    await make(g("true"), g("granted"), say, s)("active");
    await make(g("false"), g("granted"), say, s)("active");
    await make(g("false"), g("granted"), say, s)("active");
    await make(g("false"), g("denied"), say, s)("active");
    await make(g("false"), function () { return Promise.reject("no"); }, say, s)("active");
    await make(g("false"), g("x"), say, s)("other");
    print(log.join("\n"));
  })();
  globalThis.k = [make, two];
})();
