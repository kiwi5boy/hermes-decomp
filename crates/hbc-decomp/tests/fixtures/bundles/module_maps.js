// Metro's own runtime holds a `Map` too, in the scope around every module. A
// module's maps then avoid its name, and none may take the name of another
// (Expensify 4819: `map` became the `map3` beside it, and two maps were one).
const started = {};
const registry = new Map();
globalThis.runtime = function (id) {
  return started[id] ? registry.get(id) : undefined;
};
__d(function (g, r, i, a, m, e, d) {
  const gestures = new Map();
  const oldHandlers = new Map();
  const handlers = new Map();
  const testIDs = new Map();
  e.find = function (tag) {
    return gestures.get(tag);
  };
  e.findOld = function (tag) {
    return oldHandlers.get(tag);
  };
  e.findByTestID = function (id) {
    const tag = testIDs.get(id);
    return tag === undefined ? null : gestures.get(tag) ?? handlers.get(tag) ?? null;
  };
  e.register = function (tag, handler, id) {
    gestures.set(tag, handler);
    handlers.set(tag, id);
    oldHandlers.delete(tag);
    testIDs.set(id, tag);
  };
}, 0, []);
__r(0);
