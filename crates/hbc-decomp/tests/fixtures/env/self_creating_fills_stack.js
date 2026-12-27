// versions: 98 99
// lodash's `merge`: its callback fills in the stack where it was called without
// one, and the call hermesc inlined into it makes the callback again over the
// stack it has by then.
(function () {
  function Stack() { this.seen = []; }
  Stack.prototype.has = function (k) { return this.seen.indexOf(k) >= 0; };
  Stack.prototype.set = function (k) { this.seen.push(k); return this; };
  Stack.prototype.delete = function (k) { this.seen.splice(this.seen.indexOf(k), 1); };
  function each(source, visit) {
    const keys = Object.keys(source);
    for (let i = 0; i < keys.length; i++) visit(source[keys[i]], keys[i]);
  }
  function base(object, source, depth, customizer, stack) {
    if (object === source) return;
    each(source, function (value, key) {
      stack || (stack = new Stack());
      if (value !== null && typeof value === "object") {
        deep(object, source, key, depth, base, customizer, stack);
      } else {
        const next = customizer ? customizer(object[key], value, key, stack) : undefined;
        object[key] = next === undefined ? value : next;
      }
    });
  }
  function deep(object, source, key, depth, merge, customizer, stack) {
    const value = source[key];
    if (stack.has(value)) { object[key] = "seen"; return; }
    let next = object[key];
    if (next === null || typeof next !== "object") next = {};
    stack.set(value);
    merge(next, value, depth + 1, customizer, stack);
    stack.delete(value);
    object[key] = next;
  }
  globalThis.merge = function (object, source, customizer) {
    base(object, source, 0, customizer);
    return object;
  };
})();
const loop = { n: 1 };
loop.self = loop;
print(JSON.stringify(globalThis.merge({ a: { b: 1 } }, { a: { c: { d: 2, e: { f: 3 } } }, g: 4 })));
print(JSON.stringify(globalThis.merge({}, { loop })));
print(JSON.stringify(globalThis.merge({ n: 1, m: { n: 2 } }, { n: 5, m: { n: 6, k: { n: 7 } } }, (a, b, k, s) => (k === "n" ? [a, b, s.seen.length] : undefined))));
