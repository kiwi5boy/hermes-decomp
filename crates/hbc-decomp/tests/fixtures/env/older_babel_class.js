// Babel before 7.9: `_possibleConstructorReturn` checks with `_assertThisInitialized`,
// `_getPrototypeOf` replaces itself, spread arguments go through `call.apply`.
(function (g) {
  function _classCallCheck(i, C) { if (!(i instanceof C)) { throw new TypeError("Cannot call a class as a function"); } }
  function _defineProperties(t, props) { for (var i = 0; i < props.length; i++) { var d = props[i]; d.enumerable = d.enumerable || false; d.configurable = true; if ("value" in d) d.writable = true; Object.defineProperty(t, d.key, d); } }
  function _createClass(C, p, s) { if (p) _defineProperties(C.prototype, p); if (s) _defineProperties(C, s); return C; }
  function _assertThisInitialized(self) { if (self === void 0) { throw new ReferenceError("this hasn't been initialised - super() hasn't been called"); } return self; }
  function _possibleConstructorReturn(self, call) { if (call && (typeof call === "object" || typeof call === "function")) { return call; } return _assertThisInitialized(self); }
  function _getPrototypeOf(o) { _getPrototypeOf = Object.setPrototypeOf ? Object.getPrototypeOf : function _getPrototypeOf(o) { return o.__proto__ || Object.getPrototypeOf(o); }; return _getPrototypeOf(o); }
  function _setPrototypeOf(o, p) { _setPrototypeOf = Object.setPrototypeOf || function _setPrototypeOf(o, p) { o.__proto__ = p; return o; }; return _setPrototypeOf(o, p); }
  function _inherits(sub, sup) { if (typeof sup !== "function" && sup !== null) { throw new TypeError("Super expression must either be null or a function"); } sub.prototype = Object.create(sup && sup.prototype, { constructor: { value: sub, writable: true, configurable: true } }); if (sup) _setPrototypeOf(sub, sup); }

  var Base = function () {
    function Base() { _classCallCheck(this, Base); this.args = [].slice.call(arguments); }
    _createClass(Base, [{ key: "show", value: function show() { return this.name() + "(" + this.args.join(",") + ")"; } }, { key: "name", value: function name() { return "base"; } }]);
    return Base;
  }();
  var One = function (_B) {
    _inherits(One, _B);
    function One(a) { var _this; _classCallCheck(this, One); _this = _possibleConstructorReturn(this, _getPrototypeOf(One).call(this, a, "one")); _this.extra = a + 1; return _this; }
    _createClass(One, [{ key: "name", value: function name() { return "one" + this.extra; } }]);
    return One;
  }(Base);
  var Bare = function (_B2) {
    _inherits(Bare, _B2);
    function Bare() { _classCallCheck(this, Bare); return _possibleConstructorReturn(this, _getPrototypeOf(Bare).apply(this, arguments)); }
    _createClass(Bare, [{ key: "name", value: function name() { return "bare"; } }]);
    return Bare;
  }(Base);
  var Spread = function (_B3) {
    _inherits(Spread, _B3);
    function Spread() {
      var _getPrototypeOf2, _this2;
      _classCallCheck(this, Spread);
      for (var _len = arguments.length, args = new Array(_len), _key = 0; _key < _len; _key++) { args[_key] = arguments[_key]; }
      _this2 = _possibleConstructorReturn(this, (_getPrototypeOf2 = _getPrototypeOf(Spread)).call.apply(_getPrototypeOf2, [this].concat(args)));
      _this2.count = args.length;
      _this2.later = function () { return _this2.count; };
      return _this2;
    }
    _createClass(Spread, [{ key: "name", value: function name() { return "spread" + this.later(); } }]);
    return Spread;
  }(Base);
  // Not a class helper: it answers the first of two like it, but checks nothing.
  function pick(a, b) { if (b && (typeof b === "object" || typeof b === "function")) { return b; } return a; }
  g.classes = [new One(4), new Bare(1, 2), new Spread(7, 8, 9)];
  g.pick = pick;
})(globalThis);
classes.forEach(function (c) { print(c.show(), c instanceof classes[1].constructor); });
print(pick(1, 2), pick(1, "x"), typeof pick(1, {}));
