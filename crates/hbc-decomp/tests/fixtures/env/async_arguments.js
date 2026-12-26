// versions: 98 99
// `arguments` read in an async function or a generator: hermesc has the function that makes the
// machine store it into the environment the machine reads. The store was dropped with that
// function's body, and `...args` read a variable nothing had set.
(function () {
  globalThis.sum = function () { var n = 0; for (var i = 0; i < arguments.length; i++) n += arguments[i]; return n; };
  globalThis.api = {
    pass: async function () { return await sum(...arguments); },
    caught: async function () { try { return await sum(...arguments); } catch (e) { return e.message; } },
    count: async function (a) { var n = arguments.length; await a; return n + ":" + arguments[1]; },
    each: function* () { for (var i = 0; i < arguments.length; i++) yield arguments[i] * 2; },
    self: async function () { await null; return this.tag + arguments.length; },
    inner: async function () { var f = () => arguments[0] + 1; await null; return f(); },
    tag: "t"
  };
  api.pass(1, 2, 3).then(function (v) { print("pass", v); });
  api.caught(4, 5).then(function (v) { print("caught", v); });
  api.count("x", "y").then(function (v) { print("count", v); });
  api.self(1, 1).then(function (v) { print("self", v); });
  api.inner(8).then(function (v) { print("inner", v); });
  print([...api.each(1, 2, 3)].join(" "));
})();
