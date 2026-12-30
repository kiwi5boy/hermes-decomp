// Babel's ES5 classes with async methods: each is made in a function of its own, which hermesc
// writes out between the method's entry and the store of its function. And a class stored
// straight into an object, one with a `_` before its name, and one whose entry is used again.
// On v96 those functions stay calls, and so their entries in the list: the names are sorted, as
// an entry that stays is defined after the class body's methods.
(function () {
function _classCallCheck(a, n) { if (!(a instanceof n)) throw new TypeError("Cannot call a class as a function"); }
function _defineProperties(t, r) { for (var i = 0; i < r.length; i++) { var o = r[i]; o.enumerable = o.enumerable || false; o.configurable = true; if ("value" in o) o.writable = true; Object.defineProperty(t, o.key, o); } }
function _createClass(t, p, s) { if (p) _defineProperties(t.prototype, p); if (s) _defineProperties(t, s); Object.defineProperty(t, "prototype", { writable: false }); return t; }
function _setPrototypeOf(t, e) { return Object.setPrototypeOf(t, e); }
function _inherits(t, e) {
  if (typeof e !== "function" && e !== null) throw new TypeError("Super expression must either be null or a function");
  t.prototype = Object.create(e && e.prototype, { constructor: { value: t, writable: true, configurable: true } });
  Object.defineProperty(t, "prototype", { writable: false });
  if (e) _setPrototypeOf(t, e);
}
function _getPrototypeOf(t) { return Object.getPrototypeOf(t); }
function _possibleConstructorReturn(t, e) { if (e && (typeof e === "object" || typeof e === "function")) return e; if (e !== undefined) throw new TypeError("Derived constructors may only return object or undefined"); return t; }
function _isNativeReflectConstruct() { try { var t = !Boolean.prototype.valueOf.call(Reflect.construct(Boolean, [], function () {})); } catch (t) {} return (_isNativeReflectConstruct = function () { return !!t; })(); }
function _callSuper(t, o, e) { o = _getPrototypeOf(o); return _possibleConstructorReturn(t, _isNativeReflectConstruct() ? Reflect.construct(o, e || [], _getPrototypeOf(t).constructor) : o.apply(t, e)); }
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
var log = [], out = {};
function wait(v) { return Promise.resolve(v); }
var Base = function () {
  function Base(n) { _classCallCheck(this, Base); this.n = n; }
  return _createClass(Base, [
    { key: "plain", value: function plain() { return "plain " + this.n; } },
    { key: "load", value: function () { var _m = _asyncToGenerator(function* (a) { var v = yield wait(a + this.n); log.push('load ' + v); return v * 2; }); function load() { return _m.apply(this, arguments); } return load; }() },
    { key: "size", get: function () { return this.n * 3; } },
    { key: "both", value: function () { var _m = _asyncToGenerator(function* (a, b) { var x = yield this.load(a); var y = yield this.load(b); return x + y; }); function both() { return _m.apply(this, arguments); } return both; }() }
  ], [{ key: "make", value: function () { var _m = _asyncToGenerator(function* (n) { return new this(yield wait(n)); }); function make() { return _m.apply(this, arguments); } return make; }() }]);
}();
var Sub = function (_Base) {
  function Sub() { _classCallCheck(this, Sub); return _callSuper(this, Sub, arguments); }
  _inherits(Sub, _Base);
  return _createClass(Sub, [{ key: "fail", value: function () { var _m = _asyncToGenerator(function* (w) { try { yield wait(1); throw new Error(w); } catch (e) { return 'caught ' + e.message + this.size; } }); function fail() { return _m.apply(this, arguments); } return fail; }() }]);
}(Base);
function _Under(n) { _classCallCheck(this, _Under); this.u = n; }
out.Under = _createClass(_Under, [{ key: "get", value: function () { var _m = _asyncToGenerator(function* () { return 'under ' + (yield wait(this.u)); }); function get() { return _m.apply(this, arguments); } return get; }() }, { key: "now", value: function now() { return this.u; } }]);
var entry = { key: "twice", value: function () { var _m = _asyncToGenerator(function* () { return 'twice ' + (yield wait(this.k)); }); function twice() { return _m.apply(this, arguments); } return twice; }() };
function Kept(k) { _classCallCheck(this, Kept); this.k = k; }
_createClass(Kept, [entry]);
log.push(typeof entry.value, Object.keys(entry).join());
function call(f) { try { return f(); } catch (e) { return e.constructor.name; } }
log.push(call(function () { return Base(1); }), call(function () { return out.Under(1); }));
log.push(Object.getOwnPropertyNames(Base.prototype).sort().join(), Object.getOwnPropertyNames(out.Under.prototype).sort().join(), new Base(2).plain(), new Sub(4).size, new out.Under(5).now());
Promise.all([new Base(1).load(2), new Sub(3).both(1, 2), Sub.make(6).then(function (s) { return [s instanceof Sub, s.n]; }), new Sub(2).fail("w"), new out.Under("u").get(), new Kept("k").twice()])
  .then(function (r) { print(log.join("; ")); print(JSON.stringify(r)); });
})();
