// A module that reads a global of the app's own into a local of its name: React Native's
// `VirtualViewRenderState`, an enum no module declares. The load was dropped as if the name
// were a built-in's, and the reads were left with a name nothing declares.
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
globalThis.RenderState = { None: "none", Rendered: "rendered" };
__d(function (g, r, i, a, m, e, d) {
  e.describe = function (hidden, change) {
    const o = { x: change(), state: hidden ? RenderState.None : RenderState.Rendered };
    change(o);
    return o;
  };
}, 0, []);
__r(0);
