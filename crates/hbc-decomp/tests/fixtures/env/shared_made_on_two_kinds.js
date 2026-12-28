// Redux Toolkit's listener middleware: `createPause(signal)` is inlined into two creators (each
// making `pause` twice) and called at once in `fork`: its last callback is made on
// the scope `pause` itself was made on, which is another one in each copy.
globalThis.lib = (function () {
  const err = (r) => ({ name: "TaskAbortError", message: "task cancelled (reason: " + r + ")" });
  const validate = (signal) => { if (signal.aborted) { throw err(signal.reason); } };
  const race = (signal, p) => { let cleanup = 0; return new Promise((res, rej) => {
      if (signal.aborted) { rej(err(signal.reason)); return; }
      cleanup = () => signal.name; p.finally(() => cleanup()).then(res, rej);
    }).finally(() => { cleanup = 0; }); };
  const createPause = (signal) => (p) => race(signal, p).then((out) => { validate(signal); return out + "@" + signal.name; }).catch((e) => e.message);
  function first(a, b) { return { pause: createPause(a), wait: createPause(b), n: a.name }; }
  function second(x) { const y = { name: x.name + "2" }; const api = { pause: createPause(x) }; api.wait = createPause(y); return api; }
  function fork(s, p) { const mine = { name: "f" + s.name }; const result = p.then((v) => v + mine.name); return { result: createPause(s)(result), mine }; }
  return { first, second, fork };
})();
const S = (name, aborted) => ({ name, aborted, reason: "r" + name });
(async function () {
  const a = lib.first(S("a"), S("b")), c = lib.second(S("c"));
  print(await a.pause(Promise.resolve(1)), await a.wait(Promise.resolve(2)), await c.pause(Promise.resolve(3)), await c.wait(Promise.resolve(4)));
  print(await lib.fork(S("d"), Promise.resolve(5)).result, await lib.first(S("x", true), S("y")).pause(Promise.resolve(6)));
  const s = S("late"); const w = lib.second(s).pause(Promise.resolve(7)); s.aborted = true; print(await w);
  const t = S("q"); const f = lib.fork(t, Promise.resolve(8)); t.aborted = true; print(await f.result);
})();
