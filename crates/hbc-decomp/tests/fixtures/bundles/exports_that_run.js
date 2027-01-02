// An export whose value runs code, with code below it that does too: `export const status = …`
// stays above it. An export nothing runs below goes to the end, like one that runs nothing.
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
globalThis.log = function (what) { print(what); return what; };
__d(function (g, r, i, a, m, e, d) {
  const { log } = r(d[0]);
  e.plain = { on: true };
  e.status = { dark: log("dark"), light: {} };
  g.merged = log("merged");
  e.both = { merged: g.merged, last: log("last") };
}, 0, [1]);
__d(function (g, r, i, a, m, e, d) { e.log = g.log; }, 1, []);
print(JSON.stringify(__r(0)));
