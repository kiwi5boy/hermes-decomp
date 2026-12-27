// versions: 98 99
// A loop that calls a small function making a closure. hermesc inlines it, and with it an
// environment built inside the loop: a fresh one each round, though it is the only one of the
// function and passes for its own. Printed as a variable above the loop, every closure read
// the last round's value. A `const` of the loop itself is one variable to Hermes (`shared`).
globalThis.wrapAll = function (into, from) {
  const out = {};
  function wrap(inner, outer) {
    return function (x) { return outer(inner(x)); };
  }
  for (const key in from) {
    if (typeof into[key] === 'function') { out[key] = wrap(into[key], from[key]); }
  }
  return out;
};
globalThis.redirect = function (names, target) {
  const out = {};
  function descriptor(at) {
    return {
      get() { return this.of[at]; },
      set(value) { this.of[at] = value; },
      configurable: true,
      enumerable: true,
    };
  }
  Object.defineProperty(out, 'of', { value: target });
  for (let i = 0; i < names.length; ++i) {
    const name = names[i];
    if (!(name in out)) { Object.defineProperty(out, name, descriptor(name)); }
  }
  return out;
};
globalThis.shared = function (names) {
  const all = [];
  for (let i = 0; i < names.length; ++i) {
    const last = names[i];
    all.push(function () { return last; });
  }
  return all;
};
// The same call inlined before a loop and in it: one body, created on two environments.
(function () {
  function bind(f, dispatch) { return function () { return dispatch(f.apply(this, arguments)); }; }
  globalThis.bindAll = function (actions, dispatch) {
    if (typeof actions === 'function') { return bind(actions, dispatch); }
    const out = {};
    for (const key in actions) {
      const f = actions[key];
      if (typeof f === 'function') { out[key] = bind(f, dispatch); }
    }
    return out;
  };
})();
const both = globalThis.wrapAll({ a: (x) => x + 1, b: (x) => x + 2, c: 3 }, { a: (x) => x * 10, b: (x) => x * 100 });
print(both.a(1), both.b(1));
const target = { p: 1, q: 2 };
const view = globalThis.redirect(['p', 'q'], target);
view.p = 5;
print(JSON.stringify(view), JSON.stringify(target));
print(globalThis.shared(['x', 'y']).map((f) => f()).join());
const bound = globalThis.bindAll({ x: () => 1, y: () => 2 }, (v) => v * 10);
print(bound.x(), bound.y(), globalThis.bindAll(() => 3, (v) => v * 10)());
