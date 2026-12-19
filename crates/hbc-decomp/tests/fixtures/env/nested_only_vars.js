// versions: 98 99
// flags: -lazy
// A variable of a function that only its nested functions touch: `record`
// writes it, its siblings read it. Compiled lazily (as a large app's bundle
// is), the function keeps its variables in a top-level environment the
// decompiler models as a block scope; the variables are still the function's,
// declared there.
(function () {
  let emit;
  let snapshot;
  function record(sink) {
    emit = function (e) { sink.push(e); };
    snapshot = function (c) { emit({ snap: c }); };
    return function stop() { emit = undefined; snapshot = undefined; };
  }
  function takeSnapshot(c) {
    if (!snapshot) throw new Error("not recording");
    snapshot(c);
  }
  function addEvent(e) { if (emit) emit(e); }
  const out = [];
  try { takeSnapshot(0); } catch (e) { print(e.message); }
  const stop = record(out);
  takeSnapshot(1);
  addEvent("a");
  stop();
  addEvent("b");
  try { takeSnapshot(2); } catch (e) { print(e.message); }
  print(JSON.stringify(out));
})();
