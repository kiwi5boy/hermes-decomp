// A module that loads several modules of one name, as an icon list loads images:
// each asset module is named `registerAsset` after what it calls. Their variables all
// took that name, and every icon printed as the last one (Expensify 9.5.14 modules
// 3864 and 3633, `AssetRegistry`).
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
  var interop = r(d[0]);
  Object.defineProperty(e, "__esModule", { value: true });
  var Icon1 = interop(r(d[1]));
  var Icon2 = interop(r(d[2]));
  var Icon3 = interop(r(d[3]));
  var Icon4 = interop(r(d[4]));
  var Icon5 = interop(r(d[5]));
  var Icon6 = interop(r(d[6]));
  e.icons = { I1: Icon1.default, I2: Icon2.default, I3: Icon3.default, I4: Icon4.default, I5: Icon5.default, I6: Icon6.default };
}, 0, [7, 1, 2, 3, 4, 5, 6]);
__d(function (g, r, i, a, m, e, d) {
  m.exports = r(d[0]).registerAsset({ name: "icon1" });
}, 1, [8]);
__d(function (g, r, i, a, m, e, d) {
  m.exports = r(d[0]).registerAsset({ name: "icon2" });
}, 2, [8]);
__d(function (g, r, i, a, m, e, d) {
  m.exports = r(d[0]).registerAsset({ name: "icon3" });
}, 3, [8]);
__d(function (g, r, i, a, m, e, d) {
  m.exports = r(d[0]).registerAsset({ name: "icon4" });
}, 4, [8]);
__d(function (g, r, i, a, m, e, d) {
  m.exports = r(d[0]).registerAsset({ name: "icon5" });
}, 5, [8]);
__d(function (g, r, i, a, m, e, d) {
  m.exports = r(d[0]).registerAsset({ name: "icon6" });
}, 6, [8]);
__d(function (g, r, i, a, m, e, d) {
  m.exports = function _interopRequireDefault(e) {
    return e && e.__esModule ? e : { default: e };
  };
  m.exports.default = m.exports;
}, 7, []);
__d(function (g, r, i, a, m, e, d) {
  e.registerAsset = function (x) {
    return x;
  };
}, 8, []);
__r(0);
