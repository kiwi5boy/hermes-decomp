// A negated BigInt a generator keeps across a `yield`: hermesc negates it once, ahead of the dispatch.
(function () {
  var log = [];
  function* fee(rows) {
    var low = -4n, best = 0n;
    for (var i = 0; i < rows.length; i++) {
      var got = yield rows[i];
      if (got > low) { low = got; best += -4n; }
      try { if (got === -4n) throw "low"; best += got; } catch (e) { best = -4n; log.push(e); }
    }
    return [low, best, -4n];
  }
  async function wait(n) {
    var limit = -7n;
    try { var v = await n; if (v < limit) limit = v; return String(limit) + String(-7n); } finally { log.push("done " + (limit === -7n)); }
  }
  function run(rows) {
    var it = fee(rows), r = it.next();
    while (!r.done) r = it.next(r.value);
    print(rows.length + ": " + r.value.map(String).join(" ") + " " + log.join(","));
    log.length = 0;
  }
  run([1n, 2n]); run([-4n, 9n, -20n]); run([]);
  wait(3n).then(function (v) { print(v + " " + log.join()); return wait(-9n); }).then(function (v) { print(v + " " + log.join()); });
  globalThis.k = [fee, wait];
})();
