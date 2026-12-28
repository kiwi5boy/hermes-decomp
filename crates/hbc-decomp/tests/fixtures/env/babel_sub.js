// Babel's ES5 classes, as Metro bundles for Hermes v96 hold them.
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
var Base = function () {
  function Base(n) { _classCallCheck(this, Base); this.n = n; }
  return _createClass(Base, [
    { key: "say", value: function say() { return "base " + this.n; } },
    { key: "size", get: function () { return this.n * 2; }, set: function (v) { this.n = v; } },
    { key: "odd name", value: function () { return "odd"; } }
  ], [{ key: "make", value: function make(n) { return new this(n); } }]);
}();
var Mid = function (_Base) {
  function Mid() { _classCallCheck(this, Mid); return _callSuper(this, Mid, arguments); }
  _inherits(Mid, _Base);
  return _createClass(Mid, [{ key: "mid", value: function mid() { return "mid " + this.say(); } }]);
}(Base);
var key = "comp" + "uted";
var Leaf = function (_Mid) {
  function Leaf(a, b) {
    var _this;
    _classCallCheck(this, Leaf);
    _this = _callSuper(this, Leaf, [a + b]);
    _this.late = function () { return _this.say() + "!"; };
    _this.b = b;
    return _this;
  }
  _inherits(Leaf, _Mid);
  return _createClass(Leaf, [
    { key: "say", value: function say() { return "leaf " + this.n; } },
    { key: key, value: function () { return "computed " + this.b; } }
  ]);
}(Mid);
var List = function (_Leaf) {
  function List() {
    var _this;
    _classCallCheck(this, List);
    for (var l = arguments.length, args = new Array(l), k = 0; k < l; k++) args[k] = arguments[k];
    _this = _callSuper(this, List, [].concat(args));
    _this.args = args;
    return _this;
  }
  _inherits(List, _Leaf);
  return _createClass(List);
}(Leaf);
var Either = function (_P) {
  function Either() { _classCallCheck(this, Either); return _callSuper(this, Either, arguments); }
  _inherits(Either, _P);
  return _createClass(Either, [{ key: "which", value: function which() { return "either " + this.say(); } }]);
}(typeof globalThis.nothing !== "undefined" ? globalThis.nothing : Mid);
print(new Either(8).which(), new Either(1) instanceof Mid);
var b = new Base(3); b.size = 5;
print(b.say(), b.size, b["odd name"](), Base.make(4).say());
var m = Mid.make(7);
print(m.mid(), m instanceof Base, m.constructor === Mid, Object.keys(m).join());
var l = new Leaf(1, 2);
print(l.mid(), l.late(), l.computed(), l.size);
var x = new List(5, 6);
print(x.mid(), x.args.join(), x instanceof Leaf, List.make(1).n);
try { Base(1); } catch (e) { print(e instanceof TypeError); }
})();
