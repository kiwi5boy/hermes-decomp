// zustand's `persist`: `toThenable` makes itself again on a new scope from two
// methods of what it returns, behind the check that it is still a function.
(function () {
var persistImpl = function (config, baseOptions) {
  return function (set, get, api) {
    var options = Object.assign({ version: 0, merge: function (p, c) { return Object.assign({}, c, p); } }, baseOptions);
    var hasHydrated = false;
    var listeners = new Set();
    var storage = options.storage;
    if (!storage) return config(set, get, api);
    var setItem = function () { return storage.setItem(options.name, { state: Object.assign({}, get()), version: options.version }); };
    var saved = api.setState;
    api.setState = function (s, r) { saved(s, r); return setItem(); };
    var configResult = config(function () { set.apply(void 0, arguments); return setItem(); }, get, api);
    var fromStorage;
    var hydrate = function () {
      if (!storage) return;
      hasHydrated = false;
      listeners.forEach(function (cb) { return cb(get() || configResult); });
      return toThenable(storage.getItem.bind(storage))(options.name)
        .then(function (d) { if (d) { if (d.version === options.version) return [false, d.state]; } return [false, void 0]; })
        .then(function (r) {
          fromStorage = options.merge(r[1], get() || configResult);
          set(fromStorage, true);
          if (r[0]) return setItem();
        })
        .then(function () { hasHydrated = true; print("ok", options.name, JSON.stringify(fromStorage)); })
        .catch(function (e) { print("caught", options.name, e.message); });
    };
    api.persist = { rehydrate: function () { return hydrate(); }, hasHydrated: function () { return hasHydrated; } };
    hydrate();
    return fromStorage || configResult;
  };
};
if (!globalThis.print) return;
var toThenable = function (fn) {
  return function (input) {
    try {
      var result = fn(input);
      if (result instanceof Promise) return result;
      return {
        then: function (onFulfilled) { return toThenable(onFulfilled)(result); },
        catch: function (_onRejected) { return this; }
      };
    } catch (e) {
      return {
        then: function (_onFulfilled) { return this; },
        catch: function (onRejected) { return toThenable(onRejected)(e); }
      };
    }
  };
};
var lib = {}; lib[String('persist')] = persistImpl;
function run(name, storage) {
  var state = null, api = { setState: function (s) { state = Object.assign({}, state, s); } };
  state = lib.persist(function (set, get, api) { return { n: 1, up: function () { set({ n: get().n + 1 }); } }; }, { name: name, storage: storage })(api.setState, function () { return state; }, api);
  state.up();
  api.persist.rehydrate();
  print(name, api.persist.hasHydrated(), JSON.stringify(state));
}
var kept = { a: { state: { n: 5 }, version: 0 } };
run("a", { getItem: function (k) { return kept[k]; }, setItem: function (k, v) { kept[k] = v; } });
run("b", { getItem: function (k) { throw new Error("no " + k); }, setItem: function () {} });
})();
