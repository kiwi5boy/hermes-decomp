var log = [];
function say(x) { log.push(x); }
// Two more of finally_sides.js, apart for what v98 and v99 do with them (env_model.rs, KNOWN).
function* caught2(p, x) { try { try { var v = yield p; } catch (e) { q(e); return; } finally { a(); } q(v); } finally { b(); } }
function* own(x, a, b) { try { try { if (x) return 1; yield 2; } finally { a(); } } finally { b(); } }
function a() { say('a'); }
function b() { say('b'); }
function q(x) { say('q ' + x); }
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
  caught2: function () { return caught2(5, 0); },
  own0: function () { return own(0, a, b); }, own1: function () { return own(1, a, b); }
};
Object.keys(made).forEach(function (name) {
  for (var at = -1; at < 4; at++) { drive(name, made[name], at, 'stop'); if (at > 0) drive(name, made[name], at, 'throw'); }
});
