// versions: 98 99
// An async helper made by a factory hermesc inlines twice: each copy creates the one
// compiled function on its own scope, and the generator behind it parks that scope in a
// slot across its `await`s and reads `tag`, and the counter further out, through it.
(function () {
  var count = 0;
  var out = [];
  function make(tag) {
    var seen = 0;
    return async function (v) {
      seen += v;
      await null;
      count += 1;
      out.push(tag + seen + "/" + count);
      await null;
      out.push(tag + "done" + count);
      return tag + seen;
    };
  }
  var a = make("a");
  var b = make("b");
  a(1).then(function (x) {
    return b(2).then(function (y) {
      return a(3).then(function (z) { print(out.join(" "), x, y, z, count); });
    });
  });
})();
