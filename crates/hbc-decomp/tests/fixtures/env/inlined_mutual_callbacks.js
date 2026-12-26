// versions: 98 99
// Sentry's `dropUndefinedKeys` (CoachRX module 1204, Expensify 739, Discord 698): a recursive
// visitor whose two callbacks each run it again. hermesc inlined it into its caller and into
// both callbacks, so each callback creates the two on a scope of its own.
(function () {
  function isPojo(v) { var c = v.constructor; return c === Object || c === undefined; }
  function visit(value, memo) {
    if (value === null || typeof value !== "object") return value;
    var seen = memo.get(value);
    if (seen !== undefined) return seen;
    if (Array.isArray(value)) {
      var items = [];
      memo.set(value, items);
      value.forEach(function (v) { items.push(visit(v, memo)); });
      return items;
    }
    if (!isPojo(value)) return value;
    var out = {};
    memo.set(value, out);
    Object.keys(value).forEach(function (k) {
      if (value[k] !== undefined) out[k] = visit(value[k], memo);
    });
    return out;
  }
  globalThis.drop = function (v) { return visit(v, new Map()); };
  print(JSON.stringify(drop({ a: 1, b: undefined, c: [1, { d: undefined, e: [2, { f: 3 }] }], g: { h: { i: 4 } } })));
})();
