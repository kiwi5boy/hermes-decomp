// versions: 98 99
// jQuery's `resolve` (Expensify module 2143): a helper hermesc inlined everywhere and dropped,
// twice into one call's arguments, called again by the closure it makes, and at some calls
// without its last argument. Each call's closure must keep its own handler.
(function () {
  globalThis.both = function (f, g) { return [f, g]; };
  globalThis.run = function (f) { return f(); };
  globalThis.start = function (onOk, onBad) {
    function same(v) { return "same " + v; }
    function thrower(v) { return "thrown " + v; }
    function resolve(depth, handler, special) {
      return function (x) {
        var mightThrow = function () {
          var out = handler(x);
          if (depth < 3 && x > 1) {
            var pair = both(resolve(depth + 1, same, special), resolve(depth + 1, thrower, special));
            return out + " [" + pair[0](x - 1) + " " + pair[1](1) + "]";
          }
          return out + "/" + depth + "/" + special;
        };
        return globalThis.run(mightThrow);
      };
    }
    return [resolve(0, onOk, "s"), both(resolve(1, same), resolve(2, onBad)), resolve(1, onBad)];
  };
  var r = start(function (v) { return "ok " + v; }, function (v) { return "bad " + v; });
  print(r[0](3));
  print(r[1][0](1), r[1][1](1), r[2](2));
})();
