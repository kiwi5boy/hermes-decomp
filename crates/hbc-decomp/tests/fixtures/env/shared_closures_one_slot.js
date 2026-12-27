// versions: 98 99
// A store inlined into one function for each name it is asked for: its `on` and
// `emit` share a list that nothing else names.
(function () {
  function target(methods) {
    const stores = {};
    const hook = methods.hook;
    const store = (name) => {
      if (!stores[name]) {
        let rest;
        let first;
        stores[name] = {
          on(f) { if (hook) hook(name, f); rest = [f, rest]; first = first || f; return this; },
          emit(x) { for (let r = rest; r; r = r[1]) r[0](name + x); },
          size() { let n = 0; for (let r = rest; r; r = r[1]) n++; return n; },
          first() { return first; },
        };
      }
      return stores[name];
    };
    const emitA = store("a").emit;
    const emitB = store("b").emit;
    store("c").on(emitA);
    return { store, emitA, emitB, start() { store("a").on(emitB); emitA(methods.from); } };
  }
  globalThis.target = target;
})();
const t = globalThis.target({ from: 1, hook: (n) => print("hook", n) });
t.store("a").on((x) => print("A", x));
t.store("b").on((x) => print("B", x));
t.emitA(1);
t.emitB(2);
t.start();
print(t.store("a").size(), t.store("b").size(), t.store("c").size(), t.store("a").first() === t.store("b").first());
