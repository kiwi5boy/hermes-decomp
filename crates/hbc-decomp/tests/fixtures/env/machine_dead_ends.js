// States nothing reaches, and a call that always throws, whose block runs on
// into the machine's own protocol test.
var log = [];
function wait(v, bad) { return bad ? Promise.reject(new Error(v)) : Promise.resolve(v); }
function fail(m) { throw new Error(m); }
async function never() {
  throw new Error("unavailable");
  await wait("x", false);
}
async function always(a) {
  fail("always " + a);
  await wait("y", false);
  return "no";
}
async function branch(a) {
  if (a) fail("branch " + a);
  var v = await wait("z", false);
  if (v !== "z") fail("odd");
  return v;
}
async function constant(bad) {
  var n = 1;
  try {
    n = n + (await wait(1, bad));
    log.push("n" + n);
    n = await wait(1, false);
  } catch (e) {
    n = 1;
    log.push("e" + n);
    await wait(2, false);
  }
  return n;
}
function settle(p) {
  return p.then(function (v) { log.push("ok:" + v); }, function (e) { log.push("caught:" + e.message); });
}
settle(never())
  .then(function () { return settle(always(1)); })
  .then(function () { return settle(branch(0)); })
  .then(function () { return settle(branch(2)); })
  .then(function () { return settle(constant(false)); })
  .then(function () { return settle(constant(true)); })
  .then(function () { print(log.join(" ")); });
