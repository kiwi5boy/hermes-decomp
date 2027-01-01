// A `try` with more than one way out: the code after it runs outside it, so its error passes
// the `catch` by and a `finally` before it has run. Each function runs with every call
// throwing in turn.
function returnsInside(q) {
  try { if (!q('a')) return 'early'; } catch (e) { return 'caught'; }
  var v = q('b');
  if (v == null) return 'none';
  return q('c');
}
function catchThrows(q) {
  try { if (q('a')) { q('b'); return 'left'; } } catch (e) { q('c'); throw e; }
  q('d');
  return 'end';
}
function breakPastFinally(q) {
  a: {
    try { if (q('a')) break a; q('b'); } finally { q('c'); }
    q('d');
  }
  q('e');
}
function returnsPastFinally(q) {
  try { if (q('a')) return q('b'); q('c'); } finally { q('d'); }
  return q('e');
}
function threeWays(q) {
  var r = 'none';
  a: {
    b: {
      try {
        if (q('a')) break a;
        if (q('b')) break b;
        r = q('c');
      } catch (e) { return 'caught ' + r; }
      q('d');
    }
    q('e');
  }
  q('f');
  return r;
}
function inALoop(q) {
  var n = 0;
  for (var i = 0; i < 2; i++) {
    try { if (q('a' + i)) continue; n++; if (q('b' + i)) break; } catch (e) { return 'caught ' + n; }
    q('c' + i);
    n += 10;
  }
  q('d');
  return n;
}
function nested(q) {
  try {
    try { if (q('a')) return 'in'; } catch (e) { q('b'); return 'inner'; }
    q('c');
  } catch (e) { return 'outer'; }
  return q('d');
}
function pastTheCatch(q) {
  var r;
  a: {
    try { r = q('a'); if (r) break a; } catch (e) { r = 'caught'; }
    q('b');
  }
  return [r, q('c')].join();
}
// hermesc copies this `finally` to each way out: it folds back to one.
function staysAFinally(q) {
  var x = q('a');
  try { if (!x) return; if (q('b')) q('c'); q('d'); } finally { q('e'); }
}
// The same around a `catch`: both are read whole, or neither has its `finally`.
function catchInAFinally(q) {
  try {
    try { q('a'); if (q('b')) return q('c'); } catch (e) { q('d'); }
  } finally { q('e'); }
  return 'end';
}
// The test behind the last call cannot throw: it stays in the `return`.
function testsTheLast(q) {
  try { return q('a') === true; } catch (e) { return 'caught'; }
}
// Nor can making an object: no way out of this one needs a label.
function saysWhy(q) {
  try {
    if (!q('a')) return { why: 'a', rest: [q] };
    if (!q('b')) return { why: 'b' };
    return function () { return q; };
  } catch (e) { return 'caught'; }
}
[returnsInside, catchThrows, breakPastFinally, returnsPastFinally, threeWays, inALoop, nested, pastTheCatch, staysAFinally, testsTheLast, saysWhy, catchInAFinally].forEach(function (f, k) {
  for (var yes = 0; yes < 4; yes++) {
    for (var bad = 0; bad < 8; bad++) {
      var seen = [], n = 0, out;
      try {
        out = f(function (x) {
          seen.push(x);
          if (++n === bad) throw 'E' + x;
          return n <= 2 ? !!(yes >> (n - 1) & 1) : false;
        });
      } catch (e) { out = '!' + e; }
      if (n >= bad) print(k, yes, bad, seen.join(' '), String(out && out.why || typeof out === 'function' || out));
    }
  }
});
