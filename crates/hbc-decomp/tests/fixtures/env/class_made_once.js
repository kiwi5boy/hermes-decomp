// A Babel class with one instance, `new (function () { … }())()`.
(function () {
function _defineProperties(t, props) { for (var i = 0; i < props.length; i++) { var d = props[i]; d.enumerable = d.enumerable || false; d.configurable = true; if ("value" in d) d.writable = true; Object.defineProperty(t, d.key, d); } }
function _createClass(C, protoProps, staticProps) { 'noinline'; if (protoProps) _defineProperties(C.prototype, protoProps); if (staticProps) _defineProperties(C, staticProps); Object.defineProperty(C, "prototype", { writable: false }); return C; }
function _classCallCheck(i, C) { if (!(i instanceof C)) throw new TypeError("Cannot call a class as a function"); }
var log = [];
function once() {
  var Omni = function () { function Omni() { _classCallCheck(this, Omni); this.n = 1; log.push("made"); } return _createClass(Omni, [{ key: "show", value: function show() { return "n " + this.n; } }]); }();
  return new Omni();
}
var one = new (function () { function One() { _classCallCheck(this, One); this.v = 5; } return _createClass(One, [{ key: "twice", value: function twice() { return this.v * 2; } }]); }())();
print(one.twice());
print(once().show(), log.join());
})();
