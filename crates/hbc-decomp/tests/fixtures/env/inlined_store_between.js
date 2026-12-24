// versions: 98 99
// B2 (PARENT_CYCLES_PLAN.md §8.1), beside inlined_effect_between: the statement the original's
// slice steps over is a store into an outer scope, with no call in it. `count` adds to `n`
// between its slot fills and its closure; left behind the call, the copy's `n = n + 1` counted
// every turn twice.
(function () {
  var log = [];
  var later = [];
  var n = 0;
  function count(e) {
    var cbs = e.cbs;
    n = n + 1;
    if (cbs != null) cbs.forEach(function (fn) { fn(e); });
  }
  function once(url, cbs) {
    var entry = { url: url };
    log.push("o" + url);
    count({ cbs: cbs, url: url });
  }
  function retry(entry) { later.push(function () { count(entry); }); }
  var keep = [count];
  var cbs = [function (e) { log.push("cb" + e.url + n); }];
  once("a", cbs);
  retry({ cbs: cbs, url: "b" });
  once("c", null);
  while (later.length) later.shift()();
  keep[0]({ cbs: null, url: "k" });
  print(log.join(","), n);
})();
