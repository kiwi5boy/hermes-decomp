var log = [];
function say(x) { log.push(x); }
// Ways out across several `finally`s, each `return` with a copy of each.
function* two(x) { try { try { if (x) return 1; yield 2; } finally { a(); } } finally { b(); } }
function* three(x) { try { try { try { if (x) { q('x'); return 1; } yield 2; } finally { a(); } } finally { b(); } } finally { c(); } }
function* caught(p, x) { try { try { try { var v = yield p; } catch (e) { q(e); return; } finally { a(); } if (!v) { q(0); return; } q(v); } finally { b(); } } finally { c(); } }
// The same call in both: a way out runs it twice.
function* same(x) { try { try { if (x) return 1; yield 2; } finally { a(); } } finally { a(); } }
// The inner one's `return` runs the inner `finally` only once past the outer `try`.
function* between(x) { try { try { if (x) return 1; yield 2; } finally { a(); } q('mid'); yield 3; } finally { b(); } }
// What one way out knows (`false`), the `finally` reads from its variable.
function* known(x) { var ok = false; try { yield 1; if (x) q('x'); yield 2; ok = true; yield 3; } finally { self.busy = false; if (ok && self.again) q('again'); } }
// msgpack's decoder: a for await in a `try` whose `finally` clears a flag.
function decode(it, array) {
  var me = this;
  return (function* () {
    if (me.entered) { q('nested'); return; }
    try {
      me.entered = true;
      var header = array, left = -1, abrupt = false, failed = false, err, i;
      try {
        for (i = steps(it); (abrupt = !(step = yield i.next()).done); abrupt = false) {
          var step, v = step.value;
          if (array && left === 0) throw new Error('extra ' + v);
          q(v);
          if (header) { left = 2; header = false; q('head'); }
          try { while (true) { yield 'item' + v; if (--left === 0) break; } } catch (e) { if (!(e instanceof RangeError)) throw e; }
          q('read');
        }
      } catch (e) { failed = true; err = e; }
      finally {
        try { if (abrupt && i.return != null) yield i.return(); }
        finally { if (failed) throw err; }
      }
    } finally { me.entered = false; }
  })();
}
var self = { set busy(v) { say('busy ' + v); }, again: 1 };
function a() { say('a'); }
function b() { say('b'); }
function c() { say('c'); }
function q(x) { say('q ' + x); }
function steps(it) { return it; }
// Steps it by hand; at the `at`th step, stops it or throws into it.
function drive(name, make, at, how) {
  log = [];
  var g = make(), r, sent;
  for (var n = 0; n < 14; n++) {
    try {
      r = n !== at ? g.next(sent) : how === 'stop' ? g.return('stopped') : g.throw(how === 'range' ? new RangeError('r') : 'thrown');
    } catch (e) { say('threw ' + e); break; }
    sent = r.value;
    say(r.done ? 'done ' + r.value : 'got ' + (typeof r.value === 'object' ? 'step' : r.value));
    if (r.done) break;
  }
  print(name + ' ' + how + ' ' + at + ': ' + log.join(', '));
}
var made = {
  two0: function () { return two(0); }, two1: function () { return two(1); },
  three0: function () { return three(0); }, three1: function () { return three(1); },
  caught0: function () { return caught(0, 0); }, caught1: function () { return caught(5, 0); },
  same0: function () { return same(0); }, same1: function () { return same(1); },
  between0: function () { return between(0); }, between1: function () { return between(1); },
  known0: function () { return known(0); }, known1: function () { return known(1); }
};
Object.keys(made).forEach(function (name) {
  for (var at = -1; at < 4; at++) { drive(name, made[name], at, 'stop'); if (at > 0) drive(name, made[name], at, 'throw'); }
});
[false, true].forEach(function (array) {
  for (var at = -1; at < 10; at++) ['stop', 'throw', 'range'].forEach(function (how) {
    if (at < 1 && how !== 'stop') return;
    var k = 0, me = { entered: false, decode: decode };
    drive('decode ' + array, function () {
      return me.decode({ next: function () { say('next'); return { done: k++ >= 2, value: k }; }, return: function () { say('return'); return 'closed'; } }, array);
    }, at, how);
    print('  entered ' + me.entered);
  });
});
