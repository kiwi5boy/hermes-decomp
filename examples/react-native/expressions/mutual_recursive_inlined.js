// SC3: `wire` is inlined into `onOk`, `onFail` and their caller, so the two
// callbacks create each other, each on a new block holding its depth's tag.
var wire = function (tag) {
  return {
    ok: function (v) { return v > 2 ? tag + ":" + v : wire(tag + "+").fail(v + 1); },
    fail: function (v) { return wire(tag + "-").ok(v + 1); }
  };
};
var a = wire("a");
var b = wire("b");
print(a.ok(0), b.fail(0), a.ok(5));
