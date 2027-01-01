var log = [];
function say(x) { log.push(x); return x; }
// No `yield` is in the `try`, so nothing stops the generator there: the compiler makes no copy
// of the `finally` for a `.return()` (BlueWallet's `closure.close()` after a realm read).
function* apart(box, bad) {
  var open = yield 'open';
  try {
    say('read ' + open);
    if (bad) throw 'bad ' + open;
    box.got = open;
  } finally {
    box.close(open);
  }
  yield 'after ' + box.got;
  return 'end';
}
// The same where a `yield` is in the `try`: here a `.return()` runs the `finally`.
function* inside(box, bad) {
  var open = yield 'open';
  try {
    var more = yield 'more ' + open;
    if (bad) throw 'bad ' + more;
    box.got = more;
  } finally {
    box.close(open);
  }
  yield 'after ' + box.got;
  return 'end';
}
// A `catch` of the source that does what the `finally` around it does.
function* twice(box, bad) {
  var open = yield 'open';
  try {
    try {
      say('read ' + open);
      if (bad) throw 'bad ' + open;
      box.got = open;
    } catch (e) {
      box.close(open);
      throw e;
    }
  } finally {
    box.close(open);
  }
  yield 'after ' + box.got;
  return 'end';
}
// One with an early `return` in the `try`, and a test in the `finally`.
function* early(box, bad) {
  var open = yield 'open', job = null;
  try {
    job = say('job ' + open);
    if (bad === 'out') return 'early';
    if (bad) throw 'bad ' + open;
    box.got = job;
  } finally {
    if (job) box.close(job);
  }
  yield 'after ' + box.got;
  return 'end';
}
function drive(name, make, bad, at, how) {
  log = [];
  var box = { got: 'none', close: function (x) { say('close ' + x); } }, g = make(box, bad), r;
  for (var n = 0; n < 6; n++) {
    try {
      r = n !== at ? g.next('v' + n) : how === 'stop' ? g.return('stopped') : g.throw('thrown');
    } catch (e) { say('threw ' + e); break; }
    say((r.done ? 'done ' : 'got ') + r.value);
    if (r.done) break;
  }
  print(name + ' ' + bad + ' ' + how + ' ' + at + ': ' + log.join(', '));
}
[['apart', apart], ['inside', inside], ['twice', twice], ['early', early]].forEach(function (p) {
  [false, true, 'out'].forEach(function (bad) {
    drive(p[0], p[1], bad, -1, 'run');
    for (var at = 1; at < 4; at++) {
      drive(p[0], p[1], bad, at, 'stop');
      drive(p[0], p[1], bad, at, 'throw');
    }
  });
});
