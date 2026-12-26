// versions: 98 99
// Discord's `containsMatchingNode`: it runs itself directly and in two callbacks, and hermesc
// inlined it into both, into itself and into its callers, and kept it as well.
(function () {
  function contains(node, test) {
    if (node instanceof Array) return node.some(function (n) { return contains(n, test); });
    var r = test(node);
    if (r != null) return r;
    if (node.content instanceof Array) return contains(node.content, test);
    return node.items instanceof Array && node.items.some(function (n) { return contains(n, test); });
  }
  globalThis.hasLink = function (ast) { return contains(ast, function (n) { return n.type === "link" ? true : null; }); };
  globalThis.hasText = function (ast) { return contains(ast, function (n) { return n.type === "text" ? true : n.type === "stop" ? false : null; }); };
  globalThis.contains = contains;
  var a = [{ type: "list", items: [{ type: "p", content: [{ type: "link" }] }] }];
  var b = { type: "p", content: [{ type: "stop", content: [{ type: "text" }] }, { type: "q" }] };
  print(hasLink(a), hasText(a), hasLink(b), hasText(b), contains(b, function (n) { return n.type === "q" ? "q" : null; }));
})();
