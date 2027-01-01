// A function that calls itself is inlined once into itself, and that again into each
// reducer: each reducer has two scopes for one `forEach` callback, and each callback
// sets the flag of its own.
(function () {
  var seen = new Map(), log = [];
  function fresh(m) {
    let found = false;
    m.items?.forEach((item) => {
      if ("flags" in item && typeof item.flags === "number") {
        if (!seen.has(item.id)) { seen.set(item.id, item); found = true; log.push(item.id); }
      }
    });
    if (null != m.ref) { found = fresh(m.ref) && found; }
    return found;
  }
  function one(a) { return fresh(a.message); }
  function load(a) { return a.messages.reduce((acc, m) => fresh(m) || acc, false); }
  function loadNested(a) { return a.list.reduce((acc, m) => fresh(m.message) || acc, false); }
  globalThis.load = load; globalThis.loadNested = loadNested; globalThis.one = one;
  const item = (id) => ({ id, flags: 1 });
  print(load({ messages: [{ items: [item(1)], ref: { items: [item(2)] } }] }));
  print(load({ messages: [{ items: [item(3)], ref: { items: [] } }] }));
  print(load({ messages: [{ items: [], ref: { items: [item(4)] } }] }));
  print(loadNested({ list: [{ message: { items: [item(5)], ref: { items: [item(6)] } } }] }));
  print(one({ message: { items: [item(7)], ref: { items: [item(8)] } } }));
  print(log.join());
})();
