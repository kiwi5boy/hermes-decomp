// Nested generator try/finally: a `.return` runs the inner finally, then the
// outer one (Discord F147365's shape).
var log = [];
function note(x) { log.push(x); return x; }
var flag = { on: true };
function* nested(cb) {
  try {
    try {
      var got = yield 1;
      note(got);
      yield 2;
    } finally {
      flag.on = false;
    }
  } finally {
    note("outer " + flag.on);
    if (cb != null) cb();
  }
}
function step(it, act) {
  try {
    var r = act === 1 ? it.return(9) : act === 2 ? it.throw(8) : it.next(5);
    return r.value + "," + r.done;
  } catch (e) {
    return "threw," + e;
  }
}
function drive(it, a, b) {
  var out = [step(it, a), step(it, b), step(it, 0)];
  print(out.join(" "), log.join());
  log.length = 0;
  flag.on = true;
}
drive(nested(null), 0, 0); drive(nested(null), 0, 1); drive(nested(function () { note("cb"); }), 0, 1); drive(nested(null), 0, 2);
