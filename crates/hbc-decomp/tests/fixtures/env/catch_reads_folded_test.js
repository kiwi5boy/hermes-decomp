// Metro's `guardedLoadModule` and jQuery's `matchesSelector`: the handler reads a
// captured variable whose register was filled before the `try`, in the condition.
globalThis.lib = (function () {
  let host = {};
  let inGuard = false;
  let native = null;
  const cache = {};
  function load(id) {
    if (id < 0) throw new Error("bad " + id);
    return "m" + id;
  }
  function guarded(id) {
    if (!inGuard && host.ErrorUtils) {
      inGuard = true;
      let out;
      try {
        out = load(id);
      } catch (e) {
        host.ErrorUtils.report(e);
      }
      inGuard = false;
      return out;
    } else {
      return load(id);
    }
  }
  function matches(elem, expr) {
    if (native && !cache[expr + " "]) {
      try {
        const ret = native.call(elem, expr);
        if (ret || host.disconnected) return ret;
      } catch (e) {
        cache[expr + " "] = true;
        load(1);
      }
    }
    return "slow " + expr;
  }
  return { guarded, matches, set(h, n) { host = h; native = n; }, cache };
})();
print(lib.guarded(1));
lib.set({ ErrorUtils: { report(e) { print("reported", e.message); } } }, function (s) {
  if (s === "!") throw new Error("no");
  return s === "a";
});
print(lib.guarded(2), lib.guarded(-1), lib.guarded(3));
print(lib.matches({}, "a"), lib.matches({}, "!"), lib.matches({}, "!"), Object.keys(lib.cache).join());
