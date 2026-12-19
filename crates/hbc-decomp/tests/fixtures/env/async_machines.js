// Generator and async machines that stayed raw: one with no suspend (an empty
// `function*`, an `async` function with no `await`), a `try`/`catch`/`finally`
// whose outer `try` hermesc enters with no store of its own, and a setter
// destructured into a captured variable that an async arrow calls, beside a
// catch variable that took the same placeholder name.
var log = [];
function* empty() {}
function* ret(x) { return x * 2; }
async function noAwait(x) { if (x > 1) return "big"; return "small"; }
async function noAwaitTry(x) { try { if (x) throw new Error("e" + x); return 1; } catch (e) { return e.message; } }
function setLoading(v) { log.push("L" + v); }
function later(v, bad) { return bad ? Promise.reject(new Error(v)) : Promise.resolve(v); }
async function load(bad) {
  setLoading(true);
  try {
    var v = await later("ok", bad);
    log.push(v);
  } catch (e) {
    log.push("err:" + e.message);
  } finally {
    setLoading(false);
  }
}
var mod = { useState: function (v) { return [v, function (n) { log.push("set:" + n); }]; } };
function useThing(dispatch) {
  const [loading, setBusy] = mod.useState(false);
  const [err, setErr] = mod.useState(null);
  const refetch = async () => {
    setBusy(true);
    setErr(null);
    try {
      try { await Promise.resolve(dispatch()); } catch (e) { setErr(e); }
    } finally {
      setBusy(false);
    }
  };
  return { loading: loading, err: err, refetch: refetch };
}
var g = ret(4);
log.push(JSON.stringify(empty().next()), JSON.stringify(g.next()), JSON.stringify(g.next()));
Promise.all([noAwait(1), noAwait(5), noAwaitTry(0), noAwaitTry(3)])
  .then(function (v) { log.push(v.join("/")); return load(false); })
  .then(function () { return load(true); })
  .then(function () { return useThing(function () { return 1; }).refetch(); })
  .then(function () { return useThing(function () { throw new Error("x"); }).refetch(); })
  .then(function () { print(log.map(String).join(" ")); });
