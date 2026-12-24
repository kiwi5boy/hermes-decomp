// A `for...of` over an array in a machine, left by a `return` and a `break`: its
// step runs on every pass, and an array iterator has no `return` to call.
var log = [];
function wait(v, bad) { return bad ? Promise.reject(new Error(v)) : Promise.resolve(v); }
async function pick(items, want) {
  for (var item of items) {
    var got = await wait(item, item === "bad");
    if (got === want) return "found " + got;
    if (got === "stop") break;
    log.push("saw " + got);
  }
  log.push("after");
  return "none";
}
function settle(p) {
  return p.then(function (v) { log.push("ok:" + v); }, function (e) { log.push("caught:" + e.message); });
}
settle(pick(["a", "b"], "b")).then(function () { return settle(pick(["a", "stop"], "z")); })
  .then(function () { return settle(pick(["a", "bad"], "z")); }).then(function () { print(log.join(" ")); });
