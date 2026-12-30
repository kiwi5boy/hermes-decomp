// Modules that return before their end. `return` outside a function does not parse, and
// three modules of Status 2.34.4 printed one: a compiled program that looks for the global
// object in a loop and is done when it has it, and two `_interopRequireWildcard`s inlined.
const factories = {};
const loaded = {};
globalThis.log = [];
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
  var places = [g.nowhere, g.missing, g];
  for (var k = 0; k < places.length; k++) {
    var place = places[k];
    if (place && place.log) {
      place.log.push("found at " + k);
      if (k > 1) {
        place.log.push("late");
      }
      return;
    }
  }
  throw Error("Cannot find global object");
}, 0, []);
__d(function (g, r, i, a, m, e, d) {
  e.orDefault = function (n) { return n != null ? n : 10; };
  var react = r(d[0]);
  if (!react || !react.__esModule) {
    if (react !== null && (typeof react === "object" || typeof react === "function")) {
      var cache = g.cacheOf();
      if (cache && cache.has(react)) {
        cache.get(react);
        return;
      }
      var copy = {};
      for (var key in react) {
        if (key !== "default") copy[key] = react[key];
      }
      copy.default = react;
      if (cache) cache.set(react, copy);
      g.log.push(Object.keys(copy).join());
    }
  }
}, 1, [2]);
__d(function (g, r, i, a, m, e, d) {
  m.exports = { memo: 1, version: "18" };
}, 2, []);
// bech32: the exports are set where the loop ends, and where it never began.
__d(function (g, r, i, a, m, e, d) {
  var letters = g.letters;
  var values = {};
  for (var z = 0; z < letters.length; z++) {
    var x = letters.charAt(z);
    if (values[x] !== undefined) throw new TypeError(x + " is ambiguous");
    values[x] = z;
  }
  m.exports = { decode: function (c) { return values[c]; }, size: letters.length };
}, 3, []);
globalThis.letters = "qpzry9x8";
globalThis.cacheOf = function () { return new Map(); };
__r(0); __r(1); __r(3);
