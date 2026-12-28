// A module with a function under the name of a global it reads: the wrapper
// `function requestAnimationFrame(cb)` around the browser's called itself.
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
globalThis.requestAnimationFrame = function (cb) { return cb("frame"); };
__d(function (g, r, i, a, m, e, d) {
  function wrap(f) {
    function requestAnimationFrame(cb) { return f.apply(this, arguments); }
    requestAnimationFrame.toString = function () { return f.toString(); };
    return requestAnimationFrame;
  }
  var entry = { key: "raf", value: wrap(function (cb) { return requestAnimationFrame(cb); }) };
  m.exports = entry;
}, 0, []);
print(__r(0).value(function (x) { return "ran " + x; }));
