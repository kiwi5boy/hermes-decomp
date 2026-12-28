// A helper inlined in a loop over keys: its callbacks capture the key of that turn
// (Discord's `handleConnectionOpen`, which rearms each guild's mute timer).
globalThis.lib = (function () {
  let store = {}; const timers = [];
  function rearm(id, list) {
    const s = store[id];
    if (s.muted === true && timers.push(() => { const o = store[id]; o.expired = id; return id + ":" + (o.muted === true); })) s.muted = false;
    list.forEach((x) => { timers.push(() => id + "/" + x + "/" + store[id].n); });
  }
  function update(id, v) { store[id] = v; rearm(id, v.list); return id; }
  function open(next, skip) { store = next; for (const k in store) { if (!skip.has(k)) rearm(k, store[k].list); } }
  return { update, open, run: () => timers.map((t) => t()).join(" ") };
})();
lib.update("z", { muted: true, n: 9, list: [7] });
print(lib.run());
lib.open({ z: { muted: false, n: 0, list: [] }, a: { muted: true, n: 1, list: [1, 2] }, b: { muted: true, n: 2, list: [3] }, c: { muted: true, n: 3, list: [4] } }, new Set(["c"]));
print(lib.run());
