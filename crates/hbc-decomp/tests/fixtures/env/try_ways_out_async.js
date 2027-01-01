var log = [];
function say(x) { log.push(x); }
function src(n, bad) {
  var k = 0;
  return {
    next: function () { say('next'); if (bad === 'next' + k) return Promise.reject('E' + bad); return Promise.resolve({ done: k++ >= n, value: k }); },
    return: function () { say('return'); if (bad === 'return') throw 'Ereturn'; return Promise.resolve({}); }
  };
}
// Sentry's stream wrapper: a for await in a try, and a finally that can throw.
async function wrapper(it, bad) {
  try {
    var abrupt = false, failed = false, err;
    try {
      for (var step; (abrupt = !(step = await it.next()).done); abrupt = false) { say(step.value); await null; }
    } catch (e) { failed = true; err = e; }
    finally {
      try { if (abrupt && it.return != null) await it.return(); }
      finally { if (failed) throw err; }
    }
  } finally {
    say('end');
    if (bad === 'end') throw 'Eend';
  }
}
// Node's map: an early return, a continue in an inner try, all in an outer try.
async function pump(it, f, stop) {
  try {
    var abrupt = false, failed = false, err;
    try {
      for (var step; (abrupt = !(step = await it.next()).done); abrupt = false) {
        var v = step.value;
        if (v === stop) return;
        try { v = f(v); if (v === 0) continue; } catch (e) { v = 'caught ' + e; }
        say(v);
        await null;
      }
    } catch (e) { failed = true; err = e; }
    finally {
      try { if (abrupt && it.return != null) await it.return(); }
      finally { if (failed) throw err; }
    }
    say('eof');
  } catch (e) { say('outer ' + e); }
  finally { say('done'); }
}
// LiveKit's connect: a cleanup behind a catch that returns.
async function connect(p, clean) {
  try {
    try {
      var v;
      try { v = await p; } catch (e) { say('inner'); return; } finally { say('timer'); }
      if (!v) { say('none'); return; }
      say(v);
    } catch (e) { say('outer ' + e); }
    finally { clean(); }
  } finally { say('unlock'); }
}
// The same with the cleanup in a variable a callback reads too.
function joined(p, later) {
  return new Promise(function (resolve, reject) {
    (async function () {
      var tidy, timer;
      say('lock');
      try {
        var stop = function (e) { say('stop ' + e); tidy(); reject(e); };
        later(stop);
        tidy = function () { say('tidy'); timer = 0; };
        timer = 1;
        try {
          var v;
          try { v = await p; } catch (e) { say('inner ' + e); reject(e); return; } finally { say('timer'); }
          if (!v) { resolve('none'); return; }
          if (v === 'bad') throw 'bad value';
          say(v);
          resolve(v);
        } catch (e) { say('outer ' + e); reject(e); }
        finally { tidy(); }
      } finally { say('unlock'); }
    })();
  });
}
// Sentry's feedback form: three ways out of one finally, a catch on one of them.
async function form(target, shot, valid, submit) {
  say('busy');
  try {
    say('prevent');
    if (!(target instanceof Array)) return;
    var got = await shot();
    if (!valid(got)) return;
    try { say('sent ' + await submit(got)); } catch (e) { say('failed ' + e); }
  } catch (e) {
  } finally { say('idle'); }
}
// The wrapper as the generator Babel makes of it, which a reader can stop early.
function* stream(it, bad) {
  var seen = { texts: [], id: '', calls: {}, n: undefined };
  try {
    var abrupt = false, failed = false, err;
    try {
      for (var step; (abrupt = !(step = yield it.next()).done); abrupt = false) { note(step.value, seen); yield 'v' + step.value; }
    } catch (e) { failed = true; err = e; }
    finally {
      try { if (abrupt && it.return != null) yield it.return(); }
      finally { if (failed) throw err; }
    }
  } finally {
    if (seen.id) finish({ id: seen.id }, 0);
    finish({ id: seen.calls.a }, seen.n);
    if (seen.texts.length > 0) { var o = {}; o.id = seen.texts.join(''); finish(o, bad); }
    if (bad && seen.texts.length > 0) { var o2 = {}; o2.id = JSON.stringify(seen.texts); finish(o2, seen.n); }
  }
}
// The same in a module, with each step wrapped and its helpers captured.
var streamOf = (function () {
  var wrap = { default: function (v) { return v; } }, attrs = { id: 'id', n: 'n' }, steps = { default: function (it) { return it; } };
  var ids = [0, 1, 2, 3, 4, 5, 6, 'seven'], load = function (id) { return { finish: function (to, n) { to.end(id + n); } }; };
  return function* (it, span) {
    var seen = { texts: [], id: '', calls: {}, n: undefined }, step;
    try {
      var abrupt = false, failed = false, err, i;
      try {
        for (i = (0, steps.default)(it); (abrupt = !(step = yield (0, wrap.default)(i.next())).done); abrupt = false) { var v = step.value; note(v, seen); yield v; }
      } catch (e) { failed = true; err = e; }
      finally {
        try { if (abrupt && i.return != null) yield (0, wrap.default)(i.return()); }
        finally { if (failed) throw err; }
      }
    } finally {
      if (seen.id) { var o = {}; o[attrs.id] = seen.id; span.set(o); }
      if (seen.texts.length > 0) { var o1 = {}; o1[attrs.n] = JSON.stringify(seen.texts); span.set(o1); }
      var all = [].concat(Object.values(seen.calls), seen.texts), more = [...Object.values(seen.calls), ...seen.texts];
      if (more.length > 0) { var o2 = {}; o2[attrs.n] = JSON.stringify(more) + all.length; span.set(o2); }
      (0, load(ids[7]).finish)(span, seen.n);
    }
  };
})();
var span = { set: function (o) { say('set ' + JSON.stringify(o)); }, end: function (n) { say('end ' + n); } };
function note(v, seen) { say(v); seen.texts.push(v); seen.id = 'i' + v; }
function finish(what, bad) { say('end ' + what.id); if (bad) say('bad'); }
// Steps it by hand, and stops it at the `stop`th yield.
function read(stop, fail, bad, of) {
  var k = 0, it = {
    next: function () { say('next'); return { done: k++ >= 2, value: k }; },
    return: function () { say('return'); return 'closed'; }
  };
  var g = of ? of(it, span) : stream(it, bad), r, sent;
  for (var n = 0; n < 12; n++) {
    try {
      r = n === stop ? g.return('stopped') : n === fail ? g.throw('thrown') : g.next(sent);
    } catch (e) { say('threw ' + e); return; }
    sent = r.value;
    if (r.done) { say('done ' + r.value); return; }
  }
}
var jobs = [];
['', 'next0', 'next1', 'return', 'end'].forEach(function (bad) { jobs.push(['wrapper ' + bad, function () { return wrapper(src(2, bad), bad); }]); });
['', 'next0', 'next1', 'return'].forEach(function (bad) { [0, 2].forEach(function (stop) { [0, 1].forEach(function (z) {
  jobs.push(['pump ' + bad + ' ' + stop + ' ' + z, function () { return pump(src(2, bad), function (x) { return x === z ? 0 : x; }, stop); }]); }); }); });
