// Modules that use one of their own exports while they load. Every `export` line printed below
// the module's code, so the read above it found nothing (pako's `exports.setTyped(…)`, chrono's
// patterns built from `exports.UNITS`), and a flag set in a `try` was reset by its default
// (react-native-worklets' `HAS_REANIMATED_3`). Loading them all prints what they export.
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
  var typed = typeof Uint8Array !== "undefined" && typeof Uint16Array !== "undefined";
  e.assign = function (to) { return Object.keys(to).length; };
  e.setTyped = function (on) { e.Buf8 = on ? Uint8Array : Array; };
  e.setTyped(typed);
}, 0, []);
__d(function (g, r, i, a, m, e, d) {
  e.UNITS = { sec: "second", min: "minute" };
  e.WORDS = { one: 1, two: 2 };
  function count(word) { return e.WORDS[word]; }
  e.NUMBER = "(?:" + Object.keys(e.WORDS).join("|") + ")";
  var NUMBER = e.NUMBER;
  var one = new RegExp("(" + NUMBER + ")\\s(" + Object.keys(e.UNITS).join("|") + ")", "i");
  e.parse = function (text) { var found = one.exec(text); return [count(found[1]), e.UNITS[found[2]]]; };
}, 1, []);
__d(function (g, r, i, a, m, e, d) {
  e.IS_NEW = false;
  e.MAJOR = null;
  try {
    var version = r(d[0]).version;
    if (version >= "3.0.0") e.IS_NEW = true;
    var major = parseInt(version.split(".")[0], 10);
    if (!isNaN(major)) e.MAJOR = major;
  } catch (err) {}
}, 2, [3]);
__d(function (g, r, i, a, m, e, d) {
  e.version = "4.1.0";
}, 3, []);
__d(function (g, r, i, a, m, e, d) {
  e.sha = r(d[0]);
  e.sha1 = e.sha.sha1;
  e.sha256 = e.sha.sha256;
  e.hmac = function (key) { return "hmac " + key; };
  e.hmac.create = function (key) { return "create " + key; };
  e.unused = function () { return e.sha256; };
}, 4, [5]);
__d(function (g, r, i, a, m, e, d) {
  e.sha1 = "sha one";
  e.sha256 = "sha two";
}, 5, []);
__r(0); __r(1); __r(2); __r(4);
