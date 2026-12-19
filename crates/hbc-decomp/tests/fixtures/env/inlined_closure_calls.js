// versions: 98 99
// Calls hermesc inlines into a function that cannot name the callee's scope.
// `wrappedEmit` is created in `record` and only ever called, so every call is
// inlined and its own body deleted; the copies in `takeSnapshot` and in
// `record.snapshot` read `record`'s `o` through the closure. `next` is
// inlined the same way with a constant folded in, and its result used.
let wrappedEmit;
let takeSnapshot;
let next;
function record(o) {
  wrappedEmit = (e) => { o.emit(e); };
  takeSnapshot = (c) => { wrappedEmit({ c }); };
  let id = 0;
  next = (step) => { id += step; return "id" + id; };
  takeSnapshot(1);
  return () => { wrappedEmit = undefined; };
}
record.snapshot = (c) => {
  if (!takeSnapshot) throw new Error("not started");
  takeSnapshot(c);
};
record.name2 = () => next(2) + "/" + next(2);
try { record.snapshot(0); } catch (e) { print(e.message); }
const stop = record({ emit: (e) => print("emit", JSON.stringify(e)) });
record.snapshot(2);
print(record.name2());
stop();
try { record.snapshot(3); } catch (e) { print("after stop", e.message); }
