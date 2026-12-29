// A module whose name a method of the importing module has too. The import was left
// `closure_N`, and the method read a variable nothing set (CoachRX 2.1.233 modules
// 1031 `downloadAsync` and 1488 `encodeToBase64`).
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
  Object.defineProperty(e, "__esModule", { value: true });
  var downloadAsync = r(d[0]);
  var other = r(d[1]);
  class Asset {
    constructor(uri) { this.uri = uri; this.n = 0; }
    downloadAsync(k) {
      try {
        this.local = downloadAsync.downloadAsync(this.uri, k) + other.other(1);
        return this.local;
      } catch (error) {
        return [1].map(function () { return error.message; }).join();
      }
    }
  }
  e.Asset = Asset;
}, 0, [1, 2]);
__d(function (g, r, i, a, m, e, d) {
  Object.defineProperty(e, "__esModule", { value: true });
  e.downloadAsync = function downloadAsync(uri, k) {
    if (k < 0) throw new Error("bad " + k);
    return "got " + uri + k;
  };
}, 1, []);
__d(function (g, r, i, a, m, e, d) {
  Object.defineProperty(e, "__esModule", { value: true });
  e.other = function other(x) { return x + 1; };
}, 2, []);
var A = __r(0).Asset;
print(new A("u").downloadAsync(3), new A("v").downloadAsync(-1));
