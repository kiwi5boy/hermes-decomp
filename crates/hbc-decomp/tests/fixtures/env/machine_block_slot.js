// A slot of an async body's own scope that only a nested async closure reads:
// the body stores it, and keeps nothing else that shows it is read.
var log = [];
function wait(v) { return Promise.resolve(v); }
function source(items) {
  var i = 0;
  return { next: function () { return Promise.resolve(i < items.length ? { done: false, value: items[i++] } : { done: true, value: "end" }); } };
}
function query(make, limit) {
  return async function (ctx) {
    var total = "", stopped = false, step;
    var it = make(ctx);
    var loop = async function () {
      var value = step.value;
      if (stopped) return 1;
      total = total + value;
      await wait(0);
      if (total.length >= limit) stopped = true;
      return 0;
    };
    for (step = await it.next(); !step.done; step = await it.next()) {
      if (await loop()) break;
    }
    return total;
  };
}
query(source, 9)(["a", "b"])
  .then(function (v) { log.push(v); return query(source, 2)(["c", "d", "e", "f"]); })
  .then(function (v) { log.push(v); return query(source, 2)([]); })
  .then(function (v) { log.push(v); print(log.join(" ")); }, function (e) { print("failed " + e.message); });
