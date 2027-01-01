// One module through two of Metro's loaders: `require` gives all it exports, `importDefault`
// its default export. They printed as one import (Discord 350.8 module 17022's `GuildIcon`),
// and a call left where the app makes it printed as `require` whichever it was (module 69).
// A library bundled inside a module calls a loader of its own, which is not Metro's (10939).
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
    factory(globalThis, __r, __r.importDefault, __r.importAll, module, module.exports, deps);
  }
  return loaded[id].exports;
};
__r.importDefault = function (id) {
  const all = __r(id);
  return all && all.__esModule ? all.default : all;
};
__r.importAll = function (id) {
  const all = __r(id);
  return all && all.__esModule ? all : Object.assign({}, all, { default: all });
};
__d(function (g, r, i, a, m, e, d) {
  Object.defineProperty(e, "__esModule", { value: true });
  var { large, small } = r(d[0]);
  var icon = i(d[0]);
  var whisper;
  try {
    whisper = i(d[2]);
  } catch (error) {
    whisper = null;
  }
  e.draw = function draw(name) {
    return icon(name, large) + icon(name, small) + r(d[1]).tag + i(d[1])(name);
  };
  e.lazily = function lazily(name, wanted) {
    return wanted ? whisper(name) : "none";
  };
  e.library = (function (modules) {
    var cache = {};
    function load(n) {
      if (!cache[n]) {
        cache[n] = { exports: {} };
        modules[n](cache[n], cache[n].exports, load);
      }
      return cache[n].exports;
    }
    return load(0);
  })([
    function (mod, exp, own) {
      var one = own(1);
      var two = own(2);
      exp.sum = function (n) { return n ? one.one + two.two : one; };
    },
    function (mod, exp, own) { exp.one = 1; },
    function (mod, exp, own) { exp.two = own(1).one + 1; },
  ]);
}, 0, [1, 2, 3]);
__d(function (g, r, i, a, m, e, d) {
  Object.defineProperty(e, "__esModule", { value: true });
  e.default = function GuildIcon(name, size) { return "<" + name + size + ">"; };
  e.large = 80;
  e.small = 16;
}, 1, []);
__d(function (g, r, i, a, m, e, d) {
  Object.defineProperty(e, "__esModule", { value: true });
  e.default = function shout(name) { return name.toUpperCase(); };
  e.tag = "#";
}, 2, []);
__d(function (g, r, i, a, m, e, d) {
  Object.defineProperty(e, "__esModule", { value: true });
  e.default = function whisper(name) { return name.toLowerCase(); };
  e.volume = 1;
}, 3, []);
var A = __r(0);
print(A.draw("Ab"), A.lazily("Cd", true), A.lazily("Cd", false), A.library.sum(1));
