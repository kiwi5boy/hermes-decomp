// versions: 98 99
// ts-pattern's array matcher (Discord module 5745): `optional` and `select` each make the
// array matcher again, through a helper hermesc inlined into both and dropped. The factories
// of the two and the helper call each other, so all three are declared side by side.
(function () {
  globalThis.sel = function (k, p) { return p === undefined ? { tag: k.tag, sel: 1 } : { tag: k + ":" + p.tag }; };
  function iter(p) { return { size: function () { return p.tag.length; } }; }
  function opt(p) { return { tag: "opt(" + p.tag + ")" }; }
  globalThis.api = {
    array: function (tag) {
      function chain(p) {
        return Object.assign(Object.assign(p, iter(p)), {
          optional: function () { return chain(opt(p)); },
          select: function (k) { return chain(k === undefined ? sel(p) : sel(k, p)); }
        });
      }
      return chain({ tag: tag });
    }
  };
  var a = api.array("x");
  print(a.optional().optional().tag, a.select("k").optional().tag, a.optional().select().size());
})();
