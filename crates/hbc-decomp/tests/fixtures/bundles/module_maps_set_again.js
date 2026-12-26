// A module's maps are set again by a function it exports, and one is replaced by
// a map that function made: `expired`, first `map4`, is renamed after it, and
// `quests` must not take `map4` while the module body still spells `expired` so.
const started = {};
const registry = new Map();
globalThis.runtime = function (id) {
  return started[id] ? registry.get(id) : undefined;
};
__d(function (g, r, i, a, m, e, d) {
  let quests = new Map();
  let claims = new Map();
  let configs = new Map();
  let seen = new Map();
  let expired = new Map();
  let count = 0;
  e.reset = function () {
    quests = new Map();
    claims = new Map();
    configs = new Map();
    seen = new Map();
    expired = new Map();
    count = 0;
  };
  e.add = function (id, quest) {
    quests = new Map(quests);
    quests.set(id, quest);
    if (claims.has(id)) {
      claims = new Map(claims);
      claims.delete(id);
    }
    configs.set(id, count++);
  };
  e.all = function () {
    const now = new Map(expired);
    quests.forEach(function (quest, id) {
      now.set(id, seen.has(id));
    });
    expired = now;
    return [quests, claims, configs, seen, expired];
  };
}, 0, []);
__r(0);
