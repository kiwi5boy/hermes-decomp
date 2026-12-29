// A `for...of` in a generator whose body is a `try` that holds another: each `catch` goes on with the loop.
(function () {
  function make(log, parse) {
    return function* (rows) {
      var seen = [], got = yield rows;
      for (var row of got) {
        try {
          var code = row.code();
          if (seen.includes(code)) continue;
          try { parse(code); } catch (_) { continue; }
          seen.push(code);
          log.push("new " + code);
        } catch (e) {}
      }
      return seen;
    };
  }
  function run(name, values) {
    var log = [], closed = 0;
    var rows = values.map(function (v) { return { code: function () { if (v === "bad") throw "row"; return v; } }; });
    var it = make(log, function (c) { if (c === "odd") throw "parse"; })(rows);
    var list = it.next().value, i = 0;
    var source = { [Symbol.iterator]: function () { return this; }, next: function () { return { done: i >= list.length, value: list[i++] }; }, return: function () { closed++; return {}; } };
    print(name + ": " + it.next(source).value.join() + " | " + log.join() + " | " + closed);
  }
  run("plain", ["a", "b", "a"]);
  run("bad", ["bad", "a", "odd", "c", "a"]);
  run("none", []);
  globalThis.k = [make];
})();
