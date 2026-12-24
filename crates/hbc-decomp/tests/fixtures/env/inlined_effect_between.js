// versions: 98 99
// B2 (PARENT_CYCLES_PLAN.md §8.1): `handle`'s effect between its slot fills and the closure it
// creates (`log.push("d" + e.url)`, Discord's image loader's `cache.delete(e.url)`) touches no
// slot of its scope, so the copy's slice stepped over it, and the original's too. The copy was
// replaced by a call to `handle` and the effect was left before it: it ran twice.
(function () {
  var log = [];
  var later = [];
  function handle(a, e) {
    var callbacks = e.callbacks;
    log.push("d" + e.url);
    if (callbacks != null) callbacks.forEach(function (fn) { fn(a, e); });
  }
  function done(url, cbs) {
    var size = { url: url };
    log.push("s" + url);
    handle(false, { callbacks: cbs, url: url });
  }
  function fail(entry) { later.push(function () { handle(true, entry); }); }
  var keep = [handle];
  var cbs = [function (a, e) { log.push("cb" + a + e.url); }];
  done("a", cbs);
  fail({ callbacks: cbs, url: "b" });
  done("c", null);
  while (later.length) later.shift()();
  keep[0](true, { callbacks: null, url: "k" });
  print(log.join(","));
})();
