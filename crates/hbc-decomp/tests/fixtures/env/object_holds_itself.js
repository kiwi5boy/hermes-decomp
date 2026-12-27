// versions: 96 98 99
// An object with a property that is the object itself: React's
// `context.Provider = context`. Folded into the literal, the property read what
// the variable held before.
(function () {
  globalThis.createContext = function (value, tag) {
    const context = { $$typeof: tag, value, Provider: null, Consumer: null };
    context.Provider = context;
    context.Consumer = { $$typeof: "consumer", context };
    return context;
  };
  globalThis.queue = function (value) {
    const node = { value, next: null };
    node.next = node;
    return node;
  };
  globalThis.plain = function (value) {
    const o = {};
    o.value = value;
    o.self = o;
    o.list = [value, o];
    o.last = value;
    return o;
  };
})();
const c = globalThis.createContext(1, "context");
print(c.Provider === c, c.Consumer.context === c, Object.keys(c).join());
const q = globalThis.queue(2);
print(q.next === q, q.next.next.value);
const p = globalThis.plain(3);
print(p.self === p, p.list[1] === p, Object.keys(p).join());
