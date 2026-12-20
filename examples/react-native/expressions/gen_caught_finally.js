// A generator `try` whose catch cannot throw, with a `finally` (v98/v99 give
// it no catch-and-rethrow, only copies), a v96 `finally` with a parameter, and
// one after code of its own; each driven through next, throw and return.
var log = [];
function note(x) { log.push(x); return x; }
function* swallow(x) { try { return yield x; } catch (e) { note("caught"); } finally { note("fin"); } }
function* runsOn() { try { yield 1; } catch (e) { note(e); } finally { note("fin"); } yield 2; return 3; }
function* param(x, y) { note("start"); try { yield x; yield y; } finally { note(x + y); } return x * y; }
function step(it, act) {
  try {
    var r = act === 1 ? it.return(9) : act === 2 ? it.throw(8) : it.next(5);
    return r.value + "," + r.done;
  } catch (e) {
    return "threw," + e;
  }
}
function drive(it, a, b, c) {
  var out = [step(it, a), step(it, b), step(it, c), step(it, 0)];
  print(out.join(" "), log.join());
  log.length = 0;
}
drive(swallow(1), 0, 0, 0); drive(swallow(1), 0, 1, 0); drive(swallow(1), 0, 2, 0); drive(swallow(1), 1, 0, 0);
drive(runsOn(), 0, 0, 0); drive(runsOn(), 0, 1, 0); drive(runsOn(), 0, 2, 0); drive(runsOn(), 0, 0, 1);
drive(param(2, 3), 0, 0, 0); drive(param(2, 3), 0, 1, 0); drive(param(2, 3), 0, 0, 2); drive(param(2, 3), 0, 2, 0);
