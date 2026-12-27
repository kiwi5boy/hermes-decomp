// versions: 98 99
// TanStack Query's `createRetryer` and Onyx's `resolveIsReadyPromise`: a
// promise's executor stores a closure over its `resolve`, and hermesc copies
// the closure's body to where it is called, which no name of `resolve`
// reaches. One copy holds another inlined call, one writes a variable that both
// functions see.
globalThis.retryer = function (config) {
  var continueFn;
  var thenable = { status: "pending" };
  var isResolved = null;
  const pause = () => new Promise((resolve) => {
    continueFn = (value) => {
      if (isResolved() || config.canRun()) resolve(value);
    };
    config.onPause();
  });
  isResolved = () => thenable.status !== "pending";
  return {
    pause: pause,
    finish() { thenable = { status: "done" }; },
    continue() { continueFn?.(); return thenable; },
  };
};
let ready = false;
let resolveReady;
globalThis.wait = function () {
  return new Promise((resolve) => {
    resolveReady = () => { ready = true; resolve(); };
  });
};
globalThis.flush = function (log) {
  log("flush", ready);
  if (resolveReady) resolveReady();
  log("flushed", ready);
};
const log = [];
const r = retryer({ canRun() { return false; }, onPause() { log.push("pause"); } });
r.pause().then((v) => print("resumed", v));
log.push(r.continue().status);
r.finish();
log.push(r.continue().status);
wait().then(() => print("ready", ready));
flush((a, b) => log.push(a, b));
print(log.join());
