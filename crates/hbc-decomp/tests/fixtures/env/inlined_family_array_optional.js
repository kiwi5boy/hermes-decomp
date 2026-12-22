// versions: 98 99
// The smallest self-creating family: `arrayChainable` inlined into its own `optional`
// method. Each `optional()` must wrap the pattern it was created on.
(function () {
  var chainable = function (pattern) {
    return Object.assign(pattern, { name: function () { return "c:" + pattern.tag; } });
  };
  var any = chainable({ tag: "any" });
  function arrayChainable(pattern) {
    return Object.assign(chainable(pattern), {
      optional: function () { return arrayChainable({ tag: "opt(" + pattern.tag + ")" }); }
    });
  }
  function array(p) { return arrayChainable({ tag: "array(" + (p === undefined ? any : p).tag + ")" }); }
  var a = array().optional().optional();
  print(a.tag, a.name(), any.name());
})();
