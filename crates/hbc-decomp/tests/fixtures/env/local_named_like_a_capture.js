// A local printed under the name of a variable of an enclosing function, and a store to
// or a test of the outer one beside it. Passes that compare variables by name took the
// two for one: d3's scale lost the store of its factor, Expensify's plural text its
// search term, and a Discord store no longer cleared a setting.
(function () {
  var first = [function (list) { return [list[0], list[1]]; }][0];
  var makeScale = [function makeScale() {
    var x0 = 0, x1 = 1, t0, t1, k10, transform;
    function scale(x) { return k10 === 0 ? 0.5 : (transform(+x) - t0) * k10; }
    scale.domain = function (d) {
      var pair;
      return arguments.length
        ? ((pair = first(d, 2)), (x0 = pair[0]), (x1 = pair[1]), (t0 = transform((x0 = +x0))),
          (t1 = transform((x1 = +x1))), (k10 = t0 === t1 ? 0 : 1 / (t1 - t0)), scale)
        : [x0, x1];
    };
    scale.pattern = function (d) {
      if (!arguments.length) return [x0, x1];
      [x0, x1] = first(d, 2);
      t0 = transform((x0 = +x0));
      t1 = transform((x1 = +x1));
      k10 = t0 === t1 ? 0 : 1 / (t1 - t0);
      return scale;
    };
    return function (t) {
      (transform = t), (t0 = t(x0)), (t1 = t(x1)), (k10 = t0 === t1 ? 0 : 1 / (t1 - t0));
      return scale;
    };
  }][0];
  var suggestions = [function suggestions(count, query = "") {
    return {
      one: "One suggestion" + (query ? " for " + query : ""),
      other: function (n) {
        return "Suggestions" + (query ? " for " + query : "") + ": " + n + (count ? "" : "!");
      },
    };
  }][0];
  var makeRoom = [function makeRoom(me) {
    var overlay = false, pinned = false, joined = true, left = {};
    return {
      load: function (saved) {
        pinned = saved != null && saved.pinned;
        overlay = (saved == null ? undefined : saved.overlay) ?? false;
      },
      pin: function (p) { pinned = p.value; },
      disconnect: function (user, room) {
        if (joined && user === me()) { left[room] = true; joined = false; }
        
        if (user === me()) { delete left.other; if (!pinned) overlay = false; }
      },
      show: function () { return [overlay, pinned, joined, Object.keys(left).join()].join(" "); },
    };
  }][0];

  var s = makeScale()(function (x) { return x; });
  print(s(0.25), s.domain([0, 10])(5), s.domain([3, 3])(5), s.domain([0, 100])(5), s.domain().join());
  print(s.pattern([0, 10])(5), s.pattern([3, 3])(5), s.pattern([0, 4])(1), s.pattern().join());
  print(suggestions(1, "cat").one, suggestions(1, "cat").other(2), suggestions(0).other(3));
  var room = makeRoom(function () { return "me"; });
  room.load(null); print(room.show());
  room.load({ pinned: true, overlay: true }); print(room.show());
  room.pin({ value: true }); room.disconnect("me", "a"); print(room.show());
  room.pin({ value: false }); room.disconnect("you", "b"); print(room.show());
  room.disconnect("me", "c"); print(room.show());
})();
