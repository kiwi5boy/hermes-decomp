// Babel classes whose constructor calls super on more than one path, and those of Babel 7.9 to
// 7.22, which keep `_createSuper(X)` in a variable. `late` uses `this` on a path with no super
// before it and has to stay a function.
(function () {
function _classCallCheck(a, n) { 'noinline'; if (!(a instanceof n)) throw new TypeError("Cannot call a class as a function"); }
function _defineProperties(t, r) { 'noinline'; for (var i = 0; i < r.length; i++) { var o = r[i]; o.enumerable = o.enumerable || false; o.configurable = true; if ("value" in o) o.writable = true; Object.defineProperty(t, o.key, o); } }
function _createClass(t, p, s) { 'noinline'; if (p) _defineProperties(t.prototype, p); if (s) _defineProperties(t, s); Object.defineProperty(t, "prototype", { writable: false }); return t; }
function _setPrototypeOf(t, e) { 'noinline'; return Object.setPrototypeOf(t, e); }
function _inherits(t, e) { 'noinline';
  if (typeof e !== "function" && e !== null) throw new TypeError("Super expression must either be null or a function");
  t.prototype = Object.create(e && e.prototype, { constructor: { value: t, writable: true, configurable: true } });
  Object.defineProperty(t, "prototype", { writable: false });
  if (e) _setPrototypeOf(t, e);
}
function _getPrototypeOf(t) { 'noinline'; return Object.getPrototypeOf(t); }
function _possibleConstructorReturn(t, e) { 'noinline'; if (e && (typeof e === "object" || typeof e === "function")) return e; if (e !== undefined) throw new TypeError("Derived constructors may only return object or undefined"); return t; }
function _isNativeReflectConstruct() { 'noinline'; try { var t = !Boolean.prototype.valueOf.call(Reflect.construct(Boolean, [], function () {})); } catch (t) {} return (_isNativeReflectConstruct = function () { return !!t; })(); }
function _callSuper(t, o, e) { 'noinline'; o = _getPrototypeOf(o); return _possibleConstructorReturn(t, _isNativeReflectConstruct() ? Reflect.construct(o, e || [], _getPrototypeOf(t).constructor) : o.apply(t, e)); }
function _assertThisInitialized(e) { 'noinline'; if (void 0 === e) throw new ReferenceError("this hasn't been initialised - super() hasn't been called"); return e; }
function _createSuper(Derived) { 'noinline';
  var has = _isNativeReflectConstruct();
  return function _createSuperInternal() {
    var Super = _getPrototypeOf(Derived), result;
    if (has) { var NewTarget = _getPrototypeOf(this).constructor; result = Reflect.construct(Super, arguments, NewTarget); } else { result = Super.apply(this, arguments); }
    return _possibleConstructorReturn(this, result);
  };
}
function Base(a, b) { this.a = a; this.b = b; this.kind = new.target ? "new" : "call"; }
Base.prototype.show = function () { return [this.constructor.name, this.a, this.b, this.c].join(); };

var Two = (function (_P) {
  function Two(s, o) {
    var _this;
    _classCallCheck(this, Two);
    if (/^[0-9]+$/.test(s)) { _this = _callSuper(this, Two, [s.length, o]); } else { _this = _callSuper(this, Two, [s, o]); }
    return _assertThisInitialized(_this);
  }
  _inherits(Two, _P);
  return _createClass(Two);
})(Base);
var Made = (function (_P) {
  _inherits(Made, _P);
  var _super = _createSuper(Made);
  function Made(s, o) {
    var _this;
    _classCallCheck(this, Made);
    _this = _super.call(this, s + "!", o);
    _this.c = "made";
    return _this;
  }
  _createClass(Made, [{ key: "twice", value: function twice() { return this.a + this.a; } }]);
  return Made;
})(Base);
var Many = (function (_P) {
  _inherits(Many, _P);
  var _super = _createSuper(Many);
  function Many(o) {
    var _this;
    _classCallCheck(this, Many);
    if (o == null) throw new TypeError("no options");
    var t = o.t;
    if (o.m != null) { _this = _super.call(this, String(o.m)); }
    else if (o.op === "x") { _this = _super.call(this, "".concat(o.l, " x ").concat(o.r)); }
    else { if (o.op === "y") t = "why"; _this = _super.call(this, "?", t); }
    _this.c = t;
    return _possibleConstructorReturn(_this);
  }
  _createClass(Many, [{ key: "toString", value: function toString() { return "Many " + this.a; } }]);
  return Many;
})(Base);
var Late = (function (_P) {
  _inherits(Late, _P);
  var _super = _createSuper(Late);
  function Late(s) {
    var _this;
    _classCallCheck(this, Late);
    if (s) { _this = _super.call(this, s); } else { this.c = "own"; _this = this; }
    return _this;
  }
  return _createClass(Late);
})(Base);
var all = [new Two("123", 1), new Two("ab", 2), new Made("m", 3), new Many({ m: 1, t: 2 }), new Many({ op: "x", l: 1, r: 2 }), new Many({ op: "y" }), new Many({ op: "z", t: 5 }), new Late("s"), new Late("")];
print(all.map(function (x) { return x.show(); }).join(";"));
print(all[2].twice(), String(all[3]), all[0] instanceof Base, Made.name, all[7].kind);
try { new Many(); } catch (e) { print(e.message); }
try { Made(); } catch (e) { print(e.constructor.name); }
})();
