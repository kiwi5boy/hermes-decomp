// One function sets most of a module's maps, the module two of them (Discord 7386,
// a Flux store). A map set in `reset` must not take the name of one the module
// body made (`quests` printed as `map`, which was `offers`).
const started = {};
const registry = new Map();
globalThis.runtime = function (id) {
  return started[id] ? registry.get(id) : undefined;
};
__d(function (g, r, i, a, m, e, d) {
  let quests, excluded, claims, loading, previews, configs;
  function reset() {
    loading = false;
    quests = new Map();
    excluded = new Map();
    claims = new Map();
    previews = new Map();
    configs = new Map();
    offers = new Map();
    seen = new Map();
  }
  let offers = new Map();
  let seen = new Map();
  reset();
  e.update = function (id, quest) {
    const next = new Map(quests);
    quests = next;
    const old = next.get(id);
    next.set(id, { ...old, ...quest });
    if (seen.has(id)) {
      seen = new Map(seen);
      seen.set(id, quest);
    }
  };
  e.preview = function (id, on) {
    const next = new Map(previews);
    previews = next;
    next.set(id, on);
  };
  e.get = function (id) {
    return offers != null ? offers.get(id) : seen.get(id);
  };
  e.store = {
    get quests() { return quests; },
    get excluded() { return excluded; },
    get claims() { return claims; },
    get loading() { return loading; },
    get previews() { return previews; },
    get configs() { return configs; },
    reset,
  };
}, 0, []);
__r(0);
