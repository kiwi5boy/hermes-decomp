// An async function's machine, which nothing steps with `.return`: `finally`
// blocks that await, branch and hold a `try` of their own, whose `.return`
// sides need not be read.
var log = [];
function wait(v, bad) { return bad ? Promise.reject(new Error(v)) : Promise.resolve(v); }
async function closes(bad, badClose) {
  var handle = null;
  try {
    handle = await wait("h", false);
    log.push("use " + (await wait("u", bad)));
  } finally {
    if (handle) {
      log.push("close " + (await wait("c", badClose)));
    }
  }
  return "end";
}
async function mutate(bad, badHook) {
  var data = "none";
  try {
    data = await wait("d", bad);
    await wait("s", false);
    return data;
  } catch (e) {
    try {
      await wait("hook", badHook);
    } catch (inner) {
      log.push("inner " + inner.message);
    }
    try {
      await wait("hook2", badHook);
    } catch (inner) {
      log.push("inner2 " + inner.message);
    }
    throw e;
  } finally {
    log.push("next " + data);
  }
}
async function iterate(items, stop) {
  var it = items[Symbol.iterator](), step, seen = [];
  var read = async function () { return step.value === stop; };
  try {
    step = await wait(it.next(), false);
    while (!step.done) {
      if (await read()) break;
      seen.push(step.value);
      step = await wait(it.next(), false);
    }
  } finally {
    if (!step.done) log.push("left " + (await wait("early", false)));
  }
  return seen.join("");
}
function settle(p) {
  return p.then(function (v) { log.push("ok:" + v); }, function (e) { log.push("caught:" + e.message); });
}
settle(closes(false, false))
  .then(function () { return settle(closes(true, false)); })
  .then(function () { return settle(closes(false, true)); })
  .then(function () { return settle(closes(true, true)); })
  .then(function () { return settle(mutate(false, false)); })
  .then(function () { return settle(mutate(true, false)); })
  .then(function () { return settle(mutate(true, true)); })
  .then(function () { return settle(iterate(["a", "b", "c"], "c")); })
  .then(function () { return settle(iterate(["a", "b"], "z")); })
  .then(function () { print(log.join(" ")); });
