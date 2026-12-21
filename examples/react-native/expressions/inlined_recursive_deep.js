// SC2c: hermesc inlines `chainable` into `optional` and into its callers, so
// `optional`'s method is created by each caller and by itself, each time on a
// new `pattern`. Three calls deep: every creation reads its own block.
var chainable = function (pattern) {
  return Object.assign(pattern, {
    optional: function () { return optional(pattern); },
    and: function (q) { return { both: [pattern.tag, q.tag] }; }
  });
};
function optional(pattern) {
  return chainable({ tag: "opt(" + pattern.tag + ")", kind: "optional" });
}
function startsWith(s) { return chainable({ tag: "starts:" + s }); }
function endsWith(s) { return chainable({ tag: "ends:" + s }); }
var x = startsWith("a").optional();
var y = endsWith("b").optional().optional().optional();
print([x.tag, y.tag, y.kind, startsWith("c").and(endsWith("d")).both.join("&")].join(" "));
