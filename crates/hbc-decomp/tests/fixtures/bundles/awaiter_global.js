// TypeScript's `__awaiter`: the parameter `P` falls back to the global
// `Promise` it is compared with inside. Captured, `P` is a slot whose only
// other store is `Promise`: named `Promise` it hid the global, and the store
// `Promise = Promise` was dropped, so the fallback was the missing argument.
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
  var __awaiter = this && this.__awaiter || function (thisArg, _arguments, P, generator) {
    function adopt(value) {
      return value instanceof P ? value : new P(function (resolve) { resolve(value); });
    }
    return new (P || (P = Promise))(function (resolve, reject) {
      function fulfilled(value) { try { step(generator.next(value)); } catch (e) { reject(e); } }
      function rejected(value) { try { step(generator["throw"](value)); } catch (e) { reject(e); } }
      function step(result) { result.done ? resolve(result.value) : adopt(result.value).then(fulfilled, rejected); }
      step((generator = generator.apply(thisArg, _arguments || [])).next());
    });
  };
  e.load = function (id) {
    return __awaiter(this, void 0, void 0, function () {
      return { next: function (v) { return { done: true, value: r(d[0]).fetchItem(id, v) }; } };
    });
  };
}, 0, [1]);
__d(function (g, r, i, a, m, e, d) {
  e.fetchItem = function (id, v) { return [id, v]; };
}, 1, []);
__r(0);
