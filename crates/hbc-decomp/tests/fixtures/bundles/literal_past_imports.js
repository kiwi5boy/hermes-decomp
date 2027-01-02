// A literal whose last value waits below module loads. What the decompiler makes an `import`
// is a read, and the literal closes below it. A module loaded in place, behind a branch, runs
// its code there: the literal's reads stay above it.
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
globalThis.size = 1;
__d(function (g, r, i, a, m, e, d) {
  function Source(asset) { this.asset = asset; }
  Source.prototype.from = function (uri) {
    return { packager: true, width: this.asset.width, height: this.asset.height, uri: uri, scale: r(d[0]).pick(this.asset.scales, r(d[1]).ratio) };
  };
  Source.prototype.both = function (on) {
    return { uri: on ? "a" : "b", width: this.asset.width, scale: on ? r(d[0]).pick([5], 1) : 0, height: this.asset.height };
  };
  m.exports = Source;
}, 0, [1, 2]);
__d(function (g, r, i, a, m, e, d) { e.pick = function (list, at) { return list[at] || list[0]; }; }, 1, []);
__d(function (g, r, i, a, m, e, d) { e.ratio = 1; }, 2, []);
__d(function (g, r, i, a, m, e, d) {
  if (g.size) {
    var o = { size: g.size, name: null }, t = r(d[0]);
    o.name = t.name + t.name;
    e.options = o;
  }
}, 3, [4]);
__d(function (g, r, i, a, m, e, d) { g.size = 2; e.name = "changed"; }, 4, []);
const Source = __r(0);
const source = new Source({ width: 3, height: 4, scales: [7, 8] });
print(JSON.stringify(source.from("u")), JSON.stringify(source.both(true)), JSON.stringify(source.both(false)));
print(JSON.stringify(__r(3).options));
