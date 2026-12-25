// A `try` in a machine left by several ways: a `return` and a `break` out of a
// loop inside it, an early `return` before the `await`, each to its own code.
var log = [];
function wait(v, bad) { return bad ? Promise.reject(new Error(v)) : Promise.resolve(v); }
async function pick(items, want) {
  for (var i = 0; i < items.length; i++) {
    var item = items[i];
    try {
      if (item === "no") return "refused";
      var got = await wait(item, item === "bad");
      if (got === want) return "found " + got;
      if (got === "stop") break;
      log.push("saw " + got);
    } catch (e) {
      log.push("err " + e.message);
      if (want === "bad") return "gave up";
    }
  }
  log.push("after");
  return "none";
}
async function once(mode) {
  var r = "start";
  try {
    if (mode === 0) return "zero";
    if (mode === 1) { r = "one"; } else { r = await wait("two", mode === 3); if (r === "two" && mode === 4) return "four"; }
  } catch (e) {
    log.push("once " + e.message);
    return "failed";
  }
  log.push("tail " + r);
  return r;
}
function settle(p) {
  return p.then(function (v) { log.push("ok:" + v); }, function (e) { log.push("caught:" + e.message); });
}
var p = Promise.resolve();
[[["a", "b", "c"], "b"], [["a", "no"], "z"], [["a", "stop", "b"], "b"], [["a", "bad", "c"], "c"],
  [["bad", "c"], "bad"], [["a"], "z"]].forEach(function (t) { p = p.then(function () { return settle(pick(t[0], t[1])); }); });
[0, 1, 2, 3, 4].forEach(function (m) { p = p.then(function () { return settle(once(m)); }); });
p.then(function () { print(log.join(" ")); });
