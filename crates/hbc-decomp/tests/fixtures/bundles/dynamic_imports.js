// versions: 96 98 99
// `import("./x")` is a call of Metro's `asyncRequire` with the module's id and the list of the
// bundles that hold it. It printed as that call.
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
  e.screens = {
    home: () => r(d[1])(d[2], d.paths),
    named: () => r(d[1])(d[3], d.paths, "./screens/Settings"),
  };
  e.both = function both(then) {
    return then([r(d[1])(d[2], d.paths), r(d[1])(d[3], d.paths)]);
  };
  // The app's own call of it, and its own functions of two arguments, are what they are.
  e.ahead = function ahead() { return r(d[1]).prefetch(d[2], d.paths); };
  e.direct = function direct(id, paths) { return r(d[1])(id, paths); };
}, 0, [1, 2, 3, 4]);
__d(function (g, r, i, a, m, e, d) {
  function asyncRequire(id, paths, name) {
    return { id: id, paths: paths, name: name, all: r.importAll(id) };
  }
  asyncRequire.prefetch = function prefetch(id) { return "prefetch " + id; };
  m.exports = asyncRequire;
}, 2, []);
__d(function (g, r, i, a, m, e, d) {
  Object.defineProperty(e, "__esModule", { value: true });
  e.default = function HomeScreen() { return "home"; };
}, 3, []);
__d(function (g, r, i, a, m, e, d) {
  Object.defineProperty(e, "__esModule", { value: true });
  e.default = function SettingsScreen() { return "settings"; };
}, 4, []);
// One that only imports: nothing of Metro's is left in it.
__d(function (g, r, i, a, m, e, d) {
  Object.defineProperty(e, "__esModule", { value: true });
  e.load = function load(then) { return then(r(d[0])(d[1], d.paths)); };
}, 5, [2, 4]);
var A = __r(0);
print(__r(5).load((all) => all.id));
print(A.screens.home().all.default(), A.screens.named().name, A.both((all) => all.length), A.ahead());
