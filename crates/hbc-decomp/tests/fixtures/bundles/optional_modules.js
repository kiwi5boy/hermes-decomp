// Modules a factory loads inside a `try`. As an `import` the load ran before the module's code,
// outside the `catch` that answers it failing (react-native-reanimated behind bottom-sheet).
// The module a function tries, and the one also loaded outside the `try`, are imports.
const factories = {};
const loaded = {};
globalThis.__d = function (factory, id, deps) {
  factories[id] = [factory, deps];
};
globalThis.__r = function (id) {
  if (!loaded[id]) {
    const module = { exports: {} };
    loaded[id] = module;
    const [factory, deps] = factories[id];
    factory(globalThis, __r, null, null, module, module.exports, deps);
  }
  return loaded[id].exports;
};
__d(function (g, r, i, a, m, e, d) {
  var missing = "absent";
  try { missing = r(d[0]); } catch (err) { missing = err.message; }
  e.missing = missing;
  try { e.found = r(d[1]).name; } catch (err) { e.found = r(d[2]).name; }
}, 0, [1, 2, 3]);
__d(function (g, r, i, a, m, e, d) { throw new Error("not installed"); }, 1, []);
__d(function (g, r, i, a, m, e, d) { e.name = "native"; }, 2, []);
__d(function (g, r, i, a, m, e, d) { print("fallback loaded"); e.name = "fallback"; }, 3, []);
__d(function (g, r, i, a, m, e, d) {
  e.load = function () {
    try { return r(d[0]).name; } catch (err) { return err.message; }
  };
  if (r(d[1])) e.kind = "both";
  try { e.name = r(d[1]).name; } catch (err) { e.name = null; }
}, 4, [2, 3]);
print(JSON.stringify(__r(0)));
print(__r(4).load(), __r(4).kind, __r(4).name);
