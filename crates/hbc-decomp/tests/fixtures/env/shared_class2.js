// One function that makes a class, inlined where it is called: its copies share their constructor.
(function () {
  function _classCallCheck(a, n) { "noinline"; if (!(a instanceof n)) throw new TypeError("Cannot call a class as a function"); }
  function _defineProperties(e, r) { "noinline"; for (var t = 0; t < r.length; t++) { var o = r[t]; o.enumerable = o.enumerable || false; o.configurable = true; if ("value" in o) o.writable = true; Object.defineProperty(e, o.key, o); } }
  function _createClass(e, r, t) { "noinline"; if (r) _defineProperties(e.prototype, r); if (t) _defineProperties(e, t); Object.defineProperty(e, "prototype", { writable: false }); return e; }
  function _getPrototypeOf(t) { "noinline"; return Object.setPrototypeOf ? Object.getPrototypeOf(t) : t.__proto__; }
  function _possibleConstructorReturn(t, e) { "noinline"; if (e && ("object" == typeof e || "function" == typeof e)) return e; if (void 0 !== e) throw new TypeError("Derived constructors may only return object or undefined"); if (void 0 === t) throw new ReferenceError("this hasn't been initialised - super() hasn't been called"); return t; }
  function _isNativeReflectConstruct() { "noinline"; try { var t = !Boolean.prototype.valueOf.call(Reflect.construct(Boolean, [], function () {})); } catch (t) {} return (_isNativeReflectConstruct = function () { return !!t; })(); }
  function _callSuper(t, o, e) { "noinline"; return o = _getPrototypeOf(o), _possibleConstructorReturn(t, _isNativeReflectConstruct() ? Reflect.construct(o, e || [], _getPrototypeOf(t).constructor) : o.apply(t, e)); }
  function _inherits(t, e) { "noinline"; if ("function" != typeof e && null !== e) throw new TypeError("Super expression must either be null or a function"); t.prototype = Object.create(e && e.prototype, { constructor: { value: t, writable: true, configurable: true } }); Object.defineProperty(t, "prototype", { writable: false }); if (e) Object.setPrototypeOf(t, e); }
  var errors = {};
  function E(sym, getMessage, Base) {
    "inline";
    errors[sym] = (function (_Base) {
      "inline";
      function NodeError() {
        var _this;
        _classCallCheck(this, NodeError);
        _this = _callSuper(this, NodeError);
        Object.defineProperty(_this, "message", { value: getMessage.apply(_this, arguments), writable: true, configurable: true });
        _this.name = _this.name + " [" + sym + "]";
        NodeError.made = (NodeError.made || 0) + 1;
        delete _this.name;
        return _this;
      }
      _inherits(NodeError, _Base);
      return _createClass(NodeError, [{ key: "code", get: function () { return sym; } }, { key: "toString", value: function () { return this.name + " [" + sym + "]: " + this.message; } }]);
    })(Base);
  }
  E("BOUNDS", function (n) { return n ? n + " is outside" : "outside"; }, RangeError);
  E("TYPE", function (n, v) { return n + " is a " + typeof v; }, TypeError);
  E("RANGE", function (n, r, v) { return n + " not in " + r + ": " + v; }, RangeError);
  print(String(new errors.BOUNDS("x")), new errors.BOUNDS("x") instanceof RangeError, new errors.BOUNDS().code);
  print(String(new errors.TYPE("y", 1)), new errors.TYPE("y", 1) instanceof TypeError, new errors.TYPE("a", 2).code);
  print(String(new errors.RANGE("z", "1..2", 3)), new errors.RANGE() instanceof RangeError, new errors.RANGE().code);
  print(errors.BOUNDS.made, errors.TYPE.made, errors.RANGE.made);
})();
