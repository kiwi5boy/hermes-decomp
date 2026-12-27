// versions: 96 98 99
// d3-zoom's touch and wheel timers: two variables the outer function declares
// and never reads, each set by its own inner function. Both were named after
// what is stored in them, `timeout`, and printed as one variable.
globalThis.setTimeout = function (fn, ms) { return { fn: fn, ms: ms }; };
globalThis.clearTimeout = function (t) { t.fn = null; };
globalThis.zoom = function (out) {
  var touchstarting, touchending;
  function started(ms) {
    if (touchstarting) clearTimeout(touchstarting);
    touchstarting = setTimeout(function () { touchstarting = null; }, ms);
    out.push("started " + ms);
  }
  function ended(ms) {
    if (touchending) clearTimeout(touchending);
    touchending = setTimeout(function () { touchending = null; }, ms);
    out.push("ended " + ms);
  }
  // No function may read both: their names met there, and were kept apart.
  function start() { return touchstarting ? touchstarting.ms : "none"; }
  function end() { return touchending ? touchending.ms : "none"; }
  return { started: started, ended: ended, start: start, end: end };
};
var out = [];
var z = globalThis.zoom(out);
z.started(5);
out.push(z.start() + "/" + z.end());
z.started(6);
z.ended(7);
out.push(z.start() + "/" + z.end());
print(out.join());
