var log = [];
function say(x) { log.push(x); }
// A download that takes itself off a queue in a `finally` (Rocket.Chat's `downloadMediaFile`).
// On the first way out the compiler knows the key and the job are as they started, so that copy
// of the `finally` reads `queue['']` and `undefined` where the others read the variables.
function make(start, queue, opts) {
  return new Promise(function* (resolve, reject) {
    var key = '', job, result, opened;
    var emit = function (x) { say('emit ' + x); };
    try {
      var path = start(opts.name);
      if (!path) return reject();
      key = 'k' + path;
      job = { run: function () { return 'job ' + path; } };
      queue[key] = job;
      result = yield job.run();
      if (!result) { emit(''); return reject(); }
      if (opts.a && opts.b) {
        opened = yield 'open ' + result;
        if (!opened) { emit(''); return reject(); }
      }
      yield 'save ' + result;
      emit(result);
      return resolve(result);
    } catch (e) {
      emit('');
      return reject();
    } finally {
      if (queue[key] === job) delete queue[key];
    }
  });
}
// Steps it by hand; at the `at`th step, stops it, throws into it or sends nothing.
function drive(name, opts, at, how) {
  log = [];
  var queue = {}, made, save = Promise;
  Promise = function (f) { made = f; };
  make(function (n) { return n; }, queue, opts);
  Promise = save;
  var g = made(function (v) { say('resolve ' + v); return 'yes'; }, function () { say('reject'); return 'no'; }), r, sent;
  for (var n = 0; n < 8; n++) {
    try {
      r = n !== at ? g.next(sent) : how === 'stop' ? g.return('stopped') : how === 'throw' ? g.throw('bad') : g.next(undefined);
    } catch (e) { say('threw ' + e); break; }
    sent = r.value;
    say((r.done ? 'done ' : 'got ') + r.value);
    if (r.done) break;
  }
  print(name + ' ' + how + ' ' + at + ': ' + log.join(', ') + '; left ' + Object.keys(queue).join());
}
['stop', 'throw', 'nothing'].forEach(function (how) {
  for (var at = -1; at < 5; at++) {
    drive('open', { name: 'p', a: 1, b: 1 }, at, how);
    drive('plain', { name: 'p', a: 1 }, at, how);
  }
  drive('none', { name: '' }, -1, how);
});
