// A script's top-level `var`s and functions are properties of the global object,
// not locals of the function the script prints as.
var count = 1, later, never;
function pick(v) { "noinline"; return v + count; }
function run(d) { "noinline"; count = d ? pick(count) : pick(2); later = count; return pick(2); }
print(run(1), count, typeof pick, later, typeof never, "never" in globalThis);
if (count > 1) { print(pick(1), pick(3)); }
var log = [];
function pick(v) { "noinline"; return v; }
function tee(c, d) {
  "noinline";
  var own1;
  function setOwn(v) { own1 = v; }
  function make(size) {
    var res;
    var p = new Promise(function (r) { log.push("run"); res = r; });
    return { p: p, done: function () { res(size + c); }, both: function () { return typeof res + typeof own1 + size; } };
  }
  var m = d ? make(pick(c)) : make(pick(d));
  return { m: m, set: setOwn, own: function () { return own1; } };
}
var t = tee(1, 2), u = tee(1, 0);
t.set("x"); print(t.m.both(), t.own(), u.m.both()); t.m.done(); u.m.done();
