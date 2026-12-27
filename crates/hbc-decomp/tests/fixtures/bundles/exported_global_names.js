// Modules that export a value under the name of a global they read, or of an import they
// read. `export const setTimeout = (f) => setTimeout(f)` called itself, a `btoa` test above
// `export const btoa` read the export before it was set, and Expo's interop test on the
// `Circle` import read `export const Circle` once the import had given up the name.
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
  function bind(f) { return typeof f === "function" ? function () { return f.apply(this, arguments); } : f; }
  e.setTimeout = function (f, delay) { return setTimeout(bind(f), delay); };
  e.bind = bind;
}, 0, []);
__d(function (g, r, i, a, m, e, d) {
  var own;
  if (typeof btoa === "function") { own = function (s) { return btoa(s); }; }
  else { own = function (s) { return "encoded " + s; }; }
  e.btoa = own;
  var bytes = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, "byteLength").get;
  e.ArrayBuffer = function (value) { return ArrayBuffer.isView(value) && bytes.call(value) > 0; };
}, 1, []);
__d(function (g, r, i, a, m, e, d) {
  Object.defineProperty(e, "__esModule", { value: true });
  e.Circle = undefined;
  var t = r(d[0]);
  var c = t && t.__esModule ? t : { default: t };
  e.Circle = c.default;
}, 2, [3]);
__d(function (g, r, i, a, m, e, d) {
  Object.defineProperty(e, "__esModule", { value: true });
  function Circle(props) { return props.children; }
  e.default = Circle;
}, 3, []);
__r(0); __r(1); __r(2);
