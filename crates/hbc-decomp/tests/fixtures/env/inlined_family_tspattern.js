// versions: 98 99
// ts-pattern's shape (Discord module 5745, PARENT_CYCLES_PLAN.md): `chainable` inlined into
// its callers and into `optional`, created at the top level several times, and an array
// chainable whose `optional` and `select` create it again. A parent-cycle fix that picks one
// parent for `optional` hoists it to the top level, where its captures read the wrong scope.
(function () {
  var M = Symbol("matcher");
  function intersection(a, b) { return { all: [a.tag, b.tag] }; }
  function union(a, b) { return { any: [a.tag, b.tag] }; }
  function sel(k, p) { return p === undefined ? { sel: k.tag } : { sel: k + ":" + p.tag }; }
  var chainable = function (pattern) {
    return Object.assign(pattern, {
      optional: function () { return optional(pattern); },
      and: function (q) { return intersection(pattern, q); },
      or: function (q) { return union(pattern, q); },
      select: function (k) { return k === undefined ? sel(pattern) : sel(k, pattern); }
    });
  };
  function optional(pattern) {
    return chainable({ tag: "opt(" + pattern.tag + ")", [M]: function () { return { matcherType: "optional", p: pattern }; } });
  }
  var any = chainable({ tag: "any" });
  var unknown = chainable({ tag: "unknown" });
  var str = Object.assign(chainable({ tag: "string" }), {
    startsWith: function (s) { return chainable({ tag: "starts:" + s }); },
    endsWith: function (s) { return chainable({ tag: "ends:" + s }); }
  });
  var num = chainable({ tag: "number" });
  var merged = Object.assign(chainable({ tag: "bool" }), { extra: 1 });
  function arrayChainable(pattern) {
    return Object.assign(chainable(pattern), {
      optional: function () { return arrayChainable(optional(pattern)); },
      select: function (k) { return arrayChainable(k === undefined ? sel(pattern) : sel(k, pattern)); }
    });
  }
  function array(p) {
    var q = p === undefined ? any : p;
    return arrayChainable({ tag: "array(" + q.tag + ")", [Symbol.iterator]: function () { return [q][Symbol.iterator](); } });
  }
  function not(p) { return chainable({ tag: "not(" + p.tag + ")" }); }
  var a = array(str.startsWith("x")).optional().optional();
  var b = not(num).and(unknown).all.join("&");
  print([any.tag, a.tag, b, merged.extra, str.endsWith("z").or(any).any.join("|"), array().select("k").tag].join(" "));
})();
