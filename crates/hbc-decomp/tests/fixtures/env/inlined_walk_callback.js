// versions: 96 98 99
// gesture-handler's `traverseAndConfigure`: the `forEach` callback creates itself again with new
// lists, and a small callback inside it reads the scope it was given too.
(function () {
  function walk(node, blocks, extra, log) {
    node.kids.forEach(function (kid) {
      kid.tags.forEach(function (t) { log.push(node.name + t + extra.length); });
      if (kid.kids) {
        var more = blocks ? extra.concat(kid.tags) : extra.slice(1);
        walk(kid, !blocks, more, log);
      } else {
        kid.seen = extra.map(function (e) { return e + kid.name; });
      }
    });
  }
  globalThis.configure = function (root, extra) { var log = []; walk(root, true, extra, log); return log; };
  globalThis.reset = function (root) { var log = ["r"]; walk(root, false, ["q", "w"], log); return log; };
  var leaf = { name: "l", tags: ["3", "4"] }, leaf2 = { name: "m", tags: [] };
  var tree = { name: "a", kids: [{ name: "b", tags: ["1", "2"], kids: [leaf, { name: "c", tags: ["5"], kids: [leaf2] }] }] };
  var one = configure(tree, ["x"]).join();
  print(one, leaf.seen.join(), leaf2.seen.join());
  var two = reset(tree).join();
  print(two, leaf.seen.join(), leaf2.seen.join());
})();
