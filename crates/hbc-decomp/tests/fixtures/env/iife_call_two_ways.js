// joi's bundle: `(function (e) { … }).call(this, r(3).Buffer)`. hermesc tests whether
// `call` is the builtin and inlines the function on that way, so its closures are made
// twice. The class in it reads itself by the variable of one of the two copies.
globalThis.lib = (function () {
  const mods = [
    function (e, t, r) { e.exports.Buffer = "buffer"; },
    function (e, t, r) {
      (function (b) {
        const kind = typeof Symbol === "function" ? (x) => typeof x : (x) => !x;
        const refs = r(2);
        e.exports = (function () {
          function Set() {
            if (!(this instanceof Set)) throw new TypeError("Cannot call a class as a function");
            this._set = [];
          }
          Set.prototype.add = function (v, ref) {
            if (!refs.isRef(v) && this.has(v)) return;
            this._set.push(b + kind(v) + v);
          };
          Set.prototype.has = function (v) { return this._set.indexOf(b + kind(v) + v) >= 0; };
          Set.prototype.slice = function () {
            const s = new Set();
            s._set = this._set.slice();
            return s;
          };
          Set.prototype.values = function () { return this._set.slice(); };
          return Set;
        })();
      }).call(this, r(0).Buffer);
    },
    function (e, t, r) { t.isRef = (x) => x === null; },
  ];
  const cache = {};
  function req(i) {
    if (cache[i]) return cache[i].exports;
    const m = (cache[i] = { exports: {} });
    mods[i].call(m.exports, m, m.exports, req);
    return m.exports;
  }
  const made = req(1);
  return { Set: made };
})();
const s = new lib.Set();
s.add(1); s.add(1); s.add("x");
const c = s.slice();
c.add(2);
print(s.values().join(), c.values().join(), c instanceof lib.Set);
