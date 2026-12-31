// Modules a factory loads only when a branch is taken. As an `import` each always ran: the
// development file beside the production one, a polyfill nobody needs. The module also loaded
// outside the branch is an import, and so is the one only a function loads.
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
globalThis.mode = "production";
__d(function (g, r, i, a, m, e, d) {
  if (g.mode === "production") m.exports = r(d[0]);
  else m.exports = r(d[1]);
}, 0, [1, 2]);
__d(function (g, r, i, a, m, e, d) { print("production loaded"); e.name = "production"; }, 1, []);
__d(function (g, r, i, a, m, e, d) { print("development loaded"); e.name = "development"; }, 2, []);
__d(function (g, r, i, a, m, e, d) {
  e.bind = g.mode.bind || r(d[0]).name;
  e.both = r(d[1]).name;
  if (g.mode) e.again = r(d[1]).name;
  e.load = function (now) {
    return now ? r(d[2]).name : null;
  };
}, 3, [4, 5, 6]);
__d(function (g, r, i, a, m, e, d) { print("polyfill loaded"); e.name = "polyfill"; }, 4, []);
__d(function (g, r, i, a, m, e, d) { print("shared loaded"); e.name = "shared"; }, 5, []);
__d(function (g, r, i, a, m, e, d) { print("late loaded"); e.name = "late"; }, 6, []);
print(__r(0).name);
print(__r(3).bind, __r(3).both, __r(3).again, __r(3).load(true));
