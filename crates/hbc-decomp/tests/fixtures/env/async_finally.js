// `finally` blocks the generator lift folded only when straight-line: one that
// branches, one that creates a closure (each copy hermesc makes of the finally
// compiles its own), one that deletes a property, and a `try`/`catch` inside a
// `try`/`finally` whose catch rethrows conditionally, and early `return`s inside
// a `try`/`finally` (each leaves through its own copy of the finally).
var log = [];
function wait(v, bad) { return bad ? Promise.reject(new Error(v)) : Promise.resolve(v); }
async function branchy(bad) {
  var got = null;
  try {
    got = await wait("b", bad);
    return got;
  } finally {
    if (got !== "b") log.push("cleanup:" + bad);
  }
}
async function closes(bad) {
  try {
    await wait("c", bad);
    log.push("c-ok");
  } finally {
    var f = function () { return "fin" + bad; };
    log.push(f());
  }
}
var pending = { k: 1 };
async function deletes(bad) {
  try {
    await wait("d", bad);
  } finally {
    delete pending.k;
    log.push("del:" + ("k" in pending));
    pending.k = 1;
  }
}
async function nested(bad, abort) {
  var handle = "h";
  try {
    try {
      var v = await wait("n", bad);
      log.push("n:" + v);
    } catch (e) {
      if (abort) throw new Error("aborted");
      throw e;
    }
  } finally {
    if (handle) log.push("rm:" + handle);
  }
}
async function early(skip) {
  var cur = { v: 1 };
  try {
    if (skip) return "skipped";
    var got = await wait("e", false);
    if (skip === 0) return "zero:" + got;
    log.push("e-body");
  } finally {
    if (cur.v) log.push("e-fin:" + skip);
  }
  return "end";
}
function settle(p) {
  return p.then(function (v) { log.push(v === undefined ? "ok" : "ok:" + v); },
    function (e) { log.push("caught:" + e.message); });
}
settle(branchy(false))
  .then(function () { return settle(branchy(true)); })
  .then(function () { return settle(closes(false)); })
  .then(function () { return settle(closes(true)); })
  .then(function () { return settle(deletes(false)); })
  .then(function () { return settle(deletes(true)); })
  .then(function () { return settle(nested(false, false)); })
  .then(function () { return settle(nested(true, false)); })
  .then(function () { return settle(nested(true, true)); })
  .then(function () { return settle(early(true)); })
  .then(function () { return settle(early(0)); })
  .then(function () { return settle(early(false)); })
  .then(function () { print(log.join(" ")); });
