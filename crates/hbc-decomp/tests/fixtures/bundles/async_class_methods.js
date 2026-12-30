// Babel's classes with async methods, their helpers in modules of their own: hermesc writes the
// function each async method is made in out between the method's entry and the store of its
// function (`entry = { key, value: null }; f = ...; entry.value = function`), and such a
// class stayed a function and a list of entries. One is stored straight into the
// exports, and one has a `_` before its name.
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
  function _interop(e) { return e && e.__esModule ? e : { default: e }; }
  m.exports = _interop, m.exports.__esModule = true, m.exports.default = m.exports;
}, 1, []);
__d(function (g, r, i, a, m, e, d) {
  function _classCallCheck(a, n) { if (!(a instanceof n)) throw new TypeError("Cannot call a class as a function"); }
  m.exports = _classCallCheck, m.exports.__esModule = true, m.exports.default = m.exports;
}, 2, []);
__d(function (g, r, i, a, m, e, d) {
  function _defineProperties(t, r) { for (var i = 0; i < r.length; i++) { var o = r[i]; o.enumerable = o.enumerable || false; o.configurable = true; if ("value" in o) o.writable = true; Object.defineProperty(t, o.key, o); } }
  function _createClass(t, p, s) { if (p) _defineProperties(t.prototype, p); if (s) _defineProperties(t, s); Object.defineProperty(t, "prototype", { writable: false }); return t; }
  m.exports = _createClass, m.exports.__esModule = true, m.exports.default = m.exports;
}, 3, []);
__d(function (g, r, i, a, m, e, d) {
  function step(gen, resolve, reject, next, thrower, key, arg) {
    try {
      var info = gen[key](arg);
      var value = info.value;
    } catch (error) {
      reject(error);
      return;
    }
    if (info.done) resolve(value);
    else Promise.resolve(value).then(next, thrower);
  }
  function _asyncToGenerator(fn) {
    return function () {
      var self = this, args = arguments;
      return new Promise(function (resolve, reject) {
        var gen = fn.apply(self, args);
        function next(value) { step(gen, resolve, reject, next, thrower, "next", value); }
        function thrower(err) { step(gen, resolve, reject, next, thrower, "throw", err); }
        next(undefined);
      });
    };
  }
  m.exports = _asyncToGenerator, m.exports.__esModule = true, m.exports.default = m.exports;
}, 4, []);
__d(function (g, r, i, a, m, e, d) {
  Object.defineProperty(e, "__esModule", { value: true });
  var _interop = r(d[0]), _check = _interop(r(d[1])), _create = _interop(r(d[2])), _async = _interop(r(d[3]));
  e.default = void 0;
  var Store = function () {
    function Store(n) { (0, _check.default)(this, Store); this.n = n; }
    return (0, _create.default)(Store, [
    { key: "plain", value: function plain() { return "plain " + this.n; } },
    {
      key: "load", value: function () {
        var _m = (0, _async.default)(function* (x) {
          var v = yield g.wait(x + this.n);
          return v * 2;
        });
        function load() { return _m.apply(this, arguments); }
        return load;
      }()
    },
    {
      key: "both", value: function () {
        var _m = (0, _async.default)(function* (x, y) {
          var p = yield this.load(x);
          return p + (yield this.load(y));
        });
        function both() { return _m.apply(this, arguments); }
        return both;
      }()
    }
    ], [{
      key: "make", value: function () {
        var _m = (0, _async.default)(function* (n) {
          return new this(yield g.wait(n));
        });
        function make() { return _m.apply(this, arguments); }
        return make;
      }()
    }]);
  }();
  e.default = new Store(1);
}, 5, [1, 2, 3, 4]);
__d(function (g, r, i, a, m, e, d) {
  Object.defineProperty(e, "__esModule", { value: true });
  var _interop = r(d[0]), _check = _interop(r(d[1])), _create = _interop(r(d[2])), _async = _interop(r(d[3]));
  function _Under(n) { (0, _check.default)(this, _Under); this.u = n; }
  e.Under = (0, _create.default)(_Under, [
    {
      key: "get", value: function () {
        var _m = (0, _async.default)(function* () {
          return "under " + (yield g.wait(this.u));
        });
        function get() { return _m.apply(this, arguments); }
        return get;
      }()
    },
    { key: "now", value: function now() { return this.u; } }
  ]);
}, 6, [1, 2, 3, 4]);
globalThis.wait = function (v) { return Promise.resolve(v); };
const store = __r(5).default, Under = __r(6).Under;
Promise.all([store.plain(), store.load(2), store.both(1, 2), store.constructor.make(6).then((s) => s.n), new Under("u").get(), new Under(4).now()])
  .then((all) => print(JSON.stringify(all)));
