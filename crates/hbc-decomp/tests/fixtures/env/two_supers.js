// Two classes of one module, each with Babel's `_createSuper` inlined: the two
// `_super` slots share a name, and the first one's store was dropped (date-fns).
(function () {
var defs = {}, cache = {};
function __d(f, id, deps) { defs[id] = [f, deps]; }
function __r(id) {
  if (cache[id]) return cache[id].exports;
  var m = (cache[id] = { exports: {} });
  defs[id][0](globalThis, __r, __r, __r, m, m.exports, defs[id][1]);
  return m.exports;
}
__d(function (global, require, _i, _a, module, exports, deps) {
  "use strict";
  function _inherits(a, b) {
    Object.setPrototypeOf(a.prototype, b.prototype);
    Object.setPrototypeOf(a, b);
  }
  function _createSuper(Derived, has) {
    return function _createSuperInternal() {
      var Super = Object.getPrototypeOf(Derived), result;
      if (has) {
        result = Reflect.construct(Super, arguments, Object.getPrototypeOf(this).constructor);
      } else {
        result = Super.apply(this, arguments);
      }
      if (result && (typeof result === "object" || typeof result === "function")) return result;
      if (this === void 0) throw new ReferenceError("this hasn't been initialised - super() hasn't been called");
      return this;
    };
  }
  function _isNative() {
    try { return typeof Reflect !== "undefined" && !!Reflect.construct; } catch (e) { return false; }
  }
  function check(a, b) { if (!(a instanceof b)) throw new TypeError("Cannot call a class as a function"); }
  var Setter = (function () {
    function Setter() { check(this, Setter); this.name = "setter"; }
    Setter.prototype.validate = function () { return true; };
    return Setter;
  })();
  exports.Setter = Setter;
  var Other = (function () {
    function Other() { check(this, Other); this.name = "other"; }
    return Other;
  })();
  var ValueSetter = (function (_Setter) {
    _inherits(ValueSetter, _Setter);
    var _super = _createSuper(ValueSetter, _isNative());
    function ValueSetter(value) {
      var _this;
      check(this, ValueSetter);
      _this = _super.call(this);
      _this.value = value;
      return _this;
    }
    ValueSetter.prototype.get = function () { return this.name + this.value; };
    return ValueSetter;
  })(Setter);
  exports.ValueSetter = ValueSetter;
  var DateSetter = (function (_Setter2) {
    _inherits(DateSetter, _Setter2);
    var _super2 = _createSuper(DateSetter, _isNative());
    function DateSetter() {
      var _this2;
      check(this, DateSetter);
      for (var n = arguments.length, args = new Array(n), k = 0; k < n; k++) args[k] = arguments[k];
      _this2 = _super2.call.apply(_super2, [this].concat(args));
      _this2.priority = 10;
      return _this2;
    }
    DateSetter.prototype.get = function () { return this.name + this.priority; };
    return DateSetter;
  })(Other);
  exports.DateSetter = DateSetter;
}, 0, []);
var m = __r(0);
var v = new m.ValueSetter(3), d = new m.DateSetter(1);
print(v.get(), v instanceof m.ValueSetter, v.validate());
print(d.get(), d instanceof m.DateSetter, d instanceof m.ValueSetter);
})();
