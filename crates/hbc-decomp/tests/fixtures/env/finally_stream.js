var log = [];
function say(x) { log.push(x); }
// A stream read with `for await` inside `try … catch … finally` in a loop, as Babel lowers it
// (BlueWallet's event streams). Of the `try`s v98 and v99 leave open to two readings here, one
// is in its `catch` and one is around it: read alike, stopping it early never closes the stream.
function* stream(open, gone, p) {
  try {
    while (!gone.now) {
      var source = open();
      var more = false, failed = false, error;
      try {
        try {
          for (var it = source.items(), step; more = !(step = yield it.next()).done; more = false) {
            var item = step.value;
            if (gone.now) break;
            try {
              var read = item * 2;
              if (read) yield read;
            } catch (e) { say('bad ' + e); throw e; }
          }
        } catch (e) { failed = true; error = e; } finally {
          try { if (more && it.return != null) yield it.return(); } finally { if (failed) throw error; }
        }
      } catch (e) {
        if (gone.now || (e instanceof Error && e.name === 'AbortError')) break;
        if (e === 'slow') { say('again'); continue; } say('failed ' + e); throw e;
      } finally { source.close(); source = null; }
    }
  } finally { gone.off(p); }
}
function open() {
  var n = 0;
  return {
    items: function () {
      return {
        next: function () { n++; return { value: n, done: n > 2, step: true }; },
        return: function () { say('returned'); return 'r'; }
      };
    },
    close: function () { say('closed'); }
  };
}
function gone() { var left = 2; return { get now() { return left-- <= -6; }, off: function (p) { say('off ' + p); } }; }
// Steps it by hand; at the `at`th step, stops it or throws into it.
function drive(name, make, at, how) {
  log = [];
  var g = make(), r, sent;
  for (var n = 0; n < 16; n++) {
    try {
      r = n !== at ? g.next(sent) : how === 'stop' ? g.return('stopped') : g.throw(how === 'abort' ? Object.assign(new Error('x'), { name: 'AbortError' }) : how);
    } catch (e) { say('threw ' + e); break; }
    sent = r.value;
    say(r.done ? 'done ' + r.value : 'got ' + (typeof r.value === 'object' ? 'step' : r.value));
    if (r.done) break;
  }
  print(name + ' ' + how + ' ' + at + ': ' + log.join(', '));
}
['stop', 'slow', 'abort', 'other'].forEach(function (how) {
  for (var at = -1; at < 9; at++) drive('stream', function () { return stream(open, gone(), 7); }, at, how);
});
