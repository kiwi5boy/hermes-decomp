// versions: 96 98 99
// A call that reads a property, then a store into it (svg `L`: `lineToCubic(p.x, …)`
// before `p.x = x`): the call must not move past the store.
// The callee is picked at run time, so hermesc cannot inline it.
(function () {
  var cubic = globalThis.none || function (a, b, c, d) { return [a, b, c, d]; };
  var moves = {
    L: function (p, to) {
      var x = to[0], y = to[1];
      var c = cubic(p.x, p.y, x, y);
      p.x = x;
      p.y = y;
      return [["C"].concat(c)];
    },
    step: function (p, anim) {
      var done = anim.frame(anim);
      p.current = anim.current;
      return [done, p.current];
    }
  };
  globalThis.api = moves;
})();
var p = { x: 1, y: 2 };
print(JSON.stringify(api.L(p, [5, 6])), JSON.stringify(api.L(p, [7, 8])), JSON.stringify(p));
print(JSON.stringify(api.step({}, { current: 0, frame: function (a) { a.current++; return a.current > 0; } })));
