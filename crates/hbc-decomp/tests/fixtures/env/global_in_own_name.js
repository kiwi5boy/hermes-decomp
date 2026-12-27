// versions: 96 98 99
// A captured variable named for the global it was read from, or for the number it holds:
// `const tick = tick` would read itself. `tick` keeps the first value once the global changes.
globalThis.tick = function (f) { return "first " + f(); };
(function () {
  var first = globalThis.tick;
  var most = 1 / 0, none = 0 / 0;
  function patch() {
    var own = globalThis.tick;
    globalThis.tick = function (f) { return "patched " + own(function () { return f() + most; }); };
  }
  globalThis.api = [patch, function (f) { return first(f); }, function (x) { return x === most ? none : most; }];
})();
globalThis.api[0]();
print(globalThis.tick(function () { return 1; }), globalThis.api[1](function () { return 2; }));
print(globalThis.api[2](1 / 0), globalThis.api[2](5));