function clean() { say('clean'); }
jobs.push(['pump cont-next1', function () { return pump(src(2, 'next1'), function () { return 0; }, 9); }]);
jobs.push(['connect ok', function () { return connect(Promise.resolve('v'), clean); }]);
jobs.push(['connect none', function () { return connect(Promise.resolve(0), clean); }]);
jobs.push(['connect bad', function () { return connect(Promise.reject('x'), clean); }]);
[0, 1, 2, 3, 4].forEach(function (k) {
  jobs.push(['form ' + k, function () {
    return form(k === 0 ? {} : [], function () { if (k === 1) throw 'shot'; return 'pic'; },
      function () { return k !== 2; }, function (x) { if (k === 3) throw 'net'; return x; });
  }]);
});
for (var stop = 0; stop < 7; stop++) addRead(stop, -1, stop === 3);
for (var fail = 1; fail < 6; fail++) addRead(-1, fail, false);
['ok', 0, 'bad', null].forEach(function (v) {
  jobs.push(['joined ' + v, function () { return joined(v === null ? Promise.reject('no') : Promise.resolve(v), function () {}); }]);
});
function addRead(stop, fail, bad) {
  jobs.push(['stream ' + stop + ' ' + fail, function () { read(stop, fail, bad); return Promise.resolve(); }]);
  jobs.push(['streamOf ' + stop + ' ' + fail, function () { read(stop, fail, bad, streamOf); return Promise.resolve(); }]);
}
function run(k) {
  if (k === jobs.length) return;
  log = [];
  function end() { print(jobs[k][0] + ': ' + log.join(' ')); run(k + 1); }
  jobs[k][1]().then(end, function (e) { say('threw ' + e); end(); });
}
run(0);
