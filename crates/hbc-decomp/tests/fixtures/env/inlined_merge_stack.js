// versions: 96 98 99
// lodash's `baseMerge`: the callback stores into its captured `stack` and is created again
// by itself, `baseMergeDeep` and `baseMerge` being inlined into it. Each level shares the
// stack it was given, and a merge that was given none makes its own.
(function () {
  globalThis.made = 0;
  function Stack() { made++; this.seen = []; }
  globalThis.each = function (o, fn) { for (var k in o) fn(o[k], k); };
  function baseMerge(object, source, depth, stack) {
    if (object === source) return;
    each(source, function (value, key) {
      stack || (stack = new Stack());
      if (typeof value === "object") {
        stack.seen.push(depth + key);
        var next = object[key] || (object[key] = {});
        baseMerge(next, value, depth + 1, stack);
        stack.seen.push("-" + key);
      } else {
        object[key] = value + stack.seen.length;
      }
    });
  }
  globalThis.merge = function (a, b) { baseMerge(a, b, 0); return a; };
  globalThis.mergeWith = function (a, b, s) { baseMerge(a, b, 5, s); return a; };
  var s = { seen: ["x"] };
  print(JSON.stringify(merge({ p: 1 }, { a: { b: { c: 1 }, d: 2 }, e: 3 })), made);
  print(JSON.stringify(mergeWith({}, { a: { b: 1 }, q: { r: { t: 5 } } }, s)), made, s.seen.join());
  print(JSON.stringify(mergeWith({}, { z: 1 })), made);
})();
